//! Skel's logo in braille dots: a ring cut in two by an axis, its halves slid apart along it.
//! It draws itself as the interface opens: both halves at once, then the axis in one stroke.

use std::f64::consts::PI;
use std::time::Duration;

use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;

/// How long the logo takes to draw itself.
pub(crate) const DRAWN_IN: Duration = Duration::from_millis(900);

/// The columns and rows it takes.
pub(crate) const COLUMNS: usize = 16;
pub(crate) const ROWS: usize = 8;

// The drawing's shape, in dots and fitted to them: with the SVG's own numbers its edges are jagged.
/// How thick the pen is.
const PEN: f64 = 2.8;
const RADIUS: f64 = 12.0;
/// How far the axis goes to the left for each row of dots. A third makes all its steps alike.
const LEANS: f64 = 1.0 / 3.0;
/// How far each half is slid, the right one down the axis and the left one up.
const SLID: f64 = 2.4;
/// What is left open between the axis and each end of a half, as an angle.
const OPEN: f64 = 35.0 / 180.0 * PI;

/// The logo `after` it began to draw itself; whole from [`DRAWN_IN`] on.
pub(crate) fn rows(after: Duration) -> Vec<Line> {
    let whole = (after.as_secs_f64() / DRAWN_IN.as_secs_f64()).min(1.0);
    // The halves slow down as they end, and the axis follows them.
    let halves = 1.0 - (1.0 - (whole / 0.7).min(1.0)).powi(3);
    let axis = ((whole - 0.7) / 0.3).clamp(0.0, 1.0);

    // One dot's way down the axis.
    let length = LEANS.hypot(1.0);
    let (along, down) = (-LEANS / length, 1.0 / length);
    let reach = (ROWS as f64 * 4.0 - PEN) / 2.0 * length;
    let on_axis = |x: f64, y: f64| {
        let at = (x * along + y * down).clamp(-reach, reach * (2.0 * axis - 1.0));
        axis > 0.0 && (x - at * along).hypot(y - at * down) <= PEN / 2.0
    };
    // A half that begins at `from`, clockwise from the top, and is slid by `slid`.
    let on_half = |x: f64, y: f64, from: f64, slid: f64| {
        let (x, y) = (x - slid * along, y - slid * down);
        let (first, last) = (OPEN, OPEN + halves * (PI - 2.0 * OPEN));
        let angle = (x.atan2(-y) - from).rem_euclid(2.0 * PI);
        let off = if (first..=last).contains(&angle) {
            (x.hypot(y) - RADIUS).abs()
        } else {
            let to = |end: f64| {
                let end = from + end;
                (x - RADIUS * end.sin()).hypot(y + RADIUS * end.cos())
            };
            to(first).min(to(last))
        };
        halves > 0.0 && off <= PEN / 2.0
    };
    // The axis's upper end.
    let leans = LEANS.atan();

    let mut dots = [[0u8; COLUMNS]; ROWS];
    let mut struck = [[false; COLUMNS]; ROWS];
    for row in 0..ROWS * 4 {
        for column in 0..COLUMNS * 2 {
            // From the middle, which lies between four dots.
            let x = column as f64 - (COLUMNS as f64 - 0.5);
            let y = row as f64 - (ROWS as f64 * 2.0 - 0.5);
            let axis = on_axis(x, y);
            if axis || on_half(x, y, leans, SLID) || on_half(x, y, leans + PI, -SLID) {
                // Braille numbers its dots down the left column, then the right, the last row apart.
                const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
                dots[row / 4][column / 2] |= BITS[row % 4][column % 2];
                struck[row / 4][column / 2] |= axis;
            }
        }
    }
    dots.iter()
        .zip(&struck)
        .map(|(row, struck)| {
            let cells = row.iter().zip(struck).map(|(bits, struck)| {
                let cell = match bits {
                    0 => ' ',
                    bits => char::from_u32(0x2800 + u32::from(*bits)).unwrap_or(' '),
                };
                let look = if *struck {
                    style::brand()
                } else {
                    Style::new()
                };
                Span::styled(cell, look)
            });
            Line::from(cells.collect::<Vec<_>>())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dots(after: Duration) -> usize {
        let rows = rows(after);
        assert_eq!(rows.len(), ROWS);
        rows.iter()
            .flat_map(|row| row.plain().chars().collect::<Vec<_>>())
            .map(|c| (c as u32).saturating_sub(0x2800).count_ones() as usize)
            .sum()
    }

    #[test]
    fn it_draws_itself_and_stays() {
        let (half, whole) = (dots(DRAWN_IN / 5), dots(DRAWN_IN));
        assert!(0 < half && half < whole, "{half} of {whole}");
        assert_eq!(whole, dots(DRAWN_IN * 9));
    }

    #[test]
    fn the_axis_stands_between_the_halves() {
        // Each row has one unbroken piece of it, and what is beside it is the halves'.
        let rows = rows(DRAWN_IN);
        for row in &rows {
            let struck = |cell: &Span| cell.style == style::brand();
            let first = row.spans.iter().position(struck).unwrap();
            let last = row.spans.iter().rposition(struck).unwrap();
            assert!(row.spans[first..=last].iter().all(struck));
        }
        // The left half is the higher one: the first row has nothing right of the axis, and the
        // last nothing left of it.
        let sides = |row: &Line| {
            let cells: Vec<_> = row.spans.iter().collect();
            let mut sides = cells.split(|cell| cell.style == style::brand());
            let any = |side: &[&Span]| side.iter().any(|cell| cell.content != " ");
            (any(sides.next().unwrap()), any(sides.next_back().unwrap()))
        };
        assert_eq!(sides(&rows[0]), (true, false));
        assert_eq!(sides(&rows[ROWS - 1]), (false, true));
        for row in &rows {
            println!("{}", row.plain());
        }
    }
}
