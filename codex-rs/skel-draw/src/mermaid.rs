//! Mermaid flowcharts and sequence diagrams. Upstream also draws state diagrams, Gantt charts, Git
//! graphs and timelines, which are rare in answers about code and are 5,000 more lines.

mod core;
mod flowchart;
mod sequence;

use crate::Ink;
use crate::Row;
use crate::Run;
use crate::trimmed;
use core::canvas::Canvas;
use core::canvas::Cell;
use core::canvas::TRIM_BOTH;
use core::drawing::is_arrow_head;

/// The bytes and the lines of the longest source that is laid out. The layout tries many ways for each edge,
/// and the interface waits for it.
const MAX_BYTES: usize = 8 * 1024;
const MAX_LINES: usize = 120;
/// The columns that a diagram is laid out in at the most.
const MAX_WIDTH: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Flowchart,
    Sequence,
}

/// An otherwise valid diagram has something that is not drawn here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SyntaxError {
    pub(crate) kind: Kind,
    /// From 1.
    pub(crate) line: usize,
    pub(crate) source: String,
    pub(crate) reason: String,
}

impl SyntaxError {
    pub(crate) fn new(kind: Kind, line: usize, source: &str, reason: &str) -> Self {
        Self {
            kind,
            line,
            source: source.to_string(),
            reason: reason.to_string(),
        }
    }

    pub(crate) fn unsupported(kind: Kind, line: usize, source: &str) -> Self {
        Self::new(kind, line, source, "Unsupported syntax")
    }
}

/// The kind of diagram that the first line with something on it names.
fn detect(source: &str) -> Option<Kind> {
    if source.len() > MAX_BYTES || source.lines().count() > MAX_LINES {
        return None;
    }
    if flowchart::parser::is_flowchart(source) {
        return Some(Kind::Flowchart);
    }
    sequence::parser::is_sequence(source).then_some(Kind::Sequence)
}

pub(crate) fn render(source: &str, width: usize) -> Option<Vec<Row>> {
    let most = i32::try_from(width.min(MAX_WIDTH)).ok()?;
    core::budget::begin();
    let rows = match detect(source)? {
        Kind::Flowchart => {
            use flowchart::drawing::Style;
            let diagram = flowchart::parser::parse(source).ok()?;
            let options = flowchart::layout::Options {
                compact: true,
                layout_max_width: Some(most),
            };
            let grid = flowchart::drawing::draw(&diagram, &options)?;
            fits(&grid, width)?;
            rows(&grid, |cell, style| match style {
                Style::Node | Style::GroupLabel => Ink::Name,
                Style::Label => Ink::Words,
                Style::Edge if is_arrow_head(&cell.ch) => Ink::Words,
                Style::Border | Style::Edge | Style::Group => Ink::Line,
            })
        }
        Kind::Sequence => {
            use sequence::drawing::Style;
            let diagram = sequence::parser::parse(source).ok()?;
            let grid = sequence::drawing::draw(&diagram, true).ok()?;
            fits(&grid, width)?;
            rows(&grid, |_, style| match style {
                Style::Participant => Ink::Name,
                Style::Words => Ink::Words,
                Style::Line => Ink::Line,
            })
        }
    };
    (!rows.is_empty()).then_some(rows)
}

fn fits<S: Copy + PartialEq>(grid: &Canvas<S>, width: usize) -> Option<()> {
    let own = usize::try_from(grid.text_width(TRIM_BOTH)).ok()?;
    (own <= width).then_some(())
}

fn rows<S: Copy + PartialEq>(grid: &Canvas<S>, ink: impl Fn(&Cell<S>, S) -> Ink) -> Vec<Row> {
    let ink = |cell: &Cell<S>| cell.style.map_or(Ink::Line, |style| ink(cell, style));
    let key = |cell: &Cell<S>| (ink(cell), cell.attributes);
    let rows = grid.runs(TRIM_BOTH, key).into_iter().map(|runs| {
        let mut row = Row::new();
        for (text, cell) in runs {
            let run = Run {
                text,
                ink: ink(cell),
                bold: cell.attributes & flowchart::drawing::bold() != 0,
                italic: cell.attributes & flowchart::drawing::italic() != 0,
            };
            crate::push(&mut row, run);
        }
        trimmed(row)
    });
    rows.collect()
}
