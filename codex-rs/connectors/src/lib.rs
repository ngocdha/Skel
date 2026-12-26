use std::time::Duration;

pub mod accessible;
mod app_info;
mod app_tool_policy;
mod connector_runtime;
pub mod merge;
pub mod metadata;
mod plugin_config;
mod snapshot;

pub use app_info::AppBranding;
pub use app_info::AppInfo;
pub use app_info::AppMetadata;
pub use app_info::AppReview;
pub use app_info::AppScreenshot;
pub use app_tool_policy::AppToolPolicy;
pub use app_tool_policy::AppToolPolicyEvaluator;
pub use app_tool_policy::AppToolPolicyInput;
pub use app_tool_policy::app_is_enabled;
pub use app_tool_policy::apps_config_from_layer_stack;
pub use app_tool_policy::connector_supports_encrypted_arguments;
pub use connector_runtime::AppsCatalogLoad;
pub use connector_runtime::AppsCatalogPersistence;
pub use connector_runtime::AppsDiscoveryRevision;
pub use connector_runtime::AppsMcpConfig;
pub use connector_runtime::ConnectorRuntimeContext;
pub use connector_runtime::ConnectorRuntimeContextKey;
pub use connector_runtime::ConnectorRuntimeFetchSource;
pub use connector_runtime::ConnectorRuntimeFetchTicket;
pub use connector_runtime::ConnectorRuntimeIdentity;
pub use connector_runtime::ConnectorRuntimeManager;
pub use connector_runtime::ConnectorRuntimePayload;
pub use connector_runtime::ConnectorRuntimeSnapshot;
pub use connector_runtime::connector_runtime_context_key;
pub use plugin_config::parse_plugin_app_config;
pub use plugin_config::parse_plugin_app_config_value;
pub use snapshot::ConnectorSnapshot;
pub use snapshot::PluginConnectorSource;

pub const CONNECTORS_CACHE_TTL: Duration = Duration::from_secs(3600);

fn connector_install_url(name: &str, connector_id: &str) -> String {
    let chatgpt_base_url = std::env::var("CODEX_APP_SERVER_CHATGPT_BASE_URL")
        .unwrap_or_else(|_| "https://chatgpt.com".to_string());
    let chatgpt_origin = chatgpt_base_url
        .trim_end_matches('/')
        .trim_end_matches("/backend-api");
    let slug = connector_name_slug(name);
    format!("{chatgpt_origin}/apps/{slug}/{connector_id}")
}

fn connector_name_slug(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            normalized.push(character.to_ascii_lowercase());
        } else {
            normalized.push('-');
        }
    }
    let normalized = normalized.trim_matches('-');
    if normalized.is_empty() {
        "app".to_string()
    } else {
        normalized.to_string()
    }
}

fn normalize_connector_value(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn connector_install_url_uses_configured_origin() {
        let chatgpt_base_url = std::env::var("CODEX_APP_SERVER_CHATGPT_BASE_URL")
            .unwrap_or_else(|_| "https://chatgpt.com".to_string());
        let chatgpt_origin = chatgpt_base_url
            .trim_end_matches('/')
            .trim_end_matches("/backend-api");
        assert_eq!(
            connector_install_url("Google Calendar", "calendar"),
            format!("{chatgpt_origin}/apps/google-calendar/calendar"),
        );
    }
}
