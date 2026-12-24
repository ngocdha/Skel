//! What stands in the text for long clipboard text (`[Paste: 120 lines]`), turned back when sent.
//! A mark is one thing to the keys: the cursor goes over it and a deletion takes it whole, as a
//! part of one would stand for nothing and be sent as it reads.

use super::Composer;

/// A paste past either is hidden behind a mark; a shorter one is text to read and change.
const LINES: usize = 5;
const CHARS: usize = 500;

impl Composer {
    /// What the terminal pasted: text, or a mark where it is too long to read in the prompt.
    pub(crate) fn paste_text(&mut self, text: &str) {
        let long = text.lines().count() > LINES || text.chars().count() > CHARS;
        match long {
            true => self.paste_marked(text),
            false => self.paste(text),
        }
    }

    /// Hide clipboard text behind a numbered mark; restore it when the entry is sent.
    pub(crate) fn paste_marked(&mut self, text: &str) {
        let cleaned = cleaned(text);
        if cleaned.is_empty() {
            return;
        }
        let size = match cleaned.lines().count() {
            1 => format!("{} characters", thousands(cleaned.chars().count())),
            lines => format!("{} lines", thousands(lines)),
        };
        let mut mark = format!("[Paste: {size}]");
        let mut n = 2;
        let text = self.text();
        while text.contains(&mark) || self.pastes.iter().any(|(taken, _)| *taken == mark) {
            mark = format!("[Paste #{n}: {size}]");
            n += 1;
        }
        self.insert_mark(&mark);
        self.pastes.push((mark, cleaned));
    }

    /// `mark` at the cursor, a word of its own.
    fn insert_mark(&mut self, mark: &str) {
        self.delete_selection();
        if self.at > 0 && !self.text[self.at - 1].is_whitespace() {
            self.insert(' ');
        }
        self.insert_str(&format!("{mark} "));
    }

    /// Every mark that stands for something now.
    fn marks(&self) -> impl Iterator<Item = &str> {
        self.pastes.iter().map(|(mark, _)| mark.as_str())
    }

    /// A cursor that landed inside a mark goes to its start: typed into, a mark would stand for
    /// nothing, and what was pasted would not be sent.
    pub(crate) fn leave_mark(&mut self) {
        let longest = self.marks().map(|mark| mark.chars().count()).max();
        let from = self.at.saturating_sub(longest.unwrap_or(0));
        let inside = |at: &usize| self.mark_after(*at).is_some_and(|end| end > self.at);
        if let Some(start) = (from..self.at).find(inside) {
            self.at = start;
        }
    }

    /// Where the mark ending at `at` starts.
    pub(crate) fn mark_before(&self, at: usize) -> Option<usize> {
        self.marks().find_map(|mark| {
            let start = at.checked_sub(mark.chars().count())?;
            (self.text[start..at].iter().copied())
                .eq(mark.chars())
                .then_some(start)
        })
    }

    /// Where the mark starting at `at` ends.
    pub(crate) fn mark_after(&self, at: usize) -> Option<usize> {
        self.marks().find_map(|mark| {
            let end = at + mark.chars().count();
            let held = self.text.get(at..end)?;
            held.iter().copied().eq(mark.chars()).then_some(end)
        })
    }

    /// What is sent for `sent`: its text with each paste's mark turned back into what was pasted.
    pub(crate) fn take_pasted(&mut self, sent: &str) -> String {
        unpasted(sent, &std::mem::take(&mut self.pastes))
    }
}

/// `n` with its thousands apart: `5,000`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Pasted text as it is sent: one kind of line ending, its tabs kept (`render.rs` draws each as a
/// space), no other control characters.
pub(crate) fn cleaned(text: &str) -> String {
    (text.replace("\r\n", "\n").replace('\r', "\n").chars())
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

/// `text` with each paste's mark turned back into what was pasted.
pub(crate) fn unpasted(text: &str, pastes: &[(String, String)]) -> String {
    let mut text = text.to_string();
    let mut replacements = vec![];
    for (mark, pasted) in pastes {
        replacements.extend(
            text.match_indices(mark.as_str())
                .map(|(at, _)| (at, mark, pasted)),
        );
    }
    replacements.sort_by_key(|item| std::cmp::Reverse(item.0));
    for (at, mark, pasted) in replacements {
        text.replace_range(at..at + mark.len(), pasted);
    }
    text
}
