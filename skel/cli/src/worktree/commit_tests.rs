//! Unit tests for selective file commits, staleness checks, and hook-free commits from worktrees (`worktree/commit.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;

use skel_events::window::Compared;

use super::super::tests::Repository;
use super::*;

struct Session {
    own: Repository,
    folder: PathBuf,
}

impl Session {
    fn new() -> Self {
        let own = Repository::new();
        own.git(&["config", "user.name", "Ada"]);
        own.git(&["config", "user.email", "ada@localhost"]);
        let folder = own.work();
        Self { own, folder }
    }

    fn work(&self) -> Work {
        Work {
            home: self.own.home(),
            folder: self.folder.clone(),
            base: self.says(&["rev-list", "--max-parents=0", "HEAD"]),
            stop: Arc::default(),
        }
    }

    fn says(&self, args: &[&str]) -> String {
        text(super::super::at(&self.folder).say(args).unwrap())
    }

    fn write(&self, name: &str, text: &str) {
        let file = self.folder.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn seen(&self) -> Uncommitted {
        let own: Compared = self.work().compared();
        assert_eq!(own.fault, None);
        *own.uncommitted.unwrap()
    }

    /// A yes to those files of `seen` that have these names.
    fn wants(&self, seen: &Uncommitted, names: &[&str]) -> Commit {
        let files = seen.files.iter().cloned();
        let files: Vec<Loose> = files
            .filter(|own| names.iter().any(|name| own.path == self.folder.join(name)))
            .collect();
        assert_eq!(files.len(), names.len());
        Commit {
            branch: seen.branch.clone(),
            head: seen.head.clone(),
            fresh: None,
            message: "Say it\n\n# not a comment".into(),
            files,
        }
    }

    fn refused(&self, wanted: &Commit, why: &str) {
        let before = (self.says(&["rev-parse", "HEAD"]), self.status());
        let Committed::Refused { why: said } = self.work().commit(wanted) else {
            panic!("it was done: {why}");
        };
        assert!(said.contains(why), "{said}");
        assert_eq!((self.says(&["rev-parse", "HEAD"]), self.status()), before);
    }

    fn status(&self) -> String {
        self.says(&["status", "--porcelain", "--untracked-files=all"])
    }
}

#[test]
fn only_the_chosen_files_are_committed_as_they_were_shown() {
    let own = Session::new();
    own.write("a.txt", "uno\n");
    own.write("new/c.txt", "three\n");
    own.write("left.txt", "mine\n");
    std::fs::remove_file(own.folder.join("sub/b.txt")).unwrap();
    // What the person staged themselves stays staged.
    own.own.git(&["add", "left.txt"]);
    let seen = own.seen();
    assert_eq!(seen.branch.as_deref(), Some("main"));
    assert_eq!(seen.author.as_deref(), Some("Ada <ada@localhost>"));
    assert_eq!((seen.files.len(), &seen.blocked), (4, &None));
    assert!(seen.notes.is_empty(), "{:?}", seen.notes);
    let wanted = own.wants(&seen, &["a.txt", "new/c.txt", "sub/b.txt"]);
    let done = own.work().commit(&wanted);
    let Committed::Done {
        branch,
        files: 3,
        note: None,
        push,
        ..
    } = done
    else {
        panic!("{done:?}");
    };
    assert_eq!(branch, "main");
    assert!(push.ends_with("push -u origin main"), "{push}");
    assert_eq!(own.status(), "A  left.txt");
    assert_eq!(own.says(&["show", "HEAD:a.txt"]), "uno");
    assert_eq!(own.says(&["show", "HEAD:new/c.txt"]), "three");
    let said = own.says(&["log", "-1", "--format=%an %B%P"]);
    assert_eq!(
        said,
        format!("Ada Say it\n\n# not a comment\n{}", seen.head)
    );
    own.says(&["fsck", "--strict"]);
    // The same yes counts once.
    own.refused(&wanted, "has moved since");
}

#[test]
fn a_file_that_changed_since_is_not_committed() {
    let own = Session::new();
    own.write("a.txt", "uno\n");
    let seen = own.seen();
    let wanted = own.wants(&seen, &["a.txt"]);
    own.write("a.txt", "due\n");
    own.refused(&wanted, "a.txt has changed since");
    own.write("a.txt", "uno\n");
    let file = own.folder.join("a.txt");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    own.refused(&wanted, "a.txt has changed since");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    for (message, files) in [(" \n", wanted.files.clone()), ("x", vec![])] {
        let wanted = Commit {
            message: message.into(),
            files,
            ..wanted.clone()
        };
        assert!(matches!(
            own.work().commit(&wanted),
            Committed::Refused { .. }
        ));
    }
    assert!(matches!(
        own.work().commit(&wanted),
        Committed::Done { files: 1, .. }
    ));
}

#[test]
fn a_new_branch_gets_the_commit_and_the_checkout() {
    let own = Session::new();
    own.write("a.txt", "uno\n");
    let seen = own.seen();
    let on = |fresh: &str| Commit {
        fresh: Some(fresh.into()),
        ..own.wants(&seen, &["a.txt"])
    };
    for (name, why) in [
        ("main", "already"),
        ("a b", "cannot name"),
        ("-x", "cannot name"),
        ("@", "cannot name"),
        ("refs/heads/x", "cannot name"),
    ] {
        own.refused(&on(name), why);
    }
    let done = own.work().commit(&on("fix/it"));
    assert!(matches!(done, Committed::Done { ref branch, .. } if branch == "fix/it"));
    assert_eq!(own.says(&["symbolic-ref", "HEAD"]), "refs/heads/fix/it");
    assert_eq!(own.says(&["rev-parse", "main"]), seen.head);
    assert_eq!(own.status(), "");
}

#[test]
fn a_commit_runs_no_program_and_says_so() {
    let own = Session::new();
    let (hook, ran) = own.own.marks("hook");
    let hooks = own.folder.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for name in ["pre-commit", "post-commit", "reference-transaction"] {
        let file = hooks.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{hook}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let (signer, signed) = own.own.marks("signed");
    own.own.git(&["config", "commit.gpgSign", "true"]);
    own.own.git(&["config", "gpg.program", &signer]);
    own.write("a.txt", "uno\n");
    let seen = own.seen();
    assert!(
        seen.notes[0].starts_with("These hooks do not run: pre-commit, post-commit."),
        "{:?}",
        seen.notes
    );
    assert!(seen.notes[1].contains("not signed"), "{:?}", seen.notes);
    let done = own.work().commit(&own.wants(&seen, &["a.txt"]));
    assert!(matches!(done, Committed::Done { .. }), "{done:?}");
    assert!(!ran.exists() && !signed.exists());

    // A filter is a program too, and it would decide what is committed.
    let (filter, filtered) = own.own.marks("filtered");
    own.own
        .git(&["config", "filter.own.clean", &format!("{filter}; cat")]);
    own.write("a.txt", "due\n");
    assert!(own.work().compared().fault.is_some());
    assert!(!filtered.exists());
}

#[test]
fn nothing_is_committed_in_the_middle_of_a_merge_or_by_nobody() {
    let own = Session::new();
    own.write("a.txt", "uno\n");
    let wanted = own.wants(&own.seen(), &["a.txt"]);
    std::fs::write(own.folder.join(".git/MERGE_HEAD"), &wanted.head).unwrap();
    assert!(
        own.seen()
            .blocked
            .unwrap()
            .contains("in the middle of a merge")
    );
    own.refused(&wanted, "in the middle of a merge");
    std::fs::remove_file(own.folder.join(".git/MERGE_HEAD")).unwrap();
    own.own.git(&["config", "--unset", "user.email"]);
    assert_eq!(own.seen().author, None);
    own.refused(&wanted, "who you are");
    own.own.git(&["config", "user.email", "ada@localhost"]);
    own.own.git(&["checkout", "-q", "--detach"]);
    let wanted = own.wants(&own.seen(), &["a.txt"]);
    own.refused(&wanted, "not on a branch");
}

#[test]
fn going_to_a_branch_keeps_what_is_not_committed() {
    let own = Session::new();
    own.own.git(&["checkout", "-q", "-b", "other"]);
    own.write("a.txt", "other\n");
    own.write("sub/more.txt", "more\n");
    std::fs::remove_file(own.folder.join("sub/b.txt")).unwrap();
    own.own.git(&["add", "."]);
    own.own.git(&["commit", "-qm", "other"]);
    own.own.git(&["checkout", "-q", "main"]);
    own.write("mine.txt", "mine\n");
    let seen = own.seen();
    assert_eq!(seen.branches, ["other"]);
    let go = |branch: &str| own.work().switch(&seen.head, branch);
    let no = |branch: &str, why: &str| {
        let Committed::Refused { why: said } = go(branch) else {
            panic!("it went to {branch}");
        };
        assert!(said.contains(why), "{said}");
        assert_eq!(own.says(&["symbolic-ref", "--short", "HEAD"]), "main");
    };
    no("nowhere", "find the branch nowhere");
    // The branch has another one of this.
    own.write("a.txt", "mine\n");
    no("other", "not committed: a.txt");
    own.write("a.txt", "one\n");
    // Git ignores it, so it is on no list.
    std::fs::write(own.folder.join(".git/info/exclude"), "more.txt\n").unwrap();
    own.write("sub/more.txt", "kept\n");
    no("other", "in the way: sub/more.txt");
    std::fs::remove_file(own.folder.join("sub/more.txt")).unwrap();
    let done = go("other");
    assert!(
        matches!(
            done,
            Committed::Switched {
                files: 3,
                note: None,
                ..
            }
        ),
        "{done:?}"
    );
    assert_eq!(own.says(&["symbolic-ref", "--short", "HEAD"]), "other");
    assert_eq!(own.status(), "?? mine.txt");
    let text = std::fs::read_to_string(own.folder.join("a.txt")).unwrap();
    assert_eq!(text, "other\n");
    assert!(!own.folder.join("sub/b.txt").exists());
    // One that another worktree has stays there.
    own.own.open("apart").unwrap();
    let Committed::Refused { why } = own.work().switch(&own.seen().head, "apart") else {
        panic!("two worktrees have one branch");
    };
    assert!(why.contains("checked out in"), "{why}");
}

#[test]
fn a_worktree_commits_to_its_own_branch() {
    let mut own = Session::new();
    own.folder = own.own.open("skel/fix").unwrap();
    own.write("a.txt", "uno\n");
    let seen = own.seen();
    assert_eq!(seen.branch.as_deref(), Some("skel/fix"));
    let done = own.work().commit(&own.wants(&seen, &["a.txt"]));
    assert!(matches!(done, Committed::Done { .. }), "{done:?}");
    assert_eq!(own.status(), "");
    assert_eq!(own.says(&["rev-parse", "main"]), seen.head);
}
