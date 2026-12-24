//! Ctrl-_ in the composer: the last edit undone. What is typed goes back a word at a time, a
//! deletion or a paste whole; what was sent is not an edit, and Up brings it back.

use super::Composer;

/// Edits kept to go back over.
const KEPT: usize = 100;

/// The text and the cursor before each edit, the latest last.
#[derive(Default)]
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Undo {
    before: Vec<(Vec<char>, usize)>,
    /// The last edit typed a character that the next one goes on from.
    typing: bool,
}

impl Undo {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }
}

impl Composer {
    /// The text as it is now, kept before it is changed.
    pub(crate) fn keep(&mut self) {
        self.undo.typing = false;
        if self.undo.before.len() == KEPT {
            self.undo.before.remove(0);
        }
        self.undo.before.push((self.text.clone(), self.at));
    }

    /// As [`Self::keep`], for a character typed: a word is one edit, its space before it.
    pub(crate) fn keep_typing(&mut self, c: char) {
        if !self.undo.typing || c.is_whitespace() {
            self.keep();
        }
        self.undo.typing = true;
    }

    pub(crate) fn undo(&mut self) {
        self.undo.typing = false;
        self.anchor = None;
        if let Some((text, at)) = self.undo.before.pop() {
            (self.text, self.at) = (text, at);
        }
    }
}
