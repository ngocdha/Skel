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

/// What starts a new line, in `/help` and in the short list.
const NEW_LINE: Pair = (
    "shift+enter",
    "start a new line (also ctrl+j, or end the line with \\)",
);
const NEW_LINE_SHORT: Pair = ("shift+enter", "new line");
/// The same where Shift+Enter may arrive as Enter, and send what is written so far. Alt+Enter is not
/// named: a Mac's terminal sends it as Enter too, unless Option is set to be Meta.
const ELSE_NEW_LINE: Pair = ("ctrl+j", "start a new line (or end the line with \\)");
const ELSE_NEW_LINE_SHORT: Pair = ("ctrl+j", "new line");

/// The keys, by what the person is doing.
const KEYS: [(&str, &[Pair]); 5] = [
    (
        "Write",
        &[
            (
                "enter",
                "send; while Skel works, it reads this next, after any answer it is writing",
            ),
            ("tab", "while Skel works, queue this until it is done"),
            NEW_LINE,
            (
                "@name",
                "insert a file or folder of the project, or lines: @name#2-4",
            ),
            (
                "↑ ↓",
                "go through earlier messages from this folder; ↑ first takes back a queued one",
            ),
            ("ctrl+r", "search earlier messages for what you typed"),
            ("ctrl+g", "write the message in your editor"),
            (
                "shift+tab",
                "turn read-only on or off, between turns: no edits, network or approvals; \
                 asks whether to stop background commands that can do more",
            ),
        ],
    ),
    (
        "Edit",
        &[
            (
                "ctrl+a ctrl+e",
                "go to the start or end of the line (also home, end)",
            ),
            (
                "alt+b alt+f",
                "go back or forward by a word (also alt+← alt+→)",
            ),
            ("shift+← →", "select (also shift+home, shift+end)"),
            ("ctrl+u ctrl+k", "cut to the start or end of the line"),
            ("ctrl+w alt+d", "cut the word before or after the cursor"),
            ("ctrl+y ctrl+_", "paste what you cut; undo"),
        ],
    ),
    (
        "Approvals",
        &[
            (
                "enter, 1 to 4",
                "choose the marked answer, or one by its number",
            ),
            ("esc", "answer no; the turn continues"),
            ("ctrl+c", "answer no and stop the turn"),
        ],
    ),
    (
        "View",
        &[
            (
                "ctrl+o",
                "show or fold thoughts, long output, long changes and diagram sources",
            ),
            ("ctrl+l", "clear the screen and redraw the last turn"),
        ],
    ),
    (
        "Stop",
        &[
            (
                "esc",
                "close a list, clear a command, leave a search or stop the turn",
            ),
            ("ctrl+x", "stop the marked command in /ps"),
            ("ctrl+c twice", "leave (also ctrl+d)"),
            ("ctrl+z", "suspend Skel; fg resumes it"),
        ],
    ),
];
const DETACH: Pair = ("ctrl+q", "leave the session running in the background");

/// The keys that matter most, first.
const SHORT: [Pair; 10] = [
    ("enter", "send"),
    ("tab", "queue until it is done"),
    NEW_LINE_SHORT,
    ("esc", "stop the turn"),
    ("ctrl+o", "show folded parts"),
    ("/ @", "commands, files"),
    ("↑ ctrl+r", "earlier messages"),
    ("ctrl+g", "write in your editor"),
    ("ctrl+l", "clear the screen"),
    ("ctrl+c twice", "leave"),
];
/// The least columns that names have in `/help` and in `/status`, so that what is said of them
/// begins at one edge in both.
pub(crate) const NAMES: usize = 13;

/// The window from which the short list is in two columns.
const WIDE: usize = 78;

/// What `/help` says. `shift_enter` is whether the terminal tells it from Enter.
pub(crate) fn whole(session: &Session, shift_enter: bool, width: usize) -> Vec<Line> {
    let one = |(name, does): &Pair| ((*name).to_string(), vec![Span::raw(*does)]);
    let owned = |pairs: &[Pair]| -> Vec<(String, Vec<Span>)> { pairs.iter().map(one).collect() };
    let mut parts: Vec<Part> = vec![];
    for (name, keys) in KEYS {
        let mut keys = owned(keys);
        if !shift_enter && let Some(pair) = keys.iter_mut().find(|(key, _)| key == NEW_LINE.0) {
            *pair = one(&ELSE_NEW_LINE);
        }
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
        "new" | "sessions" => renews,
        "diff" => session.compares,
        "effort" => thinks,
        _ => true,
    })
}

/// The keys that matter most, in at most `most` rows.
pub(crate) fn short(shift_enter: bool, width: usize, most: usize) -> Vec<Line> {
    let keys = SHORT.map(|pair| match pair {
        NEW_LINE_SHORT if !shift_enter => ELSE_NEW_LINE_SHORT,
        pair => pair,
    });
    let one = |(name, does): &Pair| {
        Line::from(vec![
            Span::styled(format!("  {name:<14}"), style::code()),
            Span::styled(*does, style::dim()),
        ])
    };
    let mut rows: Vec<Line> = if width >= WIDE {
        let (left, right) = keys.split_at(keys.len() / 2);
        let both = left.iter().zip(right);
        both.map(|(left, right)| {
            let mut row = filled(one(left), width / 2);
            row.spans.extend(one(right).spans);
            row
        })
        .collect()
    } else {
        keys.iter().map(one).collect()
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
        for (width, told) in (14..120).flat_map(|width| [(width, true), (width, false)]) {
            let rows = whole(&session(true), told, width);
            for row in rows.iter().chain(&short(told, width, 20)) {
                assert!(line_width(row) <= width, "{width}: {}", row.plain());
            }
        }
        let said = |detachable| plain(&whole(&session(detachable), true, 80)).join("\n");
        assert!(said(true).contains("/detach") && said(true).contains("ctrl+q"));
        assert!(!said(false).contains("/detach") && !said(false).contains("ctrl+q"));
        assert_eq!(short(true, 80, 20).len(), 5);
        for (width, told) in (WIDE..90).flat_map(|width| [(width, true), (width, false)]) {
            for (row, (name, _)) in short(told, width, 5).iter().zip(&SHORT[5..]) {
                let left: String = row.plain().chars().take(width / 2 + 2).collect();
                assert!(row.plain()[left.len()..].starts_with(name), "{width}");
            }
        }
        assert_eq!(short(true, 80, 3).len(), 3);
    }

    #[test]
    fn shift_enter_is_named_only_where_it_is_told_from_enter() {
        for width in [40, 80] {
            let told = |told| {
                let whole = plain(&whole(&session(false), told, width)).join("\n");
                (whole, plain(&short(told, width, 20)).join("\n"))
            };
            for said in <[String; 2]>::from(told(true)) {
                assert!(said.contains("shift+enter"));
            }
            for said in <[String; 2]>::from(told(false)) {
                assert!(said.contains("ctrl+j"));
                // Both of these can arrive as Enter.
                assert!(!said.contains("shift+enter") && !said.contains("alt+enter"));
            }
        }
    }
}
