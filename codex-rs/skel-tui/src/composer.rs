//! Where the person types: a few lines of text with a cursor, the earlier entries a key away, and
//! the marks that stand for what is pasted (`marks.rs`). What `/` and `@` offer is
//! the keys' (`keys.rs`).
//!
//! Enter sends; Shift+Enter, Alt+Enter or Ctrl+J start a new line, as does a line ending in `\`;
//! a paste keeps its lines. Left and right move by character, with Alt (or Ctrl) by word; Home,
//! End, Ctrl+A and Ctrl+E go to the line's ends; Up and Down move between the rows as they are
//! drawn, and past the first or the last one walk the earlier entries; Ctrl+R finds an earlier one
//! with the words typed. Ctrl+U, Ctrl+K, Ctrl+W and Alt+D delete to the start, to the end, the
//! word before and the word after, and Ctrl+Y puts the last of these back; Ctrl+_ undoes the last
//! edit (`undo.rs`). Ctrl+B, F, P, N, H and D are Left, Right, Up, Down, Backspace and Delete. Shift with Left, Right, Home or End selects; Backspace or
//! Delete takes the selection away, and what is typed or pasted replaces it.

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

mod marks;
mod render;
mod undo;

use marks::cleaned;
use marks::unpasted;

#[derive(Default)]
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Composer {
    text: Vec<char>,
    /// An index into `text`.
    at: usize,
    /// The fixed end of a keyboard selection, in character indices.
    anchor: Option<usize>,
    /// What was sent before, oldest first.
    earlier: Vec<String>,
    /// While walking `earlier`: which one is shown, and what was typed before the walk began.
    walking: Option<(usize, String)>,
    /// Clipboard text hidden behind a mark until the entry is sent.
    pastes: Vec<(String, String)>,
    undo: undo::Undo,
    /// What the keys that cut took last, and whether a mark in it was turned back into its paste.
    cut: (String, bool),
    /// The walk began as a search, so what was typed before it are words to find.
    searching: bool,
    /// The columns the text is drawn in, for the keys that go by its rows.
    room: Option<usize>,
}

/// The key that does the same as a Ctrl letter of the shells' own.
pub(crate) fn plainly(key: KeyEvent) -> KeyEvent {
    if key.modifiers != KeyModifiers::CONTROL {
        return key;
    }
    let code = match key.code {
        KeyCode::Char('b') => KeyCode::Left,
        KeyCode::Char('f') => KeyCode::Right,
        KeyCode::Char('p') => KeyCode::Up,
        KeyCode::Char('n') => KeyCode::Down,
        KeyCode::Char('h') => KeyCode::Backspace,
        KeyCode::Char('d') => KeyCode::Delete,
        _ => return key,
    };
    KeyEvent::new(code, KeyModifiers::NONE)
}

impl Composer {
    pub(crate) fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The text is drawn at `width`, the two columns of its prompt among them.
    pub(crate) fn drawn_at(&mut self, width: usize) {
        self.room = Some(width.saturating_sub(2).max(1));
    }

    /// Whether `text` is all there is.
    pub(crate) fn is(&self, text: &str) -> bool {
        self.text.iter().copied().eq(text.chars())
    }

    pub(crate) fn clear(&mut self) {
        self.set("");
    }

    /// Clear what is typed, kept among the earlier entries so that ↑ brings it back.
    pub(crate) fn discard(&mut self) {
        let text = self.text();
        self.remember(&text);
        self.leave_walk();
        self.clear();
    }

    /// Ends a walk through the earlier entries. The draft it began from is kept as the last of them.
    fn leave_walk(&mut self) {
        if let Some((_, typed)) = self.walking.take().filter(|_| !self.searching) {
            self.remember(&typed);
        }
    }

    /// `entry`, as the person would see it again, among the earlier entries unless it is blank
    /// or the last one.
    pub(crate) fn remember(&mut self, entry: &str) {
        let remembered = unpasted(entry, &self.pastes);
        if !remembered.trim().is_empty() && self.earlier.last() != Some(&remembered) {
            self.earlier.push(remembered);
        }
    }

    pub(crate) fn set(&mut self, text: &str) {
        self.text = text.chars().collect();
        self.at = self.text.len();
        self.anchor = None;
        self.undo.clear();
    }

    /// `text` in the box again, the pastes its marks stand for kept.
    pub(crate) fn restore(&mut self, text: &str) {
        self.set(text);
        // It is a draft of its own now: ↓ must not replace it with an earlier entry.
        self.leave_walk();
    }

    /// The `@` word the cursor is at the end of: where it starts, and what follows the `@`.
    pub(crate) fn mention(&self) -> Option<(usize, String)> {
        let start = self.text[..self.at]
            .iter()
            .rposition(|c| c.is_whitespace())
            .map_or(0, |at| at + 1);
        let word: String = self.text[start..self.at].iter().collect();
        word.strip_prefix('@').map(|rest| (start, rest.to_string()))
    }

    /// The text from `from` to the cursor replaced with `with`.
    pub(crate) fn replace(&mut self, from: usize, with: &str) {
        self.delete(from, self.at);
        self.insert_str(with);
    }

    /// Text that arrived as one paste: its lines are kept, nothing is sent.
    pub(crate) fn paste(&mut self, text: &str) {
        self.insert_str(&cleaned(text));
    }

    /// The text, when the key sent it; else the key edited it, or was not one the composer takes.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Option<String> {
        let key = plainly(key);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        if matches!(
            key.code,
            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
        ) {
            if shift {
                self.anchor.get_or_insert(self.at);
            } else {
                self.anchor = None;
            }
        } else if matches!(key.code, KeyCode::Up | KeyCode::Down)
            || (ctrl && matches!(key.code, KeyCode::Char('a' | 'e')))
            || (alt && matches!(key.code, KeyCode::Char('b' | 'f')))
        {
            self.anchor = None;
        }
        if matches!(key.code, KeyCode::Backspace | KeyCode::Delete) && self.delete_selection() {
            return None;
        }
        match key.code {
            KeyCode::Enter if shift || alt => self.insert('\n'),
            KeyCode::Char('j') if ctrl => self.insert('\n'),
            KeyCode::Enter => return self.send(),
            KeyCode::Char('a') if ctrl => self.at = self.line_start(),
            KeyCode::Char('e') if ctrl => self.at = self.line_end(),
            KeyCode::Char('u') if ctrl => self.cut(self.line_start(), self.at),
            KeyCode::Char('k') if ctrl => self.cut(self.at, self.line_end()),
            KeyCode::Char('w') if ctrl => self.cut(self.word_back(), self.at),
            KeyCode::Char('d') if alt => self.cut(self.at, self.word_forward()),
            KeyCode::Char('y') if ctrl => match self.cut.clone() {
                (text, false) => self.insert_str(&text),
                (text, true) => self.paste_text(&text),
            },
            KeyCode::Char('r') if ctrl => {
                self.search_back();
            }
            KeyCode::Char('b') if alt => self.at = self.word_back(),
            KeyCode::Char('f') if alt => self.at = self.word_forward(),
            // Ctrl+_ is the byte 0x1f, read as Ctrl+7 where the terminal reports no more.
            KeyCode::Char('_' | '-' | '7') if ctrl => self.undo(),
            // A shortcut that means nothing here types nothing. AltGr can come as both.
            KeyCode::Char(_) if ctrl != alt => return None,
            KeyCode::Char(c) => self.insert(c),
            KeyCode::Backspace if alt || ctrl => self.cut(self.word_back(), self.at),
            KeyCode::Delete if alt || ctrl => self.cut(self.at, self.word_forward()),
            KeyCode::Backspace => self.delete(self.back(), self.at),
            KeyCode::Delete => self.delete(self.at, self.forward()),
            KeyCode::Left if alt || ctrl => self.at = self.word_back(),
            KeyCode::Right if alt || ctrl => self.at = self.word_forward(),
            KeyCode::Left => self.at = self.back(),
            KeyCode::Right => self.at = self.forward(),
            KeyCode::Home => self.at = self.line_start(),
            KeyCode::End => self.at = self.line_end(),
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            _ => return None,
        }
        None
    }

    pub(crate) fn send(&mut self) -> Option<String> {
        // A line ending in `\` goes on on the next, as in a shell.
        if self.at == self.text.len() && self.text.last() == Some(&'\\') {
            self.text.pop();
            self.at -= 1;
            self.insert('\n');
            return None;
        }
        let text = self.text();
        self.clear();
        // An earlier entry is sent, and what was typed before it was found is not lost.
        self.leave_walk();
        self.remember(&text);
        Some(text)
    }

    fn selection(&self) -> Option<std::ops::Range<usize>> {
        self.anchor
            .map(|anchor| anchor.min(self.text.len()))
            .filter(|anchor| *anchor != self.at)
            .map(|anchor| anchor.min(self.at)..anchor.max(self.at))
    }

    fn delete_selection(&mut self) -> bool {
        let selection = self.selection();
        self.anchor = None;
        if let Some(range) = selection {
            self.delete(range.start, range.end);
            true
        } else {
            false
        }
    }

    fn insert(&mut self, c: char) {
        if !self.delete_selection() {
            self.keep_typing(c);
        }
        self.text.insert(self.at, c);
        self.at += 1;
    }

    /// `text` at the cursor in one move, replacing the selection.
    fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.delete_selection() {
            self.keep();
        }
        let len = text.chars().count();
        self.text.splice(self.at..self.at, text.chars());
        self.at += len;
    }

    fn delete(&mut self, from: usize, to: usize) {
        self.anchor = None;
        if from < to {
            self.keep();
            self.text.drain(from..to);
            self.at = from;
        }
    }

    /// As [`Self::delete`], kept to be put back elsewhere.
    fn cut(&mut self, from: usize, to: usize) {
        if from < to {
            // The mark of a paste stands for nothing once the prompt it is in was sent.
            let text: String = self.text[from..to].iter().collect();
            let whole = unpasted(&text, &self.pastes);
            let marked = whole != text;
            self.cut = (whole, marked);
        }
        self.delete(from, to);
    }

    fn line_start(&self) -> usize {
        self.line_start_at(self.at)
    }

    fn line_end(&self) -> usize {
        self.line_end_at(self.at)
    }

    /// Where the line holding index `i` starts.
    fn line_start_at(&self, i: usize) -> usize {
        self.text[..i]
            .iter()
            .rposition(|c| *c == '\n')
            .map_or(0, |at| at + 1)
    }

    /// Where the line holding index `i` ends.
    fn line_end_at(&self, i: usize) -> usize {
        self.text[i..]
            .iter()
            .position(|c| *c == '\n')
            .map_or(self.text.len(), |at| i + at)
    }

    /// The `at`th earlier entry in the box, the cursor at its end.
    fn recall(&mut self, at: usize) {
        self.text = self.earlier[at].chars().collect();
        self.at = self.text.len();
        self.anchor = None;
    }

    /// One step back from the cursor: a character, or a mark.
    fn back(&self) -> usize {
        (self.mark_before(self.at)).unwrap_or_else(|| self.at.saturating_sub(1))
    }

    /// One step on from the cursor: a character, or a mark.
    fn forward(&self) -> usize {
        (self.mark_after(self.at)).unwrap_or_else(|| (self.at + 1).min(self.text.len()))
    }

    fn word_back(&self) -> usize {
        let mut at = self.at;
        while at > 0 && self.text[at - 1].is_whitespace() {
            at -= 1;
        }
        if let Some(mark) = self.mark_before(at) {
            return mark;
        }
        while at > 0 && !self.text[at - 1].is_whitespace() {
            at -= 1;
        }
        at
    }

    fn word_forward(&self) -> usize {
        let mut at = self.at;
        while at < self.text.len() && self.text[at].is_whitespace() {
            at += 1;
        }
        if let Some(mark) = self.mark_after(at) {
            return mark;
        }
        while at < self.text.len() && !self.text[at].is_whitespace() {
            at += 1;
        }
        at
    }

    /// Ctrl-R: the next earlier entry with the words typed before the search in it, as a
    /// shell's reverse search finds them; again for the one before. Whether there is one.
    pub(crate) fn search_back(&mut self) -> bool {
        let (from, typed) = self.walking.take().unwrap_or_else(|| {
            self.searching = true;
            (self.earlier.len(), self.text())
        });
        let found = self.earlier[..from]
            .iter()
            .rposition(|entry| entry.contains(typed.trim()));
        match found {
            Some(at) => {
                self.recall(at);
                self.walking = Some((at, typed));
            }
            // Nothing earlier: the entry found last stays, and so does the search.
            None if from < self.earlier.len() => self.walking = Some((from, typed)),
            None => {}
        }
        found.is_some()
    }

    /// Leaves a search for an earlier entry, and what was typed before it is here again. Whether there
    /// was one.
    pub(crate) fn leave_search(&mut self) -> bool {
        match self.walking.take_if(|_| self.searching) {
            Some((_, typed)) => {
                self.set(&typed);
                true
            }
            None => false,
        }
    }

    /// Whether there is an earlier entry to bring back.
    pub(crate) fn recalls(&self) -> bool {
        !self.earlier.is_empty()
    }

    /// Whether an earlier entry is shown, and what was typed waits.
    pub(crate) fn walks(&self) -> bool {
        self.walking.is_some()
    }

    /// The cursor one drawn row up or down, near the column it is at, and past a row that a mark
    /// takes whole. Whether there is such a row.
    fn step(&mut self, down: bool) -> bool {
        let places = self.cursors();
        let (mut row, column) = places[self.at];
        let last = places[places.len() - 1].0;
        loop {
            row = match (down, row) {
                (true, row) if row < last => row + 1,
                (false, row) if row > 0 => row - 1,
                _ => return false,
            };
            let on_row = |at: &usize| places[*at].0 == row && self.mark_around(*at).is_none();
            // The last on that row that is not past the column.
            let near = (0..places.len())
                .rfind(|at| on_row(at) && places[*at].1 <= column)
                .or_else(|| (0..places.len()).find(on_row));
            if let Some(near) = near {
                self.at = near;
                return true;
            }
        }
    }

    fn up(&mut self) {
        if self.step(false) {
            return;
        }
        let next = match &self.walking {
            Some((0, _)) => return,
            Some((at, _)) => at - 1,
            None if self.earlier.is_empty() => return,
            None => {
                self.searching = false;
                self.earlier.len() - 1
            }
        };
        let typed = self
            .walking
            .take()
            .map_or_else(|| self.text(), |(_, typed)| typed);
        self.recall(next);
        self.walking = Some((next, typed));
    }

    fn down(&mut self) {
        if self.step(true) {
            return;
        }
        match self.walking.take() {
            Some((at, typed)) if at + 1 < self.earlier.len() => {
                self.recall(at + 1);
                self.walking = Some((at + 1, typed));
            }
            Some((_, typed)) => self.set(&typed),
            None => {}
        }
    }
}

#[cfg(test)]
#[path = "composer_tests.rs"]
mod tests;
