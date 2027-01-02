//! Unit tests for applying worktree changes back to the main checkout (`worktree/back.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::sync::Arc;

use skel_events::Edit;

use super::super::tests::Repository;
use super::*;

fn work(own: &Repository) -> Work {
    let folder = own.work();
    let git = super::super::at(&folder);
    let base = String::from_utf8(git.say(&["rev-parse", "HEAD"]).unwrap()).unwrap();
    Work {
        home: own.home(),
        folder: own.work(),
        base: base.trim().into(),
        stop: Arc::default(),
    }
}

fn change(own: &Repository, name: &str, edit: Edit) -> Change {
    Change {
        path: own.work().join(name),
        moved_to: None,
        edit,
    }
}

#[test]
fn what_can_go_back_does_and_the_rest_is_named_first() {
    let own = Repository::new();
    let write = |name: &str, text: &str| std::fs::write(own.work().join(name), text).unwrap();
    let read = |name: &str| std::fs::read_to_string(own.work().join(name)).ok();
    write("a.txt", "three\n");
    write("new.txt", "new\n");
    write("sub/b.txt", "the person's\n");
    write("other.txt", "of a command\n");
    let edit = |diff: &str| Edit::Changed(diff.into());
    let mut done = Done {
        turn: "t".into(),
        at: Some(1),
        changes: vec![
            change(&own, "a.txt", edit("@@ -1 +1 @@\n-one\n+two\n")),
            change(&own, "new.txt", Edit::Added("new\n".into())),
            change(&own, "sub/b.txt", edit("@@ -1 +1 @@\n-two\n+2\n")),
            change(&own, "a.txt", edit("@@ -1 +1 @@\n-two\n+three\n")),
        ],
        commands: vec!["touch other.txt".into()],
    };
    let work = work(&own);
    let back = work.back(&done);
    assert_eq!(back.fault, None);
    let files: Vec<&str> = back.files.iter().map(|own| own.to_str().unwrap()).collect();
    assert_eq!((files.len(), files.contains(&"a.txt")), (2, true));
    assert_eq!(back.stays.len(), 2, "{:?}", back.stays);
    assert_eq!(back.stays[0], "sub/b.txt has changed since");
    assert!(back.stays[1].starts_with("other.txt has changed since"));

    // A yes to other files is none.
    let why = work.restore(&done, "other").unwrap();
    assert!(why.contains("since you looked"), "{why}");
    write("a.txt", "four\n");
    assert!(work.restore(&done, &back.digest).is_some());
    assert_eq!(read("new.txt").as_deref(), Some("new\n"));
    write("a.txt", "three\n");
    assert_eq!(work.restore(&done, &back.digest), None);
    assert_eq!(read("a.txt").as_deref(), Some("one\n"));
    assert_eq!(read("new.txt"), None);
    assert_eq!(read("sub/b.txt").as_deref(), Some("the person's\n"));
    assert_eq!(read("other.txt").as_deref(), Some("of a command\n"));

    // Nothing was done since.
    done.changes.clear();
    done.commands.clear();
    done.at = Some(u32::MAX.into());
    let back = work.back(&done);
    assert!(back.files.is_empty() && back.stays.is_empty(), "{back:?}");
}
