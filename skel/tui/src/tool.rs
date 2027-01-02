//! A call as a block: its sign, what it does and how it came out on one row, then what it printed
//! behind a rule. A long output keeps its last rows, and that of a failed call its first ones
//! too; Ctrl+O shows the rest.
//!
//! ```text
//! ✓ Run cargo test -p skel · 6.4s
//!   │ … 41 more rows · ctrl+o
//!   │ test result: ok. 2 passed
//! ```

use std::ops::Range;
use std::path::Path;
use std::path::PathBuf;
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
use crate::text::Hue;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::cut;
use crate::wrap::fit;
use crate::wrap::hard;
use crate::wrap::line_width;
use crate::wrap::soft;
use crate::wrap::untabbed;
use crate::wrap::width as columns;
use crate::wrap::wrap;

/// The rows of output that a folded call keeps, its first and its last ones. One that went well says
/// the least, in as many rows as it had while it ran, and one that failed says why.
const PASSED: (usize, usize) = (0, 3);
const FAILED: (usize, usize) = (2, 8);
/// The rows of a command's own text.
const COMMAND: usize = 4;
/// The rows of a diff.
const DIFF: usize = 24;
/// The rows of output shown under a command that runs.
pub(crate) const LIVE: usize = 4;

/// The rows of a command in the background that the person asks to see.
const PEEK: usize = 16;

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
    /// How long cards had waited for the person, in all, as it began.
    pub(crate) waited: std::time::Duration,
    output: Vec<u8>,
    /// Its command goes on while the model does something else.
    pub(crate) background: bool,
    /// The person asked for its end.
    pub(crate) stopping: bool,
    /// What goes on once its command has ended, which it is about to.
    pub(crate) left: Option<Tool>,
}

/// What a call says of itself on one row.
pub(crate) trait Told {
    fn told(&self) -> String;
}

impl Told for Tool {
    /// What it does: a command as it was written.
    fn told(&self) -> String {
        match self {
            Self::Run { command } => one_row(command.trim()),
            Self::Read { path, .. } => one_row(path),
            Self::Patch { changes } => {
                let first = changes
                    .first()
                    .map(|change| one_row(&change.path.to_string_lossy()));
                match changes.len() {
                    0 | 1 => format!("Edit {}", first.unwrap_or_default()),
                    files => format!("Edit {} and {} more", first.unwrap_or_default(), files - 1),
                }
            }
            Self::Other { name, .. } => one_row(name),
        }
    }
}

/// Whether a read of the lines it names returned `what` and no less: then the count only repeats
/// the range.
fn whole_range(tool: &Tool, what: &str) -> bool {
    let Tool::Read {
        limit: Some(limit), ..
    } = tool
    else {
        return false;
    };
    what == cells::count(usize::try_from(*limit).unwrap_or(usize::MAX), "line")
}

impl Told for Finish {
    /// How it ended, in a few words.
    fn told(&self) -> String {
        let lines = |text: &str| cells::count(text.trim_end().lines().count(), "line");
        match self {
            Self::Ran {
                code: 0, output, ..
            }
            | Self::Done(output) => lines(output),
            Self::Ran { code, output, .. } => format!("{} · exit {code}", lines(output)),
            Self::Read(what) => one_row(what),
            Self::Patched => "a long change".into(),
            Self::Failed(_) => "failed".into(),
            Self::Declined(_) => "you said no".into(),
            Self::Stopped(output) => format!("{} · stopped", lines(output)),
            Self::Ended => "ended".into(),
        }
    }
}

impl Running {
    pub(crate) fn new(id: String, tool: Tool, since: std::time::Instant) -> Self {
        Self {
            id,
            tool,
            since,
            waited: std::time::Duration::ZERO,
            output: vec![],
            background: false,
            stopping: false,
            left: None,
        }
    }

    /// What the command of a call left running.
    pub(crate) fn behind(id: String, tool: Tool, since: std::time::Instant) -> Self {
        Self {
            background: true,
            ..Self::new(id, tool, since)
        }
    }

    /// The last row it printed that says something.
    pub(crate) fn latest(&self) -> Option<String> {
        let output = String::from_utf8_lossy(&self.output);
        let mut rows = output.lines().rev().map(output_row);
        let row = rows.find(|row| !row.trim().is_empty())?;
        Some(row.trim().to_string())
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

    /// Its rows in the live area, at most `most` of them for what it printed.
    pub(crate) fn live(&self, cwd: &Path, width: usize, took: Duration, most: usize) -> Vec<Line> {
        let time = match took.as_secs() {
            0 => vec![],
            secs => vec![Span::styled(cells::clock(secs), style::dim())],
        };
        let mut rows = headed(
            &self.tool,
            cwd,
            width,
            false,
            (style::GOING, style::brand()),
            time,
        );
        let output = String::from_utf8_lossy(&self.output);
        let mut latest: Vec<Line> = output
            .lines()
            .rev()
            .map(output_row)
            .filter(|row| !row.trim().is_empty())
            .take(most)
            .map(|row| behind(&row, style::dim(), width))
            .collect();
        latest.reverse();
        rows.append(&mut latest);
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
    // Each its own sign, as at the end of a turn: colour alone would not say it to everyone.
    let sign = match finish {
        Finish::Ran { code: 0, .. }
        | Finish::Read(_)
        | Finish::Patched
        | Finish::Done(_)
        | Finish::Ended => (style::DONE, style::done()),
        Finish::Ran { .. } | Finish::Failed(_) => (style::FAILED, style::failed()),
        Finish::Declined(_) | Finish::Stopped(_) => (style::STOPPED, style::waiting()),
    };
    if let (Tool::Patch { changes }, Finish::Patched) = (tool, finish) {
        return patched(changes, cwd, width, Some(sign), open);
    }
    let quiet = |text: String| Span::styled(text, style::dim());
    let loud = |text: &str| Span::styled(text.to_string(), sign.1);
    let outcome = match finish {
        Finish::Ran { code, millis, .. } => {
            let took = quiet(cells::duration(Duration::from_millis(*millis)));
            match code {
                0 => vec![took],
                // The sign is the one thing coloured: a test that fails is no alarm.
                code => vec![quiet(format!("exit {code} · ")), took],
            }
        }
        // A range that came whole says how many lines it is.
        Finish::Read(what) if whole_range(tool, what) => vec![],
        Finish::Read(what) => vec![quiet(one_row(what))],
        // The sign has said these two.
        Finish::Failed(_) | Finish::Stopped(_) => vec![],
        Finish::Declined(_) => vec![loud("you said no")],
        Finish::Ended => vec![quiet("ended".into())],
        Finish::Patched | Finish::Done(_) => vec![],
    };
    let mut rows = headed(tool, cwd, width, open, sign, outcome);
    match finish {
        Finish::Ran { code, output, .. } => {
            let printed: Vec<&str> = output.trim_end().lines().collect();
            let kept = if *code == 0 { PASSED } else { FAILED };
            rows.extend(folded(&printed, kept, width, open));
        }
        Finish::Done(said) => {
            let said: Vec<&str> = said.trim_end().lines().collect();
            rows.extend(folded(&said, PASSED, width, open));
        }
        Finish::Failed(why) => {
            // Often one long line, whose end says what went wrong.
            let room = width.saturating_sub(4).max(1);
            let why = why.trim_end().lines();
            let why: Vec<String> = why.flat_map(|row| hard(&output_row(row), room)).collect();
            let why: Vec<&str> = why.iter().map(String::as_str).collect();
            rows.extend(folded(&why, FAILED, width, open));
        }
        Finish::Stopped(output) => {
            let printed: Vec<&str> = output.trim_end().lines().collect();
            rows.extend(folded(&printed, FAILED, width, open));
        }
        // The person's own words, whole: what comes next answers them.
        Finish::Declined(Some(why)) => {
            let set_in = Line::from("  ");
            let why = Line::from(printable(&one_row(why)));
            rows.extend(wrap(&why, width, &set_in, &set_in));
        }
        Finish::Read(_) | Finish::Patched | Finish::Declined(None) | Finish::Ended => {}
    }
    rows
}

/// A call whose command goes on in the background.
pub(crate) fn backgrounded(tool: &Tool, cwd: &Path, width: usize) -> Vec<Line> {
    let outcome = vec![Span::styled("in the background", style::dim())];
    headed(
        tool,
        cwd,
        width,
        false,
        // The live rows say what still runs. This one stays when it no longer does.
        (style::GOING, style::dim()),
        outcome,
    )
}

/// What a command in the background printed last, asked for by the person.
pub(crate) fn peek(
    tool: &Tool,
    output: &str,
    took: Duration,
    cwd: &Path,
    width: usize,
) -> Vec<Line> {
    let printed: Vec<&str> = output.trim_end().lines().collect();
    let latest = &printed[printed.len().saturating_sub(PEEK)..];
    let took = cells::clock(took.as_secs());
    let said = match latest.len() {
        0 => format!("nothing printed yet · {took}"),
        _ => format!("latest output · {took}"),
    };
    let outcome = vec![Span::styled(said, style::dim())];
    let mut rows = headed(
        tool,
        cwd,
        width,
        false,
        (style::GOING, style::dim()),
        outcome,
    );
    let row = |row: &&str| behind(&output_row(row), style::dim(), width);
    rows.extend(latest.iter().map(row));
    rows
}

/// The head of a call, its `sign` first and its `outcome` last: on the same row where it fits, else
/// on one of its own.
fn headed(
    tool: &Tool,
    cwd: &Path,
    width: usize,
    open: bool,
    (mark, look): (&str, Style),
    outcome: Vec<Span>,
) -> Vec<Line> {
    let mut rows = head(tool, cwd, width, open);
    if let Some(first) = rows.first_mut().and_then(|row| row.spans.first_mut()) {
        *first = Span::styled(mark, look);
    }
    if outcome.is_empty() {
        return rows;
    }
    let wide: usize = outcome.iter().map(|span| columns(&span.content)).sum();
    match rows.last_mut() {
        Some(row) if line_width(row) + 3 + wide <= width => {
            row.spans.push(Span::styled(" · ", style::dim()));
            row.spans.extend(outcome);
        }
        _ => {
            let mut row = vec![Span::raw("  ")];
            row.extend(cells::shortened(outcome, width.saturating_sub(2)));
            rows.push(Line::from(row));
        }
    }
    rows
}

/// The bullet, the verb and what it is done to.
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
    let indent = columns(style::GOING) + columns(&name) + 1;
    // Set under the first row's own words where that leaves room to read.
    let indent = if indent * 3 > width { 4 } else { indent };
    let first = width.saturating_sub(columns(style::GOING) + columns(&name) + 1);
    let room = width.saturating_sub(indent).min(first).max(1);
    let shell = matches!(tool, Tool::Run { .. });
    let mut said: Vec<Line> = vec![];
    for line in detail.lines() {
        for row in soft(&printable(&untabbed(line)), room) {
            said.push(match (shell, tool) {
                (true, _) => highlight::line(&row, "sh"),
                (_, Tool::Read { .. } | Tool::Patch { .. }) => Line::styled(row, style::code()),
                _ => Line::from(row),
            });
        }
    }
    let over = said.len().saturating_sub(COMMAND);
    if !open && over > 1 {
        said.truncate(COMMAND);
        said.push(
            Line::styled(
                cut(&format!("… {over} more rows · ctrl+o"), room),
                style::dim(),
            )
            .folding(),
        );
    }
    if said.is_empty() {
        said.push(Line::default());
    }
    let mut out = vec![];
    for (at, row) in said.into_iter().enumerate() {
        let mut spans = match at {
            0 => vec![
                Span::styled(style::GOING, style::dim()),
                Span::styled(name.clone(), style::bold()),
            ],
            _ => vec![Span::raw(" ".repeat(indent))],
        };
        // A call with nothing to say of itself is its name alone.
        if at == 0 && !detail.is_empty() {
            spans.push(Span::raw(" "));
        }
        spans.extend(row.spans);
        out.push(Line {
            folds: row.folds,
            ..Line::from(spans)
        });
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

/// Output behind the call's rule: its first `head` rows and its last `tail`, or all of them.
fn folded(printed: &[&str], (head, tail): (usize, usize), width: usize, open: bool) -> Vec<Line> {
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
    if printed.len() <= head + tail + 1 {
        let mut out: Vec<Line> = printed.iter().map(row).collect();
        let wide = |row: &&str| columns(&output_row(row)) > width.saturating_sub(4);
        if printed.iter().any(wide) {
            out.push(behind("… full rows · ctrl+o", quiet, width).folding());
        }
        return out;
    }
    let hidden = printed.len() - head - tail;
    let mut out: Vec<Line> = printed[..head].iter().map(row).collect();
    out.push(behind(&format!("… {hidden} more rows · ctrl+o"), quiet, width).folding());
    out.extend(printed[printed.len() - tail..].iter().map(row));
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

/// The files that a patch changes, a blank row under each whose change is drawn.
pub(crate) fn patched(
    changes: &[Change],
    cwd: &Path,
    width: usize,
    sign: Option<(&str, Style)>,
    open: bool,
) -> Vec<Line> {
    let mut rows: Vec<Line> = vec![];
    let mut tall = false;
    for change in changes {
        let own = changed(change, cwd, width, sign, open);
        if !rows.is_empty() && (tall || own.len() > 1) {
            rows.push(Line::default());
        }
        tall = own.len() > 1;
        rows.extend(own);
    }
    rows
}

/// What `/diff` prints: how much changed in all, then each file. `untold` names those whose lines
/// cannot be shown.
pub(crate) fn compared(
    changes: &[Change],
    untold: &[PathBuf],
    cwd: &Path,
    width: usize,
    open: bool,
) -> Vec<Line> {
    let files = crate::cells::count(changes.len() + untold.len(), "file");
    let (mut added, mut removed) = (0, 0);
    for change in changes {
        let (come, gone) = stats(&change.edit);
        (added, removed) = (added + come, removed + gone);
    }
    let differ = match changes.len() + untold.len() {
        1 => "differs",
        _ => "differ",
    };
    let mut head = vec![Span::raw(format!(
        "{files} {differ} from the commit this session started at"
    ))];
    head.extend(counted(added, removed));
    let set_in = |spans: Vec<Span>| wrap(&spans.into(), width.max(4), &"  ".into(), &"  ".into());
    let mut rows = vec![crate::cells::command("diff")];
    rows.extend(set_in(head));
    if !changes.is_empty() {
        rows.push(Line::default());
        rows.extend(patched(changes, cwd, width, None, open));
    }
    if !untold.is_empty() {
        rows.push(Line::default());
    }
    for path in untold {
        let name = Span::styled(near(path, cwd), style::code());
        let why = Span::styled(
            " · not shown: no text, too large, not readable, or a repository of its own",
            style::dim(),
        );
        rows.extend(set_in(vec![name, why]));
    }
    rows
}

/// ` +2 −1`, without what is nothing.
fn counted(added: usize, removed: usize) -> impl Iterator<Item = Span> {
    let added = (added > 0).then(|| Span::styled(format!(" +{added}"), style::done()));
    let removed = (removed > 0).then(|| Span::styled(format!(" −{removed}"), style::failed()));
    added.into_iter().chain(removed)
}

/// Changes that the person allowed where they stand whole, right above: only that they were made.
pub(crate) fn made(changes: &[Change], cwd: &Path, width: usize) -> Vec<Line> {
    let sign = Some((style::DONE, style::done()));
    let heads = changes.iter();
    heads
        .flat_map(|change| named(change, cwd, width, sign))
        .collect()
}

/// A file's name, what is done to it and by how many lines.
fn named(change: &Change, cwd: &Path, width: usize, sign: Option<(&str, Style)>) -> Vec<Line> {
    let (mark, look) = sign.unwrap_or(("  ", Style::new()));
    let (added, removed) = stats(&change.edit);
    let name = match change.edit {
        Edit::Added(_) => "Create",
        Edit::Removed(_) => "Delete",
        Edit::Changed(_) => "Edit",
    };
    let mut path = near(&change.path, cwd);
    if let Some(to) = &change.moved_to {
        path.push_str(&format!(" → {}", near(to, cwd)));
    }
    let mut head = vec![
        Span::styled(mark, look),
        Span::styled(name, style::bold()),
        Span::styled(format!(" {path}"), style::code()),
    ];
    head.extend(counted(added, removed));
    fit(Line::from(head), width)
}

/// One file's change: its name, how much it changed, and the change. Without a `sign` it is yet to be
/// allowed.
fn changed(
    change: &Change,
    cwd: &Path,
    width: usize,
    sign: Option<(&str, Style)>,
    open: bool,
) -> Vec<Line> {
    let mut rows = named(change, cwd, width, sign);
    let language = highlight::of_file(change.moved_to.as_ref().unwrap_or(&change.path));
    let mut body = match &change.edit {
        Edit::Changed(diff) => numbered(diff.lines(), language, width),
        Edit::Added(text) => {
            let header = format!("@@ -0,0 +1,{} @@", stats(&change.edit).0);
            let lines: Vec<String> = text.lines().map(|line| format!("+{line}")).collect();
            let lines = lines.iter().map(String::as_str);
            numbered(
                std::iter::once(header.as_str()).chain(lines),
                language,
                width,
            )
        }
        // What is gone is said by its count.
        Edit::Removed(_) => vec![],
    };
    let over = body.len().saturating_sub(DIFF);
    if !open && over > 1 {
        body.truncate(DIFF);
        let more = format!("    … {over} more rows · ctrl+o");
        body.push(Line::styled(cut(&more, width), style::dim()).folding());
    }
    rows.append(&mut body);
    rows
}

/// A line of a diff.
enum Row<'a> {
    /// Lines left out between two hunks.
    Gap,
    /// `\ No newline at end of file`.
    Remark(&'a str),
    Line {
        number: usize,
        sign: char,
        code: String,
        /// The characters that differ from the line it took the place of.
        differs: Range<usize>,
    },
}

/// The rows of a diff's hunks, each line with its number in the new file, or in the old one for a
/// line taken away.
fn parsed<'a>(diff: impl Iterator<Item = &'a str>) -> Vec<Row<'a>> {
    let (mut old, mut new) = (0usize, 0usize);
    let mut out: Vec<Row> = vec![];
    let mut inside = false;
    for line in diff {
        if let Some(header) = line.strip_prefix("@@ -") {
            if inside {
                out.push(Row::Gap);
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
        let sign = line.chars().next().unwrap_or(' ');
        let number = match sign {
            '\\' => {
                out.push(Row::Remark(line));
                continue;
            }
            '-' => old,
            _ => new,
        };
        old += usize::from(sign != '+');
        new += usize::from(sign != '-');
        out.push(Row::Line {
            number,
            sign,
            code: printable(&untabbed(line.get(1..).unwrap_or_default())),
            differs: 0..0,
        });
    }
    out
}

/// Marks what changed within a line, where as many lines were added as were taken away right
/// before: only then is it plain which one took the place of which.
fn compare(rows: &mut [Row]) {
    let sign_at = |rows: &[Row], at: usize| match rows.get(at) {
        Some(Row::Line { sign, .. }) => Some(*sign),
        _ => None,
    };
    let mut at = 0;
    while at < rows.len() {
        let from = at;
        while sign_at(rows, at) == Some('-') {
            at += 1;
        }
        let middle = at;
        while sign_at(rows, at) == Some('+') {
            at += 1;
        }
        if at == from {
            at += 1;
        }
        let (gone, come) = rows[from..].split_at_mut(middle - from);
        if gone.len() != at.saturating_sub(middle) {
            continue;
        }
        for (gone, come) in gone.iter_mut().zip(come) {
            if let (
                Row::Line {
                    code: old,
                    differs: left,
                    ..
                },
                Row::Line {
                    code: new,
                    differs: right,
                    ..
                },
            ) = (gone, come)
            {
                (*left, *right) = apart(old, new);
            }
        }
    }
}

/// The characters of `old` and of `new` between what both begin and what both end with, in whole
/// words. Nothing when little is the same: then the line is another one.
fn apart(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    let inside = |of: &[char], at: usize| at > 0 && word(of.get(at - 1)) && word(of.get(at));
    let mut start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    while inside(&old, start) || inside(&new, start) {
        start -= 1;
    }
    let ends = old[start..].iter().rev().zip(new[start..].iter().rev());
    let mut end = ends.take_while(|(a, b)| a == b).count();
    while end > 0 && (inside(&old, old.len() - end) || inside(&new, new.len() - end)) {
        end -= 1;
    }
    let same = old[..start].iter().chain(&old[old.len() - end..]);
    let same = same.filter(|c| !c.is_whitespace()).count();
    let whole = old.iter().filter(|c| !c.is_whitespace()).count();
    if same * 3 < whole || same == 0 {
        return (0..0, 0..0);
    }
    (start..old.len() - end, start..new.len() - end)
}

/// A diff's hunks: each line after its number and its sign, on the ground of what happened to it,
/// its code coloured as `language` and what changed in it marked; `…` between two hunks.
fn numbered<'a>(diff: impl Iterator<Item = &'a str>, language: &str, width: usize) -> Vec<Line> {
    let mut rows = parsed(diff);
    compare(&mut rows);
    let mut out: Vec<Line> = vec![];
    for row in &rows {
        let (number, sign, code, differs) = match row {
            Row::Gap => {
                out.push(Line::styled("       …", style::dim()));
                continue;
            }
            Row::Remark(text) => {
                let text = format!("         {}", printable(text));
                out.extend(fit(Line::styled(text, style::dim()), width));
                continue;
            }
            Row::Line {
                number,
                sign,
                code,
                differs,
            } => (number, *sign, code, differs),
        };
        let (ground, words, look) = match sign {
            '+' => (style::added(), Hue::AddedWords, style::done()),
            '-' => (style::removed(), Hue::RemovedWords, style::failed()),
            _ => (Style::new(), Hue::Panel, Style::new()),
        };
        let code = if ground == Style::new() {
            Line::styled(code.as_str(), look)
        } else {
            // What changed is in the terminal's own colour, which reads best on its ground.
            let marked = ground.on(words);
            restyled(
                &highlight::line(code, language).under(ground),
                differs,
                marked,
            )
        };
        let sign_look = ground.patch(look).patch(style::bold());
        for (at, code) in fit(code, width.saturating_sub(9).max(1))
            .into_iter()
            .enumerate()
        {
            let mut row = Line::from(match at {
                0 => vec![
                    Span::styled(format!("  {number:>4} "), style::dim()),
                    Span::styled(format!("{sign} "), sign_look),
                ],
                _ => vec![Span::raw(" ".repeat(7)), Span::styled("  ", ground)],
            });
            row.spans.extend(code.spans);
            out.extend(fit(row, width));
        }
    }
    out
}

/// `line` with the characters in `range` in `look` instead.
fn restyled(line: &Line, range: &Range<usize>, look: Style) -> Line {
    let mut out: Vec<Span> = vec![];
    let mut at = 0;
    for span in &line.spans {
        for c in span.content.chars() {
            let style = if range.contains(&at) {
                look
            } else {
                span.style
            };
            match out.last_mut() {
                Some(last) if last.style == style => last.content.push(c),
                _ => out.push(Span::styled(c, style)),
            }
            at += 1;
        }
    }
    Line::from(out)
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
            "✗ Run make · exit 1 · 6.4s\n  │ row 1\n  │ row 2\n  │ … 20 more rows · ctrl+o\n  │ row 23\n  │ row 24\n  │ row 25\n  │ row 26\n  │ row 27\n  │ row 28\n  │ row 29\n  │ row 30"
        );
        assert!(shown(true).contains("row 15"));
        // One that went well says the least, and its end says how.
        let Finish::Ran { output, millis, .. } = finish else {
            unreachable!()
        };
        let finish = Finish::Ran {
            code: 0,
            output,
            millis,
        };
        assert_eq!(
            plain(&finished(&run("make"), &finish, Path::new("/w"), 60, false)),
            "✓ Run make · 6.4s\n  │ … 27 more rows · ctrl+o\n  │ row 28\n  │ row 29\n  │ row 30"
        );
        // A row that is cut says so, however the call ended.
        for finish in [
            Finish::Stopped("x".repeat(90)),
            Finish::Done("x".repeat(90)),
        ] {
            let rows = plain(&finished(&run("a"), &finish, Path::new("/w"), 60, false));
            assert!(rows.ends_with("… full rows · ctrl+o"), "{rows}");
        }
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
            "✓ Edit src/a.rs +2 −2\n     9   a\n    10 - b\n    10 + c\n    11   d\n       …\n    40 - x\n    40 + y"
        );
    }

    #[test]
    fn a_failure_is_read_whole_and_a_cut_row_says_so() {
        let why = format!("could not apply: {}the end", "x".repeat(90));
        let failed = Finish::Failed(why);
        let rows = plain(&finished(
            &run("patch"),
            &failed,
            Path::new("/w"),
            40,
            false,
        ));
        assert!(
            rows.starts_with("✗ Run patch") && rows.contains("he end"),
            "{rows}"
        );
        let finish = Finish::Ran {
            code: 0,
            output: "x".repeat(90),
            millis: 5,
        };
        let shown = |open| plain(&finished(&run("a"), &finish, Path::new("/w"), 60, open));
        assert!(
            shown(false).ends_with("… full rows · ctrl+o"),
            "{}",
            shown(false)
        );
        assert!(!shown(true).contains("ctrl+o"));
    }

    #[test]
    fn what_changed_in_a_line_is_marked_in_whole_words() {
        let marked = |old: &str, new: &str| {
            let (left, right) = apart(old, new);
            let of = |text: &str, range: Range<usize>| -> String {
                text.chars().skip(range.start).take(range.len()).collect()
            };
            (of(old, left), of(new, right))
        };
        let pair = |old: &str, new: &str| (old.to_string(), new.to_string());
        assert_eq!(
            marked("let größe = one(a);", "let größe = other(a);"),
            pair("one", "other")
        );
        assert_eq!(marked("f(a)", "f(a, b)"), pair("", ", b"));
        // Another line, and the same one.
        assert_eq!(marked("return x", "}"), pair("", ""));
        assert_eq!(marked("same", "same"), pair("", ""));

        let marks = |diff: &str| {
            let rows = numbered(diff.lines(), "rs", 60);
            let spans = rows.into_iter().flat_map(|row| row.spans);
            let grounds = [Some(Hue::AddedWords), Some(Hue::RemovedWords)];
            let marked = spans.filter(|span| grounds.contains(&span.style.bg));
            marked.map(|span| span.content).collect::<Vec<_>>()
        };
        assert_eq!(marks("@@ -1 +1 @@\n-f(old);\n+f(new);\n"), ["old", "new"]);
        // Two for one: which took its place is a guess.
        assert!(marks("@@ -1 +1,2 @@\n-f(old);\n+f(new);\n+f(more);\n").is_empty());
        // Added before it is taken away, and so not in its place.
        assert!(marks("@@ -1 +1 @@\n+f(new);\n-f(old);\n").is_empty());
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
                rows.extend(running.live(cwd, width, Duration::from_secs(3), 4));
                for row in rows {
                    assert!(line_width(&row) <= width, "{width}: {}", row.plain());
                    assert!(!row.plain().contains('\u{1b}'));
                }
            }
        }
    }
}
