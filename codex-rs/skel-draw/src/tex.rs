//! TeX formulas, laid out in the cells of a terminal.

mod inline;
mod layout;
mod parse;
mod symbols;

use crate::Ink;
use crate::Row;
use crate::Run;
use crate::trimmed;
use layout::Cell;
use layout::Layout;
use layout::Options;

/// The bytes of the longest formula that is laid out.
const MOST: usize = 4096;

pub(crate) fn display(source: &str, width: usize) -> Option<Vec<Row>> {
    let node = parse::parse(short(source)?).ok()?;
    let layout = layout::layout(&node, &Options::default())?;
    if layout.width > width {
        return None;
    }
    rows(&layout)
}

pub(crate) fn inline_row(source: &str) -> Option<Row> {
    rows(&inline::render(short(source)?)?)?.pop()
}

fn short(source: &str) -> Option<&str> {
    (source.len() <= MOST).then_some(source)
}

/// The rows of `layout`, unless there is nothing to see in them. The colors that a formula asks for are left out.
fn rows(layout: &Layout) -> Option<Vec<Row>> {
    let rows: Vec<Row> = layout.cells.iter().map(|cells| row(cells)).collect();
    rows.iter().any(|row| !row.is_empty()).then_some(rows)
}

fn row(cells: &[Option<Cell>]) -> Row {
    let mut row = Row::new();
    let mut column = 0;
    while let Some(cell) = cells.get(column) {
        let cell = cell.as_ref();
        let text = cell.map_or(" ", |cell| cell.text.as_str());
        let run = Run {
            text: text.to_owned(),
            ink: Ink::Words,
            bold: cell.is_some_and(|cell| cell.style.bold),
            italic: cell.is_some_and(|cell| cell.style.italic),
        };
        crate::push(&mut row, run);
        // A wide glyph has the next cell too.
        column += usize::try_from(layout::cell_width(text)).map_or(1, |cells| cells.max(1));
    }
    trimmed(row)
}
