//! The terminal as the session draws it. Finished blocks are printed once, above a live area,
//! and scroll up into the terminal's own scrollback, so scrolling, selecting and copying them is
//! the terminal's and they survive the session. The live area (what runs now, the composer, an
//! approval) is the only part redrawn: a frame with something finished prints that over it and
//! draws it again below; any other writes only the rows that changed. Each is one synchronized
//! update. For terminals that know none, such as tmux before 3.7, new rows are written over the old
//! ones and only what is left of those is erased, so nothing is blank in between. Every row is at
//! most the width, so the rows drawn are the rows counted.

use std::fmt::Write as _;
use std::io;
use std::io::Write;
use std::sync::Arc;

use crate::style::Paint;
use crate::text::Line;
use crate::wrap::drawn_width;
use crate::wrap::fit;
use crate::wrap::fit_drawn;
use crate::wrap::line_width;

/// How a block is drawn at a width: kept, so that it can be drawn again.
pub(crate) type Draw = Arc<dyn Fn(usize) -> Vec<Line> + Send + Sync>;

/// A finished block.
#[derive(Clone)]
pub(crate) struct Block {
    pub(crate) draw: Draw,
    /// A call: two of these in a row that are drawn in one row each have no blank row between them.
    pub(crate) call: bool,
}

impl Block {
    pub(crate) fn new(draw: impl Fn(usize) -> Vec<Line> + Send + Sync + 'static) -> Self {
        Self {
            draw: Arc::new(draw),
            call: false,
        }
    }

    #[must_use]
    pub(crate) fn call(self) -> Self {
        Self { call: true, ..self }
    }
}

/// Where the composer's cursor goes: a row of the live area and a column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Cursor {
    pub(crate) row: usize,
    pub(crate) column: usize,
}

pub(crate) struct Screen<W: Write> {
    out: W,
    pub(crate) paint: Paint,
    /// The terminal opens an address that is clicked.
    links: bool,
    /// The terminal draws an emoji made of others as one.
    joins: bool,
    /// The live row the terminal's cursor was left on.
    cursor: usize,
    /// The last block printed was tight: the blank row after it is owed to the next one.
    owed: bool,
    /// The live rows as they were drawn last, their widths, and where the cursor was shown: a
    /// frame with as many rows writes only those that differ.
    drawn: Vec<String>,
    widths: Vec<usize>,
    shown: Option<Cursor>,
    /// The window's width since those rows were drawn, when it changed.
    rewrapped: Option<usize>,
}

impl<W: Write> Screen<W> {
    pub(crate) fn new(out: W, paint: Paint) -> Self {
        Self {
            out,
            paint,
            links: false,
            joins: false,
            cursor: 0,
            owed: false,
            drawn: vec![],
            widths: vec![],
            shown: None,
            rewrapped: None,
        }
    }

    /// Whether addresses are links there.
    #[must_use]
    pub(crate) fn linked(self, links: bool) -> Self {
        Self { links, ..self }
    }

    /// Whether an emoji made of others is one sign there.
    #[must_use]
    pub(crate) fn joining(self, joins: bool) -> Self {
        Self { joins, ..self }
    }

    /// Prints `finished` for good, then draws `live` below it, at most `height - 1` rows of it
    /// (its last ones), with the cursor at `cursor` or hidden.
    pub(crate) fn frame(
        &mut self,
        finished: &[Block],
        live: &[Line],
        cursor: Option<Cursor>,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let history = self.printed(finished, width);
        // A blank row owed is drawn live, above the rest.
        let lead = usize::from(self.owed);
        let mut cursor = cursor.map(|c| Cursor {
            row: c.row + lead,
            ..c
        });
        // A row split in two moves the rows under it, the cursor's among them.
        let given = cursor.map(|c| c.row);
        let mut split = vec![Line::default(); lead];
        for (at, line) in live.iter().enumerate() {
            let rows = fit_drawn(line.clone(), width, self.joins);
            if let Some(c) = cursor.as_mut().filter(|_| given > Some(at + lead)) {
                c.row += rows.len() - 1;
            }
            split.extend(rows);
        }
        let room = height.saturating_sub(1).max(1);
        let skipped = split.len().saturating_sub(room);
        let split = &split[skipped..];
        let rows: Vec<String> = split
            .iter()
            .map(|line| {
                let mut row = String::new();
                self.paint.put(&mut row, line, self.links);
                row
            })
            .collect();
        let last = rows.len().saturating_sub(1);
        let cursor = cursor
            .filter(|c| c.row >= skipped && c.row - skipped <= last)
            .map(|c| Cursor {
                row: c.row - skipped,
                column: c.column.min(width.saturating_sub(1)),
            });
        let mut out = String::from("\x1b[?2026h");
        let mut at = self.cursor;
        // After a change of the window nobody knows which rows the terminal has where.
        let known = !self.drawn.is_empty() && self.rewrapped.is_none();
        if known && history.is_empty() {
            if rows == self.drawn && cursor == self.shown {
                return Ok(());
            }
            for (row, text) in rows.iter().enumerate() {
                match self.drawn.get(row) {
                    Some(drawn) if drawn == text => {}
                    Some(_) => {
                        go(&mut out, at, row);
                        out.push('\r');
                        over(&mut out, text, drawn_width(&split[row], self.joins), width);
                        at = row;
                    }
                    None => {
                        // The last row there is may be the window's last, so this can scroll.
                        go(&mut out, at, row.saturating_sub(1));
                        out.push_str("\r\n");
                        out.push_str(text);
                        at = row;
                    }
                }
            }
            if rows.len() < self.drawn.len() {
                go(&mut out, at, rows.len());
                out.push_str("\r\x1b[J");
                go(&mut out, rows.len(), last);
                at = last;
            }
        } else if known {
            go(&mut out, at, 0);
            out.push('\r');
            // The rows of the live area that are yet to be written over.
            let mut left = self.drawn.len();
            for line in &history {
                let mut text = String::new();
                self.paint.put(&mut text, line, self.links);
                let wide = line_width(line);
                if left > 0 && wide > width {
                    // The terminal wraps it, and only it knows into how many rows.
                    out.push_str("\x1b[J");
                    left = 0;
                }
                match left {
                    0 => out.push_str(&text),
                    _ => over(&mut out, &text, wide, width),
                }
                out.push_str("\r\n");
                left = left.saturating_sub(1);
            }
            for (row, text) in rows.iter().enumerate() {
                if row > 0 {
                    out.push_str("\r\n");
                }
                match left {
                    0 => out.push_str(text),
                    _ => over(&mut out, text, drawn_width(&split[row], self.joins), width),
                }
                left = left.saturating_sub(1);
            }
            at = last;
            if left > 0 {
                // Without a row of its own the cursor stands on the first one left over.
                let down = usize::from(!rows.is_empty());
                go(&mut out, 0, down);
                out.push_str("\r\x1b[J");
                go(&mut out, down, 0);
            }
        } else {
            self.erase_into(&mut out);
            for line in &history {
                self.paint.put(&mut out, line, self.links);
                out.push_str("\r\n");
            }
            out.push_str(&rows.join("\r\n"));
            at = last;
        }
        match cursor {
            Some(Cursor { row, column }) => {
                go(&mut out, at, row);
                out.push('\r');
                if column > 0 {
                    let _ = write!(out, "\x1b[{column}C");
                }
                out.push_str("\x1b[?25h");
                at = row;
            }
            None => out.push_str("\x1b[?25l"),
        }
        self.cursor = at;
        self.widths = (split.iter().map(|row| drawn_width(row, self.joins))).collect();
        self.drawn = rows;
        self.shown = cursor;
        self.rewrapped = None;
        out.push_str("\x1b[?2026l");
        self.send(&out)
    }

    /// The rows of `blocks`, a blank row between them but for two tight ones.
    fn printed(&mut self, blocks: &[Block], width: usize) -> Vec<Line> {
        let mut out = vec![];
        for block in blocks {
            let lines = (block.draw)(width);
            if lines.is_empty() {
                continue;
            }
            let tight = block.call && lines.len() == 1;
            if self.owed && !tight {
                out.push(Line::default());
            }
            out.extend(lines.into_iter().flat_map(|line| match line.whole {
                true => vec![line],
                false => fit(line, width),
            }));
            self.owed = tight;
            if !tight {
                out.push(Line::default());
            }
        }
        out
    }

    /// The window changed, and is now `width` wide: the next frame draws every live row. It may
    /// change several times before that, so nothing is worked out here.
    pub(crate) fn resized(&mut self, width: usize) {
        self.rewrapped = Some(width.max(1));
        self.drawn.clear();
    }

    /// How far below the live area's top the terminal's cursor is. In a narrower window the
    /// terminal wrapped the rows that are wider than it.
    fn depth(&self) -> usize {
        let Some(width) = self.rewrapped else {
            return self.cursor;
        };
        let rows = |wide: &usize| wide.div_ceil(width).max(1);
        let above: usize = self.widths.iter().take(self.cursor).map(rows).sum();
        let own = self.widths.get(self.cursor).copied().unwrap_or(0);
        let column = match self.shown {
            Some(cursor) => cursor.column,
            None => own.saturating_sub(1),
        };
        above + column / width
    }

    /// Takes the live area away and leaves the cursor where it started, shown: for leaving, or
    /// for handing the terminal to something else for a while.
    pub(crate) fn clear(&mut self) -> io::Result<()> {
        let mut out = String::from("\x1b[?2026h");
        self.erase_into(&mut out);
        if self.owed {
            out.push_str("\r\n");
        }
        self.forget();
        out.push_str("\x1b[?25h\x1b[?2026l");
        self.send(&out)
    }

    /// An empty screen, what it showed pushed up into the scrollback: part of the transcript is
    /// drawn again under it.
    pub(crate) fn turn_page(&mut self, height: usize) -> io::Result<()> {
        let mut out = String::from("\x1b[?2026h");
        self.erase_into(&mut out);
        let _ = write!(out, "\x1b[{height};1H{}\x1b[H\x1b[J", "\n".repeat(height));
        self.forget();
        out.push_str("\x1b[?2026l");
        self.send(&out)
    }

    fn forget(&mut self) {
        self.owed = false;
        self.drawn.clear();
        self.widths.clear();
        self.shown = None;
        self.rewrapped = None;
        self.cursor = 0;
    }

    fn erase_into(&self, out: &mut String) {
        let depth = self.depth();
        if depth > 0 {
            let _ = write!(out, "\x1b[{depth}A");
        }
        out.push_str("\r\x1b[J");
    }

    fn send(&mut self, out: &str) -> io::Result<()> {
        self.out.write_all(out.as_bytes())?;
        self.out.flush()
    }

    pub(crate) fn output(&mut self) -> &mut W {
        &mut self.out
    }
}

/// Writes `text`, `wide` columns of a window `width` wide, over a row that may hold something else,
/// from its start.
fn over(out: &mut String, text: &str, wide: usize, width: usize) {
    if text.contains("\x1b[K") {
        // It has a ground of its own, which is drawn to the window's edge first.
        out.push_str(text);
    } else if wide < width {
        out.push_str(text);
        out.push_str("\x1b[K");
    } else {
        // After a full row this would erase its last column. And a sign that some terminals draw
        // narrower than others would leave the old one there.
        out.push_str("\x1b[2K");
        out.push_str(text);
    }
}

/// Moves the terminal's cursor from live row `from` to row `to`.
fn go(out: &mut String, from: usize, to: usize) {
    if to < from {
        let _ = write!(out, "\x1b[{}A", from - to);
    } else if to > from {
        let _ = write!(out, "\x1b[{}B", to - from);
    }
}

#[cfg(test)]
#[path = "screen_tests.rs"]
mod tests;
