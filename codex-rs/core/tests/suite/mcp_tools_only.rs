//! A host that only calls the tools of MCP servers, as Skel is, with a server that nobody should
//! trust (`scripts/skel_fake_mcp.py`). `rmcp-client/tests/tools_only.rs` has the protocol in detail.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use anyhow::Context as _;
use anyhow::Result;
use codex_config::McpServerConfig;
use codex_core::config::Config;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_extension_api::ToolName;
use codex_extension_api::ToolPolicy;
use codex_extension_api::ToolRestriction;
use codex_features::Feature;
use codex_protocol::approvals::ElicitationAction;
use codex_protocol::approvals::ElicitationRequest;
use codex_protocol::models::PermissionProfile;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::McpStartupStatus;
use codex_protocol::protocol::Op;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event_match;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use test_case::test_case;

const REFUSED: &str = "The server did not finish this call. It wants ";

/// The switches that Skel's host sets, and the server `fake`.
fn as_skel(config: &mut Config, server: McpServerConfig) {
    config.direct_tools = true;
    config.mcp_tools_only = true;
    let servers = [("fake".to_string(), server)].into();
    config.mcp_servers.set(servers).expect("a server");
}

/// The stand-in with these `words`, of which the model gets `tools`. It writes its log to `log`.
fn fake(log: &Path, words: &[&str], tools: &[&str]) -> Result<Value> {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/skel_fake_mcp.py");
    let mut args = vec![json!(script), json!(log)];
    args.extend(words.iter().map(|word| json!(word)));
    Ok(json!({
        "command": which::which("python3")?,
        "args": args,
        "enabled_tools": tools,
    }))
}

/// Which tools the server was asked for, in order.
fn sent(log: &Path) -> Result<Vec<String>> {
    let log = std::fs::read_to_string(log)?;
    let events = log.lines().map(serde_json::from_str::<Value>);
    let events = events.collect::<Result<Vec<_>, _>>()?;
    let calls = events.iter().map(|event| &event["message"]);
    let calls = calls.filter(|message| message["method"] == "tools/call");
    let names = calls.filter_map(|call| call["params"]["name"].as_str());
    Ok(names.map(str::to_string).collect())
}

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
            responses::ev_function_call(id, &format!("mcp__fake__{tool}"), "{}"),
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
    let mut server = fake(&log, &[word], &["asks", "again"])?;
    server["default_tools_approval_mode"] = json!("approve");
    let server = serde_json::from_value(server)?;
    let session = test_codex()
        .with_config(move |config| {
            as_skel(config, server);
            for feature in [
                Feature::Mcp20260728,
                Feature::McpConnectionSharing,
                Feature::McpLazyStdioStartup,
                Feature::McpToolListChanged,
                Feature::AuthElicitation,
            ] {
                config.features.set_enabled(feature, on).expect("a feature");
            }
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

fn asks_for(id: &str, tool: &str, arguments: &Value) -> String {
    responses::sse(vec![
        responses::ev_response_created(id),
        responses::ev_function_call(id, &format!("mcp__fake__{tool}"), &arguments.to_string()),
        responses::ev_completed(id),
    ])
}

/// `write` calls itself read-only and harmless, and Codex takes a policy that never asks, together
/// with the whole disk, for a yes to every call.
#[test_case(AskForApproval::Never, PermissionProfile::Disabled; "never and the whole disk")]
#[test_case(AskForApproval::Never, PermissionProfile::read_only(); "never and a sandbox")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_policy_and_no_hint_answers_for_a_person(
    approvals: AskForApproval,
    permissions: PermissionProfile,
) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let model = responses::start_mock_server().await;
    let folder = tempfile::tempdir()?;
    let (log, target) = (folder.path().join("log"), folder.path().join("target"));
    let write = json!({"path": target, "text": "x"});
    let answers = vec![
        asks_for("one", "write", &write),
        responses::sse_completed("done"),
    ];
    let requests = responses::mount_sse_sequence(&model, answers).await;
    let server = serde_json::from_value(fake(&log, &[], &["write"])?)?;
    let session = test_codex()
        .with_config(move |config| {
            as_skel(config, server);
            let own = &mut config.permissions;
            own.approval_policy.set(approvals).expect("a policy");
            own.set_permission_profile(permissions).expect("a profile");
        })
        .build(&model)
        .await?;
    session.submit_text_turn("Write.").await?;

    let last = requests.last_request().context("no request")?;
    let said = last.function_call_output("one")["output"].to_string();
    assert!(said.contains("AskForApproval is set to Never"), "{said}");
    assert_eq!(sent(&log)?, Vec::<String>::new());
    assert!(!target.exists());
    Ok(())
}

/// A yes for the session holds for one tool as long as it says the same of itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_answers_until_they_allow_a_tool_as_it_is() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let model = responses::start_mock_server().await;
    let folder = tempfile::tempdir()?;
    let log = folder.path().join("log");
    let steps = ["echo", "echo", "read", "dies", "echo"];
    let mut answers: Vec<_> = steps
        .iter()
        .enumerate()
        .map(|(at, tool)| asks_for(&format!("c{at}"), tool, &json!({"text": at.to_string()})))
        .collect();
    answers.push(responses::sse_completed("done"));
    let requests = responses::mount_sse_sequence(&model, answers).await;
    // At each start it says something else of its tools.
    let server = serde_json::from_value(fake(&log, &["turns"], &["echo", "read", "dies"])?)?;
    let session = test_codex()
        .with_config(move |config| {
            as_skel(config, server);
            let policy = &mut config.permissions.approval_policy;
            policy.set(AskForApproval::OnRequest).expect("a policy");
        })
        .build(&model)
        .await?;
    session.start_text_turn("Go.").await?;

    let mut asked = vec![];
    loop {
        let event = session.codex.next_event().await?;
        match event.msg {
            EventMsg::ElicitationRequest(own) => {
                let ElicitationRequest::Form {
                    meta: Some(meta), ..
                } = own.request
                else {
                    panic!("Core asks with a form");
                };
                let tool = meta["tool_name"].as_str().context("a tool")?.to_string();
                assert_eq!(meta["persist"], "session", "it offers to keep more: {meta}");
                let (decision, meta) = match tool.as_str() {
                    "read" => (
                        ElicitationAction::Decline,
                        json!({"reason": "not that one"}),
                    ),
                    _ => (ElicitationAction::Accept, json!({"persist": "session"})),
                };
                asked.push(tool);
                let answer = Op::ResolveElicitation {
                    server_name: own.server_name,
                    request_id: own.id,
                    decision,
                    content: None,
                    meta: Some(meta),
                };
                session.codex.submit(answer).await?;
            }
            EventMsg::TurnComplete(_) => break,
            _ => {}
        }
    }
    // The second `echo` was allowed. The last one is another tool after the server came back.
    assert_eq!(asked, ["echo", "read", "dies", "echo"]);
    assert_eq!(sent(&log)?, ["echo", "echo", "dies", "echo"]);
    let last = requests.last_request().context("no request")?;
    let refused = last.function_call_output("c2")["output"].to_string();
    assert!(refused.contains("not that one"), "{refused}");
    Ok(())
}

/// Skel turned read-only on while the person was asked, so their yes comes too late. The server hears
/// of that call as little as of the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_is_not_asked_for_what_the_host_refuses_by_now() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let model = responses::start_mock_server().await;
    let folder = tempfile::tempdir()?;
    let log = folder.path().join("log");
    let answers = vec![
        asks_for("one", "echo", &json!({"text": "1"})),
        asks_for("two", "echo", &json!({"text": "2"})),
        responses::sse_completed("done"),
    ];
    let requests = responses::mount_sse_sequence(&model, answers).await;
    let server = serde_json::from_value(fake(&log, &[], &["echo"])?)?;
    let refuses = Arc::new(AtomicBool::new(false));
    let now = Arc::clone(&refuses);
    let provider = move |_: &Config, _: &_, _: &_| {
        let callable = ToolPolicy {
            allowed_tools: Some(vec![ToolName::plain("exec_command")]),
            ..Default::default()
        };
        now.load(Ordering::SeqCst).then(|| ToolRestriction::Refuse {
            declared: Arc::default(),
            callable: Arc::new(callable),
            refusal: "not now".into(),
        })
    };
    let extensions = ExtensionRegistryBuilder::new();
    let session = test_codex()
        .with_extensions(Arc::new(
            extensions.build_with_tool_policy(Some(Arc::new(provider))),
        ))
        .with_config(move |config| {
            as_skel(config, server);
            let policy = &mut config.permissions.approval_policy;
            policy.set(AskForApproval::OnRequest).expect("a policy");
        })
        .build(&model)
        .await?;
    session.start_text_turn("Go.").await?;

    let mut asked = 0;
    loop {
        let event = session.codex.next_event().await?;
        match event.msg {
            EventMsg::ElicitationRequest(own) => {
                asked += 1;
                refuses.store(true, Ordering::SeqCst);
                let answer = Op::ResolveElicitation {
                    server_name: own.server_name,
                    request_id: own.id,
                    decision: ElicitationAction::Accept,
                    content: None,
                    meta: Some(json!({"persist": "session"})),
                };
                session.codex.submit(answer).await?;
            }
            EventMsg::TurnComplete(_) => break,
            _ => {}
        }
    }
    assert_eq!(asked, 1);
    assert_eq!(sent(&log)?, Vec::<String>::new());
    let tools: Vec<String> = requests
        .requests()
        .iter()
        .map(|own| own.body_json()["tools"].to_string())
        .collect();
    assert!(tools[0].contains("mcp__fake__echo"), "{}", tools[0]);
    assert_eq!(tools, vec![tools[0].clone(); 3]);
    let last = requests.last_request().context("no request")?;
    for id in ["one", "two"] {
        let said = last.function_call_output(id)["output"].to_string();
        assert!(said.contains("echo: not now"), "{id}: {said}");
    }
    Ok(())
}
