//! How much of a text that arrives in bursts is shown: the network hands a model's words on in
//! pieces of a word or of a paragraph, and drawn as they come they jump. Shown at a pace instead,
//! a frame at a time, each frame shows at least a few words more and at most what waits divided
//! over the next frames, so the words flow evenly and stay at most about [`CATCH_UP`] frames
//! behind what came. It moves to the end of a word, so a word never shows half written.

/// The frames what waits is spread over.
const CATCH_UP: usize = 3;
/// The characters a frame shows at least, of what waits.
const LEAST: usize = 8;
/// How far past where a frame would stop it looks for the end of a word.
const WORD: usize = 24;

/// How far a text is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pace {
    shown: usize,
    /// How much of it the person saw before, and need not wait for.
    seen: usize,
}

impl Pace {
    /// That of a text of which `seen` bytes were shown already.
    pub(crate) fn seen(seen: usize) -> Self {
        Self { shown: 0, seen }
    }

    /// Where the shown part of `text` ends after one more frame.
    pub(crate) fn step(&mut self, text: &str) -> usize {
        // They are the same words, so this is where one of them ends. If not, no character is cut.
        let seen = text.floor_char_boundary(self.seen);
        self.shown = self.shown.max(seen);
        let waiting = text.len().saturating_sub(self.shown);
        if waiting == 0 {
            self.shown = text.len();
            return self.shown;
        }
        let want = self.shown + waiting.div_ceil(CATCH_UP).max(LEAST);
        self.shown = word_end(text, want.min(text.len()));
        self.shown
    }
}

/// The end of the word `at` falls in, if it ends soon; else the nearest place `text` may be cut.
fn word_end(text: &str, at: usize) -> usize {
    // A frame's share is counted in bytes and can end inside a character.
    let at = text.ceil_char_boundary(at);
    let rest = text.get(at..).unwrap_or_default();
    match rest
        .char_indices()
        .take(WORD)
        .find(|(_, c)| c.is_whitespace())
    {
        Some((end, _)) => at + end,
        // The last word of what came: all of it.
        None if rest.chars().count() <= WORD => text.len(),
        None => at,
    }
}

#[cfg(test)]
#[path = "pace_tests.rs"]
mod tests;
