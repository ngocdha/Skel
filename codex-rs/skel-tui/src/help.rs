//! The keys and the commands, told by `/help` and in short by a `?` typed alone, and the
//! rows of two columns that both of them and `/status` are drawn in.

use crate::Session;
use crate::cells::filled;
use crate::keys::COMMANDS;
use crate::status::Part;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::line_width;
use crate::wrap::width as columns;
use crate::wrap::wrap;

type Pair = (&'static str, &'static str);

/// The keys, by what the person is doing.
const KEYS: [(&str, &[Pair]); 5] = [
    (
        "Write",
        &[
            (
                "enter",
                "send; while Skel works, it reads this next, after an answer it is writing",
            ),
            ("tab", "while Skel works, send this when it is done"),
            (
                "shift+enter",
                "start a new line (also ctrl+j, or end the line with \\)",
            ),
            (
                "@name",
                "put in a file or folder of the project, or lines: @name#2-4",
            ),
            (
                "↑ ↓",
                "go through your earlier messages in this folder, a waiting one first",
            ),
            ("ctrl+r", "find an earlier message with the words typed"),
            ("ctrl+g", "write in your own editor"),
        ],
    ),
    (
        "Edit",
        &[
            (
                "ctrl+a ctrl+e",
                "go to the start or the end of the line (also home, end)",
            ),
            ("alt+b alt+f", "go back or on by a word (also alt+← alt+→)"),
            ("shift+← →", "select (also shift+home, shift+end)"),
            ("ctrl+u ctrl+k", "cut to the start or the end of the line"),
            ("ctrl+w alt+d", "cut the word before or after"),
            ("ctrl+y ctrl+_", "put back what was cut; undo"),
        ],
    ),
    (
        "Answer",
        &[
            (
                "enter, 1 to 4",
                "take the marked answer, or one by its number",
            ),
            ("esc", "say no, and Skel goes on"),
            ("ctrl+c", "say no, and Skel stops"),
        ],
    ),
    (
        "Look",
        &[
            (
                "ctrl+o",
                "show or fold thoughts, long output, long changes and the source of a diagram",
            ),
            ("ctrl+l", "clear the screen and draw the last turn again"),
        ],
    ),
    (
        "Stop",
        &[
            (
                "esc",
                "close a list, drop a command or a search, or stop Skel",
            ),
            ("ctrl+x", "stop the marked command in /ps"),
            ("ctrl+c twice", "leave (also ctrl+d)"),
            ("ctrl+z", "suspend, until fg"),
        ],
    ),
];
const DETACH: Pair = ("ctrl+q", "leave, and what runs goes on");

/// The keys that matter most, first.
const SHORT: [Pair; 10] = [
    ("enter", "send, or tell Skel now"),
    ("tab", "send when it is done"),
    ("shift+enter", "new line"),
    ("esc", "stop"),
    ("ctrl+o", "show what is folded"),
    ("/ @", "commands, files"),
    ("↑ ctrl+r", "earlier messages"),
    ("ctrl+g", "your own editor"),
    ("ctrl+l", "clear the screen"),
    ("ctrl+c twice", "leave"),
];
/// The least columns that names have in `/help` and in `/status`, so that what is said of them
/// begins at one edge in both.
pub(crate) const NAMES: usize = 13;

/// The window from which the short list is in two columns.
const WIDE: usize = 78;

/// What `/help` says.
pub(crate) fn whole(session: &Session, width: usize) -> Vec<Line> {
    let one = |(name, does): &Pair| ((*name).to_string(), vec![Span::raw(*does)]);
    let owned = |pairs: &[Pair]| -> Vec<(String, Vec<Span>)> { pairs.iter().map(one).collect() };
    let mut parts: Vec<Part> = vec![];
    for (name, keys) in KEYS {
        let mut keys = owned(keys);
        if name == "Stop" {
            // Over there no shell waits that could continue it.
            keys.retain(|(key, _)| key != "ctrl+z" || session.via.is_none());
            if session.detachable {
                for (key, does) in &mut keys {
                    if key == "ctrl+c twice" {
                        *does = vec![Span::raw("leave, and end the session (also ctrl+d)")];
                    }
                }
                keys.extend(owned(&[DETACH]));
            }
        }
        parts.push((name, keys));
    }
    let commands =
        commands(session).map(|(name, does)| (format!("/{name}"), vec![Span::raw(*does)]));
    parts.push(("Commands", commands.collect()));
    // One column for all of them, so that they read as one table.
    let widest = parts.iter().flat_map(|(_, pairs)| pairs);
    let widest = widest.map(|(name, _)| columns(name)).max().unwrap_or(0);
    let mut out = vec![];
    for (name, part) in parts {
        if !out.is_empty() {
            out.push(Line::default());
        }
        out.push(Line::styled(format!("  {name}"), style::bold()));
        out.extend(pairs(&part, widest, style::code(), width));
    }
    out
}

/// The commands there are in a session.
pub(crate) fn commands(session: &Session) -> impl Iterator<Item = &'static Pair> {
    let (detaches, renews) = (session.detachable, session.renews);
    let thinks = !session.efforts.is_empty();
    COMMANDS.iter().filter(move |(name, _)| match *name {
        "detach" => detaches,
        "new" => renews,
        "effort" => thinks,
        _ => true,
    })
}

/// The keys that matter most, in at most `most` rows.
pub(crate) fn short(width: usize, most: usize) -> Vec<Line> {
    let one = |(name, does): &Pair| {
        Line::from(vec![
            Span::styled(format!("  {name:<14}"), style::code()),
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

/// Names and what is said of each, set in beside the gutter in two columns: the first is `widest`
/// wide, and what does not fit the second goes on under it. In a narrow window it goes under the
/// name. Names are drawn as `look`.
pub(crate) fn pairs(
    pairs: &[(String, Vec<Span>)],
    widest: usize,
    look: Style,
    width: usize,
) -> Vec<Line> {
    const LEAST: usize = 24;
    let column = widest + 4;
    let mut out = vec![];
    for (name, said) in pairs {
        let said = Line::from(said.clone());
        let name = Line::styled(format!("  {name}"), look);
        if width < column + LEAST {
            out.push(cut_line(name, width));
            out.extend(wrap(&said, width, &"    ".into(), &"    ".into()));
            continue;
        }
        let first = filled(name, column);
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
                vec![Span::raw("open or fold what is long here")],
            );
            plain(&pairs(&[pair], 6, style::code(), width))
        };
        assert_eq!(rows(50), ["  ctrl+o  open or fold what is long here"]);
        assert_eq!(
            rows(34),
            ["  ctrl+o  open or fold what is", "          long here"]
        );
        assert_eq!(
            rows(22),
            ["  ctrl+o", "    open or fold what", "    is long here"]
        );
    }

    fn session(detachable: bool) -> Session {
        Session {
            detachable,
            ..Session::default()
        }
    }

    #[test]
    fn the_help_fits_and_names_only_what_there_is() {
        for width in 14..120 {
            for row in whole(&session(true), width).iter().chain(&short(width, 20)) {
                assert!(line_width(row) <= width, "{width}: {}", row.plain());
            }
        }
        let said = |detachable| plain(&whole(&session(detachable), 80)).join("\n");
        assert!(said(true).contains("/detach") && said(true).contains("ctrl+q"));
        assert!(!said(false).contains("/detach") && !said(false).contains("ctrl+q"));
        assert_eq!(short(80, 20).len(), 5);
        for width in WIDE..90 {
            for (row, (name, _)) in short(width, 5).iter().zip(&SHORT[5..]) {
                let left: String = row.plain().chars().take(width / 2 + 2).collect();
                assert!(row.plain()[left.len()..].starts_with(name), "{width}");
            }
        }
        assert_eq!(short(80, 3).len(), 3);
    }
}
