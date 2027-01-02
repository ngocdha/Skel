//! Subprocess integration tests for the Claude Code session bridge (`session.rs`).
//!
//! Drives a scripted `claude` stand-in to verify stdio JSONL framing, tool-call routing,
//! wrong-argument self-correction retries, included-plan billing checks, and process respawn.

use super::*;
use crate::flow::blocks;
use crate::protocol::MODEL;
use crate::team::Team;
use pretty_assertions::assert_eq;
use serde_json::Value;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

static RUN: AtomicBool = AtomicBool::new(false);

struct Harness {
    dir: tempfile::TempDir,
    team: Team,
    step: usize,
    live: Option<Session>,
    text: String,
    thought: String,
    wary: bool,
}

impl Harness {
    fn new(case: &str) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            team: Team::fixture(case),
            step: 0,
            live: None,
            text: String::new(),
            thought: String::new(),
            wary: false,
        }
    }

    fn open(&mut self, request: &Request, stop: &AtomicBool) -> Result<()> {
        self.step += 1;
        let (mut cmd, policy, login) =
            self.team
                .session_command(self.dir.path(), Some("skel"), self.step, stop)?;
        // Keep parallel tests apart. This argument is the fixture's log folder.
        cmd = relocate(&cmd, self.dir.path());
        self.live = Some(Session::open(cmd, request, policy, login, self.wary, stop)?);
        Ok(())
    }

    fn ask(&mut self, messages: &Value) -> Result<Step> {
        self.ask_until(messages, &RUN)
    }

    fn ask_until(&mut self, messages: &Value, stop: &AtomicBool) -> Result<Step> {
        let request = request(messages);
        if !self.live.as_ref().is_some_and(|s| s.continues(&request)) {
            self.live = None;
            self.open(&request, stop)?;
        }
        let (text, thought) = (&mut self.text, &mut self.thought);
        text.clear();
        thought.clear();
        let live = self.live.as_mut().unwrap();
        let step = live.step(&request, stop, &check, &mut |piece| match piece {
            Piece::Text(part) => text.push_str(part),
            Piece::Thought(part) => thought.push_str(part),
        });
        if step.is_err() {
            self.live = None;
        }
        step
    }

    fn log(&self, name: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join(name))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|_| line.into()))
            .collect()
    }
}

fn relocate(cmd: &Command, logs: &Path) -> Command {
    let mut args: Vec<_> = cmd.get_args().map(ToOwned::to_owned).collect();
    let temp = std::env::temp_dir();
    let at = args.iter().position(|arg| arg == temp.as_os_str()).unwrap();
    args[at] = logs.into();
    let mut moved = Command::new(cmd.get_program());
    moved
        .args(args)
        .env_clear()
        .envs(cmd.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .current_dir(logs);
    moved
}

/// As Skel's own check: a patch has to parse.
fn check(name: &str, arguments: &Value) -> Result<(), String> {
    let patch = arguments["patch"].as_str().unwrap_or_default();
    if name == "apply_patch" && !patch.starts_with("*** Begin Patch") {
        return Err("invalid patch: the first line must be '*** Begin Patch'".into());
    }
    Ok(())
}

fn tools() -> Value {
    let tool = |name: &str, field: &str| {
        json!({"type": "function", "function": {"name": name, "description": name,
            "parameters": {"type": "object", "properties": {field: {"type": "string"}},
                "required": [field], "additionalProperties": false}}})
    };
    json!([
        tool("read", "path"),
        tool("exec_command", "cmd"),
        tool("apply_patch", "patch")
    ])
}

fn request(messages: &Value) -> Request {
    request_with(messages, tools())
}

fn request_with(messages: &Value, tools: Value) -> Request {
    let mut all = vec![json!({"role": "system", "content": "SKEL PROMPT"})];
    all.extend(messages.as_array().unwrap().iter().cloned());
    let input = json!({"transport": "t", "model": MODEL, "messages": all, "tools": tools});
    Request::parse(input.to_string().as_bytes()).unwrap()
}

fn user(text: &str) -> Value {
    json!({"role": "user", "content": text})
}

fn script(steps: Value) -> Value {
    user(&format!("SCRIPT:{steps}"))
}

fn tool(id: &str, content: &str) -> Value {
    json!({"role": "tool", "tool_call_id": id, "content": content})
}

fn assistant(text: Option<&str>, calls: &[(&str, &str, Value)]) -> Value {
    let calls: Vec<_> = calls
        .iter()
        .map(|(id, name, arguments)| {
            json!({"id": id, "type": "function", "function": {"name": name, "arguments": arguments.to_string()}})
        })
        .collect();
    json!({"role": "assistant", "content": text, "tool_calls": calls})
}

fn read_step() -> Value {
    json!({"calls": [["a", "read", {"path": "x"}]], "text": "Looking."})
}

fn read_reply() -> Value {
    assistant(Some("Looking."), &[("a", "read", json!({"path": "x"}))])
}

#[test]
fn one_process_serves_steps_and_turns() {
    let mut run = Harness::new("ok");
    let first = script(json!([read_step(), {"text": "Done."}]));
    let step = run.ask(&json!([first])).unwrap();
    assert_eq!(step.text, "Looking.");
    assert_eq!(run.text, "Looking.");
    assert_eq!(
        step.calls,
        [Call {
            id: "a".into(),
            name: "read".into(),
            arguments: json!({"path": "x"}),
        }]
    );
    assert_eq!(
        step.usage,
        json!({"input_tokens": 10, "output_tokens": 7, "cache_read_input_tokens": 5, "cache_creation_input_tokens": 2})
    );
    let mut history = vec![first, read_reply(), tool("a", "file text")];
    assert_eq!(run.ask(&json!(history)).unwrap().text, "Done.");
    history.extend([
        assistant(Some("Done."), &[]),
        script(json!([{"text": "Again."}])),
    ]);
    assert_eq!(run.ask(&json!(history)).unwrap().text, "Again.");

    assert_eq!(run.log("fixture-invocations"), ["skel"]);
    let requests = run.log("fixture-requests");
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0]["system"], json!(["SKEL PROMPT"]));
    assert_eq!(
        requests[1]["context"][2],
        json!({"result": "a", "text": "file text"})
    );
    assert!(!json!(requests).to_string().contains("PRIVATE-THOUGHT"));
}

#[test]
fn replies_reach_their_calls_in_any_order() {
    for parallel in [false, true] {
        let mut run = Harness::new("ok");
        let calls = json!([["a", "read", {"path": "x"}], ["b", "exec_command", {"cmd": "y"}], ["c", "read", {"path": "z"}]]);
        let first = script(json!([{"calls": calls, "parallel": parallel}, {"text": "Done."}]));
        let step = run.ask(&json!([first])).unwrap();
        assert_eq!(step.calls.len(), 3);
        let said = assistant(
            None,
            &[
                ("a", "read", json!({"path": "x"})),
                ("b", "exec_command", json!({"cmd": "y"})),
                ("c", "read", json!({"path": "z"})),
            ],
        );
        run.ask(&json!([
            first,
            said,
            tool("a", "A"),
            tool("b", "B"),
            tool("c", "C")
        ]))
        .unwrap();
        let requests = run.log("fixture-requests");
        let mut results: Vec<_> = requests[1]["context"].as_array().unwrap()[2..]
            .iter()
            .map(|r| {
                format!(
                    "{}{}",
                    r["result"].as_str().unwrap(),
                    r["text"].as_str().unwrap()
                )
            })
            .collect();
        results.sort();
        assert_eq!(results, ["aA", "bB", "cC"], "{parallel}");
    }
}

#[test]
fn a_message_sent_while_working_joins_the_next_request() {
    let mut run = Harness::new("ok");
    let first = script(json!([read_step(), {"text": "Done."}]));
    run.ask(&json!([first])).unwrap();
    // Claude Code acts on both of these unless told to take the text as written.
    let steer = user("SCRIPT:[{\"text\": \"Steered.\"}]\n/clear @secret.txt");
    let step = run
        .ask(&json!([first, read_reply(), tool("a", "A"), steer]))
        .unwrap();
    assert_eq!(step.text, "Steered.");
    assert_eq!(run.log("fixture-invocations").len(), 1);
    let requests = run.log("fixture-requests");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1]["context"][3]["user"][0], steer["content"]);
}

#[test]
fn a_changed_history_starts_over_with_the_new_one() {
    let first = script(json!([read_step(), {"text": "Done."}]));
    let last = script(json!([{"text": "New."}]));
    let good = [first.clone(), read_reply(), tool("a", "A")];
    let edited = assistant(Some("Other."), &[("a", "read", json!({"path": "x"}))]);
    let summary = user("Summary of earlier work");
    for (name, history) in [
        ("rollback", json!([last])),
        (
            "edited answer",
            json!([first, edited, tool("a", "A"), last]),
        ),
        ("compacted", json!([summary, last])),
        ("missing result", json!([good[0], good[1], last])),
        (
            "other result",
            json!([good[0], good[1], tool("b", "A"), last]),
        ),
    ] {
        let mut run = Harness::new("ok");
        run.ask(&json!([first])).unwrap();
        assert_eq!(run.ask(&history).unwrap().text, "New.", "{name}");
        assert_eq!(run.log("fixture-invocations").len(), 2, "{name}");
        let requests = run.log("fixture-requests");
        assert_eq!(requests[1]["process"], "2", "{name}");
        assert_eq!(requests[1]["system"], json!(["SKEL PROMPT"]), "{name}");
    }
    // The same history with other tools or instructions is a new conversation too.
    let mut run = Harness::new("ok");
    run.ask(&json!([first])).unwrap();
    let live = run.live.as_ref().unwrap();
    assert!(live.continues(&request(&json!(good))));
    assert!(!live.continues(&request_with(&json!(good), json!([]))));
    let mut other = request(&json!(good));
    other.system = "CHANGED".into();
    assert!(!live.continues(&other));
    let mut other = request(&json!(good));
    other.model = "claude-opus-5-6".into();
    assert!(!live.continues(&other));
}

#[test]
fn an_earlier_conversation_goes_in_as_data() {
    let mut run = Harness::new("ok");
    let ask = script(json!([{"text": "Resumed."}]));
    let history = json!([user("old task"), read_reply(), tool("a", "old \"result\""), assistant(Some("ok"), &[]),
        {"role": "system", "content": "NEW RULE"}, ask]);
    assert_eq!(run.ask(&history).unwrap().text, "Resumed.");
    let sent = &run.log("fixture-requests")[0]["context"][0]["user"];
    assert_eq!(sent.as_array().unwrap().len(), 3);
    let (_, past) = sent[0].as_str().unwrap().split_once('\n').unwrap();
    let past: Vec<Value> = serde_json::from_str(past).unwrap();
    assert_eq!(past.len(), 4);
    assert_eq!(past[2]["content"], "old \"result\"");
    assert_eq!(sent[1], "Instructions from Skel:\nNEW RULE");
    // Work that stopped after a result carries on from it.
    let stopped = request(&json!([user("t"), read_reply(), tool("a", "A")]));
    assert_eq!(
        blocks(&stopped.messages)[1]["text"],
        "Continue from the last result above."
    );
}

#[test]
fn thoughts_are_shown_apart_from_the_answer() {
    let mut run = Harness::new("ok");
    let first =
        script(json!([read_step(), {"text": "Done.", "thoughts": ["One.", null, "", "Two."]}]));
    let step = run.ask(&json!([first])).unwrap();
    // The fixture's own two blocks. No step holds a thought.
    assert_eq!(
        (run.thought.as_str(), step.text.as_str()),
        ("SHOWN-\n\nTHOUGHT", "Looking.")
    );
    let step = run
        .ask(&json!([first, read_reply(), tool("a", "A")]))
        .unwrap();
    // A hidden block and an empty one show nothing, and add no paragraph.
    assert_eq!(
        (run.thought.as_str(), step.text.as_str()),
        ("One.\n\nTwo.", "Done.")
    );
    assert!(!format!("{:?}", run.log("fixture-requests")).contains("THOUGHT"));
}

#[test]
fn another_effort_needs_another_process() {
    let with = |effort: Option<&str>, messages: &Value| {
        let mut all = vec![json!({"role": "system", "content": "SKEL PROMPT"})];
        all.extend(messages.as_array().unwrap().iter().cloned());
        let input = json!({"model": MODEL, "effort": effort, "messages": all, "tools": tools()});
        Request::parse(input.to_string().as_bytes())
    };
    let first = script(json!([read_step(), {"text": "Done."}]));
    let mut run = Harness::new("ok");
    let request = with(Some("high"), &json!([first])).unwrap();
    run.open(&request, &RUN).unwrap();
    let live = run.live.as_mut().unwrap();
    live.step(&request, &RUN, &check, &mut |_| {}).unwrap();
    let next = json!([first, read_reply(), tool("a", "A")]);
    assert!(live.continues(&with(Some("high"), &next).unwrap()));
    // None is the effort that Skel asks for unless told.
    assert!(!live.continues(&with(None, &next).unwrap()));
    assert!(!live.continues(&with(Some("medium"), &next).unwrap()));
    assert_eq!(run.log("fixture-requests")[0]["effort"], "high");
    for other in ["xhigh", "max", "none", ""] {
        let error = with(Some(other), &next).unwrap_err();
        assert_eq!(error.to_string(), "unexpected effort", "{other}");
    }
}

#[test]
fn a_request_without_tools_offers_none() {
    let mut run = Harness::new("ok");
    let request = request_with(&json!([script(json!([{"text": "Summary."}]))]), json!([]));
    run.open(&request, &RUN).unwrap();
    let live = run.live.as_mut().unwrap();
    let step = live.step(&request, &RUN, &check, &mut |_| {});
    assert_eq!(step.unwrap().text, "Summary.");
}

/// What must stop before Skel sends a prompt at all.
#[test]
fn nothing_is_sent_when_the_plan_might_not_pay() {
    for (case, message) in [
        ("credits_on", CREDITS),
        ("credits_can_pay", CREDITS),
        ("credits_odd", UNREAD),
        ("no_plan", PLAN),
        ("account_key", "unexpected key source"),
        ("provider", "unexpected key source"),
        ("version", "identity mismatch"),
        ("refused", "Claude Code refused a control request"),
        // These stop in the checks before the session starts.
        (
            "api_key",
            "expected first-party Claude login without key or extra usage",
        ),
        (
            "signed_out",
            "expected first-party Claude login without key or extra usage",
        ),
        (
            "expired",
            "expected first-party Claude login without key or extra usage",
        ),
        (
            "credits",
            "expected first-party Claude login without key or extra usage",
        ),
    ] {
        let mut run = Harness::new(case);
        let result = run.ask(&json!([script(json!([{"text": "Paid."}]))]));
        assert_eq!(result.unwrap_err().to_string(), message, "{case}");
        assert_eq!(run.log("fixture-requests"), Vec::<Value>::new(), "{case}");
    }
}

/// Claude Code often has no copy of the page. That says nothing about credits, and
/// every answer still tells what paid for it.
#[test]
fn a_missing_page_does_not_hold_a_prompt_back() {
    for case in ["usage_unavailable", "credits_unknown"] {
        let mut run = Harness::new(case);
        let first = script(json!([{"text": "One."}]));
        assert_eq!(run.ask(&json!([first])).unwrap().text, "One.", "{case}");
        let second = json!([
            first,
            assistant(Some("One."), &[]),
            script(json!([{"text": "Two."}]))
        ]);
        let step = run.ask(&second).unwrap();
        assert_eq!((step.text.as_str(), run.step), ("Two.", 1), "{case}");
    }
    let mut run = Harness::new("usage_unavailable");
    let mut step = read_step();
    step["fault"] = "overage_in_use".into();
    let error = run.ask(&json!([script(json!([step]))])).unwrap_err();
    assert_eq!(error.to_string(), BILLING);
}

/// After credits paid once, only a page that says they are off lets a prompt out.
#[test]
fn a_missing_page_holds_a_prompt_back_after_credits() {
    let ask = json!([script(json!([{"text": "Paid."}]))]);
    for case in ["usage_unavailable", "credits_unknown"] {
        let mut run = Harness::new(case);
        run.wary = true;
        assert_eq!(run.ask(&ask).unwrap_err().to_string(), UNREAD, "{case}");
        assert_eq!(run.log("fixture-requests"), Vec::<Value>::new(), "{case}");
    }
    let mut run = Harness::new("ok");
    run.wary = true;
    assert_eq!(run.ask(&ask).unwrap().text, "Paid.");
}

/// Any plan does, as long as its credits are off.
#[test]
fn a_personal_plan_is_taken_like_a_team_seat() {
    for case in ["personal", "other_plan"] {
        let mut run = Harness::new(case);
        let answer = run.ask(&json!([script(json!([{"text": "Included."}]))]));
        assert_eq!(answer.unwrap().text, "Included.", "{case}");
    }
}

#[test]
fn credits_turned_on_later_stop_the_next_prompt() {
    let mut run = Harness::new("credits_later");
    let first = script(json!([read_step(), {"text": "Done."}]));
    run.ask(&json!([first])).unwrap();
    let mut history = vec![first, read_reply(), tool("a", "A")];
    run.ask(&json!(history)).unwrap();
    history.extend([
        assistant(Some("Done."), &[]),
        script(json!([{"text": "Paid."}])),
    ]);
    let error = run.ask(&json!(history)).unwrap_err();
    assert_eq!(error.to_string(), CREDITS);
    assert_eq!(run.log("fixture-requests").len(), 2);
}

/// Claude Code must never get as far as a call that Skel would run.
#[test]
fn a_bad_first_answer_gives_no_step() {
    for (fault, message) in [
        ("overage", BILLING),
        ("overage_in_use", BILLING),
        ("overage_allowed", BILLING),
        ("overage_enabled", BILLING),
        ("credits_required", BILLING),
        ("warning_unknown", BILLING),
        ("quota", "the plan's limit is reached"),
        ("quota_credits", BILLING),
        ("rate_limit", BILLING),
        ("billing", BILLING),
        ("auth", "login rejected"),
        ("revoked", "login rejected"),
        ("overloaded", OVERLOADED),
        ("too_long", TOO_LONG),
        ("bad_request", "unexpected or unsuccessful answer"),
        ("changed_model", "identity mismatch"),
        ("child", "independent activity"),
        ("retry", "independent activity"),
        ("hook", "independent activity"),
        ("permission", "unexpected control request"),
        ("garbage", "bad event"),
        ("duplicate_field", "bad event"),
        ("oversized", "Claude Code stopped"),
        ("truncated", "Claude Code stopped"),
        ("server_tool", "unexpected content"),
        ("server_usage", "unexpected server tool usage"),
        ("max_tokens", "answer cut off or refused"),
        ("refusal", "answer cut off or refused"),
        ("pause_turn", "answer cut off or refused"),
        ("model_context_window_exceeded", "answer cut off or refused"),
        ("no_stop", "missing stop reason"),
    ] {
        let mut run = Harness::new("ok");
        let mut step = read_step();
        step["fault"] = fault.into();
        let error = run.ask(&json!([script(json!([step]))])).unwrap_err();
        assert_eq!(error.to_string(), message, "{fault}");
        assert!(!run.text.contains("THOUGHT"), "{fault}");
    }
    let mut run = Harness::new("ok");
    let mut step = read_step();
    step["fault"] = "warning".into();
    run.ask(&json!([script(json!([step]))])).unwrap();
}

#[test]
fn a_reached_limit_says_which_and_when_it_resets() {
    let mut run = Harness::new("ok");
    let mut step = read_step();
    step["fault"] = "quota".into();
    let error = run.ask(&json!([script(json!([step]))])).unwrap_err();
    let limit = Limit {
        window: Some("five_hour".into()),
        resets_at: Some(4_102_444_800),
    };
    assert_eq!(error.downcast_ref::<Limit>(), Some(&limit));
}

/// What Claude was told about a call, from what the fixture held at a request.
fn told<'a>(request: &'a Value, id: &str) -> &'a str {
    let results = request["context"].as_array().unwrap().iter();
    let mut results = results.filter(|part| part["result"] == id);
    let result = results.next().unwrap();
    assert_eq!(result["error"], true, "{id}");
    assert!(results.next().is_none(), "{id}");
    result["text"].as_str().unwrap()
}

#[test]
fn a_wrong_call_goes_back_to_claude_and_never_runs() {
    for (fault, reason) in [
        (
            "schema",
            "`extra` is not an argument. The tool takes `path`",
        ),
        ("duplicate_key", "an argument is given twice"),
        ("wrong_type", "`path` must be a string"),
    ] {
        let mut run = Harness::new("ok");
        let mut wrong = read_step();
        wrong["fault"] = fault.into();
        let again = json!({"calls": [["b", "read", {"path": "x"}]], "text": "Again."});
        let first = script(json!([wrong, again, {"text": "Done."}]));
        let step = run.ask(&json!([first])).unwrap();
        // Both answers were shown, so both are in the step. Only the second one's
        // call is.
        assert_eq!(step.text, "Looking.\n\nAgain.", "{fault}");
        assert_eq!(run.text, step.text, "{fault}");
        let ids: Vec<_> = step.calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!(ids, ["b"], "{fault}");
        let said = assistant(Some(&step.text), &[("b", "read", json!({"path": "x"}))]);
        // The process holds the wrong call and its error. Skel's history has
        // neither, and the conversation still goes on in the same process.
        let done = run.ask(&json!([first, said, tool("b", "B")])).unwrap();
        assert_eq!((done.text.as_str(), run.step), ("Done.", 1), "{fault}");
        let requests = run.log("fixture-requests");
        assert_eq!(requests.len(), 3, "{fault}");
        assert_eq!(
            told(&requests[1], "a"),
            format!("Skel did not run this call: {reason}. Send it again with correct arguments."),
        );
    }
}

#[test]
fn a_patch_that_the_host_refuses_goes_back_too() {
    let mut run = Harness::new("ok");
    let good = "*** Begin Patch\n*** Add File: a\n+b\n*** End Patch\n";
    let wrong = json!({"calls": [["p", "apply_patch", {"patch": "--- a\n+++ b\n"}]]});
    let again = json!({"calls": [["q", "apply_patch", {"patch": good}]]});
    let step = run.ask(&json!([script(json!([wrong, again]))])).unwrap();
    assert_eq!((step.text.as_str(), step.calls[0].id.as_str()), ("", "q"));
    assert_eq!(step.calls[0].arguments["patch"], good);
    let requests = run.log("fixture-requests");
    assert!(told(&requests[1], "p").contains("invalid patch: the first line must be"));
}

#[test]
fn one_wrong_call_keeps_the_others_of_its_answer_from_running() {
    for (fault, parallel, second) in [
        ("second_wrong", false, "`path` is missing"),
        ("second_wrong", true, "`path` is missing"),
        // Claude Code answers this one itself, once Skel has answered the first.
        (
            "second_unknown",
            false,
            "No such tool available: not_a_tool",
        ),
    ] {
        let mut run = Harness::new("ok");
        let calls = json!([["a", "read", {"path": "x"}], ["b", "read", {"path": "y"}]]);
        let wrong = json!({"calls": calls, "fault": fault, "parallel": parallel});
        let again = json!({"calls": [["c", "read", {"path": "x"}]], "text": "Again."});
        let step = run.ask(&json!([script(json!([wrong, again]))])).unwrap();
        let ids: Vec<_> = step.calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!((step.text.as_str(), ids), ("Again.", vec!["c"]), "{fault}");
        let requests = run.log("fixture-requests");
        assert_eq!(
            told(&requests[1], "a"),
            "Skel did not run this call, because another call in the same answer was wrong. Send it again.",
        );
        assert!(told(&requests[1], "b").contains(second), "{fault}");
    }
}

#[test]
fn a_step_sends_an_answer_back_twice_at_most() {
    let wrong = |id: &str| json!({"calls": [[id, "read", {"path": "x"}]], "fault": "schema"});
    let mut run = Harness::new("ok");
    let right = json!({"calls": [["c", "read", {"path": "x"}]]});
    let first = script(json!([wrong("a"), wrong("b"), right, wrong("d"), {"text": "Done."}]));
    let step = run.ask(&json!([first])).unwrap();
    assert_eq!(step.calls[0].id, "c");
    // The next step has its own two.
    let said = assistant(None, &[("c", "read", json!({"path": "x"}))]);
    let step = run.ask(&json!([first, said, tool("c", "C")])).unwrap();
    assert_eq!((step.text.as_str(), step.calls.len()), ("Done.", 0));

    let mut run = Harness::new("ok");
    let steps = json!([wrong("a"), wrong("b"), wrong("c"), {"text": "Never."}]);
    let error = run.ask(&json!([script(steps)])).unwrap_err();
    assert_eq!(error.to_string(), WRONG);
    assert_eq!(run.log("fixture-requests").len(), 3);

    // Nothing after the error is no answer, whatever was said before it.
    let mut run = Harness::new("ok");
    let mut first = read_step();
    first["fault"] = "schema".into();
    let error = run.ask(&json!([script(json!([first, {"text": " "}]))]));
    assert_eq!(error.unwrap_err().to_string(), "empty answer");
}

#[test]
fn a_wrong_answer_that_credits_paid_for_is_not_sent_back() {
    let mut run = Harness::new("ok");
    let mut wrong = read_step();
    wrong["fault"] = "wrong_overage".into();
    let error = run.ask(&json!([script(json!([wrong, {"text": "Never."}]))]));
    assert_eq!(error.unwrap_err().to_string(), BILLING);
    assert_eq!(run.log("fixture-requests").len(), 1);
}

/// Claude Code answers a call to a missing tool, or one whose arguments are not
/// JSON, and asks the model again without waiting for Skel.
#[test]
fn a_call_that_claude_code_answers_alone_ends_the_step() {
    for fault in ["unknown", "native", "bad_arguments"] {
        let mut run = Harness::new("ok");
        let mut step = read_step();
        step["fault"] = fault.into();
        let error = run.ask(&json!([script(json!([step, {"text": "Never."}]))]));
        assert_eq!(error.unwrap_err().to_string(), ALONE, "{fault}");
    }
}

#[test]
fn a_bad_later_answer_gives_no_step() {
    for (fault, message) in [
        ("duplicate_id", "repeated call"),
        ("overage", BILLING),
        ("overage_in_use", BILLING),
        ("lost_steer", "message left out of the model request"),
    ] {
        let mut run = Harness::new("ok");
        let mut one = read_step();
        one["calls"][0][0] = "1".into();
        let mut two = json!({"calls": [["2", "read", {"path": "y"}]], "fault": fault});
        if fault == "lost_steer" {
            one["fault"] = fault.into();
            two = json!({"text": "Done."});
        }
        let first = script(json!([one, two, {"text": "End."}]));
        run.ask(&json!([first])).unwrap();
        let said = assistant(Some("Looking."), &[("1", "read", json!({"path": "x"}))]);
        let mut history = vec![first, said, tool("1", "A")];
        if fault == "lost_steer" {
            history.push(script(json!([{"text": "Steered."}])));
        }
        // A change in what pays must stop the very step that it was reported for.
        let result = run.ask(&json!(history));
        assert_eq!(result.unwrap_err().to_string(), message, "{fault}");
    }
}

#[test]
fn a_new_process_must_find_the_same_account() {
    let mut run = Harness::new("managed_account");
    run.ask(&json!([script(json!([{"text": "One."}]))]))
        .unwrap();
    let error = run.ask(&json!([script(json!([{"text": "Two."}]))]));
    assert_eq!(error.unwrap_err().to_string(), "Team account changed");
    assert_eq!(run.log("fixture-requests").len(), 1);
}

#[test]
fn an_unexpected_session_is_refused() {
    for (case, message) in [
        ("extra_tool", "unexpected capabilities"),
        ("disconnected", "unexpected capabilities"),
        ("plugin", "plugin preflight mismatch"),
        ("init_key", "unexpected key source"),
        ("init_model", "identity mismatch"),
    ] {
        let error = Harness::new(case)
            .ask(&json!([script(json!([{"text": "Hi."}]))]))
            .unwrap_err();
        assert_eq!(error.to_string(), message, "{case}");
    }
    let mut managed = Harness::new("managed");
    let step = managed.ask(&json!([script(json!([{"text": "Hi."}]))]));
    assert_eq!(step.unwrap().text, "Hi.");
}

#[test]
fn a_final_answer_needs_its_result() {
    for (fault, message) in [
        ("result_error", "unexpected or unsuccessful answer"),
        ("second_answer", "unexpected or unsuccessful answer"),
        ("compact", "independent activity"),
        ("denied", "independent activity"),
    ] {
        let error = Harness::new("ok")
            .ask(&json!([script(json!([{"text": "Hi.", "fault": fault}]))]))
            .unwrap_err();
        assert_eq!(error.to_string(), message, "{fault}");
    }
    let empty = Harness::new("ok").ask(&json!([script(json!([{"text": " "}]))]));
    assert_eq!(empty.unwrap_err().to_string(), "empty answer");
}

#[test]
fn a_stop_ends_the_process_and_its_children() {
    let mut run = Harness::new("ok");
    let stop = Arc::new(AtomicBool::new(false));
    let marker = run.dir.path().join("fixture-child");
    let watcher = std::thread::spawn({
        let (stop, marker) = (Arc::clone(&stop), marker.clone());
        move || {
            while !std::fs::read_to_string(&marker).is_ok_and(|pid| !pid.is_empty()) {
                std::thread::sleep(Duration::from_millis(10));
            }
            stop.store(true, Ordering::SeqCst);
            Instant::now()
        }
    });
    let mut step = read_step();
    step["fault"] = "hang".into();
    let error = run
        .ask_until(&json!([script(json!([step]))]), &stop)
        .unwrap_err();
    assert_eq!(error.to_string(), "interrupted");
    assert!(watcher.join().unwrap().elapsed() < Duration::from_secs(3));
    let pid: i32 = std::fs::read_to_string(marker).unwrap().parse().unwrap();
    let gone = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_err()
    });
    assert!(gone, "a child outlived the session");
    // The next request starts over, and the history still counts.
    let after = run.ask(&json!([script(json!([{"text": "Back."}]))]));
    assert_eq!(after.unwrap().text, "Back.");
}

#[test]
fn a_large_result_arrives_whole() {
    let mut run = Harness::new("ok");
    let first = script(json!([read_step(), {"text": "Done."}]));
    run.ask(&json!([first])).unwrap();
    let large = "é\"\n".repeat(80_000);
    run.ask(&json!([first, read_reply(), tool("a", &large)]))
        .unwrap();
    assert_eq!(run.log("fixture-requests")[1]["context"][2]["text"], large);
}

/// Reads the installed CLI's version, login, plugins and usage page. No prompt,
/// so no model runs. `cargo test -p codex-claude-code real_seat -- --ignored`
#[test]
#[ignore = "needs the installed Claude Code and a Team login"]
fn the_real_seat_passes_every_check_before_a_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let request = request(&json!([user("never sent")]));
    let mut team = Team::new().unwrap();
    let (cmd, policy, login) = team
        .session_command(dir.path(), Some("skel"), 1, &RUN)
        .unwrap();
    let mut session = Session::open(cmd, &request, policy, login, false, &RUN).unwrap();
    session.flow.begin(&request).unwrap();
    session.write().unwrap();
    // Stop short of writing the prompt that a passed check makes ready.
    while !session.flow.answering() {
        let line = session.lines.recv_timeout(REPLY_LIMIT).unwrap();
        let event = unique_json(&line).unwrap();
        session.flow.receive(&event, &check, &mut |_| {}).unwrap();
    }
    let held = session.flow.take();
    assert_eq!(held.iter().filter(|line| line["type"] == "user").count(), 1);
}
