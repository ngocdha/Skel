//! Unit tests for `skel sessions export` CLI parsing, diff reconstruction, and JSONL trace output (`export.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::process::Command;

use clap::Parser;

use super::*;
use crate::Args;
use crate::sessions;
use crate::worktree::tests::Repository;

#[test]
fn the_commands_parse_and_the_bare_list_is_as_it_was() {
    let parse = |words: &[&str]| {
        let args = Args::try_parse_from([&["skel"], words].concat());
        args.map(|args| match args.command {
            Some(crate::Command::Sessions { which, command }) => (which, command),
            _ => panic!("{words:?}"),
        })
    };
    for rest in [
        &[][..],
        &["--all"],
        &["--most=5", "--all", "--find=-x"],
        &["--all", "--profile", "p", "--cd", "/x"],
    ] {
        let (bare, none) = parse(&[&["sessions"], rest].concat()).unwrap();
        assert_eq!(none, None);
        let (_, named) = parse(&[&["sessions", "list"], rest].concat()).unwrap();
        assert_eq!(named, Some(sessions::Command::List(bare)), "{rest:?}");
    }
    let id = "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04";
    for (rest, right) in [
        (&["--cd", "/x", "sessions", "prune"][..], true),
        (
            &[
                "sessions",
                "prune",
                "--older-than",
                "7",
                "--all",
                "--branches",
                "--apply",
            ],
            true,
        ),
        (&["sessions", "prune", "--cd", "/x"], true),
        (&["sessions", "--all", "prune"], false),
        (&["sessions", "prune", "--most", "3"], false),
        (&["sessions", "prune", "--older-than=-1"], false),
        (&["sessions", "export", id, "--patch"], true),
        (
            &[
                "sessions",
                "export",
                id,
                "--patch",
                "--recorded",
                "--out",
                "x",
            ],
            true,
        ),
        (&["sessions", "export", "--trace", id], true),
        (&["sessions", "export", "--atif", id], true),
        (&["sessions", "export", "--atif", "--trace", id], false),
        (&["sessions", "export", id], false),
        (&["sessions", "export", "--patch"], false),
        (&["sessions", "export", id, "--patch", "--trace"], false),
        (&["sessions", "export", id, "--trace", "--recorded"], false),
    ] {
        assert_eq!(parse(rest).is_ok(), right, "{rest:?}");
    }
}

fn git(folder: &Path, args: &[&str]) -> Vec<u8> {
    let git = Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&git.stderr);
    assert!(git.status.success(), "{args:?}: {said}");
    git.stdout
}

#[test]
fn what_differs_since_the_commit_is_applied_as_it_is() {
    let own = Repository::new();
    let work = own.work();
    std::fs::write(work.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(work.join("gone"), "x").unwrap();
    std::fs::write(work.join("bin"), [0, 159, 1, 2]).unwrap();
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let base = String::from_utf8(git(&work, &["rev-parse", "HEAD"])).unwrap();
    let base = base.trim();
    let same = changes::since(&work, base).unwrap();
    assert_eq!(same, b"");

    // Committed, staged, changed, deleted, new and ignored.
    std::fs::write(work.join("a.txt"), "committed\n").unwrap();
    own.git(&["commit", "-qam", "more"]);
    std::fs::write(work.join("sub/staged"), "staged").unwrap();
    own.git(&["add", "."]);
    std::fs::write(work.join("sub/b.txt"), "two\nthree\n").unwrap();
    std::fs::write(work.join("bin"), [0, 159, 146, 150, 10, 13]).unwrap();
    std::fs::remove_file(work.join("gone")).unwrap();
    std::fs::write(work.join("né w\t\"x\""), "new\n").unwrap();
    std::fs::write(work.join("x.log"), "ignored").unwrap();
    // What the person set for their eyes, and what the repository would run.
    let (program, mark) = own.marks("ran");
    for (name, value) in [
        ("diff.noprefix", "true"),
        ("diff.external", &program),
        ("diff.own.textconv", &program),
        ("color.ui", "always"),
        ("diff.context", "0"),
        ("core.fsmonitor", &program),
    ] {
        own.git(&["config", name, value]);
    }
    std::fs::write(work.join(".git/info/attributes"), "*.txt diff=own\n").unwrap();
    let status = || {
        git(
            &work,
            &[
                "-c",
                "core.fsmonitor=false",
                "status",
                "--porcelain",
                "--ignored",
            ],
        )
    };
    let count = || git(&work, &["count-objects"]);
    let index = || std::fs::read(work.join(".git/index")).unwrap();
    let before = (status(), count(), index());

    let patch = changes::since(&work, base).unwrap();
    assert_eq!(
        (status(), count(), index()),
        before,
        "it changed the repository"
    );
    assert!(!mark.exists(), "a program ran");
    let file = own.path().join("patch");
    std::fs::write(&file, [b"# Session: x\n\n".to_vec(), patch].concat()).unwrap();
    let copy = own.path().join("copy");
    git(
        &own.path(),
        &[
            "clone",
            "-q",
            work.to_str().unwrap(),
            copy.to_str().unwrap(),
        ],
    );
    git(&copy, &["checkout", "-q", base]);
    git(&copy, &["apply", "--check", file.to_str().unwrap()]);
    git(&copy, &["apply", file.to_str().unwrap()]);
    for name in ["a.txt", "sub/staged", "sub/b.txt", "bin", "né w\t\"x\""] {
        let read = |folder: &Path| std::fs::read(folder.join(name)).unwrap();
        assert_eq!(read(&copy), read(&work), "{name}");
    }
    assert!(!copy.join("gone").exists() && !copy.join("x.log").exists());

    // From a folder below the top, only what is in it, with names from the top.
    let sub = String::from_utf8(changes::since(&work.join("sub"), base).unwrap()).unwrap();
    assert!(
        sub.contains("b/sub/b.txt") && !sub.contains("a.txt"),
        "{sub}"
    );

    own.git(&["config", "filter.own.clean", &format!("{program}; cat")]);
    let error = changes::since(&work, base).unwrap_err().to_string();
    assert!(error.contains("filter.own.clean"), "{error}");
    own.git(&["config", "--unset", "filter.own.clean"]);
    for (commit, why) in [
        (&"0".repeat(40)[..], "no longer has"),
        ("--all", "is not a commit"),
    ] {
        let error = changes::since(&work, commit).unwrap_err().to_string();
        assert!(error.contains(why), "{error}");
    }
}

#[tokio::test]
async fn a_session_without_a_commit_has_the_patches_on_its_record() {
    let own = Repository::new();
    let home = AbsolutePathBuf::from_absolute_path(own.home()).unwrap();
    let (thread_id, file) = sessions::tests::save(&home, &own.work(), 0, "p", "go", "Done.");
    let out = own.path().join("out");
    let options = |recorded| Options {
        thread_id,
        patch: true,
        recorded,
        trace: false,
        markdown: false,
        atif: false,
        out: Some(out.clone()),
    };
    let error = run(&home, &options(false)).await.unwrap_err().to_string();
    assert!(error.contains("has no edits to export"), "{error}");
    assert!(!out.exists());

    let mut text = std::fs::read_to_string(&file).unwrap();
    let changed = own.work().join("a.txt");
    for (at, status) in ["declined", "completed", "failed"].iter().enumerate() {
        let change = serde_json::json!({ "timestamp": "2026-12-01T10:00:00.000Z", "ordinal": 5 + at,
            "type": "event_msg", "payload": {
                "type": "item_completed", "thread_id": thread_id, "turn_id": "turn",
                "item": { "type": "FileChange", "id": "call", "status": status, "changes": {
                    changed.to_str().unwrap(): { "type": "update", "move_path": null,
                        "unified_diff": "@@ -1 +1 @@\n-one\n+uno\n" },
                } },
            } });
        text.push_str(&format!("{change}\n"));
    }
    std::fs::write(&file, text).unwrap();
    for recorded in [false, true] {
        run(&home, &options(recorded)).await.unwrap();
        let patch = std::fs::read_to_string(&out).unwrap();
        assert!(
            patch.starts_with(&format!("# Session: {thread_id}\n# Folder: ")),
            "{patch}"
        );
        assert!(
            patch.contains("# Left out: a patch that failed."),
            "{patch}"
        );
        assert_eq!(patch.matches("+uno").count(), 1, "{patch}");
        git(&own.work(), &["apply", "--check", out.to_str().unwrap()]);
        // The file is the person's by now.
        let error = run(&home, &options(recorded))
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("already exists"), "{error}");
        std::fs::remove_file(&out).unwrap();
    }
}

#[tokio::test]
async fn every_line_of_a_trace_is_json_without_the_folder() {
    let own = Repository::new();
    let home = AbsolutePathBuf::from_absolute_path(own.home()).unwrap();
    let key = format!("sk-{}-{}", "ant", "0123456789abcdefghijklmnop");
    let said = format!("The key {key} is in {}/a.txt", own.work().display());
    let (thread_id, file) = sessions::tests::save(&home, &own.work(), 0, "p", "go", &said);
    // The last line of a session that crashed.
    let text = std::fs::read_to_string(&file).unwrap() + "{\"type\": \"half";
    std::fs::write(&file, text).unwrap();
    let out = own.path().join("out");
    let options = Options {
        thread_id,
        patch: false,
        recorded: false,
        trace: true,
        markdown: false,
        atif: false,
        out: Some(out.clone()),
    };
    run(&home, &options).await.unwrap();
    let trace = std::fs::read_to_string(&out).unwrap();
    assert_eq!(trace.lines().count(), 5);
    for line in trace.lines() {
        serde_json::from_str::<serde_json::Value>(line).unwrap();
    }
    assert!(
        trace.contains("The key [REDACTED_SECRET] is in <project>/a.txt"),
        "{trace}"
    );
    assert!(!trace.contains(own.work().to_str().unwrap()), "{trace}");
    let mode = std::os::unix::fs::PermissionsExt::mode(&out.metadata().unwrap().permissions());
    assert_eq!(mode & 0o777, 0o600);
}
