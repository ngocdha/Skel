//! Persist only the destination and a fingerprint of the resolved execution policy.
//! Credential rotation and transport retry settings do not change the destination.
//! Neither does the context window. A catalog update can change it, and Core
//! compacts before the next request when the history no longer fits.

use std::collections::BTreeMap;

use anyhow::Context;
use codex_config::ProfileV2Name;
use codex_core_api::AuthManager;
use codex_core_api::CodexAuth;
use codex_core_api::Config;
use codex_core_api::Feature;
use codex_model_provider::resolve_api_provider;
use codex_protocol::config_types::EnvironmentVariablePattern;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::protocol::SessionRoute;
use sha2::Digest;
use sha2::Sha256;

/// Version 1 hashed the context window too.
const VERSION: u32 = 2;
/// The window that every unlisted model had while version 1 was written.
const UNLISTED_WINDOW: i64 = 272_000;

pub fn identity(
    config: &Config,
    profile: &ProfileV2Name,
    info: &ModelInfo,
    auth: &AuthManager,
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
    })
}

/// The version 1 records of the same route. A digest cannot be read back, so
/// this tries the windows such a thread is likely to have had: the current one,
/// and the one its model had before it was listed. A thread saved with another
/// window still needs that window restored.
pub fn earlier(
    config: &Config,
    info: &ModelInfo,
    auth: &AuthManager,
    route: &SessionRoute,
) -> anyhow::Result<Vec<SessionRoute>> {
    let cached = auth.auth_cached();
    [info.context_window, Some(UNLISTED_WINDOW)]
        .into_iter()
        .map(|window| {
            Ok(SessionRoute {
                version: 1,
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
    let features = [
        Feature::ShellTool,
        Feature::UnifiedExec,
        Feature::UnifiedExecTty,
        Feature::ApplyPatchFreeform,
        Feature::RequestPermissionsTool,
        Feature::IncrementalTools,
        Feature::ShellSnapshot,
        Feature::ShellSnapshotV2,
        Feature::ApplyPatchPreserveLineEndings,
    ]
    .map(|feature| (feature.key(), config.features.enabled(feature)));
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
    use codex_core::config::ConfigBuilder;
    use codex_core::config::ConfigOverrides;
    use codex_core_api::AuthManager;
    use codex_core_api::ModelCatalogSettings;
    use codex_core_api::build_startup_models;
    use codex_login::CodexAuth;
    use codex_model_provider::CHATGPT_CODEX_BASE_URL;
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
        let api = identity(&config, &profile, &info, &key)?;
        assert_eq!(api.base_url, "https://api.openai.com/v1");
        assert_eq!(api.wire_api, "responses");
        assert!(!serde_json::to_string(&api)?.contains("synthetic-only"));
        let rotated = AuthManager::from_auth_for_testing(CodexAuth::from_api_key("rotated"));
        assert_eq!(api, identity(&config, &profile, &info, &rotated)?);

        // A catalog update can change the window, which must not block a resume.
        let mut resized = codex_protocol::openai_models::ModelInfo::clone(&info);
        resized.context_window = Some(65_536);
        assert_eq!(api, identity(&config, &profile, &resized, &key)?);
        // Threads saved earlier hashed it: either the current one, or the
        // default from before the model was listed.
        let old = |window| -> anyhow::Result<_> {
            Ok(codex_protocol::protocol::SessionRoute {
                version: 1,
                policy_sha256: policy_digest(&config, &info, key.auth_cached().as_ref(), window)?,
                ..api.clone()
            })
        };
        let accepted = earlier(&config, &resized, &key, &api)?;
        assert_eq!(accepted, vec![old(Some(65_536))?, old(Some(272_000))?]);
        assert!(!accepted.contains(&old(Some(8_192))?));

        let login =
            AuthManager::from_auth_for_testing(CodexAuth::create_dummy_chatgpt_auth_for_testing());
        let account = identity(&config, &profile, &info, &login)?;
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
            let route = identity(&toggled, &profile, &info, &key)?;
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
        let route = identity(&looser, &profile, &info, &key)?;
        assert!(seen.insert(route.policy_sha256));
        Ok(())
    }
}
