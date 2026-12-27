//! The composer drawn: its rows after the prompt at a width, and where the cursor is among them.

use crate::text::Line;
use crate::text::Span;
use crate::text::Style;

use super::Composer;
use crate::printable::unprintable;
use crate::style;
use crate::wrap::cells;
use crate::wrap::width as columns;

impl Composer {
    /// The rows the composer takes at `width`, after `prompt`, and where its cursor is among them.
    /// Words wrap whole; a word wider than a row breaks where it reaches the edge. A tab is drawn as
    /// one space.
    pub(crate) fn render(
        &self,
        prompt: &Span,
        placeholder: &str,
        width: usize,
    ) -> (Vec<Line>, (usize, usize)) {
        let indent = columns(&prompt.content);
        let room = width.saturating_sub(indent).max(1);
        let text = self.drawn();
        let (places, end) = places(&text, room, self.joins);
        let mut rows: Vec<Vec<Span>> = vec![Vec::new(); end.0 + 1];
        let selection = self.selection();
        for (index, (c, place)) in text.iter().zip(&places).enumerate() {
            let Place::Shown(row, _) = *place else {
                continue;
            };
            let selected = (selection.as_ref()).is_some_and(|range| range.contains(&index));
            let appearance = match selected {
                true => Style::new().with(crate::text::REVERSED),
                false => Style::new(),
            };
            let character = *c;
            let row = &mut rows[row];
            if let Some(last) = row.last_mut().filter(|span| span.style == appearance) {
                last.content.push(character);
            } else {
                row.push(Span::styled(character.to_string(), appearance));
            }
        }
        let (row, column) = places.get(self.at).map_or(end, |place| place.cursor());
        let cursor = (row, indent + column);
        let pad = " ".repeat(indent);
        let lines = rows
            .into_iter()
            .enumerate()
            .map(|(at, row)| {
                let lead = if at == 0 {
                    prompt.clone()
                } else {
                    Span::raw(pad.clone())
                };
                match (self.text.is_empty(), at) {
                    (true, 0) => Line::from(vec![
                        lead,
                        Span::styled(placeholder.to_string(), style::dim()),
                    ]),
                    _ => Line::from(std::iter::once(lead).chain(row).collect::<Vec<_>>()),
                }
            })
            .collect();
        (lines, cursor)
    }

    /// The characters as they are drawn. A file's name or the editor's text can hold anything:
    /// what could drive the terminal is drawn as a stand-in as wide as one character, and still
    /// sent as it is.
    fn drawn(&self) -> Vec<char> {
        let drawn = |c: &char| match *c {
            '\n' => '\n',
            '\t' => ' ',
            c if unprintable(c) => '\u{fffd}',
            c => c,
        };
        self.text.iter().map(drawn).collect()
    }

    /// Where the cursor stands on each character and after the last, in the rows drawn.
    pub(super) fn cursors(&self) -> Vec<(usize, usize)> {
        // Where the width is not known only its own lines are rows.
        let room = self.room.unwrap_or(usize::MAX / 2);
        let (places, end) = places(&self.drawn(), room, self.joins);
        let places = places.iter().map(|place| place.cursor());
        places.chain(std::iter::once(end)).collect()
    }
}

/// Where a character goes: on a row at a column, or nowhere drawn (a line break, a space that
/// would pass the edge), with where the cursor stands on it.
#[derive(Clone, Copy)]
enum Place {
    Shown(usize, usize),
    Hanging(usize, usize),
}

impl Place {
    /// On a space past the edge, or a line's end, the cursor stands where the next goes.
    fn cursor(self) -> (usize, usize) {
        let (Self::Shown(row, column) | Self::Hanging(row, column)) = self;
        (row, column)
    }
}

/// Where each of `text`'s characters goes at `room` columns, and where its end is: a word moves
/// to the next row when it does not fit this one but fits a row, and one wider than a row breaks
/// at the edge. `joins` is as [`cells`] has it.
fn places(text: &[char], room: usize, joins: bool) -> (Vec<Place>, (usize, usize)) {
    let cells = cells(&text.iter().collect::<String>(), joins);
    let mut places = Vec::with_capacity(text.len());
    let (mut row, mut column) = (0, 0);
    for (at, c) in text.iter().enumerate() {
        if *c == '\n' {
            places.push(Place::Hanging(row, column));
            (row, column) = (row + 1, 0);
            continue;
        }
        let w = cells[at];
        if *c == ' ' && column + w > room {
            places.push(Place::Hanging(row + 1, 0));
            continue;
        }
        let starts = *c != ' '
            && at
                .checked_sub(1)
                .is_none_or(|before| text[before] == ' ' || text[before] == '\n');
        if starts && column > 0 {
            let word: usize = (text[at..].iter().zip(&cells[at..]))
                .take_while(|(c, _)| **c != ' ' && **c != '\n')
                .map(|(_, w)| w)
                .sum();
            if column + word > room && word <= room {
                (row, column) = (row + 1, 0);
            }
        }
        if column + w > room {
            (row, column) = (row + 1, 0);
        }
        places.push(Place::Shown(row, column));
        column += w;
    }
    let end = match column >= room {
        true => (row + 1, 0),
        false => (row, column),
    };
    (places, end)
}
