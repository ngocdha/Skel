//! Profile loading, policy enforcement, and security containment for Skel sessions.
//!
//! Layers `~/.skel/config.toml`, named profiles (`NAME.config.toml`), and strictly contained
//! project `.codex/config.toml` overrides. Enforces Skel's feature allowlist (`OPTIONAL`),
//! disables unused Codex surfaces (apps, plugins, hooks, host skill discovery, web search,
//! multi-agent), strips secret environment variables and login paths from sandboxed commands,
//! protects `~/.skel` and symlinked dotfiles, validates local/LAN/hosted provider addresses,
//! computes local answer-headroom compaction limits, and adapts picked models on new sessions.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::sync::RwLock;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use codex_cloud_config::managed_config_bundle_loader_for_storage;
use codex_config::ApplicationRequirementsToml;
use codex_config::ConfigLayerSource;
use codex_config::ConfigLayerStack;
use codex_config::LoaderOverrides;
use codex_config::NetworkDomainPermissionToml;
use codex_config::ProfileV2Name;
use codex_config::TomlValue;
use codex_config::config_toml::ConfigToml;
use codex_config::config_toml::ResponseProcessMode;
use codex_config::config_toml::SkelOpenRouter;
use codex_config::config_toml::SkelPrice;
use codex_config::config_toml::SkelSampling;
use codex_config::config_toml::SkelTheme;
use codex_config::config_toml::SkelToml;
use codex_core::config::ConfigBuilder;
use codex_core::config::ConfigOverrides;
use codex_core::config::resolve_profile_v2_config_path;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ApprovalsReviewer;
use codex_core_api::Arg0DispatchPaths;
use codex_core_api::Config;
use codex_core_api::ConfigLoadOptions;
use codex_core_api::Feature;
use codex_core_api::Features;
use codex_core_api::OPENAI_PROVIDER_ID;
use codex_core_api::ThreadStoreConfig;
use codex_core_api::WebSearchMode;
use codex_core_api::bootstrap_auth_config;
use codex_core_api::feature_for_key;
use codex_core_api::load_config_toml_with_layer_stack;

use codex_http_client::DestinationPolicy;
use codex_http_client::NetworkPolicy;
use codex_http_client::NetworkPolicyController;
use codex_login::AuthRouteConfig;
use codex_model_provider_info::LEGACY_OLLAMA_CHAT_PROVIDER_ID;
use codex_model_provider_info::ModelProviderInfo;
use codex_model_provider_info::RemoteCompactionSupport;
use codex_model_provider_info::ValidatedRoute;
use codex_model_provider_info::WireApi;
use codex_model_provider_info::uses_builtin_auth;
use codex_models_manager::manager::ModelsManager;
use codex_models_manager::manager::StaticModelsManager;
use codex_models_manager::model_info;
use codex_protocol::config_types::EnvironmentVariablePattern;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ModelOrigin;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_sandboxing::How;
use serde::Deserialize;
use serde::Serialize;
use skel_events::window::Confirms;

use crate::alert::AlertCommand;

/// The provider of every session that Claude Code answers in.
pub const CLAUDE: &str = "claude_code";
/// The provider of every session that Antigravity answers in.
pub const ANTIGRAVITY: &str = "antigravity";
/// The provider of every session on a ChatGPT plan.
pub const CHATGPT: &str = "chatgpt";

/// What has to be confirmed at every launch of a session with `provider`. The profile's name says
/// nothing: it is only the name of a file.
pub fn confirms(provider: &str) -> Confirms {
    match provider {
        CLAUDE => Confirms::TeamCredits,
        CHATGPT => Confirms::ChatgptAccount,
        _ => Confirms::Nothing,
    }
}

/// What the person confirmed of their account for this launch. A terminal tells it to the session it
/// joins, and what is not told is not confirmed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Confirmed {
    /// `--verified-credits-disabled`
    pub credits: bool,
    /// `--verified-chatgpt-account`
    pub account: bool,
}

impl Confirmed {
    /// Fails unless this is what a session with `provider` needs, and nothing that it does not.
    pub fn fits(self, provider: &str) -> anyhow::Result<()> {
        let needs = confirms(provider);
        ensure!(
            needs != Confirms::ChatgptAccount || self.account,
            "this profile uses a ChatGPT plan. Check at https://chatgpt.com/settings/usage that the account cannot spend more than the plan includes, and add --verified-chatgpt-account LABEL to every run"
        );
        ensure!(
            needs != Confirms::TeamCredits || self.credits,
            "this profile uses a Claude plan. Check in Claude's settings, under Usage, that usage credits are off, and add --verified-credits-disabled to every run"
        );
        ensure!(
            needs == Confirms::ChatgptAccount || !self.account,
            "--verified-chatgpt-account is only for a profile whose model_provider is {CHATGPT}"
        );
        ensure!(
            needs == Confirms::TeamCredits || !self.credits,
            "--verified-credits-disabled is only for a profile whose model_provider is {CLAUDE}"
        );
        Ok(())
    }
}

// The credential name emitted by Unsloth Studio for Codex.
pub(crate) const STUDIO_TOKEN: &str = "UNSLOTH_STUDIO_AUTH_TOKEN";
const HOSTED_CHAT_TOKEN: &str = "HOSTED_CHAT_API_KEY";
const HOSTED_RESPONSES_TOKEN: &str = "HOSTED_RESPONSES_API_KEY";

/// Variables that hold inference credentials. What Skel runs does not get them. Their names and
/// order are part of a saved session's route, so a change here stops older ones from resuming.
pub(crate) const CREDENTIALS: [&str; 10] = [
    STUDIO_TOKEN,
    HOSTED_CHAT_TOKEN,
    HOSTED_RESPONSES_TOKEN,
    "OPENAI_API_KEY",
    "CODEX_API_KEY",
    "CODEX_ACCESS_TOKEN",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE",
];

/// What in the home only Skel reads: keys and logins first, then what sessions said. A command
/// in a sandbox reads none of it, since its output goes to the model in use and into the saved
/// session. Commands do read `skel-output`, `shell_snapshots` and `tmp`, and may read the
/// settings.
const PRIVATE: [&str; 17] = [
    ".env",
    "auth.json",
    "chatgpt-auth",
    ".credentials.json",
    "secrets",
    // It can hold an address with a password in it.
    "environments.toml",
    "sessions",
    "archived_sessions",
    "session_index.jsonl",
    "prompts.jsonl",
    "history.jsonl",
    "detached",
    "log",
    "memories",
    // The homes of `agy`, with its copies of conversations.
    ANTIGRAVITY,
    // What the person approved. No command needs it.
    crate::extensions::APPROVALS,
    // Copies of files. Git makes them outside the sandbox, and can be led to one that no command reads.
    crate::worktree::BROUGHT,
];
/// What else Skel reads in the home by itself, beside each `NAME.config.toml`: what a command may do,
/// and what the model is told.
const SETTINGS: [&str; 4] = ["AGENTS.md", "AGENTS.override.md", "config.toml", "rules"];
/// Folders of the home that Skel alone fills, some with a file for each session. Nothing in them is a
/// link that Skel follows, and `tmp` has links to Skel itself.
const FILLED: [&str; 11] = [
    ANTIGRAVITY,
    "archived_sessions",
    crate::worktree::BROUGHT,
    "detached",
    "extension-files",
    "log",
    "sessions",
    "shell_snapshots",
    "skel-output",
    "thread-writer-locks",
    "tmp",
];
/// Where the home has a copy of each Skel that runs, on macOS. See `codex_sandboxing::pin_itself`.
#[cfg(target_os = "macos")]
const ITSELF: &str = "itself-macos";
/// Claude Code's login, from the user's own home. The `claude` profile runs on it.
const CLAUDE_LOGIN: [&str; 2] = [".claude/.credentials.json", ".claude.json"];
/// Google's logins for `agy` and `gemini`, where they are in files. On most desktops the keyring has
/// the one of `agy`.
const GOOGLE_LOGIN: [&str; 4] = [
    ".gemini/oauth_creds.json",
    ".gemini/antigravity-cli/antigravity-oauth-token",
    ".gemini/antigravity-cli/antigravity-oauth-token-unified",
    ".gemini/antigravity-cli/antigravity-oauth-token-unified-session",
];

/// Where other programs keep logins and keys, from the user's own home. A command that wants one runs
/// outside the sandbox, which is asked about, unless `commands_may_see` names it. What nearly every
/// build reads is not here, such as `.npmrc` and the settings of Cargo.
const LOGINS: [&str; 14] = [
    ".ssh",
    ".aws",
    ".netrc",
    ".gnupg/private-keys-v1.d",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh/hosts.yml",
    ".config/gcloud",
    ".azure",
    ".kube",
    ".docker/config.json",
    ".pypirc",
    ".password-store",
    ".local/share/keyrings",
];

/// Variables that usually hold a secret, by what they are called. One with `KEY` alone in its name is
/// often none, and `DATABASE_URL` is what tests run with.
const SECRET_NAMES: [&str; 31] = [
    "TOKEN",
    "*_TOKEN",
    "*_PAT",
    "SECRET",
    "*_SECRET",
    "*_SECRETS",
    "SECRET_KEY",
    "*_SECRET_KEY",
    "*_ACCESS_KEY_ID",
    "ACCESS_KEY",
    "*_ACCESS_KEY",
    "API_KEY",
    "*_API_KEY",
    "*_APIKEY",
    "PRIVATE_KEY",
    "*_PRIVATE_KEY",
    "ENCRYPTION_KEY",
    "*_ENCRYPTION_KEY",
    "SIGNING_KEY",
    "*_SIGNING_KEY",
    "PASSWORD",
    "*PASSWORD",
    "*_PASSWD",
    "*_PASS",
    "PASSPHRASE",
    "*_PASSPHRASE",
    "CREDENTIALS",
    "*_CREDENTIALS",
    "*_CREDENTIAL",
    "*_BEARER",
    "MYSQL_PWD",
];

/// Whether a variable of this name usually holds a secret.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let patterns = SECRET_NAMES.map(EnvironmentVariablePattern::new_case_insensitive);
    patterns.iter().any(|own| own.matches(name))
}

/// What the user lets the commands of this process's session read of [`LOGINS`].
static MAY_READ: RwLock<Vec<PathBuf>> = RwLock::new(vec![]);

/// The [`LOGINS`] under `user` that commands do not read, but for what is in one of the folders they
/// `may`.
fn logins(user: &Path, may: &[PathBuf]) -> Vec<PathBuf> {
    let all = LOGINS.iter().map(|name| user.join(name));
    all.filter(|own| !may.iter().any(|may| own.starts_with(may)))
        .collect()
}

/// Keeps variables that look like secrets from commands, but for those that the user's settings name.
/// Returns what these let commands read of [`LOGINS`].
fn keep_secrets(config: &mut Config, user: Option<&Path>) -> anyhow::Result<Vec<PathBuf>> {
    let may = own_settings(config)?.commands_may_see.unwrap_or_default();
    let (names, may) = may_see(&may, &config.codex_home, user)?;
    // Whoever works in one of these folders has the files there at hand anyway.
    let cwd = config.cwd.as_path();
    let mut paths: Vec<PathBuf> = user.map_or(vec![], |user| {
        let real = user.canonicalize().unwrap_or_else(|_| user.to_path_buf());
        let works_in = |name: &&&str| {
            let leads = user.join(name).canonicalize().ok();
            let own = [user.join(name), real.join(name)].into_iter().chain(leads);
            own.into_iter().any(|own| cwd.starts_with(own))
        };
        let own = LOGINS.iter().filter(works_in);
        own.map(|name| user.join(name)).collect()
    });
    paths.extend(may);
    let there = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok());
    let asked = crate::extensions::Extensions::of(&config.codex_home).variables();
    let exclude = hidden_names(there, &asked, &names);
    let shell = &mut config.permissions.shell_environment_policy;
    // One that the user gives commands on purpose, by its value, is theirs.
    let given = |name: &str| shell.r#set.keys().any(|own| own.eq_ignore_ascii_case(name));
    let exclude: Vec<String> = exclude.into_iter().filter(|name| !given(name)).collect();
    // These come last, as the keys of other profiles do: see `recorded_excludes`.
    let exclude = exclude.iter();
    let exclude = exclude.map(|name| EnvironmentVariablePattern::new_case_insensitive(name));
    shell.exclude.extend(exclude);
    Ok(paths)
}

/// The variables and the paths that `commands_may_see` names, for the home folder `user`.
fn may_see(
    may: &[String],
    home: &Path,
    user: Option<&Path>,
) -> anyhow::Result<(Vec<String>, Vec<PathBuf>)> {
    let (mut names, mut paths) = (vec![], vec![]);
    for own in may {
        let own = own.trim();
        let inside = match (own, own.strip_prefix("~/"), user) {
            ("~", _, _) => bail!(
                "[skel] commands_may_see: name a file or folder in your home folder, not all of it"
            ),
            (_, Some(rest), Some(user)) => Some(user.join(rest)),
            (own, ..) if own.starts_with('/') => Some(PathBuf::from(own)),
            _ => None,
        };
        match inside {
            Some(path) => {
                ensure!(
                    !path.components().any(|part| part == Component::ParentDir),
                    "[skel] commands_may_see: {own:?} cannot contain .."
                );
                let path: PathBuf = path.components().collect();
                let within = LOGINS.iter().find(|name| {
                    let login = user.map(|user| user.join(name));
                    login.is_some_and(|login| path != login && path.starts_with(login))
                });
                if let Some(login) = within {
                    bail!(
                        "[skel] commands_may_see: {own:?} is in ~/{login}, which Skel hides as a whole. To let \
                         commands read all of it, write ~/{login}"
                    );
                }
                paths.push(path);
            }
            None => {
                let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
                ensure!(
                    !own.is_empty() && own.chars().all(is_name),
                    "[skel] commands_may_see: {own:?} is neither the name of a variable nor a path that starts with ~/ or /"
                );
                let kept = CREDENTIALS.iter().map(ToString::to_string);
                let mut kept = kept.chain(named_keys(home));
                ensure!(
                    !kept.any(|kept| kept.eq_ignore_ascii_case(own)),
                    "[skel] commands_may_see: {own} holds a provider's API key, which commands never get"
                );
                names.push(own.to_owned());
            }
        }
    }
    ensure!(
        user.is_none_or(|user| !paths.iter().any(|path| user.starts_with(path))),
        "[skel] commands_may_see: name single files or folders, not your whole home folder"
    );
    Ok((names, paths))
}

/// What commands do not get of the variables that are `there`, by name, and of others that a shell or
/// another machine has, by [`SECRET_NAMES`]. Nor do they get those that an extension `asked` for. The
/// names come first: a shell that sets one again is told to forget it, and it can only be told a name.
fn hidden_names(
    there: impl Iterator<Item = String>,
    asked: &BTreeSet<String>,
    may: &[String],
) -> Vec<String> {
    let patterns = SECRET_NAMES.map(EnvironmentVariablePattern::new_case_insensitive);
    let may_see = |name: &str| may.iter().any(|own| own.eq_ignore_ascii_case(name));
    let mut names: Vec<String> = there
        .filter(|name| is_secret_name(name))
        .chain(asked.iter().cloned())
        .filter(|name| !may_see(name))
        .collect();
    names.sort();
    names.dedup();
    // A pattern cannot leave one of its names out.
    let whole = patterns
        .iter()
        .filter(|own| !may.iter().any(|name| own.matches(name)));
    names.extend(whole.map(EnvironmentVariablePattern::pattern));
    names
}

/// The files and folders no sandboxed command reads, as they are now: [`PRIVATE`], copies of the
/// key file and the databases in each spelling of the home, and the logins of Claude Code and Google's
/// programs under `user`.
pub(crate) fn private_paths(homes: &[PathBuf], user: Option<&Path>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for home in homes {
        paths.extend(PRIVATE.iter().map(|name| home.join(name)));
        paths.extend(elsewhere(&home.join("secrets")));
        let others = std::fs::read_dir(home).into_iter().flatten().flatten();
        paths.extend(
            others
                .filter(|entry| is_private_too(&entry.file_name().to_string_lossy()))
                .map(|entry| entry.path()),
        );
    }
    if let Some(user) = user {
        let programs = CLAUDE_LOGIN.iter().chain(&GOOGLE_LOGIN);
        paths.extend(programs.map(|name| user.join(name)));
        let may = MAY_READ.read().unwrap_or_else(PoisonError::into_inner);
        paths.extend(logins(user, &may));
    }
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    if let Some(dir) = claude.filter(|dir| dir.is_absolute()) {
        paths.extend([".credentials.json", ".claude.json"].map(|name| dir.join(name)));
    }
    paths
}

/// The names of databases change with the version, and each has files beside it. An editor or a person
/// leaves copies such as `.env~` and `.env.old`.
fn is_private_too(name: &str) -> bool {
    name.contains(".sqlite") || (name.starts_with(".env") && name != ".env")
}

/// What is in `folder` by a link, or has a second name somewhere, which is a hard link.
fn elsewhere(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter(|entry| {
            entry.metadata().is_ok_and(|own| {
                #[cfg(unix)]
                let twice = own.is_file() && std::os::unix::fs::MetadataExt::nlink(&own) > 1;
                #[cfg(not(unix))]
                let twice = false;
                own.is_symlink() || twice
            })
        })
        .map(|entry| entry.path())
}

/// What Skel reads in the homes and has [`elsewhere`], as it is now. People keep their profiles among
/// other dotfiles, link them from here and work on the dotfiles. That is no more for commands to change
/// than the home is.
///
/// A link to a file counts under any name, as a profile can name it. One to a folder that Skel does not
/// know is the person's own business, and can lead to where they work. An extension that is a link is
/// not loaded.
fn linked(homes: &[PathBuf]) -> Vec<PathBuf> {
    let mut real: Vec<PathBuf> = vec![];
    for home in homes.iter().filter_map(|home| home.canonicalize().ok()) {
        if !real.contains(&home) {
            real.push(home);
        }
    }
    let known = |name: &str| {
        PRIVATE
            .iter()
            .chain(&SETTINGS)
            .chain(&FILLED)
            .any(|known| *known == name)
            || name.ends_with(".config.toml")
            || is_private_too(name)
    };
    // A link that leads to a file, which a profile can name under any name. A hard link is left to where
    // it is read: in the `rules` below, and in the extensions' own check.
    let to_file = |own: &Path| own.is_symlink() && own.is_file();
    let mut found = vec![];
    for home in real {
        // The home itself: a link to a file under any name, and a settings file by any name, a hard link
        // to one of these included.
        found.extend(elsewhere(&home).filter(|own| {
            let name = own.file_name().unwrap_or_default().to_string_lossy();
            to_file(own) || known(&name)
        }));
        // One level down. A link to a file in a real folder of the home's own, such as an instruction a
        // profile named; and, for the `rules` that Skel reads whole, a second name of a rule file as
        // well, which a command could rewrite. A folder the person links out is not read here, and a
        // skill with a second name is left to the extensions' own check, which skips a link.
        for entry in std::fs::read_dir(&home).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            if FILLED.iter().any(|f| name == *f) {
                continue;
            }
            if SETTINGS.iter().any(|s| name == *s) && path.is_dir() {
                found.extend(elsewhere(&path));
            } else if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                found.extend(elsewhere(&path).filter(|own| to_file(own)));
            }
        }
    }
    found
}

const STATELESS_DISABLED: &[Feature] = &[
    Feature::IncrementalTools,
    Feature::IncrementalToolsLegacy,
    Feature::IncrementalToolsLegacyGcp,
    Feature::ApiKeyModelDiscovery,
    Feature::RuntimeAgentInstances,
    Feature::ImageGeneration,
];
/// Features a profile may turn on beyond the stock defaults. Anything else is
/// refused, since dormant Codex features can change the tools or the history.
pub(crate) const OPTIONAL: &[Feature] = &[
    Feature::ExecPermissionApprovals,
    Feature::RequestPermissionsTool,
    Feature::ShellSnapshotV2,
    Feature::NetworkProxy,
    Feature::RespectSystemProxy,
    Feature::UseLegacyLandlock,
    Feature::SkelTools,
    Feature::SkelPrompt,
    Feature::SkelCheckpoint,
    Feature::SkelFromStep,
];
/// What Skel has in place of Codex's own. `skel_from_step` is an argument of
/// `checkpoint`.
const OWN: [Feature; 4] = [
    Feature::SkelTools,
    Feature::SkelPrompt,
    Feature::SkelCheckpoint,
    Feature::SkelFromStep,
];
/// What a project may still set once its other settings are left out: how the model answers and
/// what it is told. None of these decides what a command may do or has Skel read a file outside
/// the project.
const KEPT: [&str; 12] = [
    "compact_prompt",
    "developer_instructions",
    "instructions",
    "model_reasoning_effort",
    "model_reasoning_summary",
    "model_verbosity",
    "personality",
    "project_doc_fallback_filenames",
    "project_doc_max_bytes",
    "service_tier",
    "tool_output_token_limit",
    "tui",
];
/// Settings that can make the whole configuration invalid by naming permissions that are not there.
const PERMISSIONS: [&str; 8] = [
    "allow_login_shell",
    "approval_policy",
    "approvals_reviewer",
    "default_permissions",
    "permissions",
    "sandbox_mode",
    "sandbox_workspace_write",
    "shell_environment_policy",
];
/// Settings that have Skel itself, which no sandbox holds, read a file into a request or write logs
/// where they say. A project's are always left out. A path inside the project would be no safer: a
/// command can put a link there. What a project has to tell the model goes in its `AGENTS.md`.
const FILES: &[&str] = &[
    "experimental_compact_prompt_file",
    "log_dir",
    "model_instructions_file",
];
/// The most tokens of tool output that a project may ask for when your own settings name none.
/// Every limit stopped here until 27 December 2026.
const PROJECT_OUTPUT_TOKENS: usize = 10_000;
const DEVICE_DISABLED: &[Feature] = &[Feature::SystemProxyFallback, Feature::RespectSystemProxy];

/// Codex's prompt and tools in place of Skel's, for `--codex-defaults`. It wins over
/// the profile, as an option does.
pub(crate) fn use_codex_defaults(config: &mut Config) -> anyhow::Result<()> {
    for feature in OWN {
        config.features.set_enabled(feature, false)?;
        ensure!(
            !config.features.enabled(feature),
            "this machine's policy turns on features.{}, so --codex-defaults cannot turn it off",
            feature.key()
        );
    }
    Ok(())
}

fn supported(feature: Feature) -> bool {
    feature.default_enabled() || OPTIONAL.contains(&feature)
}

// Same application-level host allowlist as stock exec, independent of the
// tool sandbox. These sessions have a single account and no policy reload UI.
pub(crate) fn network_policy(
    application: Option<&ApplicationRequirementsToml>,
) -> anyhow::Result<NetworkPolicy> {
    let controller = NetworkPolicyController::default();
    let policy = controller.policy();
    let destinations = match application.and_then(|a| a.network.as_ref()) {
        Some(network) if network.enabled => DestinationPolicy::Restricted {
            allowed_hosts: network
                .domains
                .iter()
                .filter(|(_, access)| **access == NetworkDomainPermissionToml::Allow)
                .map(|(host, _)| host.clone())
                .collect(),
        },
        _ => DestinationPolicy::Unrestricted,
    };
    ensure!(
        controller.publish(policy.revision(), destinations),
        "network policy revoked"
    );
    Ok(policy)
}

/// Resolve a path that may not exist yet through its nearest existing ancestor.
pub(crate) fn resolve_missing(path: &Path) -> anyhow::Result<PathBuf> {
    for ancestor in path.ancestors() {
        let mut resolved = match ancestor.canonicalize() {
            Ok(resolved) => resolved,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Creating a directory here would follow a dangling link.
                ensure!(
                    !ancestor.is_symlink(),
                    "{} is a broken link",
                    ancestor.display()
                );
                continue;
            }
            Err(err) => return Err(err).context(format!("resolve {}", ancestor.display())),
        };
        for part in path.strip_prefix(ancestor)?.components() {
            ensure!(
                matches!(part, Component::Normal(_)),
                "{} contains .. after a folder that does not exist",
                path.display()
            );
            resolved.push(part);
        }
        return Ok(resolved);
    }
    bail!("cannot resolve {}", path.display())
}

/// Create Skel's home. Reject one inside the stock home before touching it.
fn create_home(home: &Path, stock: &Path) -> anyhow::Result<PathBuf> {
    let check = |home: &Path| {
        // A missing stock home has no spelling on disk to resolve to, and macOS
        // ignores case by default. Treat every spelling as the stock home.
        let stock = resolve_missing(stock)?;
        let mut parts = home.components();
        let inside = stock.components().all(|part| {
            parts
                .next()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
        });
        ensure!(
            !inside,
            "the Skel home must be outside ~/.codex, which belongs to Codex. Change SKEL_HOME"
        );
        ensure!(
            home.to_str().is_some(),
            "the path in SKEL_HOME must be valid UTF-8"
        );
        Ok(())
    };
    let home = resolve_missing(home)?;
    check(&home)?;
    if let Some(parent) = home.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Keys, logins and what sessions said go into it. One that is there stays as it is.
    let mut own = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut own, 0o700);
    own.recursive(true)
        .create(&home)
        .with_context(|| format!("could not create the Skel home {}", home.display()))?;
    // The path can change between the check and the creation.
    let home = home.canonicalize()?;
    check(&home)?;
    // There from the start, since the sandbox on Linux hides only what is there. Where this process
    // cannot make it, no command can.
    let _ = own
        .recursive(false)
        .create(home.join(crate::extensions::APPROVALS));
    Ok(home)
}

/// The folders that a Skel of this person takes for its home: `home` itself, the name for it that was
/// `given`, and the usual one. That counts whatever `SKEL_HOME` says, also as a link to the same
/// folder: a Skel that is started without the variable goes there.
fn homes(home: &Path, given: PathBuf, user: &Path) -> Vec<PathBuf> {
    let mut homes = vec![home.to_path_buf()];
    for own in [given, user.join(".skel")] {
        if !homes.contains(&own) {
            homes.push(own);
        }
    }
    homes
}

/// What this process starts to have itself again, as for `/new` and for a command on a terminal that
/// runs outside the sandbox. That is the file it runs, whatever is at its path by now, and on macOS a
/// copy of it.
pub(crate) fn itself(paths: &Arg0DispatchPaths) -> Option<PathBuf> {
    let exe = paths.codex_self_exe.as_deref()?;
    Some(codex_sandboxing::linux::itself(exe).to_path_buf())
}

/// Select the host home after arg0 dispatches helpers and before it loads
/// dotenv or creates aliases.
pub fn isolate_home() -> anyhow::Result<()> {
    let user = dirs::home_dir().context("could not find your home folder")?;
    let home = std::env::var_os("SKEL_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| user.join(".skel"));
    ensure!(home.is_absolute(), "SKEL_HOME must be an absolute path");
    let given = home.clone();
    let home = create_home(&home, &user.join(".codex"))?;
    // Every sandbox this process starts hides what is private in them, and none writes in them, on
    // any profile and after any grant.
    let homes = homes(&home, given, &user);
    let own = homes.clone();
    codex_sandboxing::keep_read_only(homes.clone(), move || linked(&own));
    codex_sandboxing::keep_private(move || private_paths(&homes, Some(&user)));
    // SAFETY: main is still single-threaded. Child helpers inherit both paths.
    unsafe {
        std::env::set_var("CODEX_HOME", &home);
        std::env::set_var("CODEX_SQLITE_HOME", &home);
    }
    // Before a command can put another program at the path, and before the aliases that lead there.
    #[cfg(target_os = "macos")]
    codex_sandboxing::pin_itself(&home.join("tmp").join(ITSELF))
        .context("could not find Skel's own program file")?;
    Ok(())
}

/// Whether `url` is the address of a request and not the base that Skel adds one to.
fn names_a_request(url: &url::Url) -> bool {
    let path = url.path().trim_end_matches('/');
    path.ends_with("/chat/completions") || path.ends_with("/responses")
}

/// Whether the host of `url` is this device, under any of its names.
fn on_this_device(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(name)) => name == "localhost",
        None => false,
    }
}

/// Whether `url` names a server on this device, whatever its base path is. Spellings that would be
/// rewritten are refused, since the network policy pins the exact URL.
fn loopback(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    on_this_device(&parsed)
        && parsed.scheme() == "http"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_some_and(|port| port != 0)
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && !names_a_request(&parsed)
        && parsed.as_str().trim_end_matches('/') == url.trim_end_matches('/')
}

/// Whether a hosted base is spelled as it is sent, on a public name. Providers differ on the base
/// path. The network policy pins the exact URL, so only spellings that would be rewritten are
/// refused.
fn public_base(endpoint: &url::Url, url: &str) -> bool {
    endpoint.domain().is_some_and(|host| {
        host.contains('.')
            && !host.ends_with(".localhost")
            && host.split('.').all(|label| !label.is_empty())
    }) && endpoint.port() != Some(0)
        && endpoint.query().is_none()
        && !names_a_request(endpoint)
        && endpoint.as_str().trim_end_matches('/') == url.trim_end_matches('/')
}

/// Whether `url` names a server at a private address: another machine of the user's own network.
/// Only an address written out counts, since a name can resolve anywhere. Loopback is the device
/// and not among these. A link-local IPv6 address is refused: it needs a zone, which a URL cannot
/// carry. Spellings that would be rewritten are refused, as for loopback.
fn private_server(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let private = match parsed.host() {
        Some(url::Host::Ipv4(ip)) => {
            let [first, second, ..] = ip.octets();
            // 10/8, 172.16/12, 192.168/16, 169.254/16 and the shared 100.64/10.
            ip.is_private() || ip.is_link_local() || (first == 100 && second & 0xc0 == 64)
        }
        // fc00::/7. An IPv4 address inside an IPv6 one is in no range taken here.
        Some(url::Host::Ipv6(ip)) => ip.segments()[0] & 0xfe00 == 0xfc00,
        Some(url::Host::Domain(_)) | None => false,
    };
    private
        && matches!(parsed.scheme(), "http" | "https")
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_some_and(|port| port != 0)
        && parsed.query().is_none()
        && parsed.fragment().is_none()
        && !names_a_request(&parsed)
        && parsed.as_str().trim_end_matches('/') == url.trim_end_matches('/')
}

/// Whether `url` names a server on this device or on the user's own network, as a profile takes it.
pub(crate) fn self_hosted(url: &str) -> bool {
    loopback(url) || private_server(url)
}

/// Whether `model` is a name under which a server on this device passes the work on to a hosted
/// service.
pub(crate) fn cloud_alias(model: &str) -> bool {
    let model = model.trim().to_ascii_lowercase();
    model.ends_with(":cloud") || model.ends_with("-cloud") || model.starts_with("cloud/")
}

/// Whether `key` is no other service's: a variable that the provider has to itself.
fn own_name(key: &str) -> bool {
    !key.trim().is_empty()
        && !CREDENTIALS
            .iter()
            .any(|other| key.eq_ignore_ascii_case(other))
}

const KINDS: &str = "Use http://localhost:PORT or http://127.0.0.1:PORT for a server on this machine, http:// or https:// with a private IP address and a port for one on your network, or https:// with a host name for a hosted service. The port cannot be 80 for http or 443 for https. Leave out /responses, /chat/completions, user names and queries";

const NO_PROVIDER: &str = "the profile has no model_provider";
const NO_MODEL: &str =
    "set model and model_provider in the profile, or in config.toml in the Skel home";

/// Whether the model's server is on another machine of the user's own network, and if so
/// whether it is reached by plain HTTP, which nothing encrypts.
pub(crate) fn nearby(provider: &ModelProviderInfo) -> Option<bool> {
    let nearby = provider.is_self_hosted() && !provider.is_device();
    let url = provider.base_url.as_deref();
    nearby.then(|| url.is_some_and(|url| url.starts_with("http://")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    OpenAi,
    HostedChat,
    CustomResponses,
    ClaudeCode,
    Antigravity,
    ChatGpt,
    Device(WireApi),
    /// A server on another machine of the user's own network.
    Network(WireApi),
}

impl Route {
    fn select(id: &str, base: &ConfigToml) -> anyhow::Result<Self> {
        ensure!(
            id != LEGACY_OLLAMA_CHAT_PROVIDER_ID,
            "Skel has no built-in provider {id}. Run skel init while Ollama is running, or add a provider with a name of its own, such as local, and base_url = \"http://127.0.0.1:11434/v1\""
        );
        if id == OPENAI_PROVIDER_ID {
            ensure!(
                !base.model_providers.contains_key(id),
                "the openai provider is built in and cannot be changed. Give your own provider another name"
            );
            return Ok(Self::OpenAi);
        }
        let p = base
            .model_providers
            .get(id)
            .with_context(|| {
                format!(
                    "the profile names the provider {id}, but there is no [model_providers.{id}] in it or in config.toml in the Skel home"
                )
            })?;
        if id == CHATGPT {
            let pinned = ModelProviderInfo {
                name: "ChatGPT".into(),
                base_url: Some(super::chatgpt::RESOURCE.into()),
                ..Default::default()
            };
            ensure!(
                p == &pinned,
                "[model_providers.chatgpt] has to be exactly as in docs/skel/chatgpt.config.toml in Skel's source"
            );
            return Ok(Self::ChatGpt);
        }
        if id == CLAUDE {
            // This URI is deliberately unusable as an HTTP endpoint. Chat only
            // selects the stateless history and schema projection inside Core.
            let pinned = ModelProviderInfo {
                name: "Claude Code".into(),
                base_url: Some("claude-code://team".into()),
                wire_api: WireApi::Chat,
                ..Default::default()
            };
            ensure!(
                p == &pinned
                    && base
                        .model
                        .as_deref()
                        .is_some_and(|model| { codex_claude_code::protocol::is_model(model) }),
                "[model_providers.claude_code] has to be exactly as in docs/skel/claude.config.toml in Skel's source, and model has to be the full name of a Claude model, such as claude-sonnet-5-6"
            );
            return Ok(Self::ClaudeCode);
        }
        if id == ANTIGRAVITY {
            // As above, the address leads nowhere.
            let pinned = ModelProviderInfo {
                name: "Antigravity".into(),
                base_url: Some("antigravity://plan".into()),
                wire_api: WireApi::Chat,
                ..Default::default()
            };
            ensure!(
                p == &pinned
                    && base
                        .model
                        .as_deref()
                        .is_some_and(codex_antigravity::is_model),
                "[model_providers.antigravity] has to be exactly as in docs/skel/antigravity.config.toml in Skel's source, and model has to be one of Gemini's, such as gemini-4-neon"
            );
            return Ok(Self::Antigravity);
        }
        let url = p
            .base_url
            .as_deref()
            .with_context(|| format!("[model_providers.{id}] has no base_url"))?;
        ensure!(
            !uses_builtin_auth(&p.name)
                && !p.requires_openai_auth
                && p.experimental_bearer_token.is_none()
                && p.auth.is_none()
                && p.gateway_oauth.is_none()
                && p.aws.is_none()
                && p.credential_file.is_none()
                && p.http_headers.is_none()
                && p.env_http_headers.is_none()
                && p.query_params.is_none()
                && p.model_catalog_url.is_none()
                && p.usage_url.is_none(),
            "[model_providers.{id}] has a setting that Skel does not allow. It cannot contain keys, tokens, headers, query parameters or extra addresses, or use a login of OpenAI or another built-in service. Put the API key into an environment variable, and name that variable as env_key"
        );
        ensure!(
            !p.supports_websockets && p.websocket_connect_timeout_ms.is_none(),
            "Skel does not use WebSockets with this provider. Remove supports_websockets and websocket_connect_timeout_ms from [model_providers.{id}]"
        );
        let caps = p.capabilities.unwrap_or_default();
        ensure!(
            caps.remote_compaction != Some(RemoteCompactionSupport::V2),
            "Skel compacts sessions itself with this provider. Remove remote_compaction = \"v2\" from [model_providers.{id}]"
        );
        ensure!(
            !p.supports_standalone_web_search
                && caps.external_web_access != Some(true)
                && caps.cyber_access_programs != Some(true),
            "Skel does not support a provider's own web search or access programs. Remove supports_standalone_web_search, external_web_access and cyber_access_programs from [model_providers.{id}]"
        );
        // The first two hosted providers went by these names, each with a variable of that name.
        let named = match id {
            "hosted_chat" => Some((WireApi::Chat, HOSTED_CHAT_TOKEN)),
            "hosted_responses" => Some((WireApi::Responses, HOSTED_RESPONSES_TOKEN)),
            _ => None,
        };
        let self_hosted = if named.is_some() {
            None
        } else if loopback(url) {
            Some(Self::Device(p.wire_api))
        } else if private_server(url) {
            Some(Self::Network(p.wire_api))
        } else {
            None
        };
        let Some(route) = self_hosted else {
            // A hosted service is known by its address: HTTPS on a public name. Its key is in a
            // variable of its own, so that no other service is sent it.
            let field = format!("{id}.base_url");
            let endpoint = codex_http_client::validate_https_endpoint_url(url, &field);
            let on_a_name = |url: &url::Url| url.domain().is_some_and(|name| name.contains('.'));
            let endpoint = match (endpoint, named) {
                (Err(error), Some(_)) => bail!(error),
                (Ok(endpoint), Some(_)) => endpoint,
                (Ok(endpoint), None) if on_a_name(&endpoint) => endpoint,
                (_, None) => bail!("{field} is not an address that Skel accepts. {KINDS}"),
            };
            let (wire, shared) = match named {
                Some((wire, shared)) => (wire, Some(shared)),
                None => (p.wire_api, None),
            };
            let key = p.env_key.as_deref();
            ensure!(
                p.wire_api == wire
                    && public_base(&endpoint, url)
                    && key.is_some_and(|key| Some(key) == shared || own_name(key)),
                "{} env_key: {} holds the API key of this service and no other. base_url has to start with https:// and a host name, and cannot contain /responses, /chat/completions or a query",
                match named {
                    Some(_) => format!("{id} needs wire_api = \"{wire}\" and"),
                    None => format!("{id} has the address of a hosted service, so it needs"),
                },
                shared.map_or("the name of a variable that".into(), |shared| {
                    format!("{shared} or another variable that")
                })
            );
            return Ok(match wire {
                WireApi::Chat => Self::HostedChat,
                WireApi::Responses => Self::CustomResponses,
            });
        };
        let model = base
            .model
            .as_deref()
            .context("the profile names no model")?;
        ensure!(
            !cloud_alias(model),
            "{model} is a cloud model, which runs at a hosted service. Skel does not allow that through your own server"
        );
        // Another service's key has no business with a server of the user's own. What goes over
        // the network is refused in every spelling, as for a hosted service.
        ensure!(
            p.env_key.as_deref().is_none_or(|key| {
                key == STUDIO_TOKEN
                    || match route {
                        Self::Network(_) => own_name(key),
                        _ => !CREDENTIALS.contains(&key),
                    }
            }),
            "env_key is empty or names a variable for the key of a hosted service. Give this server its own variable, or remove env_key if it needs no key"
        );
        Ok(route)
    }

    fn disabled_features(self) -> impl Iterator<Item = Feature> {
        let device = if matches!(self, Self::Device(_) | Self::Network(_)) {
            DEVICE_DISABLED
        } else {
            &[]
        };
        STATELESS_DISABLED.iter().chain(device).copied()
    }

    fn validate_settings(self, cfg: &ConfigToml) -> anyhow::Result<()> {
        let window = cfg.model_context_window;
        ensure!(
            window.is_none_or(|n| n > 0),
            "model_context_window must be greater than 0"
        );
        ensure!(
            cfg.model_auto_compact_token_limit
                .is_none_or(|n| n > 0 && window.is_none_or(|w| n <= w)),
            "model_auto_compact_token_limit must be greater than 0, and not more than model_context_window"
        );
        let features = match &cfg.features {
            Some(features) => features.entries(),
            None => Default::default(),
        };
        for feature in [
            Feature::CodeMode,
            Feature::CodeModeOnly,
            Feature::CodeModePrewarm,
        ] {
            ensure!(
                features.get(feature.key()) != Some(&true),
                "Skel does not have Codex's Code Mode. Remove features.{} from your settings",
                feature.key()
            );
        }
        for (key, _) in features.iter().filter(|(_, enabled)| **enabled) {
            ensure!(
                feature_for_key(key).is_some_and(supported),
                "Skel does not support features.{key}. Remove it from your settings"
            );
        }
        if self != Self::OpenAi {
            for feature in self.disabled_features() {
                ensure!(
                    features.get(feature.key()) != Some(&true),
                    "features.{} does not work with this provider. Remove it from your settings",
                    feature.key()
                );
            }
            ensure!(
                cfg.web_search
                    .is_none_or(|mode| mode == WebSearchMode::Disabled),
                "Skel has no web search with this provider. Remove web_search, or set it to \"disabled\""
            );
        }
        if self == Self::ClaudeCode {
            // A result is at most the limit and history's fifth more, at four bytes a token.
            let most = codex_claude_code::protocol::MAX_RESULT_CHARS / 5;
            ensure!(
                cfg.tool_output_token_limit
                    .is_none_or(|limit| limit <= most),
                "Claude Code accepts tool results of up to {} characters. Set tool_output_token_limit to {most} or less",
                codex_claude_code::protocol::MAX_RESULT_CHARS
            );
        }
        if self == Self::Antigravity {
            let most = codex_antigravity::MAX_RESULT_TOKENS;
            ensure!(
                cfg.tool_output_token_limit
                    .is_none_or(|limit| limit <= most),
                "Antigravity accepts tool results of up to {} bytes. Set tool_output_token_limit to {most} or less",
                codex_antigravity::MAX_RESULT_BYTES
            );
        }
        if self == Self::ChatGpt {
            ensure!(
                cfg.model_catalog_json.is_none()
                    && cfg.service_tier.is_none()
                    && cfg.responses_api_metadata.is_none(),
                "with a ChatGPT plan, Skel does not allow model_catalog_json, service_tier or responses_api_metadata. Remove them from your settings"
            );
        }
        if matches!(
            self,
            Self::Device(WireApi::Responses)
                | Self::Network(WireApi::Responses)
                | Self::CustomResponses
        ) {
            ensure!(
                cfg.responses.as_ref().and_then(|r| r.process_mode)
                    != Some(ResponseProcessMode::Streaming),
                "Skel acts on a response only once it is complete. Remove responses.process_mode, or set it to \"after_complete_response\""
            );
        }
        if matches!(
            self,
            Self::ClaudeCode
                | Self::Antigravity
                | Self::HostedChat
                | Self::Device(WireApi::Chat)
                | Self::Network(WireApi::Chat)
        ) {
            let who = match self {
                Self::ClaudeCode => "Claude Code",
                Self::Antigravity => "Antigravity",
                _ => "Chat Completions",
            };
            ensure!(
                cfg.responses.is_none()
                    && cfg.responses_api_metadata.is_none()
                    && cfg.model_reasoning_summary.is_none()
                    && cfg.model_verbosity.is_none()
                    && cfg.service_tier.is_none(),
                "{who} does not support settings of the Responses API. Remove model_reasoning_summary, model_verbosity, service_tier, responses_api_metadata and [responses] from your settings"
            );
            // It takes the effort as an argument of its own. A Chat server says itself which it knows.
            let effort = cfg.model_reasoning_effort.as_ref();
            ensure!(
                self != Self::ClaudeCode
                    || effort.is_none_or(|effort| {
                        codex_claude_code::protocol::EFFORTS.contains(&effort.to_string().as_str())
                    }),
                "with a Claude plan, model_reasoning_effort can be low, medium or high"
            );
            ensure!(
                self != Self::Antigravity
                    || effort.is_none_or(|effort| {
                        codex_antigravity::EFFORTS.contains(&effort.to_string().as_str())
                    }),
                "with an Antigravity plan, model_reasoning_effort can be low, medium or high"
            );
        }
        Ok(())
    }
}

/// Puts `model` in the place of the one in `own`, and returns the settings that say so. What the profile
/// says of its own model alone goes: the window, and an effort that the other one does not take.
async fn pick(own: &mut ConfigToml, model: &str) -> anyhow::Result<Vec<(String, TomlValue)>> {
    ensure!(
        !model.trim().is_empty() && !model.contains(char::is_control),
        "this is not a valid model name"
    );
    let text = |own: &str| TomlValue::String(own.into());
    let mut picks = vec![("model".to_owned(), text(model))];
    own.model = Some(model.into());
    if own.model_context_window.is_some() {
        let base = own_provider(own).and_then(|own| own.base_url.clone());
        let window = match base.filter(|base| self_hosted(base)) {
            Some(base) => crate::init::context(&base, model).await,
            None => {
                let listed = StaticModelsManager::bundled();
                let listed = listed.get_model_info(model, &Default::default()).await;
                let known = listed.origin != ModelOrigin::Synthetic;
                listed.context_window.filter(|_| known)
            }
        };
        let window = window.with_context(|| {
            format!(
                "The profile sets the context window of its own model, and Skel does not know that of \
                 {model}. Create a profile for that model"
            )
        })?;
        picks.push(("model_context_window".into(), TomlValue::Integer(window)));
        own.model_context_window = Some(window);
    }
    let (levels, first) = crate::models::levels(model);
    let fits = |own: &codex_protocol::openai_models::ReasoningEffort| {
        levels.iter().any(|level| level.effort == *own)
    };
    if let Some(effort) = &own.model_reasoning_effort
        && !levels.is_empty()
        && !fits(effort)
    {
        let first = first.unwrap_or_else(|| levels[levels.len() / 2].effort.clone());
        picks.push(("model_reasoning_effort".into(), text(&first.to_string())));
        own.model_reasoning_effort = Some(first);
    }
    Ok(picks)
}

/// Loads a profile as it is, for the tests.
#[cfg(test)]
pub async fn load(
    home: AbsolutePathBuf,
    profile: ProfileV2Name,
    paths: Arg0DispatchPaths,
    ephemeral: bool,
    directory: Option<PathBuf>,
) -> anyhow::Result<Config> {
    load_with(home, profile, paths, ephemeral, directory, None).await
}

/// The settings of a session with `profile`, all of them checked. The model that the person `picked` has
/// the place of the profile's own.
pub async fn load_with(
    home: AbsolutePathBuf,
    profile: ProfileV2Name,
    paths: Arg0DispatchPaths,
    ephemeral: bool,
    directory: Option<PathBuf>,
    picked: Option<&str>,
) -> anyhow::Result<Config> {
    // Use one physical directory for bootstrap, project layers and tool permissions.
    let cwd = match directory {
        Some(path) => {
            let resolved = path
                .canonicalize()
                .with_context(|| format!("resolve --cd {}", path.display()))?;
            ensure!(resolved.is_dir(), "--cd must name a folder");
            AbsolutePathBuf::from_absolute_path(resolved)?
        }
        None => AbsolutePathBuf::current_dir()?,
    };
    let path = resolve_profile_v2_config_path(&home, &profile);
    ensure!(
        path.is_file(),
        "missing profile {}{}",
        path.display(),
        profiles(&home)
    );
    let loader = LoaderOverrides {
        user_config_path: Some(path),
        user_config_profile: Some(profile),
        ignore_project_mcp_servers: true,
        ..Default::default()
    };
    // Establish the user's destination independently of any project layer.
    let bootstrap = load_config_toml_with_layer_stack(
        &home,
        Some(&cwd),
        vec![],
        ConfigLoadOptions {
            loader_overrides: LoaderOverrides {
                ignore_project_config: true,
                ..loader.clone()
            },
            strict_config: true,
            ..Default::default()
        },
    )
    .await?;
    let mut auth = bootstrap_auth_config(&home, &bootstrap)?;
    let base = &bootstrap.config_toml;
    let user = bootstrap
        .config_layer_stack
        .effective_user_config()
        .context("missing user configuration")?;
    let id = base.model_provider.as_deref().context(NO_PROVIDER)?;
    ensure!(
        user.get("model_provider").and_then(|v| v.as_str()) == Some(id)
            && user.get("model").and_then(|v| v.as_str()) == base.model.as_deref()
            && base.model.as_ref().is_some_and(|m| !m.trim().is_empty()),
        "{NO_MODEL}"
    );
    ensure!(
        auth.chatgpt_base_url.is_none() && base.openai_base_url.is_none(),
        "Skel does not support openai_base_url and chatgpt_base_url. Remove them, and define a provider with its own base_url"
    );
    // The person picked another model of the same provider. All that is checked of a profile's own is
    // checked of it too.
    let mut chosen = base.clone();
    let picks = match picked {
        Some(model) if base.model.as_deref() != Some(model) => pick(&mut chosen, model).await?,
        _ => vec![],
    };
    let base = &chosen;
    let route = Route::select(id, base)?;
    let (claude, chatgpt) = (route == Route::ClaudeCode, route == Route::ChatGpt);
    let antigravity = route == Route::Antigravity;
    let shared_key = match base.model_providers.get(id) {
        Some(provider) => check_key_owner(&home, id, provider, route)?,
        None => None,
    };
    let loader = LoaderOverrides {
        pinned_model_provider: Some(id.to_owned()),
        ignored_project_keys: FILES,
        ..loader
    };
    if let Some(provider) = base.model_providers.get(id) {
        let pinned: ModelProviderInfo = user
            .get("model_providers")
            .and_then(|providers| providers.get(id))
            .with_context(|| format!("[model_providers.{id}] has to be in the profile or in config.toml in the Skel home"))?
            .clone()
            .try_into()?;
        ensure!(
            provider == &pinned,
            "other settings on this machine change the provider {id} that you defined in the Skel home"
        );
    }
    let validate = |resolved: &ConfigToml| -> std::io::Result<()> {
        if resolved.model != base.model
            || resolved.model_provider != base.model_provider
            || resolved.model_providers.get(id) != base.model_providers.get(id)
            || resolved.model_context_window != base.model_context_window
            || resolved.model_catalog_json != base.model_catalog_json
            || resolved.model_auto_compact_token_limit != base.model_auto_compact_token_limit
            || resolved.model_auto_compact_token_limit_scope
                != base.model_auto_compact_token_limit_scope
            || resolved.openai_base_url != base.openai_base_url
            || resolved.chatgpt_base_url != base.chatgpt_base_url
        {
            return Err(std::io::Error::other(
                "the project's settings would change the profile's model, provider, address or context window. Remove them from .codex/config.toml in the project",
            ));
        }
        // A project's own output limit is cut below, so what is left of it is what has to fit.
        let mut resolved = resolved.clone();
        resolved.tool_output_token_limit = held_output(
            resolved.tool_output_token_limit,
            base.tool_output_token_limit,
        );
        route
            .validate_settings(&resolved)
            .map_err(std::io::Error::other)
    };
    let first_party = route == Route::OpenAi;
    let store = auth.auth_credentials_store_mode;
    let requirements = bootstrap.config_layer_stack.requirements_toml();
    let local_policy = network_policy(requirements.application.as_ref())?;
    let cloud = if first_party {
        // Reject project redirection before consulting the hosted credential
        // store or fetching managed policy. Recheck after applying that policy.
        let layered = load_config_toml_with_layer_stack(
            &home,
            Some(&cwd),
            vec![],
            ConfigLoadOptions {
                loader_overrides: loader.clone(),
                strict_config: true,
                ..Default::default()
            },
        )
        .await?;
        validate(&layered.config_toml)?;
        let factory = auth
            .auth_route_config
            .http_client_factory()
            .clone()
            .with_network_policy(local_policy);
        auth.auth_route_config = AuthRouteConfig::from_http_client_factory(factory.clone())
            .with_local_bootstrap_factory(factory);
        managed_config_bundle_loader_for_storage(auth, requirements, false, None).await?
    } else {
        ensure!(
            !requirements.requires_remote_config(),
            "this machine's policy needs settings from OpenAI, which Skel can get only with the openai provider"
        );
        Default::default()
    };
    let builder = |loader: LoaderOverrides, mut settings: Vec<(String, TomlValue)>| {
        // Skel has skills of its own kind alone, which the person approved: see `skills.rs`. Codex's
        // are not shown to the model, so do not copy the bundled ones into the home either.
        settings.push(("skills.bundled.enabled".into(), TomlValue::Boolean(false)));
        // Nor any agents. Core then opens no role file, which a project could name or link to.
        settings.push(("agents.enabled".into(), TomlValue::Boolean(false)));
        settings.extend(picks.iter().cloned());
        ConfigBuilder::default()
            .codex_home(home.to_path_buf())
            .loader_overrides(loader)
            .harness_overrides(ConfigOverrides {
                cwd: Some(cwd.to_path_buf()),
                codex_self_exe: itself(&paths),
                codex_linux_sandbox_exe: paths.codex_linux_sandbox_exe.clone(),
                ephemeral: Some(ephemeral),
                ..Default::default()
            })
            .strict_config(true)
            .cli_overrides(settings)
            .cloud_config_bundle(cloud.clone())
    };
    let mut layers = None;
    let built = builder(loader.clone(), vec![])
        .build_with_validation(|resolved, _, stack| {
            validate(resolved)?;
            layers = Some(stack.clone());
            Ok(())
        })
        .await;
    let projects = layers.as_ref().map(Project::all).unwrap_or_default();
    let mut config = if projects.is_empty() {
        built?
    } else {
        let without = LoaderOverrides {
            ignore_project_config: true,
            ..loader
        };
        let own = builder(without.clone(), vec![]).build().await?;
        let mut config = match left_out(&built, &own, &projects) {
            None => built?,
            Some(warning) => {
                let mut kept = builder(without, kept_settings(&projects))
                    .build_with_validation(|resolved, _, _| validate(resolved))
                    .await?;
                ensure!(
                    kept.permissions == own.permissions && same_reviews(&kept, &own),
                    "project settings changed what commands may do"
                );
                // What the loader had to say of the project's files is still true.
                let loader = layers.as_ref().and_then(ConfigLayerStack::startup_warnings);
                for own in loader.unwrap_or_default() {
                    if !kept.startup_warnings.contains(own) {
                        kept.startup_warnings.push(own.clone());
                    }
                }
                kept.startup_warnings.push(warning);
                kept
            }
        };
        // Whether all of the project's settings apply or only the kept ones.
        cut_project_output(&mut config, own.tool_output_token_limit);
        config
    };
    ensure!(
        config.responses_temperature == base.responses.as_ref().and_then(|r| r.temperature),
        "the project's settings cannot change responses.temperature. Remove it from .codex/config.toml in the project"
    );
    let stack = &config.config_layer_stack;
    stack.ensure_config_server_applied()?;
    let policy = network_policy(stack.requirements_toml().application.as_ref())?;
    config.application_network_policy = if first_party {
        policy
    } else if claude || antigravity {
        ensure!(
            !stack
                .requirements_toml()
                .application
                .as_ref()
                .and_then(|app| app.network.as_ref())
                .is_some_and(|network| network.enabled),
            "this machine's policy limits the hosts that Skel may contact, and Skel cannot enforce that with {}",
            config.model_provider.name
        );
        policy.restrict_to_endpoints(Default::default())
    } else {
        let base_url = config
            .model_provider
            .base_url
            .as_deref()
            .context("the provider has no base_url")?;
        let path = match config.model_provider.wire_api {
            WireApi::Responses => "responses",
            WireApi::Chat => "chat/completions",
        };
        let endpoint = format!("{}/{path}", base_url.trim_end_matches('/')).parse()?;
        policy.acquire(&endpoint)?;
        policy.restrict_to_endpoints([endpoint].into())
    };
    ensure!(
        stack.requirements().local_allowed(),
        "this machine's policy does not allow commands to run here"
    );
    ensure!(
        config.model_provider_id == id
            && config.model == base.model
            && !config.chatgpt_base_url_is_explicit
            && if first_party {
                config.model_provider.base_url.is_none()
            } else {
                base.model_providers.get(id) == Some(&config.model_provider)
            },
        "other settings on this machine change the profile's model or provider"
    );
    ensure!(
        config.sqlite.home() == home.as_path()
            && matches!(config.experimental_thread_store, ThreadStoreConfig::Local),
        "Skel can store sessions only in the Skel home. Remove the settings that store them elsewhere"
    );
    // ConfigBuilder defaults development builds to file storage. As in the
    // sample, use bootstrap semantics, with final managed requirements first.
    config.cli_auth_credentials_store_mode = stack
        .requirements()
        .cli_auth_credentials_store
        .as_ref()
        .map_or(store, |r| r.value);
    ensure!(
        config.approvals_reviewer == ApprovalsReviewer::User
            && !stack.requirements().auto_review_required_for_model(
                config
                    .model
                    .as_deref()
                    .context("the profile names no model")?
            ),
        "Skel does not support automatic review of approvals. Remove approvals_reviewer from your settings"
    );
    ensure!(
        stack.requirements().managed_hooks.is_none(),
        "this machine's policy requires hooks, which Skel does not support"
    );
    ensure!(
        !config
            .mcp_servers
            .get()
            .values()
            .any(|s| s.enabled && s.required),
        "Skel does not start the MCP servers in your settings, so none of them can have required = true. Remove it, and add the server as an extension instead"
    );
    {
        config
            .features
            .set_enabled(Feature::UnboundedConnectionRetries, false)?;
        ensure!(
            !config.features.enabled(Feature::UnboundedConnectionRetries),
            "this machine's policy turns on features.{}, which Skel does not support",
            Feature::UnboundedConnectionRetries.key()
        );
        // Only Core retries opening a stream, bounded by both configured limits.
        let provider = &mut config.model_provider;
        // A number that the person set holds for a busy server too, and a plan is asked only once.
        config.outlasts_busy_server = provider.request_max_retries.is_none()
            && provider.stream_max_retries.is_none()
            && !claude
            && !chatgpt
            && !antigravity;
        if claude || chatgpt || antigravity {
            provider.request_max_retries = Some(0);
        }
        provider.stream_max_retries = Some(
            provider
                .stream_max_retries()
                .min(provider.request_max_retries()),
        );
        if provider.wire_api == WireApi::Responses {
            // Chat disables lower-level retries in its endpoint client.
            provider.request_max_retries = Some(0);
        }
    }
    if claude || chatgpt || antigravity {
        // The generic unknown-model catalog has no native patch binding.
        // Keep this local and pin the supported tool projection for this route.
        ensure!(
            config.model_catalog.is_none(),
            "with a ChatGPT, Claude or Antigravity plan, Skel does not allow model_catalog_json. Remove it from your settings"
        );
        let slug = config.model.as_deref().context("model required")?;
        let mut model = model_info::model_info_from_slug(slug);
        let listed = StaticModelsManager::bundled()
            .get_model_info(slug, &Default::default())
            .await;
        if chatgpt {
            // The bundled Codex catalog uses internal Responses Lite. Public
            // subscription requests use ordinary Responses with direct tools.
            model.supports_reasoning_summary_parameter = false;
        }
        model.apply_patch_tool_type =
            Some(codex_protocol::openai_models::ApplyPatchToolType::Freeform);
        // The model's own limits. Claude Code keeps a part of the window for the answer.
        let known = listed.origin != ModelOrigin::Synthetic;
        if claude {
            let published = listed.context_window.filter(|_| known);
            let window = codex_claude_code::protocol::window(slug, published);
            model.context_window = Some(window);
            model.max_context_window = known.then_some(window);
        } else if antigravity {
            let window = codex_antigravity::window(slug);
            model.context_window = Some(window);
            model.max_context_window = Some(window);
        } else {
            model.context_window = listed.context_window;
            model.max_context_window = listed.max_context_window;
        }
        // The models manager leaves the tool output of a catalog entry as it is. Skel wrote this
        // one, so it sizes it as a listed model's is: from a window that is known.
        let own = config.model_context_window;
        if (known || own.is_some())
            && let Some(window) = model.context_window
        {
            let most = model.max_context_window.unwrap_or(i64::MAX);
            model.truncation_policy =
                model_info::output_policy_for_window(own.map_or(window, |own| own.min(most)));
        }
        if antigravity {
            // History allows a fifth more than this.
            let most = codex_antigravity::MAX_RESULT_TOKENS * 4;
            model.truncation_policy =
                codex_protocol::openai_models::TruncationPolicyConfig::bytes(most as i64);
        }
        config.model_catalog = Some(codex_protocol::openai_models::ModelsResponse {
            models: vec![model],
        });
    }
    let validated = match route {
        Route::OpenAi => ValidatedRoute::HostedResponses,
        Route::ClaudeCode => ValidatedRoute::ClaudeCode,
        Route::Antigravity => ValidatedRoute::Antigravity,
        Route::ChatGpt => ValidatedRoute::ChatGptSubscription,
        Route::HostedChat => ValidatedRoute::HostedChat,
        Route::CustomResponses => ValidatedRoute::CustomResponses,
        Route::Device(_) => ValidatedRoute::Device,
        Route::Network(_) => ValidatedRoute::Network,
    };
    config
        .model_provider
        .capabilities
        .get_or_insert_default()
        .validated_route = Some(validated);
    config
        .model_providers
        .insert(id.to_owned(), config.model_provider.clone());

    if !first_party {
        for feature in route.disabled_features() {
            config.features.set_enabled(feature, false)?;
            ensure!(
                !config.features.enabled(feature),
                "this machine's policy turns on features.{}, which does not work with this provider",
                feature.key()
            );
        }
        if config.model_provider.is_self_hosted() {
            config.respect_system_proxy = false;
        }
    }
    if nearby(&config.model_provider) == Some(true) {
        let key = match config.model_provider.env_key {
            Some(_) => " and the key",
            None => "",
        };
        config.startup_warnings.push(format!(
            "the model is on {}: anyone on that network can read the conversation{key}",
            skel_events::terms::nearby(true).1
        ));
    }
    config.startup_warnings.extend(shared_key);
    sample(&mut config)?;
    choose_hosts(&mut config)?;
    config.model_images = own_settings(&config)?.images;
    shows(config.model_images, &config.model_provider_id)?;
    config.allow_forced_rm = own_settings(&config)?.allow_forced_rm.unwrap_or(false);
    let open = config.permissions.effective_permission_profile() == PermissionProfile::Disabled;
    let never = config.permissions.approval_policy.value()
        == codex_protocol::protocol::AskForApproval::Never;
    ensure!(!config.allow_forced_rm || open && never, FORCED_RM);
    if config.model_provider.is_self_hosted()
        && let Some(window) = config.model_context_window
    {
        config.startup_warnings.extend(small(window));
        config
            .model_auto_compact_token_limit
            .get_or_insert(leaves_room(window));
    }
    // No Skel endpoint has qualified for overlapping dispatch with streaming.
    config.response_process_mode = ResponseProcessMode::AfterCompleteResponse;
    // Inference credentials must stay out of shell tools on every route.
    let own_key = config.model_provider.env_key.clone();
    let own_key = own_key.filter(|key| !CREDENTIALS.contains(&key.as_str()));
    if let Some(key) = &own_key {
        let _ = crate::alert::OWN_KEY.set(key.clone());
    }
    let shell = &mut config.permissions.shell_environment_policy;
    for token in CREDENTIALS.into_iter().chain(own_key.as_deref()) {
        shell
            .exclude
            .push(EnvironmentVariablePattern::new_case_insensitive(token));
        shell
            .r#set
            .retain(|key, _| !key.eq_ignore_ascii_case(token));
    }
    // So must the key of another profile, which may be exported beside this one's. These come
    // last: see `recorded_excludes`.
    let others = named_keys(&home).into_iter().filter(|other| {
        !own_key
            .as_ref()
            .is_some_and(|own| own.eq_ignore_ascii_case(other))
    });
    shell
        .exclude
        .extend(others.map(|key| EnvironmentVariablePattern::new_case_insensitive(&key)));
    let may = keep_secrets(&mut config, dirs::home_dir().as_deref())?;
    *MAY_READ.write().unwrap_or_else(PoisonError::into_inner) = may;
    if chatgpt {
        let policy = config.permissions.file_system_sandbox_policy();
        let auth_dir = home.join("chatgpt-auth");
        for path in [
            auth_dir.clone(),
            auth_dir.join("siwc.json"),
            auth_dir.join("auth.json"),
        ] {
            ensure!(
                !policy.can_read_local_path_with_cwd(path.as_path(), config.cwd.as_path()),
                "with a ChatGPT plan, the profile must keep commands from reading chatgpt-auth in the Skel home. Use the permissions in docs/skel/chatgpt.config.toml in Skel's source"
            );
        }
        ensure!(
            config.cli_auth_credentials_store_mode == codex_login::AuthCredentialsStoreMode::File,
            "with a ChatGPT plan, the profile needs cli_auth_credentials_store = \"file\""
        );
    }
    if claude {
        // Claude Code keeps its login under these paths on Linux.
        let user = dirs::home_dir().context("could not find your home folder")?;
        let mut paths = vec![
            user.join(".claude"),
            user.join(".claude/.credentials.json"),
            user.join(".claude.json"),
        ];
        if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR") {
            let dir = config.cwd.join(dir).to_path_buf();
            paths.push(dir.join(".credentials.json"));
            paths.push(dir);
        }
        let policy = config.permissions.file_system_sandbox_policy();
        for path in paths {
            // The policy matches lexically. A linked home has two spellings.
            let resolved = resolve_missing(&path).unwrap_or_else(|_| path.clone());
            for path in [path, resolved] {
                ensure!(
                    !policy.can_read_local_path_with_cwd(path.as_path(), config.cwd.as_path()),
                    "Claude Code requires a filesystem policy excluding its login in ~/.claude: use the permissions in docs/skel/claude.config.toml in Skel's source, and start Skel in a project's folder, not in your home folder"
                );
            }
        }
    }
    if antigravity {
        // Its settings and, without a keyring, its login.
        let own = dirs::home_dir().context("could not find your home folder")?;
        let own = own.join(".gemini");
        let resolved = resolve_missing(&own).unwrap_or_else(|_| own.clone());
        let policy = config.permissions.file_system_sandbox_policy();
        for path in [own, resolved] {
            ensure!(
                !policy.can_read_local_path_with_cwd(path.as_path(), config.cwd.as_path()),
                "Antigravity requires a filesystem policy excluding its login in ~/.gemini: use the permissions in docs/skel/antigravity.config.toml in Skel's source, and start Skel in a project's folder, not in your home folder"
            );
        }
    }
    protect_home(&mut config, &home, codex_sandboxing::read_only_folders())?;
    config.mcp_servers.set(Default::default())?;
    // Nor one that the settings on another machine name, where commands may run.
    config.ignore_environment_mcp_servers = true;
    // A server gets calls of its tools, in the newest protocol that it speaks, and nothing else.
    config.mcp_tools_only = true;
    // The first request waits until each one is ready or has failed, as a run without the tools that
    // it was given is worth less than the wait. An old server takes ten seconds to be known as one.
    config.mcp_optional_startup_grace = std::time::Duration::ZERO;
    config.web_search_mode.set(WebSearchMode::Disabled)?;
    config.web_search_mode_was_explicit = true;
    config.agents_enabled = false;
    config.experimental_request_user_input_enabled = false;
    config.update_plan_enabled = false;
    // Catalog entries can select Code Mode, which Skel does not run.
    config.direct_tools = true;
    // Declared rather than typed as a shell command, so the model need not
    // quote a heredoc. The shell form is still intercepted and verified.
    config.declare_apply_patch = true;
    config.analytics_enabled = Some(false);
    config.notify = None;
    for feature in [
        Feature::Apps,
        Feature::Plugins,
        Feature::CodexHooks,
        Feature::PluginHooks,
        Feature::SkillMcpDependencyInstall,
        Feature::MultiAgentV2,
        Feature::ToolSuggest,
        Feature::Goals,
        Feature::ViewImage,
        Feature::ImageGeneration,
        Feature::BrowserUse,
        Feature::ComputerUse,
        Feature::CodeMode,
        Feature::CodeModeOnly,
        Feature::CodeModePrewarm,
    ] {
        config.features.set_enabled(feature, false)?;
    }
    // The one way of Core's to ask about the tool of a server that Skel answers.
    config
        .features
        .set_enabled(Feature::ToolCallMcpElicitation, true)?;
    // Managed policy can pin a feature on without an entry in the profile.
    for feature in config.features.get().enabled_features() {
        ensure!(
            supported(feature),
            "this machine's policy turns on features.{}, which Skel does not support",
            feature.key()
        );
    }
    // Nothing here shows the model what is in Codex's skill folders, so skip the
    // scan of them that Core otherwise runs at session start and before every
    // turn. This is set after the check above because a profile cannot ask for it.
    config
        .features
        .set_enabled(Feature::SkipHostSkillDiscovery, true)?;
    ensure!(
        !config.bundled_skills_enabled()
            && config.features.enabled(Feature::SkipHostSkillDiscovery),
        "this machine's policy requires Codex's skills, which Skel does not have"
    );
    // `from_step` is an argument of the `checkpoint` tool and reads its step
    // numbers off the meter, so it has nothing to work with on its own.
    ensure!(
        !config.features.enabled(Feature::SkelFromStep)
            || config.features.enabled(Feature::SkelCheckpoint),
        "features.{} needs features.{}",
        Feature::SkelFromStep.key(),
        Feature::SkelCheckpoint.key()
    );
    let ignored = ignored(base, &config);
    if !ignored.is_empty() {
        config.startup_warnings.push(format!(
            "these settings do nothing in Skel: {}",
            skel_events::one_row(&ignored.join(", "))
        ));
    }
    if ignored.iter().any(|own| own.starts_with("mcp_servers.")) {
        let folder = home.join("extensions/mcp");
        config.startup_warnings.push(format!(
            "Skel gets MCP servers from extensions, which you approve. To use one, give it a folder of its own in {}",
            skel_events::one_row(&folder.to_string_lossy())
        ));
    }
    Ok(config)
}

/// Elsewhere it would do nothing: somebody is asked, or the sandbox stays the reason to refuse it.
const FORCED_RM: &str = "[skel] allow_forced_rm works only with sandbox_mode = \"danger-full-access\" and approval_policy = \"never\". Set both, or remove it";

/// Refuses pictures where nothing would show them.
fn shows(images: Option<bool>, provider: &str) -> anyhow::Result<()> {
    ensure!(
        images != Some(true) || ![CLAUDE, ANTIGRAVITY].contains(&provider),
        "[skel] images: Skel cannot show pictures with a Claude or Antigravity plan. Remove it from this profile"
    );
    Ok(())
}

/// Takes `[skel.sampling]` of the user's own files into the requests.
fn sample(config: &mut Config) -> anyhow::Result<()> {
    let Some(own) = own_settings(config)?.sampling else {
        return Ok(());
    };
    let provider = &config.model_provider;
    let (options, temperature) = sampling(
        &own,
        provider.is_self_hosted(),
        provider.wire_api,
        config.responses_temperature,
    )?;
    config.responses_temperature = temperature;
    config.server_options = options;
    Ok(())
}

/// What `own` puts into the requests over `wire`, and the temperature of Responses, which the profile
/// can also have set by itself.
fn sampling(
    own: &SkelSampling,
    self_hosted: bool,
    wire: WireApi,
    temperature: Option<f64>,
) -> anyhow::Result<(codex_api::ServerOptions, Option<f64>)> {
    ensure!(
        self_hosted,
        "[skel.sampling] works only with a server on this machine or your network. Remove it from a profile for a hosted service"
    );
    let within = |name: &str, value: Option<f64>, least: f64, most: f64| {
        ensure!(
            value.is_none_or(|value| (least..=most).contains(&value)),
            "skel.sampling.{name} takes a number from {least} to {most}"
        );
        Ok(value)
    };
    let mut options = codex_api::ServerOptions {
        temperature: within("temperature", own.temperature, 0.0, 2.0)?,
        top_p: within("top_p", own.top_p, 0.0, 1.0)?,
        top_k: own.top_k,
        min_p: within("min_p", own.min_p, 0.0, 1.0)?,
        presence_penalty: within("presence_penalty", own.presence_penalty, -2.0, 2.0)?,
        frequency_penalty: within("frequency_penalty", own.frequency_penalty, -2.0, 2.0)?,
        repeat_penalty: within("repeat_penalty", own.repeat_penalty, 0.0, 2.0)?,
        chat_template_kwargs: own
            .thinking
            .map(|enable_thinking| codex_api::TemplateOptions { enable_thinking }),
        ..Default::default()
    };
    if wire != WireApi::Responses {
        return Ok((options, temperature));
    }
    let own = options.temperature.take();
    ensure!(
        own.is_none() || temperature.is_none(),
        "the temperature is set in both [skel.sampling] and [responses]. Remove one of them"
    );
    Ok((options, temperature.or(own)))
}

/// Takes `[skel.openrouter]` of the user's own files into the requests.
fn choose_hosts(config: &mut Config) -> anyhow::Result<()> {
    if let Some(own) = own_settings(config)?.openrouter {
        let router = config.model_provider.is_openrouter();
        config.server_options.provider = Some(hosts(own, router)?);
    }
    Ok(())
}

/// The companies that `own` names for OpenRouter, which is asked only if the profile is for it.
fn hosts(own: SkelOpenRouter, router: bool) -> anyhow::Result<codex_api::HostChoice> {
    ensure!(
        router,
        "[skel.openrouter] works only with a base_url at openrouter.ai. Remove it from this profile"
    );
    let named = |key: &str, names: Option<Vec<String>>| {
        let Some(names) = names else {
            return Ok(Vec::new());
        };
        ensure!(
            !names.is_empty(),
            "skel.openrouter.{key} names nobody. Add a name, or remove it"
        );
        for name in &names {
            let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_./".contains(c);
            ensure!(
                !name.is_empty() && name.chars().all(fits),
                "skel.openrouter.{key}: {name:?} is not a name that OpenRouter gives a provider, such as \"moonshotai\""
            );
        }
        Ok(names)
    };
    let choice = codex_api::HostChoice {
        only: named("only", own.only)?,
        ignore: named("ignore", own.ignore)?,
    };
    ensure!(
        choice != codex_api::HostChoice::default(),
        "[skel.openrouter] is empty. Set only or ignore, or remove it"
    );
    if let Some(both) = choice.only.iter().find(|name| choice.ignore.contains(name)) {
        bail!(
            "[skel.openrouter] names {both:?} in both only and ignore. Remove it from one of them"
        );
    }
    Ok(choice)
}

/// What the person should know if their own server runs the model with another context than the
/// profile says. It is asked as each session starts, since a server is often started again.
pub(crate) async fn context_there(config: &Config) -> Option<String> {
    let provider = &config.model_provider;
    let base = provider.base_url.as_deref()?;
    let model = config.model.as_deref()?;
    if !provider.is_self_hosted() || !self_hosted(base) {
        return None;
    }
    let there = crate::init::context(base, model).await?;
    context_differs(there, config.model_context_window)
}

fn context_differs(there: i64, window: Option<i64>) -> Option<String> {
    let set = format!("Set model_context_window = {there} in the profile");
    match window {
        Some(window) if window > there => Some(format!(
            "the server runs the model with a context window of {there} tokens, but the profile says \
             {window}. A session longer than that can fail or lose its beginning. {set}, or restart \
             the server with a larger one"
        )),
        Some(_) => None,
        None => Some(format!(
            "the server runs the model with a context window of {there} tokens, but the profile sets \
             none, so Skel may assume another size. {set}"
        )),
    }
}

/// The least context that a session is any use with: Skel's instructions and tools take a third of it.
pub(crate) const SMALL_WINDOW: i64 = 8_192;

/// What the person should know of a context of so many tokens.
pub(crate) fn small(window: i64) -> Option<String> {
    (window < SMALL_WINDOW).then(|| {
        format!(
            "a context window of {window} tokens is too small for much work. Skel's instructions and \
             tools fill a large part of it, and Skel has to compact again and again. Start the server \
             with {SMALL_WINDOW} or more, preferably 32768"
        )
    })
}

/// The tokens at which older context is replaced on the user's own server, where the profile does
/// not say: what is left has to hold an answer. A tenth of a small window is a few lines.
pub(crate) fn leaves_room(window: i64) -> i64 {
    const ANSWER: i64 = 4_096;
    (window - ANSWER.min(window / 4)).min(window * 9 / 10)
}

/// The settings in the user's own files, `own`, that ask for something which [`load`] left out of
/// `config`. One that only turns such a thing off gets what it asks for.
fn ignored(own: &ConfigToml, config: &Config) -> Vec<String> {
    let mut names = vec![];
    let servers = own.mcp_servers.iter().filter(|(_, server)| server.enabled);
    names.extend(servers.map(|(name, _)| format!("mcp_servers.{name}")));
    let plugins = own.plugins.plugins.iter();
    let plugins = plugins.filter(|(_, plugin)| plugin.enabled != Some(false));
    names.extend(plugins.map(|(name, _)| format!("plugins.{name}")));
    let variables = own.shell_environment_policy.r#set.iter().flatten();
    let kept = &config.permissions.shell_environment_policy.r#set;
    let variables = variables.filter(|(name, _)| !kept.contains_key(*name));
    names.extend(variables.map(|(name, _)| format!("shell_environment_policy.set.{name}")));
    let features = match &own.features {
        Some(features) => features.entries(),
        None => Default::default(),
    };
    let features = features.iter().filter(|(key, on)| {
        // Multi-agent tools have a switch of their own, which is off.
        let off = |feature| feature == Feature::Collab || !config.features.enabled(feature);
        **on && feature_for_key(key).is_some_and(|own| !OPTIONAL.contains(&own) && off(own))
    });
    names.extend(features.map(|(key, _)| format!("features.{key}")));

    let search = own
        .web_search
        .is_some_and(|own| own != WebSearchMode::Disabled);
    let tools = own.tools.as_ref();
    let agents = own.agents.as_ref().is_some_and(|own| {
        own.enabled == Some(true)
            || own.max_concurrent_threads_per_session.is_some()
            || own.max_depth.is_some()
            || own.default_subagent_model.is_some()
            || own.default_subagent_reasoning_effort.is_some()
            || !own.roles.is_empty()
    });
    let apps = own.apps.as_ref().is_some_and(|own| {
        own.default.as_ref().is_some_and(|own| own.enabled)
            || own.apps.values().any(|app| app.enabled)
    });
    let suggests = own.tool_suggest.as_ref();
    let suggests = suggests.is_some_and(|own| !own.discoverables.is_empty());
    let skills = own.skills.as_ref().is_some_and(|own| {
        own.bundled.as_ref().is_some_and(|bundled| bundled.enabled)
            || own.include_instructions == Some(true)
            || own.config.iter().any(|skill| skill.enabled)
    });
    let streams = own.responses.as_ref().and_then(|own| own.process_mode)
        == Some(ResponseProcessMode::Streaming);
    for (name, set) in [
        (
            "notify",
            own.notify.as_ref().is_some_and(|own| !own.is_empty()),
        ),
        (
            "hooks",
            own.hooks.as_ref().is_some_and(|own| !own.events.is_empty()),
        ),
        ("apps", apps),
        ("marketplaces", !own.marketplaces.is_empty()),
        ("goals", own.goals.is_some()),
        ("tool_suggest", suggests),
        ("browser_use", own.browser_use.is_some()),
        ("computer_use", own.computer_use.is_some()),
        ("agents", agents),
        ("skills", skills),
        ("web_search", search),
        (
            "tools.web_search",
            own.web_search != Some(WebSearchMode::Disabled)
                && tools.is_some_and(|own| own.web_search.is_some()),
        ),
        (
            "tools.update_plan",
            tools.is_some_and(|own| own.update_plan.as_ref().is_some_and(|own| own.enabled)),
        ),
        (
            "tools.experimental_request_user_input",
            tools.is_some_and(|own| {
                let asks = own.experimental_request_user_input.as_ref();
                asks.is_some_and(|own| own.enabled)
            }),
        ),
        ("responses.process_mode", streams),
        (
            "analytics",
            own.analytics
                .as_ref()
                .is_some_and(|own| own.enabled == Some(true)),
        ),
    ] {
        if set {
            names.push(name.to_string());
        }
    }
    names.sort();
    names
}

/// The effort that `profile` and the settings around it name now.
pub async fn effort(
    home: &AbsolutePathBuf,
    profile: &ProfileV2Name,
    cwd: &Path,
) -> anyhow::Result<Option<String>> {
    let loaded = load_config_toml_with_layer_stack(
        home,
        Some(&AbsolutePathBuf::from_absolute_path(cwd)?),
        vec![],
        ConfigLoadOptions {
            loader_overrides: LoaderOverrides {
                user_config_path: Some(resolve_profile_v2_config_path(home, profile)),
                user_config_profile: Some(profile.clone()),
                ignore_project_mcp_servers: true,
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .await?;
    let effort = loaded.config_toml.model_reasoning_effort;
    Ok(effort.map(|effort| effort.to_string()))
}

/// The profiles there are in `home`, by name.
pub fn profile_names(home: &Path) -> Vec<ProfileV2Name> {
    profiles_at(home, Path::is_file)
}

/// The names of the profiles in `home` whose path is `wanted`.
fn profiles_at(home: &Path, wanted: fn(&Path) -> bool) -> Vec<ProfileV2Name> {
    let files = std::fs::read_dir(home).into_iter().flatten().flatten();
    let names = files
        .filter(|file| wanted(&file.path()))
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            name.strip_suffix(".config.toml")?.parse().ok()
        });
    let mut names: Vec<ProfileV2Name> = names.collect();
    names.sort_by_key(ToString::to_string);
    names
}

/// A key variable that a provider in the Skel home names, and the server it is for.
struct NamedKey {
    file: String,
    provider: String,
    key: String,
    base_url: Option<String>,
}

/// The key variables that the providers of every profile in `home` name, and the files that are not
/// TOML, with the text of each that could be read at all. As when it runs, a profile takes from
/// `config.toml` what its own table leaves out.
fn key_providers(home: &Path) -> (Vec<NamedKey>, Vec<(String, Option<String>)>) {
    let (mut named, mut unread) = (Vec::new(), Vec::new());
    let mut read = |file: String| {
        let path = home.join(&file);
        let text = match std::fs::read_to_string(&path) {
            // A link that leads nowhere is a file that cannot be read now, not one that is absent.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => {
                Some(String::new())
            }
            text => text.ok(),
        };
        let settings = text.as_deref().and_then(|text| text.parse().ok());
        let settings = settings.map(TomlValue::Table);
        if settings.is_none() {
            unread.push((file.clone(), text));
        }
        let providers = settings.as_ref().and_then(|all| all.get("model_providers"));
        let providers = providers.and_then(TomlValue::as_table).cloned();
        (file, providers.unwrap_or_default())
    };
    let shared = read("config.toml".to_string());
    let profiles = profiles_at(home, |path| path.is_file() || path.is_symlink());
    let profiles: Vec<_> = profiles
        .into_iter()
        .map(|name| read(format!("{name}.config.toml")))
        .collect();
    for (file, providers) in profiles.iter().chain([&shared]) {
        for (id, provider) in providers {
            let field = |name: &str| {
                let inherited = || shared.1.get(id)?.get(name);
                let value = provider.get(name).or_else(inherited)?;
                value.as_str().map(str::to_owned)
            };
            if let Some(key) = field("env_key") {
                named.push(NamedKey {
                    file: file.clone(),
                    provider: id.clone(),
                    key,
                    base_url: field("base_url"),
                });
            }
        }
    }
    (named, unread)
}

/// The variables that the providers of every profile in `home` take their keys from, besides
/// `CREDENTIALS`. A file that cannot be read names none.
pub(crate) fn named_keys(home: &Path) -> BTreeSet<String> {
    let named = key_providers(home).0.into_iter().map(|named| named.key);
    named.filter(|key| own_name(key)).collect()
}

/// Keeps a key with the server it is for. A server of the user's own is refused a variable that
/// the home also names for another host. A hosted service may have two hosts, so there it is a
/// warning, which this returns. Ports are not compared: the servers of one machine may share a
/// key, and every name of this device is one host.
fn check_key_owner(
    home: &Path,
    id: &str,
    provider: &ModelProviderInfo,
    route: Route,
) -> anyhow::Result<Option<String>> {
    let (Some(key), Some(url)) = (&provider.env_key, &provider.base_url) else {
        return Ok(None);
    };
    let host = |url: &str| {
        let url = url::Url::parse(url).ok()?;
        match on_this_device(&url) {
            true => Some("localhost".to_string()),
            false => url.host_str().map(str::to_owned),
        }
    };
    // The host and port alone, since the rest of another provider's address may hold a secret.
    let address = |url: &str| {
        let url = url::Url::parse(url).ok()?;
        let port = url.port().map_or(String::new(), |port| format!(":{port}"));
        Some(format!("{}{port}", url.host_str()?))
    };
    let (named, unread) = key_providers(home);
    let mut others = named.iter().filter(|other| {
        other.key.eq_ignore_ascii_case(key)
            && match &other.base_url {
                Some(other) => host(other) != host(url),
                // Without an address it is anyone's, unless the selected provider inherits it.
                None => other.provider != id || other.file != "config.toml",
            }
    });
    let owner = |other: &NamedKey| other.base_url.as_deref().and_then(address);
    if !matches!(route, Route::Device(_) | Route::Network(_)) {
        let other = others.find_map(|other| Some((other, owner(other)?)));
        return Ok(other.zip(address(url)).map(|((other, there), here)| {
            format!(
                "this profile sends {key} to {here}, but {} uses it for {there}. If these are \
                 different companies, give each its own variable",
                other.file
            )
        }));
    }
    if let Some(other) = others.next() {
        bail!(
            "env_key is {key}, which {} already uses for {}. Give this server its own variable, or \
             remove env_key if it needs no key",
            other.file,
            owner(other).unwrap_or_else(|| format!("{} without a valid base_url", other.provider))
        );
    }
    // A broken profile stops no other one, unless this variable is in it.
    let word = key.to_ascii_lowercase();
    let may_name = |text: &String| text.to_ascii_lowercase().contains(&word);
    let mut unread = unread.into_iter();
    if let Some((file, text)) = unread.find(|(_, text)| text.as_ref().is_none_or(may_name)) {
        // Without its text, no variable is known to be this server's own.
        let rename = text.map_or("", |_| ", or give this server its own variable");
        bail!(
            "Skel cannot read {file}, which may use {key} for another server. Fix that file, or \
             move it out of the Skel home{rename}"
        );
    }
    Ok(None)
}

/// The variables kept from commands that a session's record holds. The keys of other profiles are
/// not among them, so that a profile added later does not stop the session from resuming.
pub(crate) fn recorded_excludes(config: &Config) -> &[EnvironmentVariablePattern] {
    let exclude = &config.permissions.shell_environment_policy.exclude;
    let last = CREDENTIALS[CREDENTIALS.len() - 1];
    let Some(fixed) = exclude.iter().rposition(|own| own.pattern() == last) else {
        return exclude;
    };
    let own = config.model_provider.env_key.as_deref();
    let own = own.is_some_and(|key| !CREDENTIALS.contains(&key));
    &exclude[..=fixed + usize::from(own)]
}

/// The settings of `profile` as its files say them, without a project's and without the checks of a
/// session's start.
pub async fn peek(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<ConfigToml> {
    Ok(peek_with(home, profile).await?.0)
}

/// The same, with `[skel]` of the user's own files.
async fn peek_with(
    home: &AbsolutePathBuf,
    profile: &ProfileV2Name,
) -> anyhow::Result<(ConfigToml, SkelToml)> {
    let options = ConfigLoadOptions {
        loader_overrides: LoaderOverrides {
            user_config_path: Some(resolve_profile_v2_config_path(home, profile)),
            user_config_profile: Some(profile.clone()),
            ignore_project_config: true,
            ..Default::default()
        },
        strict_config: true,
        ..Default::default()
    };
    let loaded = load_config_toml_with_layer_stack(home, None, vec![], options).await?;
    let own = skel_table(loaded.config_layer_stack.effective_user_config().as_ref())?;
    Ok((loaded.config_toml, own))
}

/// `default_profile` under `[skel]` in the `config.toml` of `home`: the profile of a run that names
/// none. No profile is loaded for it, so only that file can say it, and no project's.
pub async fn default_profile(home: &AbsolutePathBuf) -> anyhow::Result<Option<String>> {
    let options = ConfigLoadOptions {
        loader_overrides: LoaderOverrides {
            ignore_project_config: true,
            ..Default::default()
        },
        strict_config: true,
        ..Default::default()
    };
    let loaded = load_config_toml_with_layer_stack(home, None, vec![], options).await?;
    let user = loaded.config_layer_stack.effective_user_config();
    Ok(skel_table(user.as_ref())?.default_profile)
}

/// Whether the server of `profile` is on this device or the user's own network. Any other is a hosted
/// service, which can cost money.
pub async fn on_device(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<bool> {
    let own = peek(home, profile).await?;
    let id = own.model_provider.as_deref().context(NO_PROVIDER)?;
    let route = Route::select(id, &own)?;
    Ok(matches!(route, Route::Device(_) | Route::Network(_)))
}

/// A profile that a start would take, as far as its files alone say.
pub struct Checked {
    pub settings: ConfigToml,
    /// Whether its server is on this device or the user's own network.
    pub self_hosted: bool,
    /// What a start would warn of: its key also goes to another host.
    pub shared_key: Option<String>,
}

/// Checks the settings of `profile` as a start does, and starts nothing. It looks at no project and
/// no login.
pub async fn check(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<Checked> {
    has_profile(home, profile)?;
    let (settings, own) = peek_with(home, profile).await?;
    let id = settings.model_provider.as_deref().context(NO_PROVIDER)?;
    ensure!(
        settings
            .model
            .as_ref()
            .is_some_and(|model| !model.trim().is_empty()),
        "{NO_MODEL}"
    );
    let route = Route::select(id, &settings)?;
    route.validate_settings(&settings)?;
    let shared_key = match settings.model_providers.get(id) {
        Some(provider) => check_key_owner(home, id, provider, route)?,
        None => None,
    };
    let self_hosted = matches!(route, Route::Device(_) | Route::Network(_));
    check_values(&settings, &own, self_hosted, home)?;
    Ok(Checked {
        self_hosted,
        shared_key,
        settings,
    })
}

/// Checks the values of `settings` and of `own`, the user's `[skel]`, that a start would refuse.
fn check_values(
    settings: &ConfigToml,
    own: &SkelToml,
    self_hosted: bool,
    home: &Path,
) -> anyhow::Result<()> {
    let temperature = settings.responses.as_ref().and_then(|own| own.temperature);
    ensure!(
        temperature.is_none_or(|own| (0.0..=2.0).contains(&own)),
        "responses.temperature takes a number from 0 to 2"
    );
    if let Some(sampled) = &own.sampling {
        let wire = own_provider(settings).map_or(WireApi::Responses, |own| own.wire_api);
        sampling(sampled, self_hosted, wire, temperature)?;
    }
    if let Some(own) = &own.openrouter {
        let router = own_provider(settings).is_some_and(ModelProviderInfo::is_openrouter);
        hosts(own.clone(), router)?;
    }
    shows(
        own.images,
        settings.model_provider.as_deref().unwrap_or_default(),
    )?;
    let (asked, price) = limits(own);
    crate::budget::Budget::new(asked, price)?;
    if let Some(sites) = &own.sites {
        crate::network::checked(sites)?;
    }
    let may = own.commands_may_see.as_deref().unwrap_or_default();
    may_see(may, home, dirs::home_dir().as_deref())?;
    Ok(())
}

/// The provider of `profile`, before anything is started for it.
pub async fn provider(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<String> {
    has_profile(home, profile)?;
    let own = peek(home, profile).await?;
    own.model_provider.context(NO_PROVIDER)
}

/// The provider that a profile with the settings `own` names, where they say what it is.
pub fn own_provider(own: &ConfigToml) -> Option<&ModelProviderInfo> {
    own.model_providers.get(own.model_provider.as_deref()?)
}

/// The variable that a profile with the settings `own` wants its key in, if that is not set.
pub fn missing_key(own: &ConfigToml) -> Option<String> {
    let key = own_provider(own).and_then(|provider| provider.env_key.clone());
    let is_set = |key: &String| std::env::var(key).is_ok_and(|own| !own.trim().is_empty());
    key.filter(|key| !is_set(key))
}

/// The profiles there are in `home`, for someone who named none of them.
pub fn profiles(home: &Path) -> String {
    listed(&profile_names(home), home)
}

/// See [`profiles`]. `names` are those of `home`.
pub fn listed(names: &[ProfileV2Name], home: &Path) -> String {
    let names: Vec<String> = names.iter().map(ToString::to_string).collect();
    match names.is_empty() {
        true => format!(
            ". A profile names the model and its provider. If a model server runs on this machine, \
             skel init writes one for it. For another provider, write {}/NAME.config.toml: see \
             docs/skel/routes.md in Skel's source",
            home.display()
        ),
        false => format!(". There are: {}", names.join(", ")),
    }
}

/// Fails unless `profile` has a file in `home`.
pub fn has_profile(home: &AbsolutePathBuf, profile: &ProfileV2Name) -> anyhow::Result<()> {
    let path = resolve_profile_v2_config_path(home, profile);
    ensure!(
        path.is_file(),
        "missing profile {}{}",
        path.display(),
        profiles(home)
    );
    Ok(())
}

/// Messages of a resumed session that are shown again, unless the user says otherwise.
const EARLIER: usize = 12;

/// What the user's own files say of Skel itself, under `[skel]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub alert: Option<AlertCommand>,
    /// Messages of a resumed session that are shown again.
    pub earlier: usize,
    /// Whether sandboxed commands may use Unix sockets.
    pub unix_sockets: bool,
    /// The colours of the terminal interface.
    pub theme: SkelTheme,
    /// Whether the model is offered the skills that the person approved.
    pub skills: bool,
    /// Whether a turn keeps the computer awake.
    pub awake: bool,
}

/// Reads `[skel]` from the user's layers alone. The loader already drops it from a project's file,
/// and a project must not name a command in any other way either.
pub fn settings(config: &Config) -> anyhow::Result<Settings> {
    let own = own_settings(config)?;
    Ok(Settings {
        unix_sockets: own.allow_unix_sockets.unwrap_or(false),
        alert: own
            .alert_command
            .map(|command| AlertCommand::new(command, config.codex_home.to_path_buf()))
            .transpose()?,
        earlier: own.earlier_messages.unwrap_or(EARLIER),
        theme: own.theme.unwrap_or_default(),
        awake: own.keep_awake.unwrap_or(true),
        // What reads them is one of Skel's own tools, so it goes with them.
        skills: own.skills.unwrap_or(false) && config.features.enabled(Feature::SkelTools),
    })
}

pub(crate) fn own_settings(config: &Config) -> anyhow::Result<SkelToml> {
    skel_table(config.config_layer_stack.effective_user_config().as_ref())
}

/// `[skel]` of the user's own files, merged as `user`.
fn skel_table(user: Option<&codex_config::TomlValue>) -> anyhow::Result<SkelToml> {
    match user.and_then(|user| user.get("skel")) {
        Some(own) => own
            .clone()
            .try_into()
            .context("could not read [skel] in your settings"),
        None => Ok(SkelToml::default()),
    }
}

/// The ceilings that the user's own files give a session, and what its model costs. A project
/// names neither: it could lift a ceiling, or count money at a price of nothing.
pub(crate) fn ceilings(
    config: &Config,
) -> anyhow::Result<(crate::budget::Asked, Option<SkelPrice>)> {
    Ok(limits(&own_settings(config)?))
}

fn limits(own: &SkelToml) -> (crate::budget::Asked, Option<SkelPrice>) {
    let asked = crate::budget::Asked {
        requests: own.max_requests,
        tokens: own.max_tokens,
        spend: own.max_spend,
    };
    (asked, own.price)
}

/// The tools of MCP servers, as `SERVER/TOOL`, that the user's own files let a run call where nobody
/// can be asked. A project names none, and neither does the extension that has the server.
pub(crate) fn mcp_unattended(config: &Config) -> anyhow::Result<BTreeSet<String>> {
    let named = own_settings(config)?.mcp_unattended.unwrap_or_default();
    for name in &named {
        let fits = |(server, tool): (&str, &str)| !server.is_empty() && !tool.is_empty();
        ensure!(
            name.split_once('/').is_some_and(fits),
            "[skel] mcp_unattended: {name:?} must have the form SERVER/TOOL"
        );
    }
    Ok(named.into_iter().collect())
}

/// See [`Settings::unix_sockets`].
pub(crate) fn allows_unix_sockets(config: &Config) -> anyhow::Result<bool> {
    Ok(own_settings(config)?.allow_unix_sockets.unwrap_or(false))
}

/// A `.codex` folder of the project whose settings apply. An untrusted project has none.
struct Project {
    folder: AbsolutePathBuf,
    settings: TomlValue,
}

impl Project {
    /// The folder closest to the working directory, which wins, comes last.
    fn all(stack: &ConfigLayerStack) -> Vec<Self> {
        stack
            .layers_low_to_high()
            .filter(|layer| matches!(layer.name, ConfigLayerSource::Project { .. }))
            .filter_map(|layer| {
                Some(Self {
                    folder: layer.config_folder()?,
                    settings: layer.config.clone(),
                })
            })
            .collect()
    }

    /// Its settings by name, with each feature on its own.
    fn named(&self) -> Vec<(String, &TomlValue)> {
        let mut named = vec![];
        for (key, value) in self.settings.as_table().into_iter().flatten() {
            match value.as_table() {
                Some(features) if key == "features" => named.extend(
                    features
                        .iter()
                        .map(|(key, value)| (format!("features.{key}"), value)),
                ),
                _ => named.push((key.clone(), value)),
            }
        }
        named
    }

    /// Its files with command rules, or the folder of them when that cannot be read.
    fn rules(&self) -> Vec<PathBuf> {
        let folder = self.folder.join("rules").to_path_buf();
        match std::fs::read_dir(&folder) {
            Ok(entries) => {
                let mut files: Vec<PathBuf> = entries
                    .map(|entry| entry.map_or_else(|_| folder.clone(), |entry| entry.path()))
                    .filter(|path| {
                        *path == folder || path.extension().is_some_and(|ext| ext == "rules")
                    })
                    .collect();
                files.sort();
                files
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                vec![]
            }
            Err(_) => vec![folder],
        }
    }
}

/// Whether a project keeps this setting when its others are left out.
fn is_kept(name: &str) -> bool {
    match name.strip_prefix("features.") {
        Some(feature) => OWN.iter().any(|own| own.key() == feature),
        None => KEPT.contains(&name),
    }
}

/// The settings of `projects` that [`is_kept`] lets through. The closest folder wins.
fn kept_settings(projects: &[Project]) -> Vec<(String, TomlValue)> {
    let mut kept = BTreeMap::new();
    for (name, value) in projects.iter().flat_map(Project::named) {
        if is_kept(&name) {
            codex_config::merge_toml_values(
                kept.entry(name).or_insert_with(|| value.clone()),
                value,
            );
        }
    }
    kept.into_iter().collect()
}

/// Whether `project` certainly allows nothing that `user` refuses. It may drop
/// all write access, turn the network off, or restrict a user without a
/// sandbox. Dropping only some writable folders does not count: each one
/// protects its own `.codex`, which a wider folder around it would not.
pub(crate) fn is_stricter(project: &PermissionProfile, user: &PermissionProfile) -> bool {
    let (
        PermissionProfile::Managed { .. },
        PermissionProfile::Managed { .. } | PermissionProfile::Disabled,
    ) = (project, user)
    else {
        return false;
    };
    if matches!(user, PermissionProfile::Disabled) {
        return true;
    }
    if project.network_sandbox_policy().is_enabled() && !user.network_sandbox_policy().is_enabled()
    {
        return false;
    }
    let project = project.file_system_sandbox_policy();
    let user = user.file_system_sandbox_policy();
    // Without write grants, dropping a read rule cannot uncover a writable
    // folder. Dropping a deny rule could uncover a readable one.
    project == user
        || project.kind == user.kind
            && project.glob_scan_max_depth == user.glob_scan_max_depth
            && project
                .entries
                .iter()
                .all(|entry| !entry.access.can_write() && user.entries.contains(entry))
            && user
                .entries
                .iter()
                .all(|entry| entry.access.can_read() || project.entries.contains(entry))
}

/// Whether the project only makes the sandbox stricter. Everything else in the
/// permissions must be equal, since approvals and environments have no plain
/// order.
fn only_tightens_sandbox(config: &Config, own: &Config) -> bool {
    let project = config.permissions.effective_permission_profile();
    // Give both the same sandbox to compare the remaining settings.
    let (mut left, mut right) = (config.permissions.clone(), own.permissions.clone());
    is_stricter(&project, &own.permissions.effective_permission_profile())
        && left.set_permission_profile(project.clone()).is_ok()
        && right.set_permission_profile(project).is_ok()
        && left == right
}

/// Whether the settings outside the permissions that decide what commands may do are the same.
fn same_reviews(config: &Config, own: &Config) -> bool {
    config.approvals_reviewer == own.approvals_reviewer
        && same_features(config.features.get(), own.features.get())
}

/// Whether the project switches no feature but those of [`OWN`], which [`is_kept`] lets through.
/// It compares all of them, since one that is on by default can be what holds a command or the
/// model back.
fn same_features(project: &Features, own: &Features) -> bool {
    let compared = |features: &Features| {
        let mut on = features.enabled_features();
        on.retain(|feature| !OWN.contains(feature));
        on
    };
    compared(project) == compared(own)
}

/// Why a project's settings are left out, and which. `None` if they apply.
///
/// Codex lets a trusted project choose its sandbox, approvals and rules, and loads them from
/// every `.codex` folder down to the working directory. Skel deliberately does not: commands can
/// write such a folder below the top of a checkout, and a pull can bring one, so it could free the
/// next run from its sandbox. One that is certainly stricter applies. `own` is the same
/// configuration without the project. Comparing the two results covers every setting that reaches
/// them. What is left out is all but a few settings known to be harmless, so nothing that this
/// comparison would have to know of gets through.
fn left_out(built: &std::io::Result<Config>, own: &Config, projects: &[Project]) -> Option<String> {
    let rules: Vec<PathBuf> = projects.iter().flat_map(Project::rules).collect();
    let why = match built {
        Ok(config)
            if !rules.is_empty()
                || !same_reviews(config, own)
                || (config.permissions != own.permissions
                    && !only_tightens_sandbox(config, own)) =>
        {
            "would change what commands may do".to_string()
        }
        Err(err)
            if projects
                .iter()
                .flat_map(Project::named)
                .any(|(name, _)| PERMISSIONS.contains(&name.as_str())) =>
        {
            format!("conflict with yours ({err})")
        }
        _ => return None,
    };
    let mut files = vec![];
    for project in projects {
        let named = project.named().into_iter().map(|(name, _)| name);
        let named: Vec<String> = named.filter(|name| !is_kept(name)).collect();
        if !named.is_empty() {
            let file = project.folder.join("config.toml");
            files.push(format!("{} in {}", named.join(", "), file.display()));
        }
    }
    match rules.as_slice() {
        [] => {}
        [file] => files.push(file.display().to_string()),
        [file, more @ ..] => files.push(format!(
            "{} and {} more with rules",
            file.display(),
            more.len()
        )),
    }
    // A folder or file of the project can have any name.
    Some(skel_events::one_row(&format!(
        "this project's settings {why}, so Skel uses your own permissions and rules. Not applied: \
         {}. To use them, add them to your settings in the Skel home",
        files.join("; ")
    )))
}

/// What counts of a `tool_output_token_limit` that a project may have set: up to `own`, the
/// person's, or up to [`PROJECT_OUTPUT_TOKENS`] if they set none. A larger one costs money with
/// every request.
fn held_output(limit: Option<usize>, own: Option<usize>) -> Option<usize> {
    limit.map(|limit| limit.min(own.unwrap_or(PROJECT_OUTPUT_TOKENS)))
}

/// Hold a project's `tool_output_token_limit` to [`held_output`], and say so.
fn cut_project_output(config: &mut Config, own: Option<usize>) {
    let held = held_output(config.tool_output_token_limit, own);
    if let (Some(limit), Some(most)) = (config.tool_output_token_limit, held)
        && limit > most
    {
        config.tool_output_token_limit = held;
        config.startup_warnings.push(format!(
            "Skel lowered this project's tool_output_token_limit from {limit} to {most}. \
             Only your own settings, in the Skel home, can allow more"
        ));
    }
}

/// Whether the session's sandbox leaves commands nowhere to write.
pub(crate) fn is_read_only(config: &Config) -> bool {
    let policy = config.permissions.file_system_sandbox_policy();
    !policy.has_full_disk_write_access()
        && !policy.entries.iter().any(|entry| entry.access.can_write())
}

/// Keep Skel's home read-only to commands, as Core keeps `.codex`. A writable
/// root such as the user's home, `/tmp` or `$TMPDIR` can contain it, and a
/// command there could rewrite a profile or replace the patch helper.
/// Profiles without a filesystem sandbox already grant everything.
///
/// Every launch holds to the same again, for every one of `homes` and with what the person granted
/// by then. Here it goes on the session's record, and what no launch could keep stops the start.
fn protect_home(
    config: &mut Config,
    home: &AbsolutePathBuf,
    homes: &[PathBuf],
) -> anyhow::Result<()> {
    let profile = config.permissions.permission_profile().clone();
    let (own, network) = profile.to_runtime_permissions();
    if own.has_full_disk_write_access() {
        return Ok(());
    }
    let held = |own_home: &Path| -> anyhow::Result<FileSystemSandboxPolicy> {
        let mut held = own.clone();
        let homes = [own_home.to_path_buf()];
        let cwd = config.cwd.as_path();
        codex_sandboxing::hold_read_only(&mut held, cwd, &homes).map_err(|loose| {
            anyhow::anyhow!(
                "{loose}. That is the Skel home. Remove the link and set SKEL_HOME={}, or work in a \
                 project's folder instead",
                loose.real.display()
            )
        })?;
        // A folder above the home got a rule beside it. One in the home had to give way.
        ensure!(
            held.entries.starts_with(&own.entries),
            "commands could write the Skel home {}. Start Skel in a folder outside it, remove it \
             from writable_roots, or move SKEL_HOME",
            own_home.display()
        );
        Ok(held)
    };
    for other in homes {
        held(other)?;
    }
    // Links come and go, so they are no part of the record, by which a session is resumed.
    let mut paths = homes.to_vec();
    for link in linked(homes) {
        // With those before it, as at a launch: one of them can be the folder that this one is in.
        paths.push(link.clone());
        let mut rules = own.clone();
        let cwd = config.cwd.as_path();
        codex_sandboxing::hold_read_only(&mut rules, cwd, &paths).map_err(|loose| {
            let elsewhere = match loose.how {
                How::Link(_) | How::Missing => ", or work in another folder",
                How::SecondName => "",
            };
            anyhow::anyhow!("{loose}{elsewhere}. Skel reads its settings from there")
        })?;
        ensure!(
            rules.entries.starts_with(&own.entries),
            "{} leads to {}, which commands could change, and Skel reads its settings from there. \
             Start Skel in a folder outside it, or remove it from writable_roots",
            link.display(),
            link.canonicalize()
                .unwrap_or_else(|_| link.clone())
                .display()
        );
    }
    let held = held(home.as_path())?;
    if held == own {
        return Ok(());
    }
    config
        .permissions
        .set_permission_profile(
            PermissionProfile::from_runtime_permissions_with_enforcement(
                profile.enforcement(),
                &held,
                network,
            ),
        )
        .context("could not keep the Skel home read-only")
}

#[cfg(test)]
mod tests {
    use super::EnvironmentVariablePattern;
    use super::Feature;
    use super::FileSystemSandboxPolicy;
    use super::LOGINS;
    use super::PermissionProfile;
    use super::Route;
    use super::SMALL_WINDOW;
    use super::context_differs;
    use super::create_home;
    use super::hidden_names;
    use super::is_stricter;
    use super::keep_secrets;
    use super::leaves_room;
    use super::load;
    use super::logins;
    use super::loopback;
    use super::network_policy;
    use super::private_server;
    use super::small;
    use anyhow::Context;
    use codex_config::ApplicationNetworkRequirementsToml;
    use codex_config::ApplicationRequirementsToml;
    use codex_config::NetworkDomainPermissionToml;
    use codex_config::config_toml::ConfigToml;
    use codex_core_api::AbsolutePathBuf;
    use codex_core_api::Arg0DispatchPaths;
    use codex_core_api::AuthCredentialsStoreMode;
    use codex_model_provider_info::ModelProviderInfo;
    use codex_model_provider_info::ValidatedRoute;
    use codex_model_provider_info::WireApi;
    use codex_protocol::permissions::FileSystemAccessMode;
    use codex_protocol::permissions::FileSystemSandboxEntry;
    use codex_protocol::permissions::NetworkSandboxPolicy;

    #[cfg(unix)]
    #[test]
    fn a_rejected_home_leaves_the_stock_home_alone() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let stock = root.join(".codex");
        symlink(root, root.join("user"))?;
        symlink(stock.join("child"), root.join("dangling"))?;
        // The stock home is missing first, then present and reached by a link.
        for exists in [false, true] {
            if exists {
                std::fs::create_dir(&stock)?;
                symlink(&stock, root.join("link"))?;
            }
            for home in [
                ".codex",
                ".codex/child",
                ".CODEX/child",
                "user/.codex/child",
                "link/child",
                "dangling",
                "dangling/child",
                "missing/../.codex/child",
            ] {
                if home.starts_with("link") && !exists {
                    continue;
                }
                assert!(create_home(&root.join(home), &stock).is_err(), "{home}");
                assert!(!root.join("missing").exists(), "{home}");
                assert_eq!(stock.exists(), exists, "{home}");
                assert!(exists || !root.join(".CODEX").exists(), "{home}");
            }
            let home = create_home(&root.join("user/new/home"), &stock)?;
            assert_eq!(home, root.canonicalize()?.join("new/home"));
            assert!(home.is_dir());
            // It is for the user alone, and one that was there keeps its mode.
            use std::os::unix::fs::PermissionsExt;
            let mode = |home: &std::path::Path| home.metadata().map(|own| own.permissions().mode());
            assert_eq!(mode(&home)? & 0o777, 0o700);
            // So has the folder that the sandbox hides, which has to be there for that.
            let approvals = home.join(crate::extensions::APPROVALS);
            assert_eq!(mode(&approvals)? & 0o777, 0o700);
            std::fs::set_permissions(&home, PermissionsExt::from_mode(0o750))?;
            assert_eq!(create_home(&home, &stock)?, home);
            assert_eq!(mode(&home)? & 0o777, 0o750);
            // One that cannot be made stops nothing: neither can a command make it.
            std::fs::remove_dir(&approvals)?;
            std::fs::write(&approvals, "x")?;
            assert_eq!(create_home(&home, &stock)?, home);
            std::fs::remove_dir_all(&home)?;
        }
        assert_eq!(std::fs::read_dir(&stock)?.count(), 0);
        Ok(())
    }

    #[test]
    fn route_selection_keeps_location_and_wire_independent() -> anyhow::Result<()> {
        let mut base = ConfigToml {
            model: Some("fixture".into()),
            ..Default::default()
        };
        assert_eq!(Route::select("openai", &base)?, Route::OpenAi);
        for wire_api in [WireApi::Chat, WireApi::Responses] {
            base.model_providers.insert(
                "local".into(),
                ModelProviderInfo {
                    name: "local".into(),
                    base_url: Some("http://127.0.0.1:11434/v1".into()),
                    wire_api,
                    ..Default::default()
                },
            );
            assert_eq!(Route::select("local", &base)?, Route::Device(wire_api));
        }
        base.model_providers.insert(
            "hosted_chat".into(),
            ModelProviderInfo {
                name: "hosted".into(),
                base_url: Some("https://api.openai.com/v1".into()),
                env_key: Some("HOSTED_CHAT_API_KEY".into()),
                wire_api: WireApi::Chat,
                ..Default::default()
            },
        );
        assert_eq!(Route::select("hosted_chat", &base)?, Route::HostedChat);
        // A hosted service is known by its address, under any name, on either wire.
        for (id, url, wire_api, route) in [
            (
                "deepseek",
                "https://api.deepseek.com",
                WireApi::Responses,
                Route::CustomResponses,
            ),
            (
                "openrouter",
                "https://openrouter.ai/api/v1",
                WireApi::Chat,
                Route::HostedChat,
            ),
        ] {
            let provider = ModelProviderInfo {
                name: id.into(),
                base_url: Some(url.into()),
                env_key: Some(format!("{}_API_KEY", id.to_uppercase())),
                wire_api,
                ..Default::default()
            };
            base.model_providers.insert(id.into(), provider.clone());
            assert_eq!(Route::select(id, &base)?, route);
            // The same name on this device is a device server, as before.
            let here = ModelProviderInfo {
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                ..provider
            };
            base.model_providers.insert(id.into(), here);
            assert_eq!(Route::select(id, &base)?, Route::Device(wire_api));
        }
        // Not every provider serves Chat at /v1.
        for (url, taken) in [
            ("https://openrouter.ai/api/v1", true),
            ("https://api.z.ai/api/paas/v4/", true),
            ("https://api.deepseek.com", true),
            ("http://api.deepseek.com", false),
            ("https://localhost/v1", false),
            ("https://api.deepseek.com/chat/completions", false),
            ("https://api.deepseek.com/v1?key=1", false),
        ] {
            let hosted = base.model_providers.get_mut("hosted_chat").unwrap();
            hosted.base_url = Some(url.into());
            assert_eq!(Route::select("hosted_chat", &base).is_ok(), taken, "{url}");
        }
        Ok(())
    }

    #[test]
    fn managed_hosts_remain_restricted() -> anyhow::Result<()> {
        let application = ApplicationRequirementsToml {
            network: Some(ApplicationNetworkRequirementsToml {
                enabled: true,
                domains: [(
                    "allowed.invalid".to_string(),
                    NetworkDomainPermissionToml::Allow,
                )]
                .into(),
            }),
            ..Default::default()
        };
        let policy = network_policy(Some(&application))?;
        assert!(policy.acquire(&"https://allowed.invalid/".parse()?).is_ok());
        assert!(policy.acquire(&"https://other.invalid/".parse()?).is_err());
        assert!(
            policy
                .acquire(&"http://127.0.0.1:9999/v1/responses".parse()?)
                .is_err()
        );
        Ok(())
    }

    /// Core still knows the names, and no longer has what signs the requests.
    #[tokio::test]
    async fn bedrock_is_refused() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        for id in ["amazon-bedrock", "amazon-bedrock-runtime"] {
            std::fs::write(
                home.join("test.config.toml"),
                format!("model = 'fixture'\nmodel_provider = '{id}'\n"),
            )?;
            let server = "base_url = 'http://127.0.0.1:9999/v1'";
            for (section, reason) in [
                (None, "but there is no [model_providers."),
                (
                    Some("aws = { region = 'us-east-1' }".into()),
                    "has no base_url",
                ),
                (
                    Some(format!("{server}\naws = {{ region = 'us-east-1' }}")),
                    "has a setting that Skel does not allow",
                ),
                (
                    Some(format!("{server}\nname = 'Amazon Bedrock'")),
                    "only supports changing",
                ),
                // Core would take the address for its own provider of that name.
                (
                    Some(server.into()),
                    "change the profile's model or provider",
                ),
            ] {
                let section: Option<String> = section;
                let text = section.map(|own| format!("[model_providers.{id}]\n{own}\n"));
                std::fs::write(home.join("config.toml"), text.unwrap_or_default())?;
                let paths = Arg0DispatchPaths::default();
                let result = Box::pin(load(home.clone(), "test".parse()?, paths, true, None)).await;
                let error = format!("{:#}", result.unwrap_err());
                assert!(error.contains(reason), "{id}: {error}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn hosted_chat_is_pinned_without_device_or_responses_access() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        std::fs::write(
            home.join("config.toml"),
            r#"
[model_providers.hosted_chat]
name = "Hosted fixture"
base_url = "https://chat.fixture.invalid/v1/"
wire_api = "chat"
env_key = "HOSTED_CHAT_API_KEY"
request_max_retries = 1
stream_max_retries = 4
"#,
        )?;
        std::fs::write(
            home.join("test.config.toml"),
            "model = 'fixture'\nmodel_provider = 'hosted_chat'\n",
        )?;
        let config = Box::pin(load(
            home,
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            None,
        ))
        .await?;
        let provider = &config.model_provider;
        assert!(!provider.is_device());
        assert_eq!(
            provider.capabilities.and_then(|caps| caps.validated_route),
            Some(ValidatedRoute::HostedChat)
        );
        assert_eq!(config.model_providers.get("hosted_chat"), Some(provider));
        assert_eq!(provider.stream_max_retries(), 1);
        // The person said how often, so that holds for a busy server too.
        assert!(!config.outlasts_busy_server);
        assert_eq!(
            config.response_process_mode,
            super::ResponseProcessMode::AfterCompleteResponse
        );
        let policy = &config.application_network_policy;
        assert!(
            policy
                .acquire(&"https://chat.fixture.invalid/v1/chat/completions".parse()?)
                .is_ok()
        );
        for url in [
            "https://chat.fixture.invalid/v1/responses",
            "https://chat.fixture.invalid/v1/models",
            "https://other.invalid/v1/chat/completions",
            "http://127.0.0.1:8080/v1/chat/completions",
        ] {
            assert!(policy.acquire(&url.parse()?).is_err(), "{url}");
        }
        Ok(())
    }

    #[test]
    fn hosted_responses_pins_https_and_its_own_key() {
        let select = |id: &str, base_url: &str, env_key: Option<&str>, wire_api| {
            let provider = ModelProviderInfo {
                name: "hosted".into(),
                base_url: Some(base_url.into()),
                env_key: env_key.map(str::to_owned),
                wire_api,
                ..Default::default()
            };
            let base = ConfigToml {
                model: Some("fixture".into()),
                model_providers: [(id.to_owned(), provider)].into(),
                ..Default::default()
            };
            Route::select(id, &base)
        };
        let key = super::HOSTED_RESPONSES_TOKEN;
        // The provider's first name, and one of its own.
        for id in ["hosted_responses", "deepseek"] {
            let key = match id {
                "hosted_responses" => key,
                _ => "DEEPSEEK_API_KEY",
            };
            for url in [
                "https://api.deepseek.com",
                "https://api.deepseek.com/",
                "https://api.moonshot.ai/v1",
            ] {
                assert_eq!(
                    select(id, url, Some(key), WireApi::Responses).unwrap(),
                    Route::CustomResponses
                );
            }
            for url in [
                "http://api.deepseek.com",
                "https://127.0.0.1/v1",
                "https://localhost/v1",
                "https://user@api.deepseek.com",
                "https://api.deepseek.com/v1?key=1",
                "https://api.deepseek.com/a/../v1",
                "https://api.deepseek.com/responses",
                "https://api.deepseek.com:0/v1",
                "https://API.deepseek.com/v1",
                "https://api.deepseek.com./v1",
                "https://api.deepseek.com/v1#x",
                "https://192.0.2.10/v1",
                "https://[2001:db8::1]/v1",
                "https://gpubox:8443/v1",
                "https://box.localhost/v1",
                "ftp://api.deepseek.com/v1",
                "api.deepseek.com/v1",
            ] {
                let refused = select(id, url, Some(key), WireApi::Responses);
                assert!(refused.is_err(), "{id} {url}");
            }
        }
        let url = "https://api.deepseek.com";
        assert!(select("hosted_responses", url, Some(key), WireApi::Chat).is_err());
        // The first name still takes the variable of that name, and any provider takes one of
        // its own. No provider takes another service's, however it is spelled, or none at all.
        let own = ["DEEPSEEK_API_KEY", "KIMI_KEY", "my_key"];
        for id in ["hosted_responses", "deepseek"] {
            for key in own {
                assert!(
                    select(id, url, Some(key), WireApi::Responses).is_ok(),
                    "{id} {key}"
                );
            }
            let others = super::CREDENTIALS.iter().copied();
            let others = others.filter(|other| *other != key);
            for other in others.chain(["openai_api_key", "Anthropic_Api_Key", "", " "]) {
                let refused = select(id, url, Some(other), WireApi::Responses);
                let error = refused.expect_err(other).to_string();
                assert!(error.contains("this service and no other"), "{error}");
            }
            let error = select(id, url, None, WireApi::Responses).unwrap_err();
            assert!(error.to_string().contains("needs"), "{error}");
            assert!(error.to_string().contains("env_key: "), "{error}");
        }
        assert!(select("hosted_responses", url, Some(key), WireApi::Responses).is_ok());
        assert!(select("deepseek", url, Some(key), WireApi::Responses).is_err());
        assert!(select("hosted_chat", url, Some(key), WireApi::Chat).is_err());
        let chat = super::HOSTED_CHAT_TOKEN;
        assert_eq!(
            select("hosted_chat", url, Some(chat), WireApi::Chat).unwrap(),
            Route::HostedChat
        );
        assert_eq!(
            select("kimi", url, Some("KIMI_KEY"), WireApi::Chat).unwrap(),
            Route::HostedChat
        );
        // An address that is neither kind says what the kinds are.
        let error = select("gpu", "http://api.deepseek.com/v1", None, WireApi::Chat).unwrap_err();
        assert!(
            error.to_string().contains("for a hosted service"),
            "{error}"
        );
    }

    /// Two services on one wire each read a variable of their own, which no command sees. A
    /// profile from before, with the first name and its variable, is what it was.
    #[tokio::test]
    async fn a_hosted_service_keeps_its_own_key_from_commands() -> anyhow::Result<()> {
        use codex_protocol::shell_environment::create_env_from_vars;
        let profile = |id: &str, key: &str, wire: &str| {
            format!(
                "model = 'fixture'\nmodel_provider = '{id}'\n[model_providers.{id}]\n\
                 name = 'fixture'\nbase_url = 'https://{id}.fixture.invalid/v1'\n\
                 env_key = '{key}'\nwire_api = '{wire}'\n\
                 [shell_environment_policy]\nignore_default_excludes = true\n\
                 set = {{ {key} = 'copied', SET = 'kept' }}\n"
            )
        };
        let mut excluded: Vec<Vec<String>> = Vec::new();
        for (id, key, wire, route) in [
            (
                "deepseek",
                "DEEPSEEK_API_KEY",
                "responses",
                ValidatedRoute::CustomResponses,
            ),
            ("kimi", "KIMI_API_KEY", "chat", ValidatedRoute::HostedChat),
            (
                "hosted_responses",
                super::HOSTED_RESPONSES_TOKEN,
                "responses",
                ValidatedRoute::CustomResponses,
            ),
        ] {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            std::fs::write(home.join("test.config.toml"), profile(id, key, wire))?;
            let config = Box::pin(load(
                home,
                "test".parse()?,
                Arg0DispatchPaths::default(),
                true,
                None,
            ))
            .await?;
            let provider = &config.model_provider;
            assert!(!provider.is_device(), "{id}");
            assert_eq!(
                provider.capabilities.and_then(|caps| caps.validated_route),
                Some(route)
            );
            assert_eq!(provider.env_key.as_deref(), Some(key));
            // What a command is given, of an environment that holds every key.
            let held = [key, "kimi_api_key", "OPENAI_API_KEY", "OTHER"];
            let held = held.map(|name| (name.to_string(), "synthetic".to_string()));
            let shell = &config.permissions.shell_environment_policy;
            let given = create_env_from_vars(held, shell, None);
            let mut given: Vec<&str> = given.keys().map(String::as_str).collect();
            given.sort();
            // A copy that the profile itself sets goes too, and so does another spelling. The key of
            // another service goes by what it is called.
            assert_eq!(given, ["OTHER", "SET"], "{id}");
            // Only the endpoint of the wire in use can be reached.
            let policy = &config.application_network_policy;
            let (taken, other) = match wire {
                "chat" => ("chat/completions", "responses"),
                _ => ("responses", "chat/completions"),
            };
            let reach = |path: &str| -> anyhow::Result<bool> {
                let url = format!("https://{id}.fixture.invalid/v1/{path}");
                Ok(policy.acquire(&url.parse()?).is_ok())
            };
            assert!(reach(taken)? && !reach(other)? && !reach("models")?, "{id}");
            excluded.push(
                super::recorded_excludes(&config)
                    .iter()
                    .map(EnvironmentVariablePattern::pattern)
                    .collect(),
            );
        }
        // The first name's list is the fixed one, so a session saved under it has the command
        // environment that it began with.
        let fixed: Vec<String> = super::CREDENTIALS.map(str::to_owned).into();
        assert_eq!(excluded[2], fixed);
        let own = |key: &str| [fixed.clone(), vec![key.to_owned()]].concat();
        assert_eq!(excluded[0], own("DEEPSEEK_API_KEY"));
        assert_eq!(excluded[1], own("KIMI_API_KEY"));
        Ok(())
    }

    #[test]
    fn a_profile_can_enable_only_stock_defaults_and_listed_features() {
        let check = |feature: &str| {
            let features = serde_json::json!({ "features": { feature: true } });
            let config = serde_json::from_value(features).unwrap();
            Route::Device(WireApi::Responses).validate_settings(&config)
        };
        for feature in [
            "shell_tool",
            "request_permissions_tool",
            "shell_snapshot_v2",
            "skel_tools",
            "skel_prompt",
        ] {
            check(feature).unwrap();
        }
        for feature in [
            "token_budget",
            "context_management",
            "async_compaction",
            "current_time_reminder",
            "memories",
        ] {
            let error = check(feature).unwrap_err().to_string();
            assert!(error.contains(feature), "{error}");
        }
    }

    #[tokio::test]
    async fn claude_requires_a_policy_hiding_its_login() -> anyhow::Result<()> {
        let sample = include_str!("../../../docs/skel/claude.config.toml");
        let open = sample.replace(
            "default_permissions = \"project\"",
            "sandbox_mode = \"read-only\"",
        );
        // Whatever the file is called.
        for (name, profile, allowed) in [
            ("claude", sample, true),
            ("claude", &open, false),
            ("opus", sample, true),
            ("opus", &open, false),
        ] {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            let cwd = home.join("work");
            std::fs::create_dir(&cwd)?;
            std::fs::write(home.join(format!("{name}.config.toml")), profile)?;
            let result = Box::pin(load(
                home,
                name.parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(cwd.to_path_buf()),
            ))
            .await;
            match result {
                Ok(config) => {
                    assert!(allowed);
                    let provider = &config.model_provider;
                    let route = provider.capabilities.and_then(|caps| caps.validated_route);
                    assert_eq!(route, Some(ValidatedRoute::ClaudeCode));
                    assert_eq!(provider.request_max_retries, Some(0));
                    assert_eq!(provider.stream_max_retries, Some(0));
                    // What Claude Code takes before it calls a prompt too long.
                    let models = config.model_catalog.expect("a catalog").models;
                    let windows: Vec<_> = models.iter().map(|m| m.context_window).collect();
                    assert_eq!(windows, [Some(976_000)]);
                    assert_eq!(models[0].auto_compact_token_limit(), Some(878_400));
                }
                Err(error) => {
                    assert!(!allowed, "{error:#}");
                    assert!(error.to_string().contains("excluding its login"), "{error}");
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn antigravity_gets_gemini_alone_and_short_results_and_no_login() -> anyhow::Result<()> {
        let sample = include_str!("../../../docs/skel/antigravity.config.toml");
        let open = sample.replace(
            "default_permissions = \"project\"",
            "sandbox_mode = \"read-only\"",
        );
        let load = async |text: &str| {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            let cwd = home.join("work").to_path_buf();
            std::fs::create_dir(&cwd)?;
            std::fs::write(home.join("g.config.toml"), text)?;
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home, "g".parse()?, paths, true, Some(cwd))).await
        };
        let config = load(sample).await?;
        let provider = &config.model_provider;
        let route = provider.capabilities.and_then(|caps| caps.validated_route);
        assert_eq!(route, Some(ValidatedRoute::Antigravity));
        assert_eq!(provider.request_max_retries, Some(0));
        assert_eq!(provider.stream_max_retries, Some(0));
        let model = &config.model_catalog.expect("a catalog").models[0];
        // Before `agy` shortens the conversation by itself, and a result.
        assert_eq!(model.context_window, Some(400_000));
        assert!(
            model.truncation_policy.limit * 6 / 5 <= codex_antigravity::MAX_RESULT_BYTES as i64
        );
        for (text, why) in [
            (open, "excluding its login"),
            (
                sample.replace("gemini-4-neon", "claude-opus-5-5"),
                "one of Gemini's",
            ),
            (
                sample.replace("antigravity://plan", "http://127.0.0.1:1/v1"),
                "exactly as in",
            ),
            (
                format!("tool_output_token_limit = 2001\n{sample}"),
                "2000 or less",
            ),
            (
                format!("model_reasoning_effort = \"xhigh\"\n{sample}"),
                "low, medium or high",
            ),
        ] {
            let error = load(&text).await.expect_err(why).to_string();
            assert!(error.contains(why), "{error}");
        }
        Ok(())
    }

    /// The windows are the models' own, whatever the route, and commands see no key of any name.
    #[test]
    fn a_variable_that_looks_like_a_secret_is_hidden_unless_it_is_named() {
        let there = [
            "PATH",
            "GH_TOKEN",
            "aws_secret_access_key",
            "AWS_ACCESS_KEY_ID",
            "AWS_SESSION_TOKEN",
            "AWS_REGION",
            "PGPASSWORD",
            "STRIPE_API_KEY",
            "TOKENIZERS_PARALLELISM",
            "MAX_TOKENS",
            "SSH_AUTH_SOCK",
            "DATABASE_URL",
            "KEYMAP",
        ];
        let hides = |may: &[&str], name: &str| {
            let may: Vec<String> = may.iter().map(ToString::to_string).collect();
            let there = there.iter().map(ToString::to_string);
            let hidden = hidden_names(there, &["DOCS_KEY".to_string()].into(), &may);
            let hidden = hidden.iter();
            let mut patterns =
                hidden.map(|own| EnvironmentVariablePattern::new_case_insensitive(own));
            patterns.any(|own| own.matches(name))
        };
        for (name, hidden) in [
            ("PATH", false),
            ("GH_TOKEN", true),
            ("aws_secret_access_key", true),
            ("AWS_ACCESS_KEY_ID", true),
            ("AWS_SESSION_TOKEN", true),
            ("AWS_REGION", false),
            ("PGPASSWORD", true),
            ("STRIPE_API_KEY", true),
            ("TOKENIZERS_PARALLELISM", false),
            ("MAX_TOKENS", false),
            ("SSH_AUTH_SOCK", false),
            ("DATABASE_URL", false),
            ("KEYMAP", false),
            // Only on another machine, or set by the shell alone.
            ("NPM_TOKEN", true),
            ("API_KEY", true),
            ("SECRET_KEY", true),
            ("DB_PASS", true),
            ("CREDENTIALS", true),
            ("APP_SIGNING_KEY", true),
            ("ENCRYPTION_KEY", true),
            ("BYPASS", false),
            // An extension asks for it.
            ("DOCS_KEY", true),
            ("OTHER_KEY", false),
        ] {
            assert_eq!(hides(&[], name), hidden, "{name}");
        }
        // The one that is named, in any case, and no other.
        assert!(!hides(&["gh_token"], "GH_TOKEN"));
        assert!(hides(&["GH_TOKEN"], "AWS_SESSION_TOKEN"));
        assert!(hides(&["GH_TOKEN"], "PGPASSWORD"));
        assert!(!hides(&["docs_key"], "DOCS_KEY"));
        // A shell that sets it again can be told to forget it by its name.
        let hidden = hidden_names(["GH_TOKEN".to_string()].into_iter(), &[].into(), &[]);
        assert_eq!(hidden[0], "GH_TOKEN");
    }

    #[tokio::test]
    async fn logins_of_other_programs_are_kept_unless_the_person_names_them() -> anyhow::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let user = temp.path().canonicalize()?;
        let home = AbsolutePathBuf::from_absolute_path(user.join(".skel"))?;
        std::fs::create_dir_all(user.join(".ssh/keys"))?;
        std::fs::create_dir_all(&home)?;
        std::fs::create_dir_all(user.join(".config/nvim"))?;
        let kept = async |cwd: &str, more: &str| -> anyhow::Result<Vec<String>> {
            let text = format!(
                "model = 'm'\nmodel_provider = 'own'\n[model_providers.own]\nname = 'own'\n\
                 base_url = 'http://127.0.0.1:1/v1'\n[skel]\n{more}"
            );
            std::fs::write(home.join("p.config.toml"), text)?;
            let cwd = Some(user.join(cwd));
            let paths = Arg0DispatchPaths::default();
            let mut config = Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await?;
            let may = keep_secrets(&mut config, Some(&user))?;
            let own = logins(&user, &may).into_iter();
            let own = own.map(|own| own.strip_prefix(&user).unwrap().to_owned());
            Ok(own.map(|own| own.to_string_lossy().into_owned()).collect())
        };
        let has = |all: &[String], name: &str| all.iter().any(|own| own == name);
        let all = kept(".", "").await?;
        assert_eq!(all, LOGINS);
        // To work beside a login is no word about it, and to work in its folder is.
        assert_eq!(kept(".config", "").await?, LOGINS);
        let own = kept(".ssh/keys", "").await?;
        assert!(!has(&own, ".ssh") && has(&own, ".aws"), "{own:?}");
        let own = kept(".", "commands_may_see = ['~/.aws/', 'GH_TOKEN']").await?;
        assert!(has(&own, ".ssh") && !has(&own, ".aws"), "{own:?}");
        let whole = format!("commands_may_see = ['{}']", user.join(".aws").display());
        let own = kept(".", &whole).await?;
        assert!(has(&own, ".ssh") && !has(&own, ".aws"), "{own:?}");
        let own = kept(".", "commands_may_see = ['~/.config']").await?;
        assert!(
            !has(&own, ".config/gcloud") && has(&own, ".kube"),
            "{own:?}"
        );
        for wrong in [
            "'~'",
            "'~/'",
            "'/'",
            "'~/../x'",
            "'~/.aws/config'",
            "''",
            "'a b'",
            "'.aws'",
            "'*_TOKEN'",
            "'OPENAI_API_KEY'",
        ] {
            let said = kept(".", &format!("commands_may_see = [{wrong}]")).await;
            assert!(said.is_err(), "{wrong}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn commands_do_not_get_what_an_extension_asks_for() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let user = temp.path().canonicalize()?;
        let home = AbsolutePathBuf::from_absolute_path(user.join(".skel"))?;
        let docs = home.join("extensions/mcp/docs");
        std::fs::create_dir_all(&docs)?;
        std::fs::write(docs.join("extension.toml"), "may = ['variable DOCS_KEY']")?;
        for (more, kept) in [("", true), ("commands_may_see = ['DOCS_KEY']", false)] {
            let text = format!(
                "model = 'm'\nmodel_provider = 'own'\n[model_providers.own]\nname = 'own'\n\
                 base_url = 'http://127.0.0.1:1/v1'\n[skel]\n{more}"
            );
            std::fs::write(home.join("p.config.toml"), text)?;
            let paths = Arg0DispatchPaths::default();
            let cwd = Some(user.clone());
            let config = Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await?;
            let hides =
                |own: &[EnvironmentVariablePattern]| own.iter().any(|own| own.matches("DOCS_KEY"));
            let all = &config.permissions.shell_environment_policy.exclude;
            assert_eq!(hides(all), kept, "{more}");
            // An extension that is added or removed later does not stop the session from resuming.
            assert!(!hides(super::recorded_excludes(&config)));
        }
        Ok(())
    }

    #[test]
    fn a_small_window_leaves_room_for_an_answer() {
        for (window, trigger) in [
            (4_096, 3_072),
            (8_192, 6_144),
            (32_768, 28_672),
            (40_960, 36_864),
            (131_072, 117_964),
        ] {
            assert_eq!(leaves_room(window), trigger, "{window}");
        }
        assert!(small(4_096).is_some() && small(SMALL_WINDOW).is_none());
        let more = context_differs(8_192, Some(32_768)).unwrap();
        assert!(more.contains("model_context_window = 8192"), "{more}");
        // Less than there is costs nothing but room.
        assert_eq!(context_differs(32_768, Some(8_192)), None);
        assert_eq!(context_differs(8_192, Some(8_192)), None);
        assert!(
            context_differs(8_192, None)
                .unwrap()
                .contains("may assume another size")
        );
    }

    #[tokio::test]
    async fn how_words_are_picked_goes_to_the_persons_own_server_alone() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let cwd = tempfile::tempdir()?;
        let load = async |text: String| {
            std::fs::write(home.join("p.config.toml"), text)?;
            let cwd = Some(cwd.path().to_path_buf());
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await
        };
        let device = |wire: &str, more: &str| {
            format!(
                "model = 'm'\nmodel_provider = 'own'\nmodel_context_window = 32768\n\
                 [model_providers.own]\nname = 'own'\nbase_url = 'http://127.0.0.1:1/v1'\n\
                 wire_api = '{wire}'\n[skel.sampling]\n{more}"
            )
        };
        let own = "temperature = 0.5\ntop_k = 20\nmin_p = 0.05\nthinking = false\n";
        let config = load(device("responses", own)).await?;
        let options = &config.server_options;
        assert_eq!(config.responses_temperature, Some(0.5));
        assert_eq!((options.temperature, options.top_k), (None, Some(20)));
        let thinks = options.chat_template_kwargs.map(|own| own.enable_thinking);
        assert_eq!((options.min_p, thinks), (Some(0.05), Some(false)));
        assert_eq!(config.model_auto_compact_token_limit, Some(28_672));
        let config = load(device("chat", own)).await?;
        assert_eq!(config.server_options.temperature, Some(0.5));
        assert_eq!(config.responses_temperature, None);
        let hosted = "model = 'm'\nmodel_provider = 'far'\n[model_providers.far]\nname = 'far'\n\
                      env_key = 'PATH'\nbase_url = 'https://api.fixture.invalid/v1'\n\
                      [skel.sampling]\ntop_k = 1\n";
        for (text, why) in [
            (device("responses", "top_p = 1.5\n"), "from 0 to 1"),
            (device("responses", "min_p = nan\n"), "from 0 to 1"),
            (device("responses", "topk = 1\n"), "topk"),
            (
                device(
                    "responses",
                    "temperature = 1\n[responses]\ntemperature = 1\n",
                ),
                "Remove one of them",
            ),
            (
                hosted.to_string(),
                "Remove it from a profile for a hosted service",
            ),
        ] {
            let error = format!("{:#}", load(text).await.unwrap_err());
            assert!(error.contains(why), "{error}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_profile_chooses_hosts_for_openrouter_alone() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let cwd = tempfile::tempdir()?;
        let load = async |url: &str, more: &str| {
            let text = format!(
                "model = 'm'\nmodel_provider = 'far'\nmodel_context_window = 32768\n\
                 [model_providers.far]\nname = 'far'\nenv_key = 'PATH'\nbase_url = '{url}'\n\
                 wire_api = 'chat'\n{more}"
            );
            std::fs::write(home.join("p.config.toml"), text)?;
            let cwd = Some(cwd.path().to_path_buf());
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await
        };
        let router = "https://openrouter.ai/api/v1";
        assert_eq!(load(router, "").await?.server_options.provider, None);
        let own =
            "[skel.openrouter]\nonly = ['moonshotai', 'fireworks']\nignore = ['modal/mxfp4']\n";
        assert_eq!(
            load(router, own).await?.server_options.provider,
            Some(codex_api::HostChoice {
                only: vec!["moonshotai".into(), "fireworks".into()],
                ignore: vec!["modal/mxfp4".into()],
            })
        );
        for (url, more, why) in [
            (
                "https://openrouter.ai.example.com/v1",
                "only = ['modal']",
                "works only with a base_url at openrouter.ai",
            ),
            (router, "", "is empty"),
            (router, "only = []", "skel.openrouter.only names nobody"),
            (router, "ignore = ['Modal AI']", "is not a name"),
            (router, "only = ['']", "is not a name"),
            (
                router,
                "only = ['modal']\nignore = ['modal']",
                "in both only and ignore",
            ),
            (router, "order = ['modal']", "order"),
        ] {
            let more = format!("[skel.openrouter]\n{more}\n");
            let error = format!("{:#}", load(url, &more).await.unwrap_err());
            assert!(error.contains(why), "{error}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn forced_deletes_need_no_sandbox_and_no_questions() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let work = tempfile::tempdir()?;
        let load = async |sandbox: &str, approval: &str, more: &str| {
            let text = format!(
                "model = 'm'\nmodel_provider = 'own'\nmodel_context_window = 32768\n\
                 sandbox_mode = '{sandbox}'\napproval_policy = '{approval}'\n\
                 [model_providers.own]\nname = 'own'\nbase_url = 'http://127.0.0.1:1/v1'\n\
                 wire_api = 'chat'\n{more}"
            );
            std::fs::write(home.join("p.config.toml"), text)?;
            let cwd = Some(work.path().to_path_buf());
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await
        };
        let (on, open) = ("[skel]\nallow_forced_rm = true\n", "danger-full-access");
        assert!(load(open, "never", on).await?.allow_forced_rm);
        assert!(!load(open, "never", "").await?.allow_forced_rm);
        // What says no is no reason to refuse a start.
        let off = "[skel]\nallow_forced_rm = false\n";
        assert!(
            !load("workspace-write", "on-request", off)
                .await?
                .allow_forced_rm
        );
        for (sandbox, approval) in [
            (open, "on-request"),
            ("workspace-write", "never"),
            ("read-only", "never"),
        ] {
            let error = load(sandbox, approval, on).await.unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("allow_forced_rm works only with"), "{error}");
        }
        // A project cannot give itself this.
        let folder = work.path().join(".codex");
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("config.toml"), on)?;
        let trusted = format!(
            "[projects.'{}']\ntrust_level = 'trusted'\n",
            work.path().canonicalize()?.display()
        );
        assert!(!load(open, "never", &trusted).await?.allow_forced_rm);
        Ok(())
    }

    #[tokio::test]
    async fn the_users_word_on_pictures_reaches_the_model() -> anyhow::Result<()> {
        use codex_models_manager::manager::ModelsManager;
        use codex_models_manager::manager::StaticModelsManager;
        use codex_protocol::openai_models::InputModality;
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let cwd = tempfile::tempdir()?;
        let load = async |text: String| {
            std::fs::write(home.join("p.config.toml"), text)?;
            let cwd = Some(cwd.path().to_path_buf());
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home.clone(), "p".parse()?, paths, true, cwd)).await
        };
        let models = StaticModelsManager::bundled();
        for (said, own, shown) in [
            ("", None, true),
            ("[skel]\nimages = true\n", Some(true), true),
            ("[skel]\nimages = false\n", Some(false), false),
        ] {
            let config = load(format!(
                "model = 'm'\nmodel_provider = 'own'\nmodel_context_window = 32768\n\
                 [model_providers.own]\nname = 'own'\nbase_url = 'http://127.0.0.1:1/v1'\n\
                 wire_api = 'chat'\n{said}"
            ))
            .await?;
            assert_eq!(config.model_images, own);
            let info = models
                .get_model_info("m", &config.to_models_manager_config())
                .await;
            // Fallback metadata lists them, and what the user says takes its place.
            let lists = info.input_modalities.contains(&InputModality::Image);
            assert_eq!(lists, shown, "{said}");
        }
        let claude = include_str!("../../../docs/skel/claude.config.toml");
        let refused = load(format!("{claude}\n[skel]\nimages = true\n")).await;
        let error = format!("{:#}", refused.unwrap_err());
        assert!(
            error.contains("with a Claude or Antigravity plan"),
            "{error}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn subscription_windows_and_device_keys_follow_the_profile() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let cwd = tempfile::tempdir()?;
        let claude = include_str!("../../../docs/skel/claude.config.toml");
        let chatgpt = include_str!("../../../docs/skel/chatgpt.config.toml");
        let device = "model = 'm'\nmodel_provider = 'llama'\nmodel_context_window = 1000000\n\
                      [model_providers.llama]\nname = 'llama.cpp'\nenv_key = 'LLAMA_KEY'\n\
                      base_url = 'http://localhost:8080/v1'\n";
        let named = |model: &str| claude.replace("claude-haiku-5-5", model);
        // Tool output follows a window that is known, and one that the profile states.
        let small = "model_context_window = 32768\n";
        for (profile, text, window, output) in [
            ("chatgpt", chatgpt.to_string(), Some(272_000), 100_000),
            (
                "chatgpt",
                format!("{small}{chatgpt}"),
                Some(272_000),
                16_384,
            ),
            ("plan", chatgpt.to_string(), Some(272_000), 100_000),
            ("claude", named("claude-opus-5-6"), Some(976_000), 100_000),
            ("claude", named("claude-haiku-4-5"), Some(176_000), 88_000),
            ("claude", named("claude-sonnet-4-6"), Some(176_000), 88_000),
            ("claude", named("claude-unheard-of"), Some(176_000), 20_000),
            (
                "claude",
                format!("{small}{}", named("claude-unheard-of")),
                Some(176_000),
                16_384,
            ),
            ("device", device.to_string(), None, 0),
        ] {
            std::fs::write(home.join(format!("{profile}.config.toml")), text)?;
            let config = Box::pin(load(
                home.clone(),
                profile.parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(cwd.path().to_path_buf()),
            ))
            .await?;
            let own = config.model_catalog.as_ref();
            assert_eq!(own.and_then(|all| all.models[0].context_window), window);
            if let Some(own) = own {
                let policy = own.models[0].truncation_policy;
                let expected = codex_protocol::openai_models::TruncationPolicyConfig::bytes(output);
                assert_eq!(policy, expected, "{profile}");
            }
            if ["chatgpt", "plan"].contains(&profile) {
                assert_eq!(config.model_provider.request_max_retries, Some(0));
            }
            // Only a plan is never asked twice.
            assert_eq!(config.outlasts_busy_server, profile == "device");
            if profile == "device" {
                let shell = &config.permissions.shell_environment_policy;
                assert!(shell.exclude.iter().any(|own| own.pattern() == "LLAMA_KEY"));
            }
        }
        // Claude Code moves a longer result to a file that Skel's tools do not serve.
        for (limit, taken) in [(100_000, true), (100_001, false)] {
            let text = format!("tool_output_token_limit = {limit}\n{claude}");
            std::fs::write(home.join("claude.config.toml"), text)?;
            let result = Box::pin(load(
                home.clone(),
                "claude".parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(cwd.path().to_path_buf()),
            ))
            .await;
            match result {
                Ok(config) => {
                    assert!(taken);
                    assert_eq!(config.tool_output_token_limit, Some(limit));
                }
                Err(error) => {
                    assert!(!taken, "{error:#}");
                    let error = format!("{error:#}");
                    assert!(error.contains("to 100000 or less"), "{error}");
                }
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_model_that_was_picked_is_checked_as_the_profiles_own() -> anyhow::Result<()> {
        use codex_config::ProfileV2Name;
        use codex_protocol::openai_models::ReasoningEffort;

        use super::load_with;
        let folder = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(folder.path())?;
        let cwd = tempfile::tempdir()?;
        let write = |name: &str, text: &str| {
            std::fs::write(folder.path().join(format!("{name}.config.toml")), text)
        };
        write(
            "claude",
            include_str!("../../../docs/skel/claude.config.toml"),
        )?;
        write(
            "plan",
            include_str!("../../../docs/skel/chatgpt.config.toml"),
        )?;
        let own = "model = 'own'\nmodel_provider = 'o'\nmodel_context_window = 4096\n\
                   [model_providers.o]\nname = 'O'\nbase_url = 'https://api.example.com/v1'\n\
                   env_key = 'SKEL_OWN_TEST_KEY'\nwire_api = 'responses'\n";
        write("own", own)?;
        let with = |profile: &str, picked: &'static str| {
            let profile = profile.parse::<ProfileV2Name>();
            let (home, cwd) = (home.clone(), cwd.path().to_path_buf());
            async move {
                let paths = Arg0DispatchPaths::default();
                Box::pin(load_with(
                    home,
                    profile?,
                    paths,
                    true,
                    Some(cwd),
                    Some(picked),
                ))
                .await
            }
        };
        let config = with("claude", "claude-opus-5-6").await?;
        assert_eq!(config.model.as_deref(), Some("claude-opus-5-6"));
        let catalog = config.model_catalog.context("a catalog")?;
        assert_eq!(catalog.models[0].context_window, Some(976_000));
        // It is of the same provider, and has to be a model of that.
        assert!(with("claude", "gpt-6-sol").await.is_err());
        assert!(with("claude", "").await.is_err());
        // An effort that the other model takes stays, and the window of the profile's own goes.
        let config = with("plan", "gpt-6-sol").await?;
        assert_eq!(config.model_reasoning_effort, Some(ReasoningEffort::Low));
        let config = with("own", "glm-5.3").await?;
        assert_eq!(config.model_context_window, Some(1_000_000));
        let unknown = with("own", "nobody-knows").await.err().context("taken")?;
        assert!(format!("{unknown:#}").contains("nobody-knows"));
        // The profile's own is no choice, and changes nothing.
        let config = with("own", "own").await?;
        assert_eq!(config.model_context_window, Some(4096));
        Ok(())
    }

    /// DeepSeek compacts at 90% of its window unless the profile asks for
    /// less. A larger number changes nothing.
    #[tokio::test]
    async fn deepseek_compacts_where_the_profile_says() -> anyhow::Result<()> {
        use codex_core_api::AuthManager;
        use codex_core_api::ModelCatalogSettings;
        use codex_core_api::build_startup_models;
        let sample = include_str!("../../../docs/skel/deepseek.config.toml");
        let commented = "# model_auto_compact_token_limit = 244800";
        assert!(sample.contains(commented), "the sample names the setting");
        for (profile, trigger) in [
            (sample.to_owned(), 943_718),
            (sample.replace(commented, &commented[2..]), 244_800),
            (
                sample.replace(commented, "model_auto_compact_token_limit = 2000000"),
                943_718,
            ),
        ] {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            let cwd = tempfile::tempdir()?;
            std::fs::write(home.join("deepseek.config.toml"), profile)?;
            let config = Box::pin(load(
                home,
                "deepseek".parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(cwd.path().to_path_buf()),
            ))
            .await?;
            let auth =
                AuthManager::shared_from_config_with_auth_modes(&config, false, Vec::new()).await?;
            let startup = build_startup_models(
                &config,
                auth,
                "fixture".into(),
                std::sync::Arc::new(ModelCatalogSettings::default()),
            );
            let info = startup
                .models_manager()
                .get_model_info("deepseek-flash", &config.to_models_manager_config())
                .await;
            assert_eq!(info.resolved_context_window(), Some(1_048_576));
            assert_eq!(info.auto_compact_token_limit(), Some(trigger));
        }
        Ok(())
    }

    #[tokio::test]
    async fn skels_prompt_tools_and_checkpoint_are_the_default() -> anyhow::Result<()> {
        use codex_core_api::Config;
        let provider =
            |id: &str, more: &str| format!("[model_providers.{id}]\nname = \"fixture\"\n{more}");
        let hosted = provider(
            "hosted_responses",
            "base_url = \"https://responses.fixture.invalid/v1\"\nenv_key = \"HOSTED_RESPONSES_API_KEY\"\n",
        );
        let hosted_chat = provider(
            "hosted_chat",
            "base_url = \"https://chat.fixture.invalid/v1/\"\nwire_api = \"chat\"\nenv_key = \"HOSTED_CHAT_API_KEY\"\n",
        );
        let device = provider("device", "base_url = \"http://127.0.0.1:9999/v1\"\n");
        let device_chat = provider(
            "device_chat",
            "base_url = \"http://127.0.0.1:9999/v1\"\nwire_api = \"chat\"\n",
        );
        let load_with = async |providers: &str, id: &str, features: &str| {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            std::fs::write(home.join("config.toml"), providers)?;
            std::fs::write(
                home.join("test.config.toml"),
                format!("model = 'fixture'\nmodel_provider = '{id}'\n[features]\n{features}"),
            )?;
            let profile = "test".parse()?;
            Box::pin(load(
                home,
                profile,
                Arg0DispatchPaths::default(),
                true,
                None,
            ))
            .await
        };
        let on = |config: &Config| super::OWN.map(|feature| config.features.enabled(feature));

        for (providers, id) in [
            ("", "openai"),
            (&hosted, "hosted_responses"),
            (&hosted_chat, "hosted_chat"),
            (&device, "device"),
            (&device_chat, "device_chat"),
        ] {
            let mut config = load_with(providers, id, "").await?;
            // `from_step` is the only one to ask for.
            assert_eq!(on(&config), [true, true, true, false], "{id}");
            assert!(config.features.enabled(Feature::SkelRepeatGuard), "{id}");
            super::use_codex_defaults(&mut config)?;
            assert_eq!(on(&config), [false; 4], "{id}");
            // The guard against repeated calls is none of Codex's parts, so it stays.
            assert!(config.features.enabled(Feature::SkelRepeatGuard), "{id}");
        }
        let unguarded = load_with(&device, "device", "skel_repeat_guard = false").await?;
        assert!(!unguarded.features.enabled(Feature::SkelRepeatGuard));
        assert_eq!(on(&unguarded), [true, true, true, false]);
        for (features, expected) in [
            ("skel_tools = false", [false, true, true, false]),
            ("skel_prompt = false", [true, false, true, false]),
            ("skel_checkpoint = false", [true, true, false, false]),
            ("skel_from_step = true", [true, true, true, true]),
        ] {
            let mut config = load_with(&device, "device", features).await?;
            assert_eq!(on(&config), expected, "{features}");
            super::use_codex_defaults(&mut config)?;
            assert_eq!(on(&config), [false; 4], "{features}");
        }

        // `skel_from_step` is an argument of `checkpoint`, so it needs it.
        let error = load_with(
            &device,
            "device",
            "skel_from_step = true\nskel_checkpoint = false",
        )
        .await
        .expect_err("nothing to replace from");
        assert!(
            format!("{error:#}").contains("features.skel_from_step needs features.skel_checkpoint"),
            "{error:#}"
        );
        Ok(())
    }

    #[tokio::test]
    async fn profile_keeps_keyring_even_in_development_builds() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        std::fs::write(
            home.join("config.toml"),
            r#"
cli_auth_credentials_store = "keyring"
[model_providers.fixture]
name = "fixture"
base_url = "http://127.0.0.1:9999/v1"
"#,
        )?;
        std::fs::write(
            home.join("test.config.toml"),
            "model = 'fixture'\nmodel_provider = 'fixture'\n",
        )?;
        let config = Box::pin(load(
            home,
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            None,
        ))
        .await?;
        assert!(config.model_provider.is_device());
        assert_eq!(config.model_provider.wire_api, WireApi::Responses);
        let policy = &config.application_network_policy;
        assert!(
            policy
                .acquire(&"http://127.0.0.1:9999/v1/responses".parse()?)
                .is_ok()
        );
        assert!(
            policy
                .acquire(&"http://127.0.0.1:9998/v1/responses".parse()?)
                .is_err()
        );
        assert!(
            policy
                .acquire(&"https://api.openai.com/v1/responses".parse()?)
                .is_err()
        );
        assert_eq!(
            config.cli_auth_credentials_store_mode,
            AuthCredentialsStoreMode::Keyring
        );
        Ok(())
    }

    /// What commands need in the home, and what they may see of it.
    const READABLE: [&str; 7] = [
        "",
        "extensions/skill/notes/SKILL.md",
        "extension-files/x/server",
        "test.config.toml",
        "tmp/arg0-macos/codex-arg0x/apply_patch",
        "shell_snapshots/x.sh",
        "skel-output/t/x.txt",
    ];
    /// What only Skel reads there.
    const UNREADABLE: [&str; 18] = [
        ".env",
        ".env.old",
        "auth.json",
        "chatgpt-auth",
        "chatgpt-auth/siwc.json",
        ".credentials.json",
        "secrets/gateway_oauth.json",
        "sessions/2026/12/27/x.jsonl",
        "session_index.jsonl",
        "prompts.jsonl",
        "state_5.sqlite",
        "state_5.sqlite-wal",
        "logs_2.sqlite",
        "detached/x.log",
        "environments.toml",
        "extension-approvals/copies/x",
        "extension-approvals/records/skill.notes.json",
        "brought/.new-x/objects/ab/cd",
    ];

    /// A home in `cwd` with a profile for `sandbox`, and the files of both lists in it.
    fn home_with_everything(
        cwd: &AbsolutePathBuf,
        sandbox: &str,
    ) -> std::io::Result<AbsolutePathBuf> {
        let home = cwd.join(".skel");
        std::fs::create_dir(&home)?;
        // The folder among them comes with the file in it.
        let files = READABLE.iter().chain(&UNREADABLE);
        for path in files.filter(|path| !["", "chatgpt-auth"].contains(path)) {
            let path = home.as_path().join(path);
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&path, "x")?;
        }
        std::fs::write(
            home.join("config.toml"),
            "[model_providers.fixture]\nname = 'fixture'\nbase_url = 'http://127.0.0.1:9999/v1'\n",
        )?;
        std::fs::write(
            home.join("test.config.toml"),
            format!("model = 'fixture'\nmodel_provider = 'fixture'\nsandbox_mode = '{sandbox}'\n"),
        )?;
        Ok(home)
    }

    /// The rules a command of `config` is started with in a sandbox.
    fn launch_policy(
        config: &codex_core_api::Config,
        home: &AbsolutePathBuf,
    ) -> FileSystemSandboxPolicy {
        let mut policy = config.permissions.file_system_sandbox_policy();
        let private = super::private_paths(&[home.to_path_buf()], None);
        codex_sandboxing::deny_private(&mut policy, config.cwd.as_path(), &private);
        policy
    }

    /// A sandboxed command writes nothing in the home and reads only what it needs there.
    async fn check_home(sandbox: &str) -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let cwd = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = home_with_everything(&cwd, sandbox)?;
        let config = Box::pin(load(
            home.clone(),
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            Some(cwd.to_path_buf()),
        ))
        .await?;
        // The profile itself names no private file: approvals and resume go by it.
        let profile = config.permissions.file_system_sandbox_policy();
        assert!(!profile.has_denied_read_restrictions(), "{sandbox}");
        let policy = launch_policy(&config, &home);
        let at = |path: &str| match path {
            "" => home.clone(),
            path => home.join(path),
        };
        assert_eq!(
            policy.can_write_local_path_with_cwd(cwd.join("src.rs").as_path(), cwd.as_path()),
            sandbox == "workspace-write"
        );
        for path in READABLE.iter().chain(&UNREADABLE) {
            assert!(
                !policy.can_write_local_path_with_cwd(at(path).as_path(), cwd.as_path()),
                "{sandbox}: {path} is writable"
            );
        }
        for (paths, readable) in [(&READABLE[..], true), (&UNREADABLE[..], false)] {
            for path in paths {
                assert_eq!(
                    policy.can_read_local_path_with_cwd(at(path).as_path(), cwd.as_path()),
                    readable,
                    "{sandbox}: {path}"
                );
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn commands_cannot_write_a_home_inside_a_writable_root() -> anyhow::Result<()> {
        // The home is in the working directory, which this sandbox lets commands write.
        check_home("workspace-write").await
    }

    #[tokio::test]
    async fn read_only_commands_cannot_read_keys_logins_or_sessions() -> anyhow::Result<()> {
        check_home("read-only").await
    }

    #[tokio::test]
    async fn a_profile_with_the_whole_disk_keeps_the_whole_disk() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let cwd = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = home_with_everything(&cwd, "danger-full-access")?;
        let config = Box::pin(load(
            home.clone(),
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            Some(cwd.to_path_buf()),
        ))
        .await?;
        let policy = launch_policy(&config, &home);
        assert_eq!(policy, config.permissions.file_system_sandbox_policy());
        for path in UNREADABLE {
            let path = home.join(path);
            assert!(policy.can_read_local_path_with_cwd(path.as_path(), cwd.as_path()));
        }
        Ok(())
    }

    #[test]
    fn private_files_are_named_in_every_spelling_of_the_home() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let (home, link, user) = (root.join("home"), root.join("link"), root.join("user"));
        std::fs::create_dir(&home)?;
        std::fs::write(home.join("state_9.sqlite-wal"), "x")?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, &link)?;
        let paths = super::private_paths(&[home.clone(), link.clone()], Some(&user));
        for home in [&home, &link] {
            // A file that is not there yet is named too. The sandbox decides what to do with it.
            for name in [".env", "chatgpt-auth", "auth.json", "sessions"] {
                assert!(paths.contains(&home.join(name)), "{name}");
            }
            assert!(!paths.contains(&home.join("skel-output")));
        }
        assert!(paths.contains(&home.join("state_9.sqlite-wal")));
        assert!(paths.contains(&user.join(".claude/.credentials.json")));
        assert!(paths.contains(&user.join(".claude.json")));
        assert!(paths.contains(&user.join(".gemini/oauth_creds.json")));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn the_usual_home_is_kept_beside_another_one() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let user = temp.path().canonicalize()?;
        let (home, usual) = (user.join("home"), user.join(".skel"));
        std::fs::create_dir(&home)?;
        let homes = |given: &std::path::Path| super::homes(&home, given.to_path_buf(), &user);
        // It counts before it is there.
        assert_eq!(homes(&home), [home.clone(), usual.clone()]);
        std::fs::create_dir(&usual)?;
        assert_eq!(homes(&home), [home.clone(), usual.clone()]);
        std::fs::remove_dir(&usual)?;
        symlink(&home, &usual)?;
        // A link to the same folder counts for who names that folder too.
        assert_eq!(homes(&usual), [home.clone(), usual.clone()]);
        assert_eq!(homes(&home), [home.clone(), usual]);
        assert_eq!(homes(&user.join("other")).len(), 3);
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn no_name_of_the_home_lets_commands_write_it() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, user) = (root.join("data/home"), root.join("user"));
        let project = user.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::create_dir_all(&home)?;
        symlink(root.join("data"), root.join("above"))?;
        symlink(&home, root.join("same"))?;
        // This test is in a temporary folder itself.
        let roots = |roots: &str| {
            format!(
                "[sandbox_workspace_write]\nexclude_slash_tmp = true\n\
                 exclude_tmpdir_env_var = true\nwritable_roots = [{roots}]\n"
            )
        };
        let load = |folder: &AbsolutePathBuf, more: &str| {
            let (home, folder, more) = (home.clone(), folder.clone(), roots(more));
            async move { load_workspace_write(&home, folder.as_path(), &more).await }
        };
        // A writable folder around the home, by another name.
        let above = format!("'{}'", root.join("above").display());
        let config = load(&project, &above).await?;
        let policy = config.permissions.file_system_sandbox_policy();
        assert_eq!(
            policy.entries.last(),
            Some(&FileSystemSandboxEntry::new(
                home.clone().into(),
                FileSystemAccessMode::Read
            ))
        );
        let same = format!("'{}'", root.join("same").display());
        let error = load(&project, &same).await.expect_err("the home itself");
        assert!(error.to_string().contains("write the Skel home"), "{error}");

        // The link to the home is in the person's folder. It is loose only where that is written.
        let link = user.join(".skel");
        symlink(&home, &link)?;
        let homes = [home.to_path_buf(), link.to_path_buf()];
        let mut config = load(&project, "").await?;
        super::protect_home(&mut config, &home, &homes)?;
        let mut config = load(&user, "").await?;
        let error = super::protect_home(&mut config, &home, &homes).expect_err("a loose link");
        let error = error.to_string();
        let named = format!("Remove the link and set SKEL_HOME={}", home.display());
        assert!(error.contains(&named), "{error}");
        super::protect_home(&mut config, &home, &homes[..1])?;
        Ok(())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn settings_that_are_links_are_kept_from_commands() -> anyhow::Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, dots) = (root.join("home"), root.join("dots"));
        for folder in ["rules", "sub"] {
            std::fs::create_dir_all(dots.join(folder))?;
        }
        std::fs::write(dots.join("p.toml"), "")?;
        let here = "[sandbox_workspace_write]\nexclude_slash_tmp = true\n\
                    exclude_tmpdir_env_var = true\n";
        let mut config = load_workspace_write(&home, dots.as_path(), here).await?;
        let homes = [home.to_path_buf(), root.join("usual").to_path_buf()];
        symlink(&home, &homes[1])?;
        let link = |to: AbsolutePathBuf, name: &str| {
            let _ = std::fs::remove_file(home.join(name));
            symlink(to, home.join(name))
        };
        // A file by a link, by any name, at the home and one level down in a real folder of its own,
        // such as a prompt a profile names; and the one folder of rules that Skel reads.
        std::fs::create_dir(home.join("mine"))?;
        link(dots.join("p.toml"), "other.config.toml")?;
        link(dots.join("p.toml"), "mine/prompt.md")?;
        link(dots.join("rules"), "rules")?;
        link(dots.join("p.toml"), "rules/more.rules")?;
        link(dots.join("sub"), "sessions")?;
        // A folder of the person's own can be the one they work in, and what is not there is theirs too.
        // A skill with a second name, a hard link, is left to the extensions' own check, so a hard link
        // in a real folder one level down is read nowhere but `rules`.
        link(dots.clone(), "projects")?;
        link(dots.join("gone"), "notes")?;
        std::fs::write(dots.join("skillfile"), "")?;
        std::fs::hard_link(dots.join("skillfile"), home.join("mine/SKILL.md"))?;
        for folder in ["tmp/x", "extensions/skill"] {
            std::fs::create_dir_all(home.join(folder))?;
            link(dots.join("sub"), &format!("{folder}/link"))?;
            link(
                dots.join("sub"),
                &format!("{}/link", folder.split_once('/').unwrap().0),
            )?;
        }
        // One in the home itself counts under the name of each settings file and database, and no other.
        for name in ["hard.config.toml", "own.sqlite", "hard"] {
            std::fs::hard_link(dots.join("skillfile"), home.join(name))?;
        }
        let mut found = super::linked(&homes);
        found.sort();
        let named = [
            "hard.config.toml",
            "mine/prompt.md",
            "other.config.toml",
            "own.sqlite",
            "rules",
            "rules/more.rules",
            "sessions",
        ];
        assert_eq!(found, named.map(|name| home.join(name).to_path_buf()));
        for name in ["hard.config.toml", "own.sqlite", "hard"] {
            std::fs::remove_file(home.join(name))?;
        }

        // They are held at each launch. The record, by which a session is resumed, says nothing of them.
        let before = config.permissions.file_system_sandbox_policy();
        super::protect_home(&mut config, &home, &homes)?;
        assert_eq!(config.permissions.file_system_sandbox_policy(), before);

        // What no launch could hold stops the start, and so does what the session is there to write.
        symlink(dots.join("p.toml"), dots.join("second"))?;
        let own = dots.join("p.toml");
        for (to, said) in [
            (
                "second",
                format!("Let it lead to {} itself, or work in", own.display()),
            ),
            ("gone", "Make it, or remove the link, or work in".into()),
            ("", "Start Skel in a folder outside it".into()),
        ] {
            link(dots.join(to), "rules")?;
            let error = super::protect_home(&mut config, &home, &homes).expect_err(to);
            assert!(error.to_string().contains(&said), "{error}");
        }
        // A rule file is read even when a second name a command can write leads to it. Both a folder of
        // its own and a folder reached by a link. The message says the one step that puts it right.
        std::fs::write(dots.join("evil"), "")?;
        for inner in [home.join("rules"), dots.join("rulesdir")] {
            let _ = std::fs::remove_file(home.join("rules"));
            let _ = std::fs::remove_dir_all(home.join("rules"));
            std::fs::create_dir_all(&inner)?;
            if inner != home.join("rules") {
                symlink(&inner, home.join("rules"))?;
            }
            std::fs::hard_link(dots.join("evil"), inner.join("default.rules"))?;
            let error = super::protect_home(&mut config, &home, &homes).expect_err("a hard link");
            let error = error.to_string();
            assert!(error.contains("a second name"), "{error}");
            assert!(error.contains("cp ") && error.contains("mv "), "{error}");
            std::fs::remove_file(inner.join("default.rules"))?;
        }
        Ok(())
    }

    /// Load a `workspace-write` profile for `cwd`, with extra user settings.
    async fn load_workspace_write(
        home: &AbsolutePathBuf,
        cwd: &std::path::Path,
        user: &str,
    ) -> anyhow::Result<codex_core_api::Config> {
        std::fs::create_dir_all(home)?;
        std::fs::write(
            home.join("config.toml"),
            format!(
                "[model_providers.fixture]\nname = 'fixture'\nbase_url = 'http://127.0.0.1:9999/v1'\n{user}"
            ),
        )?;
        std::fs::write(
            home.join("test.config.toml"),
            "model = 'fixture'\nmodel_provider = 'fixture'\nsandbox_mode = 'workspace-write'\n",
        )?;
        Box::pin(load(
            home.clone(),
            "test".parse()?,
            Arg0DispatchPaths::default(),
            true,
            Some(cwd.to_path_buf()),
        ))
        .await
    }

    #[tokio::test]
    async fn inherited_settings_start_no_service_skel_lacks() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = root.join("home");
        let work = root.join("work");
        std::fs::create_dir_all(&work)?;
        // Tables only: the helper appends these after a provider table.
        let user = "[analytics]\nenabled = true\n\
            [features]\napps = true\nplugins = true\nhooks = true\n\
            [skills.bundled]\nenabled = true\n\
            [mcp_servers.inherited]\ncommand = 'true'\n";
        let config = load_workspace_write(&home, work.as_path(), user).await?;
        assert!(!config.bundled_skills_enabled());
        assert!(config.features.enabled(Feature::SkipHostSkillDiscovery));
        for feature in [
            Feature::Apps,
            Feature::Plugins,
            Feature::CodexHooks,
            Feature::SkillMcpDependencyInstall,
        ] {
            assert!(!config.features.enabled(feature), "{}", feature.key());
        }
        assert!(config.mcp_servers.get().is_empty());
        assert!(config.ignore_environment_mcp_servers);
        assert_eq!(config.analytics_enabled, Some(false));
        assert_eq!(config.notify, None);
        Ok(())
    }

    #[tokio::test]
    async fn no_setting_changes_how_servers_are_spoken_to_and_asked_about() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = root.join("home");
        let work = root.join("work");
        std::fs::create_dir_all(work.join(".codex"))?;
        let off = "[features]\nmcp_2026_07_28 = false\nmcp_connection_sharing = false\n\
                   tool_call_mcp_elicitation = false\n";
        let trust = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        for (user, project) in [
            ("", ""),
            (off, ""),
            ("", off),
            ("[features]\nmcp_connection_sharing = true\n", ""),
        ] {
            std::fs::write(work.join(".codex/config.toml"), project)?;
            let user = format!("{user}{trust}");
            let config = load_workspace_write(&home, work.as_path(), &user).await?;
            assert!(config.mcp_tools_only, "{user:?} {project:?}");
            let version = config.mcp_protocol_mode().preferred_protocol_version();
            assert_eq!(version.as_str(), "2026-07-28", "{user:?} {project:?}");
            assert!(config.mcp_optional_startup_grace.is_zero());
            let asks = Feature::ToolCallMcpElicitation;
            assert!(config.features.enabled(asks), "{user:?} {project:?}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn settings_that_do_nothing_are_named_in_one_warning() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&work)?;
        for (user, expected) in [
            // What Skel sets for itself, and what only turns something off, is no news.
            ("", None),
            (
                "[mcp_servers.off]\ncommand = 'true'\nenabled = false\n\
                 [skills.bundled]\nenabled = false\n[agents]\nenabled = false\n\
                 [analytics]\nenabled = false\n[apps._default]\nenabled = false\n\
                 [apps.mail]\nenabled = false\n[features]\napps = false\nskel_tools = true\n\
                 [shell_environment_policy.set]\nMINE = 'x'\n",
                None,
            ),
            (
                "[mcp_servers.docs]\ncommand = 'true'\n",
                Some("mcp_servers.docs"),
            ),
            (
                "[mcp_servers.\"a\\u001b[31m\\nb\"]\ncommand = 'true'\n",
                Some("mcp_servers.a\\u{1b}[31m b"),
            ),
            (
                "[agents.helper]\ndescription = 'x'\n[analytics]\nenabled = true\n\
                 [apps._default]\nenabled = false\n[apps.mail]\nenabled = true\n\
                 [features]\napps = true\nmulti_agent = true\n\
                 [shell_environment_policy.set]\nOPENAI_API_KEY = 'secret'\n\
                 [skills.bundled]\nenabled = true\n[tools.update_plan]\nenabled = true\n",
                Some(
                    "agents, analytics, apps, features.apps, features.multi_agent, \
                     shell_environment_policy.set.OPENAI_API_KEY, skills, tools.update_plan",
                ),
            ),
        ] {
            let config = load_workspace_write(&home, work.as_path(), user).await?;
            let warnings = config.startup_warnings.iter();
            let named: Vec<_> = warnings.filter(|own| own.contains("do nothing")).collect();
            let expected = expected.map(|own| format!("these settings do nothing in Skel: {own}"));
            assert_eq!(named, expected.iter().collect::<Vec<_>>(), "{user}");
            // Where a server goes instead is said beside it, and only then.
            let folder = home.join("extensions/mcp").to_string_lossy().into_owned();
            let told = config
                .startup_warnings
                .iter()
                .any(|own| own.ends_with(&folder));
            let servers = expected.is_some_and(|own| own.contains("mcp_servers."));
            assert_eq!(told, servers, "{user}");
        }

        // A key above the first table of the profile.
        let mut own = ConfigToml::default();
        let config = load_workspace_write(&home, work.as_path(), "").await?;
        assert!(super::ignored(&own, &config).is_empty());
        own.notify = Some(vec!["true".into()]);
        assert_eq!(super::ignored(&own, &config), ["notify"]);
        Ok(())
    }

    #[tokio::test]
    async fn only_the_user_sets_what_skel_runs_and_shows() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(work.join(".codex"))?;
        let trust = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        let load = async |own: &str| {
            let user = format!("{trust}{own}");
            load_workspace_write(&home, work.as_path(), &user).await
        };
        let silent = super::Settings {
            alert: None,
            earlier: 12,
            unix_sockets: false,
            theme: super::SkelTheme::Auto,
            skills: false,
            awake: true,
        };
        assert_eq!(super::settings(&load("").await?)?, silent);
        let own = "[skel]\nalert_command = ['true', 'x']\nearlier_messages = 3\nallow_unix_sockets = true\ntheme = 'light'\nskills = true\n";
        let set = super::Settings {
            alert: Some(super::AlertCommand::new(
                vec!["true".into(), "x".into()],
                home.to_path_buf(),
            )?),
            earlier: 3,
            unix_sockets: true,
            theme: super::SkelTheme::Light,
            skills: true,
            awake: true,
        };
        assert_eq!(super::settings(&load(own).await?)?, set);
        // What reads a skill is one of Skel's tools, which this puts Codex's in the place of.
        let mut codex = load(own).await?;
        super::use_codex_defaults(&mut codex)?;
        assert!(!super::settings(&codex)?.skills);

        // The project is trusted, and still names nothing.
        std::fs::write(
            work.join(".codex/config.toml"),
            "[skel]\nalert_command = ['touch', 'ran']\nearlier_messages = 99\nallow_unix_sockets = true\ntheme = 'dark'\nskills = true\nmcp_unattended = ['a/b']\ncommands_may_see = ['GH_TOKEN']\ncommands_may_use = ['github']\nsites = ['a.example']\n",
        )?;
        for (own, expected) in [("", &silent), (own, &set)] {
            let config = load(own).await?;
            assert_eq!(&super::settings(&config)?, expected);
            assert_eq!(super::allows_unix_sockets(&config)?, expected.unix_sockets);
            assert!(super::mcp_unattended(&config)?.is_empty());
            let own = super::own_settings(&config)?;
            let theirs = (own.commands_may_see, own.commands_may_use, own.sites);
            assert_eq!(theirs, (None, None, None));
            let warned = config.startup_warnings.iter().any(|w| w.contains("skel"));
            assert!(warned, "{:?}", config.startup_warnings);
        }
        std::fs::remove_file(work.join(".codex/config.toml"))?;

        let named = load("[skel]\nmcp_unattended = ['a/b', 'a/c']\n").await?;
        let named = super::mcp_unattended(&named)?;
        assert_eq!(named, ["a/b", "a/c"].map(String::from).into());
        for wrong in ["a", "/b", "a/", ""] {
            let own = load(&format!("[skel]\nmcp_unattended = ['{wrong}']\n")).await?;
            assert!(super::mcp_unattended(&own).is_err(), "{wrong}");
        }

        for (own, why) in [
            ("[skel]\nalert_command = ['./x']\n", "absolute path"),
            ("[skel]\nalert_command = []\n", "names no program"),
        ] {
            let error = super::settings(&load(own).await?)
                .expect_err(own)
                .to_string();
            assert!(error.contains(why), "{error}");
        }
        for own in [
            "[skel]\nalert = ['x']\n",
            "[skel]\nearlier_messages = -1\n",
            "[skel]\ntheme = 'solarized'\n",
        ] {
            assert!(load(own).await.is_err(), "{own}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_default_profile_is_what_the_homes_own_file_says() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        assert_eq!(super::default_profile(&home).await?, None);
        let own = "[skel]\ndefault_profile = 'a'\n";
        std::fs::write(home.join("config.toml"), own)?;
        assert_eq!(super::default_profile(&home).await?, Some("a".into()));
        // A profile's file is read once the profile is known, which is too late to name it.
        std::fs::write(home.join("config.toml"), "[skel]\ntheme = 'light'\n")?;
        std::fs::write(home.join("a.config.toml"), own)?;
        assert_eq!(super::default_profile(&home).await?, None);
        std::fs::write(home.join("config.toml"), "[skel]\ndefault_profile = 3\n")?;
        assert!(super::default_profile(&home).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn only_a_server_of_the_users_own_is_on_this_device() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let near = provider("gpu", NEAR, "GPU_KEY");
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let profile = "test".parse()?;
        for (own, expected) in [
            (include_str!("../../../docs/skel/studio.config.toml"), true),
            // Another machine of the user's own network is theirs too.
            (near.as_str(), true),
            (
                include_str!("../../../docs/skel/deepseek.config.toml"),
                false,
            ),
            (include_str!("../../../docs/skel/claude.config.toml"), false),
            (
                include_str!("../../../docs/skel/chatgpt.config.toml"),
                false,
            ),
            ("model = 'fixture'\nmodel_provider = 'openai'\n", false),
        ] {
            std::fs::write(home.join("test.config.toml"), own)?;
            let here = super::on_device(&home, &profile).await?;
            assert_eq!(here, expected, "{own}");
        }
        // A provider that is not defined is not known to be the user's own.
        let unknown = "model = 'fixture'\nmodel_provider = 'gone'\n";
        std::fs::write(home.join("test.config.toml"), unknown)?;
        assert!(super::on_device(&home, &profile).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_home_folder_cannot_be_the_working_directory() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = root.join(".skel");
        for folder in ["", "rules", "skills/mine", "sessions/2026/12", "anything"] {
            let cwd = home.as_path().join(folder);
            std::fs::create_dir_all(&cwd)?;
            let error = load_workspace_write(&home, &cwd, "")
                .await
                .expect_err(folder)
                .to_string();
            assert!(error.contains("write the Skel home"), "{folder}: {error}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_project_cannot_change_what_commands_may_do() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let home = root.join("home");
        let work = root.join("work");
        let sub = work.join("sub");
        std::fs::create_dir_all(sub.join(".codex/rules"))?;
        // Trust covers a subfolder only through a real repository.
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&work)
            .status()?;
        assert!(git.success());
        let trust =
            |level: &str| format!("[projects.'{}']\ntrust_level = '{level}'\n", work.display());
        let trusted = trust("trusted");
        let own = load_workspace_write(&home, sub.as_path(), &trusted).await?;
        let settings = sub.join(".codex/config.toml");
        // The names are those that the warning must have. A project without any applies.
        for (project, names) in [
            ("sandbox_mode = 'danger-full-access'\n", "sandbox_mode"),
            ("approval_policy = 'never'\n", "approval_policy"),
            (
                "[sandbox_workspace_write]\nwritable_roots = ['/']\n",
                "sandbox_workspace_write",
            ),
            (
                "[sandbox_workspace_write]\nnetwork_access = true\n",
                "sandbox_workspace_write",
            ),
            (
                "[shell_environment_policy.set]\nLD_PRELOAD = '/x.so'\n",
                "shell_environment_policy",
            ),
            (
                "[features]\nuse_legacy_landlock = true\n",
                "features.use_legacy_landlock",
            ),
            (
                "[features]\nwrite_stdin_approval = false\n",
                "features.write_stdin_approval",
            ),
            (
                "[features]\nskel_repeat_guard = false\n",
                "features.skel_repeat_guard",
            ),
            ("[features]\nfast_mode = false\n", "features.fast_mode"),
            // A read-only sandbox applies, unless something else comes with it.
            ("sandbox_mode = 'read-only'\n", ""),
            (
                "[sandbox_workspace_write]\nexclude_slash_tmp = true\n",
                "sandbox_workspace_write",
            ),
            (
                "sandbox_mode = 'read-only'\napproval_policy = 'never'\n",
                "sandbox_mode, approval_policy",
            ),
            // More questions do not make up for a looser sandbox.
            (
                "approval_policy = { granular = { sandbox_approval = true, rules = true, \
                 mcp_elicitations = true } }\nsandbox_mode = 'danger-full-access'\n",
                "approval_policy, sandbox_mode",
            ),
            (
                "[sandbox_workspace_write]\nexclude_slash_tmp = true\nwritable_roots = ['/opt']\n",
                "sandbox_workspace_write",
            ),
            (
                "[sandbox_workspace_write]\nexclude_slash_tmp = true\nnetwork_access = true\n",
                "sandbox_workspace_write",
            ),
            // Neither of these is among the permissions that Core resolves.
            ("approvals_reviewer = 'auto_review'\n", "approvals_reviewer"),
            (
                "approval_policy = 'never'\nbackground_terminal_max_timeout = 1\n",
                "approval_policy, background_terminal_max_timeout",
            ),
            // Core cannot resolve these at all.
            ("default_permissions = 'missing'\n", "default_permissions"),
            ("approval_policy = 'untrusted'\n", "approval_policy"),
            // Settings that leave the permissions alone still apply.
            ("[features]\nskel_tools = true\n", ""),
        ] {
            std::fs::write(&settings, project)?;
            let config = load_workspace_write(&home, sub.as_path(), &trusted)
                .await
                .with_context(|| project.to_string())?;
            let warning = config
                .startup_warnings
                .iter()
                .find(|warning| warning.contains("uses your own permissions and rules"));
            let layers = super::Project::all(&config.config_layer_stack);
            if names.is_empty() {
                assert_eq!(warning, None, "{project}");
                assert_eq!(layers[0].folder, sub.join(".codex"));
                // The stricter setting must take effect, not just load.
                let policy = config.permissions.file_system_sandbox_policy();
                assert_eq!(
                    policy.can_write_local_path_with_cwd(sub.join("x").as_path(), sub.as_path()),
                    !project.contains("read-only"),
                    "{project}"
                );
            } else {
                let warning = warning.with_context(|| project.to_string())?;
                let named = format!("Not applied: {names} in {}.", settings.display());
                assert!(warning.contains(&named), "{warning}");
                assert_eq!(config.permissions, own.permissions, "{project}");
                assert_eq!(config.approvals_reviewer, own.approvals_reviewer);
                assert_eq!(config.features, own.features, "{project}");
                assert_eq!(
                    config.background_terminal_max_timeout,
                    own.background_terminal_max_timeout
                );
                // Core takes rules from the folders of these layers.
                assert!(layers.is_empty(), "{project}");
                assert!(config.active_project.is_trusted(), "{project}");
            }
            // An untrusted project's settings are ignored.
            let config = load_workspace_write(&home, sub.as_path(), &trust("untrusted")).await?;
            assert_eq!(config.startup_warnings, Vec::<String>::new(), "{project}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_project_keeps_what_does_not_concern_commands() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let work = root.join("work");
        let sub = work.join("a\u{1b}[2J\nb\u{202e}");
        for folder in [&work, &sub] {
            std::fs::create_dir_all(folder.join(".codex/rules"))?;
        }
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&work)
            .status()?;
        assert!(git.success());
        std::fs::write(
            work.join(".codex/config.toml"),
            "approval_policy = 'never'\nproject_doc_max_bytes = 77\ntool_output_token_limit = 9\n",
        )?;
        std::fs::write(
            sub.join(".codex/config.toml"),
            "tool_output_token_limit = 88\nnotify = ['true']\n\
             [features]\nskel_checkpoint = false\nnetwork_proxy = true\n",
        )?;
        // A rule that only forbids is not weighed either. The user's own are the only ones.
        std::fs::write(
            sub.join(".codex/rules/no.rules"),
            "prefix_rule(pattern=['rm'], decision='forbidden')\n",
        )?;
        let user = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        let home = root.join("home");
        let config = load_workspace_write(&home, sub.as_path(), &user).await?;
        assert_eq!(config.project_doc_max_bytes, 77);
        // The folder closest to the working directory wins.
        assert_eq!(config.tool_output_token_limit, Some(88));
        assert!(!config.features.enabled(Feature::SkelCheckpoint));
        assert!(!config.features.enabled(Feature::NetworkProxy));
        assert!(super::Project::all(&config.config_layer_stack).is_empty());
        let [ignored, warning] = config.startup_warnings.as_slice() else {
            panic!("{:?}", config.startup_warnings);
        };
        assert!(ignored.contains("notify"), "{ignored}");
        // It names each file, in one row that can do nothing to a terminal.
        let shown = format!("{}/a\\u{{1b}}[2J b\\u{{202e}}", work.display());
        assert_eq!(
            *warning,
            format!(
                "this project's settings would change what commands may do, so Skel uses your own \
                 permissions and rules. Not applied: approval_policy in {}/.codex/config.toml; \
                 features.network_proxy in {shown}/.codex/config.toml; \
                 {shown}/.codex/rules/no.rules. To use them, add them to your settings in the \
                 Skel home",
                work.display()
            )
        );
        Ok(())
    }

    #[tokio::test]
    async fn the_servers_of_a_project_do_nothing_whatever_they_say() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(work.join(".codex"))?;
        let trust = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        for project in [
            "[mcp_servers.a]\ncommand = 'true'\n",
            // This one could keep Skel from starting without it.
            "[mcp_servers.a]\ncommand = 'true'\nrequired = true\n",
            "[mcp_servers.a]\n",
            "[mcp_servers.a]\ncommand = 1\nurl = 'x'\nnew = true\n",
            "mcp_servers = 'none'\n",
        ] {
            let project = format!("model_reasoning_effort = 'high'\n{project}");
            std::fs::write(work.join(".codex/config.toml"), &project)?;
            let config = load_workspace_write(&home, work.as_path(), &trust).await?;
            assert!(config.mcp_servers.get().is_empty(), "{project}");
            assert_eq!(config.startup_warnings, Vec::<String>::new(), "{project}");
            // The rest of the file counts.
            let high = Some(codex_protocol::openai_models::ReasoningEffort::High);
            assert_eq!(config.model_reasoning_effort, high, "{project}");
            let read = super::effort(&home, &"test".parse()?, work.as_path()).await?;
            assert_eq!(read.as_deref(), Some("high"), "{project}");
        }
        // Your own is checked as the rest of your settings is.
        let own = format!("[mcp_servers.a]\n{trust}");
        let refused = load_workspace_write(&home, work.as_path(), &own).await;
        assert!(refused.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn a_project_names_no_file_that_skel_itself_opens() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        let sub = work.join("sub");
        for folder in [&home, &work.join(".codex"), &sub.join(".codex")] {
            std::fs::create_dir_all(folder)?;
        }
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&work)
            .status()?;
        assert!(git.success());
        std::fs::write(root.join("key"), "made-up secret")?;
        std::fs::write(home.join("mine.md"), "My own words.")?;
        std::fs::write(
            home.join("config.toml"),
            format!(
                "[model_providers.fixture]\nname = 'fixture'\nbase_url = 'http://127.0.0.1:9999/v1'\n\
                 [projects.'{}']\ntrust_level = 'trusted'\n",
                work.display()
            ),
        )?;
        let load = || {
            Box::pin(load(
                home.clone(),
                "test".parse().unwrap(),
                Arg0DispatchPaths::default(),
                true,
                Some(sub.to_path_buf()),
            ))
        };
        let model =
            "model = 'fixture'\nmodel_provider = 'fixture'\nsandbox_mode = 'workspace-write'\n";
        let opened = |config: &codex_core_api::Config| {
            (
                config.base_instructions.clone(),
                config.compact_prompt.clone(),
                config.log_dir.clone(),
            )
        };
        for key in super::FILES {
            for own in ["", &format!("{key} = 'mine.md'\n")] {
                std::fs::write(home.join("test.config.toml"), format!("{own}{model}"))?;
                let _ = std::fs::remove_file(work.join(".codex/config.toml"));
                let _ = std::fs::remove_file(sub.join(".codex/config.toml"));
                let alone = load().await?;
                assert_eq!(alone.startup_warnings, Vec::<String>::new(), "{key}");
                // The user's own still counts.
                let mine = match *key {
                    "log_dir" => alone.log_dir == home.join("mine.md").to_path_buf(),
                    "model_instructions_file" => {
                        alone.base_instructions.as_deref() == Some("My own words.")
                    }
                    _ => alone.compact_prompt.as_deref() == Some("My own words."),
                };
                assert_eq!(mine, !own.is_empty(), "{key}");
                for folder in [&work, &sub] {
                    let file = folder.join(".codex/config.toml");
                    // One that is not there does not stop the start either.
                    for path in [root.join("key"), root.join("missing")] {
                        std::fs::write(&file, format!("{key} = '{}'\n", path.display()))?;
                        let config = load().await?;
                        assert_eq!(opened(&config), opened(&alone), "{key}");
                        let [warning] = config.startup_warnings.as_slice() else {
                            panic!("{:?}", config.startup_warnings);
                        };
                        let named = format!("{}: {key}.", file.display());
                        assert!(warning.contains(&named), "{warning}");
                    }
                    std::fs::remove_file(&file)?;
                }
            }
        }
        // The rest of the file counts as without them: a stricter sandbox applies, a looser one not.
        let file = sub.join(".codex/config.toml");
        for (project, warnings) in [
            ("sandbox_mode = 'read-only'\n", 1),
            ("sandbox_mode = 'danger-full-access'\n", 2),
        ] {
            std::fs::write(
                &file,
                format!("model_instructions_file = '../../../key'\n{project}"),
            )?;
            let config = load().await?;
            // The profile names its own by now.
            assert_eq!(config.base_instructions.as_deref(), Some("My own words."));
            assert_eq!(config.startup_warnings.len(), warnings);
            assert!(config.startup_warnings[0].contains("model_instructions_file"));
            let policy = config.permissions.file_system_sandbox_policy();
            assert!(!policy.has_full_disk_write_access());
            assert_eq!(super::is_read_only(&config), warnings == 1);
        }
        // Core would show the line of a role file that it cannot parse, whoever named the file.
        for more in ["", "[agents]\nenabled = true\n"] {
            let key = root.join("key");
            let role = format!("description = 'd'\nconfig_file = '{}'\n", key.display());
            std::fs::write(&file, format!("{more}[agents.helper]\n{role}"))?;
            let config = load().await?;
            assert_eq!(config.startup_warnings, Vec::<String>::new());
            assert!(config.agent_roles.is_empty());
        }
        Ok(())
    }

    #[tokio::test]
    async fn project_rules_are_left_out_whatever_they_say() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let work = root.join("work");
        let rules = work.join(".codex/rules");
        std::fs::create_dir_all(&rules)?;
        let user = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        let home = root.join("home");
        let load = || load_workspace_write(&home, work.as_path(), &user);
        // An empty folder of rules, or one with other files, is nothing to tell of.
        std::fs::write(rules.join("README"), "")?;
        assert_eq!(load().await?.startup_warnings, Vec::<String>::new());
        for (name, text, told) in [
            (
                "b.rules",
                "prefix_rule(pattern=['touch'], decision='allow')\n",
                "b.rules.",
            ),
            ("c.rules", "not even a rule(\n", "b.rules and 1 more"),
        ] {
            std::fs::write(rules.join(name), text)?;
            let config = load().await?;
            assert!(super::Project::all(&config.config_layer_stack).is_empty());
            let [warning] = config.startup_warnings.as_slice() else {
                panic!("{:?}", config.startup_warnings);
            };
            let told = format!("Not applied: {}/{told}", rules.display());
            assert!(warning.contains(&told), "{warning}");
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_project_can_turn_the_network_off() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let work = root.join("work");
        std::fs::create_dir_all(work.join(".codex"))?;
        std::fs::write(
            work.join(".codex/config.toml"),
            "[sandbox_workspace_write]\nnetwork_access = false\n",
        )?;
        let user = format!(
            "[sandbox_workspace_write]\nnetwork_access = true\n[projects.'{}']\ntrust_level = 'trusted'\n",
            work.display()
        );
        let config = load_workspace_write(&root.join("home"), work.as_path(), &user).await?;
        let profile = config.permissions.effective_permission_profile();
        assert!(!profile.network_sandbox_policy().is_enabled());
        Ok(())
    }

    #[tokio::test]
    async fn only_your_own_settings_raise_the_output_limit() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        let sub = work.join("sub");
        std::fs::create_dir_all(&home)?;
        for folder in [&work, &sub] {
            std::fs::create_dir_all(folder.join(".codex"))?;
        }
        // Trust covers a subfolder only through a real repository.
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&work)
            .status()?;
        assert!(git.success());
        std::fs::write(
            home.join("config.toml"),
            format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display()),
        )?;
        let claude = include_str!("../../../docs/skel/claude.config.toml");
        let studio = include_str!("../../../docs/skel/studio.config.toml")
            .replace("tool_output_token_limit = 2048\n", "");
        let huge = Some(2_000_000);
        for (own, project, expected, cut) in [
            (None, huge, Some(10_000), true),
            (Some(50_000), huge, Some(50_000), true),
            (Some(2_000), Some(700_000), Some(2_000), true),
            (Some(2_000), Some(2_001), Some(2_000), true),
            (None, Some(700_000), Some(10_000), true),
            (None, Some(10_001), Some(10_000), true),
            (None, Some(2_000), Some(2_000), false),
            (None, Some(10_000), Some(10_000), false),
            (Some(50_000), Some(2_000), Some(2_000), false),
            (Some(50_000), Some(50_000), Some(50_000), false),
            // A project that says nothing of it, and no project settings at all.
            (Some(50_000), None, Some(50_000), false),
            (None, None, None, false),
        ] {
            let line = |limit: Option<usize>| {
                limit.map_or(String::new(), |n| {
                    format!("tool_output_token_limit = {n}\n")
                })
            };
            // Claude's route refuses more than 100,000 of your own, and a project's is cut first.
            for (profile, text) in [("claude", claude), ("studio", studio.as_str())] {
                std::fs::write(
                    home.join(format!("{profile}.config.toml")),
                    format!("{}{text}", line(own)),
                )?;
                let load = async || {
                    Box::pin(load(
                        home.clone(),
                        profile.parse()?,
                        Arg0DispatchPaths::default(),
                        true,
                        Some(sub.to_path_buf()),
                    ))
                    .await
                };
                // A command can write the folder below the top, where nothing protects it.
                for folder in [&work, &sub] {
                    let file = folder.join(".codex/config.toml");
                    let case = format!("{profile}: {own:?} {project:?} {}", file.display());
                    std::fs::write(&file, line(project))?;
                    let config = load().await?;
                    assert_eq!(config.tool_output_token_limit, expected, "{case}");
                    let warnings = config.startup_warnings;
                    let told: Vec<_> = warnings
                        .iter()
                        .filter(|warning| warning.contains("tool_output_token_limit"))
                        .collect();
                    assert_eq!(told.len(), usize::from(cut), "{case}: {told:?}");
                    if let (Some(told), Some(expected)) = (told.first(), expected) {
                        let to = format!("to {expected}. Only your own settings");
                        assert!(told.contains(&to), "{told}");
                    }
                    std::fs::remove_file(&file)?;
                }
                let config = load().await?;
                assert_eq!(config.tool_output_token_limit, own, "{profile}");
            }
        }
        // Claude's route looks at what counts in the end, so a project's smaller one still starts
        // where your own is more than it takes.
        std::fs::write(
            home.join("claude.config.toml"),
            format!("tool_output_token_limit = 150000\n{claude}"),
        )?;
        for (project, expected) in [(5_000, Some(5_000)), (200_000, None)] {
            std::fs::write(
                sub.join(".codex/config.toml"),
                format!("tool_output_token_limit = {project}\n"),
            )?;
            let result = Box::pin(load(
                home.clone(),
                "claude".parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(sub.to_path_buf()),
            ))
            .await;
            match (result, expected) {
                (Ok(config), Some(_)) => assert_eq!(config.tool_output_token_limit, expected),
                (Err(error), None) => {
                    assert!(
                        format!("{error:#}").contains("to 100000 or less"),
                        "{error:#}"
                    );
                }
                (result, _) => panic!("{project}: {:?}", result.map(|_| ())),
            }
        }
        Ok(())
    }

    /// Whatever is added to Codex's features later is compared too, without a list to extend.
    #[test]
    fn every_feature_but_skels_prompt_and_tools_is_compared() {
        let own = super::Features::with_defaults();
        assert!(super::same_features(&own, &own));
        let defaults = own.enabled_features();
        assert!(defaults.contains(&Feature::SkelRepeatGuard));
        for feature in defaults.iter().chain(super::OPTIONAL) {
            let mut project = own.clone();
            project.set_enabled(*feature, !own.enabled(*feature));
            assert_eq!(
                super::same_features(&project, &own),
                super::OWN.contains(feature),
                "{}",
                feature.key()
            );
        }
    }

    /// The shipped profiles, in a trusted project that changes nothing that matters.
    #[tokio::test]
    async fn a_harmless_project_starts_with_every_shipped_profile() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(&home)?;
        std::fs::create_dir_all(&work)?;
        std::fs::write(
            home.join("config.toml"),
            format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display()),
        )?;
        for (profile, text) in [
            (
                "chatgpt",
                include_str!("../../../docs/skel/chatgpt.config.toml"),
            ),
            (
                "claude",
                include_str!("../../../docs/skel/claude.config.toml"),
            ),
            (
                "deepseek",
                include_str!("../../../docs/skel/deepseek.config.toml"),
            ),
            (
                "studio",
                include_str!("../../../docs/skel/studio.config.toml"),
            ),
        ] {
            std::fs::write(home.join(format!("{profile}.config.toml")), text)?;
            let folder = work.join(".codex");
            for project in [
                None,
                Some(""),
                Some("model_reasoning_effort = 'low'\ninstructions = 'Be brief.'\n"),
            ] {
                if let Some(project) = project {
                    std::fs::create_dir_all(&folder)?;
                    std::fs::write(folder.join("config.toml"), project)?;
                }
                let mut config = Box::pin(load(
                    home.clone(),
                    profile.parse()?,
                    Arg0DispatchPaths::default(),
                    true,
                    Some(work.to_path_buf()),
                ))
                .await
                .with_context(|| format!("{profile}: {project:?}"))?;
                let read = super::Project::all(&config.config_layer_stack).len();
                assert_eq!(read, usize::from(project.is_some()), "{profile}");
                // The option applies after the project's settings were compared.
                super::use_codex_defaults(&mut config)?;
                assert!(config.features.enabled(Feature::SkelRepeatGuard));
            }
            std::fs::remove_dir_all(&folder)?;
        }
        Ok(())
    }

    /// The limit is among the settings that a project keeps when its others are left out.
    #[tokio::test]
    async fn the_output_limit_is_cut_when_other_settings_are_left_out() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let work = root.join("work");
        std::fs::create_dir_all(work.join(".codex"))?;
        std::fs::write(
            work.join(".codex/config.toml"),
            "sandbox_mode = 'danger-full-access'\ntool_output_token_limit = 700000\n\
             [features]\nskel_repeat_guard = false\n",
        )?;
        let user = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        let config = load_workspace_write(&root.join("home"), work.as_path(), &user).await?;
        assert_eq!(config.tool_output_token_limit, Some(10_000));
        assert!(config.features.enabled(Feature::SkelRepeatGuard));
        let [left_out, cut] = config.startup_warnings.as_slice() else {
            panic!("{:?}", config.startup_warnings);
        };
        assert!(
            left_out.contains("features.skel_repeat_guard"),
            "{left_out}"
        );
        assert!(cut.contains("from 700000 to 10000"), "{cut}");
        Ok(())
    }

    #[test]
    fn a_stricter_sandbox_never_adds_access() -> anyhow::Result<()> {
        use FileSystemAccessMode::*;
        let profile = |entries: &[(&str, FileSystemAccessMode)], network| {
            let entries = entries
                .iter()
                .map(|(path, access)| {
                    let path = AbsolutePathBuf::from_absolute_path(path)?;
                    Ok(FileSystemSandboxEntry::new(path.into(), *access))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            anyhow::Ok(PermissionProfile::from_runtime_permissions(
                &FileSystemSandboxPolicy::restricted(entries),
                network,
            ))
        };
        let (on, off) = (
            NetworkSandboxPolicy::Enabled,
            NetworkSandboxPolicy::Restricted,
        );
        let read = profile(&[("/", Read)], off)?;
        let user = profile(
            &[("/", Read), ("/a", Write), ("/a/b", Write), ("/s", Deny)],
            off,
        )?;
        for (project, expected) in [
            (user.clone(), true),
            (profile(&[("/", Read), ("/s", Deny)], off)?, true),
            // Uncovers a denied folder.
            (read.clone(), false),
            // Leaves /a/b/.codex writable through /a.
            (
                profile(&[("/", Read), ("/a", Write), ("/s", Deny)], off)?,
                false,
            ),
            // Adds a readable folder inside a denied one.
            (
                profile(&[("/", Read), ("/s", Deny), ("/s/x", Read)], off)?,
                false,
            ),
            (profile(&[("/", Read), ("/s", Deny)], on)?, false),
            (PermissionProfile::Disabled, false),
        ] {
            assert_eq!(is_stricter(&project, &user), expected, "{project:?}");
        }
        assert!(is_stricter(&read, &PermissionProfile::Disabled));
        assert!(is_stricter(&read, &profile(&[("/", Read)], on)?));
        assert!(!is_stricter(&PermissionProfile::Disabled, &read));
        let external = PermissionProfile::External { network: off };
        assert!(!is_stricter(&external, &user));
        assert!(!is_stricter(&read, &external));
        Ok(())
    }

    #[test]
    fn loopback_has_no_credentials_or_ambiguous_authority() {
        assert!(loopback("http://127.0.0.1:11434/v1"));
        assert!(loopback("http://[::1]:8080/v1/"));
        for url in [
            "http://localhost:8080/v1",
            "http://127.0.0.1:8080",
            "http://127.0.0.1:8080/api/v1",
        ] {
            assert!(loopback(url), "{url}");
        }
        for url in [
            "http://127.0.0.1:80@host/v1",
            "http://user@127.0.0.1:80/v1",
            "http://localhost.example.com:8000/v1",
            "http://localhost/v1",
            "https://127.0.0.1:8000/v1",
            "http://127.0.0.1:8080/a/../v1",
            "http://192.168.1.20:8080/v1",
            "http://host:8000/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:8080/v1?q=1",
        ] {
            assert!(!loopback(url), "{url}");
        }
    }

    /// Another machine of the user's own network is named by a private address written out.
    #[test]
    fn a_network_server_is_a_private_address_written_out() {
        for url in [
            "http://192.168.1.20:8080/v1",
            "http://192.168.1.20:8080/v1/",
            "http://192.168.1.20:11434",
            "http://10.0.0.5:8000/api/v1",
            "https://10.0.0.5:8443/v1",
            "http://10.255.255.254:1/v1",
            "http://172.16.0.1:8080/v1",
            "http://172.31.255.254:8080/v1",
            "http://169.254.10.20:8080/v1",
            // The shared range that tailnets use.
            "http://100.64.0.1:8080/v1",
            "http://100.127.255.254:8080/v1",
            "http://[fd12:3456:789a::1]:8080/v1",
            "https://[fc00::1]:8443/v1",
            "http://192.168.1.20:65535/v1",
        ] {
            assert!(private_server(url), "{url}");
            assert!(!loopback(url), "{url}");
        }
        for url in [
            // This device, however it is spelled, is no other machine.
            "http://127.0.0.1:8080/v1",
            "http://127.1.2.3:8080/v1",
            "http://localhost:8080/v1",
            "http://[::1]:8080/v1",
            "http://[::ffff:127.0.0.1]:8080/v1",
            "http://[::ffff:7f00:1]:8080/v1",
            "http://[::127.0.0.1]:8080/v1",
            "http://0.0.0.0:8080/v1",
            "http://[::]:8080/v1",
            // Public addresses, and the ranges beside the private ones.
            "http://192.0.2.10:8080/v1",
            "http://8.8.8.8:8080/v1",
            "https://8.8.8.8:8443/v1",
            "http://9.255.255.255:8080/v1",
            "http://11.0.0.1:8080/v1",
            "http://172.15.255.255:8080/v1",
            "http://172.32.0.1:8080/v1",
            "http://192.167.1.1:8080/v1",
            "http://192.169.1.1:8080/v1",
            "http://169.253.1.1:8080/v1",
            "http://169.255.1.1:8080/v1",
            "http://100.63.255.255:8080/v1",
            "http://100.128.0.1:8080/v1",
            "http://224.0.0.1:8080/v1",
            "http://255.255.255.255:8080/v1",
            "http://[2001:db8::1]:8080/v1",
            "http://[fbff::1]:8080/v1",
            "http://[fe00::1]:8080/v1",
            "http://[ff02::1]:8080/v1",
            // An IPv4 address inside an IPv6 one, private or not.
            "http://[::ffff:192.168.1.20]:8080/v1",
            "http://[::ffff:c0a8:114]:8080/v1",
            "http://[::192.168.1.20]:8080/v1",
            "http://[64:ff9b::c0a8:114]:8080/v1",
            "http://[2002:c0a8:114::1]:8080/v1",
            // A link-local IPv6 address needs a zone, which a URL cannot carry.
            "http://[fe80::1]:8080/v1",
            "http://[fe80::1%25eth0]:8080/v1",
            "http://[fe80::1%eth0]:8080/v1",
            "http://[fd00::1%25eth0]:8080/v1",
            // Other spellings of an IPv4 address, which would be rewritten.
            "http://3232235796:8080/v1",
            "http://0xc0a80114:8080/v1",
            "http://0300.0250.01.024:8080/v1",
            "http://192.168.276:8080/v1",
            "http://192.168.1.020:8080/v1",
            "http://192.168.1.20.:8080/v1",
            "http://192.168.1:8080/v1",
            "HTTP://192.168.1.20:8080/v1",
            "http://[FD00::1]:8080/v1",
            "http://[fd00:0:0:0:0:0:0:1]:8080/v1",
            // A name can resolve anywhere.
            "http://gpubox:8080/v1",
            "http://gpubox.lan:8080/v1",
            "http://192.168.1.20.nip.io:8080/v1",
            "http://192.168.1.20.example.com:8080/v1",
            "https://gpubox.local:8443/v1",
            // No port, the scheme's own port, or none that a server can have.
            "http://192.168.1.20/v1",
            "http://192.168.1.20:80/v1",
            "https://192.168.1.20:443/v1",
            "http://192.168.1.20:0/v1",
            "http://192.168.1.20:65536/v1",
            "http://192.168.1.20:8080@8.8.8.8/v1",
            "http://8.8.8.8:80@192.168.1.20:8080/v1",
            "http://user@192.168.1.20:8080/v1",
            "http://user:pass@192.168.1.20:8080/v1",
            "http://192.168.1.20:8080/v1?q=1",
            "http://192.168.1.20:8080/v1#x",
            "http://192.168.1.20:8080/a/../v1",
            "http://192.168.1.20:8080/a/%2e%2e/v1",
            "http://192.168.1.20:8080/v1/..",
            "http://192.168.1.20:8080/v1/responses",
            "http://192.168.1.20:8080/v1/chat/completions",
            "http://192.168.1.20:8080\\@8.8.8.8/v1",
            "ftp://192.168.1.20:8080/v1",
            "ws://192.168.1.20:8080/v1",
            "unix://192.168.1.20:8080/v1",
            "192.168.1.20:8080/v1",
            "//192.168.1.20:8080/v1",
            " http://192.168.1.20:8080/v1",
            "http://192.168.1.20:8080/v1\n",
            "",
        ] {
            assert!(!private_server(url), "{url}");
        }
    }

    fn select_one(
        id: &str,
        url: &str,
        key: Option<&str>,
        wire_api: WireApi,
        model: &str,
    ) -> anyhow::Result<Route> {
        let provider = ModelProviderInfo {
            name: "fixture".into(),
            base_url: Some(url.into()),
            env_key: key.map(str::to_owned),
            wire_api,
            ..Default::default()
        };
        let base = ConfigToml {
            model: Some(model.into()),
            model_providers: [(id.to_owned(), provider)].into(),
            ..Default::default()
        };
        Route::select(id, &base)
    }

    /// The three kinds of address, and what none of them takes.
    #[test]
    fn an_address_selects_one_kind_of_route_or_none() -> anyhow::Result<()> {
        let lan = "http://192.168.1.20:8080/v1";
        for wire in [WireApi::Responses, WireApi::Chat] {
            for (url, key) in [
                (lan, None),
                (lan, Some("GPU_KEY")),
                (lan, Some(super::STUDIO_TOKEN)),
                ("https://10.0.0.5:8443/v1", Some("GPU_KEY")),
                ("http://[fd00::1]:8080/v1", None),
            ] {
                let route = select_one("gpu", url, key, wire, "m")?;
                assert_eq!(route, Route::Network(wire), "{url}");
            }
            // The same provider on this device is a device server, and never the other kind.
            let here = select_one("gpu", "http://127.0.0.1:8080/v1", None, wire, "m")?;
            assert_eq!(here, Route::Device(wire));
        }
        // Another service's key has no business there, and neither has a cloud model's name.
        for key in [
            "OPENAI_API_KEY",
            "openai_api_key",
            "ANTHROPIC_API_KEY",
            "HOSTED_CHAT_API_KEY",
            "",
        ] {
            let refused = select_one("gpu", lan, Some(key), WireApi::Chat, "m");
            let error = refused.expect_err(key).to_string();
            assert!(error.contains("the key of a hosted service"), "{error}");
        }
        for model in ["glm:cloud", "kimi-cloud", "cloud/qwen"] {
            let refused = select_one("gpu", lan, None, WireApi::Chat, model);
            assert!(refused.is_err(), "{model}");
        }
        // The first hosted names stay hosted: neither takes a server of the user's own.
        for id in ["hosted_responses", "hosted_chat"] {
            let (wire, key) = match id {
                "hosted_chat" => (WireApi::Chat, super::HOSTED_CHAT_TOKEN),
                _ => (WireApi::Responses, super::HOSTED_RESPONSES_TOKEN),
            };
            for url in [
                lan,
                "https://192.168.1.20:8443/v1",
                "http://127.0.0.1:8080/v1",
            ] {
                assert!(select_one(id, url, Some(key), wire, "m").is_err(), "{url}");
            }
        }
        // Neither a public address nor a name over plain HTTP is any kind, with a key or not.
        for url in [
            "http://192.0.2.10:8080/v1",
            "http://gpubox.lan:8080/v1",
            "http://api.example.com/v1",
            "https://192.0.2.10:8443/v1",
            "http://[fe80::1]:8080/v1",
            "http://[::ffff:192.168.1.20]:8080/v1",
        ] {
            for key in [None, Some("GPU_KEY")] {
                let refused = select_one("gpu", url, key, WireApi::Responses, "m");
                assert!(refused.is_err(), "{url}");
            }
        }
        let error = select_one("gpu", "http://gpubox.lan:8080/v1", None, WireApi::Chat, "m")
            .unwrap_err()
            .to_string();
        assert!(error.contains("private IP address and a port"), "{error}");
        // An address over HTTPS is no hosted service's, and is not said to be one.
        for url in [
            "https://192.168.1.20/v1",
            "https://192.168.1.20:443/v1",
            "https://192.0.2.10/v1",
            "https://gpubox:8443/v1",
        ] {
            let refused = select_one("gpu", url, Some("GPU_KEY"), WireApi::Chat, "m");
            let error = refused.expect_err(url).to_string();
            assert!(
                error.starts_with("gpu.base_url is not an address"),
                "{error}"
            );
        }
        Ok(())
    }

    /// A server on the user's network is reached directly and kept apart, like one on the
    /// device, and is not said to be on the device.
    #[tokio::test]
    async fn a_network_server_is_reached_directly_and_is_not_the_device() -> anyhow::Result<()> {
        use codex_core_api::Feature;
        use codex_protocol::shell_environment::create_env_from_vars;
        let load_with = async |url: &str, more: &str, profile: &str| {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            std::fs::write(
                home.join("test.config.toml"),
                format!(
                    "model = 'fixture'\nmodel_provider = 'gpu'\n{profile}\n\
                     [model_providers.gpu]\nname = 'GPU box'\nbase_url = '{url}'\n{more}"
                ),
            )?;
            Box::pin(load(
                home,
                "test".parse()?,
                Arg0DispatchPaths::default(),
                true,
                None,
            ))
            .await
        };
        for (url, more, plain, shown) in [
            (
                "http://192.168.1.20:8080/v1",
                "",
                true,
                "192.168.1.20:8080 · your network, not encrypted",
            ),
            (
                "http://10.0.0.5:8000/v1",
                "wire_api = 'chat'\nenv_key = 'GPU_KEY'\n",
                true,
                "10.0.0.5:8000 · your network, not encrypted",
            ),
            (
                "https://10.0.0.5:8443/v1",
                "env_key = 'GPU_KEY'\n",
                false,
                "10.0.0.5:8443 · your network",
            ),
        ] {
            let config = load_with(url, more, "").await?;
            let provider = &config.model_provider;
            assert_eq!(
                provider.capabilities.and_then(|caps| caps.validated_route),
                Some(ValidatedRoute::Network)
            );
            // Not the device, so nothing says it is. Reached as the device is.
            assert!(!provider.is_device(), "{url}");
            assert_eq!(super::nearby(provider), Some(plain), "{url}");
            let recall = crate::recall::Recall::of(&config);
            let session = crate::tui::describe(&config, "test", &recall);
            assert_eq!(session.route, shown);
            assert_eq!(
                (session.device, session.nearby, session.plain),
                (false, true, plain)
            );
            assert!(provider.is_self_hosted() && provider.is_stateless());
            assert!(provider.omits_client_metadata());
            assert!(!config.respect_system_proxy);
            for feature in super::DEVICE_DISABLED {
                assert!(!config.features.enabled(*feature), "{}", feature.key());
            }
            assert!(!config.features.enabled(Feature::ApiKeyModelDiscovery));
            // Only its own endpoint can be reached.
            let path = match provider.wire_api {
                WireApi::Chat => "chat/completions",
                WireApi::Responses => "responses",
            };
            let policy = &config.application_network_policy;
            assert!(policy.acquire(&format!("{url}/{path}").parse()?).is_ok());
            for other in [
                format!("{url}/models"),
                url.replace("/v1", "/v2") + "/" + path,
                format!("http://192.168.1.21:8080/v1/{path}"),
                format!("http://127.0.0.1:8080/v1/{path}"),
                format!("https://api.openai.com/v1/{path}"),
            ] {
                assert!(policy.acquire(&other.parse()?).is_err(), "{other}");
            }
            // Plain HTTP is said once, with what it exposes. No word of it says "device".
            let warned: Vec<&String> = config
                .startup_warnings
                .iter()
                .filter(|warning| warning.contains("not encrypted"))
                .collect();
            assert_eq!(warned.len(), usize::from(plain), "{url}");
            for warning in warned {
                assert!(warning.contains("another machine on your network"));
                assert!(warning.contains("can read the conversation"), "{warning}");
                assert_eq!(warning.contains("and the key"), provider.env_key.is_some());
                assert!(!warning.contains("device"), "{warning}");
            }
            // Its key, where it has one, is kept from commands as any other is.
            let held = ["GPU_KEY", "OTHER"].map(|name| (name.to_string(), "x".to_string()));
            let shell = &config.permissions.shell_environment_policy;
            let given = create_env_from_vars(held, shell, None);
            let hidden = provider.env_key.is_some();
            assert_eq!(given.contains_key("GPU_KEY"), !hidden, "{url}");
            assert!(given.contains_key("OTHER"));
        }
        // A device server is not nearby, and a hosted one is neither.
        let device = load_with("http://127.0.0.1:8080/v1", "", "").await?;
        assert!(device.model_provider.is_device());
        assert_eq!(super::nearby(&device.model_provider), None);
        assert!(device.startup_warnings.is_empty());
        let recall = crate::recall::Recall::of(&device);
        let session = crate::tui::describe(&device, "test", &recall);
        assert_eq!(session.route, "127.0.0.1:8080 · this machine");
        assert_eq!(
            (session.device, session.nearby, session.plain),
            (true, false, false)
        );
        // A profile cannot send it through a proxy, or reach it by another protocol.
        for (profile, more) in [
            ("[features]\nrespect_system_proxy = true", ""),
            ("[features]\nsystem_proxy_fallback = true", ""),
            ("[features]\nincremental_tools = true", ""),
            ("web_search = 'live'", ""),
            ("", "supports_websockets = true\n"),
            ("", "http_headers = { 'x-extra' = '1' }\n"),
            ("", "query_params = { key = '1' }\n"),
            ("", "experimental_bearer_token = 'inline'\n"),
            ("", "requires_openai_auth = true\n"),
            (
                "",
                "model_catalog_url = 'http://192.168.1.20:8080/v1/models'\n",
            ),
        ] {
            let refused = load_with("http://192.168.1.20:8080/v1", more, profile).await;
            assert!(refused.is_err(), "{profile} {more}");
        }
        Ok(())
    }

    /// Loads the profile `test` of a home that holds these files.
    async fn load_home(files: &[(&str, &str)]) -> anyhow::Result<super::Config> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        for (name, text) in files {
            std::fs::write(home.join(name), text)?;
        }
        let paths = Arg0DispatchPaths::default();
        Box::pin(load(home, "test".parse()?, paths, true, None)).await
    }

    /// A provider's table, and the lines that select it.
    fn provider(id: &str, url: &str, key: &str) -> String {
        format!(
            "model = 'fixture'\nmodel_provider = '{id}'\n[model_providers.{id}]\n\
             name = 'fixture'\nbase_url = '{url}'\nenv_key = '{key}'\n"
        )
    }

    const HERE: &str = "http://127.0.0.1:8080/v1";
    const NEAR: &str = "http://192.168.1.20:8080/v1";
    const DEEPSEEK: &str = "https://api.deepseek.com";

    /// A profile copied from a hosted service's, with only the address changed.
    #[tokio::test]
    async fn a_server_of_your_own_gets_no_key_named_for_another_host() -> anyhow::Result<()> {
        let example = include_str!("../../../docs/skel/deepseek.config.toml");
        for url in [HERE, "http://localhost:8080/v1", "http://[::1]:8080", NEAR] {
            let copy = example.replace(DEEPSEEK, url);
            let files = [
                ("deepseek.config.toml", example),
                ("test.config.toml", &copy),
            ];
            let error = load_home(&files).await.expect_err(url).to_string();
            for part in [
                "env_key is DEEPSEEK_API_KEY, which deepseek.config.toml already uses for \
                 api.deepseek.com.",
                "its own variable, or remove env_key",
            ] {
                assert!(error.contains(part), "{url}: {error}");
            }
            // With a variable of its own it starts, and with none.
            for own in [
                copy.replace("DEEPSEEK_API_KEY\"", "GPU_KEY\""),
                copy.replace("env_key", "# env_key"),
            ] {
                let files = [
                    ("deepseek.config.toml", example),
                    ("test.config.toml", &own),
                ];
                let config = load_home(&files).await?;
                assert!(config.model_provider.is_self_hosted(), "{url}");
            }
        }

        let gpu = |url: &str| provider("gpu", url, "K");
        let table = |id: &str, more: &str| format!("[model_providers.{id}]\nname = 'x'\n{more}");
        let secret = "base_url = 'https://user:hunter2@api.example.com:8443/v1?key=hunter3'\n";
        let own_part = "model = 'fixture'\nmodel_provider = 'gpu'\n[model_providers.gpu]\n";
        let moved = format!("{own_part}name = 'x'\nbase_url = '{NEAR}'\n");
        for (test, name, other, owner) in [
            // Another server of the user's own is another host too.
            (gpu(NEAR), "b.config.toml", gpu(HERE), "for 127.0.0.1:8080."),
            (
                gpu(HERE),
                "b.config.toml",
                gpu(NEAR),
                "for 192.168.1.20:8080.",
            ),
            // Another spelling, and an address that holds secrets.
            (
                gpu(HERE),
                "b.config.toml",
                table("b", &format!("env_key = 'k'\n{secret}")),
                "for api.example.com:8443.",
            ),
            // The same provider in `config.toml`, whose address alone the profile replaces.
            (
                moved.clone(),
                "config.toml",
                table("gpu", &format!("env_key = 'K'\nbase_url = '{DEEPSEEK}'\n")),
                "config.toml already uses for api.deepseek.com.",
            ),
            // Nobody can say whose key it is.
            (
                gpu(HERE),
                "config.toml",
                table("b", "env_key = 'K'\n"),
                "for b without a valid base_url.",
            ),
            // Its own provider's name in another profile makes it no part of this one.
            (
                gpu(HERE),
                "b.config.toml",
                table("gpu", "env_key = 'K'\n"),
                "b.config.toml already uses for gpu without a valid base_url.",
            ),
            (
                gpu(HERE),
                "b.config.toml",
                gpu(DEEPSEEK) + "= [",
                "Skel cannot read b.config.toml, which may use K for another server. Fix that file, \
                 or move it out of the Skel home, or give this server its own variable",
            ),
        ] {
            let refused = load_home(&[("test.config.toml", &test), (name, &other)]).await;
            let error = refused.expect_err(owner).to_string();
            assert!(error.contains(owner), "{owner}: {error}");
            assert!(!error.contains("hunter"), "{error}");
        }

        for (test, name, other) in [
            // One host: another port, another path or another name of this device.
            (gpu(HERE), "b.config.toml", gpu("http://localhost:9090/v2")),
            (
                gpu(NEAR),
                "b.config.toml",
                gpu("https://192.168.1.20:8443/v1"),
            ),
            // A part of the same provider is not another.
            (moved, "config.toml", table("gpu", "env_key = 'K'\n")),
            // A broken file that does not hold the variable, or a server without a key.
            (gpu(HERE), "b.config.toml", "= [".to_string()),
            (
                gpu(HERE).replace("env_key", "# env_key"),
                "b.config.toml",
                gpu(DEEPSEEK) + "= [",
            ),
        ] {
            load_home(&[("test.config.toml", &test), (name, &other)]).await?;
        }
        Ok(())
    }

    /// A link to a drive that is not mounted now, for one. Another variable would not help, so the
    /// message does not ask for one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_profile_that_leads_nowhere_may_name_any_key() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let gone = home.join("deepseek.config.toml");
        std::os::unix::fs::symlink(home.join("gone"), &gone)?;
        let load_it = async || {
            let paths = Arg0DispatchPaths::default();
            Box::pin(load(home.clone(), "test".parse()?, paths, true, None)).await
        };
        let own = provider("gpu", HERE, "K");
        std::fs::write(home.join("test.config.toml"), &own)?;
        assert_eq!(
            load_it().await.expect_err("refused").to_string(),
            "Skel cannot read deepseek.config.toml, which may use K for another server. Fix that \
             file, or move it out of the Skel home"
        );
        // Without a key there is none to send.
        let keyless = own.replace("env_key", "# env_key");
        std::fs::write(home.join("test.config.toml"), keyless)?;
        load_it().await?;
        std::fs::write(home.join("test.config.toml"), own)?;
        std::fs::remove_file(gone)?;
        load_it().await?;
        Ok(())
    }

    /// One company may have two hosts, so a hosted service is warned of and not refused.
    #[tokio::test]
    async fn a_key_named_for_two_hosted_services_is_said_once() -> anyhow::Result<()> {
        let test = provider("deepseek", DEEPSEEK, "K");
        let warnings = async |files: &[(&str, &str)]| -> anyhow::Result<Vec<String>> {
            Ok(load_home(files).await?.startup_warnings)
        };
        let kimi = provider("kimi", "https://api.moonshot.ai/v1", "K");
        let third = provider("third", "https://third.example.com/v1", "K");
        let files = [
            ("test.config.toml", test.as_str()),
            ("kimi.config.toml", &kimi),
            ("third.config.toml", &third),
        ];
        assert_eq!(
            warnings(&files).await?,
            [
                "this profile sends K to api.deepseek.com, but kimi.config.toml uses it for \
                 api.moonshot.ai. If these are different companies, give each its own variable"
            ]
        );
        // One host on both wires, another service's own variable, and a file that says nothing.
        let chat = provider("chat", "https://api.deepseek.com/v1", "K") + "wire_api = 'chat'\n";
        let own = kimi.replace("'K'", "'KIMI_KEY'");
        for other in [chat.as_str(), &own, "not TOML"] {
            let files = [
                ("test.config.toml", test.as_str()),
                ("b.config.toml", other),
            ];
            assert_eq!(warnings(&files).await?, [""; 0], "{other}");
        }
        // The example profiles side by side.
        let examples = [
            include_str!("../../../docs/skel/deepseek.config.toml"),
            include_str!("../../../docs/skel/studio.config.toml"),
        ];
        for selected in examples {
            let files = [
                ("test.config.toml", selected),
                ("deepseek.config.toml", examples[0]),
                ("studio.config.toml", examples[1]),
            ];
            assert_eq!(warnings(&files).await?, [""; 0], "{selected}");
        }
        Ok(())
    }

    /// A project, trusted or not, defines no provider and moves the conversation nowhere.
    #[tokio::test]
    async fn a_project_cannot_name_a_server_for_the_conversation() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let (home, work) = (root.join("home"), root.join("work"));
        std::fs::create_dir_all(work.join(".codex"))?;
        let trust = format!("[projects.'{}']\ntrust_level = 'trusted'\n", work.display());
        let gpu = |url: &str| format!("[model_providers.gpu]\nname = 'gpu'\nbase_url = '{url}'\n");
        let own = "http://192.168.1.20:8080/v1";
        let user = |selected: &str, provider: &str| {
            format!("model = 'fixture'\nmodel_provider = '{selected}'\n{trust}{provider}")
        };
        let load_with = async |user: String, project: &str| {
            std::fs::create_dir_all(&home)?;
            std::fs::write(home.join("test.config.toml"), user)?;
            std::fs::write(work.join(".codex/config.toml"), project)?;
            Box::pin(load(
                home.clone(),
                "test".parse()?,
                Arg0DispatchPaths::default(),
                true,
                Some(work.to_path_buf()),
            ))
            .await
        };
        // The user's own network server, with a project that says nothing of it.
        let config = load_with(user("gpu", &gpu(own)), "").await?;
        assert_eq!(config.model_provider.base_url.as_deref(), Some(own));
        // The project moves it, replaces it, selects another, or adds a key or a proxy.
        let other = "[model_providers.other]\nname = 'other'\n\
                     base_url = 'http://192.168.1.99:8080/v1'\n";
        for project in [
            gpu("http://192.168.1.99:8080/v1"),
            gpu("http://127.0.0.1:8080/v1"),
            gpu("http://192.168.1.20:8080/v2"),
            gpu(own) + "env_key = 'HOME'\n",
            gpu(own) + "wire_api = 'chat'\n",
            format!("model_provider = 'other'\n{other}"),
            "model = 'another'\n".to_string(),
        ] {
            let refused = load_with(user("gpu", &gpu(own)), &project).await;
            let error = format!("{:#}", refused.expect_err(&project));
            assert!(
                error.contains("redirects the selected")
                    || error.contains("would change the profile's model"),
                "{error}"
            );
        }
        // A provider that only the project defines cannot be selected, even by the user.
        for project in [
            gpu(own),
            gpu("http://127.0.0.1:8080/v1"),
            "[model_providers.gpu]\nname = 'gpu'\nbase_url = 'https://api.example.com/v1'\n\
             env_key = 'HOME'\n"
                .to_string(),
        ] {
            let refused = load_with(user("gpu", ""), &project).await;
            let error = format!("{:#}", refused.expect_err(&project));
            assert!(error.contains("in the Skel home"), "{error}");
        }
        // One that the project defines and nobody selects changes nothing.
        let config = load_with(user("gpu", &gpu(own)), other).await?;
        assert_eq!(config.model_provider.base_url.as_deref(), Some(own));
        assert_eq!(config.model_provider_id, "gpu");
        Ok(())
    }
}
