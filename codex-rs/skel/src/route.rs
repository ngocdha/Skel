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
/// The version of Claude Code that a session began under, for the person to know. It holds up no
/// resume: a process of the pinned version takes over the history, which is Skel's own, and what
/// answers is checked at its start and with every answer.
pub const CLAUDE_CODE: &str = "Claude Code version";
/// How the address of every Claude Code session begins. No other route has this scheme.
const CLAUDE_CODE_SCHEME: &str = "claude-code://";
/// The window that every unlisted model had while version 1 was written.
const UNLISTED_WINDOW: i64 = 272_000;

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
        sorted(&shell.exclude),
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
    Ok([
        ("project trust", trust),
        ("approval policy", approvals),
        ("command environment", shell),
        ("features", features.join(" ")),
        ("model tools", tools),
        ("account", account),
        ("allow_unix_sockets", sockets.to_string()),
        (PLACE, environment.unwrap_or(NOWHERE).into()),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into())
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
/// same or certainly stricter. The profile's name is only a name. `older` are the records that
/// earlier versions wrote for `now`.
pub fn resumes(
    saved: &SessionRoute,
    now: &SessionRoute,
    older: &[SessionRoute],
) -> Result<(), String> {
    let mut differ: Vec<&str> = [
        ("provider", saved.provider == now.provider),
        ("model", saved.model == now.model),
        ("wire API", saved.wire_api == now.wire_api),
        ("server address", address(saved).0 == address(now).0),
        (
            "credential source",
            saved.credential_source == now.credential_source,
        ),
    ]
    .iter()
    .filter(|(_, same)| !same)
    .map(|(name, _)| *name)
    .collect();
    let mut hint = "";
    match (saved.version, &saved.policy, &now.policy) {
        (VERSION, Some(before), Some(now)) => {
            if before.sandbox != now.sandbox && !is_stricter(&now.sandbox, &before.sandbox) {
                differ.push("sandbox, which is not certainly stricter");
            }
            let names: BTreeSet<&String> = before.parts.keys().chain(now.parts.keys()).collect();
            differ.extend(
                names
                    .into_iter()
                    .filter(|name| *name != CLAUDE_CODE)
                    .filter(|name| before.parts.get(*name) != now.parts.get(*name))
                    .map(String::as_str),
            );
        }
        (1 | 2, _, now) => {
            // Those versions ran everything on this machine.
            let place = now.as_ref().and_then(|now| now.parts.get(PLACE));
            if place.is_some_and(|place| ![LOCAL_ENVIRONMENT_ID, NOWHERE].contains(&place.as_str()))
            {
                differ.push(PLACE);
            }
            let same = older.iter().any(|old| {
                old.version == saved.version && old.policy_sha256 == saved.policy_sha256
            });
            if !same {
                differ.push("sandbox, approvals, tools or output limit");
                hint = ". The session is from a version that did not record which. One from before 25 December 2026 can need --codex-defaults";
            }
        }
        _ => return Err("the session was recorded by another version of Skel".into()),
    }
    if differ.is_empty() {
        return Ok(());
    }
    Err(format!(
        "resume needs the settings that the session began with. Changed: {}. Restore them or start a new session{hint}",
        differ.join(", ")
    ))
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
/// window still needs that window restored.
pub fn earlier(
    config: &Config,
    info: &ModelInfo,
    auth: &AuthManager,
    route: &SessionRoute,
) -> anyhow::Result<Vec<SessionRoute>> {
    let cached = auth.auth_cached();
    [
        (2, None),
        (1, info.context_window),
        (1, Some(UNLISTED_WINDOW)),
    ]
    .into_iter()
    .map(|(version, window)| {
        Ok(SessionRoute {
            version,
            policy: None,
            policy_sha256: policy_digest(config, info, cached.as_ref(), window)?,
            ..route.clone()
        })
    })
    .collect()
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
            patterns(&shell.exclude),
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
    use super::policy_digest;
    use super::resumes;
    use codex_core::config::ConfigBuilder;
    use codex_core::config::ConfigOverrides;
    use codex_core_api::AuthManager;
    use codex_core_api::ModelCatalogSettings;
    use codex_core_api::build_startup_models;
    use codex_login::CodexAuth;
    use codex_model_provider::CHATGPT_CODEX_BASE_URL;
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::protocol::SessionPolicy;
    use codex_protocol::protocol::SessionRoute;
    use std::sync::Arc;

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
                    refused.contains("Changed: server address."),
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
            let mut other = now.clone();
            change(&mut other);
            let refused = resumes(&saved, &other, &[]).unwrap_err();
            assert!(refused.contains(&format!("Changed: {name}.")), "{refused}");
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
        assert!(refused.unwrap_err().contains("Changed: server address."));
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
        // Another machine and another server are told by name.
        let refused = resumes(&api, &away, &[]).unwrap_err();
        assert!(
            refused.contains("Changed: execution environment."),
            "{refused}"
        );
        let mut moved = api.clone();
        moved.base_url = "https://other.invalid".into();
        let refused = resumes(&api, &moved, &[]).unwrap_err();
        assert!(refused.contains("Changed: server address."), "{refused}");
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
}
