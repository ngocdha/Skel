use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use async_channel::Sender;
use codex_api::SharedAuthProvider;
use codex_config::McpServerAuth;
use codex_config::McpServerConfig;
use codex_config::McpServerTransportConfig;
use codex_protocol::protocol::Event;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::McpStartupFailureReason;
use codex_protocol::protocol::McpStartupUpdateEvent;
use codex_rmcp_client::McpAuthState;
use codex_rmcp_client::McpLoginRequirement;

use crate::mcp::CODEX_APPS_MCP_SERVER_NAME;
use crate::rmcp_client::DEFAULT_STARTUP_TIMEOUT;
use crate::rmcp_client::PRINTED;
use crate::rmcp_client::StartupOutcomeError;
use crate::server::EffectiveMcpServer;

/// Makes ChatGPT authentication available to servers that explicitly opt in.
pub(super) fn chatgpt_auth_provider_for_server(
    server: &EffectiveMcpServer,
    chatgpt_auth_provider: Option<SharedAuthProvider>,
) -> Option<SharedAuthProvider> {
    if !matches!(&server.config().auth, McpServerAuth::ChatGpt)
        || !server.config().is_local_environment()
    {
        return None;
    }
    chatgpt_auth_provider
}

pub(super) fn should_share_codex_apps_tools_cache(
    server_name: &str,
    uses_env_bearer_token: bool,
) -> bool {
    server_name == CODEX_APPS_MCP_SERVER_NAME && !uses_env_bearer_token
}

pub(super) async fn emit_update(
    submit_id: &str,
    tx_event: &Sender<Event>,
    update: McpStartupUpdateEvent,
) -> Result<(), Box<async_channel::SendError<Event>>> {
    tx_event
        .send(Event {
            id: submit_id.to_string(),
            msg: EventMsg::McpStartupUpdate(update),
        })
        .await
        .map_err(Box::new)
}

pub(super) fn mcp_startup_failure_reason(
    auth_state: Option<McpAuthState>,
    error: &StartupOutcomeError,
) -> Option<McpStartupFailureReason> {
    if !error.is_authentication_required() {
        return None;
    }
    if let StartupOutcomeError::Failed {
        is_ema_authentication_required: true,
        ..
    } = error
    {
        return Some(McpStartupFailureReason::ReauthenticationRequired);
    }
    match auth_state {
        Some(
            McpAuthState::LoggedOut(McpLoginRequirement::Reauthentication) | McpAuthState::OAuth,
        ) => Some(McpStartupFailureReason::ReauthenticationRequired),
        Some(
            McpAuthState::Unsupported
            | McpAuthState::Unknown
            | McpAuthState::LoggedOut(McpLoginRequirement::Login)
            | McpAuthState::BearerToken,
        )
        | None => None,
    }
}

pub(super) fn mcp_init_error_display(
    server_name: &str,
    config: Option<&McpServerConfig>,
    error: &StartupOutcomeError,
    reason: Option<McpStartupFailureReason>,
) -> String {
    let server_key = if !server_name.is_empty()
        && server_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        server_name.to_string()
    } else {
        serde_json::Value::String(server_name.to_string()).to_string()
    };
    if let Some(McpServerTransportConfig::StreamableHttp {
        url,
        bearer_token_env_var,
        http_headers,
        ..
    }) = config.map(|config| &config.transport)
        && url == "https://api.githubcopilot.com/mcp/"
        && bearer_token_env_var.is_none()
        && http_headers.as_ref().map(HashMap::is_empty).unwrap_or(true)
    {
        format!(
            "GitHub MCP does not support OAuth. Log in by adding a personal access token (https://github.com/settings/personal-access-tokens) to your environment and config.toml:\n[mcp_servers.{server_key}]\nbearer_token_env_var = CODEX_GITHUB_PERSONAL_ACCESS_TOKEN"
        )
    } else if error.is_authentication_required() {
        let recovery_hint =
            if config.is_some_and(|config| matches!(config.auth, McpServerAuth::EmaAuth)) {
                "Sign in to your enterprise provider in Codex, then start a new thread.".to_string()
            } else if config.is_some_and(|config| !config.is_local_environment()) {
                "Use your client's MCP OAuth sign-in flow.".to_string()
            } else {
                format!("Run `codex mcp login {server_name}`.")
            };
        let auth_status = match reason {
            Some(McpStartupFailureReason::ReauthenticationRequired) => {
                "requires OAuth reauthentication"
            }
            None => "is not logged in",
        };
        format!("The {server_name} MCP server {auth_status}. {recovery_hint}")
    } else if matches!(
        error,
        StartupOutcomeError::Failed { error, .. }
            if error.contains("request timed out")
                || error.contains("timed out handshaking with MCP server")
                || error.contains("MCP client startup timed out")
    ) {
        let startup_timeout_secs = config
            .and_then(|config| config.startup_timeout_sec)
            .unwrap_or(DEFAULT_STARTUP_TIMEOUT)
            .as_secs();
        format!(
            "MCP client for `{server_name}` timed out after {startup_timeout_secs} seconds. Add or adjust `startup_timeout_sec` in your config.toml:\n[mcp_servers.{server_key}]\nstartup_timeout_sec = XX"
        )
    } else {
        format!("MCP client for `{server_name}` failed to start: {error:#}")
    }
}

/// Why a server did not start, for a host whose person has no `config.toml` to put it right in:
/// what happened, and what the server printed.
pub(super) fn plain_failure(error: &StartupOutcomeError, most: Duration) -> String {
    let StartupOutcomeError::Failed { error, .. } = error else {
        return error.to_string();
    };
    let (what, printed) = match error.split_once(PRINTED) {
        Some((what, printed)) => (what, format!("{PRINTED}{printed}")),
        None => (error.as_str(), String::new()),
    };
    let what = if what.contains("timed out") {
        format!("it was not ready within {} seconds", most.as_secs())
    } else if what.contains("connection closed") {
        "it ended before it was ready".to_string()
    } else {
        what.to_string()
    };
    what + &printed
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn a_failure_says_what_happened_and_what_was_printed() {
        let failed = |what: &str, printed: Option<&str>| {
            let error = StartupOutcomeError::from(anyhow::anyhow!("{what}"));
            let error = error.with_last_words(printed.map(Into::into));
            plain_failure(&error, Duration::from_secs(30))
        };
        let closed = "handshaking with MCP server failed: connection closed: initialize response";
        assert_eq!(failed(closed, None), "it ended before it was ready");
        assert_eq!(
            failed(closed, Some("no\u{200d} key. timed out")),
            "it ended before it was ready. It printed: no\\u{200d} key. timed out"
        );
        assert_eq!(
            failed("timed out handshaking with MCP server after 30s", Some("a")),
            "it was not ready within 30 seconds. It printed: a"
        );
        // Anything else is not told apart, so all of it is there.
        assert_eq!(
            failed("No such file or directory", None),
            "No such file or directory"
        );
    }
}
