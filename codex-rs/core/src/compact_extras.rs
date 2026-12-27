//! What a view that Skel builds may hold beyond its ordinary rules.
//!
//! The ordinary rules decide what a view must hold, and every pass can fall
//! back to that view. Extras are tried once, all together, on an automatic pass
//! with a known trigger. The view with them is used only if it is at or under
//! half of the trigger, with nothing cut for it. So they cost no pass its
//! outcome, and what they add is bounded by the slices below.

/// How many tokens of each kind of extra a view may hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Extras {
    /// Short user messages that the ordinary budget drops.
    pub(crate) messages: usize,
}

/// Every slice is at most this share of the trigger, so that a small window,
/// which has no room to spare, gets next to nothing.
const TRIGGER_SHARE: i64 = 16;

const MESSAGES_MAX_TOKENS: usize = 5_000;

/// A longer message that the ordinary budget drops stays dropped. It is more
/// often a paste than a rule or a correction.
pub(crate) const SHORT_MESSAGE_MAX_TOKENS: usize = 1_000;

impl Extras {
    pub(crate) fn new(trigger: i64) -> Self {
        let share = usize::try_from(trigger / TRIGGER_SHARE).unwrap_or(0);
        Self {
            messages: share.min(MESSAGES_MAX_TOKENS),
        }
    }
}
