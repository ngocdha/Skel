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
        let (sess, turn, events) =
            crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
                CodexAuth::from_api_key("Test API Key"),
                Vec::new(),
                |config| {
                    config.model_context_window = Some(65_536);
                    config.model_auto_compact_token_limit = Some(TRIGGER);
                    config.features.enable(Feature::SkelCheckpoint).unwrap();
                    config.features.disable(Feature::TokenBudget).unwrap();
                },
            )
            .await;
        let step = sess
            .capture_step_context(turn, &CancellationToken::new())
            .await
            .expect("capture step");
        assert_eq!(checkpoint::trigger(&step), Some(TRIGGER));
        let arguments = json!({"summary": "the summary"});
        let (call, entry) = intent("three", call(CALL_ID, "checkpoint", arguments.clone()));
        let thread = Self {
            sess,
            step,
            events,
            entry,
            payload: ToolPayload::Function {
                arguments: arguments.to_string(),
            },
        };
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

    async fn record(&self, mut items: Vec<ResponseItemEnvelope>) {
        let mut state = self.sess.state.lock().await;
        state
            .history
            .record_annotated_items(&mut items, TruncationPolicy::Tokens(100_000));
    }

    async fn prepare(&self, summary: &str) -> String {
        checkpoint::prepare(&self.sess, &self.step, CALL_ID, &self.payload, summary).await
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
