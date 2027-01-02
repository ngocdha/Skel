//! Unit tests for per-turn file edit undo and conflict detection (`worktree/undo.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;
use std::sync::Arc;

use super::super::tests::Repository;
use super::*;

/// A diff as Core makes it for a patch.
fn diff(before: &str, after: &str, context: usize) -> String {
    let diff = similar::TextDiff::from_lines(before, after);
    diff.unified_diff().context_radius(context).to_string()
}

#[test]
fn a_diff_goes_back_to_what_was_there() {
    let texts = [
        "",
        "a",
        "a\n",
        "a\nb\nc\nd\ne\nf\ng\nh\n",
        "a\nB\nc\nd\ne\nf\nG\nh\n",
        "x\na\nb\nc\nd\ne\nf\ng\nh",
        "a\n\n\nb\r\n-c\n+d\n@@ -1 +1 @@\n\\ e\n",
        "\n",
        "a\nh\n",
    ];
    for before in texts {
        for after in texts {
            for context in [0, 1, 3] {
                let diff = diff(before, after, context);
                let own = (before != after).then(|| before.to_string());
                assert_eq!(back(after, &diff), own, "{before:?} to {after:?}: {diff}");
            }
        }
    }
}

#[test]
fn a_file_that_went_on_since_does_not() {
    let (before, after) = ("a\nb\nc\nd\n", "a\nX\nc\nd\n");
    let own = diff(before, after, 1);
    for now in [
        "",
        "a\nY\nc\nd\n",
        "0\na\nX\nc\nd\n",
        "a\nX\n",
        "a\nX\nC\nd\n",
    ] {
        assert_eq!(back(now, &own), None, "{now:?}");
    }
    // Elsewhere it may be another one by now.
    assert_eq!(
        back("a\nX\nc\nD\ne\n", &own).as_deref(),
        Some("a\nb\nc\nD\ne\n")
    );
    for nonsense in [
        "",
        "@@",
        "@@ -1 +1 @@\n",
        "@@ -1 +0 @@\n-a\n+b\n",
        "@@ -1 +1 @@\n-a\n?b\n",
        "@@ -9,1 +9,1 @@\n-a\n+b\n",
        "@@ -1 +18446744073709551615,2 @@\n-a\n+b\n",
    ] {
        assert_eq!(back("b\n", nonsense), None, "{nonsense:?}");
    }
}

struct Session {
    own: Repository,
    folder: PathBuf,
}

impl Session {
    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    fn has(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.path(name)).ok()
    }

    fn change(&self, name: &str, edit: Edit) -> Change {
        Change {
            path: self.path(name),
            moved_to: None,
            edit,
        }
    }

    /// The file has another text from here on.
    fn edits(&self, name: &str, after: &str) -> Change {
        let before = self.has(name).unwrap();
        std::fs::write(self.path(name), after).unwrap();
        self.change(name, Edit::Changed(diff(&before, after, 1)))
    }

    fn adds(&self, name: &str, text: &str) -> Change {
        std::fs::write(self.path(name), text).unwrap();
        self.change(name, Edit::Added(text.into()))
    }

    fn undo(&self, changes: &[Change]) -> Option<String> {
        let work = Work {
            home: self.own.home(),
            folder: self.folder.clone(),
            base: super::super::review::head(&self.folder).unwrap(),
            stop: Arc::default(),
        };
        let why = work.undo(changes);
        for folder in [&self.folder, &self.own.work()] {
            let left = std::fs::read_dir(folder).unwrap().flatten();
            let mut left = left.map(|own| own.file_name().to_string_lossy().into_owned());
            assert!(
                !left.any(|own| own.starts_with(".skel-")),
                "nothing is left"
            );
        }
        why
    }
}

/// One in the person's own checkout, and one in a worktree.
fn sessions() -> [Session; 2] {
    let own = Repository::new();
    let folder = own.work();
    let apart = Repository::new();
    let worktree = apart.open("skel/fix").unwrap();
    [(own, folder), (apart, worktree)].map(|(own, folder)| Session { own, folder })
}

#[test]
fn a_file_is_as_it_was_before_the_turn() {
    for own in sessions() {
        let run = std::fs::Permissions::from_mode(0o750);
        std::fs::set_permissions(own.path("a.txt"), run).unwrap();
        let first = own.edits("a.txt", "one\ntwo\n");
        let changes = [first, own.edits("a.txt", "zero\none\ntwo\n")];
        assert_eq!(own.undo(&changes), None);
        assert_eq!(own.has("a.txt").as_deref(), Some("one\n"));
        let mode = own.path("a.txt").metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        // It cannot be undone twice.
        let why = own.undo(&changes).unwrap();
        assert_eq!(why, "Nothing was undone: a.txt has changed since");

        // One that is new goes, whatever was done to it after.
        let changes = [own.adds("new.txt", "a\n"), own.edits("new.txt", "b\n")];
        assert_eq!(own.undo(&changes), None);
        assert_eq!(own.has("new.txt"), None);

        // One that went comes back.
        std::fs::remove_file(own.path("sub/b.txt")).unwrap();
        let gone = own.change("sub/b.txt", Edit::Removed("two\n".into()));
        assert_eq!(own.undo(&[gone]), None);
        assert_eq!(own.has("sub/b.txt").as_deref(), Some("two\n"));

        // So does the old name of one that was moved.
        let mut moved = own.edits("a.txt", "uno\n");
        std::fs::rename(own.path("a.txt"), own.path("c.txt")).unwrap();
        moved.moved_to = Some(own.path("c.txt"));
        assert_eq!(own.undo(&[moved]), None);
        assert_eq!(own.has("a.txt").as_deref(), Some("one\n"));
        assert_eq!(own.has("c.txt"), None);
    }
}

#[test]
fn what_is_not_the_turns_own_stays() {
    for own in sessions() {
        let edit = own.edits("a.txt", "uno\n");
        std::fs::write(own.path("a.txt"), "mine\n").unwrap();
        assert_eq!(
            own.undo(std::slice::from_ref(&edit)).unwrap(),
            "Nothing was undone: a.txt has changed since"
        );
        assert_eq!(own.has("a.txt").as_deref(), Some("mine\n"));

        // All of it goes back or none.
        std::fs::write(own.path("a.txt"), "uno\n").unwrap();
        let other = own.adds("new.txt", "a\n");
        std::fs::write(own.path("new.txt"), "b\n").unwrap();
        assert_eq!(
            own.undo(&[other, edit]).unwrap(),
            "Nothing was undone: new.txt has changed since"
        );
        assert_eq!(own.has("a.txt").as_deref(), Some("uno\n"));

        // A patch that adds a file wrote over this one, and nobody knows what it had.
        let over = own.adds("sub/b.txt", "over\n");
        let why = own.undo(&[over]).unwrap();
        assert!(why.contains("sub/b.txt is in a commit"), "{why}");
        assert_eq!(own.has("sub/b.txt").as_deref(), Some("over\n"));

        // Neither a link nor a name leads out of the folder.
        let outside = own.own.path().join("outside.txt");
        std::fs::write(&outside, "uno\n").unwrap();
        std::fs::remove_file(own.path("a.txt")).unwrap();
        symlink(&outside, own.path("a.txt")).unwrap();
        let edit = Edit::Changed(diff("one\n", "uno\n", 1));
        assert!(own.undo(&[own.change("a.txt", edit.clone())]).is_some());
        for path in [outside.clone(), own.path("../outside.txt")] {
            let change = Change {
                path,
                moved_to: None,
                edit: edit.clone(),
            };
            assert!(own.undo(&[change]).is_some());
        }
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "uno\n");
        let git = own.change(".git/config", Edit::Removed("x".into()));
        assert!(own.undo(&[git]).is_some());
    }
}
