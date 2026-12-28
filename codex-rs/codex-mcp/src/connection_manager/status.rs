//! Read-only connection state; observing a server must not start it.

use std::collections::HashMap;

use codex_protocol::mcp::McpServerConnectionStatus;

use super::McpConnectionSet;
use crate::McpServerKey;
use crate::client_tool_catalog::ToolCatalogSnapshot;
use crate::plain_tool::written_out;
use crate::server::McpServerConnectionIdentity;

/// The names of a server's own tools that a person is told, and the characters of each. A server can
/// list as many and as long ones as it likes.
const MOST_NAMES: usize = 200;
const LONGEST_NAME: usize = 128;

pub(super) fn listed_names(catalog: ToolCatalogSnapshot) -> Vec<String> {
    let names = catalog.tools.iter().take(MOST_NAMES);
    names
        .map(|own| own.tool.name.chars().take(LONGEST_NAME).collect())
        .collect()
}

impl McpConnectionSet {
    pub(crate) fn has_failed_startup_for_retry(&self) -> bool {
        self.servers.values().any(|view| {
            let client = &view.connection.client;
            // Apps manages its own reconnects. Leave pending handshakes alone.
            client.startup_reconnect.is_none()
                && !client.cancel_token.is_cancelled()
                && matches!(
                    client.client.peek(),
                    Some(Err(error @ super::StartupOutcomeError::Failed { .. }))
                        if !error.is_authentication_required()
                )
        })
    }

    /// Reads readiness without starting deferred clients or consulting the OAuth store.
    pub(crate) async fn has_reusable_status_catalog(&self, key: &McpServerKey) -> bool {
        let Some(view) = self.servers.get(key) else {
            return false;
        };
        let connection = &view.connection;
        connection
            .identity
            .as_ref()
            .is_some_and(McpServerConnectionIdentity::has_fixed_status_credentials)
            && connection.client.connection_status().await == McpServerConnectionStatus::Connected
    }

    /// The servers that were ready and have ended since, each with the last that it printed.
    pub(crate) async fn ended(&self) -> Vec<(McpServerKey, Option<String>)> {
        let mut ended = vec![];
        for (key, view) in &self.servers {
            if let Some(Ok(own)) = view.connection.client.client.peek()
                && own.client.is_closed().await
            {
                let printed = own.client.printed().await;
                ended.push((key.clone(), printed.map(|own| written_out(&own))));
            }
        }
        ended.sort_by(|(left, _), (right, _)| left.name().cmp(right.name()));
        ended
    }

    pub(crate) async fn connection_statuses(
        &self,
    ) -> HashMap<McpServerKey, McpServerConnectionStatus> {
        use McpServerConnectionStatus as Status;

        let mut statuses = self
            .disabled_servers
            .iter()
            .map(|name| (name.clone(), Status::Disabled))
            .collect::<HashMap<_, _>>();
        for (name, view) in &self.servers {
            let connection = &view.connection;
            let client = &connection.client;
            let status = if connection.startup_is_dormant() && !client.cancel_token.is_cancelled() {
                Status::NotStarted
            } else {
                client.connection_status().await
            };
            statuses.insert(name.to_owned(), status);
        }
        statuses
    }
}
