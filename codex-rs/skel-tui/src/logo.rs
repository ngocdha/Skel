//! Skel's logo in braille dots: a ring with a gap at its upper right, and an axis through it. It
//! draws itself as the interface opens: the ring from one side of the gap to the other, then
//! the axis in one stroke.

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

// The SVG's own numbers, in its 128-unit box.
const CENTER: (f64, f64) = (64.0, 64.0);
const RADIUS: f64 = 40.0;
/// The ring's two ends, clockwise from the top: it runs from the first to a whole turn.
const OPENS: f64 = 41.0 / 180.0 * PI;
const AXIS: ((f64, f64), (f64, f64)) = ((82.0, 16.0), (46.0, 112.0));
/// Units to a dot: the axis, 96 units tall, fills the rows' 32 dots.
const UNITS: f64 = 96.0 / (ROWS as f64 * 4.0 - 1.0);

/// The logo `after` it began to draw itself; whole from [`DRAWN_IN`] on.
pub(crate) fn rows(after: Duration) -> Vec<Line> {
    let whole = (after.as_secs_f64() / DRAWN_IN.as_secs_f64()).min(1.0);
    // The ring slows down as it closes, and the axis follows it.
    let ring = 1.0 - (1.0 - (whole / 0.7).min(1.0)).powi(3);
    let axis = ((whole - 0.7) / 0.3).clamp(0.0, 1.0);

    let mut dots = [[0u8; COLUMNS]; ROWS];
    let mut struck = [[false; COLUMNS]; ROWS];
    let mut dot = |x: f64, y: f64, on_axis: bool| {
        let left = CENTER.0 - UNITS * COLUMNS as f64;
        let (x, y) = (
            ((x - left) / UNITS).round(),
            ((y - AXIS.0.1) / UNITS).round(),
        );
        if x < 0.0 || y < 0.0 {
            return;
        }
        let (x, y) = (x as usize, y as usize);
        if x >= COLUMNS * 2 || y >= ROWS * 4 {
            return;
        }
        // Braille numbers its dots down the left column, then the right, the last row apart.
        const BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
        dots[y / 4][x / 2] |= BITS[y % 4][x % 2];
        struck[y / 4][x / 2] |= on_axis;
    };
    const STEPS: usize = 400;
    for step in 0..=STEPS {
        let part = step as f64 / STEPS as f64;
        if ring > 0.0 && part <= ring {
            let angle = OPENS + part * (2.0 * PI - OPENS);
            dot(
                CENTER.0 + RADIUS * angle.sin(),
                CENTER.1 - RADIUS * angle.cos(),
                false,
            );
        }
        if axis > 0.0 && part <= axis {
            let ((x0, y0), (x1, y1)) = AXIS;
            dot(x0 + part * (x1 - x0), y0 + part * (y1 - y0), true);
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
    fn the_axis_passes_through_the_gap() {
        // Between the ring's two ends the only dots are the axis's.
        let rows = rows(DRAWN_IN);
        let mut top = rows[0].spans.iter().chain(&rows[1].spans);
        assert!(top.any(|cell| cell.style == style::brand()));
        for row in &rows {
            println!("{}", row.plain());
        }
    }
}
