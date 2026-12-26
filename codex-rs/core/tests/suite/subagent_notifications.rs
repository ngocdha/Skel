use anyhow::Result;
use codex_config::ConfigLayerEntry;
use codex_config::ConfigLayerSource;
use codex_config::ConfigLayerStack;
use codex_core::AgentRuntimeOwnership;
use codex_core::AgentTurnAdmission;
use codex_core::InheritedSessionId;
use codex_core::RestrictRootCapabilities;
use codex_core::StartThreadOptions;
use codex_core::TurnInputRequest;
use codex_core::TurnStartOptions;
use codex_core::config::Config;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_extension_api::MessageLifecycleContributor;
use codex_extension_api::MessageLifecycleInput;
use codex_features::Feature;
use codex_history::RolloutItem;
use codex_protocol::AgentPath;
use codex_protocol::ThreadId;
use codex_protocol::items::SubAgentActivityItem;
use codex_protocol::items::TurnItem;
use codex_protocol::models::PermissionProfile;
use codex_protocol::protocol::AgentStatus;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::InterAgentCommunication;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::SKILLS_INSTRUCTIONS_OPEN_TAG;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentActivityKind;
use codex_protocol::protocol::SubAgentSource;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::protocol::ThreadSource;
use codex_protocol::user_input::UserInput;
use codex_skills_extension::SkillsExtensionConfig;
use core_test_support::ThreadIdle;
use core_test_support::hooks::trust_discovered_hooks;
use core_test_support::responses::assert_parent_turn;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::ev_function_call;
use core_test_support::responses::ev_response_created;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::mount_sse_once_match;
use core_test_support::responses::sse;
use core_test_support::responses::sse_response;
use core_test_support::responses::start_mock_server;
use core_test_support::responses::strip_metadata_from_json;
use core_test_support::responses::strip_response_item_ids_from_json;
use core_test_support::skip_if_no_network;
use core_test_support::test_codex::TestCodex;
use core_test_support::test_codex::local_requests;
use core_test_support::test_codex::test_codex;
use core_test_support::test_codex::turn_permission_fields;
use core_test_support::wait_for_event;
use core_test_support::wait_for_event_match;
use core_test_support::workers::add_worker;
use core_test_support::workers::send_task;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use test_case::test_case;
use tokio::time::Instant;
use tokio::time::sleep;
use tokio::time::timeout;
use wiremock::Mock;
use wiremock::matchers::method;
use wiremock::matchers::path;

#[path = "guardian_subagent_notification_tests.rs"]
mod guardian_subagent_notification_tests;

const TURN_1_PROMPT: &str = "start the work";
const TURN_2_NO_WAIT_PROMPT: &str = "follow up without wait";
const CHILD_PROMPT: &str = "child: do work";
const SUBAGENT_START_CONTEXT: &str = "subagent start context reaches child";
const SUBAGENT_STOP_CONTINUATION: &str = "continue only the child";
const INTERNAL_SUBAGENT_PROMPT: &str = "internal subagent: review";

fn body_contains(req: &wiremock::Request, text: &str) -> bool {
    decoded_body(req)
        .and_then(|body| String::from_utf8(body).ok())
        .is_some_and(|body| body.contains(text))
}

fn decoded_body(req: &wiremock::Request) -> Option<Vec<u8>> {
    let is_zstd = req
        .headers
        .get("content-encoding")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|entry| entry.trim().eq_ignore_ascii_case("zstd"))
        });
    if is_zstd {
        zstd::stream::decode_all(std::io::Cursor::new(&req.body)).ok()
    } else {
        Some(req.body.clone())
    }
}

fn write_home_skill(codex_home: &Path, dir: &str, name: &str, description: &str) -> Result<()> {
    let skill_dir = codex_home.join("skills").join(dir);
    fs::create_dir_all(&skill_dir)?;
    let contents = format!("---\nname: {name}\ndescription: {description}\n---\n\n# Body\n");
    fs::write(skill_dir.join("SKILL.md"), contents)?;
    Ok(())
}

fn write_subagent_lifecycle_hooks(
    home: &Path,
    stop_prompts: &[&str],
    subagent_stop_matcher: &str,
) -> Result<()> {
    let session_start_script_path = home.join("session_start_hook.py");
    let session_start_log_path = home.join("session_start_hook_log.jsonl");
    let session_start_script = format!(
        r#"import json
from pathlib import Path
import sys

log_path = Path(r"{session_start_log_path}")
payload = json.load(sys.stdin)
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(json.dumps(payload) + "\n")
"#,
        session_start_log_path = session_start_log_path.display(),
    );

    let start_script_path = home.join("subagent_start_hook.py");
    let start_log_path = home.join("subagent_start_hook_log.jsonl");
    let start_script = format!(
        r#"import json
from pathlib import Path
import sys

log_path = Path(r"{start_log_path}")
payload = json.load(sys.stdin)
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(json.dumps(payload) + "\n")
print(json.dumps({{"hookSpecificOutput": {{"hookEventName": "SubagentStart", "additionalContext": {SUBAGENT_START_CONTEXT:?}}}}}))
"#,
        start_log_path = start_log_path.display(),
    );

    let user_prompt_submit_script_path = home.join("user_prompt_submit_hook.py");
    let user_prompt_submit_log_path = home.join("user_prompt_submit_hook_log.jsonl");
    let user_prompt_submit_script = format!(
        r#"import json
from pathlib import Path
import sys

log_path = Path(r"{user_prompt_submit_log_path}")
payload = json.load(sys.stdin)
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(json.dumps(payload) + "\n")
"#,
        user_prompt_submit_log_path = user_prompt_submit_log_path.display(),
    );

    let subagent_stop_script_path = home.join("subagent_stop_hook.py");
    let subagent_stop_log_path = home.join("subagent_stop_hook_log.jsonl");
    let prompts_json = serde_json::to_string(stop_prompts)?;
    let subagent_stop_script = format!(
        r#"import json
from pathlib import Path
import sys

log_path = Path(r"{subagent_stop_log_path}")
block_prompts = {prompts_json}

payload = json.load(sys.stdin)
existing = []
if log_path.exists():
    existing = [line for line in log_path.read_text(encoding="utf-8").splitlines() if line.strip()]

with log_path.open("a", encoding="utf-8") as handle:
    handle.write(json.dumps(payload) + "\n")

invocation_index = len(existing)
if invocation_index < len(block_prompts):
    print(json.dumps({{"decision": "block", "reason": block_prompts[invocation_index]}}))
else:
    print(json.dumps({{"systemMessage": f"subagent stop pass {{invocation_index + 1}} complete"}}))
"#,
        subagent_stop_log_path = subagent_stop_log_path.display(),
        prompts_json = prompts_json,
    );

    let stop_script_path = home.join("stop_hook.py");
    let stop_log_path = home.join("stop_hook_log.jsonl");
    let stop_script = format!(
        r#"import json
from pathlib import Path
import sys

log_path = Path(r"{stop_log_path}")
payload = json.load(sys.stdin)
with log_path.open("a", encoding="utf-8") as handle:
    handle.write(json.dumps(payload) + "\n")
print(json.dumps({{"systemMessage": "root stop complete"}}))
"#,
        stop_log_path = stop_log_path.display(),
    );

    let hooks = serde_json::json!({
        "hooks": {
            "SessionStart": [{
                "matcher": "startup",
                "hooks": [{
                    "type": "command",
                    "command": format!("python3 {}", session_start_script_path.display()),
                }]
            }],
            "SubagentStart": [{
                "matcher": "worker|default",
                "hooks": [{
                    "type": "command",
                    "command": format!("python3 {}", start_script_path.display()),
                }]
            }],
            "UserPromptSubmit": [{
                "hooks": [{
                    "type": "command",
                    "command": format!("python3 {}", user_prompt_submit_script_path.display()),
                }]
            }],
            "SubagentStop": [{
                "matcher": subagent_stop_matcher,
                "hooks": [{
                    "type": "command",
                    "command": format!("python3 {}", subagent_stop_script_path.display()),
                }]
            }],
            "Stop": [{
                "hooks": [{
                    "type": "command",
                    "command": format!("python3 {}", stop_script_path.display()),
                }]
            }]
        }
    });

    fs::write(&session_start_script_path, session_start_script)?;
    fs::write(&start_script_path, start_script)?;
    fs::write(&user_prompt_submit_script_path, user_prompt_submit_script)?;
    fs::write(&subagent_stop_script_path, subagent_stop_script)?;
    fs::write(&stop_script_path, stop_script)?;
    fs::write(home.join("hooks.json"), hooks.to_string())?;
    Ok(())
}

fn read_hook_log(home: &Path, filename: &str) -> Result<Vec<serde_json::Value>> {
    let path = home.join(filename);
    if !path.exists() {
        return Ok(Vec::new());
    }
    fs::read_to_string(path)?
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(Into::into))
        .collect()
}

async fn wait_for_hook_log(
    home: &Path,
    filename: &str,
    expected_len: usize,
) -> Result<Vec<serde_json::Value>> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let inputs = read_hook_log(home, filename)?;
        if inputs.len() >= expected_len {
            return Ok(inputs);
        }
        if Instant::now() >= deadline {
            anyhow::bail!(
                "expected at least {expected_len} entries in {filename}, got {}",
                inputs.len()
            );
        }
        sleep(Duration::from_millis(10)).await;
    }
}

/// Starts a child of the test's root with the "worker" role.
async fn start_child(test: &TestCodex) -> Result<Arc<codex_core::CodexThread>> {
    test.codex.ensure_rollout_materialized().await;
    let mut options = test.start_thread_options().await;
    options.session_source = Some(SessionSource::SubAgent(SubAgentSource::ThreadSpawn {
        parent_thread_id: test.session_configured.thread_id,
        depth: 1,
        agent_path: None,
        agent_nickname: None,
        agent_role: Some("worker".to_owned()),
    }));
    Ok(test.thread_manager.start_thread(options).await?.thread)
}

async fn run_child_turn(child: &codex_core::CodexThread) -> Result<()> {
    child
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: CHILD_PROMPT.into(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(child, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagent_start_replaces_session_start_and_injects_context() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    mount_sse_once(&server, sse(vec![ev_completed("root")])).await;
    let child_request = mount_sse_once(&server, sse(vec![ev_completed("child")])).await;

    let test = test_codex()
        .with_pre_build_hook(|home| {
            write_subagent_lifecycle_hooks(home, /*stop_prompts*/ &[], "worker")
                .expect("failed to write subagent hook fixture");
        })
        .with_config(trust_discovered_hooks)
        // Command hooks run on the host and require a host-native working directory.
        .build(&server)
        .await?;

    test.submit_turn(TURN_1_PROMPT).await?;
    let child = start_child(&test).await?;
    run_child_turn(&child).await?;
    let request = child_request.single_request();
    assert!(request.body_contains_text(CHILD_PROMPT));
    assert!(request.body_contains_text(SUBAGENT_START_CONTEXT));

    let start_inputs = wait_for_hook_log(
        test.codex_home_path(),
        "subagent_start_hook_log.jsonl",
        /*expected_len*/ 1,
    )
    .await?;
    assert_eq!(start_inputs.len(), 1);
    assert_eq!(start_inputs[0]["agent_type"].as_str(), Some("worker"));
    let spawned_id = child.startup_metadata().thread_id.to_string();
    assert_eq!(
        start_inputs[0]["agent_id"].as_str(),
        Some(spawned_id.as_str())
    );

    let user_prompt_submit_inputs = wait_for_hook_log(
        test.codex_home_path(),
        "user_prompt_submit_hook_log.jsonl",
        /*expected_len*/ 2,
    )
    .await?;
    let parent_prompt_input = user_prompt_submit_inputs
        .iter()
        .find(|input| input["prompt"].as_str() == Some(TURN_1_PROMPT))
        .expect("parent prompt submit hook input should be logged");
    assert_eq!(parent_prompt_input.get("agent_id"), None);
    assert_eq!(parent_prompt_input.get("agent_type"), None);

    let child_prompt_input = user_prompt_submit_inputs
        .iter()
        .find(|input| input["prompt"].as_str() == Some(CHILD_PROMPT))
        .expect("child prompt submit hook input should be logged");
    assert_eq!(
        child_prompt_input["agent_id"].as_str(),
        Some(spawned_id.as_str())
    );
    assert_eq!(child_prompt_input["agent_type"].as_str(), Some("worker"));

    let session_start_inputs = wait_for_hook_log(
        test.codex_home_path(),
        "session_start_hook_log.jsonl",
        /*expected_len*/ 1,
    )
    .await?;
    assert_eq!(session_start_inputs.len(), 1);
    assert_eq!(session_start_inputs[0]["source"].as_str(), Some("startup"));
    assert_ne!(
        session_start_inputs[0]["session_id"].as_str(),
        Some(spawned_id.as_str())
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hosted_child_runs_subagent_start_and_stop_hooks() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let response = mount_sse_once(
        &server,
        sse(vec![
            ev_response_created("child"),
            ev_assistant_message("answer", "worker done"),
            ev_completed("child"),
        ]),
    )
    .await;
    let test = test_codex()
        .with_pre_build_hook(|home| {
            write_subagent_lifecycle_hooks(home, /*stop_prompts*/ &[], "default")
                .expect("write lifecycle hooks");
        })
        .with_config(trust_discovered_hooks)
        // Command hooks run on the host and require a host-native working directory.
        .build(&server)
        .await?;

    let session_id = test.session_configured.session_id;
    let mut options = test.start_thread_options().await;
    options.session_source = Some(SessionSource::Custom("host".into()));
    options.thread_source = Some(ThreadSource::Subagent);
    options
        .thread_extension_init
        .insert(AgentRuntimeOwnership::Host);
    options
        .thread_extension_init
        .insert(Arc::new(super::agent_control::HostRuntime) as Arc<dyn AgentTurnAdmission>);
    options
        .thread_extension_init
        .insert(RestrictRootCapabilities);
    options
        .thread_extension_init
        .insert(InheritedSessionId(session_id));
    let child = test.thread_manager.start_thread(options).await?;
    child
        .thread
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: CHILD_PROMPT.into(),
            text_elements: Vec::new(),
        }]))
        .await?;
    wait_for_event(&child.thread, |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    child.thread.shutdown_and_wait().await?;

    let home = test.codex_home_path();
    let start = read_hook_log(home, "subagent_start_hook_log.jsonl")?;
    let stop = read_hook_log(home, "subagent_stop_hook_log.jsonl")?;
    assert_eq!(
        (
            start.len(),
            stop.len(),
            read_hook_log(home, "session_start_hook_log.jsonl")?.len(),
            read_hook_log(home, "stop_hook_log.jsonl")?.len()
        ),
        (1, 1, 0, 0),
        "expected SubagentStart and SubagentStop only"
    );
    for input in [&start[0], &stop[0]] {
        assert_eq!(input["session_id"], session_id.to_string());
        assert_eq!(input["agent_id"], child.thread_id.to_string());
        assert_eq!(input["agent_type"], "default");
    }
    assert!(
        response
            .single_request()
            .body_contains_text(SUBAGENT_START_CONTEXT)
    );
    assert_eq!(stop[0]["last_assistant_message"], "worker done");
    assert_eq!(
        stop[0]["agent_transcript_path"],
        start[0]["transcript_path"]
    );
    assert_eq!(stop[0]["transcript_path"], Value::Null);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn subagent_stop_replaces_stop_and_skips_internal_subagents() -> Result<()> {
    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let first_child_request = mount_sse_once_match(
        &server,
        |req: &wiremock::Request| {
            body_contains(req, CHILD_PROMPT) && !body_contains(req, SUBAGENT_STOP_CONTINUATION)
        },
        sse(vec![
            ev_response_created("resp-child-1"),
            ev_assistant_message("msg-child-1", "child done first"),
            ev_completed("resp-child-1"),
        ]),
    )
    .await;
    let second_child_request = mount_sse_once_match(
        &server,
        |req: &wiremock::Request| body_contains(req, SUBAGENT_STOP_CONTINUATION),
        sse(vec![
            ev_response_created("resp-child-2"),
            ev_assistant_message("msg-child-2", "child done final"),
            ev_completed("resp-child-2"),
        ]),
    )
    .await;

    let internal_request = mount_sse_once_match(
        &server,
        |req: &wiremock::Request| body_contains(req, INTERNAL_SUBAGENT_PROMPT),
        sse(vec![
            ev_response_created("resp-internal-1"),
            ev_assistant_message("msg-internal-1", "internal subagent done"),
            ev_completed("resp-internal-1"),
        ]),
    )
    .await;

    let test = test_codex()
        .with_pre_build_hook(|home| {
            write_subagent_lifecycle_hooks(
                home,
                /*stop_prompts*/ &[SUBAGENT_STOP_CONTINUATION],
                "",
            )
            .expect("failed to write subagent hook fixture");
        })
        .with_config(trust_discovered_hooks)
        .build(&server)
        .await?;

    let child = start_child(&test).await?;
    run_child_turn(&child).await?;
    first_child_request.single_request();
    second_child_request.single_request();

    let subagent_stop_inputs = wait_for_hook_log(
        test.codex_home_path(),
        "subagent_stop_hook_log.jsonl",
        /*expected_len*/ 2,
    )
    .await?;
    assert_eq!(subagent_stop_inputs.len(), 2);
    assert_eq!(
        subagent_stop_inputs
            .iter()
            .map(|input| input["stop_hook_active"].as_bool())
            .collect::<Vec<_>>(),
        vec![Some(false), Some(true)]
    );
    assert_eq!(
        subagent_stop_inputs[0]["agent_type"].as_str(),
        Some("worker")
    );
    let parent_transcript_path = subagent_stop_inputs[0]["transcript_path"]
        .as_str()
        .expect("SubagentStop should include parent transcript_path");
    let agent_transcript_path = subagent_stop_inputs[0]["agent_transcript_path"]
        .as_str()
        .expect("SubagentStop should include agent_transcript_path");
    assert_ne!(parent_transcript_path, agent_transcript_path);
    assert_eq!(
        subagent_stop_inputs[1]["transcript_path"].as_str(),
        Some(parent_transcript_path)
    );
    assert_eq!(
        subagent_stop_inputs[1]["agent_transcript_path"].as_str(),
        Some(agent_transcript_path)
    );
    assert_eq!(
        subagent_stop_inputs[0]["last_assistant_message"].as_str(),
        Some("child done first")
    );

    let stop_inputs = read_hook_log(test.codex_home_path(), "stop_hook_log.jsonl")?;
    assert!(
        stop_inputs
            .iter()
            .all(|input| input["last_assistant_message"].as_str() != Some("child done first")),
        "child completion should not invoke the normal Stop hook"
    );
    let stop_input_count = stop_inputs.len();

    // This matcher would catch the old synthetic "review" SubagentStop target
    // because the SubagentStop hook above intentionally matches all agent types.
    let internal_thread = test
        .thread_manager
        .start_thread(StartThreadOptions {
            session_source: Some(SessionSource::SubAgent(SubAgentSource::Review)),
            environments: Some(Vec::new()),
            ..StartThreadOptions::new(test.config.clone())
        })
        .await?;

    let (sandbox_policy, permission_profile) =
        turn_permission_fields(PermissionProfile::Disabled, test.cwd_path());
    internal_thread
        .thread
        .start_or_steer_turn(
            TurnInputRequest::user_input(vec![UserInput::Text {
                text: INTERNAL_SUBAGENT_PROMPT.to_string(),
                text_elements: Vec::new(),
            }])
            .with_thread_settings(ThreadSettingsOverrides {
                environments: Some(local_requests(test.config.cwd.clone())),
                approval_policy: Some(AskForApproval::Never),
                sandbox_policy: Some(sandbox_policy),
                permission_profile,
                model: Some(internal_thread.session_configured.model.clone()),
                ..Default::default()
            }),
        )
        .await?;
    let turn_id = wait_for_event_match(internal_thread.thread.as_ref(), |event| match event {
        EventMsg::TurnStarted(event) => Some(event.turn_id.clone()),
        _ => None,
    })
    .await;
    wait_for_event_match(internal_thread.thread.as_ref(), |event| match event {
        EventMsg::TurnComplete(event) if event.turn_id == turn_id => Some(()),
        _ => None,
    })
    .await;
    internal_request.single_request();

    let subagent_stop_inputs_after_internal =
        read_hook_log(test.codex_home_path(), "subagent_stop_hook_log.jsonl")?;
    assert_eq!(subagent_stop_inputs_after_internal, subagent_stop_inputs);

    let stop_inputs_after_internal = read_hook_log(test.codex_home_path(), "stop_hook_log.jsonl")?;
    assert_eq!(stop_inputs_after_internal.len(), stop_input_count);

    Ok(())
}

fn is_completed_activity(item: &TurnItem) -> bool {
    matches!(
        item,
        TurnItem::SubAgentActivity(SubAgentActivityItem {
            kind: SubAgentActivityKind::Completed,
            ..
        })
    )
}

/// Runs a turn on the root. Returns its ID and the root's events up to its end.
async fn run_turn(test: &TestCodex, prompt: &str) -> Result<(String, Vec<EventMsg>)> {
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: prompt.to_owned(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let mut events = Vec::new();
    loop {
        let event = wait_for_event(&test.codex, |_| true).await;
        if let EventMsg::TurnComplete(completed) = &event {
            return Ok((completed.turn_id.clone(), events));
        }
        events.push(event);
    }
}

/// Records who published a message and who consumed it.
#[derive(Default)]
struct MessageObserver(Mutex<Vec<(&'static str, ThreadId)>>);

impl MessageLifecycleContributor for MessageObserver {
    fn on_publish(&self, input: &MessageLifecycleInput) {
        let mut seen = self.0.lock().expect("observed messages");
        seen.push(("published by", input.sender));
    }

    fn on_consumed(&self, _input: &MessageLifecycleInput, recipient: ThreadId) {
        let mut seen = self.0.lock().expect("observed messages");
        seen.push(("consumed by", recipient));
    }
}

#[derive(Clone, Copy)]
enum CompletionScenario {
    Completed,
    TerminalError,
}

#[test_case(
    CompletionScenario::Completed,
    ThreadHistoryMode::Paginated;
    "completed_paginated"
)]
#[test_case(
    CompletionScenario::Completed,
    ThreadHistoryMode::Legacy;
    "completed_legacy"
)]
#[test_case(
    CompletionScenario::TerminalError,
    ThreadHistoryMode::Paginated;
    "terminal_error"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plaintext_multi_agent_v2_completion_sends_agent_message(
    scenario: CompletionScenario,
    history_mode: ThreadHistoryMode,
) -> Result<()> {
    let server = start_mock_server().await;
    let child_events = match scenario {
        CompletionScenario::Completed => vec![
            ev_response_created("resp-child-1"),
            ev_assistant_message("msg-child-1", "child done"),
            ev_completed("resp-child-1"),
        ],
        CompletionScenario::TerminalError => vec![ev_response_created("resp-child-1")],
    };
    mount_sse_once_match(
        &server,
        |req: &wiremock::Request| body_contains(req, TURN_1_PROMPT),
        sse(vec![ev_completed("resp-parent-1")]),
    )
    .await;
    let child_request = mount_sse_once_match(
        &server,
        |req: &wiremock::Request| body_contains(req, CHILD_PROMPT),
        sse(child_events),
    )
    .await;
    let error = "stream disconnected before completion: stream closed before response.completed";
    let (payload, expected_text) = match scenario {
        CompletionScenario::Completed => ("child done".to_string(), "child done"),
        CompletionScenario::TerminalError => (
            format!(
                "Agent errored: {error}\n\nThis agent's turn failed. If you still need this agent, use the available collaboration tools to give it another task."
            ),
            error,
        ),
    };
    let notification = format!(
        "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/worker\nPayload:\n{payload}"
    );
    // Fresh turn input is sampled before queued mail is drained.
    mount_sse_once_match(
        &server,
        |req: &wiremock::Request| {
            body_contains(req, TURN_2_NO_WAIT_PROMPT)
                && !body_contains(req, "Message Type: FINAL_ANSWER")
        },
        sse(vec![ev_completed("resp-parent-2")]),
    )
    .await;
    let agent_request = mount_sse_once_match(
        &server,
        |req: &wiremock::Request| {
            body_contains(req, TURN_2_NO_WAIT_PROMPT)
                && body_contains(req, "Message Type: FINAL_ANSWER")
                && body_contains(req, expected_text)
        },
        sse(vec![
            ev_response_created("resp-parent-4"),
            ev_assistant_message("msg-parent-4", "done"),
            ev_completed("resp-parent-4"),
        ]),
    )
    .await;
    let observer = Arc::new(MessageObserver::default());
    let mut extensions = ExtensionRegistryBuilder::new();
    extensions.thread_lifecycle_contributor(Arc::new(ThreadIdle));
    extensions.message_lifecycle_contributor(observer.clone());
    let test = test_codex()
        .with_model("koffing")
        .with_extensions(Arc::new(extensions.build()))
        .with_config(|config| {
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("test config should allow feature update");
            config.model_provider.request_max_retries = Some(0);
            config.model_provider.stream_max_retries = Some(0);
            config.model_provider.supports_websockets = false;
        })
        .with_history_mode(history_mode)
        .build(&server)
        .await?;

    let (parent_turn_id, _) = run_turn(&test, TURN_1_PROMPT).await?;
    let worker = add_worker(&test, &test.codex, "worker").await?;
    let start = TurnStartOptions {
        parent_turn_id: Some(parent_turn_id.clone()),
        initiating_agent_path: Some(AgentPath::root()),
        ..Default::default()
    };
    send_task(&worker, CHILD_PROMPT, start).await?;
    wait_for_event(&worker, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    // The worker has reported to its parent once it is idle.
    ThreadIdle::wait(&worker).await;
    let (_, events) = run_turn(&test, TURN_2_NO_WAIT_PROMPT).await?;
    let started_activity = events.iter().find_map(|event| match event {
        EventMsg::ItemStarted(event) if is_completed_activity(&event.item) => Some(event),
        _ => None,
    });
    let completed_activity = events.iter().find_map(|event| match event {
        EventMsg::ItemCompleted(event) if is_completed_activity(&event.item) => Some(event),
        _ => None,
    });

    assert_eq!(
        *observer.0.lock().expect("observed messages"),
        [
            ("published by", worker.startup_metadata().thread_id),
            ("consumed by", test.session_configured.thread_id),
        ],
    );
    let request = agent_request.single_request();
    assert_eq!(
        strip_response_item_ids_from_json(strip_metadata_from_json(Value::Array(
            request.inputs_of_type("agent_message"),
        ))),
        Value::Array(vec![json!({
            "type": "agent_message",
            "author": "/root/worker",
            "recipient": "/root",
            "content": [{
                "type": "input_text",
                "text": notification,
            }],
        })])
    );

    if matches!(scenario, CompletionScenario::Completed) {
        let started = started_activity.expect("completed activity start event");
        let completed_event = completed_activity.expect("completed activity completion event");
        let child_thread_id = worker.startup_metadata().thread_id;
        let child_turn_id =
            child_request.single_request().body_json()["client_metadata"]["turn_id"]
                .as_str()
                .expect("child turn ID")
                .to_string();
        let TurnItem::SubAgentActivity(started_item) = &started.item else {
            panic!("expected started sub-agent activity");
        };
        let TurnItem::SubAgentActivity(completed_event_item) = &completed_event.item else {
            panic!("expected completed sub-agent activity");
        };
        assert_eq!(
            (
                started.thread_id,
                &started.turn_id,
                started_item,
                Some(started.started_at_ms),
            ),
            (
                completed_event.thread_id,
                &completed_event.turn_id,
                completed_event_item,
                completed_event.started_at_ms,
            )
        );
        assert_eq!(started.turn_id, parent_turn_id);

        test.codex.ensure_rollout_materialized().await;
        test.codex.flush_rollout().await?;
        let rollout = codex_rollout::RolloutRecorder::get_rollout_history(
            &test.codex.rollout_path().expect("parent rollout path"),
        )
        .await?;
        assert!(
            !rollout.get_rollout_items().iter().any(|item| matches!(
                item,
                RolloutItem::EventMsg { event: EventMsg::SubAgentActivity(activity), .. }
                    if activity.kind == SubAgentActivityKind::Completed
            )),
            "legacy completed activity should not be persisted without its parent turn ID"
        );
        let completed = rollout
            .get_rollout_items()
            .iter()
            .find_map(|item| match item {
                RolloutItem::EventMsg {
                    event: EventMsg::ItemCompleted(completed),
                    ..
                } if matches!(
                    &completed.item,
                    TurnItem::SubAgentActivity(SubAgentActivityItem {
                        kind: SubAgentActivityKind::Completed,
                        ..
                    })
                ) =>
                {
                    Some(completed)
                }
                _ => None,
            })
            .expect("persisted completed sub-agent activity");

        assert_eq!(completed.turn_id, parent_turn_id);
        let TurnItem::SubAgentActivity(completed_item) = &completed.item else {
            panic!("expected completed sub-agent activity");
        };
        assert_eq!(
            completed_item,
            &SubAgentActivityItem {
                model: None,
                reasoning_effort: None,
                id: format!("subagent-completed-{child_turn_id}"),
                kind: SubAgentActivityKind::Completed,
                agent_thread_id: child_thread_id,
                agent_path: AgentPath::root().join("worker").expect("worker path"),
            }
        );
    } else {
        assert!(started_activity.is_none());
        assert!(completed_activity.is_none());
    }

    Ok(())
}

#[test_case(false; "live")]
#[test_case(true; "reloaded_sleep")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_agent_v2_peer_followup_completion_notifies_initiating_turn(
    reload_sleeping_worker: bool,
) -> Result<()> {
    const READ_RESULT_PROMPT: &str = "read the completion-routing worker result";
    const REQUESTER_TASK: &str = "ask the sibling worker to do more";
    const WORKER_FOLLOWUP_TASK: &str = "finish the peer-requested worker task";

    let server = start_mock_server().await;
    let mut builder = test_codex()
        .with_model("gpt-5.6-sol")
        .with_config(|config| {
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("test config should allow feature update");
            config.model_provider.request_max_retries = Some(0);
            config.model_provider.stream_max_retries = Some(0);
            config.model_provider.supports_websockets = false;
        });
    let test = builder.build_with_auto_env(&server).await?;
    let root_thread_id = test.session_configured.thread_id;
    let mut worker_thread = add_worker(&test, &test.codex, "worker").await?;
    let worker_thread_id = worker_thread.startup_metadata().thread_id;
    let requester_thread = add_worker(&test, &test.codex, "requester").await?;
    let requester_thread_id = requester_thread.startup_metadata().thread_id;
    mount_sse_once(&server, sse(vec![ev_completed("resp-routing-requester")])).await;
    send_task(
        &requester_thread,
        REQUESTER_TASK,
        TurnStartOptions::default(),
    )
    .await?;
    let requester_turn_id = wait_for_event_match(requester_thread.as_ref(), |event| match event {
        EventMsg::TurnComplete(completed) => Some(completed.turn_id.clone()),
        _ => None,
    })
    .await;

    // The requester hands the work to its sibling from the turn above.
    let requester_path = AgentPath::root().join("requester").expect("requester path");
    let worker_followup_request = mount_sse_once(
        &server,
        sse(vec![
            ev_assistant_message("msg-routing-worker-followup", "peer follow-up finished"),
            ev_completed("resp-routing-worker-followup"),
        ]),
    )
    .await;
    worker_thread
        .submit(Op::InterAgentCommunication {
            communication: InterAgentCommunication::new(
                requester_path.clone(),
                AgentPath::root().join("worker").expect("worker path"),
                Vec::new(),
                WORKER_FOLLOWUP_TASK.to_string(),
                /*trigger_turn*/ true,
            ),
            start_options: TurnStartOptions {
                turn_trigger: Some("composer".to_string()),
                parent_turn_id: Some(requester_turn_id.clone()),
                initiating_agent_path: Some(requester_path),
                ..Default::default()
            },
        })
        .await?;
    wait_for_event(worker_thread.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;

    let worker_followup = worker_followup_request.single_request();
    assert!(worker_followup.body_contains_text(WORKER_FOLLOWUP_TASK));
    let body = worker_followup.body_json();
    assert_eq!(
        body["client_metadata"]["thread_id"],
        json!(worker_thread_id)
    );
    let metadata: Value = serde_json::from_str(
        body["client_metadata"]["x-codex-turn-metadata"]
            .as_str()
            .expect("worker turn metadata"),
    )?;
    assert_eq!(metadata["turn_trigger"], "composer");
    let mut worker_followup_turn_id = body["client_metadata"]["turn_id"]
        .as_str()
        .expect("worker follow-up turn ID")
        .to_string();
    if reload_sleeping_worker {
        worker_thread.shutdown_and_wait().await?;
        test.thread_manager.remove_thread(&worker_thread_id).await;
        test.thread_manager
            .ensure_multi_agent_v2_child_loaded(worker_thread_id)
            .await?;
        worker_thread = test.thread_manager.get_thread(worker_thread_id).await?;
        // Simulate the extension restoring durable sleep; Core owns the
        // queue-only wake and completion routing exercised below.
        worker_thread
            .thread_extension_data()
            .insert(codex_extension_items::sleep::SleepItem {
                id: "peer-worker-sleep".to_string(),
                duration_ms: 60_000,
            });
        let wake_request = mount_sse_once_match(
            &server,
            |request: &wiremock::Request| body_contains(request, "wake sleeping peer work"),
            sse(vec![
                ev_response_created("resp-peer-worker-wake"),
                ev_assistant_message("msg-peer-worker-wake", "peer follow-up finished"),
                ev_completed("resp-peer-worker-wake"),
            ]),
        )
        .await;
        worker_thread
            .submit(Op::InterAgentCommunication {
                communication: InterAgentCommunication::new(
                    AgentPath::root(),
                    AgentPath::try_from("/root/worker").expect("worker path"),
                    Vec::new(),
                    "wake sleeping peer work".to_string(),
                    /*trigger_turn*/ false,
                ),
                start_options: TurnStartOptions::default(),
            })
            .await?;
        worker_followup_turn_id =
            wait_for_event_match(worker_thread.as_ref(), |event| match event {
                EventMsg::TurnComplete(completed) => Some(completed.turn_id.clone()),
                _ => None,
            })
            .await;
        let request = wake_request.single_request();
        assert_parent_turn(&request.body_json(), Some(&requester_turn_id))?;
    }
    let completed = timeout(
        Duration::from_secs(5),
        wait_for_event_match(requester_thread.as_ref(), |event| match event {
            EventMsg::ItemCompleted(completed)
                if matches!(
                    &completed.item,
                    TurnItem::SubAgentActivity(activity)
                        if activity.kind == SubAgentActivityKind::Completed
                            && activity.agent_thread_id == worker_thread_id
                            && activity.id == format!("subagent-completed-{worker_followup_turn_id}")
                ) =>
            {
                Some(completed.clone())
            }
            _ => None,
        }),
    )
    .await?;
    let TurnItem::SubAgentActivity(completed_item) = completed.item else {
        unreachable!("completion event should contain sub-agent activity");
    };
    assert_eq!(
        (completed.thread_id, completed.turn_id, completed_item),
        (
            requester_thread_id,
            requester_turn_id,
            SubAgentActivityItem {
                model: None,
                reasoning_effort: None,
                id: format!("subagent-completed-{worker_followup_turn_id}"),
                kind: SubAgentActivityKind::Completed,
                agent_thread_id: worker_thread_id,
                agent_path: AgentPath::root().join("worker").expect("worker path"),
            },
        )
    );

    // Fresh turn input is sampled before queued mail is drained. Let that first
    // request complete successfully so the next request can include the result.
    mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            body_contains(request, READ_RESULT_PROMPT)
                && !body_contains(request, "peer follow-up finished")
        },
        sse(vec![ev_completed("resp-routing-root-before-mail")]),
    )
    .await;
    let root_result_request = mount_sse_once_match(
        &server,
        |request: &wiremock::Request| {
            body_contains(request, READ_RESULT_PROMPT)
                && body_contains(request, "Sender: /root/worker")
                && body_contains(request, "peer follow-up finished")
        },
        sse(vec![
            ev_response_created("resp-routing-root-result"),
            ev_assistant_message("msg-routing-root-result", "result received"),
            ev_completed("resp-routing-root-result"),
        ]),
    )
    .await;
    test.submit_turn(READ_RESULT_PROMPT).await?;
    let root_request = root_result_request.single_request();
    assert_eq!(
        root_request.body_json()["client_metadata"]["thread_id"],
        json!(root_thread_id)
    );
    assert!(root_request.body_contains_text(READ_RESULT_PROMPT));
    assert!(
        root_request
            .inputs_of_type("agent_message")
            .iter()
            .any(|item| {
                item["author"] == "/root/worker"
                    && item["recipient"] == "/root"
                    && item.to_string().contains("peer follow-up finished")
            })
    );

    Ok(())
}

#[test_case(true; "enabled")]
#[test_case(false; "disabled")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skill_instructions_in_root_and_worker(include_instructions: bool) -> Result<()> {
    skip_if_no_network!(Ok(()));

    let mut extensions = ExtensionRegistryBuilder::new();
    codex_skills_extension::install(&mut extensions, |config: &Config| SkillsExtensionConfig {
        include_instructions: config.include_skill_instructions,
        catalog_layout: config.skill_catalog_layout,
        catalog_deltas_enabled: config.features.enabled(Feature::SkillCatalogDeltas),
        omit_descriptions: false,
        max_context_tokens: config.skill_max_context_tokens,
        bundled_skills_enabled: false,
        cloud_skill_enabled: false,
    });
    let mut builder = test_codex()
        .with_extensions(Arc::new(extensions.build()))
        .with_pre_build_hook(|home| {
            write_home_skill(home, "demo", "demo-skill", "demo skill").expect("write home skill");
        })
        .with_config(move |config| {
            config
                .features
                .enable(Feature::MultiAgentV2)
                .expect("enable workers");
            config.include_skill_instructions = include_instructions;
            // Discover only the fixture's skill, independently of the user's ~/.agents/skills.
            config.config_layer_stack = ConfigLayerStack::new(
                vec![ConfigLayerEntry::new(
                    ConfigLayerSource::System {
                        file: config.codex_home.join("config.toml"),
                    },
                    toml::Table::new().into(),
                )],
                Default::default(),
                Default::default(),
            )
            .expect("valid test config layer");
        });
    let server = start_mock_server().await;
    let test = builder.build_with_auto_env(&server).await?;
    let root_request = mount_sse_once(&server, sse(vec![ev_completed("root")])).await;
    let worker_request = mount_sse_once(&server, sse(vec![ev_completed("worker")])).await;
    test.submit_turn(TURN_1_PROMPT).await?;
    let worker = add_worker(&test, &test.codex, "worker").await?;
    send_task(&worker, CHILD_PROMPT, TurnStartOptions::default()).await?;
    wait_for_event(&worker, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    for request in [
        root_request.single_request(),
        worker_request.single_request(),
    ] {
        if include_instructions {
            assert!(request.message_input_texts("developer").iter().any(|text| {
                text.contains(SKILLS_INSTRUCTIONS_OPEN_TAG)
                    && text.contains("- demo-skill: demo skill")
            }));
        } else {
            assert!(!request.body_contains_text(SKILLS_INSTRUCTIONS_OPEN_TAG));
            assert!(!request.body_contains_text("demo-skill"));
        }
    }

    Ok(())
}
