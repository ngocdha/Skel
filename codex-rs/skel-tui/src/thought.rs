//! What the model says of its reasoning: a peek at its latest rows while it thinks, then one row
//! in the transcript with its first line. Ctrl+O shows all of it.

use std::time::Instant;

use crate::markdown;
use crate::motion;
use crate::pace::Pace;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::cut;
use crate::wrap::width as columns;

/// The rows of a thought shown while it grows.
const PEEK: usize = 2;
const MARK: &str = "◌ ";

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Thought {
    text: String,
    began: Instant,
    pace: Pace,
    shown: usize,
}

impl Thought {
    pub(crate) fn new(began: Instant) -> Self {
        Self {
            text: String::new(),
            began,
            pace: Pace::default(),
            shown: 0,
        }
    }

    pub(crate) fn more(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub(crate) fn frame(&mut self) {
        self.shown = self.pace.step(&self.text);
    }

    pub(crate) fn live(&self, width: usize, now: Instant, moves: bool) -> Vec<Line> {
        let took = now.saturating_duration_since(self.began);
        let mut head = vec![Span::styled(MARK, style::brand())];
        head.extend(motion::shimmer("Thinking", took, moves));
        let mut rows = vec![Line::from(head)];
        // Only its end is drawn, so only its end is read: a long one costs no more per frame.
        let shown = self.text.get(..self.shown).unwrap_or_default();
        let tail = shown.len().saturating_sub(2_000);
        let tail = (tail..=shown.len()).find(|at| shown.is_char_boundary(*at));
        let words = said_in(shown.get(tail.unwrap_or(0)..).unwrap_or_default(), width);
        let worded = words
            .into_iter()
            .filter(|row| !row.plain().trim().is_empty());
        let worded: Vec<Line> = worded.collect();
        rows.extend_from_slice(&worded[worded.len().saturating_sub(PEEK)..]);
        rows
    }

    /// Its words; `None` when it said nothing.
    pub(crate) fn end(self) -> Option<String> {
        (!self.text.trim().is_empty()).then_some(self.text)
    }
}

/// A thought in the transcript. It does not say how long it took: Skel's engine hands a response
/// on once it is whole, so the time its words take to come here says nothing of that.
pub(crate) fn kept(text: &str, width: usize, open: bool) -> Vec<Line> {
    let head = "Thought";
    let mark = Span::styled(MARK, style::brand());
    if open {
        let mut rows = vec![Line::from(vec![mark, Span::styled(head, style::dim())])];
        rows.extend(said_in(text, width));
        return rows;
    }
    let first = text
        .lines()
        .map(|line| one_row(line.trim().trim_start_matches('#')).replace("**", ""))
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let room = width.saturating_sub(columns(head) + 5);
    let head = Span::styled(head, style::dim());
    let first = format!(" · {}", cut(first.trim(), room));
    let quiet = style::dim().patch(style::italic());
    vec![Line::from(vec![mark, head, Span::styled(first, quiet)])]
}

/// Its words, dim and slanted, set in under the heading.
fn said_in(text: &str, width: usize) -> Vec<Line> {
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
