//! Formulas and diagrams in Skel's look: names in the colour of names, words as they are, and lines that say
//! less than either. `skel-draw` lays them out.

use skel_draw::Ink;
use skel_draw::Row;
use skel_draw::Run;

use crate::printable::unprintable;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::NO_BREAK;

/// The formula that is `tex`, on rows of its own.
pub(super) fn formula(tex: &str, width: usize) -> Option<Vec<Line>> {
    lines(skel_draw::formula(tex, width)?)
}

/// The Mermaid diagram that is `source`.
pub(super) fn diagram(source: &str, width: usize) -> Option<Vec<Line>> {
    lines(skel_draw::diagram(source, width)?)
}

/// The formula that is `tex`, within a line drawn in `look`. It keeps to one row where a row holds it.
pub(super) fn inline(tex: &str, look: Style) -> Option<Line> {
    let mut line = line(&skel_draw::inline_formula(tex)?)?.under(look);
    for span in &mut line.spans {
        span.content = span.content.replace(' ', NO_BREAK.encode_utf8(&mut [0; 4]));
    }
    Some(line)
}

fn lines(rows: Vec<Row>) -> Option<Vec<Line>> {
    rows.iter().map(line).collect()
}

/// `None` where something in `row` could drive the terminal. A label can write any character by its number,
/// and what shows it by that would move the lines beside it, so the source is shown instead.
fn line(row: &Row) -> Option<Line> {
    let safe = row.iter().all(|run| !run.text.contains(unprintable));
    let spans = row
        .iter()
        .map(|run| Span::styled(run.text.as_str(), look(run)));
    safe.then(|| Line::from(spans.collect::<Vec<_>>()))
}

fn look(run: &Run) -> Style {
    let ink = match run.ink {
        Ink::Name => style::code(),
        Ink::Words => Style::new(),
        Ink::Line => style::dim(),
    };
    let bold = if run.bold {
        style::bold()
    } else {
        Style::new()
    };
    let italic = if run.italic {
        style::italic()
    } else {
        Style::new()
    };
    ink.patch(bold).patch(italic)
}
