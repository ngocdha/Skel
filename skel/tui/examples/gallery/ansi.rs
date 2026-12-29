//! Reads one frame back from the text that a terminal would get.

use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Colour {
    /// One of the terminal's own sixteen.
    Own(u8),
    /// One of the 256.
    Indexed(u8),
    Rgb([u8; 3]),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub text: Option<Colour>,
    pub ground: Option<Colour>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underlined: bool,
    pub reversed: bool,
    pub struck: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub spans: Vec<(String, Style)>,
    pub width: usize,
    /// What the rest of the row was erased to.
    pub fill: Option<Colour>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub rows: Vec<Row>,
    /// The row and the column of the cursor, where it shows.
    pub cursor: Option<(usize, usize)>,
}

/// `text` as a terminal shows it. It is one whole frame, so nothing in it is written over: anything
/// else is an error, and so is a sequence that the interface did not send when this was written. A
/// row wider than `width` goes on in the next one.
pub fn read(text: &str, width: usize) -> Result<Frame, String> {
    let mut rows = vec![Row::default()];
    let (mut at, mut column, mut style) = (0, 0, Style::default());
    let mut cursor = false;
    let mut rest = text.chars();
    while let Some(c) = rest.next() {
        match c {
            '\r' => column = 0,
            '\n' => {
                at += 1;
                if at == rows.len() {
                    rows.push(Row::default());
                }
            }
            '\x1b' => {
                if rest.next() != Some('[') {
                    return Err("an escape sequence of an unknown kind".into());
                }
                let mut codes = String::new();
                let last = loop {
                    match rest.next() {
                        Some(c @ '\x40'..='\x7e') => break c,
                        Some(c) => codes.push(c),
                        None => return Err("an escape sequence without its end".into()),
                    }
                };
                let count = || codes.parse::<usize>().map_err(|_| format!("CSI {codes}"));
                match (last, codes.as_str()) {
                    ('m', _) => sgr(&mut style, &codes)?,
                    ('K', "") => rows[at].fill = style.ground,
                    ('A', _) => at = at.saturating_sub(count()?),
                    ('B', _) => at += count()?,
                    ('C', _) => column += count()?,
                    ('h' | 'l', "?25") => cursor = last == 'h',
                    // One update, on a screen that is empty already.
                    ('h' | 'l', "?2026") | ('J', "") => {}
                    _ => return Err(format!("unknown: CSI {codes}{last}")),
                }
            }
            c => {
                if column + c.width().unwrap_or(0) > width && at + 1 == rows.len() {
                    rows.push(Row::default());
                    (at, column) = (at + 1, 0);
                }
                let row = rows.get_mut(at).ok_or("text under the last row")?;
                if column != row.width {
                    return Err(format!("row {at} is written over at column {column}"));
                }
                match row.spans.last_mut() {
                    Some((text, own)) if *own == style => text.push(c),
                    _ => row.spans.push((c.into(), style)),
                }
                row.width += c.width().unwrap_or(0);
                column = row.width;
            }
        }
    }
    let cursor = cursor.then_some((at, column));
    Ok(Frame { rows, cursor })
}

fn sgr(style: &mut Style, codes: &str) -> Result<(), String> {
    let unknown = || format!("unknown: SGR {codes}");
    let numbers: Result<Vec<u8>, _> = codes.split(';').map(str::parse).collect();
    let numbers = numbers.map_err(|_| unknown())?;
    let mut rest = numbers.as_slice();
    while let [code, after @ ..] = rest {
        rest = after;
        match code {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underlined = true,
            7 => style.reversed = true,
            9 => style.struck = true,
            30..=37 => style.text = Some(Colour::Own(code - 30)),
            38 | 48 => {
                let colour = match rest {
                    [5, index, after @ ..] => {
                        rest = after;
                        Colour::Indexed(*index)
                    }
                    [2, r, g, b, after @ ..] => {
                        rest = after;
                        Colour::Rgb([*r, *g, *b])
                    }
                    _ => return Err(unknown()),
                };
                if *code == 38 {
                    style.text = Some(colour);
                } else {
                    style.ground = Some(colour);
                }
            }
            _ => return Err(unknown()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_read_back() {
        let text = "\x1b[?2026h\r\x1b[Jone\r\n\x1b[48;2;1;2;3m\x1b[K\x1b[0m\x1b[1;32m日\x1b[0m!\
                    \x1b[1A\r\x1b[2C\x1b[?25h\x1b[?2026l";
        let frame = read(text, 80).unwrap();
        assert_eq!(frame.cursor, Some((0, 2)));
        assert_eq!(frame.rows[0].spans, [("one".into(), Style::default())]);
        let green = Style {
            text: Some(Colour::Own(2)),
            bold: true,
            ..Style::default()
        };
        assert_eq!(frame.rows[1].width, 3);
        assert_eq!(frame.rows[1].fill, Some(Colour::Rgb([1, 2, 3])));
        assert_eq!(
            frame.rows[1].spans,
            [("日".into(), green), ("!".into(), Style::default())]
        );
    }

    #[test]
    fn what_it_cannot_show_is_an_error() {
        for text in [
            "one\rtwo",
            "\x1b[5m",
            "\x1b[2;2H",
            "\x1b]0;title\x07",
            "\x1b[1",
        ] {
            assert!(read(text, 80).is_err(), "{text:?}");
        }
    }
}
