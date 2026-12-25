//! What the model says of its reasoning: a peek at its latest rows while it thinks, then one row
//! in the transcript with its first line. Ctrl+O shows all of it.

use crate::markdown;
use crate::pace::Pace;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::cut;
use crate::wrap::width as columns;

/// The rows of a thought shown while it grows.
const PEEK: usize = 2;

#[derive(Default)]
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Thought {
    text: String,
    pace: Pace,
    shown: usize,
}

impl Thought {
    pub(crate) fn more(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub(crate) fn frame(&mut self) {
        self.shown = self.pace.step(&self.text);
    }

    /// Its latest rows, under the word that says that the model thinks.
    pub(crate) fn live(&self, width: usize) -> Vec<Line> {
        // Only its end is drawn, so only its end is read: a long one costs no more per frame.
        let shown = self.text.get(..self.shown).unwrap_or_default();
        let tail = shown.len().saturating_sub(2_000);
        let tail = (tail..=shown.len()).find(|at| shown.is_char_boundary(*at));
        let words = said_in(shown.get(tail.unwrap_or(0)..).unwrap_or_default(), width);
        let worded = words
            .into_iter()
            .filter(|row| !row.plain().trim().is_empty());
        let worded: Vec<Line> = worded.collect();
        worded[worded.len().saturating_sub(PEEK)..].to_vec()
    }

    /// Its words; `None` when it said nothing.
    pub(crate) fn end(self) -> Option<String> {
        (!self.text.trim().is_empty()).then_some(self.text)
    }
}

/// The first line that a thought says something in.
pub(crate) fn first(text: &str) -> String {
    text.lines()
        .map(|line| one_row(line.trim().trim_start_matches('#')).replace("**", ""))
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .unwrap_or_default()
}

/// Whether its row in the transcript leaves something of it out.
pub(crate) fn folds(text: &str, width: usize) -> bool {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    let row = kept(text, width, false);
    lines.count() > 1 || row.iter().any(|row| row.plain().ends_with('…'))
}

/// A thought in the transcript, an aside. It does not say how long it took: Skel's engine hands a
/// response on once it is whole, so the time its words take to come here says nothing of that.
pub(crate) fn kept(text: &str, width: usize, open: bool) -> Vec<Line> {
    let head = Span::styled("  Thought", style::dim());
    if open {
        let mut rows = vec![Line::from(head)];
        rows.extend(said_in(text, width));
        return rows;
    }
    let room = width.saturating_sub(columns(&head.content) + 3);
    let first = format!(" · {}", cut(&first(text), room));
    let quiet = style::dim().patch(style::italic());
    vec![Line::from(vec![head, Span::styled(first, quiet)])]
}

/// Its words, dim and slanted, set in under the heading.
pub(crate) fn said_in(text: &str, width: usize) -> Vec<Line> {
    let quiet = style::dim().patch(style::italic());
    markdown::render(text, width.saturating_sub(2).max(8))
        .into_iter()
        .map(|row| {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(row.spans.into_iter().map(|mut span| {
                span.style = span.style.patch(quiet);
                span
            }));
            Line::from(spans)
        })
        .collect()
}
