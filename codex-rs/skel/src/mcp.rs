//! What a person is told of MCP servers. None starts yet: `config::load` leaves them all out.

use codex_protocol::protocol::McpStartupStatus;
use codex_protocol::protocol::McpStartupUpdateEvent;
use skel_events::Event;
use skel_events::one_row;

/// Which protocol a server speaks once it is ready, or why it is not. An error can hold the
/// server's own words.
pub fn told(update: &McpStartupUpdateEvent) -> Option<Event> {
    let server = one_row(&update.server);
    match (&update.status, &update.protocol_version) {
        (McpStartupStatus::Ready, Some(version)) => {
            let version = one_row(version);
            let text = format!("MCP server {server} is ready. It speaks MCP {version}");
            Some(Event::Note(text))
        }
        (McpStartupStatus::Failed { error, .. }, _) => {
            let text = format!("MCP server {server} did not start: {}", one_row(error));
            Some(Event::Warning(text))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_started_says_what_it_speaks_and_one_that_did_not_why() {
        let update = |status, version: Option<&str>| McpStartupUpdateEvent {
            server: "docs".into(),
            environment_id: None,
            status,
            protocol_version: version.map(Into::into),
            tools: vec![],
            duration_ms: None,
        };
        let ready = || McpStartupStatus::Ready;
        for version in ["2026-07-28", "2025-06-18"] {
            assert_eq!(
                told(&update(ready(), Some(version))),
                Some(Event::Note(format!(
                    "MCP server docs is ready. It speaks MCP {version}"
                )))
            );
        }
        let failed = McpStartupStatus::Failed {
            error: "no \u{1b}[2J\nprogram".into(),
            reason: None,
        };
        assert_eq!(
            told(&update(failed, None)),
            Some(Event::Warning(
                "MCP server docs did not start: no \\u{1b}[2J program".into()
            ))
        );
        for quiet in [McpStartupStatus::Starting, McpStartupStatus::Cancelled] {
            assert_eq!(told(&update(quiet, None)), None);
        }
        // One that is kept was told of before.
        assert_eq!(told(&update(ready(), None)), None);
    }
}
