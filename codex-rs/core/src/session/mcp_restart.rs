//! Starts a server again that ended while its session goes on, for a host that calls the tools of
//! servers and does nothing else with them. A call that was lost with the server is not sent again:
//! the model reads that it failed, and decides.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::PoisonError;

use codex_mcp::McpServerKey;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::WarningEvent;

use super::session::Session;
use super::turn_context::TurnContext;
use crate::McpRefreshReason;

/// So often in one session. One that ends once more stays away, and its tools with it.
const MOST_RESTARTS: u32 = 3;

/// How often each server ended.
#[derive(Default)]
pub(super) struct McpRestarts(Mutex<BTreeMap<McpServerKey, u32>>);

impl McpRestarts {
    /// Counts that `server` ended, and says whether it is started again.
    fn ended(&self, server: &McpServerKey) -> bool {
        let mut ended = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let times = ended.entry(server.clone()).or_default();
        *times += 1;
        *times <= MOST_RESTARTS
    }

    pub(super) fn stays_away(&self, server: &McpServerKey) -> bool {
        let ended = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        ended
            .get(server)
            .is_some_and(|times| *times > MOST_RESTARTS)
    }
}

impl Session {
    /// Called before each request, which then waits for what starts here.
    pub(super) async fn restart_ended_mcp_servers(&self, turn_context: &TurnContext) {
        if !turn_context.config.mcp_tools_only {
            return;
        }
        for (server, printed) in self.services.mcp_runtime.ended_servers().await {
            let next = match self.mcp_restarts.ended(&server) {
                true => "It is started again".to_string(),
                false => format!(
                    "It was started again {MOST_RESTARTS} times, and stays away now for the rest of \
                     this session"
                ),
            };
            let printed = printed.map_or(String::new(), |own| format!(". It printed: {own}"));
            let message = format!("MCP server {} ended. {next}{printed}", server.name());
            self.send_event(turn_context, EventMsg::Warning(WarningEvent { message }))
                .await;
            self.mark_mcp_runtime_dirty(McpRefreshReason::ExplicitServerReconnect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_ends_too_often_stays_away() {
        let restarts = McpRestarts::default();
        let [one, other] = ["one", "other"].map(McpServerKey::unscoped);
        for _ in 0..MOST_RESTARTS {
            assert!(restarts.ended(&one));
            assert!(!restarts.stays_away(&one));
        }
        assert!(!restarts.ended(&one));
        assert!(restarts.stays_away(&one));
        assert!(!restarts.stays_away(&other));
        assert!(restarts.ended(&other));
    }
}
