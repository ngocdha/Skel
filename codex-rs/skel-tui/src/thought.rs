//! What the model says of its reasoning: a peek at its latest rows while it thinks, then one row
//! in the transcript with its first line, which says so where Ctrl+O shows more.

use std::time::Duration;

use crate::cells::clock;
use crate::markdown;
use crate::pace::Pace;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::cut;
use crate::wrap::width as columns;

/// The most rows of a thought shown while it grows, and how many rows of the window each takes.
const PEEK: usize = 6;
const SHARE: usize = 6;
/// What opens a thought, at the end of its row.
const OPENS: &str = " · ctrl+o";
/// Fewer columns of words than this say nothing.
const WORDS: usize = 8;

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

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn says(&self) -> bool {
        !self.text.trim().is_empty()
    }

    pub(crate) fn frame(&mut self) {
        self.shown = self.pace.step(&self.text);
    }

    /// Its latest rows, over the word that says that the model thinks: more in a higher window, and
    /// two in a low one.
    pub(crate) fn live(&self, width: usize, height: usize) -> Vec<Line> {
        // Only its end is drawn, so only its end is read: a long one costs no more per frame.
        let shown = self.text.get(..self.shown).unwrap_or_default();
        let tail = shown.len().saturating_sub(2_000);
        let tail = (tail..=shown.len()).find(|at| shown.is_char_boundary(*at));
        let tail = shown.get(tail.unwrap_or(0)..).unwrap_or_default();
        let words = quietly(markdown::growing(tail, within(width)));
        let worded = words
            .into_iter()
            .filter(|row| !row.plain().trim().is_empty());
        let worded: Vec<Line> = worded.collect();
        let most = (height / SHARE).clamp(2, PEEK);
        worded[worded.len().saturating_sub(most)..].to_vec()
    }

    /// Its words; `None` when it said nothing.
    pub(crate) fn end(self) -> Option<String> {
        self.says().then_some(self.text)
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
pub(crate) fn folds(text: &str, took: Option<Duration>, width: usize) -> bool {
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    let first = first(text);
    lines.count() > 1 || columns(&first) > room(&head(took), width)
}

fn head(took: Option<Duration>) -> String {
    match took {
        Some(took) => format!("  Thought for {}", clock(took.as_secs())),
        None => "  Thought".into(),
    }
}

/// The columns left for its words after `head` and the point between them.
fn room(head: &str, width: usize) -> usize {
    width.saturating_sub(columns(head) + 3)
}

/// A thought in the transcript, an aside. It says how long it took only where its words were seen
/// to come: Skel's engine hands a response on once it is whole.
pub(crate) fn kept(text: &str, took: Option<Duration>, width: usize, open: bool) -> Vec<Line> {
    if open {
        let mut rows = vec![Line::styled(head(took), style::dim())];
        rows.extend(said_in(text, width));
        return rows;
    }
    vec![row(text, took, width, folds(text, took, width))]
}

/// Its row while the answer under it is still written: nothing opens it yet.
pub(crate) fn growing(text: &str, took: Option<Duration>, width: usize) -> Line {
    row(text, took, width, false)
}

/// Its first line, and with `opens` the key that shows the rest. In a narrow window the words give
/// way before the key does.
fn row(text: &str, took: Option<Duration>, width: usize, opens: bool) -> Line {
    let head = head(took);
    let (all, key) = (room(&head, width), columns(OPENS));
    let opens = opens && columns(&head) + key <= width;
    let room = if opens { all.saturating_sub(key) } else { all };
    let mut spans = vec![Span::styled(head, style::dim())];
    if room >= WORDS || !opens {
        let quiet = style::dim().patch(style::italic());
        let words = format!(" · {}", cut(&first(text), room));
        spans.push(Span::styled(words, quiet));
    }
    if opens {
        spans.push(Span::styled(OPENS, style::dim()));
    }
    Line::from(spans)
}

/// Its words, dim and slanted, set in under the heading.
pub(crate) fn said_in(text: &str, width: usize) -> Vec<Line> {
    quietly(markdown::answer(text, within(width), true))
}

/// The columns its words have in a window `width` wide.
fn within(width: usize) -> usize {
    width.saturating_sub(2).max(8)
}

fn quietly(rows: Vec<Line>) -> Vec<Line> {
    let quiet = style::dim().patch(style::italic());
    rows.into_iter()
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

#[cfg(test)]
mod tests {
    use super::*;

    const TOOK: Option<Duration> = Some(Duration::from_secs(12));

    fn row(text: &str, width: usize) -> String {
        let rows = kept(text, TOOK, width, false);
        assert_eq!(rows.len(), 1);
        rows[0].plain()
    }

    #[test]
    fn a_thought_with_more_in_it_says_what_opens_it() {
        assert_eq!(row("Look here.", 60), "  Thought for 12s · Look here.");
        let more = "Where does it stop?\n\nAt the last newline.";
        assert_eq!(
            row(more, 60),
            "  Thought for 12s · Where does it stop? · ctrl+o"
        );
        let long = "word ".repeat(40);
        assert!(row(&long, 60).ends_with("… · ctrl+o"));
        // The words go before the key, and the key before a row too wide.
        assert_eq!(row(more, 30), "  Thought for 12s · ctrl+o");
        for width in 1..90 {
            for text in [more, &long, "Look here."] {
                let row = row(text, width);
                assert!(columns(&row) <= width.max(21), "{width}: {row}");
                assert!(!row.contains("ctrl+o") || folds(text, TOOK, width));
            }
        }
        assert!(!growing(more, TOOK, 60).plain().contains("ctrl+o"));
        let open = kept(more, TOOK, 60, true);
        assert!(!open.iter().any(|row| row.plain().contains("ctrl+o")));
    }

    #[test]
    fn a_higher_window_shows_more_of_it_while_it_grows() {
        let mut thought = Thought::default();
        thought.more(&"Another step of it.\n\n".repeat(20));
        (0..200).for_each(|_| thought.frame());
        let rows = |height| thought.live(60, height).len();
        assert_eq!([16, 24, 30, 40, 90].map(rows), [2, 4, 5, 6, 6]);
    }
}
