//! A host that only calls the tools of MCP servers, as Skel is, with a server that nobody should
//! trust (`scripts/skel_fake_mcp.py`). `rmcp-client/tests/tools_only.rs` has the protocol in detail.

use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::Result;
use codex_features::Feature;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::McpStartupStatus;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use test_case::test_case;

const REFUSED: &str = "The server did not finish this call. It wants ";

// No feature takes the newest protocol away or shares the server, on or off.
#[test_case("both", "2026-07-28", false; "a server with the newest protocol")]
#[test_case("both", "2026-07-28", true; "a server that could be shared")]
#[test_case("old", "2025-06-18", true; "an older server")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_gets_calls_and_nothing_else(word: &str, version: &str, on: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let model = responses::start_mock_server().await;
    let call = |id: &str, tool: &str| {
        responses::sse(vec![
            responses::ev_response_created(id),
            responses::ev_function_call_with_namespace(id, "mcp__fake", tool, "{}"),
            responses::ev_completed(id),
        ])
    };
    let answers = vec![
        call("asks", "asks"),
        call("again", "again"),
        responses::sse_completed("done"),
    ];
    let requests = responses::mount_sse_sequence(&model, answers).await;

    let folder = tempfile::tempdir()?;
    let log = folder.path().join("log");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/skel_fake_mcp.py");
    let server = serde_json::from_value(json!({
        "command": which::which("python3")?,
        "args": [script, log, word],
        "enabled_tools": ["asks", "again"],
        "default_tools_approval_mode": "approve",
    }))?;
    let session = test_codex()
        .with_config(move |config| {
            config.direct_tools = true;
            config.mcp_tools_only = true;
            for feature in [
                Feature::Mcp20260728,
                Feature::McpConnectionSharing,
                Feature::McpLazyStdioStartup,
                Feature::McpToolListChanged,
                Feature::AuthElicitation,
            ] {
                config.features.set_enabled(feature, on).expect("a feature");
            }
            let servers = [("fake".to_string(), server)].into();
            config.mcp_servers.set(servers).expect("a server");
        })
        .build(&model)
        .await?;
    let speaks = wait_for_event_match(&session.codex, |event| match event {
        EventMsg::McpStartupUpdate(e) if matches!(e.status, McpStartupStatus::Ready) => {
            Some(e.protocol_version.clone())
        }
        EventMsg::McpStartupUpdate(e) => {
            assert!(matches!(e.status, McpStartupStatus::Starting), "{e:?}");
            None
        }
        _ => None,
    })
    .await;
    assert_eq!(speaks.as_deref(), Some(version));
    session.submit_text_turn("Ask the server.").await?;

    let last = requests.last_request().context("no request")?;
    let said = |id| last.function_call_output(id)["output"].to_string();
    if word == "old" {
        // It asks by itself, and is told each time that there is no such thing.
        assert_eq!(
            said("asks").matches("-32601").count(),
            3,
            "{}",
            said("asks")
        );
        assert!(said("again").contains("again is done"));
    } else {
        for id in ["asks", "again"] {
            assert!(said(id).contains(REFUSED), "{id}: {}", said(id));
        }
    }

    let log = std::fs::read_to_string(folder.path().join("log"))?;
    let events: Vec<Value> = log
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let starts = events
        .iter()
        .filter(|event| event["event"] == "start")
        .count();
    assert_eq!(starts, 1);
    let messages: Vec<&Value> = events.iter().map(|event| &event["message"]).collect();
    let methods = messages
        .iter()
        .filter_map(|message| message["method"].as_str());
    assert_eq!(methods.filter(|method| *method == "tools/call").count(), 2);
    for message in messages {
        // Nothing of the session, and no offer to it.
        let sent = message.to_string();
        for word in [
            "threadId",
            "sessionId",
            "turn-metadata",
            "traceparent",
            "sandbox",
            "codex/",
        ] {
            assert!(!sent.contains(word), "{word}: {sent}");
        }
        for offered in [
            "/params/capabilities",
            "/params/_meta/io.modelcontextprotocol~1clientCapabilities",
        ] {
            if let Some(offered) = message.pointer(offered) {
                assert_eq!(offered, &json!({}));
            }
        }
    }
    Ok(())
}
