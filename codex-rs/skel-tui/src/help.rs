//! The keys and the commands, told by `/help` and in short by a `?` typed alone, and the
//! rows of two columns that both of them and `/status` are drawn in.

use crate::cells::filled;
use crate::keys::COMMANDS;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::line_width;
use crate::wrap::width as columns;
use crate::wrap::wrap;

type Pair = (&'static str, &'static str);

/// The keys, by what the person is doing.
const KEYS: [(&str, &[Pair]); 4] = [
    (
        "Ask",
        &[
            ("enter", "send, or tell the running turn now"),
            ("tab", "keep it for after the turn; ↑ takes it back"),
            (
                "shift+enter",
                "a new line (also ctrl+j, or a line that ends in \\)",
            ),
            ("@name", "a file of the project"),
            ("↑ ↓", "earlier prompts (also ctrl+p, ctrl+n)"),
            ("ctrl+r", "the last earlier prompt with the words typed"),
        ],
    ),
    (
        "Edit",
        &[
            (
                "ctrl+a ctrl+e",
                "to the start or the end of the line (also home, end)",
            ),
            ("shift+← →", "select (also shift with home, end)"),
            ("alt+b alt+f", "a word back or on (also alt+← alt+→)"),
            ("ctrl+u ctrl+k", "cut to the start or the end of the line"),
            ("ctrl+w alt+d", "cut the word before or after"),
            ("ctrl+y", "put back what was cut"),
            ("ctrl+_", "undo"),
            ("ctrl+g", "write the prompt in $EDITOR"),
        ],
    ),
    (
        "See",
        &[
            ("esc", "close a list, or stop the turn"),
            (
                "ctrl+o",
                "open or fold thoughts, long output and long diffs of the last turn",
            ),
            ("ctrl+l", "draw the last turn again on an empty screen"),
        ],
    ),
    (
        "Leave",
        &[
            ("ctrl+c twice", "leave (also ctrl+d)"),
            ("ctrl+z", "suspend"),
        ],
    ),
];
const DETACH: Pair = ("ctrl+q", "leave; the session goes on without a terminal");

/// The keys that matter most, first.
const SHORT: [Pair; 10] = [
    ("enter", "send, or tell the turn"),
    ("tab", "keep for after the turn"),
    ("shift+enter", "a new line"),
    ("esc", "stop the turn"),
    ("ctrl+o", "open what is folded"),
    ("@ /", "files, commands"),
    ("↑ ctrl+r", "earlier prompts"),
    ("ctrl+g", "write in $EDITOR"),
    ("ctrl+l", "draw again"),
    ("ctrl+c twice", "leave"),
];
/// The window from which the short list is in two columns.
const WIDE: usize = 78;

/// What `/help` says.
pub(crate) fn whole(detachable: bool, width: usize) -> Vec<Line> {
    let owned = |pairs: &[Pair]| -> Vec<(String, String)> {
        let pairs = pairs.iter();
        pairs.map(|(a, b)| ((*a).into(), (*b).into())).collect()
    };
    let mut parts: Vec<(&str, Vec<(String, String)>)> = vec![];
    for (name, keys) in KEYS {
        let mut keys = owned(keys);
        if name == "Leave" && detachable {
            keys.extend(owned(&[DETACH]));
        }
        parts.push((name, keys));
    }
    let commands = commands(detachable).map(|(name, does)| (format!("/{name}"), (*does).into()));
    parts.push(("Commands", commands.collect()));
    // One column for all of them, so that they read as one table.
    let widest = parts.iter().flat_map(|(_, pairs)| pairs);
    let widest = widest.map(|(name, _)| columns(name)).max().unwrap_or(0);
    let mut out = vec![];
    for (name, part) in parts {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::styled(name, style::bold()));
        out.extend(pairs(&part, widest, width));
    }
    out
}

/// The commands there are in a session.
pub(crate) fn commands(detachable: bool) -> impl Iterator<Item = &'static Pair> {
    let all = COMMANDS.iter();
    all.filter(move |(name, _)| detachable || *name != "detach")
}

/// The keys that matter most, in at most `most` rows.
pub(crate) fn short(width: usize, most: usize) -> Vec<Line> {
    let one = |(name, does): &Pair| {
        Line::from(vec![
            Span::styled(format!("   {name:<13}"), style::code()),
            Span::styled(*does, style::dim()),
        ])
    };
    let mut rows: Vec<Line> = if width >= WIDE {
        let (left, right) = SHORT.split_at(SHORT.len() / 2);
        let both = left.iter().zip(right);
        both.map(|(left, right)| {
            let mut row = filled(one(left), width / 2);
            row.spans.extend(one(right).spans);
            row
        })
        .collect()
    } else {
        SHORT.iter().map(one).collect()
    };
    rows.push(Line::styled("   /help tells more", style::dim()));
    rows.truncate(most);
    rows.into_iter().map(|row| cut_line(row, width)).collect()
}

/// `line` cut to `width`.
fn cut_line(line: Line, width: usize) -> Line {
    if line_width(&line) <= width {
        return line;
    }
    crate::cells::shortened(line.spans, width).into()
}

/// Names and what is said of each, in two columns: the first is `widest` wide, and what does not
/// fit the second goes on under it. In a narrow window it goes under the name.
pub(crate) fn pairs(pairs: &[(String, String)], widest: usize, width: usize) -> Vec<Line> {
    const LEAST: usize = 24;
    let column = widest + 2;
    let mut out = vec![];
    for (name, said) in pairs {
        let said = Line::from(said.as_str());
        if width < column + LEAST {
            out.extend(wrap(
                &Line::styled(name.as_str(), style::code()),
                width,
                &Line::default(),
                &Line::default(),
            ));
            out.extend(wrap(&said, width, &"  ".into(), &"  ".into()));
            continue;
        }
        let first = filled(Line::styled(name.as_str(), style::code()), column);
        out.extend(wrap(&said, width, &first, &" ".repeat(column).into()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn what_wraps_stays_in_its_column() {
        let rows = |width| {
            let pair = (
                "ctrl+o".to_string(),
                "open or fold what is long here".into(),
            );
            plain(&pairs(&[pair], 6, width))
        };
        assert_eq!(rows(50), ["ctrl+o  open or fold what is long here"]);
        assert_eq!(
            rows(32),
            ["ctrl+o  open or fold what is", "        long here"]
        );
        assert_eq!(
            rows(20),
            ["ctrl+o", "  open or fold what", "  is long here"]
        );
    }

    #[test]
    fn the_help_fits_and_names_only_what_there_is() {
        for width in 14..120 {
            for row in whole(true, width).iter().chain(&short(width, 20)) {
                assert!(line_width(row) <= width, "{width}: {}", row.plain());
            }
        }
        let said = |detachable| plain(&whole(detachable, 80)).join("\n");
        assert!(said(true).contains("/detach") && said(true).contains("ctrl+q"));
        assert!(!said(false).contains("/detach") && !said(false).contains("ctrl+q"));
        assert_eq!(short(80, 20).len(), 6);
        for width in WIDE..90 {
            for (row, (name, _)) in short(width, 5).iter().zip(&SHORT[5..]) {
                let left: String = row.plain().chars().take(width / 2 + 3).collect();
                assert!(row.plain()[left.len()..].starts_with(name), "{width}");
            }
        }
        assert_eq!(short(80, 3).len(), 3);
    }
}
