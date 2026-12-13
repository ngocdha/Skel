use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;
use codex_cloud_config::managed_config_bundle_loader_for_storage;
use codex_config::ApplicationRequirementsToml;
use codex_config::LoaderOverrides;
use codex_config::NetworkDomainPermissionToml;
use codex_config::ProfileV2Name;
use codex_core::config::ConfigBuilder;
use codex_core::config::ConfigOverrides;
use codex_core::config::resolve_profile_v2_config_path;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ApprovalsReviewer;
use codex_core_api::Arg0DispatchPaths;
use codex_core_api::Config;
use codex_core_api::ConfigLoadOptions;
use codex_core_api::Feature;
use codex_core_api::OPENAI_PROVIDER_ID;
use codex_core_api::ThreadStoreConfig;
use codex_core_api::WebSearchMode;
use codex_core_api::bootstrap_auth_config;
use codex_core_api::load_config_toml_with_layer_stack;

use codex_http_client::DestinationPolicy;
use codex_http_client::NetworkPolicy;
use codex_http_client::NetworkPolicyController;
use codex_login::AuthRouteConfig;
use codex_protocol::config_types::EnvironmentVariablePattern;

// Match the provider and credential name emitted by Unsloth Studio for Codex.
const STUDIO_PROVIDER: &str = "unsloth_api";
const STUDIO_TOKEN: &str = "UNSLOTH_STUDIO_AUTH_TOKEN";

// Same application-level host allowlist as stock exec, independent of the
// tool sandbox. These sessions have a single account and no policy reload UI.
fn network_policy(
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

/// Select the host home before arg0 creates aliases or loads dotenv.
pub fn isolate_home() -> anyhow::Result<()> {
    // The filesystem helper runs with a scrubbed environment and may not
    // access any home. arg0 handles it before any config or auth lookup.
    if std::env::args_os().nth(1).as_deref()
        == Some(codex_exec_server::CODEX_FS_HELPER_ARG1.as_ref())
    {
        return Ok(());
    }
    let user = dirs::home_dir().context("cannot resolve home directory")?;
    let home = std::env::var_os("LOCAL_AGENT_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| user.join(".local-agent"));
    ensure!(home.is_absolute(), "LOCAL_AGENT_HOME must be absolute");
    std::fs::create_dir_all(&home)?;
    let home = home.canonicalize()?;
    let stock = user.join(".codex");
    ensure!(
        !home.starts_with(stock.canonicalize().unwrap_or(stock)),
        "choose a home outside ~/.codex"
    );
    ensure!(home.to_str().is_some(), "LOCAL_AGENT_HOME must be UTF-8");
    // SAFETY: main is still single-threaded. Child helpers inherit both paths.
    unsafe {
        std::env::set_var("CODEX_HOME", &home);
        std::env::set_var("CODEX_SQLITE_HOME", &home);
    }
    Ok(())
}

fn loopback(url: &str) -> bool {
    url.trim_end_matches('/')
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix("/v1"))
        .and_then(|s| s.parse::<SocketAddr>().ok())
        .is_some_and(|addr| addr.ip().is_loopback() && addr.port() != 0)
}

pub async fn load(
    home: AbsolutePathBuf,
    profile: ProfileV2Name,
    paths: Arg0DispatchPaths,
    ephemeral: bool,
) -> anyhow::Result<Config> {
    let cwd = AbsolutePathBuf::current_dir()?;
    let path = resolve_profile_v2_config_path(&home, &profile);
    ensure!(path.is_file(), "missing profile {}", path.display());
    let loader = LoaderOverrides {
        user_config_path: Some(path),
        user_config_profile: Some(profile),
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
    let id = base
        .model_provider
        .as_deref()
        .context("select model_provider explicitly")?;
    ensure!(
        user.get("model_provider").and_then(|v| v.as_str()) == Some(id)
            && user.get("model").and_then(|v| v.as_str()) == base.model.as_deref()
            && base.model.as_ref().is_some_and(|m| !m.trim().is_empty()),
        "set model and model_provider in the local-agent home"
    );
    ensure!(
        auth.chatgpt_base_url.is_none() && base.openai_base_url.is_none(),
        "hosted endpoint overrides are unsupported"
    );
    let hosted = id == OPENAI_PROVIDER_ID;
    if !hosted {
        let p = base
            .model_providers
            .get(id)
            .context("define a loopback Responses provider")?;
        ensure!(
            p.base_url.as_deref().is_some_and(loopback)
                && !p.requires_openai_auth
                && !p.supports_websockets
                && p.experimental_bearer_token.is_none()
                && p.auth.is_none()
                && p.gateway_oauth.is_none()
                && p.aws.is_none()
                && p.http_headers.is_none()
                && p.env_http_headers.is_none()
                && p.query_params.is_none()
                && p.model_catalog_url.is_none()
                && p.usage_url.is_none(),
            "custom providers require a loopback Responses URL and cannot supply inline credentials or headers"
        );
        if id == STUDIO_PROVIDER {
            let provider = user
                .get("model_providers")
                .and_then(|providers| providers.get(id))
                .context("define unsloth_api in the local-agent home")?;
            ensure!(
                provider.get("base_url").and_then(|v| v.as_str()) == p.base_url.as_deref()
                    && provider.get("env_key").and_then(|v| v.as_str()) == Some(STUDIO_TOKEN)
                    && p.env_key.as_deref() == Some(STUDIO_TOKEN),
                "pin the Studio URL and env_key = \"{STUDIO_TOKEN}\" in the local-agent home"
            );
        } else {
            ensure!(
                p.env_key.is_none(),
                "only unsloth_api supports local authentication"
            );
        }
    }
    let store = auth.auth_credentials_store_mode;
    let requirements = bootstrap.config_layer_stack.requirements_toml();
    let local_policy = network_policy(requirements.application.as_ref())?;
    let cloud = if hosted {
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
            "local sessions cannot fetch required remote policy"
        );
        Default::default()
    };
    let mut config = ConfigBuilder::default()
        .codex_home(home.to_path_buf())
        .loader_overrides(loader)
        .harness_overrides(ConfigOverrides {
            codex_self_exe: paths.codex_self_exe,
            codex_linux_sandbox_exe: paths.codex_linux_sandbox_exe,
            ephemeral: Some(ephemeral),
            ..Default::default()
        })
        .strict_config(true)
        .cloud_config_bundle(cloud)
        .build_with_validation(|resolved, _, _| {
            if resolved.model != base.model
                || resolved.model_provider != base.model_provider
                || resolved.model_providers.get(id) != base.model_providers.get(id)
                || resolved.openai_base_url != base.openai_base_url
                || resolved.chatgpt_base_url != base.chatgpt_base_url
            {
                return Err(std::io::Error::other(
                    "configuration redirects the selected profile",
                ));
            }
            Ok(())
        })
        .await?;
    let stack = &config.config_layer_stack;
    stack.ensure_config_server_applied()?;
    let policy = network_policy(stack.requirements_toml().application.as_ref())?;
    config.application_network_policy = if hosted {
        policy
    } else {
        let base_url = config
            .model_provider
            .base_url
            .as_deref()
            .context("missing local endpoint")?;
        let endpoint = format!("{}/responses", base_url.trim_end_matches('/')).parse()?;
        policy.acquire(&endpoint)?;
        policy.restrict_to_endpoints([endpoint].into())
    };
    ensure!(
        stack.requirements().local_allowed(),
        "managed policy forbids local execution"
    );
    ensure!(
        config.model_provider_id == id
            && config.model == base.model
            && !config.chatgpt_base_url_is_explicit
            && if hosted {
                config.model_provider.base_url.is_none()
            } else {
                base.model_providers.get(id) == Some(&config.model_provider)
            },
        "resolved model or destination differs from selected profile"
    );
    ensure!(
        config.sqlite.home() == home.as_path()
            && matches!(config.experimental_thread_store, ThreadStoreConfig::Local),
        "local-agent requires local storage under LOCAL_AGENT_HOME"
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
            && !stack
                .requirements()
                .auto_review_required_for_model(config.model.as_deref().context("model required")?),
        "automatic approval review is unsupported"
    );
    ensure!(
        stack.requirements().managed_hooks.is_none(),
        "mandatory hooks are unsupported"
    );
    ensure!(
        !config
            .mcp_servers
            .get()
            .values()
            .any(|s| s.enabled && s.required),
        "required MCP servers are unsupported"
    );
    // Check the key only after validating the effective destination and policy.
    if id == STUDIO_PROVIDER {
        config.model_provider.api_key()?;
    }
    // A user might export the token and then select another profile. Keep it
    // out of tool environments in either case, including explicit overrides.
    let shell = &mut config.permissions.shell_environment_policy;
    shell
        .exclude
        .push(EnvironmentVariablePattern::new_case_insensitive(
            STUDIO_TOKEN,
        ));
    shell
        .r#set
        .retain(|key, _| !key.eq_ignore_ascii_case(STUDIO_TOKEN));
    config.mcp_servers.set(Default::default())?;
    config.web_search_mode.set(WebSearchMode::Disabled)?;
    config.web_search_mode_was_explicit = true;
    config.agents_enabled = false;
    config.experimental_request_user_input_enabled = false;
    config.update_plan_enabled = false;
    config.analytics_enabled = Some(false);
    config.notify = None;
    for feature in [
        Feature::Apps,
        Feature::Plugins,
        Feature::CodexHooks,
        Feature::PluginHooks,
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
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::load;
    use super::loopback;
    use super::network_policy;
    use codex_config::ApplicationNetworkRequirementsToml;
    use codex_config::ApplicationRequirementsToml;
    use codex_config::NetworkDomainPermissionToml;
    use codex_core_api::AbsolutePathBuf;
    use codex_core_api::Arg0DispatchPaths;
    use codex_core_api::AuthCredentialsStoreMode;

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
        ))
        .await?;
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

    #[test]
    fn loopback_has_no_credentials_or_ambiguous_authority() {
        assert!(loopback("http://127.0.0.1:11434/v1"));
        assert!(loopback("http://[::1]:8080/v1/"));
        for url in [
            "http://127.0.0.1:80@host/v1",
            "http://host:8000/v1",
            "http://127.0.0.1:0/v1",
            "http://127.0.0.1:8080/other",
            "http://127.0.0.1:8080/v1?q=1",
        ] {
            assert!(!loopback(url));
        }
    }
}
