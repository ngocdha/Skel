//! Unit tests for reconstructing recorded patch diffs during session export (`export/recorded.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::process::Command;

use super::*;

/// The files before, what a session did to them in order, and the files after it.
struct Case {
    before: &'static [(&'static str, &'static str)],
    changes: Vec<(&'static str, FileChange)>,
    after: &'static [(&'static str, &'static str)],
}

fn made(text: &str) -> FileChange {
    FileChange::Add {
        content: text.into(),
    }
}

fn deleted(text: &str) -> FileChange {
    FileChange::Delete {
        content: text.into(),
    }
}

fn updated(diff: &str) -> FileChange {
    FileChange::Update {
        unified_diff: diff.into(),
        move_path: None,
    }
}

fn moved(to: &str, diff: &str) -> FileChange {
    FileChange::Update {
        unified_diff: diff.into(),
        move_path: Some(Path::new("/w").join(to)),
    }
}

fn follow(changes: Vec<(&str, FileChange)>) -> Recorded {
    let mut files = Files::default();
    for (path, change) in changes {
        files.change(Path::new("/w").join(path), change);
    }
    files.finish(Path::new("/w"))
}

fn git(folder: &Path, args: &[&str]) -> bool {
    let git = Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .status();
    git.unwrap().success()
}

const NINE: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
const FIVE: &str = "@@ -4,3 +4,3 @@\n 4\n-5\n+five\n 6\n";
const LAST: &str = "@@ -8,2 +8,3 @@\n 8\n-9\n+nine\n+ten\n";

#[test]
fn git_makes_of_the_patches_what_the_session_did() {
    let cases = [
        // Git itself would lose the first change here if the two came one after the other.
        Case {
            before: &[("a", NINE)],
            changes: vec![("a", updated(FIVE)), ("a", moved("b", LAST))],
            after: &[("b", "1\n2\n3\n4\nfive\n6\n7\n8\nnine\nten\n")],
        },
        // And here it would leave the file.
        Case {
            before: &[("a", NINE)],
            changes: vec![
                ("a", updated(FIVE)),
                ("a", updated(LAST)),
                ("a", deleted("1\n2\n3\n4\nfive\n6\n7\n8\nnine\nten\n")),
            ],
            after: &[],
        },
        Case {
            before: &[("a", NINE)],
            changes: vec![
                ("a", moved("b", "")),
                ("b", moved("c", FIVE)),
                ("a", made("x\n")),
            ],
            after: &[("a", "x\n"), ("c", "1\n2\n3\n4\nfive\n6\n7\n8\n9\n")],
        },
        Case {
            before: &[("a", "a\n"), ("b", "b\n")],
            changes: vec![
                ("a", moved("t", "")),
                ("b", moved("a", "@@ -1 +1 @@\n-b\n+was b\n")),
                ("t", moved("b", "")),
            ],
            after: &[("a", "was b\n"), ("b", "a\n")],
        },
        // Made, changed, written anew, changed again and moved.
        Case {
            before: &[],
            changes: vec![
                ("n/new", made("1\n2\n")),
                ("n/new", updated("@@ -1,2 +1,3 @@\n 1\n+1.5\n 2\n")),
                ("n/new", made("one\ntwo")),
                (
                    "n/new",
                    moved(
                        "n/x y\té\"",
                        "@@ -1,2 +1,2 @@\n one\n-two\n\\ No newline at end of file\n+zwei\n",
                    ),
                ),
                ("gone", made("x")),
                ("gone", deleted("x")),
                ("empty", made("")),
            ],
            after: &[("empty", ""), ("n/x y\té\"", "one\nzwei\n")],
        },
        // Deleted and made again, and a last line without an end.
        Case {
            before: &[("a", NINE), ("b", "x\r\ny")],
            changes: vec![
                ("a", updated("@@ -0,0 +1 @@\n+0\n")),
                ("a", deleted("0\n1\n2\n3\n4\n5\n6\n7\n8\n9\n")),
                ("a", made("anew")),
                (
                    "b",
                    updated("@@ -1,2 +1,2 @@\n x\r\n-y\n\\ No newline at end of file\n+z\r\n"),
                ),
            ],
            after: &[("a", "anew"), ("b", "x\r\nz\r\n")],
        },
    ];
    for (at, case) in cases.into_iter().enumerate() {
        let folder = tempfile::tempdir().unwrap();
        let work = folder.path().join("work");
        std::fs::create_dir(&work).unwrap();
        assert!(git(&work, &["init", "-q"]));
        for (name, text) in case.before {
            std::fs::write(work.join(name), text).unwrap();
        }
        let Recorded { patches, notes } = follow(case.changes);
        assert_eq!(notes, [""; 0], "{at}");
        let file = folder.path().join("patch");
        std::fs::write(&file, format!("# A line for the person\n\n{patches}")).unwrap();
        let file = file.to_str().unwrap();
        assert!(git(&work, &["apply", "--check", file]), "{at}: {patches}");
        assert!(git(&work, &["apply", file]), "{at}: {patches}");
        let mut there = vec![];
        for folder in [work.clone(), work.join("n")] {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.path().is_file() {
                    let name = entry.path().strip_prefix(&work).unwrap().to_path_buf();
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    there.push((name.to_str().unwrap().to_string(), text));
                }
            }
        }
        there.sort();
        let after = case.after.iter();
        let after: Vec<_> = after
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect();
        assert_eq!(there, after, "{at}: {patches}");
    }
}

#[test]
fn what_the_record_does_not_say_is_left_out_and_said() {
    let says = |changes, why: &str| {
        let Recorded { patches, notes } = follow(changes);
        assert_eq!(patches, "", "{why}");
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains(why), "{notes:?}");
    };
    // What comes after it for the same file, under its new name too, is out as well.
    says(
        vec![
            ("a", updated(FIVE)),
            ("a", made("anew\n")),
            ("a", moved("b", "")),
            ("b", updated(LAST)),
        ],
        "does not have its earlier text",
    );
    says(
        vec![("a", made("1\n")), ("a", updated("@@ -1 +1 @@\n-2\n+3\n"))],
        "something else changed it",
    );
    says(
        vec![("a", moved("b", "")), ("c", moved("b", ""))],
        "replaced another file",
    );
    says(
        vec![("a", updated("@@ -1 +1 @@\n-1\r+2\r"))],
        "Git does not support",
    );
    says(vec![("../a", made("x"))], "outside /w");

    let Recorded { patches, notes } = follow(vec![
        ("a", deleted("x\n")),
        ("a", updated("@@ -1 +1 @@\n-x\n+y\n")),
        ("b", made("b\n")),
    ]);
    assert!(
        notes[0].contains("something else recreated it"),
        "{notes:?}"
    );
    assert!(patches.contains("b/b\n@@ -0,0 +1,1 @@\n+b\n"), "{patches}");
}
