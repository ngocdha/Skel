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
/// The approval policies by how much they ask, the least first. `on-failure` is in records of
/// versions that had it. A granular policy asks for some things and refuses others unasked, so it
/// has no place among them.
const ASKS: [&str; 4] = ["never", "on-failure", "on-request", "untrusted"];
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
        (APPROVALS, approvals),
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

/// Whether the approval policy `now` certainly asks the person more than `before` did, both as a
/// session records them.
fn asks_more(before: &str, now: &str) -> bool {
    let place = |policy: &str| {
        let name: String = serde_json::from_str(policy).ok()?;
        ASKS.iter().position(|own| *own == name)
    };
    matches!((place(before), place(now)), (Some(before), Some(now)) if now > before)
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
    let mut differ: Vec<&str> = [
        ("provider", saved.provider == now.provider),
        ("model", saved.model == now.model),
        ("wire API", saved.wire_api == now.wire_api),
        ("server address", saved.base_url == now.base_url),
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
            for name in names {
                match (before.parts.get(name), now.parts.get(name)) {
                    (before, now) if before == now => {}
                    (Some(before), Some(now)) if name == APPROVALS && asks_more(before, now) => {}
                    (Some(_), Some(_)) if name == APPROVALS => {
                        differ.push("approval policy, which does not certainly ask more");
                    }
                    _ => differ.push(name),
                }
            }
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
    use codex_protocol::protocol::AskForApproval;
    use codex_protocol::protocol::GranularApprovalConfig;
    use std::sync::Arc;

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
                        let told = "Changed: approval policy, which does not certainly ask more.";
                        assert!(refused.contains(told), "{less} to {more}: {refused}");
                    }
                }
            }
            // One with parts of its own has no place in the order, in either direction.
            for (before, now) in [(*before, &granular), (&granular, *before)] {
                let refused = resumes(before, now, &[]).unwrap_err();
                assert!(refused.contains("Changed: approval policy"), "{refused}");
            }
        }
        assert_eq!(resumes(&granular, &granular, &[]), Ok(()));
        // Asking more lets nothing else through.
        let mut moved = request.clone();
        moved.base_url = "https://other.invalid".into();
        let refused = resumes(&never, &moved, &[]).unwrap_err();
        assert!(refused.contains("Changed: server address."), "{refused}");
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
