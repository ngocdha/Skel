use super::*;
use pretty_assertions::assert_eq;

fn text(delta: &str) -> ResponseEvent {
    ResponseEvent::OutputTextDelta(delta.into())
}

fn thought(delta: &str, content_index: i64) -> ResponseEvent {
    ResponseEvent::ReasoningContentDelta {
        delta: delta.into(),
        content_index,
    }
}

fn summary(delta: &str, summary_index: i64) -> ResponseEvent {
    ResponseEvent::ReasoningSummaryDelta {
        delta: delta.into(),
        summary_index,
    }
}

fn input(delta: &str, item_id: &str, call_id: Option<&str>) -> ResponseEvent {
    ResponseEvent::ToolCallInputDelta {
        item_id: item_id.into(),
        call_id: call_id.map(str::to_owned),
        delta: delta.into(),
    }
}

fn created() -> ResponseEvent {
    ResponseEvent::Created { response_id: None }
}

/// What is held of `events`, as text that says the kind, the index or item, and the words.
fn held(events: impl IntoIterator<Item = ResponseEvent>) -> Vec<String> {
    let mut held = Held::default();
    for event in events {
        assert!(held.has_room(&event));
        held.push(event);
    }
    held.take().iter().map(shape).collect()
}

fn shape(event: &ResponseEvent) -> String {
    match event {
        ResponseEvent::OutputTextDelta(delta) => format!("text {delta}"),
        ResponseEvent::ReasoningContentDelta {
            delta,
            content_index,
        } => format!("thought {content_index} {delta}"),
        ResponseEvent::ReasoningSummaryDelta {
            delta,
            summary_index,
        } => format!("summary {summary_index} {delta}"),
        ResponseEvent::ToolCallInputDelta {
            item_id,
            call_id,
            delta,
        } => format!("input {item_id} {call_id:?} {delta}"),
        ResponseEvent::ReasoningSummaryPartAdded { summary_index } => {
            format!("part {summary_index}")
        }
        ResponseEvent::Created { .. } => "created".into(),
        other => format!("{other:?}"),
    }
}

#[test]
fn seventy_thousand_equal_deltas_hold_as_one_event_with_the_same_text() {
    let mut held = Held::default();
    for _ in 0..70_000 {
        assert!(held.has_room(&text("w ")));
        held.push(text("w "));
    }
    let events = held.take();
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], ResponseEvent::OutputTextDelta(all) if *all == "w ".repeat(70_000))
    );
}

#[test]
fn each_kind_of_delta_joins_its_own_kind() {
    assert_eq!(
        held([
            thought("a", 0),
            thought("b", 0),
            summary("c", 2),
            summary("d", 2),
            input("e", "item", Some("call")),
            input("f", "item", Some("call")),
        ]),
        [
            "thought 0 ab",
            "summary 2 cd",
            "input item Some(\"call\") ef"
        ]
    );
}

#[test]
fn text_then_thought_then_text_stays_three_in_order() {
    assert_eq!(
        held([text("a"), text("b"), thought("c", 0), text("d"), text("e")]),
        ["text ab", "thought 0 c", "text de"]
    );
}

#[test]
fn another_index_or_item_does_not_join() {
    assert_eq!(
        held([thought("a", 0), thought("b", 1)]),
        ["thought 0 a", "thought 1 b"]
    );
    assert_eq!(
        held([summary("a", 0), summary("b", 1)]),
        ["summary 0 a", "summary 1 b"]
    );
    // A summary and the thought itself are different text, even with one index.
    assert_eq!(
        held([summary("a", 0), thought("b", 0)]),
        ["summary 0 a", "thought 0 b"]
    );
    assert_eq!(
        held([
            input("a", "one", None),
            input("b", "two", None),
            input("c", "two", Some("call")),
        ]),
        [
            "input one None a",
            "input two None b",
            "input two Some(\"call\") c"
        ]
    );
}

#[test]
fn an_event_between_two_deltas_keeps_them_apart() {
    assert_eq!(
        held([
            summary("a", 0),
            ResponseEvent::ReasoningSummaryPartAdded { summary_index: 0 },
            summary("b", 0),
            text("c"),
            created(),
            text("d"),
        ]),
        [
            "summary 0 a",
            "part 0",
            "summary 0 b",
            "text c",
            "created",
            "text d"
        ]
    );
}

#[test]
fn join_gives_back_what_it_does_not_append() {
    let mut last = text("a");
    assert!(join(&mut last, text("b")).is_none());
    assert!(matches!(
        join(&mut last, created()),
        Some(ResponseEvent::Created { .. })
    ));
    assert!(matches!(&last, ResponseEvent::OutputTextDelta(joined) if joined == "ab"));
    let mut last = created();
    assert!(matches!(
        join(&mut last, text("c")),
        Some(ResponseEvent::OutputTextDelta(_))
    ));
}

#[test]
fn text_over_the_byte_limit_has_no_room() {
    let mut held = Held::with_limits(/*max_events*/ 10, /*max_text_bytes*/ 8);
    for delta in [text("abcd"), thought("ef", 0), input("gh", "item", None)] {
        assert!(held.has_room(&delta));
        held.push(delta);
    }
    // Every kind of delta counts, joined or not. What has no text still fits.
    assert!(!held.has_room(&text("i")));
    assert!(!held.has_room(&input("i", "item", None)));
    assert!(held.has_room(&text("")));
    assert!(held.has_room(&created()));
    // Taking what was held starts the count again.
    assert_eq!(held.take().len(), 3);
    assert!(held.has_room(&text("abcdefgh")));
    assert!(!held.has_room(&text("abcdefghi")));
}

#[test]
fn events_that_do_not_join_stop_at_the_count() {
    let mut held = Held::with_limits(/*max_events*/ 3, /*max_text_bytes*/ 1024);
    for event in [created(), text("a"), thought("b", 0)] {
        assert!(held.has_room(&event));
        held.push(event);
    }
    assert!(!held.has_room(&created()));
    assert!(!held.has_room(&text("c")));
    // One that joins the last event adds none.
    assert!(held.has_room(&thought("c", 0)));
    held.push(thought("c", 0));
    assert_eq!(held.take().len(), 3);
}

#[test]
fn the_count_of_events_that_do_not_join_is_what_it_was() {
    let mut held = Held::default();
    for _ in 0..65_535 {
        assert!(held.has_room(&created()));
        held.push(created());
    }
    assert!(!held.has_room(&created()));
}

#[test]
fn a_response_too_large_to_hold_is_incomplete_and_not_sent_again() {
    let error = codex_api::map_api_error(too_large());
    assert!(
        matches!(
            error.details(),
            CodexErrorDetails::ResponseIncomplete(incomplete)
                if incomplete.reason.contains("too large to hold")
                    && incomplete.reason.contains("64 MiB")
                    && incomplete.token_usage.is_none()
        ),
        "{error:?}"
    );
    assert!(crate::responses_retry::is_terminal_sampling_outcome(&error));
    // The error this replaces was a broken stream, which is requested again.
    let before = codex_api::map_api_error(ApiError::Stream("limit".into()));
    assert!(!crate::responses_retry::is_terminal_sampling_outcome(
        &before
    ));
}
