//! The `checkpoint` handler and its install against a real session. The
//! Stateright model in `codex-history` checks the same sequences against a
//! turn loop written by hand. These run the code that loop stands for.

use super::*;
use crate::checkpoint;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use codex_history::ToolJournalEntry;
use codex_login::CodexAuth;
use codex_protocol::items::ContextCompactionKind;
use codex_protocol::models::ResponseItem;
use codex_utils_output_truncation::TruncationPolicy;
use pretty_assertions::assert_eq;
use serde_json::json;

const TRIGGER: i64 = 40_000;
const CALL_ID: &str = "ckpt";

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

fn call(id: &str, name: &str, arguments: serde_json::Value) -> ResponseItem {
    item(json!({
        "type": "function_call",
        "call_id": id,
        "name": name,
        "arguments": arguments.to_string(),
    }))
}

fn result(id: &str, text: &str) -> ResponseItem {
    item(json!({"type": "function_call_output", "call_id": id, "output": text}))
}

/// The journal's record of a one-call step, before the call has a result.
fn intent(step: &str, call: ResponseItem) -> (ResponseItemEnvelope, ToolJournalEntry) {
    let entry = ToolJournalEntry::group("turn", step, [&call].into_iter())
        .expect("journal group")
        .remove(0);
    let mut envelope = ResponseItemEnvelope::new(call);
    envelope.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry.clone()));
    (envelope, entry)
}

/// The result as the turn loop tags it once the handler returns.
fn outcome(entry: &ToolJournalEntry, result: ResponseItem) -> ResponseItemEnvelope {
    let tag = entry.clone().into_outcome(&result).expect("paired result");
    let mut envelope = ResponseItemEnvelope::new(result);
    envelope.metadata.get_or_insert_default().tool_journal = Some(Box::new(tag));
    envelope
}

fn finished_step(step: &str, id: &str, text: &str) -> [ResponseItemEnvelope; 2] {
    let (call, entry) = intent(step, call(id, "exec_command", json!({"cmd": id})));
    [call, outcome(&entry, result(id, text))]
}

/// The records of one step with its number, as `skel_from_step` stamps them.
fn numbered<const N: usize>(
    number: u32,
    mut records: [ResponseItemEnvelope; N],
) -> [ResponseItemEnvelope; N] {
    for record in &mut records {
        record.metadata.get_or_insert_default().step_number = Some(number);
    }
    records
}

struct Thread {
    sess: Arc<Session>,
    step: Arc<StepContext>,
    events: async_channel::Receiver<Event>,
    /// The journal's record of the `checkpoint` call that is now in history.
    entry: ToolJournalEntry,
    payload: ToolPayload,
}

impl Thread {
    /// A thread with the setting on, two finished steps and a `checkpoint`
    /// call that has no result yet, as its handler finds it.
    async fn new(first_result: &str) -> Self {
        let arguments = json!({"summary": "the summary"});
        let (call, entry) = intent("three", call(CALL_ID, "checkpoint", arguments.clone()));
        let thread = Self::empty(/*from_step*/ false, entry, arguments).await;
        let mut items = vec![user("Fix the counter.")];
        items.extend(finished_step("one", "old", first_result));
        items.extend(finished_step(
            "two",
            "diff",
            "the diff the summary describes",
        ));
        items.push(call);
        thread.record(items).await;
        thread
    }

    /// A thread with no history, the setting on and `skel_from_step` as given.
    async fn empty(from_step: bool, entry: ToolJournalEntry, arguments: serde_json::Value) -> Self {
        let (sess, turn, events) =
            crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
                CodexAuth::from_api_key("Test API Key"),
                Vec::new(),
                move |config| {
                    config.model_context_window = Some(65_536);
                    config.model_auto_compact_token_limit = Some(TRIGGER);
                    config.features.enable(Feature::SkelCheckpoint).unwrap();
                    config
                        .features
                        .set_enabled(Feature::SkelFromStep, from_step)
                        .unwrap();
                    config.features.disable(Feature::TokenBudget).unwrap();
                },
            )
            .await;
        let step = sess
            .capture_step_context(turn, &CancellationToken::new())
            .await
            .expect("capture step");
        assert_eq!(checkpoint::trigger(&step), Some(TRIGGER));
        // A numbered line names a step, so a fallback leaves it.
        assert_eq!(
            checkpoint::stale_meter_trigger(&step),
            (!from_step).then_some(TRIGGER)
        );
        Self {
            sess,
            step,
            events,
            entry,
            payload: ToolPayload::Function {
                arguments: arguments.to_string(),
            },
        }
    }

    /// A thread under `skel_from_step`: the task, three finished steps
    /// numbered 1 to 3 and a `checkpoint` call as step 4 with no result yet.
    /// The instructions count as delivered, as on a thread that has run.
    async fn numbered(first_result: &str) -> Self {
        let arguments = json!({"summary": "the summary", "from_step": 2});
        let (call, entry) = intent("four", call(CALL_ID, "checkpoint", arguments.clone()));
        let thread = Self::empty(/*from_step*/ true, entry, arguments).await;
        let world_state = thread
            .sess
            .build_world_state_for_step(&thread.step, /*new_window*/ false)
            .await
            .expect("world state");
        let (_, baseline) = thread
            .sess
            .build_initial_context_with_world_state(&thread.step, &world_state)
            .await;
        // An earlier turn rendered the context the history is compared with.
        let mut reference = thread.step.to_turn_context_item();
        reference.turn_id = Some("an-earlier-turn".to_string());
        {
            let mut state = thread.sess.state.lock().await;
            state.history.set_world_state_baseline(baseline);
            state.history.set_reference_context_item(Some(reference));
        }
        let mut items = vec![user("Fix the counter.")];
        items.extend(numbered(1, finished_step("one", "first", first_result)));
        items.extend(numbered(
            2,
            finished_step("two", "old", "an early result the summary replaces"),
        ));
        items.extend(numbered(
            3,
            finished_step("three", "diff", "the diff the summary describes"),
        ));
        items.extend(numbered(4, [call]));
        thread.record(items).await;
        thread
    }

    async fn record(&self, mut items: Vec<ResponseItemEnvelope>) {
        // A recorded item has its ID, so an install has none to hand out.
        for envelope in &mut items {
            self.sess
                .assign_missing_response_item_id(&mut envelope.item);
        }
        let mut state = self.sess.state.lock().await;
        state
            .history
            .record_annotated_items(&mut items, TruncationPolicy::Tokens(100_000));
    }

    /// The server counted the history as it is now at `tokens`.
    async fn report_usage(&self, tokens: i64) {
        let mut state = self.sess.state.lock().await;
        let covered = state.history.annotated_items().len();
        let usage = TokenUsage {
            total_tokens: tokens,
            ..Default::default()
        };
        let info = TokenUsageInfo::new_or_append(
            &None, &usage, /*includes_reasoning*/ true, /*model_context_window*/ None,
        );
        state
            .history
            .set_token_info_with_boundary(Some(info), covered);
    }

    async fn prepare(&self, summary: &str) -> String {
        self.prepare_from(summary, /*from_step*/ None).await
    }

    async fn prepare_from(&self, summary: &str, from_step: Option<u32>) -> String {
        let (sess, step) = (&self.sess, &self.step);
        checkpoint::prepare(sess, step, CALL_ID, &self.payload, summary, from_step).await
    }

    /// The model calls `checkpoint` again as the step numbered `number`.
    async fn call_again_numbered(self, step: &str, number: u32) -> Self {
        let arguments = json!({"summary": "the summary"});
        let (again, entry) = intent(step, call(CALL_ID, "checkpoint", arguments));
        self.record(numbered(number, [again]).to_vec()).await;
        Self { entry, ..self }
    }

    /// Record the call's result as the turn loop does under `skel_from_step`.
    async fn record_numbered_result(&self, text: &str, number: u32) {
        let item = FunctionToolOutput::from_text(text.to_string(), Some(true))
            .to_response_item(CALL_ID, &self.payload)
            .into();
        let result = numbered(number, [outcome(&self.entry, item)]);
        self.record(result.to_vec()).await;
    }

    /// The model calls `checkpoint` again, in a new step, under the same call
    /// ID, as a provider may repeat one.
    async fn call_again(self, step: &str) -> Self {
        let arguments = json!({"summary": "the summary"});
        let (again, entry) = intent(step, call(CALL_ID, "checkpoint", arguments));
        self.record(vec![again]).await;
        Self { entry, ..self }
    }

    /// Record the call's result as the turn loop does, with `text`.
    async fn record_result(&self, text: &str) {
        let item = FunctionToolOutput::from_text(text.to_string(), Some(true))
            .to_response_item(CALL_ID, &self.payload)
            .into();
        self.record(vec![outcome(&self.entry, item)]).await;
    }

    async fn install(&self) -> bool {
        checkpoint::install_pending(&self.sess, &self.step, &CancellationToken::new())
            .await
            .expect("install")
    }

    async fn history(&self) -> Vec<ResponseItemEnvelope> {
        self.sess.clone_history().await.annotated_items().to_vec()
    }

    /// Whether an item in history holds `text`.
    async fn holds(&self, text: &str) -> bool {
        let history = self.history().await;
        history.iter().any(|envelope| {
            let item = serde_json::to_string(&envelope.item).expect("an item");
            item.contains(text)
        })
    }

    /// The call IDs of every call and result in history, in order.
    async fn call_ids(&self) -> Vec<String> {
        self.history()
            .await
            .iter()
            .filter_map(|envelope| match &envelope.item {
                ResponseItem::FunctionCall { call_id, .. } => Some(format!("call {call_id}")),
                ResponseItem::FunctionCallOutput { call_id, .. } => {
                    Some(format!("result {}", call_id.as_deref().unwrap_or_default()))
                }
                _ => None,
            })
            .collect()
    }

    /// The kinds of the compaction items completed so far.
    fn installs(&self) -> Vec<Option<ContextCompactionKind>> {
        let mut kinds = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if let EventMsg::ItemCompleted(completed) = event.msg
                && let TurnItem::ContextCompaction(item) = completed.item
            {
                kinds.push(item.kind);
            }
        }
        kinds
    }
}

const FULL: [&str; 5] = [
    "call old",
    "result old",
    "call diff",
    "result diff",
    "call ckpt",
];

fn reading_of(text: &str) -> i64 {
    let (_, reading) = text.rsplit_once("context: ").expect("a reading");
    let (used, _) = reading.split_once(" of ").expect("tokens in use");
    used.replace(',', "").parse().expect("a number")
}

#[tokio::test]
async fn an_accepted_checkpoint_installs_the_view_it_measured() {
    let thread = Thread::new("an early result the summary replaces").await;
    let text = thread.prepare("the summary").await;
    assert!(
        text.starts_with("checkpoint accepted: your summary in this call replaces"),
        "{text}"
    );
    // The handler changes nothing. The view waits on the turn.
    assert_eq!(thread.call_ids().await, FULL);
    assert!(thread.installs().is_empty());

    thread.record_result(&text).await;
    assert!(thread.install().await);

    // The step before the call stays whole, with the call and its result last.
    assert_eq!(
        thread.call_ids().await,
        ["call diff", "result diff", "call ckpt", "result ckpt"]
    );
    let history = thread.history().await;
    let texts = format!("{history:?}");
    assert!(texts.contains("Fix the counter."));
    assert!(texts.contains("the diff the summary describes"));
    assert!(!texts.contains("an early result the summary replaces"));
    // The summary is the call's argument and appears nowhere else.
    assert_eq!(texts.matches("the summary\\\"").count(), 1, "{texts}");

    // The reading in the result is the count the next step's meter starts from.
    assert_eq!(reading_of(&text), thread.sess.get_total_token_usage().await);
    assert_eq!(thread.installs(), [Some(ContextCompactionKind::Checkpoint)]);
    // Nothing is left to install.
    assert!(!thread.install().await);
}

#[tokio::test]
async fn another_item_after_the_call_drops_the_view() {
    for late_first in [true, false] {
        let thread = Thread::new("an early result the summary replaces").await;
        let text = thread.prepare("the summary").await;
        assert!(text.starts_with("checkpoint accepted"), "{text}");
        let late = user("A late instruction.");
        if late_first {
            // Recorded in place of the result, at the length the install expects.
            thread.record(vec![late]).await;
        } else {
            thread.record_result(&text).await;
            thread.record(vec![late]).await;
        }
        let before = thread.history().await;

        assert!(!thread.install().await);
        assert_eq!(thread.history().await, before);
        assert!(thread.installs().is_empty());
        // The view went with the failed install and never comes back.
        assert!(!thread.install().await);
    }
}

/// The install compares the history and replaces it under one lock. With two, an item recorded
/// between them would be gone. This records one at each point where the install waits for the
/// history: the lock is fair, so whoever asks for it next has it next.
#[tokio::test]
#[expect(
    clippy::await_holding_invalid_type,
    reason = "the test decides who has the history's lock next"
)]
async fn an_item_recorded_at_any_point_of_the_install_is_kept() {
    let mut outcomes = Vec::new();
    for point in 0.. {
        let thread = Thread::new("an early result the summary replaces").await;
        let text = thread.prepare("the summary").await;
        thread.record_result(&text).await;
        let state = &thread.sess.state;
        let mut held = state.lock().await;
        let mut install = Box::pin(thread.install());
        let mut record = Box::pin(thread.record(vec![user("A late instruction.")]));
        let mut passed = 0;
        let installed = loop {
            // Until it waits for the history, or is done without it.
            let waits = tokio::time::timeout(std::time::Duration::from_millis(20), &mut install);
            if waits.await.is_ok() {
                break None;
            }
            if passed == point {
                assert!(futures::poll!(&mut record).is_pending());
                drop(held);
                let (installed, ()) = tokio::join!(&mut install, &mut record);
                break Some(installed);
            }
            // Let it through once, and take the lock back right after.
            let mut next = Box::pin(state.lock());
            assert!(futures::poll!(&mut next).is_pending());
            drop(held);
            held = tokio::select! {
                biased;
                _ = &mut install => break None,
                next = &mut next => next,
            };
            passed += 1;
        };
        let Some(installed) = installed else {
            break;
        };
        let texts = format!("{:?}", thread.history().await);
        assert!(
            texts.contains("A late instruction."),
            "lost at point {point}, installed: {installed}"
        );
        outcomes.push(installed);
    }
    assert!(outcomes.contains(&true), "{outcomes:?}");
}

#[tokio::test]
async fn a_result_recorded_with_other_text_drops_the_view() {
    let thread = Thread::new("an early result the summary replaces").await;
    let text = thread.prepare("the summary").await;
    thread.record_result(&format!("{text} ")).await;
    let before = thread.history().await;

    assert!(!thread.install().await);
    assert_eq!(thread.history().await, before);
    assert!(thread.installs().is_empty());
}

#[tokio::test]
async fn an_interrupted_turn_installs_nothing_then_or_later() {
    let thread = Thread::new("an early result the summary replaces").await;
    let text = thread.prepare("the summary").await;
    thread.record_result(&text).await;
    let before = thread.history().await;

    let interrupted = CancellationToken::new();
    interrupted.cancel();
    let installed = checkpoint::install_pending(&thread.sess, &thread.step, &interrupted)
        .await
        .expect("install");
    assert!(!installed);
    assert_eq!(thread.history().await, before);

    // The next step of the same turn finds no view either.
    assert!(!thread.install().await);
    assert_eq!(thread.history().await, before);
    assert!(thread.installs().is_empty());
}

#[tokio::test]
async fn a_rejected_checkpoint_leaves_nothing_to_install() {
    // An empty summary.
    let thread = Thread::new("an early result the summary replaces").await;
    let text = thread.prepare(" \n").await;
    assert_eq!(
        text,
        "checkpoint rejected: the summary is empty. Write the summary in the `summary` argument."
    );
    thread.record_result(&text).await;
    assert!(!thread.install().await);

    // The step before the call stays whole, and alone it is over the mark.
    let large = "large line\n".repeat(9_000);
    let thread = Thread::new("an early result the summary replaces").await;
    thread
        .record(finished_step("large", "large", &large).to_vec())
        .await;
    let thread = thread.call_again("again").await;
    let text = thread.prepare("the summary").await;
    assert!(
        text.starts_with("checkpoint rejected: the new view would be ")
            && text.contains("over the 20,000-token target")
            && !text.contains("Do not call checkpoint again"),
        "{text}"
    );
    let before = thread.history().await;
    thread.record_result(&text).await;
    assert!(!thread.install().await);
    assert_eq!(thread.history().await.len(), before.len() + 1);
    assert!(thread.installs().is_empty());
}

#[tokio::test]
async fn a_second_attempt_keeps_the_work_and_not_the_rejected_call() {
    let thread = Thread::new("an early result the summary replaces").await;
    let rejected = thread.prepare(" ").await;
    assert!(rejected.starts_with("checkpoint rejected"), "{rejected}");
    thread.record_result(&rejected).await;
    assert!(!thread.install().await);

    // The rejected call is a complete step. It must not stand in for the
    // step the summary describes.
    let thread = thread.call_again("four").await;
    let text = thread.prepare("the summary").await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    thread.record_result(&text).await;
    assert!(thread.install().await);
    assert_eq!(
        thread.call_ids().await,
        ["call diff", "result diff", "call ckpt", "result ckpt"]
    );
    let texts = format!("{:?}", thread.history().await);
    assert!(texts.contains("the diff the summary describes"));
    assert!(!texts.contains("checkpoint rejected"));
    assert_eq!(reading_of(&text), thread.sess.get_total_token_usage().await);
}

/// What a fallback leaves for a later view to keep as an older record.
fn earlier_summary(text: &str) -> ResponseItemEnvelope {
    user(&format!("{}\n{text}", crate::compact::SUMMARY_PREFIX))
}

/// The server's count decides when the next cue comes. So an extra stays only
/// if the view is under the mark with everything that the server counts beyond
/// Skel's estimate, and the call is accepted either way.
#[tokio::test]
async fn an_extra_is_held_to_the_count_of_the_server() {
    for (gap, kept) in [(0, true), (10_000, true), (19_900, false), (30_000, false)] {
        let early = "an early result the summary replaces\n".repeat(3_000);
        let thread = Thread::new(&early).await;
        {
            let mut state = thread.sess.state.lock().await;
            let mut items = state.history.annotated_items().to_vec();
            items.insert(1, earlier_summary("what the first steps did"));
            state.history.replace_annotated(items);
        }
        let history = thread.sess.clone_history().await;
        let estimate = crate::compact_shrink::estimate_view(
            history.annotated_items(),
            &thread.sess.get_base_instructions().await,
            &history.file_audio_durations,
        );
        thread.report_usage(estimate + gap).await;

        let text = thread.prepare("the summary").await;
        assert!(text.starts_with("checkpoint accepted"), "{gap}: {text}");
        thread.record_result(&text).await;
        assert!(thread.install().await);
        assert_eq!(
            thread.holds("what the first steps did").await,
            kept,
            "{gap}"
        );
        assert!(!thread.holds("an early result the summary replaces").await);
    }
}

/// Several calls in a row. The first drops the work it describes. From then on
/// all that is older are the summaries a view keeps, so a call has nothing to
/// replace and the summaries stay, also when text or reasoning came with it.
#[tokio::test]
async fn repeated_calls_do_not_drop_the_summaries_kept_as_extras() {
    let nothing_older = format!("checkpoint rejected: {}", checkpoint::NOTHING_OLDER);
    for preamble in [
        None,
        Some(json!({"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": "I will checkpoint now."}]})),
        Some(json!({"type": "reasoning", "summary": [], "encrypted_content": "opaque"})),
    ] {
        let early = "an early result the summary replaces\n".repeat(3_000);
        let mut thread = Thread::new(&early).await;
        {
            let mut state = thread.sess.state.lock().await;
            let mut items = state.history.annotated_items().to_vec();
            items.insert(1, earlier_summary("what the first steps did"));
            state.history.replace_annotated(items);
        }
        let mut accepted = 0;
        for attempt in 0..6 {
            if attempt > 0 {
                if let Some(preamble) = &preamble {
                    let preamble = ResponseItemEnvelope::new(item(preamble.clone()));
                    thread.record(vec![preamble]).await;
                }
                thread = thread.call_again(&format!("again-{attempt}")).await;
            }
            let text = thread.prepare("the summary").await;
            thread.record_result(&text).await;
            let installed = thread.install().await;
            assert_eq!(installed, text.starts_with("checkpoint accepted"), "{text}");
            accepted += usize::from(installed);
            // The second call drops the step that the first one kept.
            assert_eq!(installed, attempt < 2, "{attempt}: {text}");
            assert!(installed || text == nothing_older, "{text}");
            assert!(thread.holds("what the first steps did").await, "{attempt}");
        }
        assert_eq!(accepted, 2);
        assert_eq!(thread.installs().len(), 2);

        // Work in between is something to replace again.
        for step in ["more", "even-more"] {
            thread
                .record(finished_step(step, step, "more work").to_vec())
                .await;
        }
        let thread = thread.call_again("last").await;
        let text = thread.prepare("the summary").await;
        assert!(text.starts_with("checkpoint accepted"), "{text}");
        thread.record_result(&text).await;
        assert!(thread.install().await);
        assert!(thread.holds("what the first steps did").await);
    }
}

/// With little to replace, the view can come out larger than the history: the
/// instructions are rendered again and the older records are marked. Far under
/// the mark that must not cost the records.
#[tokio::test]
async fn a_small_history_keeps_its_earlier_summaries() {
    let thread = Thread::new("an early result the summary replaces").await;
    {
        let mut state = thread.sess.state.lock().await;
        let mut items = state.history.annotated_items().to_vec();
        items.insert(1, earlier_summary("what the first steps did"));
        state.history.replace_annotated(items);
    }
    let before = thread.sess.get_total_token_usage().await;
    let text = thread.prepare("the summary").await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    assert!(reading_of(&text) > before, "{text}");
    thread.record_result(&text).await;
    assert!(thread.install().await);
    assert!(thread.holds("what the first steps did").await);
    assert!(!thread.holds("an early result the summary replaces").await);
}

#[tokio::test]
async fn a_second_attempt_after_the_only_work_has_nothing_older() {
    let thread = Thread::new("unused").await;
    let work = finished_step("work", "diff", "the diff");
    let (first, entry) = intent(
        "first",
        call(CALL_ID, "checkpoint", json!({"summary": "the summary"})),
    );
    {
        let mut state = thread.sess.state.lock().await;
        let mut items = vec![user("Fix the counter.")];
        items.extend(work);
        items.push(first);
        state.history.replace_annotated(items);
    }
    let thread = Thread { entry, ..thread };
    let nothing_older = "checkpoint rejected: nothing older than the last two steps exists to \
                         replace. Continue the task.";
    let rejected = thread.prepare("the summary").await;
    assert_eq!(rejected, nothing_older);
    thread.record_result(&rejected).await;

    // Dropping only the rejected attempt is not a replacement either.
    let thread = thread.call_again("second").await;
    assert_eq!(thread.prepare("the summary").await, nothing_older);
    assert!(!thread.install().await);
}

#[tokio::test]
async fn text_sent_with_the_call_is_not_something_to_replace() {
    for preamble in [
        json!({"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": "I will checkpoint now."}]}),
        json!({"type": "reasoning", "summary": [], "encrypted_content": "opaque"}),
    ] {
        let thread = Thread::new("unused").await;
        let (first, entry) = intent(
            "only",
            call(CALL_ID, "checkpoint", json!({"summary": "the summary"})),
        );
        {
            let mut state = thread.sess.state.lock().await;
            state.history.replace_annotated(vec![
                user("Fix the counter."),
                ResponseItemEnvelope::new(item(preamble)),
                first,
            ]);
        }
        let thread = Thread { entry, ..thread };
        assert_eq!(
            thread.prepare("the summary").await,
            "checkpoint rejected: nothing older than the last two steps exists to replace. \
             Continue the task."
        );
        assert!(!thread.install().await);
    }
}

#[tokio::test]
async fn a_checkpoint_with_nothing_older_is_rejected() {
    let thread = Thread::new("unused").await;
    // Start over with only the task and the call.
    let (first, entry) = intent(
        "only",
        call(CALL_ID, "checkpoint", json!({"summary": "the summary"})),
    );
    {
        let mut state = thread.sess.state.lock().await;
        state
            .history
            .replace_annotated(vec![user("Fix the counter."), first]);
    }
    let thread = Thread { entry, ..thread };
    assert_eq!(
        thread.prepare("the summary").await,
        "checkpoint rejected: nothing older than the last two steps exists to replace. \
         Continue the task."
    );
    assert!(!thread.install().await);
}

#[tokio::test]
async fn a_thread_that_cannot_compact_refuses_the_tool() {
    let thread = Thread::new("an early result the summary replaces").await;
    thread
        .sess
        .services
        .thread_extension_data
        .insert(crate::compact::AutoCompactionDisabled);
    let text = thread.prepare("the summary").await;
    assert!(
        text.starts_with("checkpoint rejected: context replacement is disabled for this thread."),
        "{text}"
    );
    assert!(!thread.install().await);
}

const NUMBERED: [&str; 7] = [
    "call first",
    "result first",
    "call old",
    "result old",
    "call diff",
    "result diff",
    "call ckpt",
];

#[tokio::test]
async fn a_checkpoint_from_a_step_keeps_what_came_before_as_recorded() {
    let thread = Thread::numbered("a result from before the named step").await;
    assert_eq!(
        checkpoint::next_step_number(&thread.sess, &thread.step).await,
        Some(5)
    );
    let before = thread.history().await;
    let reference = thread.sess.clone_history().await.reference_context_item();
    let text = thread.prepare_from("the summary", Some(2)).await;
    assert!(
        text.starts_with(
            "checkpoint accepted: your summary in this call replaces the conversation from \
             step 2 on, and earlier steps stay; continue from its next step. context: "
        ),
        "{text}"
    );
    // The reading ends with the number of the call's own step.
    assert!(text.ends_with(", step 4"), "{text}");
    assert_eq!(thread.call_ids().await, NUMBERED);

    thread.record_numbered_result(&text, 4).await;
    assert!(thread.install().await);

    // The task and step 1 are the records they were, so a request built from
    // them starts with the same items. Nothing was rendered again: the view
    // holds them, the step before the call, and the call with its result.
    let after = thread.history().await;
    assert_eq!(after[..3], before[..3]);
    assert_eq!(after.len(), 7);
    assert_eq!(
        thread.call_ids().await,
        [
            "call first",
            "result first",
            "call diff",
            "result diff",
            "call ckpt",
            "result ckpt"
        ]
    );
    let texts = format!("{after:?}");
    assert!(texts.contains("a result from before the named step"));
    assert!(!texts.contains("an early result the summary replaces"));
    // What the next step's context is compared against did not move.
    assert_eq!(
        thread.sess.clone_history().await.reference_context_item(),
        reference
    );
    assert_eq!(reading_of(&text), thread.sess.get_total_token_usage().await);
    assert_eq!(thread.installs(), [Some(ContextCompactionKind::Checkpoint)]);

    // A second checkpoint over that view. Step 2 is gone, so it names
    // nothing. Step 3 is still step 3, though it is now the second step.
    thread
        .record(numbered(5, finished_step("five", "more", "more work")).to_vec())
        .await;
    assert_eq!(
        checkpoint::next_step_number(&thread.sess, &thread.step).await,
        Some(6)
    );
    let thread = thread.call_again_numbered("six", 6).await;
    assert_eq!(
        thread.prepare_from("the summary", Some(2)).await,
        "checkpoint rejected: no step 2 is in the context. Name a step from a context reading \
         that is still there, or leave from_step out."
    );
    let before = thread.history().await;
    let text = thread.prepare_from("the summary", Some(3)).await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    assert!(text.ends_with(", step 6"), "{text}");
    thread.record_numbered_result(&text, 6).await;
    assert!(thread.install().await);
    let after = thread.history().await;
    assert_eq!(after[..3], before[..3]);
    assert_eq!(
        thread.call_ids().await,
        [
            "call first",
            "result first",
            "call more",
            "result more",
            "call ckpt",
            "result ckpt"
        ]
    );
    assert_eq!(reading_of(&text), thread.sess.get_total_token_usage().await);
}

/// After a fallback the summary stands behind the step that was kept, and is all that is left of
/// the steps before it.
#[tokio::test]
async fn a_checkpoint_from_the_step_a_fallback_kept_leaves_its_summary() {
    let thread = Thread::numbered("unused").await;
    let summary = format!(
        "{}\nwhat the first steps did",
        crate::compact::SUMMARY_PREFIX
    );
    {
        let mut state = thread.sess.state.lock().await;
        let mut items = state.history.annotated_items().to_vec();
        // The task, then step 2, which the fallback kept, its summary, step 3 and the call.
        items.drain(1..3);
        items.insert(3, user(&summary));
        let baseline = state.history.world_state_baseline().cloned();
        let reference = state.history.reference_context_item();
        state.history.replace_annotated(items);
        state
            .history
            .set_world_state_baseline(baseline.expect("a baseline"));
        state.history.set_reference_context_item(reference);
    }
    let text = thread.prepare_from("the summary", Some(2)).await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    thread.record_numbered_result(&text, 4).await;
    assert!(thread.install().await);
    let texts = format!("{:?}", thread.history().await);
    assert!(texts.contains("what the first steps did"), "{texts}");
    assert!(!texts.contains("an early result the summary replaces"));
    assert_eq!(
        thread.call_ids().await,
        ["call diff", "result diff", "call ckpt", "result ckpt"]
    );

    // A call that names no step replaces it with everything else.
    let thread = thread.call_again_numbered("five", 5).await;
    thread
        .record_numbered_result("checkpoint rejected: no", 5)
        .await;
    thread
        .record(numbered(6, finished_step("six", "more", "more work")).to_vec())
        .await;
    let thread = thread.call_again_numbered("seven", 7).await;
    // The summary alone is nothing that a call from a step could replace.
    let text = thread.prepare_from("the summary", Some(6)).await;
    assert!(
        text.starts_with("checkpoint rejected: nothing from step 6"),
        "{text}"
    );
    let text = thread.prepare("the summary").await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    thread.record_numbered_result(&text, 7).await;
    assert!(thread.install().await);
    let texts = format!("{:?}", thread.history().await);
    assert!(!texts.contains("what the first steps did"), "{texts}");
}

#[tokio::test]
async fn a_step_that_cannot_start_a_replacement_is_rejected() {
    let thread = Thread::numbered("a result from before the named step").await;
    // No step has the number.
    for missing in [0, 5, 40] {
        assert_eq!(
            thread.prepare_from("the summary", Some(missing)).await,
            format!(
                "checkpoint rejected: no step {missing} is in the context. Name a step from a \
                 context reading that is still there, or leave from_step out."
            )
        );
    }
    // The step before the call and the call itself stay whole, so nothing
    // from either of them on can be replaced.
    for kept in [3, 4] {
        assert_eq!(
            thread.prepare_from("the summary", Some(kept)).await,
            format!(
                "checkpoint rejected: nothing from step {kept} on is older than the last two \
                 steps, which stay. Name an earlier step, or continue the task."
            )
        );
    }
    assert!(!thread.install().await);
    assert_eq!(thread.call_ids().await, NUMBERED);

    // Naming the first step replaces as much as a call without the argument.
    let text = thread.prepare_from("the summary", Some(1)).await;
    assert!(text.starts_with("checkpoint accepted"), "{text}");
    thread.record_numbered_result(&text, 4).await;
    assert!(thread.install().await);
    assert_eq!(
        thread.call_ids().await,
        ["call diff", "result diff", "call ckpt", "result ckpt"]
    );
}

#[tokio::test]
async fn steps_kept_before_the_named_step_count_toward_the_target() {
    let large = "large line\n".repeat(9_000);
    let thread = Thread::numbered(&large).await;
    let text = thread.prepare_from("the summary", Some(2)).await;
    assert!(
        text.starts_with("checkpoint rejected: the new view would be ")
            && text.ends_with(
                "over the 20,000-token target. The steps before step 2 stay whole. Name an \
                 earlier step, or leave from_step out."
            ),
        "{text}"
    );
    assert!(!thread.install().await);

    // An earlier step, or none, fits.
    for from_step in [Some(1), None] {
        let text = thread.prepare_from("the summary", from_step).await;
        assert!(text.starts_with("checkpoint accepted"), "{text}");
    }
}

#[tokio::test]
async fn from_step_needs_its_setting_and_numbered_steps() {
    // With the setting off no step has a number and the argument is refused.
    let thread = Thread::new("an early result the summary replaces").await;
    assert_eq!(
        checkpoint::next_step_number(&thread.sess, &thread.step).await,
        None
    );
    assert_eq!(
        thread.prepare_from("the summary", Some(1)).await,
        "checkpoint rejected: from_step is not available on this thread. Call checkpoint \
         without it."
    );
    assert!(!thread.install().await);
    // The call still works as it did.
    let text = thread.prepare("the summary").await;
    assert!(!text.contains(", step "), "{text}");
    thread.record_result(&text).await;
    assert!(thread.install().await);
}
