pub const SUMMARIZATION_PROMPT: &str = include_str!("../templates/compact/prompt.md");
/// For a pass after a context overflow, whose one summary request must fit in a
/// window that the thread has just overrun.
pub const SHORT_SUMMARIZATION_PROMPT: &str = include_str!("../templates/compact/prompt_short.md");
pub const SUMMARY_PREFIX: &str = include_str!("../templates/compact/summary_prefix.md");
