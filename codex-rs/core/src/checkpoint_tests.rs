use super::*;
use codex_history::ToolJournalEntry;
use codex_utils_output_truncation::TruncationPolicy;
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

fn checkpoint_call() -> ResponseItem {
    item(json!({
        "type": "function_call",
        "call_id": "c",
        "name": "checkpoint",
        "arguments": r#"{"summary":"s"}"#,
    }))
}

fn result(text: &str) -> ResponseItem {
    item(json!({"type": "function_call_output", "call_id": "c", "output": text}))
}

/// The call as the journal records it, and a result tagged as its outcome.
fn journaled(step: &str, text: &str) -> (ResponseItemEnvelope, ResponseItemEnvelope) {
    let intent = checkpoint_call();
    let output = result(text);
    let entry = ToolJournalEntry::group("turn", step, [&intent].into_iter())
        .expect("journal group")
        .remove(0);
    let outcome = entry.clone().into_outcome(&output).expect("paired result");
    let mut intent = ResponseItemEnvelope::new(intent);
    intent.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry));
    let mut output = ResponseItemEnvelope::new(output);
    output.metadata.get_or_insert_default().tool_journal = Some(Box::new(outcome));
    (intent, output)
}

fn record(history: &mut ContextManager, items: impl IntoIterator<Item = ResponseItemEnvelope>) {
    let mut items: Vec<_> = items.into_iter().collect();
    history.record_annotated_items(&mut items, TruncationPolicy::Tokens(10_000));
}

fn text_of(item: &ResponseItem) -> String {
    match item {
        ResponseItem::FunctionCallOutput { output, .. } => {
            output.body.to_text().expect("text result")
        }
        other => panic!("expected a result, got {other:?}"),
    }
}

#[test]
fn the_reading_states_tokens_in_use_against_the_trigger() {
    assert_eq!(
        meter_line(41_200, 244_800, None),
        "context: 41,200 of 244,800 tokens (17%)"
    );
    assert_eq!(
        meter_line(9_800, 244_800, None),
        "context: 9,800 of 244,800 tokens (4%)"
    );
    assert_eq!(meter_line(0, 999, None), "context: 0 of 999 tokens (0%)");
    assert_eq!(
        meter_line(1_234_567, 1_000_000, None),
        "context: 1,234,567 of 1,000,000 tokens (123%)"
    );
    // Never a count of what is left.
    assert!(!meter_line(100, 200, None).contains("remaining"));
}

#[test]
fn the_cue_starts_at_its_mark_and_names_the_tool() {
    assert_eq!(
        meter_line_with_cue(20_000, 24_000, None),
        meter_line(20_000, 24_000, None)
    );
    assert_eq!(
        meter_line_with_cue(20_400, 24_000, None),
        "context: 20,400 of 24,000 tokens (85%). Past 85%: call checkpoint."
    );
    assert_eq!(
        meter_line_with_cue(24_700, 24_000, None),
        "context: 24,700 of 24,000 tokens (103%). Past 85%: call checkpoint."
    );
    // It asks for a tool call and never for an end.
    assert!(!meter_line_with_cue(24_700, 24_000, None).contains("stop"));
}

#[test]
fn the_reading_ends_with_its_step_number_ahead_of_the_cue() {
    assert_eq!(
        meter_line(41_200, 244_800, Some(12)),
        "context: 41,200 of 244,800 tokens (17%), step 12"
    );
    assert_eq!(
        meter_line_with_cue(20_400, 24_000, Some(12)),
        "context: 20,400 of 24,000 tokens (85%), step 12. Past 85%: call checkpoint."
    );
    // The reading counts the number it carries, like the rest of its line.
    let audio = FileAudioDurations::default();
    for rest in [0, 9_990, 20_390] {
        let (used, metered) = settle(rest, &audio, |used| {
            with_trailing_line(
                result("ok"),
                &meter_line_with_cue(used, 24_000, Some(1_000)),
            )
        });
        assert_eq!(
            used,
            rest + estimate_item_token_count_with_audio(&metered, &audio),
            "rest {rest}"
        );
        assert!(
            text_of(&metered).ends_with(&meter_line_with_cue(used, 24_000, Some(1_000))),
            "rest {rest}"
        );
    }
}

#[test]
fn a_reading_that_crosses_the_mark_counts_its_own_cue() {
    let audio = FileAudioDurations::default();
    // The line alone takes the reading across the mark, and the cue adds more.
    for rest in [20_380, 20_390, 20_399] {
        let (used, metered) = settle(rest, &audio, |used| {
            with_trailing_line(result("ok"), &meter_line_with_cue(used, 24_000, None))
        });
        assert_eq!(
            used,
            rest + estimate_item_token_count_with_audio(&metered, &audio),
            "rest {rest}"
        );
        assert!(
            text_of(&metered).ends_with(&meter_line_with_cue(used, 24_000, None)),
            "rest {rest}"
        );
    }
}

#[test]
fn a_reading_counts_its_own_line() {
    let audio = FileAudioDurations::default();
    // Start just under a power of ten, where the line itself grows.
    for rest in [0, 7, 95, 992, 9_990, 99_985, 1_000_000] {
        let (used, metered) = settle(rest, &audio, |used| {
            with_trailing_line(result("ok"), &meter_line(used, 244_800, None))
        });
        assert_eq!(
            used,
            rest + estimate_item_token_count_with_audio(&metered, &audio),
            "rest {rest}"
        );
        assert!(
            text_of(&metered).ends_with(&meter_line(used, 244_800, None)),
            "rest {rest}"
        );
    }
}

#[test]
fn the_line_is_the_last_line_of_text_or_a_trailing_text_part() {
    let line = meter_line(10, 100, None);
    assert_eq!(
        text_of(&with_trailing_line(result("output"), &line)),
        format!("output\n{line}")
    );
    assert_eq!(
        text_of(&with_trailing_line(result("output\n"), &line)),
        format!("output\n{line}")
    );
    assert_eq!(text_of(&with_trailing_line(result(""), &line)), line);

    let image = item(json!({
        "type": "function_call_output",
        "call_id": "c",
        "output": [{"type": "input_image", "image_url": "data:image/png;base64,AA=="}],
    }));
    let ResponseItem::FunctionCallOutput { output, .. } = with_trailing_line(image, &line) else {
        panic!("expected a result");
    };
    let FunctionCallOutputBody::ContentItems(parts) = output.body else {
        panic!("expected parts");
    };
    assert_eq!(parts.len(), 2);
    assert_eq!(
        parts[1],
        FunctionCallOutputContentItem::InputText { text: line.clone() }
    );

    // Anything that is not a tool result is left alone.
    let message = user("hello").item;
    assert_eq!(with_trailing_line(message.clone(), &line), message);
}

#[test]
fn stripping_takes_back_the_meter_line_and_nothing_else() {
    let stripped = |mut item: ResponseItem| {
        strip_meter(&mut item, /*trigger*/ 40_000);
        item
    };
    let parts = |parts: serde_json::Value| {
        item(json!({"type": "function_call_output", "call_id": "c", "output": parts}))
    };
    let image = json!({"type": "input_image", "image_url": "data:image/png;base64,AA=="});
    let text = |text: &str| json!({"type": "input_text", "text": text});
    for line in [
        meter_line(10, 40_000, None),
        meter_line(12_345, 40_000, Some(12)),
        meter_line_with_cue(39_000, 40_000, None),
        meter_line_with_cue(1_234_567, 40_000, Some(3)),
    ] {
        for original in [
            result("output"),
            result("first\nlast"),
            result(""),
            parts(json!([image])),
            parts(json!([text("output"), image])),
            parts(json!([])),
            item(json!({"type": "custom_tool_call_output", "call_id": "c", "output": "done"})),
        ] {
            let metered = with_trailing_line(original.clone(), &line);
            assert_ne!(metered, original);
            assert_eq!(stripped(metered), original);
        }
        // One line goes, not an earlier one that a command printed, however
        // many passes there are.
        for printed in [&format!("output\n{line}"), &line] {
            let once = stripped(with_trailing_line(result(printed), &line));
            assert_eq!(once, result(&format!("{printed}\n")));
            assert_eq!(stripped(once.clone()), once);
        }
        let once = stripped(with_trailing_line(parts(json!([text(&line)])), &line));
        assert_eq!(once, parts(json!([text(&format!("{line}\n"))])));
        assert_eq!(stripped(once.clone()), once);
        // Only the last line or part counts.
        for unmetered in [
            result(&format!("{line}\noutput")),
            parts(json!([text(&line), image])),
            parts(json!([text(&format!("output\n{line}"))])),
        ] {
            assert_eq!(stripped(unmetered.clone()), unmetered);
        }
    }
    // Lines that only look like the meter's.
    for line in [
        "context: up to 4096 tokens (default)",
        "context: 12 of 40 tokens (30%)",
        "context: 12000 of 40,000 tokens (30%)",
        "context: 12,000 of 40,000 tokens (31%)",
        "context: 12,000 of 40,000 tokens (30%) ",
        "context: 12,000 of 40,000 tokens (30%), step 07",
        "context: 12,000 of 40,000 tokens (30%). Past 85%: call checkpoint.",
        "context: 12,000 of 40,000 tokens (30%), step 7. More",
        "a context: 12,000 of 40,000 tokens (30%)",
    ] {
        for item in [result(line), result(&format!("output\n{line}"))] {
            assert_eq!(stripped(item.clone()), item);
        }
    }
    for unmetered in [
        result("output"),
        result(""),
        result("output\n"),
        result(&format!("{ACCEPTED} {}", meter_line(10, 40_000, None))),
        parts(json!([image])),
        user("hello").item,
    ] {
        assert_eq!(stripped(unmetered.clone()), unmetered);
    }
}

/// The meter goes on the last result of a step alone, so a line like it at the
/// end of another result is output.
#[test]
fn only_the_last_result_of_a_step_loses_its_meter() {
    let meter = meter_line(10, 100, None);
    let printed = format!("output\n{meter}");
    let two = |step: &str, second: &str| -> Vec<ResponseItemEnvelope> {
        let calls = ["a", "b"].map(|id| {
            item(json!({
                "type": "function_call", "call_id": id, "name": "exec_command", "arguments": "{}",
            }))
        });
        let outputs = [("a", printed.as_str()), ("b", second)].map(|(id, text)| {
            item(json!({"type": "function_call_output", "call_id": id, "output": text}))
        });
        let entries = ToolJournalEntry::group("turn", step, calls.iter()).unwrap();
        let outcomes: Vec<_> = entries
            .iter()
            .zip(&outputs)
            .map(|(entry, output)| entry.clone().into_outcome(output).unwrap())
            .collect();
        calls
            .into_iter()
            .chain(outputs)
            .zip(entries.into_iter().chain(outcomes))
            .map(|(item, entry)| {
                let mut envelope = ResponseItemEnvelope::new(item);
                envelope.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry));
                envelope
            })
            .collect()
    };
    let metered = format!("{printed}\n{meter}");
    let mut view = two("one", &metered);
    view.push(user("go on"));
    view.extend(two("two", &metered));
    let text = |view: &[ResponseItemEnvelope], position: usize| match &view[position].item {
        ResponseItem::FunctionCallOutput { output, .. } => output.body.to_text().unwrap(),
        other => panic!("expected a result, got {other:?}"),
    };
    let original = view.clone();
    // Nothing before the start changes.
    strip_stale_meters(&mut view, /*start*/ 5, /*trigger*/ 100);
    assert_eq!(view[..8], original[..8]);
    assert_eq!(text(&view, 8), format!("{printed}\n"));
    for _ in 0..2 {
        strip_stale_meters(&mut view, /*start*/ 0, /*trigger*/ 100);
        assert_eq!([2, 7].map(|at| text(&view, at)), [&*printed; 2]);
        assert_eq!(
            [3, 8].map(|at| text(&view, at)),
            [0; 2].map(|_| format!("{printed}\n"))
        );
    }
}

#[test]
fn a_view_installs_only_over_the_history_it_was_built_from_plus_its_result() {
    let (call, output) = journaled("step", "checkpoint accepted");
    let mut history = ContextManager::default();
    record(&mut history, [user("task"), call]);
    let built_from = BuiltFrom {
        history_version: history.history_version(),
        len: history.annotated_items().len(),
        result: output.clone(),
    };

    // The result is not recorded yet.
    assert!(built_from.recorded_result(&history).is_none());

    // Exactly the result: the recorded item comes back, with its stamps.
    let mut grown = history.clone();
    record(&mut grown, [output]);
    let recorded = built_from.recorded_result(&grown).expect("installable");
    assert_eq!(text_of(&recorded.item), "checkpoint accepted");
    assert_eq!(
        Some(&recorded),
        grown.annotated_items().last(),
        "the recorded item is installed, not the handler's copy"
    );

    // The same length, but the result was recorded with other text.
    let (_, rewritten) = journaled("step", "checkpoint accepted, rewritten");
    let mut other = history.clone();
    record(&mut other, [rewritten]);
    assert!(built_from.recorded_result(&other).is_none());

    // The same text from another step's call.
    let (_, foreign) = journaled("another step", "checkpoint accepted");
    let mut other = history.clone();
    record(&mut other, [foreign]);
    assert!(built_from.recorded_result(&other).is_none());

    // The same text without the journal's tag.
    let mut other = history.clone();
    record(
        &mut other,
        [ResponseItemEnvelope::new(result("checkpoint accepted"))],
    );
    assert!(built_from.recorded_result(&other).is_none());

    // Something else was recorded after the result.
    let mut other = grown.clone();
    record(&mut other, [user("a late instruction")]);
    assert!(built_from.recorded_result(&other).is_none());

    // Something else was recorded in place of the result.
    let mut other = history.clone();
    record(&mut other, [user("a late instruction")]);
    assert!(built_from.recorded_result(&other).is_none());

    // The history was rewritten in between, to the same length.
    let mut other = ContextManager::default();
    other.replace_annotated(grown.annotated_items().to_vec());
    assert_ne!(other.history_version(), built_from.history_version);
    assert!(built_from.recorded_result(&other).is_none());
}

#[test]
fn a_step_that_did_nothing_is_told_from_the_recorded_text() {
    let exec = |id: &str| {
        item(json!({
            "type": "function_call",
            "call_id": id,
            "name": "exec_command",
            "arguments": r#"{"cmd":"true"}"#,
        }))
    };
    let output = |id: &str, text: &str| {
        ResponseItemEnvelope::new(item(
            json!({"type": "function_call_output", "call_id": id, "output": text}),
        ))
    };
    let step = |items: Vec<ResponseItemEnvelope>| {
        let group: Vec<usize> = (0..items.len()).collect();
        let did_nothing = step_did_nothing(&items, &group);
        // A fallback strips the meter from the results it keeps.
        let mut stripped = items;
        for envelope in &mut stripped {
            strip_meter(&mut envelope.item, /*trigger*/ 100);
        }
        assert_eq!(step_did_nothing(&stripped, &group), did_nothing);
        did_nothing
    };
    let checkpoint = || ResponseItemEnvelope::new(checkpoint_call());
    let meter = meter_line(10, 100, None);

    // One `checkpoint` call: anything but an acceptance did nothing.
    for text in [
        "checkpoint rejected: the summary is empty.".to_string(),
        "checkpoint: missing parameter `summary`; parameters: summary (required)".to_string(),
        "failed to parse function arguments: invalid type".to_string(),
        "aborted".to_string(),
    ] {
        let text = format!("{text}\n{meter}");
        assert!(step(vec![checkpoint(), output("c", &text)]), "{text}");
    }
    let accepted = format!("{ACCEPTED} {meter}");
    assert!(!step(vec![checkpoint(), output("c", &accepted)]));

    // A group is passed over only when it was refused as a whole.
    let refused = format!("{STANDALONE}\n{meter}");
    assert!(STANDALONE.contains(NO_CALL_RAN));
    assert!(step(vec![
        checkpoint(),
        ResponseItemEnvelope::new(exec("w")),
        output("c", STANDALONE),
        output("w", &refused),
    ]));
    assert!(!step(vec![
        checkpoint(),
        ResponseItemEnvelope::new(exec("w")),
        output("c", "checkpoint rejected: an unfinished step"),
        output("w", "Process exited with code 0"),
    ]));

    // So is one without a `checkpoint` call, and one that a message kept from starting.
    let two = |a: &str, b: &str| {
        step(vec![
            ResponseItemEnvelope::new(exec("a")),
            ResponseItemEnvelope::new(exec("b")),
            output("a", a),
            output("b", &format!("{b}\n{meter}")),
        ])
    };
    let invalid = format!("missing parameter `cmd`\n{RESEND}");
    let sibling = format!("not run because another call in this group is invalid\n{RESEND}");
    assert!(RESEND.starts_with(NO_CALL_RAN));
    assert!(two(&invalid, &sibling));
    assert!(two(NOT_STARTED, NOT_STARTED));
    assert!(!two("Process exited with code 0", NOT_STARTED));
    let one = |text: &str| {
        step(vec![
            ResponseItemEnvelope::new(exec("w")),
            output("w", text),
        ])
    };
    assert!(one(NOT_STARTED));

    // The same words count for nothing where a file or a command printed them.
    for text in [
        "checkpoint rejected: printed by a command".to_string(),
        invalid,
        format!("Wall time: 1.0 seconds\nOutput:\n{NOT_STARTED}"),
        format!("{NO_CALL_RAN}\nmore of the file"),
    ] {
        assert!(!one(&text), "{text}");
        assert!(!two(&text, "Process exited with code 0"), "{text}");
    }
    let quoted = format!("const NO_CALL_RAN = \"{NO_CALL_RAN}\";\nmore of the file");
    assert!(!two(&quoted, &quoted));
}

#[test]
fn only_model_output_tool_items_and_summaries_can_be_replaced() {
    let (call, output) = journaled("step", "ok");
    assert!(is_replaceable(&call.item));
    assert!(is_replaceable(&output.item));
    assert!(is_replaceable(&item(json!({
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": "Checking."}],
    }))));
    assert!(!is_replaceable(&user("Fix the counter.").item));
    assert!(!is_replaceable(&item(json!({
        "type": "message",
        "role": "developer",
        "content": [{"type": "input_text", "text": "rules"}],
    }))));
    let summary = format!("{}\nolder work", crate::compact::SUMMARY_PREFIX);
    assert!(is_replaceable(&user(&summary).item));
}
