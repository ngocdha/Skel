//! Skel's fallback on stateless routes always shrinks the request.
//!
//! One pass per model step works on one replacement view: the summary view
//! when the summary request succeeds, otherwise the current history with its
//! older tool results masked. A view still over the low-water mark has the
//! results of its newest group cut, head and tail. A view still over 90% of
//! the trigger is not installed and the turn ends.
//!
//! A view may first be tried with extras, which never change that outcome: it
//! is used only if it is under the mark with all of them and nothing cut.
//! Otherwise the pass goes on as if there were none.

use codex_history::ResponseItemEnvelope;
use codex_history::ToolJournalEntry;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::ResponseItem;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::recut_lines_head_tail;
use tracing::warn;

use crate::checkpoint::is_accepted_checkpoint;
use crate::checkpoint::strip_stale_meters;
use crate::compact::idle_step_work;
use crate::context::BaseInstructionsFragment;
use crate::context_manager::estimate_item_token_count_with_audio;
use crate::session::FileAudioDurations;

/// Bytes per token in the estimate the meter and the trigger use.
const BYTES_PER_TOKEN: usize = 4;

/// The targets of one fallback pass, from the fallback's trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShrinkLimits {
    /// Every replacement aims to bring the request under half of the trigger,
    /// so the fallback does not fire again within a few steps.
    pub(crate) mark: i64,
    /// A view over this is not installed. A pass that ends at or under it
    /// frees at least a tenth of the trigger.
    pub(crate) stop: i64,
    /// The newest group keeps at least this many tokens of results when it
    /// is cut, so a small diff or failing test is never erased to reach a
    /// mark that fixed content such as the instructions already exceeds.
    pub(crate) group_floor: i64,
}

impl ShrinkLimits {
    pub(crate) fn new(trigger: i64) -> Option<Self> {
        (trigger > 0).then_some(Self {
            mark: trigger / 2,
            stop: trigger.saturating_mul(9) / 10,
            group_floor: trigger / 8,
        })
    }

    /// Limits for a pass over a request that the server counted as `reported`
    /// tokens and Skel estimates at `estimate`. The trigger compares the
    /// server's count, the pass only its own estimate. Dense text such as long
    /// numbers takes more tokens than the estimate says, so the limits shrink
    /// by the same ratio. Otherwise a pass could stop early, free nothing and
    /// run again at the next step.
    pub(crate) fn for_request(trigger: i64, reported: i64, estimate: i64) -> Option<Self> {
        if estimate <= 0 || reported <= estimate {
            return Self::new(trigger);
        }
        // A token covers at least a byte. A larger gap is not the text but
        // what the estimate leaves out, such as the tool declarations.
        let scaled = i128::from(trigger) * i128::from(estimate) / i128::from(reported);
        let floor = trigger / BYTES_PER_TOKEN as i64;
        Self::new(i64::try_from(scaled).unwrap_or(trigger).max(floor))
    }

    /// These limits, with the stop that `trigger` gives without scaling.
    pub(crate) fn with_stop_of(self, trigger: i64) -> Self {
        Self {
            stop: Self::new(trigger).map_or(self.stop, |limits| limits.stop),
            ..self
        }
    }
}

/// Set on the turn when a pass installs a view before the next model step.
/// That step ends the turn if it overflows again, instead of running a
/// second pass.
pub(crate) struct FallbackPassInstalled;

/// Set on the turn while a pass recovers from a context overflow. Its
/// summary request then leaves out the tool declarations: the request that
/// just overflowed carried them, and the catalog is what gives the summary
/// room. A pass started by the trigger declares them, for the prompt cache.
pub(crate) struct OverflowRecovery;

/// Whether a failed summary request falls through to masking. Stops the user
/// or the account asked for end the turn as before.
pub(crate) fn summary_failure_masks(error: &CodexErr) -> bool {
    !crate::tasks::ends_turn_as_interrupted(error)
        && !matches!(
            error.details(),
            CodexErrorDetails::TurnAborted
                | CodexErrorDetails::Interrupted
                | CodexErrorDetails::SessionBudgetExceeded
                | CodexErrorDetails::UsageLimitReached(_)
                | CodexErrorDetails::QuotaExceeded
                | CodexErrorDetails::APISpendLimitExceeded(_)
                | CodexErrorDetails::GatewaySpendLimitExceeded { .. }
                | CodexErrorDetails::UsageNotIncluded
                | CodexErrorDetails::InferenceHookDenied { .. }
        )
}

/// The estimate `Session::recompute_token_usage` gives this view once it is
/// installed, so the pass and the next trigger check agree.
pub(crate) fn estimate_view(
    items: &[ResponseItemEnvelope],
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> i64 {
    let has_recorded_instructions = items.iter().any(|envelope| {
        matches!(envelope.item, ResponseItem::AdditionalTools { .. })
            || BaseInstructionsFragment::text_from_item(&envelope.item).is_some()
    });
    let base_tokens = if has_recorded_instructions {
        0
    } else {
        i64::try_from(approx_token_count(&base_instructions.text)).unwrap_or(i64::MAX)
    };
    items
        .iter()
        .map(|envelope| estimate_item_token_count_with_audio(&envelope.item, audio_durations))
        .fold(base_tokens, i64::saturating_add)
}

/// Positions of the tool results in the newest group. Use the journal's
/// latest group when there is one. An unjournaled history counts the results in
/// its trailing run of calls and results.
fn newest_group_results(items: &[ResponseItemEnvelope]) -> Vec<usize> {
    if let Ok(journaled) = ToolJournalEntry::latest_group(items)
        && !journaled.is_empty()
    {
        return journaled
            .into_iter()
            .filter(|&pos| is_tool_result(&items[pos].item))
            .collect();
    }
    let mut positions: Vec<usize> = items
        .iter()
        .enumerate()
        .rev()
        .take_while(|(_, envelope)| is_tool_step_item(&envelope.item))
        .filter(|(_, envelope)| is_tool_result(&envelope.item))
        .map(|(pos, _)| pos)
        .collect();
    positions.reverse();
    positions
}

fn is_tool_result(item: &ResponseItem) -> bool {
    matches!(
        item,
        ResponseItem::FunctionCallOutput { .. } | ResponseItem::CustomToolCallOutput { .. }
    )
}

fn is_tool_step_item(item: &ResponseItem) -> bool {
    is_tool_result(item)
        || matches!(
            item,
            ResponseItem::FunctionCall { .. }
                | ResponseItem::CustomToolCall { .. }
                | ResponseItem::Reasoning { .. }
        )
}

fn result_body_mut(item: &mut ResponseItem) -> Option<&mut FunctionCallOutputBody> {
    match item {
        ResponseItem::FunctionCallOutput { output, .. }
        | ResponseItem::CustomToolCallOutput { output, .. } => Some(&mut output.body),
        _ => None,
    }
}

const MASKED_NOTE_START: &str = "[Result masked to free context:";

/// The note must not ask for the call again: it may have been a patch or have
/// started a server. Keep it short, since it replaces only longer results.
fn masked_note(bytes: usize) -> String {
    format!(
        "{MASKED_NOTE_START} {bytes} bytes. Already ran: reread if needed, never redo a change.]"
    )
}

/// Whether an earlier pass already masked this result. A file can hold the same
/// words, so nothing longer than a note is taken for one.
fn is_masked_note(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::FunctionCallOutput { output, .. }
        | ResponseItem::CustomToolCallOutput { output, .. } => {
            matches!(&output.body, FunctionCallOutputBody::Text(text)
                if text.starts_with(MASKED_NOTE_START)
                    && text.len() <= masked_note(usize::MAX).len())
        }
        _ => false,
    }
}

fn body_bytes(body: &FunctionCallOutputBody) -> usize {
    match body {
        FunctionCallOutputBody::Text(text) => text.len(),
        FunctionCallOutputBody::ContentItems(parts) => parts
            .iter()
            .map(|part| match part {
                FunctionCallOutputContentItem::InputText { text } => text.len(),
                // Media and opaque parts are masked whole; their size is not text.
                _ => 0,
            })
            .sum(),
    }
}

/// Replace older tool results with a one-line note, oldest first, until the
/// view is under the mark. Each masked result keeps its call, its call ID and
/// its journal tags, so the resume rules still hold. Results of the newest
/// group and results retained across windows are left alone. So are notes from
/// an earlier pass, which state the size of the original, and the result of an
/// accepted `checkpoint` call, which says that its summary replaced the
/// conversation and by which the call is known to have done something, and
/// the results at the positions `also_kept`. Returns the number of results
/// masked.
pub(crate) fn mask_older_results(
    items: &mut [ResponseItemEnvelope],
    mark: i64,
    also_kept: &[usize],
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> usize {
    let newest = newest_group_results(items);
    let candidates: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(pos, envelope)| {
            is_tool_result(&envelope.item)
                && !envelope.is_always_retained()
                && !newest.contains(pos)
                && !also_kept.contains(pos)
                && !is_masked_note(&envelope.item)
                && !is_accepted_checkpoint(items, *pos)
        })
        .map(|(pos, _)| pos)
        .collect();
    let mut masked = 0;
    let mut current = estimate_view(items, base_instructions, audio_durations);
    for pos in candidates {
        if current <= mark {
            break;
        }
        let item = &mut items[pos].item;
        let before = estimate_item_token_count_with_audio(item, audio_durations);
        let Some(body) = result_body_mut(item) else {
            continue;
        };
        let note = FunctionCallOutputBody::Text(masked_note(body_bytes(body)));
        let original = std::mem::replace(body, note);
        let after = estimate_item_token_count_with_audio(item, audio_durations);
        if after >= before {
            // The note would not free anything, so keep the small result.
            if let Some(body) = result_body_mut(item) {
                *body = original;
            }
            continue;
        }
        current = current.saturating_sub(before - after);
        masked += 1;
    }
    masked
}

/// Drop the meter's line from the steps a masked view keeps, from the first
/// result that differs from `before` on. The provider has cached the request up
/// to there, so a stale line ahead of it stays. A view with nothing masked is
/// about to have its newest group cut, so it starts at that group.
pub(crate) fn strip_meters_after_masking(
    view: &mut [ResponseItemEnvelope],
    before: &[ResponseItemEnvelope],
    trigger: i64,
) {
    let start = view
        .iter()
        .zip(before)
        .position(|(after, before)| after.item != before.item)
        .or_else(|| newest_group_results(view).first().copied())
        .unwrap_or(view.len());
    strip_stale_meters(view, start, trigger);
}

/// Cut the results of the newest group, head and tail, as Skel cuts shell
/// output, for a view whose size is `estimate`.
///
/// The cut aims for the mark but leaves the group at least its floor, so a
/// small diff or failing test is not erased to chase a mark that fixed
/// content already exceeds. The stop overrides the floor: if keeping the
/// floor would leave the view over 90% of the trigger, the cut goes as far
/// as that needs. The largest text parts shrink first, to one common size,
/// so a short result beside a long log stays whole. Media parts are left
/// alone. Returns whether anything was cut.
pub(crate) fn cut_newest_group(
    items: &mut [ResponseItemEnvelope],
    estimate: i64,
    limits: ShrinkLimits,
) -> bool {
    if estimate <= limits.mark {
        return false;
    }
    let mut positions = newest_group_results(items);
    positions.retain(|&pos| !is_masked_note(&items[pos].item));
    let mut sizes = Vec::new();
    for &pos in &positions {
        sizes.extend(
            result_texts_mut(&mut items[pos].item)
                .into_iter()
                .map(|text| text.len()),
        );
    }
    let total: usize = sizes.iter().sum();
    let bytes = |tokens: i64| {
        usize::try_from(tokens.max(0))
            .unwrap_or(usize::MAX)
            .saturating_mul(BYTES_PER_TOKEN)
    };
    let mut keep = total
        .saturating_sub(bytes(estimate - limits.mark))
        .max(bytes(limits.group_floor));
    if estimate > limits.stop {
        keep = keep.min(total.saturating_sub(bytes(estimate - limits.stop)));
    }
    if keep >= total {
        return false;
    }
    let cap = water_level(&sizes, keep);
    let mut cut = false;
    for pos in positions {
        for text in result_texts_mut(&mut items[pos].item) {
            if text.len() > cap {
                *text = recut_lines_head_tail(text, cap);
                cut = true;
            }
        }
    }
    cut
}

/// The text parts of a tool result, in order.
fn result_texts_mut(item: &mut ResponseItem) -> Vec<&mut String> {
    match result_body_mut(item) {
        Some(FunctionCallOutputBody::Text(text)) => vec![text],
        Some(FunctionCallOutputBody::ContentItems(parts)) => parts
            .iter_mut()
            .filter_map(|part| match part {
                FunctionCallOutputContentItem::InputText { text } => Some(text),
                _ => None,
            })
            .collect(),
        None => Vec::new(),
    }
}

/// The largest size `cap` such that every part cut to at most `cap` fits in
/// `budget`. Parts already under `cap` keep their full size.
fn water_level(sizes: &[usize], budget: usize) -> usize {
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let mut remaining = budget;
    for (index, &size) in sorted.iter().enumerate() {
        let share = remaining / (sorted.len() - index);
        if size > share {
            return share;
        }
        remaining -= size;
    }
    usize::MAX
}

/// Cut the newest group of `view` if it is over the mark. Returns whether
/// anything was cut, or `None` if the view is still over 90% of the trigger
/// and must not be installed.
pub(crate) fn cut_to_fit(
    view: &mut [ResponseItemEnvelope],
    limits: ShrinkLimits,
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> Option<bool> {
    let estimate = estimate_view(view, base_instructions, audio_durations);
    let cut = cut_newest_group(view, estimate, limits);
    let estimate = estimate_view(view, base_instructions, audio_durations);
    if estimate > limits.stop {
        warn!(
            estimate,
            stop = limits.stop,
            "Fallback view is over 90% of the trigger"
        );
        return None;
    }
    Some(cut)
}

/// A view with older results masked, ready to install.
pub(crate) struct MaskedView {
    pub(crate) items: Vec<ResponseItemEnvelope>,
    pub(crate) masked: usize,
    pub(crate) cut: bool,
}

/// Mask the older results of `items` and cut the newest ones if needed. `None`
/// if the view is over 90% of the trigger, or if `must_free` is set and there
/// was nothing to mask or cut: the same request would go out again, over the
/// trigger, and the next step would pay for another summary.
///
/// With `extras`, the work before a latest step that did nothing stays whole
/// if the rest can be masked to under the mark. `stale_meter` is the trigger in
/// the readings to drop.
pub(crate) fn masked_view(
    items: &[ResponseItemEnvelope],
    limits: ShrinkLimits,
    must_free: bool,
    stale_meter: Option<i64>,
    extras: bool,
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> Option<MaskedView> {
    let mask = |also_kept: &[usize]| {
        let mut view = items.to_vec();
        let masked = mask_older_results(
            &mut view,
            limits.mark,
            also_kept,
            base_instructions,
            audio_durations,
        );
        if let Some(trigger) = stale_meter {
            strip_meters_after_masking(&mut view, items, trigger);
        }
        (view, masked)
    };
    if extras
        && let Ok(work) = idle_step_work(items)
        && !work.is_empty()
    {
        let (view, masked) = mask(&work);
        if masked > 0 && estimate_view(&view, base_instructions, audio_durations) <= limits.mark {
            return Some(MaskedView {
                items: view,
                masked,
                cut: false,
            });
        }
    }
    let (mut view, masked) = mask(&[]);
    let cut = cut_to_fit(&mut view, limits, base_instructions, audio_durations)?;
    if must_free && masked == 0 && !cut {
        warn!("Fallback pass found nothing to mask or cut");
        return None;
    }
    Some(MaskedView {
        items: view,
        masked,
        cut,
    })
}

/// The error that ends a turn whose pass could not get under 90% of the trigger.
pub(crate) fn context_full_error() -> CodexErr {
    CodexErr::new(CodexErrorDetails::ContextWindowExceeded)
}

#[cfg(test)]
#[path = "compact_shrink_tests.rs"]
mod tests;
