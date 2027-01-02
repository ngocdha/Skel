//! Persist only the destination and a fingerprint of the resolved execution policy.
//! Credential rotation and transport retry settings do not change the destination.
//! Neither does the context window. A catalog update can change it, and Core
//! compacts before the next request when the history no longer fits.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use anyhow::Context;
use codex_config::ProfileV2Name;
use codex_core_api::AuthManager;
use codex_core_api::CodexAuth;
use codex_core_api::Config;
use codex_core_api::Feature;
use codex_exec_server::LOCAL_ENVIRONMENT_ID;
use codex_model_provider::resolve_api_provider;
use codex_protocol::config_types::EnvironmentVariablePattern;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::protocol::SessionPolicy;
use codex_protocol::protocol::SessionRoute;
use sha2::Digest;
use sha2::Sha256;

use crate::config::is_stricter;

/// Version 1 hashed the context window too. Version 2 held only the digest of the settings, which
/// does not say what changed.
const VERSION: u32 = 3;
/// The machine that commands and files are on, as a person is told of it.
const PLACE: &str = "execution environment";
/// A session without one has no tools.
const NOWHERE: &str = "none";
/// When a command waits for the person's yes, as a person is told of it.
const APPROVALS: &str = "approval policy";
/// What a profile turns on.
const FEATURES_PART: &str = "features";
/// The settings that are recorded as a digest, which only says that one differs.
const SHELL: &str = "command environment";
const TOOLS: &str = "model tools";
const ACCOUNT: &str = "account";
const DIGESTS: [&str; 3] = [SHELL, TOOLS, ACCOUNT];
/// The approval policies by how much they ask, the least first. `on-failure` is in records of
/// versions that had it. A granular policy asks for some things and refuses others unasked, so it
/// has no place among them.
const ASKS: [&str; 4] = ["never", "on-failure", "on-request", "untrusted"];
/// The version of Claude Code that a session began under, for the person to know. It holds up no
/// resume: a process of the pinned version takes over the history, which is Skel's own, and what
/// answers is checked at its start and with every answer.
pub const CLAUDE_CODE: &str = "Claude Code version";
/// The hosts that commands with a network can reach, where the person lists them.
const SITES: &str = "sites";
/// How the address of every Claude Code session begins. No other route has this scheme.
const CLAUDE_CODE_SCHEME: &str = "claude-code://";
/// The window that every unlisted model had while version 1 was written.
const UNLISTED_WINDOW: i64 = 272_000;

/// Whether the session's commands and files are on another machine than its record.
pub fn is_away(route: &SessionRoute) -> bool {
    let place = route
        .policy
        .as_ref()
        .and_then(|policy| policy.parts.get(PLACE));
    place.is_some_and(|place| ![LOCAL_ENVIRONMENT_ID, NOWHERE].contains(&place.as_str()))
}

pub fn identity(
    config: &Config,
    profile: &ProfileV2Name,
    info: &ModelInfo,
    auth: &AuthManager,
    environment: Option<&str>,
) -> anyhow::Result<SessionRoute> {
    let provider = &config.model_provider;
    let cached = auth.auth_cached();
    let endpoint = resolve_api_provider(provider, cached.as_ref())?;
    let credential_source = match (&provider.env_key, &cached) {
        (Some(key), _) => format!("env:{key}"),
        (None, Some(auth)) => format!("builtin:{}", auth.api_auth_mode()),
        (None, None) => "none".to_string(),
    };
    Ok(SessionRoute {
        version: VERSION,
        profile: profile.to_string(),
        provider: config.model_provider_id.clone(),
        model: config.model.clone().context("missing model")?,
        wire_api: provider.wire_api.to_string(),
        base_url: endpoint.base_url.trim_end_matches('/').to_string(),
        credential_source,
        policy_sha256: policy_digest(config, info, cached.as_ref(), /*window*/ None)?,
        policy: Some(SessionPolicy {
            sandbox: stable_permissions(config),
            parts: parts(config, info, cached.as_ref(), environment)?,
        }),
    })
}

/// The settings that a session keeps, by the name a person is told when one differs. How much
/// output a tool may return is not among them: it changes nothing that a command may do.
fn parts(
    config: &Config,
    info: &ModelInfo,
    cached: Option<&CodexAuth>,
    environment: Option<&str>,
) -> anyhow::Result<BTreeMap<String, String>> {
    let hash = |bytes: Vec<u8>| format!("{:x}", Sha256::digest(bytes));
    let sorted = |list: &[EnvironmentVariablePattern]| {
        let mut list = patterns(list);
        list.sort();
        list.dedup();
        list
    };
    let permissions = &config.permissions;
    let shell = &permissions.shell_environment_policy;
    let features: Vec<&str> = FEATURES
        .iter()
        .chain(crate::config::OPTIONAL)
        .filter(|feature| config.features.enabled(**feature))
        .map(|feature| feature.key())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let trust = serde_json::to_string(&config.active_project.trust_level)?;
    let approvals = serde_json::to_string(&permissions.approval_policy.get())?;
    // A profile can set a variable to a secret.
    let shell = hash(serde_json::to_vec(&(
        permissions.allow_login_shell,
        &shell.inherit,
        shell.ignore_default_excludes,
        sorted(crate::config::recorded_excludes(config)),
        sorted(&shell.include_only),
        shell.r#set.iter().collect::<BTreeMap<_, _>>(),
        shell.use_profile,
    ))?);
    let tools = hash(serde_json::to_vec(&(
        &info.shell_type,
        &info.apply_patch_tool_type,
        &info.tool_mode,
        &info.experimental_supported_tools,
        &config.tool_registry,
        config.sleep_tool_mode,
    ))?);
    let account = hash(serde_json::to_vec(&(
        cached.and_then(CodexAuth::get_account_id),
        cached.and_then(CodexAuth::get_chatgpt_user_id),
    ))?);
    let sockets = crate::config::allows_unix_sockets(config)?;
    let sites = crate::network::sites(config)?;
    let sites = sites.map(|sites| (SITES.to_string(), sites.join(" ")));
    Ok([
        ("project trust", trust),
        (APPROVALS, approvals),
        (SHELL, shell),
        (FEATURES_PART, features.join(" ")),
        (TOOLS, tools),
        (ACCOUNT, account),
        ("allow_unix_sockets", sockets.to_string()),
        (PLACE, environment.unwrap_or(NOWHERE).into()),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into_iter()
    .chain(sites)
    .collect())
}

/// Whether a session has Codex's tools in place of Skel's, where its record says so.
pub fn has_codex_tools(route: &SessionRoute) -> Option<bool> {
    let features = route.policy.as_ref()?.parts.get(FEATURES_PART)?;
    let mut features = features.split(' ');
    Some(!features.any(|own| own == Feature::SkelTools.key()))
}

/// The sites that commands can reach now and could not when the session of `saved` began, for the
/// person to know.
pub fn more_sites(saved: &SessionRoute, now: &SessionRoute) -> Option<String> {
    let sites = |route: &'_ SessionRoute| {
        let own = route.policy.as_ref()?.parts.get(SITES)?;
        Some(
            own.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
    };
    let (before, now) = (sites(saved)?, sites(now)?);
    let had = |site: &String| {
        before.iter().any(|own| {
            let below = own.strip_prefix('*');
            own == site || below.is_some_and(|below| site.ends_with(below))
        })
    };
    let more: Vec<String> = now.into_iter().filter(|site| !had(site)).collect();
    (!more.is_empty()).then(|| more.join(", "))
}

/// Whether the approval policy `now` certainly asks the person more than `before` did, both as a
/// session records them.
fn asks_more(before: &str, now: &str) -> bool {
    let place = |policy: &str| {
        let name: String = serde_json::from_str(policy).ok()?;
        ASKS.iter().position(|own| *own == name)
    };
    matches!((place(before), place(now)), (Some(before), Some(now)) if now > before)
}

/// A setting as a person is told of it: a policy by its word, and a larger one by its first name.
fn shown(value: &str) -> String {
    use serde_json::Value;
    match serde_json::from_str(value) {
        Ok(Value::String(word)) => word,
        Ok(Value::Object(own)) if own.len() == 1 => own.keys().next().cloned().unwrap_or_default(),
        Ok(Value::Null) => NOWHERE.into(),
        _ => value.to_string(),
    }
}

/// What a person is told of a setting that is not what the session began with. `why` says what is
/// wrong with a change that could have been right.
fn changed(name: &str, before: &str, now: &str, why: &str) -> String {
    let (mut was, mut is) = (shown(before), shown(now));
    // Two granular policies have the same first name.
    if was == is {
        (was, is) = (before.into(), now.into());
    }
    format!("{name} (was {was}, now {is}{why})")
}

/// The features that are on `now` and were not `before`, and the other way round.
fn switched(before: &str, now: &str) -> String {
    let (before, now): (BTreeSet<&str>, BTreeSet<&str>) =
        (before.split(' ').collect(), now.split(' ').collect());
    let list = |own: &BTreeSet<&str>, other: &BTreeSet<&str>| {
        let only: Vec<&str> = own.difference(other).copied().collect();
        only.join(" ")
    };
    let sides = [
        ("now on", list(&now, &before)),
        ("now off", list(&before, &now)),
    ];
    let sides = sides.iter().filter(|(_, names)| !names.is_empty());
    let sides: Vec<String> = sides
        .map(|(what, names)| format!("{what}: {names}"))
        .collect();
    sides.join(", ")
}

/// The address of a route, and the version of Claude Code where it ends with one. Until 27 December
/// 2026 it did, so that each new version orphaned every session of the one before.
fn address(route: &SessionRoute) -> (&str, Option<&str>) {
    let url = route.base_url.as_str();
    match url.rsplit_once('/') {
        Some((own, version)) if url.starts_with(CLAUDE_CODE_SCHEME) && is_version(version) => {
            (own, Some(version))
        }
        _ => (url, None),
    }
}

fn is_version(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_digit())
        && text.bytes().all(|c| c.is_ascii_digit() || c == b'.')
}

/// The version of Claude Code that the session of `saved` began under.
pub fn claude_code(saved: &SessionRoute) -> Option<&str> {
    let parts = saved.policy.as_ref().map(|policy| &policy.parts);
    let own = parts.and_then(|parts| parts.get(CLAUDE_CODE));
    let own = own.map(String::as_str).or(address(saved).1);
    own.filter(|version| is_version(version))
}

/// Whether a session recorded with `saved` may go on with `now`, and if not, what differs. The
/// destination has to be the same, since the whole transcript goes there. The sandbox may be the
/// same or certainly stricter, and the approval policy the same or one that certainly asks more.
/// The profile's name is only a name. `older` are the records that earlier versions wrote for
/// `now`.
pub fn resumes(
    saved: &SessionRoute,
    now: &SessionRoute,
    older: &[SessionRoute],
) -> Result<(), String> {
    let mut differ: Vec<String> = [
        ("provider", saved.provider.as_str(), now.provider.as_str()),
        ("model", &saved.model, &now.model),
        ("wire API", &saved.wire_api, &now.wire_api),
        ("server address", address(saved).0, address(now).0),
    ]
    .iter()
    .filter(|(_, before, now)| before != now)
    .map(|(name, before, now)| changed(name, before, now, ""))
    .collect();
    // It can hold the digest of an account, which says nothing to a person.
    if saved.credential_source != now.credential_source {
        differ.push("credential source".into());
    }
    let mut hint = "";
    match (saved.version, &saved.policy, &now.policy) {
        (VERSION, Some(before), Some(now)) => {
            if before.sandbox != now.sandbox && !is_stricter(&now.sandbox, &before.sandbox) {
                differ.push("sandbox, which may be less strict".into());
            }
            let names: BTreeSet<&String> = before.parts.keys().chain(now.parts.keys()).collect();
            let online = now.sandbox.network_sandbox_policy().is_enabled();
            for name in names.into_iter().filter(|name| *name != CLAUDE_CODE) {
                match (before.parts.get(name), now.parts.get(name)) {
                    (before, now) if before == now => {}
                    // The person may list others, or begin to list them. See [`more_sites`].
                    (Some(before), None) if name == SITES && online => {
                        let before = if before.is_empty() { NOWHERE } else { before };
                        differ.push(changed(name, before, "every site", ""));
                    }
                    _ if name == SITES => {}
                    (Some(before), Some(now)) if name == APPROVALS && asks_more(before, now) => {}
                    (Some(before), Some(now)) if name == APPROVALS => {
                        let less = ", which may ask you less often";
                        differ.push(changed(name, before, now, less));
                    }
                    (Some(before), Some(now)) if name == FEATURES_PART => {
                        differ.push(format!("{name} ({})", switched(before, now)));
                    }
                    (Some(before), Some(now)) if !DIGESTS.contains(&name.as_str()) => {
                        differ.push(changed(name, before, now, ""));
                    }
                    _ => differ.push(name.clone()),
                }
            }
        }
        (1 | 2, _, now) => {
            // Those versions ran everything on this machine.
            let place = now.as_ref().and_then(|now| now.parts.get(PLACE));
            if let Some(place) = place
                && ![LOCAL_ENVIRONMENT_ID, NOWHERE].contains(&place.as_str())
            {
                differ.push(changed(PLACE, LOCAL_ENVIRONMENT_ID, place, ""));
            }
            let same = older.iter().any(|old| {
                old.version == saved.version && old.policy_sha256 == saved.policy_sha256
            });
            if !same {
                differ.push("sandbox, approvals, tools or output limit".into());
                hint = ". The session is from a version that did not record which. If it is from before 25 December 2026, try --codex-defaults";
            }
        }
        _ => return Err("the session was recorded by an incompatible version of Skel".into()),
    }
    if differ.is_empty() {
        return Ok(());
    }
    Err(refusal(&differ, hint))
}

fn refusal(differ: &[String], hint: &str) -> String {
    format!(
        "a session can only be resumed with the settings it started with. Changed: {}. Restore them, or start a new session{hint}",
        differ.join("; ")
    )
}

/// Whether a saved session has the provider and model of this run, by what the store lists of it.
/// A session without a route record has nothing else to compare.
pub fn same_model(
    provider: (&str, &str),
    model: (Option<&str>, Option<&str>),
) -> Result<(), String> {
    let mut differ = vec![];
    if provider.0 != provider.1 {
        differ.push(changed("provider", provider.0, provider.1, ""));
    }
    if let (Some(before), now) = model
        && Some(before) != now
    {
        differ.push(changed("model", before, now.unwrap_or(NOWHERE), ""));
    }
    match differ.is_empty() {
        true => Ok(()),
        false => Err(refusal(&differ, "")),
    }
}

/// Core's features that change a session's tools.
const FEATURES: [Feature; 9] = [
    Feature::ShellTool,
    Feature::UnifiedExec,
    Feature::UnifiedExecTty,
    Feature::ApplyPatchFreeform,
    Feature::RequestPermissionsTool,
    Feature::IncrementalTools,
    Feature::ShellSnapshot,
    Feature::ShellSnapshotV2,
    Feature::ApplyPatchPreserveLineEndings,
];

/// The records that versions 1 and 2 wrote for the same route. A digest cannot be read back, so
/// for version 1 this tries the windows such a thread is likely to have had: the current one,
/// and the one its model had before it was listed. A thread saved with another
/// window still needs that window restored. Both hashed the output limit as it was written, and
/// what a project wrote is cut now, so this tries that number too. It changes nothing that a
/// command may do.
pub fn earlier(
    config: &Config,
    info: &ModelInfo,
    auth: &AuthManager,
    route: &SessionRoute,
) -> anyhow::Result<Vec<SessionRoute>> {
    let cached = auth.auth_cached();
    let mut written = config.clone();
    written.tool_output_token_limit = config
        .config_layer_stack
        .effective_config()
        .get("tool_output_token_limit")
        .and_then(|limit| usize::try_from(limit.as_integer()?).ok());
    let mut records = vec![];
    for config in [config, &written] {
        for (version, window) in [
            (2, None),
            (1, info.context_window),
            (1, Some(UNLISTED_WINDOW)),
        ] {
            records.push(SessionRoute {
                version,
                policy: None,
                policy_sha256: policy_digest(config, info, cached.as_ref(), window)?,
                ..route.clone()
            });
        }
    }
    Ok(records)
}

/// `window` is set only to rebuild a version 1 digest.
fn policy_digest(
    config: &Config,
    info: &ModelInfo,
    cached: Option<&CodexAuth>,
    window: Option<i64>,
) -> anyhow::Result<String> {
    // Hash an explicit, deterministic selection. Never serialize Config, headers,
    // tokens or the inherited process environment into session history.
    let permissions = &config.permissions;
    let shell = &permissions.shell_environment_policy;
    let features = FEATURES.map(|feature| (feature.key(), config.features.enabled(feature)));
    let policy = (
        (
            config.active_project.trust_level,
            permissions.approval_policy.get(),
            stable_permissions(config),
            permissions.allow_login_shell,
            &shell.inherit,
            shell.ignore_default_excludes,
            patterns(crate::config::recorded_excludes(config)),
            patterns(&shell.include_only),
            shell.r#set.iter().collect::<BTreeMap<_, _>>(),
            shell.use_profile,
        ),
        (
            features,
            &info.shell_type,
            &info.apply_patch_tool_type,
            &info.tool_mode,
            &info.experimental_supported_tools,
            window,
            config.tool_output_token_limit,
            &config.tool_registry,
            config.sleep_tool_mode,
        ),
        cached.and_then(CodexAuth::get_account_id),
        cached.and_then(CodexAuth::get_chatgpt_user_id),
    );
    // Optional features can change tools, approvals and the sandbox. Hash
    // those not listed above only when on, so threads recorded with none of
    // them on keep their digest. A thread recorded with one on before this
    // was hashed (such as `skel_tools`) no longer matches.
    let mut extra = crate::config::OPTIONAL
        .iter()
        .filter(|feature| !features.iter().any(|(key, _)| *key == feature.key()))
        .filter(|feature| config.features.enabled(**feature))
        .map(|feature| feature.key())
        .collect::<Vec<_>>();
    // Loosens the sandbox, so a thread recorded without it does not go on with it.
    if crate::config::allows_unix_sockets(config)? {
        extra.push("skel.allow_unix_sockets");
    }
    let digest = Sha256::digest(if extra.is_empty() {
        serde_json::to_vec(&policy)?
    } else {
        serde_json::to_vec(&(&policy, &extra))?
    });
    Ok(format!("{digest:x}"))
}

// Restricted profiles include the transient read-only alias directory
// that arg0 creates for this process. Exclude only that helper from the
// fingerprint. The actual sandbox and all other entries stay unchanged.
fn stable_permissions(config: &Config) -> PermissionProfile {
    let profile = config.permissions.effective_permission_profile();
    let Some(paths) = std::env::var_os("PATH") else {
        return profile;
    };
    let root = config
        .codex_home
        .join("tmp")
        .join(format!("arg0-{}", std::env::consts::OS));
    let Some(helper) = std::env::split_paths(&paths).find(|path| {
        path.parent() == Some(root.as_path())
            && path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("codex-arg0"))
    }) else {
        return profile;
    };
    let (mut fs, network) = profile.to_runtime_permissions();
    if let Some(i) = fs.entries.iter().rposition(|entry| {
        entry.access == FileSystemAccessMode::Read
            && matches!(&entry.path, FileSystemPath::Path { path }
                if path.to_abs_path().is_ok_and(|p| p.as_path() == helper))
    }) {
        fs.entries.remove(i);
        return PermissionProfile::from_runtime_permissions_with_enforcement(
            profile.enforcement(),
            &fs,
            network,
        );
    }
    profile
}

fn patterns(values: &[EnvironmentVariablePattern]) -> Vec<(String, bool)> {
    values
        .iter()
        .map(|p| (p.pattern(), p.is_case_insensitive()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::CLAUDE_CODE;
    use super::claude_code;
    use super::earlier;
    use super::identity;
    use super::more_sites;
    use super::policy_digest;
    use super::resumes;
    use codex_core::config::ConfigBuilder;
    use codex_core::config::ConfigOverrides;
    use codex_core_api::AuthManager;
    use codex_core_api::Feature;
    use codex_core_api::ModelCatalogSettings;
    use codex_core_api::build_startup_models;
    use codex_login::CodexAuth;
    use codex_model_provider::CHATGPT_CODEX_BASE_URL;
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::protocol::AskForApproval;
    use codex_protocol::protocol::GranularApprovalConfig;
    use codex_protocol::protocol::SessionPolicy;
    use codex_protocol::protocol::SessionRoute;
    use std::sync::Arc;

    /// A session stays with the kind of server it began on: this device, the user's own
    /// network or a hosted service. The kind follows from the address, which is recorded.
    #[tokio::test]
    async fn a_session_does_not_resume_on_another_kind_of_server() -> anyhow::Result<()> {
        use codex_core_api::AbsolutePathBuf;
        use codex_core_api::Arg0DispatchPaths;
        let route_of = async |provider: &str| {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            std::fs::write(
                home.join("test.config.toml"),
                format!(
                    "model = 'fixture'\nmodel_provider = 'own'\n\
                     [model_providers.own]\nname = 'own'\n{provider}"
                ),
            )?;
            let paths = Arg0DispatchPaths::default();
            let profile = "test".parse()?;
            let config = Box::pin(crate::config::load(home, profile, paths, true, None)).await?;
            let auth = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("synthetic"));
            let startup = build_startup_models(
                &config,
                Arc::clone(&auth),
                "fixture".into(),
                Arc::new(ModelCatalogSettings::default()),
            );
            let info = startup
                .models_manager()
                .get_model_info("fixture", &config.to_models_manager_config())
                .await;
            let kind = config.model_provider.capabilities;
            let kind = kind.and_then(|caps| caps.validated_route);
            let route = identity(&config, &"test".parse()?, &info, &auth, None)?;
            anyhow::Ok((route, kind.expect("a validated route")))
        };
        let key = "env_key = 'OWN_KEY'\n";
        let mut routes = Vec::new();
        for provider in [
            "base_url = 'http://127.0.0.1:8080/v1'\n".to_string(),
            "base_url = 'http://192.168.1.20:8080/v1'\n".to_string(),
            format!("base_url = 'http://192.168.1.20:8080/v1'\n{key}"),
            format!("base_url = 'https://192.168.1.20:8443/v1'\n{key}"),
            format!("base_url = 'https://own.example.com/v1'\n{key}"),
            format!("base_url = 'https://own.example.com/v1'\nwire_api = 'chat'\n{key}"),
        ] {
            routes.push(route_of(&provider).await?);
        }
        use codex_model_provider_info::ValidatedRoute::*;
        let kinds: Vec<_> = routes.iter().map(|(_, kind)| *kind).collect();
        let expected = [
            Device,
            Network,
            Network,
            Network,
            CustomResponses,
            HostedChat,
        ];
        assert_eq!(kinds, expected);
        for (saved, before) in &routes {
            for (now, kind) in &routes {
                let resumed = resumes(saved, now, &[]);
                if saved == now {
                    assert_eq!(resumed, Ok(()));
                    continue;
                }
                // The same kind at another address or with another key is refused as well.
                let refused = resumed.expect_err("another server");
                assert!(
                    refused.contains("server address")
                        || refused.contains("credential source")
                        || refused.contains("wire API"),
                    "{before:?} to {kind:?}: {refused}"
                );
            }
        }
        // What is named when the device's server gives way to one on the network, and when a
        // server on the network gets a key.
        let refused = resumes(&routes[0].0, &routes[1].0, &[]).unwrap_err();
        assert!(
            refused.contains("Changed: server address (was "),
            "{refused}"
        );
        let refused = resumes(&routes[1].0, &routes[2].0, &[]).unwrap_err();
        assert!(refused.contains("Changed: credential source"), "{refused}");
        assert_eq!(routes[1].0.base_url, "http://192.168.1.20:8080/v1");
        assert_eq!(routes[2].0.credential_source, "env:OWN_KEY");
        Ok(())
    }

    /// The key of another profile is kept from commands, whatever it is called, and that profile may come or go: it is
    /// not a setting of this session's.
    #[tokio::test]
    async fn another_profiles_key_is_hidden_and_does_not_stop_a_resume() -> anyhow::Result<()> {
        use codex_core_api::AbsolutePathBuf;
        use codex_core_api::Arg0DispatchPaths;
        use codex_protocol::shell_environment::create_env_from_vars;
        let profile = |url: &str, key: &str| {
            format!(
                "model = 'fixture'\nmodel_provider = 'own'\n[model_providers.own]\n\
                 name = 'own'\nbase_url = '{url}'\n{key}"
            )
        };
        for (url, key) in [
            ("http://127.0.0.1:8080/v1", ""),
            ("http://127.0.0.1:8080/v1", "env_key = 'OWN_KEY'\n"),
            ("http://192.168.1.20:8080/v1", "env_key = 'OWN_KEY'\n"),
            ("https://own.example.com/v1", "env_key = 'OWN_KEY'\n"),
            (
                "https://own.example.com/v1",
                "env_key = 'OWN_KEY'\n[shell_environment_policy]\nexclude = ['KIMI_API_KEY']\n",
            ),
        ] {
            let temp = tempfile::tempdir()?;
            let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
            std::fs::write(home.join("test.config.toml"), profile(url, key))?;
            let record = async || {
                let paths = Arg0DispatchPaths::default();
                let load = crate::config::load(home.clone(), "test".parse()?, paths, true, None);
                let config = Box::pin(load).await?;
                let auth = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("synthetic"));
                let startup = build_startup_models(
                    &config,
                    Arc::clone(&auth),
                    "fixture".into(),
                    Arc::new(ModelCatalogSettings::default()),
                );
                let info = startup
                    .models_manager()
                    .get_model_info("fixture", &config.to_models_manager_config())
                    .await;
                let held = ["OWN_KEY", "DEEPSEEK_KEY", "LAN_KEY", "OTHER"];
                let held = held.map(|name| (name.to_string(), "x".to_string()));
                let shell = &config.permissions.shell_environment_policy;
                let given = create_env_from_vars(held, shell, None);
                let route = identity(&config, &"test".parse()?, &info, &auth, None)?;
                let earlier = earlier(&config, &info, &auth, &route)?;
                anyhow::Ok((route, earlier, given))
            };
            let (alone, alone_earlier, given) = record().await?;
            assert!(given.contains_key("DEEPSEEK_KEY"), "{url}");
            assert_eq!(given.contains_key("OWN_KEY"), key.is_empty(), "{url}");
            // One profile beside it, one provider in the shared file, and a file that is no TOML.
            let other = profile("https://api.deepseek.com", "env_key = 'DEEPSEEK_KEY'\n");
            std::fs::write(home.join("deepseek.config.toml"), other)?;
            std::fs::write(
                home.join("config.toml"),
                "[model_providers.gpu]\nname = 'gpu'\nenv_key = 'LAN_KEY'\n\
                 base_url = 'http://192.168.1.21:8080/v1'\n",
            )?;
            std::fs::write(home.join("broken.config.toml"), "= [")?;
            let (beside, beside_earlier, given) = record().await?;
            assert!(given.contains_key("OTHER"), "{url}");
            for hidden in ["DEEPSEEK_KEY", "LAN_KEY"] {
                assert!(!given.contains_key(hidden), "{url} {hidden}");
            }
            assert_eq!((&alone, &alone_earlier), (&beside, &beside_earlier));
            assert_eq!(resumes(&alone, &beside, &[]), Ok(()));
            assert_eq!(resumes(&beside, &alone, &[]), Ok(()));
        }
        Ok(())
    }

    /// Commands of a resumed session reach no more than they did, or the person is told.
    #[tokio::test]
    async fn a_session_keeps_to_the_sites_it_began_with() -> anyhow::Result<()> {
        use codex_core_api::AbsolutePathBuf;
        use codex_core_api::Arg0DispatchPaths;
        let temp = tempfile::tempdir()?;
        let home = AbsolutePathBuf::from_absolute_path(temp.path().canonicalize()?)?;
        let route_of = async |sandbox: &str, network: bool, sites: &str| {
            std::fs::write(
                home.join("test.config.toml"),
                format!(
                    "model = 'fixture'\nmodel_provider = 'own'\nsandbox_mode = '{sandbox}'\n\
                     [model_providers.own]\nname = 'own'\nbase_url = 'http://127.0.0.1:8080/v1'\n\
                     [sandbox_workspace_write]\nnetwork_access = {network}\n[skel]\n{sites}"
                ),
            )?;
            let paths = Arg0DispatchPaths::default();
            let profile = "test".parse()?;
            let config = Box::pin(crate::config::load(
                home.clone(),
                profile,
                paths,
                true,
                None,
            ))
            .await?;
            let auth = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("synthetic"));
            let startup = build_startup_models(
                &config,
                Arc::clone(&auth),
                "fixture".into(),
                Arc::new(ModelCatalogSettings::default()),
            );
            let info = startup
                .models_manager()
                .get_model_info("fixture", &config.to_models_manager_config())
                .await;
            anyhow::Ok(identity(&config, &"test".parse()?, &info, &auth, None)?)
        };
        let write = "workspace-write";
        let all = route_of(write, true, "").await?;
        let none = route_of(write, true, "sites = []").await?;
        let one = route_of(write, true, "sites = ['b.example', 'A.example']").await?;
        let same = route_of(
            write,
            true,
            "sites = ['a.example', 'b.example', 'b.example']",
        )
        .await?;
        let more = route_of(
            write,
            true,
            "sites = ['a.example', 'c.example', '*.d.example']",
        )
        .await?;
        let below = route_of(write, true, "sites = ['a.example', 'x.d.example']").await?;
        let offline = route_of(write, false, "").await?;
        let listed_offline = route_of(write, false, "sites = ['a.example']").await?;
        let sandbox = |route: &SessionRoute| route.policy.as_ref().map(|own| own.sandbox.clone());
        assert_eq!(sandbox(&all), sandbox(&one));

        // Without the list everything is open.
        assert_eq!(
            resumes(&one, &all, &[]).unwrap_err(),
            "a session can only be resumed with the settings it started with. Changed: sites (was \
             a.example b.example, now every site). Restore them, or start a new session"
        );
        assert!(
            resumes(&none, &all, &[])
                .unwrap_err()
                .contains("sites (was none, now every site)")
        );
        // A list, whatever is on it, and no network at all are what the person set since.
        for (saved, now) in [
            (&one, &same),
            (&one, &more),
            (&one, &none),
            (&one, &offline),
            (&one, &listed_offline),
            (&all, &one),
            (&all, &all),
        ] {
            assert_eq!(resumes(saved, now, &[]), Ok(()));
        }
        // A list that did nothing for want of a network is none on record.
        assert_eq!(offline.policy, listed_offline.policy);

        assert_eq!(
            more_sites(&one, &more).as_deref(),
            Some("*.d.example, c.example")
        );
        assert_eq!(
            more_sites(&none, &one).as_deref(),
            Some("a.example, b.example")
        );
        for (saved, now) in [
            (&one, &same),
            (&more, &below),
            (&one, &none),
            (&all, &one),
            (&one, &offline),
        ] {
            assert_eq!(more_sites(saved, now), None);
        }
        Ok(())
    }

    #[test]
    fn another_provider_or_model_is_named() {
        let same = super::same_model;
        assert_eq!(same(("a", "a"), (Some("m"), Some("m"))), Ok(()));
        assert_eq!(same(("a", "a"), (None, Some("m"))), Ok(()));
        assert_eq!(
            same(("a", "b"), (Some("m"), Some("n"))).unwrap_err(),
            "a session can only be resumed with the settings it started with. Changed: provider (was a, now b); model (was m, now n). Restore them, or start a new session"
        );
        let refused = same(("a", "a"), (Some("m"), None)).unwrap_err();
        assert!(refused.contains("Changed: model (was m, now none)."));
    }

    fn claude(base_url: &str, version: Option<&str>) -> SessionRoute {
        let part = |version: &str| (CLAUDE_CODE.to_string(), version.to_string());
        SessionRoute {
            version: super::VERSION,
            profile: "claude".into(),
            provider: "claude_code".into(),
            model: "claude-haiku-5-5".into(),
            wire_api: "claude_code_session".into(),
            base_url: base_url.into(),
            credential_source: "claude.ai:team:included:1".into(),
            policy_sha256: "p".into(),
            policy: Some(SessionPolicy {
                sandbox: PermissionProfile::read_only(),
                parts: version.map(part).into_iter().collect(),
            }),
        }
    }

    #[test]
    fn a_claude_session_goes_on_under_another_version_and_nowhere_else() {
        let now = claude("claude-code://team", Some("2.2.0"));
        // As it was saved when the address had the version, and as it is now.
        for (saved, began) in [
            (claude("claude-code://team/2.1.346", None), "2.1.346"),
            (claude("claude-code://team", Some("2.1.355")), "2.1.355"),
        ] {
            assert_eq!(resumes(&saved, &now, &[]), Ok(()), "{began}");
            assert_eq!(claude_code(&saved), Some(began));
        }
        let saved = claude("claude-code://team/2.1.346", None);
        for url in [
            "claude-code://other",
            "claude-code://team/other",
            "claude-code://team/2.1.346/other",
            "https://team/2.1.346",
        ] {
            let moved = claude(url, Some("2.2.0"));
            for (saved, now) in [(&saved, &moved), (&moved, &now)] {
                let refused = resumes(saved, now, &[]).unwrap_err();
                assert!(
                    refused.contains("Changed: server address (was "),
                    "{url}: {refused}"
                );
            }
        }
        type Change = fn(&mut SessionRoute);
        let changes: [(&str, Change); 4] = [
            ("provider", |own| own.provider = "openai".into()),
            ("model", |own| own.model = "claude-opus-5-6".into()),
            ("wire API", |own| own.wire_api = "chat".into()),
            // The account is in it.
            ("credential source", |own| {
                own.credential_source = "claude.ai:team:included:2".into();
            }),
        ];
        for (name, change) in changes {
            // Only what may be said of it is said: an account is not.
            let told = match name {
                "credential source" => format!("Changed: {name}."),
                _ => format!("Changed: {name} (was "),
            };
            let mut other = now.clone();
            change(&mut other);
            let refused = resumes(&saved, &other, &[]).unwrap_err();
            assert!(refused.contains(&told), "{refused}");
        }
        // The version is no part of any other address.
        let server = |url: &str| SessionRoute {
            provider: "llama".into(),
            ..claude(url, None)
        };
        let refused = resumes(
            &server("http://localhost:8080/2.1"),
            &server("http://localhost:8080"),
            &[],
        );
        let refused = refused.unwrap_err();
        assert!(
            refused.contains("Changed: server address (was "),
            "{refused}"
        );
        assert_eq!(claude_code(&server("http://localhost:8080/2.1")), None);
        // What is not a version is not said to anyone.
        assert_eq!(
            claude_code(&claude("claude-code://team", Some("\u{1b}[2J"))),
            None
        );
    }

    #[tokio::test]
    async fn builtin_responses_distinguishes_auth_routes_without_sending_a_request()
    -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .harness_overrides(ConfigOverrides {
                model: Some("fixture-model".into()),
                model_provider: Some("openai".into()),
                ..Default::default()
            })
            .build()
            .await?;
        let profile = "hosted".parse()?;
        let key = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("synthetic-only"));
        let startup = build_startup_models(
            &config,
            Arc::clone(&key),
            "fixture".into(),
            Arc::new(ModelCatalogSettings::default()),
        );
        let info = startup
            .models_manager()
            .get_model_info("fixture-model", &config.to_models_manager_config())
            .await;
        let api = identity(&config, &profile, &info, &key, None)?;
        assert_eq!(api.base_url, "https://api.openai.com/v1");
        assert_eq!(api.wire_api, "responses");
        assert!(!serde_json::to_string(&api)?.contains("synthetic-only"));
        let rotated = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("rotated"));
        assert_eq!(api, identity(&config, &profile, &info, &rotated, None)?);

        // A catalog update can change the window, which must not block a resume.
        let mut resized = codex_protocol::openai_models::ModelInfo::clone(&info);
        resized.context_window = Some(65_536);
        assert_eq!(api, identity(&config, &profile, &resized, &key, None)?);
        // Threads saved earlier hashed it: either the current one, or the
        // default from before the model was listed.
        let old = |window| -> anyhow::Result<_> {
            Ok(codex_protocol::protocol::SessionRoute {
                version: 1,
                policy: None,
                policy_sha256: policy_digest(&config, &info, key.auth_cached().as_ref(), window)?,
                ..api.clone()
            })
        };
        let accepted = earlier(&config, &resized, &key, &api)?;
        for window in [65_536, 272_000] {
            assert_eq!(resumes(&old(Some(window))?, &api, &accepted), Ok(()));
        }
        assert!(resumes(&old(Some(8_192))?, &api, &accepted).is_err());
        let second = codex_protocol::protocol::SessionRoute {
            version: 2,
            policy: None,
            ..api.clone()
        };
        assert_eq!(resumes(&second, &api, &accepted), Ok(()));

        // What changes neither the destination nor what a command may do.
        let mut other = config.clone();
        other.tool_output_token_limit = Some(5_000);
        let renamed = identity(&other, &"renamed".parse()?, &info, &key, None)?;
        assert_ne!(api, renamed);
        assert_eq!(resumes(&api, &renamed, &[]), Ok(()));
        // The guard against repeated calls changes no prompt and no tool, so a session goes
        // on with it or without it, whichever it began with.
        assert!(config.features.enabled(Feature::SkelRepeatGuard));
        let mut unguarded = config.clone();
        unguarded
            .features
            .set_enabled(Feature::SkelRepeatGuard, false)?;
        let unguarded = identity(&unguarded, &profile, &info, &key, None)?;
        assert_eq!(api, unguarded);
        assert_eq!(resumes(&api, &unguarded, &[]), Ok(()));
        assert_eq!(resumes(&unguarded, &api, &[]), Ok(()));
        let away = identity(&config, &profile, &info, &key, Some("devbox"))?;
        assert!(resumes(&second, &away, &accepted).is_err());
        let here = identity(&config, &profile, &info, &key, Some("local"))?;
        assert_eq!(resumes(&second, &here, &accepted), Ok(()));
        // Read-only commands may follow writing ones, and not the other way round.
        let mut writes = config.clone();
        writes
            .permissions
            .set_permission_profile(PermissionProfile::workspace_write())?;
        let writes = identity(&writes, &profile, &info, &key, None)?;
        let mut reads = config.clone();
        reads
            .permissions
            .set_permission_profile(PermissionProfile::read_only())?;
        let reads = identity(&reads, &profile, &info, &key, None)?;
        assert_eq!(resumes(&writes, &reads, &[]), Ok(()));
        let refused = resumes(&reads, &writes, &[]).unwrap_err();
        assert!(refused.contains("Changed: sandbox"), "{refused}");
        // A policy that asks more may follow one that asks less, and not the other way round.
        let asks = |policy| -> anyhow::Result<_> {
            let mut config = config.clone();
            config.permissions.approval_policy.set(policy)?;
            identity(&config, &profile, &info, &key, None)
        };
        let granular = AskForApproval::Granular(GranularApprovalConfig {
            sandbox_approval: true,
            rules: true,
            skill_approval: true,
            request_permissions: true,
            mcp_elicitations: true,
        });
        let never = asks(AskForApproval::Never)?;
        let request = asks(AskForApproval::OnRequest)?;
        let untrusted = asks(AskForApproval::UnlessTrusted)?;
        let granular = asks(granular)?;
        let order = [&never, &request, &untrusted];
        for (less, before) in order.iter().enumerate() {
            for (more, now) in order.iter().enumerate() {
                let resumed = resumes(before, now, &[]);
                match less <= more {
                    true => assert_eq!(resumed, Ok(()), "{less} to {more}"),
                    false => {
                        let refused = resumed.unwrap_err();
                        let names = ["never", "on-request", "untrusted"];
                        let told = format!(
                            "Changed: approval policy (was {}, now {}, which may ask you less often).",
                            names[less], names[more]
                        );
                        assert!(refused.contains(&told), "{less} to {more}: {refused}");
                    }
                }
            }
            // One with parts of its own has no place in the order, in either direction.
            for (before, now) in [(*before, &granular), (&granular, *before)] {
                let refused = resumes(before, now, &[]).unwrap_err();
                assert!(
                    refused.contains("Changed: approval policy (was "),
                    "{refused}"
                );
                assert!(refused.contains("granular"), "{refused}");
                assert!(refused.contains("which may ask you less often"));
            }
        }
        assert_eq!(resumes(&granular, &granular, &[]), Ok(()));
        let mut other = granular.clone();
        let parts = &mut other.policy.as_mut().expect("a policy").parts;
        let policy = parts.get_mut(super::APPROVALS).expect("approvals");
        *policy = policy.replace("\"rules\":true", "\"rules\":false");
        let refused = resumes(&granular, &other, &[]).unwrap_err();
        for part in ["\"rules\":true", "\"rules\":false"] {
            assert!(refused.contains(part), "{refused}");
        }
        // Asking more lets nothing else through.
        let mut moved = request.clone();
        moved.base_url = "https://other.invalid".into();
        let refused = resumes(&never, &moved, &[]).unwrap_err();
        assert!(
            refused.contains("now https://other.invalid). Restore"),
            "{refused}"
        );
        let mut looser = config.clone();
        looser
            .permissions
            .approval_policy
            .set(AskForApproval::OnRequest)?;
        looser
            .permissions
            .set_permission_profile(PermissionProfile::workspace_write())?;
        let looser = identity(&looser, &profile, &info, &key, None)?;
        let mut strict = config.clone();
        strict
            .permissions
            .approval_policy
            .set(AskForApproval::Never)?;
        strict
            .permissions
            .set_permission_profile(PermissionProfile::read_only())?;
        let strict = identity(&strict, &profile, &info, &key, None)?;
        let refused = resumes(&strict, &looser, &[]).unwrap_err();
        assert!(refused.contains("Changed: sandbox"), "{refused}");
        assert!(!refused.contains("approval policy"), "{refused}");
        // Each thing that changed is named, with what it was where that says something.
        let mut other = strict.clone();
        other.provider = "elsewhere".into();
        other.model = "other-model".into();
        other.wire_api = "chat".into();
        other.credential_source = "env:OTHER_KEY".into();
        let parts = &mut other.policy.as_mut().expect("a policy").parts;
        parts.insert("project trust".into(), "\"trusted\"".into());
        parts.insert(super::FEATURES_PART.into(), "shell_tool skel_tools".into());
        parts.insert(super::SHELL.into(), "0".repeat(64));
        parts.insert(super::ACCOUNT.into(), "1".repeat(64));
        parts.insert("allow_unix_sockets".into(), "true".into());
        parts.insert("a later setting".into(), "x".into());
        let mut began = strict.clone();
        let parts = &mut began.policy.as_mut().expect("a policy").parts;
        parts.insert("project trust".into(), "null".into());
        parts.insert(
            super::FEATURES_PART.into(),
            "shell_tool unified_exec".into(),
        );
        let refused = resumes(&began, &other, &[]).unwrap_err();
        assert_eq!(
            refused,
            "a session can only be resumed with the settings it started with. Changed: \
             provider (was openai, now elsewhere); \
             model (was fixture-model, now other-model); \
             wire API (was responses, now chat); \
             credential source; \
             a later setting; \
             account; \
             allow_unix_sockets (was false, now true); \
             command environment; \
             features (now on: skel_tools, now off: unified_exec); \
             project trust (was none, now trusted). \
             Restore them, or start a new session"
        );
        // A record that an older Skel wrote names a policy that is one no more.
        assert!(super::asks_more("\"never\"", "\"on-failure\""));
        assert!(super::asks_more("\"on-failure\"", "\"on-request\""));
        assert!(!super::asks_more("\"on-request\"", "\"on-failure\""));
        assert!(!super::asks_more("\"never\"", "\"never\""));
        assert!(!super::asks_more("\"never\"", "\"always\""));
        assert!(!super::asks_more("never", "untrusted"));
        assert!(!super::asks_more("\"never\"", "{\"granular\":{}}"));
        // Another machine and another server are told by name.
        let refused = resumes(&api, &away, &[]).unwrap_err();
        assert!(
            refused.contains("Changed: execution environment (was none, now devbox)."),
            "{refused}"
        );
        let mut moved = api.clone();
        moved.base_url = "https://other.invalid".into();
        assert_eq!(
            resumes(&api, &moved, &[]).unwrap_err(),
            "a session can only be resumed with the settings it started with. Changed: server address (was https://api.openai.com/v1, now https://other.invalid). Restore them, or start a new session"
        );
        let mut newer = api.clone();
        newer.version += 1;
        assert!(resumes(&newer, &api, &[]).is_err());

        let login =
            AuthManager::from_auth_for_testing(CodexAuth::create_dummy_chatgpt_auth_for_testing());
        let account = identity(&config, &profile, &info, &login, None)?;
        assert_eq!(
            account.base_url,
            CHATGPT_CODEX_BASE_URL.trim_end_matches('/')
        );
        assert_ne!(api.credential_source, account.credential_source);
        assert_ne!(api.policy_sha256, account.policy_sha256);
        let record = serde_json::to_string(&account)?;
        assert!(!record.contains("Access Token"));
        assert!(!record.contains("account_id"));

        // Every feature a profile may turn on changes the fingerprint.
        let mut seen = std::collections::BTreeSet::from([api.policy_sha256.clone()]);
        for feature in crate::config::OPTIONAL {
            let mut toggled = config.clone();
            let on = !toggled.features.enabled(*feature);
            toggled.features.set_enabled(*feature, on)?;
            let route = identity(&toggled, &profile, &info, &key, None)?;
            assert!(
                seen.insert(route.policy_sha256),
                "{} does not change the fingerprint",
                feature.key()
            );
        }
        std::fs::write(
            home.path().join("config.toml"),
            "[skel]\nallow_unix_sockets = true\n",
        )?;
        let looser = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .harness_overrides(ConfigOverrides {
                model: Some("fixture-model".into()),
                model_provider: Some("openai".into()),
                ..Default::default()
            })
            .build()
            .await?;
        let route = identity(&looser, &profile, &info, &key, None)?;
        assert!(seen.insert(route.policy_sha256));
        Ok(())
    }

    /// Since 27 December 2026 a listed model's tool output follows its window. Every version of
    /// the record hashes only the limit that a profile sets, so a session from before goes on.
    #[tokio::test]
    async fn a_session_from_before_tool_output_followed_the_window_resumes() -> anyhow::Result<()> {
        use codex_protocol::openai_models::TruncationPolicyConfig;
        let home = tempfile::tempdir()?;
        let load = async || {
            ConfigBuilder::default()
                .codex_home(home.path().to_path_buf())
                .without_project_context()
                .harness_overrides(ConfigOverrides {
                    model: Some("deepseek-flash".into()),
                    model_provider: Some("openai".into()),
                    ..Default::default()
                })
                .build()
                .await
        };
        let config = load().await?;
        let profile = "hosted".parse()?;
        let key = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("synthetic-only"));
        let startup = build_startup_models(
            &config,
            Arc::clone(&key),
            "fixture".into(),
            Arc::new(ModelCatalogSettings::default()),
        );
        let info = startup
            .models_manager()
            .get_model_info("deepseek-flash", &config.to_models_manager_config())
            .await;
        let followed = TruncationPolicyConfig::bytes(/*limit*/ 100_000);
        assert_eq!(info.truncation_policy, followed);
        // The size is the model's, and is not written into the setting that the records hash.
        assert_eq!(config.tool_output_token_limit, None);

        // What the version before gave the same model and profile.
        let mut before = codex_protocol::openai_models::ModelInfo::clone(&info);
        before.truncation_policy = TruncationPolicyConfig::bytes(/*limit*/ 20_000);
        let now = identity(&config, &profile, &info, &key, None)?;
        let saved = identity(&config, &profile, &before, &key, None)?;
        assert_eq!(resumes(&saved, &now, &[]), Ok(()));
        let accepted = earlier(&config, &info, &key, &now)?;
        let auth = key.auth_cached();
        for (version, window) in [(2, None), (1, before.context_window), (1, Some(272_000))] {
            let old = codex_protocol::protocol::SessionRoute {
                version,
                policy: None,
                policy_sha256: policy_digest(&config, &before, auth.as_ref(), window)?,
                ..saved.clone()
            };
            assert_eq!(resumes(&old, &now, &accepted), Ok(()), "version {version}");
        }

        // They hashed a project's limit as it was written, which is cut since.
        std::fs::write(
            home.path().join("config.toml"),
            "tool_output_token_limit = 2000000\n",
        )?;
        let written = load().await?;
        assert_eq!(written.tool_output_token_limit, Some(2_000_000));
        let mut cut = written.clone();
        cut.tool_output_token_limit = Some(10_000);
        let now = identity(&cut, &profile, &info, &key, None)?;
        let accepted = earlier(&cut, &info, &key, &now)?;
        for (limit, goes_on) in [(2_000_000, true), (10_000, true), (50_000, false)] {
            let mut before = written.clone();
            before.tool_output_token_limit = Some(limit);
            let old = codex_protocol::protocol::SessionRoute {
                version: 2,
                policy: None,
                policy_sha256: policy_digest(&before, &info, auth.as_ref(), None)?,
                ..now.clone()
            };
            assert_eq!(resumes(&old, &now, &accepted).is_ok(), goes_on, "{limit}");
        }
        Ok(())
    }
}
