//! The changes of a session as the code view takes them.

use std::path::Path;

use rune_kit::diff::FileDiff;
use rune_kit::diff::FileStatus;
use skel_events::Change;
use skel_events::Edit;
use skel_events::printable;

/// Every change, in the order they were made, each named from the session's folder.
pub fn files(changes: &[Change], cwd: &Path) -> Vec<FileDiff> {
    changes.iter().map(|change| file(change, cwd)).collect()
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
        let files = files(&changes, Path::new("/w"));
        let counts: Vec<_> = files.iter().map(counts).collect();
        assert_eq!(counts, [(2, 0), (0, 1), (1, 1), (1, 1)]);
        assert_eq!(files[0].new_path.as_deref(), Some("new.rs"));
        assert_eq!(files[1].old_path.as_deref(), Some("old.rs"));
        assert_eq!(files[2].new_path.as_deref(), Some("src/a.rs"));
        assert_eq!(files[3].new_path.as_deref(), Some("/other/b.rs"));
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
