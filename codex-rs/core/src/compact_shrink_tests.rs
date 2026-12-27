use super::*;
use codex_history::ToolJournalScan;
use pretty_assertions::assert_eq;
use serde_json::json;

fn item(value: serde_json::Value) -> ResponseItem {
    serde_json::from_value(value).expect("valid response item")
}

fn user(text: &str) -> ResponseItemEnvelope {
    ResponseItemEnvelope::new(item(json!({
        "type": "message",
        "role": "user",
        "content": [{"type": "input_text", "text": text}],
    })))
}

fn assistant(text: &str) -> ResponseItemEnvelope {
    ResponseItemEnvelope::new(item(json!({
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text}],
    })))
}

fn call(id: &str) -> ResponseItem {
    item(json!({
        "type": "function_call",
        "call_id": id,
        "name": "exec_command",
        "arguments": format!(r#"{{"cmd":"echo {id}"}}"#),
    }))
}

fn result(id: &str, text: &str) -> ResponseItem {
    item(json!({"type": "function_call_output", "call_id": id, "output": text}))
}

/// One journaled step of one call and its result, as the turn loop records it.
fn step(step: &str, id: &str, text: &str) -> [ResponseItemEnvelope; 2] {
    journaled(step, call(id), id, text)
}

fn journaled(step: &str, intent: ResponseItem, id: &str, text: &str) -> [ResponseItemEnvelope; 2] {
    let output = result(id, text);
    let entry = ToolJournalEntry::group("turn", step, [&intent].into_iter())
        .expect("journal group")
        .remove(0);
    let outcome = entry.clone().into_outcome(&output).expect("paired result");
    let mut intent = ResponseItemEnvelope::new(intent);
    intent.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry));
    let mut output = ResponseItemEnvelope::new(output);
    output.metadata.get_or_insert_default().tool_journal = Some(Box::new(outcome));
    [intent, output]
}

fn result_text(envelope: &ResponseItemEnvelope) -> String {
    match &envelope.item {
        ResponseItem::FunctionCallOutput { output, .. } => match &output.body {
            FunctionCallOutputBody::Text(text) => text.clone(),
            FunctionCallOutputBody::ContentItems(_) => panic!("expected text"),
        },
        other => panic!("expected a result, got {other:?}"),
    }
}

fn base() -> BaseInstructions {
    BaseInstructions {
        text: String::new(),
        provenance: None,
    }
}

fn estimate(items: &[ResponseItemEnvelope]) -> i64 {
    estimate_view(items, &base(), &FileAudioDurations::default())
}

fn history(big: &str) -> Vec<ResponseItemEnvelope> {
    let mut items = vec![user("Fix the counter.")];
    items.extend(step("1", "a", big));
    items.push(assistant("Checking more."));
    items.extend(step("2", "b", big));
    items.extend(step("3", "c", "small"));
    items.extend(step("4", "d", big));
    items
}

/// Limits for one cut. The stop is out of reach unless a test sets it.
fn limits(mark: i64, group_floor: i64) -> ShrinkLimits {
    ShrinkLimits {
        mark,
        stop: i64::MAX,
        group_floor,
    }
}

#[test]
fn limits_are_half_and_nine_tenths_of_the_trigger() {
    assert_eq!(
        ShrinkLimits::new(244_800),
        Some(ShrinkLimits {
            mark: 122_400,
            stop: 220_320,
            group_floor: 30_600,
        })
    );
    assert_eq!(ShrinkLimits::new(0), None);
}

#[test]
fn limits_shrink_when_the_server_counts_more_tokens_than_the_estimate() {
    let limits = |reported, estimate| ShrinkLimits::for_request(30_000, reported, estimate);
    // Four bytes a token, as the estimate assumes, or fewer tokens than that.
    assert_eq!(limits(20_000, 20_000), ShrinkLimits::new(30_000));
    assert_eq!(limits(10_000, 20_000), ShrinkLimits::new(30_000));
    // Two bytes a token: the server is at the trigger when the estimate is at half.
    assert_eq!(limits(30_000, 15_000), ShrinkLimits::new(15_000));
    // No text goes below a byte a token.
    assert_eq!(limits(30_000, 10), ShrinkLimits::new(7_500));
    assert_eq!(limits(30_000, 0), ShrinkLimits::new(30_000));
    assert_eq!(ShrinkLimits::for_request(0, 30_000, 10), None);
    // After a summary only the stop goes back to the trigger's own.
    let scaled = limits(30_000, 15_000).unwrap();
    assert_eq!(
        scaled.with_stop_of(30_000),
        ShrinkLimits {
            stop: 27_000,
            ..scaled
        }
    );
}

#[test]
fn a_masked_note_does_not_ask_for_the_call_again() {
    let note = masked_note(449);
    assert!(note.starts_with("[Result masked to free context: 449 bytes."));
    assert!(note.contains("Already ran"));
    assert!(!note.to_lowercase().contains("run the call again"));
}

#[test]
fn masking_starts_with_the_oldest_result_and_stops_under_the_mark() {
    let big = "line of output\n".repeat(400);
    let original = history(&big);
    let mut items = original.clone();
    let before = estimate(&items);
    // Room for everything but one large result.
    let mark = before - 1000;

    assert_eq!(
        mask_older_results(
            &mut items,
            mark,
            /*also_kept*/ &[],
            &base(),
            &FileAudioDurations::default()
        ),
        1
    );
    assert!(estimate(&items) <= mark);
    assert_eq!(result_text(&items[2]), masked_note(big.len()));
    assert_eq!(result_text(&items[5]), big);
    // The newest group is never masked; it is cut instead.
    assert_eq!(result_text(&items[9]), big);
    // Calls, IDs and journal tags stay, so the view resumes.
    assert_eq!(
        ToolJournalScan::check_replacement(&original, &items),
        Ok(())
    );
}

#[test]
fn masking_skips_the_newest_group_small_and_retained_results() {
    let big = "x".repeat(8000);
    let mut items = history(&big);
    items[5]
        .metadata
        .get_or_insert_default()
        .retain_across_windows = Some(true);

    assert_eq!(
        mask_older_results(
            &mut items,
            0,
            /*also_kept*/ &[],
            &base(),
            &FileAudioDurations::default()
        ),
        1
    );
    assert_eq!(result_text(&items[2]), masked_note(8000));
    assert_eq!(result_text(&items[5]), big);
    assert_eq!(result_text(&items[7]), "small");
    assert_eq!(result_text(&items[9]), big);
}

#[test]
fn a_masked_view_drops_stale_meters_after_the_unchanged_prefix() {
    let line = "context: 9,000 of 10,000 tokens (90%). Past 85%: call checkpoint.";
    let big = "line of output\n".repeat(400);
    let metered = format!("{big}{line}");
    let small = format!("ok\n{line}");
    let mut original = vec![user("Fix the counter.")];
    // Too small to mask, and ahead of the first masked result.
    original.extend(step("1", "a", &small));
    original.extend(step("2", "b", &metered));
    original.extend(step("3", "c", &metered));
    original.extend(step("4", "d", &small));
    original.extend(step("5", "e", line));
    let mut view = original.clone();
    let mark = estimate(&view) - 1000;
    assert_eq!(
        mask_older_results(
            &mut view,
            mark,
            /*also_kept*/ &[],
            &base(),
            &FileAudioDurations::default()
        ),
        1
    );
    strip_meters_after_masking(&mut view, &original, /*trigger*/ 10_000);

    assert_eq!(view[..4], original[..4]);
    assert_eq!(result_text(&view[4]), masked_note(metered.len()));
    assert_eq!(result_text(&view[6]), big.trim_end());
    assert_eq!(result_text(&view[8]), "ok");
    assert_eq!(result_text(&view[10]), "");
    assert_eq!(ToolJournalScan::check_replacement(&original, &view), Ok(()));

    // With nothing masked, only the group that the cut is about to change.
    let mut view = original.clone();
    strip_meters_after_masking(&mut view, &original, /*trigger*/ 10_000);
    assert_eq!(view[..10], original[..10]);
    assert_eq!(result_text(&view[10]), "");
}

/// A second pass starts with the oldest results again, which are notes by then.
#[test]
fn later_passes_leave_notes_and_accepted_checkpoints_alone() {
    let mask = |items: &mut [ResponseItemEnvelope]| {
        mask_older_results(
            items,
            /*mark*/ 0,
            /*also_kept*/ &[],
            &base(),
            &FileAudioDurations::default(),
        )
    };
    let accepted = "checkpoint accepted: your summary in this call replaces the earlier \
                    conversation; continue from its next step. context: 9,000 of 100,000 \
                    tokens (9%)";
    let checkpoint = {
        let mut call = call("k");
        if let ResponseItem::FunctionCall {
            name, arguments, ..
        } = &mut call
        {
            *name = "checkpoint".to_string();
            *arguments = r#"{"summary":"s"}"#.to_string();
        }
        journaled("2", call, "k", accepted)
    };
    // The note as a session saved before this rule holds it, for a result whose
    // size takes seven digits. Its own size would make a shorter note.
    let saved = "[Result masked to free context: 1234567 bytes. Already ran: reread if needed, \
                 never redo a change.]";
    // A file that starts like either is an ordinary result.
    let quoted = format!("{saved}\n{}", "x".repeat(8000));
    let printed = format!("{accepted}\n{}", "x".repeat(8000));
    let big = "x".repeat(8000);
    let mut items = vec![user("Fix the counter.")];
    items.extend(step("1", "a", saved));
    items.extend(checkpoint);
    items.extend(step("3", "c", &quoted));
    items.extend(step("4", "d", &printed));
    items.extend(step("5", "e", &big));
    let original = items.clone();

    assert_eq!(mask(&mut items), 2);
    let first = items.clone();
    assert_eq!(items[..5], original[..5]);
    assert_eq!(result_text(&items[6]), masked_note(quoted.len()));
    assert_eq!(result_text(&items[8]), masked_note(printed.len()));
    // The accepted call still counts as a step that did something.
    assert!(!crate::checkpoint::step_did_nothing(&items, &[3, 4]));

    // Nothing is left to mask until there are new steps.
    assert_eq!(mask(&mut items), 0);
    assert_eq!(items, first);
    items.extend(step("6", "f", "small"));
    assert_eq!(mask(&mut items), 1);
    assert_eq!(items[..9], first[..9]);
    assert_eq!(result_text(&items[10]), masked_note(big.len()));
    assert_eq!(
        ToolJournalScan::check_replacement(&original, &items[..11]),
        Ok(())
    );
}

/// Without a journal the trailing results can hold a note from an earlier pass.
/// The cut has nothing to gain from it.
#[test]
fn cutting_leaves_a_masked_note_whole() {
    let mut items = vec![
        user("Fix the counter."),
        ResponseItemEnvelope::new(call("a")),
        ResponseItemEnvelope::new(result("a", &masked_note(8000))),
        ResponseItemEnvelope::new(call("b")),
        ResponseItemEnvelope::new(result("b", &"y".repeat(8000))),
    ];
    assert_eq!(newest_group_results(&items), [2, 4]);
    assert!(cut_newest_group(&mut items, 1_000_000, limits(0, 0)));
    assert_eq!(result_text(&items[2]), masked_note(8000));
    assert!(result_text(&items[4]).len() < 200);
}

/// The work before a step that did nothing is an extra. A masked view keeps it
/// whole when masking the rest is enough, and otherwise does what it would do
/// without it, down to the last byte.
#[test]
fn a_masked_view_keeps_the_work_only_under_the_mark() {
    let big = "x".repeat(8000);
    let mut items = history(&big);
    items.extend(step("5", "e", "checkpoint must wait"));
    items[11].metadata.get_or_insert_default().not_run = true;
    let view = |mark: i64, extras: bool| {
        let limits = ShrinkLimits {
            stop: mark * 9 / 5,
            ..limits(mark, 0)
        };
        masked_view(
            &items,
            limits,
            /*must_free*/ true,
            /*stale_meter*/ None,
            extras,
            &base(),
            &FileAudioDurations::default(),
        )
    };
    let kept = view(2_500, true).unwrap();
    assert_eq!((kept.masked, kept.cut), (2, false));
    assert_eq!(result_text(&kept.items[9]), big);
    assert_eq!(
        ToolJournalScan::check_replacement(&items, &kept.items),
        Ok(())
    );
    // One result has to go: the mark is under the size of the work alone.
    let plain = view(1_500, false).unwrap();
    assert_eq!((plain.masked, plain.cut), (3, false));
    assert_eq!(result_text(&plain.items[9]), masked_note(8000));
    assert_eq!(view(1_500, true).unwrap().items, plain.items);
    // Without extras the oldest results go first all the same.
    assert_eq!(view(2_500, false).unwrap().items, kept.items);
}

#[test]
fn unjournaled_history_protects_its_trailing_results() {
    let big = "y".repeat(8000);
    let mut items = vec![
        user("Task"),
        ResponseItemEnvelope::new(call("a")),
        ResponseItemEnvelope::new(result("a", &big)),
        assistant("Next."),
        ResponseItemEnvelope::new(call("b")),
        ResponseItemEnvelope::new(result("b", &big)),
    ];

    assert_eq!(
        mask_older_results(
            &mut items,
            0,
            /*also_kept*/ &[],
            &base(),
            &FileAudioDurations::default()
        ),
        1
    );
    assert_eq!(result_text(&items[2]), masked_note(8000));
    assert_eq!(result_text(&items[5]), big);
}

#[test]
fn cutting_keeps_head_and_tail_of_the_newest_group() {
    let big: String = (1..=2000).map(|n| format!("line {n}\n")).collect();
    let original = history(&big);
    let mut items = original.clone();
    let before = estimate(&items);

    assert!(!cut_newest_group(&mut items, 1000, limits(1000, 0)));
    assert!(cut_newest_group(&mut items, 3000, limits(1000, 0)));
    let cut = result_text(&items[9]);
    assert!(cut.starts_with("line 1\n"), "{cut}");
    assert!(cut.ends_with("line 2000\n"), "{cut}");
    assert!(cut.contains("omitted"), "{cut}");
    assert!(estimate(&items) <= before - 1900, "{}", estimate(&items));
    // Older results are not the cut's concern.
    assert_eq!(result_text(&items[2]), big);
    assert_eq!(
        ToolJournalScan::check_replacement(&original, &items),
        Ok(())
    );
}

#[test]
fn cutting_stops_at_the_floor() {
    let big: String = (1..=2000).map(|n| format!("line {n}\n")).collect();
    let mut items = history(&big);
    let whole = i64::try_from(big.len().div_ceil(4)).unwrap();

    // A floor at or above the group's size leaves it whole.
    assert!(!cut_newest_group(&mut items, 1_000_000, limits(0, whole)));
    assert_eq!(result_text(&items[9]), big);

    // An excess larger than the group cuts it only down to the floor.
    assert!(cut_newest_group(&mut items, 1_000_000, limits(0, 500)));
    let cut = result_text(&items[9]);
    assert!(cut.len() <= 2000, "{}", cut.len());
    assert!(cut.len() >= 1900, "{}", cut.len());
    assert!(cut.starts_with("line 1\n"), "{cut}");
}

#[test]
fn the_stop_overrides_the_floor() {
    let big: String = (1..=2000).map(|n| format!("line {n}\n")).collect();
    let mut items = history(&big);
    // The floor would keep the whole group, which leaves the view 1,000
    // tokens over the stop. The cut takes those 1,000 tokens anyway.
    let whole = i64::try_from(big.len()).unwrap();
    let limits = ShrinkLimits {
        mark: 0,
        stop: 50_000,
        group_floor: whole,
    };

    assert!(cut_newest_group(&mut items, 51_000, limits));
    let cut = result_text(&items[9]);
    assert!(cut.len() <= big.len() - 4000, "{}", cut.len());
    assert!(cut.len() >= big.len() - 4200, "{}", cut.len());
}

#[test]
fn the_largest_results_shrink_first() {
    let failing = "FAILED test_counter: expected 2, got 1\n";
    let log: String = (1..=2000).map(|n| format!("log line {n}\n")).collect();
    let mut items = vec![
        user("Task"),
        ResponseItemEnvelope::new(call("test")),
        ResponseItemEnvelope::new(call("log")),
        ResponseItemEnvelope::new(result("test", failing)),
        ResponseItemEnvelope::new(result("log", &log)),
    ];

    // Cut the group to a quarter of its size.
    let excess = i64::try_from(log.len() * 3 / 16).unwrap();
    assert!(cut_newest_group(&mut items, excess, limits(0, 0)));
    assert_eq!(result_text(&items[3]), failing);
    let cut = result_text(&items[4]);
    assert!(cut.len() <= log.len() / 4 + 100, "{}", cut.len());
    assert!(cut.starts_with("log line 1\n"), "{cut}");
    assert!(cut.ends_with("log line 2000\n"), "{cut}");
}

#[test]
fn cutting_content_parts_leaves_media_alone() {
    let text = "z\n".repeat(4000);
    let mut items = vec![
        user("Task"),
        ResponseItemEnvelope::new(call("a")),
        ResponseItemEnvelope::new(item(json!({
            "type": "function_call_output",
            "call_id": "a",
            "output": [
                {"type": "input_text", "text": text},
                {"type": "encrypted_content", "encrypted_content": "opaque"},
            ],
        }))),
    ];

    assert!(cut_newest_group(&mut items, 1000, limits(0, 0)));
    let ResponseItem::FunctionCallOutput { output, .. } = &items[2].item else {
        panic!("expected a result");
    };
    let FunctionCallOutputBody::ContentItems(parts) = &output.body else {
        panic!("expected content parts");
    };
    let FunctionCallOutputContentItem::InputText { text: cut } = &parts[0] else {
        panic!("expected text first");
    };
    assert!(cut.len() <= text.len() - 3500, "{}", cut.len());
    assert_eq!(
        parts[1],
        FunctionCallOutputContentItem::EncryptedContent {
            encrypted_content: "opaque".to_string(),
        }
    );
}

#[test]
fn estimate_counts_base_instructions_unless_recorded() {
    let items = vec![user("Task")];
    let instructions = BaseInstructions {
        text: "i".repeat(400),
        provenance: None,
    };
    assert_eq!(
        estimate_view(&items, &instructions, &FileAudioDurations::default()),
        estimate(&items) + 100
    );
}

#[test]
fn only_summary_failures_mask() {
    for details in [
        CodexErrorDetails::ContextWindowExceeded,
        CodexErrorDetails::InvalidRequest("no summary".to_string()),
        CodexErrorDetails::Stream("closed".to_string()),
    ] {
        assert!(summary_failure_masks(&CodexErr::new(details)));
    }
    for details in [
        CodexErrorDetails::TurnAborted,
        CodexErrorDetails::Interrupted,
        CodexErrorDetails::QuotaExceeded,
        CodexErrorDetails::SessionBudgetExceeded,
    ] {
        assert!(!summary_failure_masks(&CodexErr::new(details)));
    }
}
