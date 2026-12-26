//! Draws what a model writes for a renderer, TeX formulas and Mermaid diagrams, as rows of text for a
//! terminal. A pure function of the source and a width: nothing here reads a file or starts a program.
//!
//! Ported from [opencode-native](https://github.com/anomalyco/opencode/tree/cli-rs-v0.1.0-preview.10/packages/cli-rs)
//! 0.1.0-preview.10 (MIT), the crates `latex` and `mermaid`. See the `NOTICE`. The parsers and the
//! layouts are as they are there, with options that Skel has no use for, so that a later fix can be taken over. What
//! differs: only flowcharts and
//! sequence diagrams are drawn, a reply and a dotted edge are dashed, heads are thin, and what is drawn has
//! an [`Ink`] in place of a color. "TS" in a comment is the TypeScript renderer that upstream ported.

// As upstream: patterns that are written here always compile, and a stack is popped after it was pushed.
#![allow(clippy::expect_used, clippy::unwrap_used)]
// Bounds are kept in upstream's `right = left + width - 1` form.
#![allow(clippy::int_plus_one)]

mod mermaid;
mod tex;

use std::cell::Cell;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;

/// What a piece of a drawing is, for whoever colors it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    /// The name of a thing: a node or a participant.
    Name,
    /// Any other words, all of a formula, and the head of an arrow, which says where it leads.
    Words,
    /// A border, an edge, a lifeline.
    Line,
}

/// Text of a drawing in one look.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub ink: Ink,
    pub bold: bool,
    pub italic: bool,
}

/// A row of a drawing, from its left.
pub type Row = Vec<Run>;

/// The Mermaid diagram that `source` describes, in at most `width` columns. `None` where it is none that is
/// drawn here, or has no room.
pub fn diagram(source: &str, width: usize) -> Option<Vec<Row>> {
    drawn(|| mermaid::render(source, width))
}

/// `tex` as a formula of its own, in at most `width` columns. `None` where it is not understood, or has no room.
pub fn formula(tex: &str, width: usize) -> Option<Vec<Row>> {
    drawn(|| tex::display(tex, width))
}

/// `tex` within a line of text.
pub fn inline_formula(tex: &str) -> Option<Row> {
    drawn(|| tex::inline_row(tex))
}

thread_local! {
    static DRAWING: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread is in the middle of a drawing. A panic is caught then, and a hook has nothing to do.
pub fn drawing() -> bool {
    DRAWING.get()
}

/// What `draw` returns. A fault in a layout costs the drawing and not the session: the source is shown then.
fn drawn<T>(draw: impl FnOnce() -> Option<T>) -> Option<T> {
    DRAWING.set(true);
    let drawn = catch_unwind(AssertUnwindSafe(draw));
    DRAWING.set(false);
    drawn.ok().flatten()
}

/// Adds `run` to `row`, to the last one where that looks the same.
fn push(row: &mut Row, run: Run) {
    let look = |run: &Run| (run.ink, run.bold, run.italic);
    match row.last_mut() {
        Some(last) if look(last) == look(&run) => last.text.push_str(&run.text),
        _ => row.push(run),
    }
}

/// `row` without the blanks at its end.
fn trimmed(mut row: Row) -> Row {
    while let Some(last) = row.last_mut() {
        last.text.truncate(last.text.trim_end_matches(' ').len());
        if !last.text.is_empty() {
            break;
        }
        row.pop();
    }
    row
}

#[cfg(test)]
mod tests;
