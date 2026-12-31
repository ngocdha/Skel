//! The changes of a session as the code view takes them: what differs since the session began, with an
//! entry for each file, or every edit of Skel's. The view gets other files whenever there is something
//! new. What the person had in those before is found again in them, by the file and by the line.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use opencode_code_view::notes::LineRange;
use rune_kit::diff;
use rune_kit::diff::DiffLine;
use rune_kit::diff::DiffRowKind;
use rune_kit::diff::DiffState;
use rune_kit::diff::FileDiff;
use rune_kit::diff::FileStatus;
use rune_kit::diff::LineRef;
use rune_kit::diff::Side;
use skel_events::Change;
use skel_events::Edit;
use skel_events::printable;

use crate::notes::Place;

/// What stands between a file's name and which of its changes this is.
const AGAIN: &str = " · change ";
/// What follows the name of a file as it was before.
const EARLIER: &str = " · earlier";

/// Which changes are in the view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// What differs since the session began, whoever changed it.
    #[default]
    Began,
    /// Every edit of Skel's since the session was opened here, in the order they were made.
    Edits,
}

/// One file in the view.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its name there, which no other has.
    pub name: String,
    /// The file, from the session's folder.
    pub path: String,
    /// Its place among the changes. A file as it was before has none: it is there for the comments on it.
    pub at: Option<usize>,
    pub status: FileStatus,
    /// What it is now besides its lines, where that changed.
    pub kind: Option<&'static str>,
    pub added: usize,
    pub removed: usize,
    /// The person has seen it as it is now.
    pub seen: bool,
}

impl Entry {
    fn of(file: &FileDiff) -> Self {
        Self {
            name: file.path().into(),
            path: file.path().into(),
            at: None,
            status: file.status,
            kind: None,
            added: file.additions(),
            removed: file.deletions(),
            seen: false,
        }
    }
}

/// What the view has, in its order.
#[derive(Default)]
pub struct Sheet {
    /// Which of the lists it is, once there is one.
    pub scope: Option<Scope>,
    pub entries: Vec<Entry>,
}

impl Sheet {
    /// For each of `now` the entry that has it already. `had` is what they were made of.
    pub fn known(
        &self,
        scope: Option<Scope>,
        had: &[Change],
        now: &[Change],
    ) -> Vec<Option<usize>> {
        let entries = self.entries.iter().enumerate();
        let made = entries.filter_map(|(nth, own)| Some((own.at?, nth)));
        match scope.filter(|_| self.scope == scope) {
            None => vec![None; now.len()],
            // They are only ever added.
            Some(Scope::Edits) => {
                let made: HashMap<usize, usize> = made.collect();
                (0..now.len()).map(|at| made.get(&at).copied()).collect()
            }
            Some(Scope::Began) => {
                let made = made.filter_map(|(at, nth)| Some((last(had.get(at)?), (at, nth))));
                let made: HashMap<&Path, (usize, usize)> = made.collect();
                let known = |own: &Change| {
                    let (at, nth) = made.get(last(own))?;
                    (had[*at] == *own).then_some(*nth)
                };
                now.iter().map(known).collect()
            }
        }
    }

    /// Whether the view has to change for what is `known` like this.
    pub fn is_news(&self, scope: Option<Scope>, known: &[Option<usize>]) -> bool {
        let entries = self.entries.iter().enumerate();
        let own = entries.filter(|(_, own)| own.at.is_some());
        self.scope != scope || !own.map(|(nth, _)| Some(nth)).eq(known.iter().copied())
    }

    /// Takes `now` into the view, which had these `files`. Only what is not `known` is read: with
    /// hundreds of files, to read all of them takes longer than a frame.
    ///
    /// The comments at `places` go along with their lines. Where those are gone, the file stays too as
    /// it was, with the part that the comment is on.
    pub fn renew<'a>(
        &mut self,
        scope: Option<Scope>,
        (now, known): (&[Change], &[Option<usize>]),
        files: Vec<FileDiff>,
        cwd: &Path,
        places: impl Iterator<Item = &'a mut Place>,
    ) -> (Vec<FileDiff>, Moves) {
        self.scope = scope;
        let entries = std::mem::take(&mut self.entries);
        let mut moves = Moves {
            names: entries.iter().map(|own| own.name.clone()).collect(),
            ..Moves::default()
        };
        let paths: Vec<String> = entries.iter().map(|own| own.path.clone()).collect();
        let earlier: Vec<bool> = entries.iter().map(|own| own.at.is_none()).collect();
        let mut before: Vec<_> = entries.into_iter().zip(files).map(Some).collect();
        let mut files = vec![];
        let mut times: HashMap<String, usize> = HashMap::new();
        // A file can be called as another one's second change is here.
        let paths_now = now.iter().map(|own| near_name(last(own), cwd));
        let paths_now: HashSet<String> = paths_now.collect();
        for (at, change) in now.iter().enumerate() {
            let known = known.get(at).copied().flatten();
            let known = known.and_then(|nth| before.get_mut(nth)?.take());
            let (mut own, mut file) = known.unwrap_or_else(|| {
                let file = file(change, cwd);
                let own = Entry {
                    kind: kind(change),
                    ..Entry::of(&file)
                };
                (own, file)
            });
            own.at = Some(at);
            let time = times.entry(own.path.clone()).or_insert(0);
            // A comment is about one of them.
            let name = loop {
                *time += 1;
                if *time == 1 {
                    break own.path.clone();
                }
                let name = format!("{}{AGAIN}{time}", own.path);
                if !paths_now.contains(&name) {
                    break name;
                }
            };
            if own.name != name || file.path() != name {
                rename(&mut file, &name);
                own.name = name;
            }
            self.entries.push(own);
            files.push(file);
        }
        moves.before = before.into_iter().map(|own| Some(own?.1)).collect();

        let mut stay: Vec<(usize, String, Vec<LineRange>)> = vec![];
        for place in places {
            let Some(from) = moves.names.iter().position(|own| *own == place.file) else {
                continue;
            };
            let found = self.find(&mut moves, &files, from, &paths[from], place.range);
            if let Some((to, range)) = found {
                place.file.clone_from(&self.entries[to].name);
                place.range = range;
                continue;
            }
            let nth = stay.iter().position(|own| own.0 == from);
            let nth = nth.unwrap_or_else(|| {
                let taken = |name: &String| {
                    moves.names.contains(name)
                        || paths_now.contains(name)
                        || stay.iter().any(|own| own.1 == *name)
                };
                let mut names = (1..).map(|time| match time {
                    1 => format!("{}{EARLIER}", paths[from]),
                    time => format!("{}{EARLIER} {time}", paths[from]),
                });
                let name = match earlier[from] {
                    true => Some(moves.names[from].clone()),
                    false => names.find(|name| !taken(name)),
                };
                stay.push((from, name.unwrap_or_default(), vec![]));
                stay.len() - 1
            });
            place.file.clone_from(&stay[nth].1);
            stay[nth].2.push(place.range);
        }
        for (from, name, ranges) in stay {
            let Some(mut file) = moves.before[from].clone() else {
                continue;
            };
            file.hunks.retain_mut(|hunk| cut(hunk, &ranges));
            rename(&mut file, &name);
            let own = Entry {
                path: paths[from].clone(),
                ..Entry::of(&file)
            };
            // After the file as it is now, or else where it was.
            let mut own_path = self.entries.iter();
            let here = own_path.rposition(|own| own.path == paths[from]);
            let near = || {
                let mut before = moves.names[..from].iter().rev();
                before.find_map(|name| self.entries.iter().position(|own| own.name == *name))
            };
            let at = here.or_else(near).map_or(0, |at| at + 1);
            self.entries.insert(at, own);
            files.insert(at, file);
        }
        moves.arrive(&self.entries);
        (files, moves)
    }

    /// Where the lines of a comment are now: in the entry with the same name, or else in the last one of
    /// that file which has them.
    fn find(
        &self,
        moves: &mut Moves,
        files: &[FileDiff],
        from: usize,
        path: &str,
        range: LineRange,
    ) -> Option<(usize, LineRange)> {
        let entries = self.entries.iter().enumerate().rev();
        let mut all: Vec<usize> = entries
            .filter(|(_, own)| own.path == path)
            .map(|(at, _)| at)
            .collect();
        all.sort_by_key(|at| self.entries[*at].name != moves.names[from]);
        all.into_iter()
            .find_map(|to| Some((to, moves.range(files, (from, to), range)?)))
    }

    /// The path of the file that is called so in the view.
    pub fn path<'a>(&'a self, name: &'a str) -> &'a str {
        self.place(name).map_or(name, |at| &self.entries[at].path)
    }

    pub fn place(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|own| own.name == name)
    }

    /// How many of the files the person has seen, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        let own = self.entries.iter().filter(|own| own.at.is_some());
        let seen = own.clone().filter(|own| own.seen).count();
        (seen, own.count())
    }

    /// Whether a file is there as it was before, and no comment is in it any more. `commented` has the
    /// names of those with one.
    pub fn has_unused<'a>(&self, mut commented: impl Iterator<Item = &'a str>) -> bool {
        let mut earlier = self.entries.iter().filter(|own| own.at.is_none());
        let Some(own) = earlier.next() else {
            return false;
        };
        let commented: Vec<&str> = commented.by_ref().collect();
        let mut all = std::iter::once(own).chain(earlier);
        all.any(|own| !commented.contains(&own.name.as_str()))
    }
}

/// Where the files that were in the view are in it now.
#[derive(Default)]
pub struct Moves {
    names: Vec<String>,
    /// Those that are not in it again as they were.
    before: Vec<Option<FileDiff>>,
    to: Vec<Option<usize>>,
    /// The lines of a side, by the file before and the one now.
    tracks: HashMap<(usize, usize, Side), Track>,
}

impl Moves {
    fn arrive(&mut self, entries: &[Entry]) {
        let places: HashMap<&str, usize> = entries
            .iter()
            .enumerate()
            .map(|(at, own)| (own.name.as_str(), at))
            .collect();
        let to = |name: &String| places.get(name.as_str()).copied();
        self.to = self.names.iter().map(to).collect();
        self.tracks.clear();
    }

    /// Where this file is now.
    pub fn file(&self, from: usize) -> Option<usize> {
        self.to.get(from).copied().flatten()
    }

    /// Where it is, or else the file that came after it, or before it.
    pub fn near(&self, from: usize) -> Option<usize> {
        let after = (from..self.to.len()).find_map(|own| self.file(own));
        after.or_else(|| (0..from).rev().find_map(|own| self.file(own)))
    }

    /// Where this line is now. With `near` it can be one beside it, where that line is gone.
    pub fn line(&mut self, now: &[FileDiff], line: DiffLine, near: bool) -> Option<DiffLine> {
        let to = self.file(line.file)?;
        let number = self.number(now, (line.file, to), line.at, near)?;
        let at = LineRef::new(line.at.side, number);
        Some(DiffLine { file: to, at })
    }

    fn number(
        &mut self,
        now: &[FileDiff],
        (from, to): (usize, usize),
        at: LineRef,
        near: bool,
    ) -> Option<u32> {
        // It is the same file.
        let Some(before) = self.before.get(from)? else {
            return Some(at.line);
        };
        let now = now.get(to)?;
        let track = self.tracks.entry((from, to, at.side));
        let track = track.or_insert_with(|| Track::new(before, now, at.side));
        track.find(at.line, near)
    }

    /// Where these lines are now, as far as they are still there.
    fn range(
        &mut self,
        now: &[FileDiff],
        way: (usize, usize),
        range: LineRange,
    ) -> Option<LineRange> {
        let first = range.side.unwrap_or(Side::New);
        let last = range.anchor_side();
        if first != last {
            // From the lines before a change to those after it. Both ends have to be there.
            let start = self.number(now, way, LineRef::new(first, range.start), false)?;
            let end = self.number(now, way, LineRef::new(last, range.end), false)?;
            return Some(LineRange {
                start,
                end,
                ..range
            });
        }
        let (from, to) = range.ordered();
        let mut own = vec![];
        for line in from..=to {
            own.extend(self.number(now, way, LineRef::new(first, line), false));
        }
        let (start, end) = (*own.first()?, *own.last()?);
        Some(LineRange {
            start,
            end,
            ..range
        })
    }
}

/// Where each line of one side of a file is, once the file is another one.
struct Track {
    from: Vec<u32>,
    to: Vec<Option<u32>>,
}

impl Track {
    fn new(before: &FileDiff, now: &FileDiff, side: Side) -> Self {
        let lines = |own: &FileDiff| {
            let (mut text, mut numbers) = (String::new(), vec![]);
            for line in own.hunks.iter().flat_map(|own| &own.lines) {
                if let Some(number) = line.number(side) {
                    text.push_str(&line.text);
                    text.push('\n');
                    numbers.push(number);
                }
            }
            (text, numbers)
        };
        let ((before, from), (now, numbers)) = (lines(before), lines(now));
        let name = || Some(String::new());
        let apart = FileDiff::between_with_context(name(), name(), &before, &now, 0);
        let mut to = vec![None; from.len()];
        // The lines that both have lie between those that differ.
        let mut both = |mut own: usize, mut other: usize, end: usize| {
            while own < end.min(from.len()) {
                to[own] = numbers.get(other).copied();
                (own, other) = (own + 1, other + 1);
            }
        };
        let (mut own, mut other) = (0, 0);
        for hunk in &apart.hunks {
            both(own, other, hunk.first(Side::Old) as usize - 1);
            own = hunk.end_u64(Side::Old) as usize - 1;
            other = hunk.end_u64(Side::New) as usize - 1;
        }
        both(own, other, usize::MAX);
        Self { from, to }
    }

    fn find(&self, line: u32, near: bool) -> Option<u32> {
        let at = self.from.partition_point(|own| *own < line);
        let to = |at: usize| self.to.get(at).copied().flatten();
        if !near {
            return to(at).filter(|_| self.from[at] == line);
        }
        let beside = |own: usize| to(at + own).or_else(|| to(at.checked_sub(own)?));
        (0..=self.to.len()).find_map(beside)
    }
}

/// The lines around a comment that stay with it.
const AROUND: usize = 3;

/// Leaves of `hunk` what is around these lines. Whether it has any of them.
fn cut(hunk: &mut diff::Hunk, ranges: &[LineRange]) -> bool {
    let commented = |line: &diff::Line| {
        [Side::Old, Side::New].into_iter().any(|side| {
            let of = |own: u32| ranges.iter().any(|range| range.contains(own, Some(side)));
            line.number(side).is_some_and(of)
        })
    };
    let (first, last) = (
        hunk.lines.iter().position(commented),
        hunk.lines.iter().rposition(commented),
    );
    let (Some(first), Some(last)) = (first, last) else {
        return false;
    };
    let (mut old, mut new) = (hunk.first(Side::Old), hunk.first(Side::New));
    hunk.lines.truncate(last + 1 + AROUND);
    for line in hunk.lines.drain(..first.saturating_sub(AROUND)) {
        old += u32::from(line.old.is_some());
        new += u32::from(line.new.is_some());
    }
    let count = |side| {
        let lines = hunk.lines.iter().filter(|line| line.number(side).is_some());
        lines.count() as u32
    };
    (hunk.old_count, hunk.new_count) = (count(Side::Old), count(Side::New));
    // Without any line on a side it is the one after which the others come.
    let start = |first: u32, count: u32| if count == 0 { first - 1 } else { first };
    hunk.old_start = start(old, hunk.old_count);
    hunk.new_start = start(new, hunk.new_count);
    diff::pair_lines(std::slice::from_mut(hunk));
    true
}

/// The file that a change is about, by the name it has in the end.
pub fn last(change: &Change) -> &Path {
    change.moved_to.as_deref().unwrap_or(&change.path)
}

fn rename(file: &mut FileDiff, name: &str) {
    match &mut file.new_path {
        Some(path) => *path = name.into(),
        None => file.old_path = Some(name.into()),
    }
}

/// What a file is now that it was not, by the modes that Git says before the lines. A link's only line
/// is where it leads, and what can be run looks no different.
fn kind(change: &Change) -> Option<&'static str> {
    let Edit::Changed(diff) = &change.edit else {
        return None;
    };
    let mut lines = diff.lines();
    let was = lines.next()?.strip_prefix("old mode ")?;
    let is = lines.next()?.strip_prefix("new mode ")?;
    match (was, is) {
        (_, "120000") => Some("now a link"),
        ("120000", "100755") => Some("no longer a link, now executable"),
        ("120000", _) => Some("no longer a link"),
        (_, "100755") => Some("now executable"),
        _ => Some("no longer executable"),
    }
}

/// A row of the view on the screen, the head of a file or a line, and how far under the top it begins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub file: usize,
    pub line: Option<LineRef>,
    pub under: f64,
}

impl Spot {
    /// By the key that the view gives the row: `df2` or `df2.n14`. Other rows are none to hold on to.
    pub fn of(key: &str, under: f64) -> Option<Self> {
        let key = key.strip_prefix("df")?;
        let (file, line) = match key.split_once('.') {
            Some((file, line)) => (file, Some(line)),
            None => (key, None),
        };
        let line = match line {
            Some(line) => {
                let (side, number) = match line.strip_prefix('n') {
                    Some(number) => (Side::New, number),
                    None => (Side::Old, line.strip_prefix(['c', 'o'])?),
                };
                Some(LineRef::new(side, number.parse().ok()?))
            }
            None => None,
        };
        let file = file.parse().ok()?;
        Some(Self { file, line, under })
    }

    /// The first row on the screen, as the view knows it.
    pub fn first(shown: &DiffState) -> Option<Self> {
        let mut rows = shown.visible_rows().filter_map(|at| shown.row_meta(at));
        rows.find_map(|row| {
            let old = row.old_line.map(|own| LineRef::new(Side::Old, own));
            let new = row.new_line.map(|own| LineRef::new(Side::New, own));
            let line = match row.kind {
                DiffRowKind::FileHeader => None,
                DiffRowKind::Line => Some(old.or(new)?),
                DiffRowKind::FileNote | DiffRowKind::Gap(_) => return None,
            };
            Some(Self {
                file: row.file,
                line,
                under: 0.0,
            })
        })
    }

    /// The key of its row, if it has one.
    pub fn key(&self, shown: &mut DiffState) -> Option<String> {
        let Some(at) = self.line else {
            return (self.file < shown.files().len()).then(|| format!("df{}", self.file));
        };
        // Only a line that is marked says its key.
        let marked = shown.cursor();
        shown.set_cursor(Some(DiffLine {
            file: self.file,
            at,
        }));
        let key = shown.cursor_key();
        shown.set_cursor(marked);
        Some(key?.split('/').next()?.to_owned())
    }
}

/// Folds these files. With each of them the view lays out all of its rows again, which is soon done
/// while there is only one file in it.
pub fn fold(shown: &mut DiffState, files: &[usize]) {
    if files.len() > 2 {
        shown.show_only(files.first().copied());
    }
    for file in files {
        shown.set_collapsed(*file, true);
    }
    shown.show_only(None);
}

/// Marks a line for the keys, unless one is marked: the one that had them `last`, or else the first.
/// Whether there is any.
pub fn mark(shown: &mut DiffState, last: Option<DiffLine>) -> bool {
    if shown.cursor().is_none() {
        shown.set_cursor(last);
    }
    if shown.cursor().is_none() {
        shown.set_cursor(first(shown, 0));
    }
    shown.cursor().is_some()
}

/// The first line that is shown of this file and those after it.
pub fn first(shown: &DiffState, file: usize) -> Option<DiffLine> {
    let rows = (0..shown.row_count()).filter_map(|at| shown.row_meta(at));
    let mut rows = rows.filter(|row| row.file >= file);
    rows.find_map(|row| {
        let at = match (row.new_line, row.old_line) {
            (Some(line), _) => LineRef::new(Side::New, line),
            (None, Some(line)) => LineRef::new(Side::Old, line),
            (None, None) => return None,
        };
        Some(DiffLine { file: row.file, at })
    })
}

/// The name of a file from the session's folder.
pub fn near_name(path: &Path, cwd: &Path) -> String {
    let near = path.strip_prefix(cwd).unwrap_or(path);
    skel_events::one_row(&near.to_string_lossy())
}

pub fn file(change: &Change, cwd: &Path) -> FileDiff {
    let old = near_name(&change.path, cwd);
    let new = change.moved_to.as_deref();
    let new = new.map_or_else(|| old.clone(), |path| near_name(path, cwd));
    // The texts themselves are not needed: all of their lines are in the view.
    match &change.edit {
        Edit::Added(text) => {
            FileDiff::between(None, Some(new), "", &printable(text)).into_patch_only()
        }
        Edit::Removed(text) => {
            FileDiff::between(Some(old), None, &printable(text), "").into_patch_only()
        }
        Edit::Changed(diff) => {
            // Its hunks alone: the names are said above them, and a file can have any name.
            let hunks = match diff.starts_with("@@ ") {
                true => diff,
                false => diff.find("\n@@ ").map_or("", |at| &diff[at + 1..]),
            };
            let patch = format!("--- a/f\n+++ b/f\n{}", printable(hunks));
            let parsed = rune_kit::diff::parse(&patch).into_iter().next();
            let moved = old != new;
            let empty = || FileDiff::between(Some(old.clone()), Some(new.clone()), "", "");
            let mut own = parsed.unwrap_or_else(empty);
            own.status = match moved {
                true => FileStatus::Renamed,
                false => FileStatus::Modified,
            };
            (own.old_path, own.new_path) = (Some(old), Some(new));
            own
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    const CWD: &str = "/w";

    fn counts(own: &FileDiff) -> (usize, usize) {
        (own.additions(), own.deletions())
    }

    fn change(path: &str, edit: Edit) -> Change {
        Change {
            path: path.into(),
            moved_to: None,
            edit,
        }
    }

    /// The change of a file from these lines to those.
    fn edited(path: &str, before: &[&str], after: &[&str]) -> Change {
        let text = |own: &[&str]| {
            own.iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>()
        };
        let own = FileDiff::from_texts("f", &text(before), &text(after)).patch();
        change(path, Edit::Changed(own))
    }

    /// A view as the window has it, without the window.
    #[derive(Default)]
    struct View {
        sheet: Sheet,
        had: Vec<Change>,
        files: Vec<FileDiff>,
        notes: Vec<Place>,
    }

    impl View {
        fn gets(&mut self, scope: Scope, now: &[Change]) -> Moves {
            let known = self.sheet.known(Some(scope), &self.had, now);
            let files = std::mem::take(&mut self.files);
            let places = self.notes.iter_mut();
            let cwd = Path::new(CWD);
            let own = self
                .sheet
                .renew(Some(scope), (now, &known), files, cwd, places);
            self.files = own.0;
            self.had = now.to_vec();
            let names: Vec<_> = self.files.iter().map(FileDiff::path).collect();
            assert_eq!(names, self.names(), "the view and the list differ");
            own.1
        }

        fn names(&self) -> Vec<&str> {
            let all = self.sheet.entries.iter();
            all.map(|own| own.name.as_str()).collect()
        }

        fn comment(&mut self, file: &str, side: Side, lines: (u32, u32)) {
            self.notes.push(Place {
                file: file.into(),
                range: LineRange {
                    start: lines.0,
                    end: lines.1,
                    side: Some(side),
                    end_side: None,
                },
            });
        }

        /// The file and the lines of each comment.
        fn commented(&self) -> Vec<(&str, u32, u32)> {
            let of = |own: &Place| (own.range.start, own.range.end);
            let all = self.notes.iter();
            all.map(|own| (own.file.as_str(), of(own).0, of(own).1))
                .collect()
        }
    }

    fn new_line(line: u32) -> LineRef {
        LineRef::new(Side::New, line)
    }

    #[test]
    fn a_change_keeps_its_lines_and_its_name() {
        let diff = "@@ -1,2 +1,2 @@\n x\n-a\n+b\n";
        let changes = [
            change("/w/new.rs", Edit::Added("1\n2\n".into())),
            change("/w/old.rs", Edit::Removed("1\n".into())),
            change("/w/src/a.rs", Edit::Changed(diff.into())),
            change(
                "/other/b.rs",
                Edit::Changed(format!("--- a/x @@ y\n+++ b/x @@ y\n{diff}")),
            ),
        ];
        let mut view = View::default();
        view.gets(Scope::Began, &changes);
        let files = &view.files;
        let counts: Vec<_> = files.iter().map(counts).collect();
        assert_eq!(counts, [(2, 0), (0, 1), (1, 1), (1, 1)]);
        let told = |own: &Entry| (own.added, own.removed);
        let told: Vec<_> = view.sheet.entries.iter().map(told).collect();
        assert_eq!(told, counts);
        assert_eq!(files[0].new_path.as_deref(), Some("new.rs"));
        assert_eq!(files[1].old_path.as_deref(), Some("old.rs"));
        assert_eq!(files[2].new_path.as_deref(), Some("src/a.rs"));
        assert_eq!(files[3].new_path.as_deref(), Some("/other/b.rs"));
    }

    #[test]
    fn a_file_that_was_changed_again_is_told_apart() {
        let added = change("/w/a.rs", Edit::Added("1\n".into()));
        let again = change("/w/a.rs", Edit::Changed("@@ -1 +1 @@\n-1\n+2\n".into()));
        let removed = change("/w/a.rs", Edit::Removed("2\n".into()));
        let mut view = View::default();
        view.gets(Scope::Edits, &[added, again, removed]);
        let names = view.names();
        assert_eq!(names, ["a.rs", "a.rs · change 2", "a.rs · change 3"]);
        assert!(names.iter().all(|own| view.sheet.path(own) == "a.rs"));
        assert_eq!(view.files[1].status, FileStatus::Modified);
    }

    #[test]
    fn a_file_that_is_called_like_another_ones_change_is_told_apart_too() {
        let own = |path: &str| change(path, Edit::Added("1\n".into()));
        let odd = "/w/a.rs · change 2";
        for all in [
            [own("/w/a.rs"), own("/w/a.rs"), own(odd)],
            [own(odd), own("/w/a.rs"), own("/w/a.rs")],
            // Two names that are shown as one.
            [own("/w/a\tb"), own("/w/a b"), own("/w/a b · change 2")],
        ] {
            let mut view = View::default();
            view.gets(Scope::Edits, &all);
            let names: HashSet<&str> = view.names().into_iter().collect();
            assert_eq!(names.len(), 3, "{names:?}");
        }
        let mut view = View::default();
        view.gets(Scope::Began, &[own(odd)]);
        assert_eq!(view.sheet.path("a.rs · change 2"), "a.rs · change 2");
        // So is one that is called like a file as it was.
        view.gets(Scope::Began, &[own("/w/b"), own("/w/c")]);
        view.comment("b", Side::New, (1, 1));
        view.gets(Scope::Began, &[own("/w/b · earlier"), own("/w/c")]);
        let names: HashSet<&str> = view.names().into_iter().collect();
        assert_eq!(names.len(), 3, "{names:?}");
        assert_eq!(view.sheet.path(&view.notes[0].file), "b");
    }

    #[test]
    fn a_link_and_what_can_be_run_are_said() {
        let modes = |was: &str, is: &str, rest: &str| {
            let own = format!("old mode {was}\nnew mode {is}\n{rest}");
            kind(&change("/w/a", Edit::Changed(own)))
        };
        let lines = "--- a\n+++ b\n@@ -1 +1 @@\n-1\n+/etc/passwd\n";
        assert_eq!(modes("100644", "120000", lines), Some("now a link"));
        assert_eq!(modes("120000", "100644", lines), Some("no longer a link"));
        assert_eq!(modes("100644", "100755", ""), Some("now executable"));
        assert_eq!(modes("100755", "100644", ""), Some("no longer executable"));
        assert_eq!(kind(&change("/w/a", Edit::Changed(lines.into()))), None);
        // A line of the file cannot say it.
        let said = "@@ -1 +1 @@\n-old mode 100644\n+new mode 100755\n";
        assert_eq!(kind(&change("/w/a", Edit::Changed(said.into()))), None);
    }

    #[test]
    fn a_change_is_read_once() {
        let first = change("/w/a.rs", Edit::Added("1\n".into()));
        let again = change("/w/a.rs", Edit::Changed("@@ -1 +1 @@\n-1\n+2\n".into()));
        let mut view = View::default();
        view.gets(Scope::Edits, std::slice::from_ref(&first));
        // Were the first one read again, it would have another name now.
        let other = change("/w/other.rs", Edit::Added("1\n".into()));
        view.gets(Scope::Edits, &[other.clone(), again.clone()]);
        assert_eq!(view.names(), ["a.rs", "a.rs · change 2"]);

        // Of files it is the same change or it is read, wherever it comes.
        let mut view = View::default();
        view.gets(Scope::Began, &[first.clone(), other.clone()]);
        let now = [change("/w/0.rs", Edit::Added("0\n".into())), other, again];
        let known = view.sheet.known(Some(Scope::Began), &view.had, &now);
        assert_eq!(known, [None, Some(1), None]);
        assert!(view.sheet.is_news(Some(Scope::Began), &known));
        view.gets(Scope::Began, &now);
        assert_eq!(view.names(), ["0.rs", "other.rs", "a.rs"]);
        let known = view.sheet.known(Some(Scope::Began), &view.had, &now);
        assert!(!view.sheet.is_news(Some(Scope::Began), &known));
        // The other list has none of them.
        let known = view.sheet.known(Some(Scope::Edits), &view.had, &now);
        assert_eq!(known, [None; 3]);
        assert!(view.sheet.is_news(Some(Scope::Edits), &known));
    }

    #[test]
    fn a_move_without_lines_is_still_listed() {
        let moved = Change {
            moved_to: Some("/w/b\u{202e}.rs".into()),
            ..change("/w/a.rs", Edit::Changed(String::new()))
        };
        let own = file(&moved, Path::new(CWD));
        assert_eq!(own.status, FileStatus::Renamed);
        assert_eq!(own.old_path.as_deref(), Some("a.rs"));
        assert_eq!(own.new_path.as_deref(), Some("b\\u{202e}.rs"));
        assert_eq!(counts(&own), (0, 0));
    }

    #[test]
    fn a_line_is_found_again_in_the_same_file() {
        let before = ["a", "}", "b", "}", "c"];
        let mut view = View::default();
        view.gets(
            Scope::Began,
            &[
                edited("/w/a.rs", &["a"], &before),
                edited("/w/b.rs", &["x", "y"], &["x"]),
                change("/w/c.rs", Edit::Added("c\n".into())),
            ],
        );
        // Two lines come before it, a file before that, and another one goes.
        let after = ["a", "0", "1", "}", "B", "}", "c"];
        let mut moves = view.gets(
            Scope::Began,
            &[
                change("/w/0.rs", Edit::Added("0\n".into())),
                edited("/w/a.rs", &["a"], &after),
                change("/w/c.rs", Edit::Added("c\n".into())),
            ],
        );
        let now = &view.files;
        let mut find = |file, at, near| {
            let own = moves.line(now, DiffLine { file, at }, near)?;
            Some((own.file, own.at.line))
        };
        assert_eq!(find(0, new_line(1), false), Some((1, 1)));
        // Of the lines that read the same it is the one with the same lines around it.
        assert_eq!(find(0, new_line(2), false), Some((1, 4)));
        assert_eq!(find(0, new_line(4), false), Some((1, 6)));
        assert_eq!(find(0, new_line(5), false), Some((1, 7)));
        // One that is gone has one beside it.
        assert_eq!(find(0, new_line(3), false), None);
        assert_eq!(find(0, new_line(3), true), Some((1, 6)));
        assert_eq!(find(0, new_line(99), true), Some((1, 7)));
        assert_eq!(find(0, LineRef::new(Side::Old, 1), false), Some((1, 1)));
        // The file is as it was, in another place.
        assert_eq!(find(2, new_line(1), false), Some((2, 1)));
        // And this one is gone.
        assert_eq!(find(1, new_line(1), true), None);
        assert_eq!(moves.near(1), Some(2));
        assert_eq!(moves.near(2), Some(2));
    }

    #[test]
    fn the_last_file_that_goes_has_the_one_before_it() {
        let own = |path: &str| change(path, Edit::Added("1\n".into()));
        let mut view = View::default();
        view.gets(Scope::Began, &[own("/w/a"), own("/w/b")]);
        let moves = view.gets(Scope::Began, &[own("/w/a")]);
        assert_eq!((moves.file(1), moves.near(1)), (None, Some(0)));
        let moves = view.gets(Scope::Began, &[]);
        assert_eq!(moves.near(0), None);
    }

    #[test]
    fn a_comment_goes_along_with_its_lines() {
        let mut view = View::default();
        let before = ["one", "two", "three", "four"];
        view.gets(Scope::Began, &[edited("/w/a.rs", &["one", "old"], &before)]);
        view.comment("a.rs", Side::New, (3, 3));
        view.comment("a.rs", Side::New, (4, 2));
        view.comment("a.rs", Side::Old, (2, 2));
        view.notes.push(Place {
            file: "a.rs".into(),
            range: LineRange {
                start: 2,
                end: 3,
                side: Some(Side::Old),
                end_side: Some(Side::New),
            },
        });
        let after = ["zero", "one", "two", "three", "FOUR"];
        view.gets(Scope::Began, &[edited("/w/a.rs", &["one", "old"], &after)]);
        // Of those on several lines the ones that are left.
        let own = view.commented();
        assert_eq!(
            own,
            [
                ("a.rs", 4, 4),
                ("a.rs", 3, 4),
                ("a.rs", 2, 2),
                ("a.rs", 2, 4)
            ]
        );
        assert_eq!(view.names(), ["a.rs"]);
    }

    #[test]
    fn a_comment_whose_lines_are_gone_keeps_them() {
        let own = |path: &str| change(path, Edit::Added("x\ny\n".into()));
        let long: Vec<String> = (0..60).map(|at| at.to_string()).collect();
        let long: Vec<&str> = long.iter().map(String::as_str).collect();
        let mut both = long.clone();
        (both[5], both[50]) = ("five", "fifty");
        let mut view = View::default();
        let first = [own("/w/a"), edited("/w/b", &long, &both), own("/w/c")];
        view.gets(Scope::Began, &first);
        view.comment("b", Side::New, (6, 6));
        view.comment("a", Side::New, (1, 1));

        // The line is another one now. The part of the file that it was in stays beside the new one.
        both[5] = "FIVE";
        let second = [own("/w/a"), edited("/w/b", &long, &both), own("/w/c")];
        let mut moves = view.gets(Scope::Began, &second);
        assert_eq!(view.names(), ["a", "b", "b · earlier", "c"]);
        assert_eq!(view.commented(), [("b · earlier", 6, 6), ("a", 1, 1)]);
        let lines = |own: &FileDiff| {
            let all = own.hunks.iter().flat_map(|own| &own.lines);
            all.map(|own| own.text.clone()).collect::<Vec<_>>()
        };
        assert!(lines(&view.files[2]).contains(&"five".into()));
        assert!(!lines(&view.files[2]).contains(&"fifty".into()));
        assert_eq!(view.sheet.progress(), (0, 3));
        // Whoever reads that file goes on in the new one.
        let line = DiffLine {
            file: 1,
            at: new_line(51),
        };
        assert_eq!(moves.line(&view.files, line, false).unwrap().file, 1);

        // The next answer changes nothing of that, and one more line that goes has a name of its own.
        view.comment("b", Side::New, (51, 51));
        both[50] = "FIFTY";
        let third = [own("/w/a"), edited("/w/b", &long, &both), own("/w/c")];
        view.gets(Scope::Began, &third);
        let names = ["a", "b", "b · earlier", "b · earlier 2", "c"];
        assert_eq!(view.names(), names);
        assert_eq!(view.commented()[2], ("b · earlier 2", 51, 51));

        // The file goes, and both stay where it was.
        view.gets(Scope::Began, &[own("/w/a"), own("/w/c")]);
        assert_eq!(view.names(), ["a", "b · earlier", "b · earlier 2", "c"]);

        // What was there comes back, and so do the comments.
        view.gets(Scope::Began, &first);
        assert_eq!(view.names(), ["a", "b", "c"]);
        assert_eq!(view.commented(), [("b", 6, 6), ("a", 1, 1), ("b", 51, 51)]);
    }

    #[test]
    fn a_file_that_goes_leaves_only_what_is_commented_on() {
        let text: String = (1..100).map(|at| format!("{at}\n")).collect();
        let own = |path: &str| change(path, Edit::Added(text.clone()));
        let mut view = View::default();
        view.gets(Scope::Began, &[own("/w/a"), own("/w/b")]);
        view.comment("a", Side::New, (50, 51));
        view.gets(Scope::Began, &[]);
        assert_eq!(view.names(), ["a · earlier"]);
        let hunk = &view.files[0].hunks[0];
        let lines: Vec<_> = hunk.lines.iter().map(|own| own.text.as_str()).collect();
        assert_eq!(lines, ["47", "48", "49", "50", "51", "52", "53", "54"]);
        assert_eq!(hunk.header(), "@@ -0,0 +47,8 @@");
        // The view finds the lines by their numbers.
        let mut state = DiffState::new(view.files.clone());
        assert_eq!(state.row_of_line(0, Side::New, 50), Some(4));
        assert!(mark(&mut state, None) && state.cursor().unwrap().at.line == 47);
        let commented = |view: &View| {
            let names = view.notes.iter().map(|own| own.file.as_str());
            view.sheet.has_unused(names)
        };
        assert!(!commented(&view));
        // It was sent or removed.
        view.notes.clear();
        assert!(commented(&view));
        view.gets(Scope::Began, &[]);
        assert!(view.names().is_empty() && !commented(&view));
    }

    #[test]
    fn what_is_left_of_a_change_is_a_change_of_its_own() {
        let before: Vec<String> = (1..=20).map(|at| format!("{at}")).collect();
        let before: Vec<&str> = before.iter().map(String::as_str).collect();
        let mut after = before.clone();
        after.splice(3..5, ["four", "five", "and a half"]);
        after.remove(9);
        let mut own = file(&edited("/w/a", &before, &after), Path::new(CWD));
        let whole = own.hunks[0].clone();
        let of = |start, end, side| LineRange {
            start,
            end,
            side: Some(side),
            end_side: None,
        };
        // In the middle of a change, at the beginning and at the very end.
        for (range, header) in [
            (of(5, 5, Side::Old), "@@ -2,4 +2,5 @@"),
            (of(1, 1, Side::New), "@@ -1,4 +1,3 @@"),
            (of(12, 12, Side::Old), "@@ -9,4 +10,3 @@"),
        ] {
            own.hunks = vec![whole.clone()];
            assert!(cut(&mut own.hunks[0], &[range]), "{header}");
            assert_eq!(own.hunks[0].header(), header);
            let lines = &own.hunks[0].lines;
            let (first, last) = (range.start, range.end);
            let own = |line: u32| {
                let own = |own: &&diff::Line| own.number(range.anchor_side()) == Some(line);
                lines.iter().find(own).is_some()
            };
            assert!(own(first) && own(last), "{header}");
        }
        assert!(!cut(&mut own.hunks[0], &[of(99, 99, Side::New)]));
    }

    #[test]
    fn a_comment_is_found_in_the_other_list() {
        let edits = [
            edited("/w/a.rs", &["one"], &["one", "two"]),
            change("/w/b.rs", Edit::Added("b\n".into())),
            edited("/w/a.rs", &["one", "two"], &["one", "two", "three"]),
        ];
        let whole = [
            edited("/w/a.rs", &["one"], &["one", "two", "three"]),
            change("/w/made.txt", Edit::Added("by a command\n".into())),
        ];
        let mut view = View::default();
        view.gets(Scope::Began, &whole);
        view.comment("a.rs", Side::New, (3, 3));
        view.comment("made.txt", Side::New, (1, 1));
        view.gets(Scope::Edits, &edits);
        assert_eq!(
            view.names(),
            ["a.rs", "made.txt · earlier", "b.rs", "a.rs · change 2"]
        );
        assert_eq!(
            view.commented(),
            [("a.rs · change 2", 3, 3), ("made.txt · earlier", 1, 1)]
        );
        view.gets(Scope::Began, &whole);
        assert_eq!(view.names(), ["a.rs", "made.txt"]);
        assert_eq!(view.commented(), [("a.rs", 3, 3), ("made.txt", 1, 1)]);
    }

    #[test]
    fn two_files_whose_names_look_the_same_are_two() {
        let own = |path: &str| change(path, Edit::Added(format!("{path}\n")));
        let mut view = View::default();
        let all = [own("/w/a b"), own("/w/a\nb"), own("/w/c")];
        view.gets(Scope::Began, &all);
        assert_eq!(view.names(), ["a b", "a b · change 2", "c"]);
        view.gets(Scope::Began, &all[1..]);
        assert_eq!(view.names(), ["a b", "c"]);
    }

    fn shown(changes: &[Change]) -> DiffState {
        let mut view = View::default();
        view.gets(Scope::Began, changes);
        DiffState::new(view.files)
    }

    #[test]
    fn a_row_is_known_by_the_key_that_the_view_gives_it() {
        let own = [
            change("/w/a", Edit::Added("1\n2\n".into())),
            edited("/w/b", &["same", "old"], &["same", "new"]),
        ];
        let mut state = shown(&own);
        for mode in [diff::DiffMode::Unified, diff::DiffMode::Split] {
            state.set_mode(mode);
            let mut lines = 0;
            for file in 0..2 {
                for (side, line) in [(Side::Old, 1), (Side::Old, 2), (Side::New, 2)] {
                    let spot = Spot {
                        file,
                        line: Some(LineRef::new(side, line)),
                        under: 7.0,
                    };
                    let Some(key) = spot.key(&mut state) else {
                        continue;
                    };
                    let again = Spot::of(&key, 7.0).expect("a line");
                    assert_eq!(again.key(&mut state), Some(key));
                    lines += 1;
                }
            }
            assert!(lines >= 4, "{lines}");
            assert_eq!(state.cursor(), None);
        }
        let head = Spot::of("df1", -3.0).unwrap();
        assert_eq!((head.file, head.line, head.under), (1, None, -3.0));
        assert_eq!(head.key(&mut state).as_deref(), Some("df1"));
        for none in [
            "df2.g0", "df0.note", "df0.n1#1", "df0.n", "dfx", "rows", "df",
        ] {
            assert_eq!(Spot::of(none, 0.0), None, "{none}");
        }
        let gone = Spot {
            file: 9,
            line: None,
            under: 0.0,
        };
        assert_eq!(gone.key(&mut state), None);
    }

    #[test]
    fn files_are_folded_together_as_one_by_one() {
        let own: Vec<Change> = (0..9)
            .map(|at| change(&format!("/w/{at}"), Edit::Added("1\n2\n".into())))
            .collect();
        for files in [&[][..], &[4], &[1, 2], &[0, 3, 5, 8]] {
            let mut state = shown(&own);
            fold(&mut state, files);
            let folded: Vec<usize> = (0..9).filter(|at| state.collapsed(*at)).collect();
            assert_eq!(folded, files);
            assert_eq!(state.row_count(), 9 * 3 - 2 * files.len());
            assert_eq!(state.only(), None);
            let first = first(&state, 0).map(|own| own.file);
            assert_eq!(first, Some(usize::from(files.contains(&0))));
        }
        let state = DiffState::default();
        assert_eq!(first(&state, 0), None);
        let _ = Rc::new(state);
    }
}
