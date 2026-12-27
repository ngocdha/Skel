//! Skel's `skel_checkpoint` setting: a `checkpoint` tool the model calls to
//! replace older context with its own summary, and a context meter on the
//! last tool result of every step.
//!
//! Under `skel_from_step` every journaled step also has a number, which the
//! meter shows, and the call can name one in `from_step`. The steps before
//! it then stay as recorded, so the request still starts with the same
//! items, and only the steps from it on are replaced.
//!
//! The handler builds and checks the replacement view once, while its call is
//! in history and its result is not. The turn loop installs that same view
//! after the result is written, and only if history grew by exactly that
//! result. Anything else drops the view and the thread keeps its full history.

use std::sync::Arc;

use codex_features::Feature;
use codex_history::ResponseItemEnvelope;
use codex_history::ToolJournalEntry;
use codex_history::ToolJournalScan;
use codex_protocol::config_types::AutoCompactTokenLimitScope;
use codex_protocol::error::CodexErr;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::items::ContextCompactionItem;
use codex_protocol::items::ContextCompactionKind;
use codex_protocol::items::TurnItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::TurnContextItem;
use tokio_util::sync::CancellationToken;
use tracing::info;
use tracing::warn;

use crate::compact::assemble_compaction_history;
use crate::compact::build_checkpoint_history;
use crate::compact::render_compaction_context;
use crate::compact_extras::Extras;
use crate::compact_shrink::ShrinkLimits;
use crate::compact_shrink::estimate_view;
use crate::context::world_state::WorldStateSnapshot;
use crate::context_manager::ContextManager;
use crate::context_manager::estimate_item_token_count_with_audio;
use crate::session::CompactedHistoryInstallation;
use crate::session::FileAudioDurations;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;

pub(crate) const CHECKPOINT_TOOL_NAME: &str = "checkpoint";

/// How the result of every accepted call starts. A resumed thread tells an
/// accepted call from a rejected one by these words.
const ACCEPTED_PREFIX: &str = "checkpoint accepted:";

/// What an accepted call's result says before its reading.
const ACCEPTED: &str = "checkpoint accepted: your summary in this call replaces the earlier \
                        conversation; continue from its next step.";

/// The whole result of an accepted call that a later view keeps. Its reading is
/// stale by then, and the next step it points to may be too.
const OLDER_ACCEPTED: &str = "checkpoint accepted: an older record, kept as written. Later records \
                              and later user messages override it; its open items, running \
                              commands and next step may be out of date.";

/// The same for a call that named `from_step`.
fn accepted_from(number: u32) -> String {
    format!(
        "{ACCEPTED_PREFIX} your summary in this call replaces the conversation from step \
         {number} on, and earlier steps stay; continue from its next step."
    )
}

/// Every result of a refused group holds this sentence.
#[cfg(test)]
pub(crate) const NO_CALL_RAN: &str = "No call in this group ran.";

/// How every result of a group ends that was refused for an invalid call.
pub(crate) const RESEND: &str = "No call in this group ran. Correct the invalid call and resend.";

/// The whole result of a call that a message or an interrupt kept from
/// starting, as `ToolCallRuntime::aborted_before_dispatch` writes it.
const NOT_STARTED: &str = "aborted before dispatch";

/// The result of each call in a group that holds `checkpoint` and another
/// call. A checkpoint replaces everything before it, so it cannot share a
/// step with a call whose result it would have to summarize unseen.
pub(crate) const STANDALONE: &str = "checkpoint must be the only call in its step. No call in \
                                     this group ran. Resend the other calls first, then call \
                                     checkpoint alone.";

/// Why a call is rejected whose view would hold as much as the history does.
pub(crate) const NOTHING_OLDER: &str =
    "nothing older than the last two steps exists to replace. Continue the task.";

/// Ends a rejection the model cannot fix by calling again.
const DO_NOT_RETRY: &str =
    "Do not call checkpoint again in this task. Skel compacts on its own at the limit.";

/// The fallback's trigger, which the meter is stated against, when the
/// setting is on. The reading counts the whole request, so a limit scoped to
/// the tokens after the prefix has no meter and no checkpoint.
pub(crate) fn trigger(step: &StepContext) -> Option<i64> {
    let turn = &step.turn;
    (turn.config.features.enabled(Feature::SkelCheckpoint)
        && turn.config.model_auto_compact_token_limit_scope == AutoCompactTokenLimitScope::Total)
        .then(|| turn.model_info().auto_compact_token_limit())
        .flatten()
        .filter(|trigger| *trigger > 0)
}

/// Whether steps are numbered and `checkpoint` takes `from_step`.
pub(crate) fn numbers_steps(step: &StepContext) -> bool {
    let features = &step.turn.config.features;
    features.enabled(Feature::SkelCheckpoint) && features.enabled(Feature::SkelFromStep)
}

/// The number of the journaled step about to be recorded, under
/// `skel_from_step`. Every call and result of the step carries it, so a view
/// that drops other steps leaves it alone. The journal admits one step at a
/// time, so no other step can take the number in between.
pub(crate) async fn next_step_number(sess: &Session, step: &StepContext) -> Option<u32> {
    if !numbers_steps(step) {
        return None;
    }
    Some(sess.next_journal_step_number().await)
}

fn grouped(number: i64) -> String {
    let digits = number.max(0).to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn percent(used: i64, trigger: i64) -> i128 {
    (i128::from(used.max(0)) * 100 + i128::from(trigger) / 2) / i128::from(trigger.max(1))
}

/// The reading states tokens in use and never tokens remaining, which an
/// agent can read as an order to stop. `step` is the number of the step the
/// reading sits on, which a later `checkpoint` call can name in `from_step`.
pub(crate) fn meter_line(used: i64, trigger: i64, step: Option<u32>) -> String {
    let mut line = format!(
        "context: {} of {} tokens ({}%)",
        grouped(used),
        grouped(trigger),
        percent(used, trigger)
    );
    if let Some(step) = step {
        line.push_str(&format!(", step {step}"));
    }
    line
}

/// From this reading on, the meter also says what to do about it.
const CUE_PERCENT: i128 = 85;

/// The meter, with a cue to call `checkpoint` once the reading is high. The
/// description is read once, at the start of a task, and in live runs the
/// model mostly ignored the number in it. This line is in front of the model
/// at every step. The cue names the tool and never says to stop.
fn meter_line_with_cue(used: i64, trigger: i64, step: Option<u32>) -> String {
    let line = meter_line(used, trigger, step);
    if percent(used, trigger) >= CUE_PERCENT {
        format!("{line}. Past {CUE_PERCENT}%: call checkpoint.")
    } else {
        line
    }
}

/// The size `render` gives its item once the reading it is given is the
/// item's own size plus `rest`. A longer number can add a token, so render
/// and measure until the reading stops moving. It only grows, so it settles.
fn settle(
    rest: i64,
    audio: &FileAudioDurations,
    mut render: impl FnMut(i64) -> ResponseItem,
) -> (i64, ResponseItem) {
    let mut used = rest;
    let mut item = render(used);
    for _ in 0..8 {
        let measured = rest.saturating_add(estimate_item_token_count_with_audio(&item, audio));
        if measured == used {
            break;
        }
        used = measured;
        item = render(used);
    }
    (used, item)
}

fn is_tool_result(item: &ResponseItem) -> bool {
    matches!(
        item,
        ResponseItem::FunctionCallOutput { .. } | ResponseItem::CustomToolCallOutput { .. }
    )
}

pub(crate) fn with_trailing_line(mut item: ResponseItem, line: &str) -> ResponseItem {
    let (ResponseItem::FunctionCallOutput { output, .. }
    | ResponseItem::CustomToolCallOutput { output, .. }) = &mut item
    else {
        return item;
    };
    match &mut output.body {
        FunctionCallOutputBody::Text(text) => {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(line);
        }
        // An image or audio result gets the line as a trailing text part.
        FunctionCallOutputBody::ContentItems(parts) => {
            parts.push(FunctionCallOutputContentItem::InputText {
                text: line.to_string(),
            });
        }
    }
    item
}

/// Add the meter to the last tool result of a step, before it is recorded.
///
/// The first number is Skel's existing count, the provider's last reported
/// usage plus an estimate of what was added since, with this result and its
/// own line included. A result that history cuts when it records it reads
/// high for one step.
///
/// `cue` adds the words that ask for a checkpoint once the reading is high.
/// Leave it off where a call could not be accepted, and on the result of a
/// `checkpoint` call, which already says what became of it.
///
/// `number` is the step's number from [`next_step_number`], if it has one.
pub(crate) async fn append_meter(
    sess: &Session,
    step: &StepContext,
    item: &mut ResponseItem,
    cue: bool,
    number: Option<u32>,
) {
    let Some(trigger) = trigger(step) else {
        return;
    };
    if !is_tool_result(item) {
        return;
    }
    let rest = sess.get_total_token_usage().await;
    let original = item.clone();
    let line = if cue && sess.allows_auto_compaction() {
        meter_line_with_cue
    } else {
        meter_line
    };
    let (_, metered) = settle(rest, &FileAudioDurations::default(), |used| {
        with_trailing_line(original.clone(), &line(used, trigger, number))
    });
    *item = metered;
}

/// What history must look like for a built view to be installed.
#[derive(Clone)]
pub(crate) struct BuiltFrom {
    /// The rewrite generation and length of the history the view was built
    /// from, which then held the call and not its result.
    history_version: u64,
    len: usize,
    /// The result as the handler returned it, tagged as its journal outcome.
    result: ResponseItemEnvelope,
}

impl BuiltFrom {
    /// The recorded result, if `history` is what the view was built from plus
    /// exactly that result, with the same text byte for byte. Call this under
    /// the state lock that replaces the history: an item recorded in between
    /// would be dropped without a trace.
    ///
    /// The comparison is the journal's own, which the Stateright model in
    /// `codex-history` runs in every order of calls, crashes and resumes.
    /// The rewrite generation is checked here, since only a live history has
    /// one.
    fn recorded_result(&self, history: &ContextManager) -> Option<ResponseItemEnvelope> {
        if history.history_version() != self.history_version {
            return None;
        }
        ToolJournalEntry::recorded_result(history.annotated_items(), self.len, &self.result)
            .cloned()
    }
}

/// The view an accepted `checkpoint` call asked for, kept on the turn until
/// the turn loop installs or drops it.
#[derive(Clone)]
pub(crate) struct PendingCheckpoint {
    call_id: String,
    built_from: BuiltFrom,
    view: Vec<ResponseItemEnvelope>,
    /// Where the call's result sits in `view`.
    result_index: usize,
    world_state_baseline: WorldStateSnapshot,
    reference_context_item: TurnContextItem,
}

impl PendingCheckpoint {
    /// The view to install over `history`, or `None` if history is no longer
    /// what the view was built from plus the call's result. The recorded
    /// result takes the place of the handler's copy: recording stamped it
    /// with a sequence and an ID, and installing the copy would stamp it
    /// again as a new item.
    pub(crate) fn view_over(&self, history: &ContextManager) -> Option<Vec<ResponseItemEnvelope>> {
        let recorded = self.built_from.recorded_result(history)?;
        let mut view = self.view.clone();
        *view.get_mut(self.result_index)? = recorded;
        Some(view)
    }
}

/// Whether `item` is the result of the call whose view is waiting on this
/// turn. That result already ends with the reading of the new view.
pub(crate) fn is_pending_result(step: &StepContext, item: &ResponseItem) -> bool {
    let ResponseItem::FunctionCallOutput {
        call_id: Some(call_id),
        ..
    } = item
    else {
        return false;
    };
    step.turn
        .extension_data
        .get::<PendingCheckpoint>()
        .is_some_and(|pending| &pending.call_id == call_id)
}

/// Drop a view that no install picked up, so a later step cannot install it.
pub(crate) fn clear_pending(step: &StepContext) {
    if step
        .turn
        .extension_data
        .remove::<PendingCheckpoint>()
        .is_some()
    {
        warn!("dropped a checkpoint that was never installed");
    }
}

/// Items a checkpoint can replace: what the model wrote, tool results and
/// earlier summaries. User messages and rendered context are kept or rendered
/// again, so they do not count.
fn is_replaceable(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::Message { role, .. } if role == "assistant" => true,
        ResponseItem::Message { .. } => crate::compact::is_summary_item(item),
        ResponseItem::AdditionalTools { .. } => false,
        _ => true,
    }
}

fn is_checkpoint_call(item: &ResponseItem) -> bool {
    matches!(
        item,
        ResponseItem::FunctionCall { name, namespace, .. }
            if name == CHECKPOINT_TOOL_NAME
                && namespace
                    .as_deref()
                    .is_none_or(|namespace| namespace.is_empty() || namespace == "functions")
    )
}

/// Whether the item at `position` is the result of an accepted `checkpoint`
/// call. A command can print the same words, so the call must be one.
pub(crate) fn is_accepted_checkpoint(items: &[ResponseItemEnvelope], position: usize) -> bool {
    let ResponseItem::FunctionCallOutput {
        call_id: Some(id),
        output,
        ..
    } = &items[position].item
    else {
        return false;
    };
    matches!(&output.body, FunctionCallOutputBody::Text(text) if text.starts_with(ACCEPTED_PREFIX))
        && items[..position]
            .iter()
            .rev()
            .map(|envelope| &envelope.item)
            .find(
                |item| matches!(item, ResponseItem::FunctionCall { call_id, .. } if call_id == id),
            )
            .is_some_and(is_checkpoint_call)
}

/// Whether the journaled step at the positions `group` is an accepted
/// `checkpoint` call, and so holds an earlier summary.
pub(crate) fn is_accepted_step(items: &[ResponseItemEnvelope], group: &[usize]) -> bool {
    matches!(group, [_, result] if is_accepted_checkpoint(items, *result))
}

/// Say on the result of an accepted `checkpoint` call that its summary is an
/// older record. The call itself, which holds the summary, cannot change.
pub(crate) fn mark_older_checkpoint(item: &mut ResponseItem) {
    if let ResponseItem::FunctionCallOutput { output, .. } = item {
        output.body = FunctionCallOutputBody::Text(OLDER_ACCEPTED.to_string());
    }
}

/// Whether the journaled step at the positions `group` ran nothing: a
/// `checkpoint` call that was not accepted, a call or a group that was refused,
/// or calls that a message or an interrupt kept from starting. Decided from
/// what is recorded, so a resumed thread agrees.
///
/// A refused call is marked on its result. Records from before that mark have
/// only their text. A file or a command can print the same words, so they
/// count only where Skel puts them: as the whole of a result, or at the end of
/// each in a group.
pub(crate) fn step_did_nothing(items: &[ResponseItemEnvelope], group: &[usize]) -> bool {
    let of = |position: &usize| &items[*position].item;
    let mut marks = group
        .iter()
        .filter(|position| is_tool_result(of(position)))
        .map(|position| &items[*position].metadata)
        .map(|metadata| metadata.as_ref().is_some_and(|metadata| metadata.not_run))
        .peekable();
    if marks.peek().is_some() && marks.all(|not_run| not_run) {
        return true;
    }
    let mut calls = Vec::new();
    let mut results = Vec::new();
    for item in group.iter().map(of) {
        match item {
            ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } => {
                results.push(output.body.to_text().unwrap_or_default());
            }
            item if is_tool_result(item) => return false,
            call => calls.push(call),
        }
    }
    if let [call] = calls.as_slice()
        && is_checkpoint_call(call)
    {
        return results
            .iter()
            .all(|text| !text.starts_with(ACCEPTED_PREFIX));
    }
    let refused = |text: &str| calls.len() > 1 && (text == STANDALONE || text.ends_with(RESEND));
    !results.is_empty()
        && results.iter().all(|text| {
            let text = without_meter(text);
            text == NOT_STARTED || refused(text)
        })
}

/// A result without the meter's line, which the last one of a step ends with.
fn without_meter(text: &str) -> &str {
    match text.rsplit_once('\n') {
        Some((result, line)) if is_meter_line(line) => result,
        _ => text,
    }
}

/// Whether `line` looks like a meter's, whatever its trigger. A resumed step is
/// told by this: the trigger its line was written against may have changed.
fn is_meter_line(line: &str) -> bool {
    line.starts_with("context: ") && line.contains(" tokens (")
}

/// Whether `line` is exactly what the meter writes against `trigger`. Output
/// that only looks like a reading is not Skel's to remove.
fn is_meter_line_of(line: &str, trigger: i64) -> bool {
    let reading = || {
        let (used, rest) = line.strip_prefix("context: ")?.split_once(" of ")?;
        let used = used.replace(',', "").parse().ok()?;
        let step = rest.split_once("%), step ").and_then(|(_, step)| {
            let digits = step.find(|c: char| !c.is_ascii_digit());
            step[..digits.unwrap_or(step.len())].parse().ok()
        });
        Some((used, step))
    };
    reading().is_some_and(|(used, step)| {
        line == meter_line(used, trigger, step) || line == meter_line_with_cue(used, trigger, step)
    })
}

/// The trigger in the readings a view keeps, if they are only stale once a
/// compaction has shrunk the request. A thread without a meter has none, and
/// under `skel_from_step` the line carries the number a later call can name.
pub(crate) fn stale_meter_trigger(step: &StepContext) -> Option<i64> {
    trigger(step).filter(|_| !numbers_steps(step))
}

/// Take back the meter's line from the steps of `view` that a fallback keeps.
/// Its reading, and its cue to call `checkpoint`, are false in a view that has
/// just shrunk. Only results from position `start` on are changed, and of each
/// step only the last, the one [`append_meter`] writes on.
pub(crate) fn strip_stale_meters(view: &mut [ResponseItemEnvelope], start: usize, trigger: i64) {
    let last: Vec<usize> = ToolJournalEntry::groups_newest_first(view)
        .filter_map(|group| {
            group
                .into_iter()
                .rfind(|&pos| is_tool_result(&view[pos].item))
        })
        .take_while(|&pos| pos >= start)
        .collect();
    for pos in last {
        strip_meter(&mut view[pos].item, trigger);
    }
}

/// Take back the line that [`with_trailing_line`] added to a tool result, if
/// it is the meter's against `trigger`.
///
/// A command can print such a line itself. Once the meter's own is gone the
/// printed one is last, and the next pass must not take it for the meter's, so
/// it is then left with a line end after it.
fn strip_meter(item: &mut ResponseItem, trigger: i64) {
    let (ResponseItem::FunctionCallOutput { output, .. }
    | ResponseItem::CustomToolCallOutput { output, .. }) = item
    else {
        return;
    };
    let protect = |text: &mut String| {
        if is_meter_line(text.rsplit('\n').next().unwrap_or_default()) {
            text.push('\n');
        }
    };
    match &mut output.body {
        FunctionCallOutputBody::Text(text) => {
            // On an empty result the line is the whole text.
            let (kept, line) = text.rsplit_once('\n').unwrap_or(("", text));
            if is_meter_line_of(line, trigger) {
                text.truncate(kept.len());
                protect(text);
            }
        }
        FunctionCallOutputBody::ContentItems(parts) => {
            if matches!(parts.last(), Some(FunctionCallOutputContentItem::InputText { text })
                if is_meter_line_of(text, trigger))
            {
                parts.pop();
                if let Some(FunctionCallOutputContentItem::InputText { text }) = parts.last_mut()
                    && !text.contains('\n')
                {
                    protect(text);
                }
            }
        }
    }
}

/// Text or reasoning the model sent with a step, recorded just before its calls.
fn is_step_preamble(item: &ResponseItem) -> bool {
    matches!(item, ResponseItem::Reasoning { .. })
        || matches!(item, ResponseItem::Message { role, .. } if role == "assistant")
}

/// Where a replacement from the step numbered `number` starts: at the text
/// or reasoning the model sent with that step, which goes with it. `None`
/// when the history holds no such step, as after a view that replaced it.
fn start_of_step(expected: &[ResponseItemEnvelope], number: u32) -> Option<usize> {
    let mut start = ToolJournalEntry::numbered_step(expected, number)?;
    while start > 0 && is_step_preamble(&expected[start - 1].item) {
        start -= 1;
    }
    Some(start)
}

/// The items a checkpoint over `expected` could replace from `start` on that
/// are older than what its view keeps whole: its own step, the step before it,
/// and the text or reasoning sent with the older of the two.
fn older_replaceable(expected: &[ResponseItemEnvelope], start: usize) -> CodexResult<Vec<usize>> {
    let journal = |reason: &'static str| {
        CodexErr::Fatal(format!("cannot safely compact tool journal: {reason}"))
    };
    let latest = ToolJournalEntry::latest_group(expected).map_err(journal)?;
    let before = crate::compact::checkpoint_step_before_latest(expected)?;
    let mut first = before
        .first()
        .or(latest.first())
        .copied()
        .unwrap_or(expected.len());
    while first > 0 && is_step_preamble(&expected[first - 1].item) {
        first -= 1;
    }
    Ok((start.min(first)..first)
        .filter(|&position| is_replaceable(&expected[position].item))
        // The summary of what came before a named step stays with it.
        .filter(|&position| {
            start == 0 || !crate::compact::is_summary_item(&expected[position].item)
        })
        .collect())
}

/// How many tokens the server counts for the current history beyond Skel's
/// estimate of it: dense text, and what the estimate leaves out, such as the
/// tool declarations. How much of it a smaller view would still carry is not
/// known, so a view with extras is charged all of it.
pub(crate) fn uncounted(reported: i64, estimate: i64) -> i64 {
    reported.saturating_sub(estimate).max(0)
}

/// Whether a checkpoint's view of `used` tokens has room for its extras. The
/// next cue follows the server's count, so by that count too the view must be
/// under the mark. Otherwise the extras would bring that cue closer.
pub(crate) fn extras_fit(used: i64, gap: i64, mark: i64) -> bool {
    used.saturating_add(gap) <= mark
}

/// A checkpoint's view with the call's own result in place.
struct MeasuredView {
    view: Vec<ResponseItemEnvelope>,
    /// Where the call's result sits in `view`.
    result_index: usize,
    result: ResponseItemEnvelope,
    /// The reading that `result` states, which is the size of `view`.
    used: i64,
}

fn result_item(call_id: &str, payload: &ToolPayload, text: String) -> ResponseItem {
    FunctionToolOutput::from_text(text, Some(true))
        .to_response_item(call_id, payload)
        .into()
}

fn rejected(reason: impl std::fmt::Display) -> String {
    format!("checkpoint rejected: {reason}")
}

/// Build and check the view for a `checkpoint` call. Returns the text of the
/// call's result: the acceptance with the new reading, or the reason the view
/// was rejected. A rejection leaves nothing behind.
///
/// The call has no side effect, so a failure inside it is a rejection too. A
/// fatal error would leave its step without a result, and the thread would
/// then refuse every later turn as if a command had been cut short.
///
/// `from_step` is the number of the first step to replace. Without it the
/// replacement starts at the start of the history.
pub(crate) async fn prepare(
    sess: &Session,
    step: &Arc<StepContext>,
    call_id: &str,
    payload: &ToolPayload,
    summary: &str,
    from_step: Option<u32>,
) -> String {
    match build_and_check(sess, step, call_id, payload, summary, from_step).await {
        Ok(text) => text,
        Err(err) => {
            warn!(error = %err, "checkpoint failed while building its view");
            rejected(format!("{err}. {DO_NOT_RETRY}"))
        }
    }
}

async fn build_and_check(
    sess: &Session,
    step: &Arc<StepContext>,
    call_id: &str,
    payload: &ToolPayload,
    summary: &str,
    from_step: Option<u32>,
) -> CodexResult<String> {
    if from_step.is_some() && !numbers_steps(step) {
        return Ok(rejected(
            "from_step is not available on this thread. Call checkpoint without it.",
        ));
    }
    if !sess.allows_auto_compaction() {
        return Ok(rejected(format!(
            "context replacement is disabled for this thread. {DO_NOT_RETRY}"
        )));
    }
    let Some((trigger, limits)) =
        trigger(step).and_then(|trigger| Some((trigger, ShrinkLimits::new(trigger)?)))
    else {
        return Ok(rejected(format!(
            "this thread has no context limit to measure against. {DO_NOT_RETRY}"
        )));
    };
    if summary.trim().is_empty() {
        return Ok(rejected(
            "the summary is empty. Write the summary in the `summary` argument.",
        ));
    }
    let history = sess.clone_history().await;
    let items = history.annotated_items();
    // The journal wrote this call before the handler ran. Call IDs can repeat
    // from step to step, so take the newest.
    let call = items
        .iter()
        .rev()
        .find_map(|envelope| match &envelope.item {
            ResponseItem::FunctionCall { call_id: id, .. } if id == call_id => {
                Some(envelope.metadata.as_ref())
            }
            _ => None,
        })
        .flatten();
    // The number of this call's own step, for the reading in its result.
    let number = call.and_then(|metadata| metadata.step_number);
    let Some(intent) = call.and_then(|metadata| metadata.tool_journal.as_deref()) else {
        return Ok(rejected(format!(
            "this thread keeps no tool journal, so a replacement cannot be checked. {DO_NOT_RETRY}"
        )));
    };
    // The loop tags the result only after the handler returns. An untagged
    // result is an unfinished step, which the builder and the resume check
    // both refuse.
    let tagged = |item: ResponseItem| -> CodexResult<ResponseItemEnvelope> {
        let outcome = intent.clone().into_outcome(&item).map_err(|reason| {
            CodexErr::Fatal(format!("cannot tag the checkpoint result: {reason}"))
        })?;
        let mut envelope = ResponseItemEnvelope::new(item);
        let metadata = envelope.metadata.get_or_insert_default();
        metadata.tool_journal = Some(Box::new(outcome));
        metadata.step_number = number;
        Ok(envelope)
    };
    let provisional = tagged(result_item(call_id, payload, ACCEPTED.to_string()))?;
    let outcome_entry = provisional
        .metadata
        .as_ref()
        .and_then(|metadata| metadata.tool_journal.clone());
    let mut expected = items.to_vec();
    expected.push(provisional);

    let start = match from_step {
        None => 0,
        Some(named) => match start_of_step(&expected, named) {
            Some(start) => start,
            None => {
                return Ok(rejected(format!(
                    "no step {named} is in the context. Name a step from a context reading \
                     that is still there, or leave from_step out."
                )));
            }
        },
    };
    let kept = build_checkpoint_history(&history, &expected, start, /*extras*/ None)?;
    let replaceable =
        |items: &[ResponseItemEnvelope]| items.iter().filter(|e| is_replaceable(&e.item)).count();
    let kept: Vec<_> = kept.into_values().collect();
    // The view always drops the text and reasoning sent with its own two
    // steps, and any attempt that did nothing. Those alone are not a reason
    // to replace the history.
    let older = older_replaceable(&expected, start)?;
    if older.is_empty() || replaceable(&kept) >= replaceable(&expected) {
        return Ok(rejected(match from_step {
            None => NOTHING_OLDER.to_string(),
            Some(named) => format!(
                "nothing from step {named} on is older than the last two steps, which stay. \
                 Name an earlier step, or continue the task."
            ),
        }));
    }

    let (rendered, world_state_baseline, reference_context_item) = if start == 0 {
        // Render the instructions again from the current state, as compaction does.
        let world_state = sess
            .build_world_state_for_step(step, /*new_window*/ true)
            .await?;
        let (prefix, context, baseline) = render_compaction_context(sess, step, &world_state).await;
        (
            Some((prefix, context)),
            baseline,
            step.to_turn_context_item(),
        )
    } else {
        // The kept steps come after the instructions as they were recorded.
        // Rendering them again would change the start of the request, which
        // is what `from_step` leaves alone. So what the history compares the
        // next step's context against stays as it is too.
        let Some(baseline) = history.world_state_baseline().cloned() else {
            return Ok(rejected(
                "from_step is not available on this thread. Call checkpoint without it.",
            ));
        };
        let reference = history
            .reference_context_item()
            .unwrap_or_else(|| step.to_turn_context_item());
        (None, baseline, reference)
    };

    let base_instructions = sess.get_base_instructions().await;
    let audio = &history.file_audio_durations;
    let accepted = from_step.map_or_else(|| ACCEPTED.to_string(), accepted_from);
    let measure = |kept: Vec<ResponseItemEnvelope>| -> CodexResult<MeasuredView> {
        let mut view = match &rendered {
            Some((prefix, context)) => {
                assemble_compaction_history(kept, prefix.clone(), context.clone())
            }
            None => kept,
        };
        let Some(result_index) = view.iter().rposition(|envelope| {
            envelope
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata.tool_journal == outcome_entry)
        }) else {
            return Err(CodexErr::Fatal(
                "checkpoint view lost the call's own result".to_string(),
            ));
        };
        // Measure the view with the meter's own count, this line included.
        let rest = estimate_view(&view, &base_instructions, audio).saturating_sub(
            estimate_item_token_count_with_audio(&view[result_index].item, audio),
        );
        let (used, item) = settle(rest, audio, |used| {
            result_item(
                call_id,
                payload,
                format!("{accepted} {}", meter_line(used, trigger, number)),
            )
        });
        let result = tagged(item)?;
        view[result_index] = result.clone();
        Ok(MeasuredView {
            view,
            result_index,
            result,
            used,
        })
    };
    // A view that holds every extra is used if it passes every check. Otherwise
    // the call is judged as if there were none.
    let before = estimate_view(&expected, &base_instructions, audio);
    let gap = uncounted(
        sess.get_total_token_usage().await,
        estimate_view(items, &base_instructions, audio),
    );
    let with_extras = (start == 0 && !numbers_steps(step))
        .then(|| build_checkpoint_history(&history, &expected, start, Some(Extras::new(trigger))))
        .and_then(Result::ok)
        .and_then(|kept| {
            let replaces = older.iter().any(|position| !kept.contains_key(position));
            Some((measure(kept.into_values().collect()).ok()?, replaces))
        })
        .filter(|(measured, _)| {
            extras_fit(measured.used, gap, limits.mark)
                && ToolJournalScan::check_replacement(&expected, &measured.view).is_ok()
        });
    // All that is older are the summaries that this view keeps. A call right
    // after another would otherwise be accepted for dropping them.
    if let Some((_, /*replaces*/ false)) = with_extras {
        return Ok(rejected(NOTHING_OLDER));
    }
    let with_extras = with_extras
        .map(|(measured, _)| measured)
        // In a history that is itself under the mark the call can free less than
        // the marks on the older records add. That is no reason to drop them.
        .filter(|measured| measured.used < before || before <= limits.mark);
    let MeasuredView {
        view,
        result_index,
        result,
        used,
    } = match with_extras {
        Some(measured) => measured,
        None => measure(kept)?,
    };
    if let Some(last) = expected.last_mut() {
        *last = result.clone();
    }

    if used > limits.mark {
        // What stays whatever the summary says: everything but the call that
        // holds the summary and the step before it.
        let steps: i64 = view
            .iter()
            .filter(|envelope| {
                envelope
                    .metadata
                    .as_ref()
                    .is_some_and(|metadata| metadata.tool_journal.is_some())
            })
            .map(|envelope| estimate_item_token_count_with_audio(&envelope.item, audio))
            .sum();
        let target = grouped(limits.mark);
        let size = grouped(used);
        return Ok(if used.saturating_sub(steps) > limits.mark {
            rejected(format!(
                "the messages and instructions that always stay are over the {target}-token \
                 target on their own. {DO_NOT_RETRY}"
            ))
        } else if let Some(named) = from_step {
            rejected(format!(
                "the new view would be {size} tokens, over the {target}-token target. The steps \
                 before step {named} stay whole. Name an earlier step, or leave from_step out."
            ))
        } else {
            rejected(format!(
                "the new view would be {size} tokens, over the {target}-token target. The last \
                 step's results stay whole. Shorten the summary, or continue and let Skel compact."
            ))
        });
    }
    if let Err(reason) = ToolJournalScan::check_replacement(&expected, &view) {
        warn!(reason, "checkpoint view failed the resume check");
        return Ok(rejected(format!(
            "the new view could not be resumed ({reason}). {DO_NOT_RETRY}"
        )));
    }

    let text = match &view[result_index].item {
        ResponseItem::FunctionCallOutput { output, .. } => output.body.to_text(),
        _ => None,
    }
    .ok_or_else(|| CodexErr::Fatal("checkpoint result has no text".to_string()))?;
    step.turn.extension_data.insert(PendingCheckpoint {
        call_id: call_id.to_string(),
        built_from: BuiltFrom {
            history_version: history.history_version(),
            len: items.len(),
            result,
        },
        view,
        result_index,
        world_state_baseline,
        reference_context_item,
    });
    Ok(text)
}

/// Install the view of this step's accepted `checkpoint` call, if there is
/// one and history grew by exactly its result. Returns whether a view was
/// installed. Runs before the next request, ahead of the fallback and before
/// pending user input is recorded.
///
/// An interrupted turn installs nothing: its view goes with the turn, and the
/// thread continues with its full history, as after a crash.
pub(crate) async fn install_pending(
    sess: &Session,
    step: &StepContext,
    cancellation: &CancellationToken,
) -> CodexResult<bool> {
    let turn = &step.turn;
    let Some(pending) = turn.extension_data.remove::<PendingCheckpoint>() else {
        return Ok(false);
    };
    if cancellation.is_cancelled() {
        info!("turn interrupted before its checkpoint was installed");
        return Ok(false);
    }
    let item = TurnItem::ContextCompaction(
        ContextCompactionItem::new()
            .with_kind(ContextCompactionKind::Checkpoint, /*cut*/ false),
    );
    let installed = sess
        .replace_compacted_history(
            // The installer swaps in the recorded result under the state lock.
            Vec::new(),
            pending.reference_context_item.clone(),
            pending.world_state_baseline.clone(),
            /*rejected_audio_file_ids*/ Default::default(),
            CompactedHistoryInstallation::Checkpoint {
                pending: pending.as_ref(),
                turn_context: turn,
                started_item: &item,
            },
        )
        .await?;
    if !installed {
        warn!("history changed after the checkpoint was built; keeping the full history");
        return Ok(false);
    }
    sess.recompute_token_usage(turn).await;
    sess.emit_turn_item_completed(turn, item).await;
    Ok(true)
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
