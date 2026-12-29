//! The changes of a session as the code view takes them.

use std::collections::HashMap;
use std::path::Path;

use rune_kit::diff::DiffLine;
use rune_kit::diff::DiffState;
use rune_kit::diff::FileDiff;
use rune_kit::diff::FileStatus;
use rune_kit::diff::LineRef;
use rune_kit::diff::Side;
use skel_events::Change;
use skel_events::Edit;
use skel_events::printable;

/// What stands between a file's name and which of its changes this is.
const AGAIN: &str = " · change ";

/// The changes of one session as files. Changes are only ever added to a session, so each is read
/// once: with hundreds of them, to read all again for one more takes longer than a frame.
#[derive(Default)]
pub struct Files {
    files: Vec<FileDiff>,
    /// How often each file was changed.
    times: HashMap<String, usize>,
}

impl Files {
    /// Every one of `changes`, in the order they were made, each named from the session's folder. A
    /// file that was changed again has a name of its own for that change, so that a comment is about
    /// one of them.
    pub fn of(&mut self, changes: &[Change], cwd: &Path) -> Vec<FileDiff> {
        for change in changes.iter().skip(self.files.len()) {
            let mut own = file(change, cwd);
            let time = self.times.entry(own.path().to_owned()).or_insert(0);
            *time += 1;
            if *time > 1 {
                let name = format!("{}{AGAIN}{time}", own.path());
                match &mut own.new_path {
                    Some(path) => *path = name,
                    None => own.old_path = Some(name),
                }
            }
            self.files.push(own);
        }
        self.files.clone()
    }
}

/// The path in the name of a change.
pub fn path(name: &str) -> &str {
    match name.rsplit_once(AGAIN) {
        Some((path, time)) if time.parse::<usize>().is_ok() => path,
        _ => name,
    }
}

/// Marks a line for the keys, unless one is marked: the one that had them `last`, or else the first.
/// Whether there is any.
pub fn mark(shown: &mut DiffState, last: Option<DiffLine>) -> bool {
    if shown.cursor().is_none() {
        shown.set_cursor(last);
    }
    if shown.cursor().is_none() {
        let rows = (0..shown.row_count()).filter_map(|at| shown.row_meta(at));
        let mut lines = rows.filter_map(|row| {
            let at = match (row.new_line, row.old_line) {
                (Some(line), _) => LineRef::new(Side::New, line),
                (None, Some(line)) => LineRef::new(Side::Old, line),
                (None, None) => return None,
            };
            Some(DiffLine { file: row.file, at })
        });
        let first = lines.next();
        drop(lines);
        shown.set_cursor(first);
    }
    shown.cursor().is_some()
}

pub fn file(change: &Change, cwd: &Path) -> FileDiff {
    let name = |path: &Path| {
        let near = path.strip_prefix(cwd).unwrap_or(path);
        skel_events::one_row(&near.to_string_lossy())
    };
    let old = name(&change.path);
    let new = change.moved_to.as_deref().map_or_else(|| old.clone(), name);
    match &change.edit {
        Edit::Added(text) => FileDiff::between(None, Some(new), "", &printable(text)),
        Edit::Removed(text) => FileDiff::between(Some(old), None, &printable(text), ""),
        Edit::Changed(diff) => {
            // Its hunks alone: the names are said above them, and a file can have any name.
            let hunks = diff.find("@@").map_or("", |at| &diff[at..]);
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

    #[test]
    fn a_change_keeps_its_lines_and_its_name() {
        let diff = "@@ -1,2 +1,2 @@\n x\n-a\n+b\n";
        let changes = [
            change("/w/new.rs", Edit::Added("1\n2\n".into())),
            change("/w/old.rs", Edit::Removed("1\n".into())),
            change("/w/src/a.rs", Edit::Changed(diff.into())),
            change(
                "/other/b.rs",
                Edit::Changed(format!("--- a/x\n+++ b/x\n{diff}")),
            ),
        ];
        let files = Files::default().of(&changes, Path::new("/w"));
        let counts: Vec<_> = files.iter().map(counts).collect();
        assert_eq!(counts, [(2, 0), (0, 1), (1, 1), (1, 1)]);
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
        let files = Files::default().of(&[added, again, removed], Path::new("/w"));
        let names: Vec<_> = files.iter().map(FileDiff::path).collect();
        assert_eq!(names, ["a.rs", "a.rs · change 2", "a.rs · change 3"]);
        assert!(names.iter().all(|own| path(own) == "a.rs"));
        assert_eq!(files[1].status, FileStatus::Modified);
        assert_eq!(path("a · change x"), "a · change x");
    }

    #[test]
    fn a_change_is_read_once() {
        let first = change("/w/a.rs", Edit::Added("1\n".into()));
        let again = change("/w/a.rs", Edit::Changed("@@ -1 +1 @@\n-1\n+2\n".into()));
        let mut files = Files::default();
        files.of(std::slice::from_ref(&first), Path::new("/w"));
        // Were the first one read again, it would have another name now.
        let other = change("/w/other.rs", Edit::Added("1\n".into()));
        let own = files.of(&[other, again], Path::new("/w"));
        let names: Vec<_> = own.iter().map(FileDiff::path).collect();
        assert_eq!(names, ["a.rs", "a.rs · change 2"]);
    }

    #[test]
    fn a_move_without_lines_is_still_listed() {
        let moved = Change {
            moved_to: Some("/w/b\u{202e}.rs".into()),
            ..change("/w/a.rs", Edit::Changed(String::new()))
        };
        let own = file(&moved, Path::new("/w"));
        assert_eq!(own.status, FileStatus::Renamed);
        assert_eq!(own.old_path.as_deref(), Some("a.rs"));
        assert_eq!(own.new_path.as_deref(), Some("b\\u{202e}.rs"));
        assert_eq!(counts(&own), (0, 0));
    }
}
