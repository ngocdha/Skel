use super::*;
use crate::error::ApiError;
use codex_protocol::error::ResponseIncompleteError;
use pretty_assertions::assert_eq;
use serde_json::json;

fn call(id: &str) -> Value {
    json!({"type": "response.output_item.done", "item": {
        "type": "function_call", "name": "read", "call_id": id, "arguments": "{}",
    }})
}

fn created() -> Value {
    json!({"type": "response.created", "response": {"id": "resp_1"}})
}

fn ended(kind: &str, extra: Value) -> Value {
    let mut response = json!({"id": "resp_1", "usage": {
        "input_tokens": 3, "output_tokens": 2, "total_tokens": 5,
    }});
    response
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    json!({"type": kind, "response": response})
}

/// Returns the number of items released and the outcome of the stream.
fn run(
    strict: bool,
    frames: &[String],
) -> (
    usize,
    Option<Result<ResponseEvent, ResponseIncompleteError>>,
) {
    let mut check = OutputCheck::new(strict);
    let mut items = 0;
    for frame in frames {
        let Ok(event) = serde_json::from_str(frame) else {
            check.undecodable(frame);
            continue;
        };
        match check.process(event) {
            Ok(Some(ResponseEvent::OutputItemDone(_))) => items += 1,
            Ok(Some(event @ ResponseEvent::Completed { .. })) => return (items, Some(Ok(event))),
            Ok(_) => {}
            Err(error) => match error.into_api_error() {
                ApiError::ResponseIncomplete(error) => return (items, Some(Err(*error))),
                error => panic!("unexpected error: {error}"),
            },
        }
    }
    (items, None)
}

fn frames(events: &[Value]) -> Vec<String> {
    events.iter().map(Value::to_string).collect()
}

#[test]
fn strict_output_rejects_unfinished_or_inconsistent_responses_and_keeps_usage() {
    let completed = || ended("response.completed", json!({"status": "completed"}));
    let with_item = |change: Value| {
        let mut event = call("a");
        event["item"]
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        event
    };
    let mut missing_id = call("a");
    missing_id["item"]
        .as_object_mut()
        .unwrap()
        .remove("call_id");
    let opened = json!({"type": "response.output_item.added", "item": call("b")["item"]});
    for (reason, events) in [
        (
            "interrupted",
            vec![
                call("a"),
                ended(
                    "response.incomplete",
                    json!({"incomplete_details": {"reason": "interrupted"}}),
                ),
            ],
        ),
        (
            "unfinished response",
            vec![
                call("a"),
                ended("response.completed", json!({"status": "incomplete"})),
            ],
        ),
        (
            "response ID changed",
            vec![
                call("a"),
                ended("response.completed", json!({"id": "other"})),
            ],
        ),
        (
            "unfinished tool call",
            vec![call("a"), opened.clone(), completed()],
        ),
        (
            "unfinished tool call",
            vec![opened.clone(), opened, call("b"), completed()],
        ),
        (
            "unfinished output item",
            vec![with_item(json!({"status": "incomplete"})), completed()],
        ),
        (
            "unfinished output item",
            vec![with_item(json!({"status": "in_progress"})), completed()],
        ),
        (
            "unreadable output item",
            vec![with_item(json!({"name": null})), completed()],
        ),
        (
            "unreadable output item",
            vec![missing_id.clone(), completed()],
        ),
        (
            "unreadable output item",
            vec![json!({"type": "response.output_item.done"}), completed()],
        ),
        (
            "unrecognized provider error",
            vec![
                json!({"type": "error", "error": {"code": "surprise"}}),
                completed(),
            ],
        ),
    ] {
        let mut events = events;
        events.insert(0, created());
        let (_, outcome) = run(true, &frames(&events));
        let error = outcome.expect("terminal event").expect_err(reason);
        assert_eq!(error.reason, reason);
        assert_eq!(error.token_usage.unwrap().total_tokens, 5, "{reason}");
    }
}

#[test]
fn strict_output_withholds_items_that_follow_a_fault() {
    let completed = ended("response.completed", json!({})).to_string();
    let broken = r#"{"type":"response.output_item.done","item":"#.to_owned();
    for (released, body) in [
        (0, [broken.clone(), call("a").to_string()]),
        (1, [call("a").to_string(), broken]),
    ] {
        let mut frames = vec![created().to_string()];
        frames.extend(body);
        frames.push(completed.clone());
        let (items, outcome) = run(true, &frames);
        assert_eq!(items, released);
        assert_eq!(
            outcome.unwrap().unwrap_err().reason,
            "unreadable stream event"
        );
    }
}

#[test]
fn strict_output_accepts_omitted_fields_continuations_and_unknown_metadata() {
    let opened = json!({"type": "response.output_item.added", "item": call("a")["item"]});
    for (created, end) in [
        (created(), json!({"status": "completed"})),
        (
            json!({"type": "response.created", "response": {}}),
            json!({}),
        ),
        (created(), json!({"status": null, "end_turn": false})),
    ] {
        let continues = end.get("end_turn").and_then(Value::as_bool);
        let events = [
            created,
            json!({"type": "vendor.notice", "delta": {"not": "text"}}),
            json!({"type": "response.output_text.delta", "delta": 7}),
            opened.clone(),
            call("a"),
            call("b"),
            ended("response.completed", end),
        ];
        let (items, outcome) = run(true, &frames(&events));
        assert_eq!(items, 2);
        assert!(matches!(
            outcome,
            Some(Ok(ResponseEvent::Completed { end_turn, .. })) if end_turn == continues
        ));
    }
}

#[test]
fn inherited_decoding_stays_lenient_without_the_check() {
    let events = [
        created(),
        json!({"type": "response.output_item.done", "item": {"type": "function_call"}}),
        call("a"),
        ended(
            "response.incomplete",
            json!({"incomplete_details": {"reason": "interrupted"}}),
        ),
    ];
    let (items, outcome) = run(false, &frames(&events));
    assert_eq!(items, 1);
    assert!(matches!(
        outcome,
        Some(Ok(ResponseEvent::Completed {
            end_turn: Some(false),
            ..
        }))
    ));
}

fn added(id: &str) -> Value {
    json!({"type": "response.output_item.added", "item": call(id)["item"]})
}

#[test]
fn strict_output_tracks_each_call_and_the_response_identity() {
    let completed = || ended("response.completed", json!({}));
    let custom_done = json!({"type": "response.output_item.done", "item": {
        "type": "custom_tool_call", "name": "apply_patch", "call_id": "a", "input": "x",
    }});
    let unsupported = |kind: &str| {
        json!({"type": "response.output_item.done", "item": {
            "type": kind, "call_id": "s", "id": "s", "status": "completed",
            "action": {"type": "exec", "command": ["ls"]},
        }})
    };
    let mut failed = call("a");
    failed["item"]["status"] = json!("failed");
    for (reason, events) in [
        // An unfinished call and one never announced cancel out in a count.
        (
            "unfinished tool call",
            vec![added("a"), added("b"), call("a"), call("c"), completed()],
        ),
        (
            "second response.created",
            vec![
                call("a"),
                json!({"type": "response.created", "response": {"id": "resp_2"}}),
                call("b"),
                ended("response.completed", json!({"id": "resp_2"})),
            ],
        ),
        (
            "duplicate tool call",
            vec![call("a"), call("a"), completed()],
        ),
        (
            "tool call changed type",
            vec![added("a"), custom_done.clone(), completed()],
        ),
        (
            "unsupported tool call",
            vec![unsupported("shell_call"), call("a"), completed()],
        ),
        (
            "unsupported tool call",
            vec![unsupported("local_shell_call"), call("a"), completed()],
        ),
        ("unfinished output item", vec![failed.clone(), completed()]),
        (
            "final output differs from the stream",
            vec![
                call("a"),
                call("b"),
                ended("response.completed", json!({"output": [call("a")["item"]]})),
            ],
        ),
        (
            "final output differs from the stream",
            vec![
                call("a"),
                ended(
                    "response.completed",
                    json!({"output": [call("a")["item"], call("a")["item"]]}),
                ),
            ],
        ),
        (
            "final output differs from the stream",
            vec![
                call("a"),
                ended(
                    "response.completed",
                    json!({"output": [custom_done["item"]]}),
                ),
            ],
        ),
        (
            "unsupported tool call",
            vec![
                call("a"),
                ended(
                    "response.completed",
                    json!({"output": [call("a")["item"], unsupported("local_shell_call")["item"]]}),
                ),
            ],
        ),
        (
            "unfinished output item",
            vec![
                call("a"),
                ended("response.completed", json!({"output": [failed["item"]]})),
            ],
        ),
    ] {
        let mut events = events;
        events.insert(0, created());
        let (_, outcome) = run(true, &frames(&events));
        let error = outcome.expect("terminal event").expect_err(reason);
        assert_eq!(error.reason, reason);
    }

    // A completion without its response object must not be skipped.
    let events = [
        created(),
        call("a"),
        json!({"type": "response.completed"}),
        call("b"),
        completed(),
    ];
    let (_, outcome) = run(true, &frames(&events));
    assert_eq!(
        outcome.unwrap().unwrap_err().reason,
        "completion without a response"
    );

    // A matching final output, or an empty one, still completes.
    for output in [json!([call("a")["item"], call("b")["item"]]), json!([])] {
        let events = [
            created(),
            added("a"),
            call("a"),
            call("b"),
            ended("response.completed", json!({"output": output})),
        ];
        let (items, outcome) = run(true, &frames(&events));
        assert_eq!(items, 2);
        assert!(matches!(outcome, Some(Ok(ResponseEvent::Completed { .. }))));
    }

    // A built-in call the stream accepts is accepted in the final output too.
    let search = json!({"type": "response.output_item.done", "item": {
        "type": "web_search_call", "id": "ws_1", "status": "completed",
    }});
    let events = [
        created(),
        call("a"),
        search.clone(),
        ended(
            "response.completed",
            json!({"output": [call("a")["item"], search["item"]]}),
        ),
    ];
    let (_, outcome) = run(true, &frames(&events));
    assert!(
        matches!(outcome, Some(Ok(ResponseEvent::Completed { .. }))),
        "{outcome:?}"
    );
}
