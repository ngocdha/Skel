//! Unit tests for desktop session history turn markers and UTF-8-safe excerpt truncation (`window/past.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use serde_json::Value;
use serde_json::json;

use super::*;

fn event(payload: Value) -> RolloutItem {
    let line = json!({"timestamp": "2026-12-30T10:00:00.000Z", "ordinal": 1,
        "type": "event_msg", "payload": payload});
    codex_rollout::parse_rollout_line(&line.to_string())
        .unwrap()
        .item
}

fn begins(turn: &str, at: u64) -> RolloutItem {
    event(
        json!({"type": "task_started", "turn_id": turn, "started_at": at,
        "model_context_window": null}),
    )
}

fn item(turn: &str, item: &Value) -> RolloutItem {
    let thread = codex_core_api::ThreadId::new();
    event(json!({"type": "item_completed", "thread_id": thread, "turn_id": turn, "item": item}))
}

fn says(turn: &str, text: &str) -> RolloutItem {
    let content = json!([{"type": "text", "text": text, "text_elements": []}]);
    item(
        turn,
        &json!({"type": "UserMessage", "id": "u", "content": content}),
    )
}

fn patches(turn: &str, status: &str) -> RolloutItem {
    let changes = json!({"/w/a": {"type": "add", "content": "x\n"}});
    item(
        turn,
        &json!({"type": "FileChange", "id": "p", "status": status, "changes": changes}),
    )
}

#[test]
fn a_point_is_the_message_that_began_a_turn() {
    let items = [
        begins("one", 10),
        says("one", "first"),
        patches("one", "completed"),
        patches("one", "declined"),
        // It made room only, and nobody said anything.
        begins("room", 20),
        begins("two", 30),
        says("two", "second"),
        says("two", "and this"),
    ];
    let points = points_in(&items);
    let all: Vec<_> = points
        .iter()
        .map(|own| (own.turn.as_str(), own.said.as_str(), own.at, own.files))
        .collect();
    assert_eq!(
        all,
        [
            ("one", "first", Some(10), 1),
            ("two", "second", Some(30), 0)
        ]
    );
    let done = since_in(&items, "one").unwrap();
    assert_eq!((done.at, done.changes.len()), (Some(10), 1));
    assert!(since_in(&items, "two").unwrap().changes.is_empty());
    assert!(since_in(&items, "three").is_err());
}

#[test]
fn a_long_text_is_cut_between_letters() {
    assert_eq!(cut("abc", 3), "abc");
    assert_eq!(cut("aự🦀", 5), "aự …");
}
