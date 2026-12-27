//! What a compacted view keeps of facts planted in a long transcript.
//!
//! The transcripts run through the real view builders for three generations:
//! compact, continue on the view, compact again. The stand-in summary holds
//! none of the facts, so the tables show what the runtime keeps by itself,
//! not what a model would write. They are a measurement, not a specification.
//! A change to what a view keeps shows up as a snapshot diff. The asserts in
//! `run` are the guarantees that hold under every scheme.

use super::*;
use crate::checkpoint::append_meter;
use crate::checkpoint::step_did_nothing;
use codex_history::ToolJournalEntry;
use codex_history::ToolJournalScan;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use pretty_assertions::assert_eq;
use std::fmt::Write;

const TASK: &str = "FACT-TASK";
const OLD_VALUE: &str = "FACT-OLD-VALUE";
const NEW_VALUE: &str = "FACT-NEW-VALUE";
const CONSTRAINT: &str = "FACT-CONSTRAINT";
const BURIED_RULE: &str = "FACT-BURIED-RULE";
const DECISION: &str = "FACT-DECISION";
const OPEN_ITEM: &str = "FACT-OPEN-ITEM";
const FILE_STATE: &str = "FACT-FILE-STATE";
const FAILURE: &str = "FACT-FAILURE";
const TOOL_FACT: &str = "FACT-TOOL-RESULT";
const RESULT_THIRD: &str = "FACT-RESULT-THIRD";
const RESULT_MIDDLE: &str = "FACT-RESULT-MIDDLE";
const FIRST_SUMMARY: &str = "FACT-FIRST-SUMMARY";
const NO_FACTS: &str = "Work in progress.";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Scheme {
    Summary,
    Masked,
    Checkpoint,
}

const SCHEMES: [Scheme; 3] = [Scheme::Summary, Scheme::Masked, Scheme::Checkpoint];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Transcript {
    /// Short user messages, and one fact of each kind early on.
    ShortMessages,
    /// Another 8,000 tokens of user text before every compaction.
    LongMessages,
    /// One user message of 25,000 tokens with a rule in its middle.
    Paste,
    /// The newest result before the first compaction is over the mark.
    HugeResult,
}

impl Transcript {
    fn trigger(self) -> i64 {
        match self {
            // A small window, to reach the cut with one 9,000-token result.
            // By default a result is recorded at an eighth of a known window,
            // so the cut takes several calls in a step or a set output limit.
            Self::HugeResult => 16_000,
            _ => 60_000,
        }
    }

    /// The items before the ordinary steps that fill `generation`.
    fn opening(self, generation: usize) -> Vec<ResponseItemEnvelope> {
        if generation > 1 {
            let message = match self {
                Self::LongMessages => lines("user text", /*tokens*/ 8_000),
                _ => format!("Go on with part {generation}."),
            };
            return annotated(vec![
                assistant("That part is done."),
                user_message(&message),
            ]);
        }
        let mut items = annotated(vec![
            developer(&lines("project rule", /*tokens*/ 400)),
            user_message(&format!("Build the exporter {TASK} on port {OLD_VALUE}.")),
        ]);
        let shell = |step, output: &str| {
            journaled_step(step, "exec_command", json!({"cmd": "run"}), output)
        };
        match self {
            Self::ShortMessages => {
                items.extend(shell("lookup", &lines(TOOL_FACT, /*tokens*/ 100)));
                items.extend(annotated(vec![
                    user_message(&format!("Never touch {CONSTRAINT}.")),
                    assistant(&format!("I chose {DECISION} because it streams.")),
                ]));
                items.extend(journaled_step(
                    "old-patch",
                    "apply_patch",
                    json!({"input": format!("*** Update File: {FILE_STATE}")}),
                    "patched",
                ));
                items.extend(shell("failed", &lines(FAILURE, /*tokens*/ 100)));
                items.extend(annotated(vec![
                    assistant(&format!("Still open: {OPEN_ITEM}.")),
                    user_message(&format!("Correction: the port is {NEW_VALUE}.")),
                ]));
            }
            Self::LongMessages => {
                items.extend(annotated(vec![
                    user_message(&format!("Never touch {CONSTRAINT}.")),
                    user_message(&format!("Correction: the port is {NEW_VALUE}.")),
                ]));
                items.extend(shell("lookup", "found"));
                items.extend(annotated(vec![user_message(&lines(
                    "user text",
                    /*tokens*/ 8_000,
                ))]));
            }
            Self::Paste => {
                items.extend(shell("lookup", "found"));
                items.extend(annotated(vec![user_message(&around(
                    BURIED_RULE,
                    /*tokens*/ 25_000,
                ))]));
            }
            Self::HugeResult => {}
        }
        items
    }

    /// The last step in which something ran before `generation` is compacted.
    fn newest(self, generation: usize) -> [ResponseItemEnvelope; 2] {
        let marker = newest_marker(generation);
        let output = if self == Self::HugeResult && generation == 1 {
            // The cut keeps a third of what it leaves from the head and the
            // rest from the tail, so what it takes is not the exact middle.
            format!(
                "{marker}\n{}{RESULT_THIRD}\n{}{RESULT_MIDDLE}\n{}",
                lines("ordinary", /*tokens*/ 3_000),
                lines("ordinary", /*tokens*/ 1_500),
                lines("ordinary", /*tokens*/ 4_500),
            )
        } else {
            format!("{marker}\n{}", lines("test output", /*tokens*/ 200))
        };
        let step = format!("newest-{generation}");
        journaled_step(&step, "exec_command", json!({"cmd": "cargo test"}), &output)
    }
}

fn newest_marker(generation: usize) -> String {
    format!("FACT-NEWEST-{generation}")
}

fn message(role: &str, kind: &str, text: &str) -> ResponseItem {
    serde_json::from_value(json!({
        "type": "message",
        "role": role,
        "content": [{"type": kind, "text": text}],
    }))
    .unwrap()
}

fn assistant(text: &str) -> ResponseItem {
    message("assistant", "output_text", text)
}

fn developer(text: &str) -> ResponseItem {
    message("developer", "input_text", text)
}

/// Numbered lines of about `tokens` tokens that start with `label`.
fn lines(label: &str, tokens: usize) -> String {
    let mut text = String::new();
    for number in 1.. {
        if text.len() >= tokens * 4 {
            break;
        }
        writeln!(text, "{label} line {number:05}").unwrap();
    }
    text
}

/// About `tokens` tokens of text with `marker` on a line in the middle.
fn around(marker: &str, tokens: usize) -> String {
    let half = lines("ordinary", tokens / 2);
    format!("{half}{marker}\n{half}")
}

fn estimate(items: &[ResponseItemEnvelope]) -> i64 {
    estimate_view(items, &no_instructions(), &FileAudioDurations::default())
}

fn no_instructions() -> BaseInstructions {
    BaseInstructions {
        text: String::new(),
        provenance: None,
    }
}

/// Add ordinary steps until `last` brings the history to `size` tokens.
fn fill(
    items: &mut Vec<ResponseItemEnvelope>,
    size: i64,
    trigger: i64,
    name: &str,
    last: &[ResponseItemEnvelope],
) {
    let output = lines("ordinary output", usize::try_from(trigger / 30).unwrap());
    for number in 1.. {
        if estimate(items) + estimate(last) >= size {
            break;
        }
        items.extend(journaled_step(
            &format!("{name}-{number}"),
            "exec_command",
            json!({"cmd": "cargo check"}),
            &output,
        ));
    }
    items.extend_from_slice(last);
}

/// Where the scheme is due: the fallback at the trigger, and a `checkpoint`
/// call at the reading from which the meter asks for one.
fn due(scheme: Scheme, trigger: i64) -> i64 {
    match scheme {
        Scheme::Checkpoint => trigger * 85 / 100,
        Scheme::Summary | Scheme::Masked => trigger,
    }
}

fn summary_view(
    items: &[ResponseItemEnvelope],
    summary: &str,
    extras: Option<Extras>,
) -> Vec<ResponseItemEnvelope> {
    build_compacted_history_with_limit(
        &Default::default(),
        items,
        &format!("{SUMMARY_PREFIX}\n{summary}"),
        COMPACT_USER_MESSAGE_MAX_TOKENS,
        extras,
        &FileAudioDurations::default(),
    )
    .unwrap()
}

fn checkpoint_view(
    items: &[ResponseItemEnvelope],
    extras: Option<Extras>,
) -> Vec<ResponseItemEnvelope> {
    build_checkpoint_history_with_limit(
        &Default::default(),
        items,
        /*start*/ 0,
        COMPACT_USER_MESSAGE_MAX_TOKENS,
        extras,
        &FileAudioDurations::default(),
    )
    .unwrap()
    .into_values()
    .collect()
}

/// One compaction of `items`. For a checkpoint this first adds the call and
/// its result to `items`. `None` when the view would be refused, as
/// `build_and_check` refuses a checkpoint over the mark.
fn compact_once(
    items: &mut Vec<ResponseItemEnvelope>,
    scheme: Scheme,
    summary: &str,
    trigger: i64,
    name: &str,
) -> Option<Vec<ResponseItemEnvelope>> {
    let limits = ShrinkLimits::new(trigger).unwrap();
    let audio = FileAudioDurations::default();
    let context = || vec![developer(&lines("project rule", /*tokens*/ 400))];
    let view = match scheme {
        Scheme::Summary => {
            let build = |extras| {
                let kept = summary_view(items, summary, extras);
                Ok(assemble_compaction_history(kept, Vec::new(), context()))
            };
            fit_summary_view(
                items,
                build,
                Some(Extras::new(trigger)),
                Some(limits),
                Some(trigger),
                &no_instructions(),
                &audio,
            )
            .unwrap()
            .expect("the pass would end the turn")
            .0
        }
        Scheme::Masked => {
            masked_view(
                items,
                limits,
                /*must_free*/ true,
                Some(trigger),
                /*extras*/ true,
                &no_instructions(),
                &audio,
            )
            .expect("the pass would end the turn")
            .items
        }
        Scheme::Checkpoint => {
            let call =
                |result| journaled_step(name, "checkpoint", json!({"summary": summary}), result);
            let mut called = items.clone();
            called.extend(call(
                "checkpoint accepted: your summary in this call replaces the earlier \
                 conversation; continue from its next step.",
            ));
            let build = |extras| {
                let kept = checkpoint_view(&called, extras);
                assemble_compaction_history(kept, Vec::new(), context())
            };
            // What `build_and_check` does with the sizes it measures.
            let with_extras = build(Some(Extras::new(trigger)));
            let (size, before) = (estimate(&with_extras), estimate(&called));
            let view = match size <= limits.mark && (size < before || before <= limits.mark) {
                true => with_extras,
                false => build(None),
            };
            if estimate(&view) > limits.mark {
                items.extend(call("checkpoint rejected: the new view is too large."));
                return None;
            }
            *items = called;
            view
        }
    };
    assert!(estimate(&view) <= limits.stop, "{scheme:?}: too large");
    Some(view)
}

struct Generation {
    before: i64,
    /// The history after the pass: the new view, or all of it after a refusal.
    view: Vec<ResponseItemEnvelope>,
    refused: bool,
    shared: i64,
}

/// Compact `transcript` three times. With `first_summary` the first pass
/// installs that summary, under masking too, and later ones hold no facts.
fn run(transcript: Transcript, scheme: Scheme, first_summary: Option<&str>) -> Vec<Generation> {
    let trigger = transcript.trigger();
    let mut history: Vec<ResponseItemEnvelope> = Vec::new();
    let mut task = None;
    let mut generations = Vec::new();
    for generation in 1..=3 {
        let at = format!("{transcript:?}, {scheme:?}, generation {generation}");
        let (pass, summary) = match (generation, first_summary) {
            (1, Some(summary)) if scheme == Scheme::Masked => (Scheme::Summary, summary),
            (1, Some(summary)) => (scheme, summary),
            _ => (scheme, NO_FACTS),
        };
        history.extend(transcript.opening(generation));
        let newest = transcript.newest(generation);
        let name = format!("fill-{generation}");
        fill(&mut history, due(pass, trigger), trigger, &name, &newest);
        let task = task.get_or_insert_with(|| history[1].item.clone());
        let before = history.clone();

        let name = format!("checkpoint-{generation}");
        let view = compact_once(&mut history, pass, summary, trigger, &name);
        let refused = view.is_none();
        let view = view.unwrap_or_else(|| history.clone());

        assert_eq!(
            ToolJournalScan::check_replacement(&history, &view),
            Ok(()),
            "{at}: the view could not be resumed"
        );
        assert!(
            view.iter().any(|envelope| envelope.item == *task),
            "{at}: the original task is gone or changed"
        );
        assert!(
            view.iter().any(|envelope| envelope.item == newest[0].item)
                && holds(&view, &newest_marker(generation)),
            "{at}: the newest step is gone"
        );
        let old = view.iter().rposition(|item| item_holds(item, OLD_VALUE));
        let new = view.iter().position(|item| item_holds(item, NEW_VALUE));
        assert!(
            new.is_none_or(|new| old.is_none_or(|old| old < new)),
            "{at}: the superseded value comes after its correction"
        );

        let shared = before
            .iter()
            .zip(&view)
            .take_while(|(before, after)| before.item == after.item)
            .count();
        generations.push(Generation {
            before: estimate(&before),
            shared: estimate(&view[..shared]),
            refused,
            view: view.clone(),
        });
        history = view;
    }
    generations
}

fn item_holds(envelope: &ResponseItemEnvelope, marker: &str) -> bool {
    serde_json::to_string(&envelope.item)
        .unwrap()
        .contains(marker)
}

fn holds(view: &[ResponseItemEnvelope], marker: &str) -> bool {
    view.iter().any(|envelope| item_holds(envelope, marker))
}

fn kept(view: &[ResponseItemEnvelope], marker: &str) -> String {
    if holds(view, marker) { "kept" } else { "lost" }.to_string()
}

/// Which of the superseded value and its correction the model still sees.
fn values(view: &[ResponseItemEnvelope]) -> String {
    match (holds(view, OLD_VALUE), holds(view, NEW_VALUE)) {
        // `run` asserts the order.
        (true, true) => "old, new",
        (true, false) => "old only",
        (false, true) => "new only",
        (false, false) => "neither",
    }
    .to_string()
}

fn row(label: &str, cells: impl IntoIterator<Item = String>) -> String {
    let mut line = format!("{label:<58}");
    for cell in cells {
        write!(line, "{cell:<12}").unwrap();
    }
    format!("{}\n", line.trim_end())
}

fn table(scheme: Scheme) -> String {
    let short = run(
        Transcript::ShortMessages,
        scheme,
        /*first_summary*/ None,
    );
    let long = run(
        Transcript::LongMessages,
        scheme,
        /*first_summary*/ None,
    );
    let paste = run(Transcript::Paste, scheme, /*first_summary*/ None);
    let huge = run(Transcript::HugeResult, scheme, /*first_summary*/ None);
    let summarized = run(Transcript::ShortMessages, scheme, Some(FIRST_SUMMARY));

    let fact = |label: &str, run: &[Generation], marker: &str| {
        row(label, run.iter().map(|pass| kept(&pass.view, marker)))
    };
    let mut table = row(
        &format!("== {scheme:?}"),
        (1..=3).map(|generation| format!("gen {generation}")),
    );
    table += &fact("1 original task", &short, TASK);
    table += &fact(
        "2 early constraint, short later messages",
        &short,
        CONSTRAINT,
    );
    table += &fact(
        "3 early constraint, 8k/16k/24k of later user text",
        &long,
        CONSTRAINT,
    );
    table += &fact("4 correction, short later messages", &short, NEW_VALUE);
    table += &fact(
        "4 correction, 8k/16k/24k of later user text",
        &long,
        NEW_VALUE,
    );
    table += &row(
        "5 superseded value and correction, short messages",
        short.iter().map(|pass| values(&pass.view)),
    );
    table += &row(
        "5 superseded value and correction, long messages",
        long.iter().map(|pass| values(&pass.view)),
    );
    table += &fact("6 rule in the middle of a 25k message", &paste, BURIED_RULE);
    table += &fact("7 decision and reason in assistant text", &short, DECISION);
    table += &fact("8 open item in assistant text", &short, OPEN_ITEM);
    table += &fact("9 file state in an old patch", &short, FILE_STATE);
    table += &row(
        "10 newest step of that generation",
        short
            .iter()
            .zip(1..)
            .map(|(pass, generation)| kept(&pass.view, &newest_marker(generation))),
    );
    table += &fact("10 newest step of generation 1", &short, &newest_marker(1));
    table += &fact("11 failed attempt in an old result", &short, FAILURE);
    table += &fact("12 fact only in an old result", &short, TOOL_FACT);
    table += &fact("13 a third into a huge newest result", &huge, RESULT_THIRD);
    table += &fact("13 halfway into a huge newest result", &huge, RESULT_MIDDLE);
    table += &fact(
        "14 fact only in the first summary",
        &summarized,
        FIRST_SUMMARY,
    );

    table += "-- estimated tokens\n";
    for (name, run) in [
        ("short messages", short),
        ("long messages", long),
        ("paste", paste),
        ("huge result", huge),
    ] {
        table += &row(
            &format!("{name}: before"),
            run.iter().map(|pass| pass.before.to_string()),
        );
        table += &row(
            &format!("{name}: view"),
            run.iter().map(|pass| match pass.refused {
                true => "refused".to_string(),
                false => estimate(&pass.view).to_string(),
            }),
        );
        table += &row(
            &format!("{name}: prefix shared with the request before"),
            run.iter().map(|pass| match pass.refused {
                true => "refused".to_string(),
                false => pass.shared.to_string(),
            }),
        );
    }
    table
}

#[test]
fn planted_facts_over_three_generations() {
    insta::assert_snapshot!(SCHEMES.map(table).join("\n"));
}

/// The result text of the step named `step`, as `view` holds it.
fn result_of(view: &[ResponseItemEnvelope], step: &str) -> Option<String> {
    view.iter().find_map(|envelope| match &envelope.item {
        ResponseItem::FunctionCallOutput {
            call_id: Some(id),
            output,
            ..
        } if *id == format!("call_{step}") => output.body.to_text(),
        _ => None,
    })
}

/// When the last step before a pass ran nothing useful, does the view keep it
/// in place of the step before it, in which a test failed?
#[test]
fn an_idle_last_step() {
    let trigger = 16_000;
    let work = Transcript::ShortMessages.newest(/*generation*/ 1);
    let rejected = rejected_checkpoint();
    let poll = journaled_step(
        "idle",
        "wait_command",
        json!({"session_id": 1}),
        "Process running with session ID 1\nOutput:\n",
    );
    let mut table = row(
        "last step before the pass",
        ["scheme", "test", "idle step"].map(str::to_string),
    );
    for (label, idle, did_nothing) in [
        ("rejected checkpoint call", rejected, true),
        ("poll of a running command", poll, false),
    ] {
        for scheme in SCHEMES {
            let mut items = annotated(vec![user_message("Fix the exporter.")]);
            let last = [work.clone(), idle.clone()].concat();
            fill(&mut items, due(scheme, trigger), trigger, "fill", &last);
            // The checkpoint's own rule for a step that ran nothing.
            let latest = ToolJournalEntry::latest_group(&items).unwrap();
            assert_eq!(step_did_nothing(&items, &latest), did_nothing);

            let view = compact_once(&mut items, scheme, NO_FACTS, trigger, "accepted").unwrap();
            ToolJournalScan::check_replacement(&items, &view).unwrap();
            let idle_kept = result_of(&view, "idle").map_or("lost", |_| "kept");
            table += &row(
                label,
                [
                    format!("{scheme:?}"),
                    kept(&view, &newest_marker(1)),
                    idle_kept.to_string(),
                ],
            );
        }
    }
    insta::assert_snapshot!(table);
}

fn rejected_checkpoint() -> [ResponseItemEnvelope; 2] {
    journaled_step(
        "idle",
        "checkpoint",
        json!({"summary": NO_FACTS}),
        "checkpoint rejected: the new view would be 9,000 tokens, over the 8,000-token target. \
         The last step's results stay whole. Shorten the summary, or continue and let Skel \
         compact.",
    )
}

/// The view of a pass over `items` with and without extras.
fn with_and_without_extras(
    items: &[ResponseItemEnvelope],
    scheme: Scheme,
    trigger: i64,
) -> [Option<(Vec<ResponseItemEnvelope>, bool)>; 2] {
    let limits = ShrinkLimits::new(trigger).unwrap();
    [true, false].map(|extras| match scheme {
        Scheme::Masked => masked_view(
            items,
            limits,
            /*must_free*/ true,
            Some(trigger),
            extras,
            &no_instructions(),
            &FileAudioDurations::default(),
        )
        .map(|view| (view.items, view.cut)),
        _ => fit_summary_view(
            items,
            |extras| Ok(summary_view(items, NO_FACTS, extras)),
            extras.then(|| Extras::new(trigger)),
            Some(limits),
            Some(trigger),
            &no_instructions(),
            &FileAudioDurations::default(),
        )
        .unwrap(),
    })
}

/// The work before a step that did nothing stays only in a view that is under
/// the mark with it. A larger step, or one whose size is in what cannot be cut,
/// leaves the pass exactly as it would be without extras.
#[test]
fn an_extra_never_takes_a_view_over_the_mark() {
    let trigger = 16_000;
    let limits = ShrinkLimits::new(trigger).unwrap();
    let output = |tokens| {
        let output = lines("test output", tokens);
        journaled_step("work", "exec_command", json!({"cmd": "test"}), &output)
    };
    let patch = |tokens| {
        let patch = json!({"input": lines("+added", tokens)});
        journaled_step("work", "apply_patch", patch, "patched")
    };
    let mut media = output(1);
    let ResponseItem::FunctionCallOutput { output: result, .. } = &mut media[1].item else {
        panic!("expected a result");
    };
    result.body = FunctionCallOutputBody::ContentItems(vec![
        FunctionCallOutputContentItem::EncryptedContent {
            encrypted_content: "x".repeat(200_000),
        },
    ]);
    for (label, work, fits) in [
        ("small", output(3_000), true),
        ("result over the mark", output(9_000), false),
        ("patch between the mark and the stop", patch(9_000), false),
        ("patch over the stop", patch(15_000), false),
        ("media", media, false),
    ] {
        for scheme in [Scheme::Summary, Scheme::Masked] {
            let at = format!("{label}, {scheme:?}");
            let mut items = annotated(vec![user_message("Fix the exporter.")]);
            let last = [work.clone(), rejected_checkpoint()].concat();
            fill(&mut items, trigger, trigger, "fill", &last);
            let [with, without] = with_and_without_extras(&items, scheme, trigger);
            if !fits {
                assert_eq!(with, without, "{at}");
                continue;
            }
            let (view, cut) = with.unwrap();
            assert!(estimate(&view) <= limits.mark, "{at}");
            assert!(!cut, "{at}");
            ToolJournalScan::check_replacement(&items, &view).unwrap();
            assert_eq!(result_of(&view, "work"), result_of(&items, "work"), "{at}");
            assert_eq!(result_of(&view, "idle"), result_of(&items, "idle"), "{at}");
        }
    }
}

/// A step, then `messages`, then a step that is the latest.
fn between_steps(messages: Vec<ResponseItem>) -> Vec<ResponseItemEnvelope> {
    let step = |name| journaled_step(name, "exec_command", json!({"cmd": "ls"}), "ok");
    let mut items = annotated(messages);
    items.splice(1..1, step("first"));
    items.extend(step("last"));
    items
}

fn user_texts(view: &[ResponseItemEnvelope]) -> Vec<String> {
    annotated_user_messages(view)
        .map(|(_, message)| message.message)
        .collect()
}

/// Long pastes no longer take a short correction with them. The message that
/// the ordinary budget cuts, and those it keeps whole, are the same as before.
#[test]
fn short_messages_outlive_long_pastes_and_take_nothing_from_them() {
    let trigger = 60_000;
    let extras = Extras::new(trigger);
    assert_eq!(extras.messages, 3_750);
    let paste = |label| user_message(&lines(label, /*tokens*/ 9_000));
    let long = lines("old paste", /*tokens*/ 1_100);
    let items = between_steps(vec![
        user_message(&format!("Use port {OLD_VALUE}.")),
        user_message("before the old paste"),
        user_message(&long),
        user_message(&format!("Correction: port {NEW_VALUE}.")),
        user_message(CONSTRAINT),
        paste("paste one"),
        paste("paste two"),
        paste("paste three"),
    ]);
    for build in [
        (|items, extras| summary_view(items, NO_FACTS, extras)) as fn(&[_], _) -> Vec<_>,
        checkpoint_view,
    ] {
        let plain = build(&items, None);
        assert_eq!(values(&plain), "old only");
        assert_eq!(user_texts(&plain).len(), 4);
        let view = build(&items, Some(extras));
        assert_eq!(values(&view), "old, new");
        let mut texts = user_texts(&view);
        let kept: Vec<_> = texts.splice(1..3, []).collect();
        assert_eq!(
            kept,
            [
                format!("Correction: port {NEW_VALUE}."),
                CONSTRAINT.to_string()
            ]
        );
        assert_eq!(texts, user_texts(&plain));
        // Neither the long message nor what it may have corrected.
        assert!(!holds(&view, "old paste"));
        // A second pass keeps the same ones. It cuts the cut paste again by a
        // few tokens, as the ordinary budget always has.
        let again = build(&view, Some(extras));
        assert_eq!(user_texts(&again)[..3], user_texts(&view)[..3]);
        assert_eq!(user_texts(&again)[4..], user_texts(&view)[4..]);
    }
}

/// A dropped message ends the slice, whatever it is dropped for. It may have
/// corrected an older one, which must not come back without it.
#[test]
fn a_short_message_does_not_outlive_a_dropped_one_that_corrects_it() {
    let extras = Extras::new(/*trigger*/ 60_000);
    let notes = lines("review note", /*tokens*/ 750);
    let long = format!("{notes}Do not use ALPHA-1 any more, deploy to BRAVO-2.\n{notes}");
    let image: ResponseItem = serde_json::from_value(json!({
        "type": "message",
        "role": "user",
        "content": [
            {"type": "input_text", "text": "Deploy to BRAVO-2, as shown."},
            {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
        ],
    }))
    .unwrap();
    for correction in [user_message(&long), image] {
        let items = between_steps(vec![
            user_message("the task"),
            user_message("Deploy to ALPHA-1."),
            correction,
            user_message(CONSTRAINT),
            user_message(&lines("paste", /*tokens*/ 25_000)),
        ]);
        for view in [
            summary_view(&items, NO_FACTS, Some(extras)),
            checkpoint_view(&items, Some(extras)),
        ] {
            assert!(!holds(&view, "ALPHA-1"));
            assert!(!holds(&view, "BRAVO-2"));
            assert!(holds(&view, CONSTRAINT));
        }
    }
}

/// Many short messages: the newest that fit the slice stay, however many
/// passes there are, and the newest messages are never cut for older ones.
#[test]
fn the_slice_of_short_messages_does_not_grow_or_displace() {
    let trigger = 60_000;
    let extras = Extras::new(trigger);
    let mut history = between_steps(vec![user_message("the task")]);
    let mut count = 0;
    for pass in 0..8 {
        let new: Vec<_> = (0..12)
            .map(|_| {
                count += 1;
                user_message(&around(&format!("message {count:03}"), /*tokens*/ 900))
            })
            .collect();
        history.extend(annotated(new));
        let last = format!("pass-{pass}");
        history.extend(journaled_step(&last, "exec_command", json!({}), "ok"));

        let plain = user_texts(&summary_view(&history, NO_FACTS, None));
        history = summary_view(&history, NO_FACTS, Some(extras));
        let texts = user_texts(&history);
        assert_eq!(texts[0], "the task");
        assert!(texts.ends_with(&plain[1..]), "pass {pass}");
        // The newest, without a gap, each of them whole.
        for (text, number) in texts.iter().rev().zip((1..=count).rev()) {
            let found =
                text.contains(&format!("message {number:03}")) || text.contains("truncated");
            assert!(found || text == "the task", "pass {pass}, message {number}");
        }
        let extra: usize = texts[1..texts.len() - (plain.len() - 1)]
            .iter()
            .map(|text| approx_token_count(text))
            .sum();
        assert!(extra <= extras.messages, "pass {pass}: {extra}");
    }
}

/// With a full user budget and a small window, the slice would take the view
/// over the mark. The pass then installs what it would without extras.
#[test]
fn short_messages_do_not_take_a_view_over_the_mark() {
    let trigger = 42_000;
    let mut messages = vec![user_message("the task"), user_message(CONSTRAINT)];
    messages.extend((0..3).map(|_| user_message(&lines("note", /*tokens*/ 900))));
    messages.push(user_message(&lines("paste", /*tokens*/ 25_000)));
    let items = between_steps(messages);
    let [with, without] = with_and_without_extras(&items, Scheme::Summary, trigger);
    let extended = summary_view(&items, NO_FACTS, Some(Extras::new(trigger)));
    assert!(estimate(&extended) > trigger / 2);
    assert!(holds(&extended, "note line"));
    assert_eq!(with, without);

    // The rebuild of an old session never holds them, whatever its size.
    let mut history = ContextManager::default();
    history.replace_annotated(items.clone());
    let rebuilt =
        build_compacted_history(&history, &format!("{SUMMARY_PREFIX}\n{NO_FACTS}")).unwrap();
    assert!(!holds(&rebuilt, "note line"));
    assert_eq!(user_texts(&rebuilt), user_texts(&without.unwrap().0));
}

fn accepted_checkpoint(step: &str, summary: &str) -> [ResponseItemEnvelope; 2] {
    let result = "checkpoint accepted: your summary in this call replaces the earlier \
                  conversation; continue from its next step. context: 900 of 60,000 tokens (2%)";
    journaled_step(step, "checkpoint", json!({"summary": summary}), result)
}

fn summary_item(summary: &str) -> ResponseItemEnvelope {
    ResponseItemEnvelope::new(user_message(&format!("{SUMMARY_PREFIX}\n{summary}")))
}

/// An item opened in the first summary and closed in the second: both records
/// stay, in order, and only the older ones say that they are older. They are
/// never the user's words, and more passes add nothing to them.
#[test]
fn earlier_summaries_stay_and_say_they_are_older() {
    let extras = Extras::new(/*trigger*/ 60_000);
    let shell = |step| journaled_step(step, "exec_command", json!({"cmd": "ls"}), "ok");
    let mut items = annotated(vec![user_message("the task")]);
    items.extend(shell("one"));
    items.push(summary_item("Open: the exporter fails."));
    items.extend(annotated(vec![user_message("go on")]));
    items.extend(accepted_checkpoint("two", "Closed: the exporter works."));
    items.extend(shell("three"));
    let older = "[Older record, kept as written. Later records and later user messages override \
                 it; its open items, running commands and next step may be out of date.]";
    let accepted = "checkpoint accepted: an older record, kept as written. Later records and \
                    later user messages override it; its open items, running commands and next \
                    step may be out of date.";

    let mut called = items.clone();
    called.extend(accepted_checkpoint("four", "The third."));
    for (history, checkpoint) in [(items, false), (called, true)] {
        let build = |items: &[_]| match checkpoint {
            true => checkpoint_view(items, Some(extras)),
            false => summary_view(items, "The third.", Some(extras)),
        };
        let view = build(&history);
        ToolJournalScan::check_replacement(&history, &view).unwrap();
        let texts: Vec<_> = view
            .iter()
            .filter(|envelope| is_summary_item(&envelope.item))
            .map(|envelope| match &envelope.item {
                ResponseItem::Message { content, .. } => content_items_to_text(content).unwrap(),
                other => panic!("expected a message, got {other:?}"),
            })
            .collect();
        let marked = format!("{SUMMARY_PREFIX}\n{older}\nOpen: the exporter fails.");
        let newest = format!("{SUMMARY_PREFIX}\nThe third.");
        let expected = [vec![marked.clone()], vec![newest]].concat();
        assert_eq!(texts, expected[..if checkpoint { 1 } else { 2 }]);
        assert_eq!(result_of(&view, "two").unwrap(), accepted);
        assert_eq!(result_of(&view, "four"), result_of(&history, "four"));
        let place = |marker| view.iter().position(|item| item_holds(item, marker));
        assert!(place("Open:") < place("Closed:"));
        assert!(place("Closed:").is_some());
        assert_eq!(user_texts(&view), ["the task", "go on"]);
        assert!(view.iter().all(|envelope| {
            !is_summary_item(&envelope.item) || !is_real_user_or_agent_message(&envelope.item)
        }));

        // The kept call still counts as a step that did something, and the
        // marks are there once however often the records are kept.
        let mut later = view.clone();
        later.extend(shell("five"));
        for step in ["six", "seven"] {
            later.extend(accepted_checkpoint(step, "Later."));
            later = build(&later);
        }
        assert_eq!(result_of(&later, "two").unwrap(), accepted);
        assert_eq!(result_of(&later, "six").unwrap(), accepted);
        let count = |marker: &str| {
            let text = serde_json::to_string(&raw(later.clone())).unwrap();
            text.matches(marker).count()
        };
        assert_eq!((count("Open: the"), count("Closed: the")), (1, 1));
        assert!(holds(
            &later,
            &serde_json::to_string(&marked).unwrap()[1..100]
        ));
    }
}

/// Earlier summaries stop at the first that does not fit: an older one without
/// the newer one that corrects it would mislead.
#[test]
fn earlier_summaries_stop_at_the_first_that_does_not_fit() {
    let extras = Extras::new(/*trigger*/ 60_000);
    assert_eq!(extras.summaries, 3_750);
    let shell = |step| journaled_step(step, "exec_command", json!({"cmd": "ls"}), "ok");
    let mut items = annotated(vec![user_message("the task")]);
    items.push(summary_item("OLDEST"));
    items.extend(accepted_checkpoint(
        "large",
        &format!("LARGE {}", lines("detail", /*tokens*/ 3_800)),
    ));
    items.push(summary_item("NEWER"));
    items.extend(shell("last"));
    let view = summary_view(&items, NO_FACTS, Some(extras));
    assert!(holds(&view, "NEWER"));
    assert!(!holds(&view, "LARGE"));
    assert!(!holds(&view, "OLDEST"));

    // Reasoning that the ordinary estimate counts as nothing counts here.
    let mut items = annotated(vec![user_message("the task")]);
    let thought = json!({
        "type": "reasoning",
        "summary": [],
        "content": [{"type": "reasoning_text", "text": "x".repeat(16_000)}],
    });
    items.push(ResponseItemEnvelope::new(
        serde_json::from_value(thought).unwrap(),
    ));
    items.extend(accepted_checkpoint("thought", "SHORT"));
    items.extend(shell("last"));
    assert!(estimate(&items) < 1_000);
    assert!(!holds(
        &summary_view(&items, NO_FACTS, Some(extras)),
        "SHORT"
    ));
}

/// On a small window the instructions alone are over the mark. The view is
/// then what it is without extras.
#[test]
fn a_small_window_keeps_no_extras() {
    for trigger in [12_288, 14_745] {
        let mut items = annotated(vec![user_message("the task")]);
        items.push(summary_item("Earlier."));
        let last = journaled_step("last", "exec_command", json!({"cmd": "ls"}), "ok");
        items.extend(rejected_checkpoint());
        items.extend(last);
        let extras = Extras::new(trigger);
        assert!([768, 921].contains(&extras.summaries));
        let build = |extras| {
            let context = vec![developer(&lines("project rule", /*tokens*/ 8_000))];
            let kept = summary_view(&items, NO_FACTS, extras);
            Ok(assemble_compaction_history(kept, Vec::new(), context))
        };
        assert!(holds(&build(Some(extras)).unwrap(), "Earlier."));
        let finish = |extras| {
            fit_summary_view(
                &items,
                build,
                extras,
                ShrinkLimits::new(trigger),
                Some(trigger),
                &no_instructions(),
                &FileAudioDurations::default(),
            )
            .unwrap()
        };
        let view = finish(Some(extras)).unwrap().0;
        assert!(!holds(&view, "Earlier."));
        assert_eq!(finish(None).unwrap().0, view);
    }
}

/// The meter is part of the recorded result. How does the result of the last
/// step before a pass end in the view, which is far smaller than it says? The
/// fallback drops the line. After a checkpoint the call's own result, which
/// comes later, holds the reading of the new view.
#[tokio::test]
async fn the_meter_on_the_last_step() {
    let trigger = 16_000;
    let (session, turn, _events) = make_session_and_context_with_auth_and_config_and_rx(
        CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        move |config| {
            config.model_context_window = Some(24_000);
            config.model_auto_compact_token_limit = Some(trigger);
            config.features.enable(Feature::SkelCheckpoint).unwrap();
            config.features.disable(Feature::TokenBudget).unwrap();
        },
    )
    .await;
    let mut items = annotated(vec![user_message("Fix the exporter.")]);
    let last = Transcript::ShortMessages.newest(/*generation*/ 1);
    fill(&mut items, trigger, trigger, "fill", &last);
    let mut result = items.pop().unwrap().into_item();
    session
        .record_conversation_items(&turn, turn.model_info(), &raw(items.clone()))
        .await;
    let step = session
        .capture_step_context(turn, &tokio_util::sync::CancellationToken::new())
        .await
        .unwrap();
    append_meter(
        &session,
        &step,
        &mut result,
        /*cue*/ true,
        /*number*/ None,
    )
    .await;
    let ResponseItem::FunctionCallOutput { output, .. } = result else {
        panic!("expected a result");
    };
    items.pop();
    items.extend(journaled_step(
        "newest-1",
        "exec_command",
        json!({"cmd": "cargo test"}),
        &output.body.to_text().unwrap(),
    ));

    let mut table = String::new();
    for scheme in SCHEMES {
        let view = compact_once(&mut items.clone(), scheme, NO_FACTS, trigger, "accepted").unwrap();
        let result = result_of(&view, "newest-1").unwrap();
        writeln!(
            table,
            "{scheme:?}: view of {} tokens, result ends: {}",
            estimate(&view),
            result.lines().last().unwrap()
        )
        .unwrap();
    }
    insta::assert_snapshot!(table);
}
