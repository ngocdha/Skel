//! A call as a block: what it does as `Tool(detail)`, what it printed behind a rule, and how it
//! ended. A long output keeps its first and last rows; Ctrl+O shows the rest.
//!
//! ```text
//! ● Run(cargo test -p skel)
//!   │ running 2 tests
//!   │ … 41 more rows · ctrl+o
//!   │ test result: ok. 2 passed
//!   └ done · 46 lines · 6.4s
//! ```

use std::path::Path;
use std::time::Duration;

use crate::Change;
use crate::Edit;
use crate::Finish;
use crate::Tool;
use crate::cells;
use crate::markdown::highlight;
use crate::printable::one_row;
use crate::printable::output_row;
use crate::printable::printable;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::cut;
use crate::wrap::fit;
use crate::wrap::hard;
use crate::wrap::line_width;
use crate::wrap::untabbed;
use crate::wrap::width as columns;

/// The rows of output a finished call keeps while folded.
const HEAD: usize = 2;
const TAIL: usize = 4;
/// The rows of a command's own text.
const COMMAND: usize = 4;
/// The rows of a diff.
const DIFF: usize = 24;
/// The rows of output shown under a command that runs.
const LIVE: usize = 4;

/// The part of a running command's output that is kept to be shown.
const KEPT: usize = 16 * 1024;

/// `path` as it reads from `cwd`.
pub(crate) fn near(path: &Path, cwd: &Path) -> String {
    let inside = path.strip_prefix(cwd).ok();
    let inside = inside.filter(|path| !path.as_os_str().is_empty());
    let shown = match inside {
        Some(inside) => inside.display().to_string(),
        None => home(path),
    };
    one_row(&shown)
}

/// `path` with the home directory as `~`.
pub(crate) fn home(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let home = home.filter(|home| home.is_absolute());
    match home.and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// A call while it runs.
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Running {
    pub(crate) id: String,
    pub(crate) tool: Tool,
    pub(crate) since: std::time::Instant,
    output: Vec<u8>,
    /// Its command goes on while the model does something else.
    pub(crate) background: bool,
}

impl Running {
    pub(crate) fn new(id: String, tool: Tool, since: std::time::Instant) -> Self {
        Self {
            id,
            tool,
            since,
            output: vec![],
            background: false,
        }
    }

    pub(crate) fn more(&mut self, text: &str) {
        self.output.extend_from_slice(text.as_bytes());
        let over = self.output.len().saturating_sub(KEPT);
        if over > KEPT {
            self.output.drain(..over);
        }
    }

    /// What is kept of its output.
    pub(crate) fn printed(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    /// Its rows in the live area.
    pub(crate) fn live(&self, cwd: &Path, width: usize, took: Duration, spin: &str) -> Vec<Line> {
        let mut rows = head(&self.tool, cwd, width, false);
        if let Some(mark) = rows.first_mut().and_then(|row| row.spans.first_mut()) {
            *mark = Span::styled(format!("{spin} "), style::brand());
        }
        let output = String::from_utf8_lossy(&self.output);
        let mut latest: Vec<Line> = output
            .lines()
            .rev()
            .map(output_row)
            .filter(|row| !row.trim().is_empty())
            .take(LIVE)
            .map(|row| behind(&row, style::dim(), width))
            .collect();
        latest.reverse();
        rows.append(&mut latest);
        if took >= Duration::from_secs(1) {
            rows.push(last(&cells::clock(took.as_secs()), style::dim(), width));
        }
        rows
    }
}

/// A finished call.
pub(crate) fn finished(
    tool: &Tool,
    finish: &Finish,
    cwd: &Path,
    width: usize,
    open: bool,
) -> Vec<Line> {
    let look = match finish {
        Finish::Ran { code: 0, .. } | Finish::Read(_) | Finish::Patched | Finish::Done(_) => {
            style::done()
        }
        Finish::Ran { .. } | Finish::Failed(_) => style::failed(),
        Finish::Declined | Finish::Stopped(_) => style::waiting(),
    };
    if let (Tool::Patch { changes }, Finish::Patched) = (tool, finish) {
        return changes
            .iter()
            .flat_map(|change| changed(change, cwd, width, look, open))
            .collect();
    }
    let mut rows = head(tool, cwd, width, open);
    if let Some(mark) = rows.first_mut().and_then(|row| row.spans.first_mut()) {
        mark.style = look;
    }
    match finish {
        Finish::Ran {
            code,
            output,
            millis,
        } => {
            let printed: Vec<&str> = output.trim_end().lines().collect();
            rows.extend(folded(&printed, width, open));
            let how = match code {
                0 => "done".to_string(),
                code => format!("exit {code}"),
            };
            let lines = match printed.len() {
                0 => "no output".to_string(),
                lines => cells::count(lines, "line"),
            };
            let took = cells::duration(Duration::from_millis(*millis));
            let quiet = if *code == 0 { style::dim() } else { look };
            rows.push(last(&format!("{how} · {lines} · {took}"), quiet, width));
        }
        Finish::Read(what) => {
            // One row for a read: many come one after another.
            if let Some(row) = rows.last_mut() {
                let room = width.saturating_sub(line_width(row) + 1);
                let what = cut(&format!("· {}", one_row(what)), room);
                row.spans
                    .push(Span::styled(format!(" {what}"), style::dim()));
            }
        }
        Finish::Patched => {}
        Finish::Done(said) => {
            let said: Vec<&str> = said.trim_end().lines().collect();
            rows.extend(folded(&said, width, open));
        }
        Finish::Failed(why) => {
            let why: Vec<&str> = why.trim_end().lines().collect();
            rows.extend(folded(&why, width, open));
            rows.push(last("failed", look, width));
        }
        Finish::Stopped(output) => {
            let printed: Vec<&str> = output.trim_end().lines().collect();
            rows.extend(folded(&printed, width, open));
            rows.push(last("stopped", look, width));
        }
        Finish::Declined => rows.push(last("you said no", look, width)),
    }
    rows
}

/// A call whose command goes on in the background.
pub(crate) fn backgrounded(tool: &Tool, cwd: &Path, width: usize) -> Vec<Line> {
    let mut rows = head(tool, cwd, width, false);
    if let Some(mark) = rows.first_mut().and_then(|row| row.spans.first_mut()) {
        mark.style = style::brand();
    }
    rows.push(last("goes on in the background", style::dim(), width));
    rows
}

/// The bullet and `Tool(detail)`.
fn head(tool: &Tool, cwd: &Path, width: usize, open: bool) -> Vec<Line> {
    let (name, detail) = match tool {
        Tool::Run { command } => ("Run", command.trim().to_string()),
        Tool::Read {
            path,
            offset,
            limit,
        } => {
            let path = near(Path::new(path), cwd);
            let range = match (offset, limit) {
                (None, None) => String::new(),
                (offset, None) => format!(":{}-", offset.unwrap_or(1)),
                (offset, Some(limit)) => {
                    let from = offset.unwrap_or(1);
                    format!(":{from}-{}", from.saturating_add(limit.saturating_sub(1)))
                }
            };
            ("Read", format!("{path}{range}"))
        }
        Tool::Patch { changes } => {
            let paths: Vec<String> = changes.iter().map(|c| near(&c.path, cwd)).collect();
            ("Edit", paths.join(", "))
        }
        Tool::Other { name, detail } => (name.as_str(), detail.clone()),
    };
    let name = one_row(name);
    let indent = columns(style::BULLET) + columns(&name) + 1;
    // Set under the parenthesis where that leaves room to read.
    let indent = if indent * 3 > width { 4 } else { indent };
    let first = width.saturating_sub(columns(style::BULLET) + columns(&name) + 2);
    let room = width.saturating_sub(indent + 1).min(first).max(1);
    let shell = matches!(tool, Tool::Run { .. });
    let mut said: Vec<Line> = vec![];
    for line in detail.lines() {
        for row in hard(&printable(&untabbed(line)), room) {
            said.push(match shell {
                true => highlight::line(&row, "sh"),
                false => Line::from(row),
            });
        }
    }
    let over = said.len().saturating_sub(COMMAND);
    if !open && over > 1 {
        said.truncate(COMMAND);
        said.push(Line::styled(
            cut(&format!("… {over} more rows · ctrl+o"), room),
            style::dim(),
        ));
    }
    if said.is_empty() {
        said.push(Line::default());
    }
    let count = said.len();
    // A call with nothing to say of itself is its name alone.
    let (open_with, close_with) = if detail.is_empty() {
        ("", "")
    } else {
        ("(", ")")
    };
    let mut out = vec![];
    for (at, row) in said.into_iter().enumerate() {
        let mut spans = match at {
            0 => vec![
                Span::styled(style::BULLET, style::dim()),
                Span::styled(name.clone(), style::code().patch(style::bold())),
                Span::styled(open_with, style::dim()),
            ],
            _ => vec![Span::raw(" ".repeat(indent))],
        };
        spans.extend(row.spans);
        if at + 1 == count {
            spans.push(Span::styled(close_with, style::dim()));
        }
        out.push(Line::from(spans));
    }
    out
}

/// A row behind the call's rule, cut where the screen ends.
fn behind(text: &str, look: Style, width: usize) -> Line {
    Line::from(vec![
        Span::styled("  │ ", style::dim()),
        Span::styled(cut(text, width.saturating_sub(4).max(1)), look),
    ])
}

fn last(text: &str, look: Style, width: usize) -> Line {
    Line::from(vec![
        Span::styled("  └ ", style::dim()),
        Span::styled(cut(text, width.saturating_sub(4).max(1)), look),
    ])
}

/// Output behind the call's rule: its first and last rows, or all of them.
fn folded(printed: &[&str], width: usize, open: bool) -> Vec<Line> {
    let quiet = style::dim();
    if open {
        let room = width.saturating_sub(4).max(1);
        return printed
            .iter()
            .flat_map(|row| hard(&output_row(row), room))
            .map(|row| behind(&row, quiet, width))
            .collect();
    }
    let row = |row: &&str| behind(&output_row(row), quiet, width);
    if printed.len() <= HEAD + TAIL + 1 {
        return printed.iter().map(row).collect();
    }
    let hidden = printed.len() - HEAD - TAIL;
    let mut out: Vec<Line> = printed[..HEAD].iter().map(row).collect();
    out.push(behind(
        &format!("… {hidden} more rows · ctrl+o"),
        quiet,
        width,
    ));
    out.extend(printed[printed.len() - TAIL..].iter().map(row));
    out
}

/// The lines a change adds and takes away.
fn stats(edit: &Edit) -> (usize, usize) {
    match edit {
        Edit::Added(text) => (text.lines().count(), 0),
        Edit::Removed(text) => (0, text.lines().count()),
        Edit::Changed(diff) => {
            let of = |sign| diff.lines().filter(|line| line.starts_with(sign)).count();
            (of('+'), of('-'))
        }
    }
}

/// One file's change: its name, how much it changed, and the change.
pub(crate) fn changed(
    change: &Change,
    cwd: &Path,
    width: usize,
    look: Style,
    open: bool,
) -> Vec<Line> {
    let (name, added, removed) = {
        let (added, removed) = stats(&change.edit);
        let name = match change.edit {
            Edit::Added(_) => "Write",
            Edit::Removed(_) => "Delete",
            Edit::Changed(_) => "Edit",
        };
        (name, added, removed)
    };
    let mut path = near(&change.path, cwd);
    if let Some(to) = &change.moved_to {
        path.push_str(&format!(" → {}", near(to, cwd)));
    }
    let mut head = vec![
        Span::styled(style::BULLET, look),
        Span::styled(name, style::code().patch(style::bold())),
        Span::styled("(", style::dim()),
        Span::raw(path),
        Span::styled(")", style::dim()),
    ];
    if added > 0 {
        head.push(Span::styled(format!(" +{added}"), style::done()));
    }
    if removed > 0 {
        head.push(Span::styled(format!(" −{removed}"), style::failed()));
    }
    let mut rows = fit(Line::from(head), width);
    let mut body = match &change.edit {
        Edit::Changed(diff) => numbered(diff.lines(), width),
        Edit::Added(text) => {
            let header = format!("@@ -0,0 +1,{added} @@");
            let lines: Vec<String> = text.lines().map(|line| format!("+{line}")).collect();
            let lines = lines.iter().map(String::as_str);
            numbered(std::iter::once(header.as_str()).chain(lines), width)
        }
        // What is gone is said by its count.
        Edit::Removed(_) => vec![],
    };
    let over = body.len().saturating_sub(DIFF);
    if !open && over > 1 {
        body.truncate(DIFF);
        let more = format!("    … {over} more rows · ctrl+o");
        body.push(Line::styled(cut(&more, width), style::dim()));
    }
    rows.append(&mut body);
    rows
}

/// A diff's hunks: each line after its number in the new file (the old one, for a line taken
/// away), its sign and code coloured; `⋯` between two hunks.
fn numbered<'a>(diff: impl Iterator<Item = &'a str>, width: usize) -> Vec<Line> {
    let (mut old, mut new) = (0usize, 0usize);
    let mut out: Vec<Line> = vec![];
    let mut inside = false;
    for line in diff {
        if let Some(header) = line.strip_prefix("@@ -") {
            if inside {
                out.push(Line::styled("       ⋯", style::dim()));
            }
            inside = true;
            let mut parts = header.split_whitespace();
            let mut start = |sign: char| -> usize {
                let part = parts.next().unwrap_or_default().trim_start_matches(sign);
                let start = part.split(',').next().unwrap_or_default();
                start.parse().unwrap_or(0)
            };
            old = start('-');
            new = start('+');
            continue;
        }
        // The names above the first hunk: the head says them.
        if !inside {
            continue;
        }
        let (number, look) = match line.as_bytes().first() {
            Some(b'+') => {
                new += 1;
                (new - 1, style::done())
            }
            Some(b'-') => {
                old += 1;
                (old - 1, style::failed())
            }
            // `\ No newline at end of file`.
            Some(b'\\') => {
                out.extend(fit(
                    Line::styled(format!("         {}", printable(line)), style::dim()),
                    width,
                ));
                continue;
            }
            _ => {
                old += 1;
                new += 1;
                (new - 1, style::dim())
            }
        };
        let sign = line.chars().next().unwrap_or(' ');
        let code = printable(&untabbed(line.get(1..).unwrap_or_default()));
        let room = width.saturating_sub(9).max(1);
        for (at, code) in hard(&code, room).into_iter().enumerate() {
            let lead = match at {
                0 => vec![
                    Span::styled(format!("  {number:>4} "), style::dim()),
                    Span::styled(format!("{sign} "), look),
                ],
                _ => vec![Span::raw(" ".repeat(9))],
            };
            let mut row = Line::from(lead);
            row.spans.push(Span::styled(code, look));
            out.extend(fit(row, width));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Line]) -> String {
        let rows: Vec<String> = rows.iter().map(Line::plain).collect();
        rows.join("\n")
    }

    fn run(command: &str) -> Tool {
        Tool::Run {
            command: command.into(),
        }
    }

    #[test]
    fn a_long_output_keeps_its_ends_until_it_is_opened() {
        let output: String = (1..=30).map(|n| format!("row {n}\n")).collect();
        let finish = Finish::Ran {
            code: 1,
            output,
            millis: 6_400,
        };
        let shown = |open| plain(&finished(&run("make"), &finish, Path::new("/w"), 60, open));
        assert_eq!(
            shown(false),
            "● Run(make)\n  │ row 1\n  │ row 2\n  │ … 24 more rows · ctrl+o\n  │ row 27\n  │ row 28\n  │ row 29\n  │ row 30\n  └ exit 1 · 30 lines · 6.4s"
        );
        assert!(shown(true).contains("row 15"));
    }

    #[test]
    fn a_change_is_numbered_and_named_from_the_project() {
        let change = Change {
            path: "/w/src/a.rs".into(),
            moved_to: None,
            edit: Edit::Changed("@@ -9,3 +9,3 @@\n a\n-b\n+c\n d\n@@ -40 +40 @@\n-x\n+y\n".into()),
        };
        let tool = Tool::Patch {
            changes: vec![change],
        };
        let rows = finished(&tool, &Finish::Patched, Path::new("/w"), 40, false);
        assert_eq!(
            plain(&rows),
            "● Edit(src/a.rs) +2 −2\n     9   a\n    10 - b\n    10 + c\n    11   d\n       ⋯\n    40 - x\n    40 + y"
        );
    }

    #[test]
    fn no_row_is_wider_than_the_screen() {
        let long = "word ".repeat(60);
        let changes = vec![Change {
            path: long.clone().into(),
            moved_to: Some("b".into()),
            edit: Edit::Added(format!("{long}\n\u{1b}[2J\n")),
        }];
        let finish = Finish::Ran {
            code: 0,
            output: format!("{long}\n{long}"),
            millis: 1,
        };
        for width in [12, 20, 33, 80] {
            for open in [false, true] {
                let cwd = Path::new("/w");
                let mut rows = finished(&run(&long), &finish, cwd, width, open);
                let patch = Tool::Patch {
                    changes: changes.clone(),
                };
                rows.extend(finished(&patch, &Finish::Patched, cwd, width, open));
                let mut running = Running::new("1".into(), run(&long), std::time::Instant::now());
                running.more(&long);
                rows.extend(running.live(cwd, width, Duration::from_secs(3), "⣾"));
                for row in rows {
                    assert!(line_width(&row) <= width, "{width}: {}", row.plain());
                    assert!(!row.plain().contains('\u{1b}'));
                }
            }
        }
    }
}
