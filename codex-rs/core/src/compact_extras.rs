//! What a view that Skel builds may hold beyond its ordinary rules.
//!
//! The ordinary rules decide what a view must hold, and every pass can fall
//! back to that view. Extras are tried once, all together, on an automatic pass
//! with a known trigger. The view with them is used only if it is at or under
//! half of the trigger, with nothing cut for it. So they cost no pass its
//! outcome, and what they add is bounded by the slices below.

use codex_protocol::models::ContentItem;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;

use crate::compact::SUMMARY_PREFIX;
use crate::context_manager::estimate_item_token_count_with_audio;
use crate::session::FileAudioDurations;

/// How many tokens of each kind of extra a view may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extras {
    /// Short user messages that the ordinary budget drops.
    pub(crate) messages: usize,
    /// Earlier summaries: a fallback's summary items and accepted `checkpoint`
    /// steps.
    pub(crate) summaries: usize,
}

/// Every slice is at most this share of the trigger, so that a small window,
/// which has no room to spare, gets next to nothing.
const TRIGGER_SHARE: i64 = 16;

const MESSAGES_MAX_TOKENS: usize = 5_000;
const SUMMARIES_MAX_TOKENS: usize = 16_000;

/// A longer message that the ordinary budget drops stays dropped, and so does
/// every message before it. It is more often a paste than a rule, but it may
/// correct what came before.
pub(crate) const SHORT_MESSAGE_MAX_TOKENS: usize = 1_000;

impl Extras {
    pub(crate) fn new(trigger: i64) -> Self {
        let share = usize::try_from(trigger / TRIGGER_SHARE).unwrap_or(0);
        Self {
            messages: share.min(MESSAGES_MAX_TOKENS),
            summaries: share.min(SUMMARIES_MAX_TOKENS),
        }
    }
}

/// What an item counts against a slice. The ordinary estimate counts reasoning
/// by its encrypted content alone, and so visible reasoning as nothing.
pub(crate) fn extra_tokens(item: &ResponseItem, audio_durations: &FileAudioDurations) -> usize {
    let visible = match item {
        ResponseItem::Reasoning {
            summary, content, ..
        } => {
            let summary = summary.iter().map(|part| match part {
                ReasoningItemReasoningSummary::SummaryText { text } => text.len(),
            });
            let content = content.iter().flatten().map(|part| match part {
                ReasoningItemContent::ReasoningText { text }
                | ReasoningItemContent::Text { text } => text.len(),
            });
            summary.chain(content).sum::<usize>().div_ceil(4)
        }
        _ => 0,
    };
    let estimate = estimate_item_token_count_with_audio(item, audio_durations);
    usize::try_from(estimate)
        .unwrap_or(usize::MAX)
        .saturating_add(visible)
}

/// What an older summary says of itself. A later record that is silent about
/// an open item or a running command does not say that it is done.
const OLDER_SUMMARY: &str = "[Older record, kept as written. Later records and the user's \
messages override it; its open items, running commands and next step may be out of date.]";

/// Mark a fallback's summary that a later view keeps. The mark goes after the
/// line by which every summary is told from a user's message, and only once.
pub(crate) fn mark_older_summary(item: &mut ResponseItem) {
    let ResponseItem::Message { content, .. } = item else {
        return;
    };
    let Some(ContentItem::InputText { text }) = content.first_mut() else {
        return;
    };
    let Some(summary) = text
        .strip_prefix(SUMMARY_PREFIX)
        .and_then(|rest| rest.strip_prefix('\n'))
    else {
        return;
    };
    if !summary.starts_with(OLDER_SUMMARY) {
        *text = format!("{SUMMARY_PREFIX}\n{OLDER_SUMMARY}\n{summary}");
    }
}
