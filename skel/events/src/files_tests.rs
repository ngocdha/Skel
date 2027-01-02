//! Unit tests for `@file` fuzzy matching, path ranking, folder completion, and `#line` ranges (`files.rs`).

use std::sync::mpsc;
use std::time::Duration;

use super::*;

fn files() -> Files {
    Files::with(
        [
            "README.md",
            "src/main.rs",
            "src/tui/markdown.rs",
            "src/tui/mod.rs",
            "site/index.html",
        ]
        .map(str::to_string)
        .to_vec(),
    )
}

#[test]
fn a_file_is_found_by_its_name_then_its_path_then_its_letters() {
    assert_eq!(files().matching("mod"), ["src/tui/mod.rs"]);
    assert_eq!(
        files().matching("ma"),
        ["src/main.rs", "src/tui/markdown.rs"]
    );
    assert_eq!(
        files().matching("tui"),
        ["src/tui/", "src/tui/mod.rs", "src/tui/markdown.rs"]
    );
    assert_eq!(files().matching("sih"), ["site/index.html"]);
    assert!(files().matching("zzz").is_empty());
}

/// The letters of `app_tests.rs` are in order in many a longer path, and nobody means those.
#[test]
fn letters_that_begin_words_come_before_letters_anywhere() {
    let files = Files::with(
        [
            "maps/option/latest.rs",
            "core/app/state_tests.rs",
            "tui/app_tests.rs",
            "web/fileSearch.ts",
            "web/offs.ts",
        ]
        .map(str::to_string)
        .to_vec(),
    );
    assert_eq!(
        files.matching("apptest"),
        [
            "tui/app_tests.rs",
            "core/app/state_tests.rs",
            "maps/option/latest.rs"
        ]
    );
    assert_eq!(files.matching("fsearch"), ["web/fileSearch.ts"]);
    assert!(begins_words("skel-tui/src/app.rs", "stapp"));
    assert!(!begins_words("skel-tui/src/app.rs", "kapp"));
    // A word can be begun more than one way.
    assert!(begins_words("ab_abc.rs", "abc"));
    assert!(begins_words("a_aa_aab", "aaab"));
}

#[test]
fn a_folder_is_offered_after_the_files_and_asked_for_by_its_slash() {
    assert_eq!(
        files().matching("tui/"),
        ["src/tui/", "src/tui/mod.rs", "src/tui/markdown.rs"]
    );
    assert_eq!(
        files().matching("src"),
        [
            "src/",
            "src/main.rs",
            "src/tui/mod.rs",
            "src/tui/markdown.rs",
            "src/tui/"
        ]
    );
    assert!(files().matching("").iter().all(|path| !path.ends_with('/')));
}

#[test]
fn lines_can_follow_a_name() {
    assert_eq!(files().matching("main#2-4"), ["src/main.rs:2-4"]);
    assert_eq!(files().matching("src/main.rs:7"), ["src/main.rs:7"]);
    assert_eq!(files().matching("site#7"), ["site/index.html:7"]);
    for query in ["main#", "main#x", "main#2-", "main#-4", "#4", "main#2-4-6"] {
        assert_eq!(files().matching(query), [""; 0], "{query}");
    }
    // However many folders are closer.
    let folders = (0..9).map(|n| format!("parse{n}/x"));
    let many = Files::with(folders.chain(["src/my_parse.rs".into()]).collect());
    assert_eq!(many.matching("parse#4")[0], "src/my_parse.rs:4");
    let own = Files::with(vec!["notes#4".into(), "notes".into()]);
    assert_eq!(own.matching("notes#4"), ["notes#4"]);
}

#[test]
fn nothing_is_offered_before_the_list_is_read() {
    assert!(Files::default().matching("").is_empty());
}

#[test]
fn a_path_is_found_whatever_its_case() {
    let files = Files::with(vec!["docs/ReadMe.MD".into()]);
    assert_eq!(files.matching("readme"), ["docs/ReadMe.MD"]);
    assert_eq!(files.matching("README.md"), ["docs/ReadMe.MD"]);
}

/// `@` must not hold up the interface while a large tree is listed: the list is read on a thread
/// of its own and comes back as an input, once.
#[test]
fn the_list_is_read_off_the_interface_s_thread_and_arrives_once() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("src/Main.rs", ""),
        ("target/out.rs", ""),
        (".hidden/x.rs", ""),
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let (arrive, arrived) = mpsc::sync_channel(2);
    let mut files = Files::new(
        dir.path().to_path_buf(),
        std::sync::Arc::new(move |list| {
            let _ = arrive.send(list);
        }),
    );
    files.load();
    assert!(files.matching("main").is_empty(), "not read on this thread");
    let list = arrived.recv_timeout(Duration::from_secs(10)).unwrap();
    files.loaded(list);
    assert_eq!(files.matching("main"), ["src/Main.rs"]);
    assert!(files.matching("out").is_empty(), "build output is left out");
    files.load();
    assert!(arrived.recv_timeout(Duration::from_millis(200)).is_err());
    // A command ran: the next `@` reads it again, the old one offered meanwhile.
    std::fs::write(dir.path().join("src/new.rs"), "").unwrap();
    files.changed();
    files.load();
    assert_eq!(files.matching("main"), ["src/Main.rs"]);
    files.loaded(arrived.recv_timeout(Duration::from_secs(10)).unwrap());
    assert_eq!(files.matching("new"), ["src/new.rs"]);
}

#[test]
fn of_many_matches_the_closest_are_offered_in_order() {
    let mut list: Vec<String> = (0..30)
        .map(|n| format!("deep/dir/notes_{n:02}.txt"))
        .collect();
    list.extend([
        "src/notebook.rs".into(),
        "a/b/c/x/note.rs".into(),
        "note.md".into(),
    ]);
    // Each name begins with it: the shorter path first, then the first in order.
    let mut closest = ["note.md", "a/b/c/x/note.rs", "src/notebook.rs"]
        .map(String::from)
        .to_vec();
    closest.extend((0..5).map(|n| format!("deep/dir/notes_{n:02}.txt")));
    assert_eq!(Files::with(list).matching("note"), closest);
}

#[cfg(unix)]
#[test]
fn outside_git_a_linked_folder_is_one_entry_not_walked_into() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/b.txt"), "b").unwrap();
    std::os::unix::fs::symlink(".", dir.path().join("loop")).unwrap();
    let mut listed = list(dir.path());
    listed.sort_unstable();
    assert_eq!(listed, ["loop", "sub/b.txt"]);
}

#[test]
fn a_repositorys_config_runs_nothing_as_its_files_are_listed() {
    // A folder someone else made may name a watcher in its `.git/config`, which git runs.
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let mut git = Command::new("git");
        git.args(args).current_dir(dir.path());
        assert!(within(git, GIT_WAIT).is_some());
    };
    git(&["init", "-q"]);
    std::fs::write(dir.path().join("a.rs"), "a").unwrap();
    let watcher = format!("touch '{}'; false", dir.path().join("ran").display());
    git(&["config", "core.fsmonitor", &watcher]);
    assert_eq!(list(dir.path()), ["a.rs"]);
    assert!(!dir.path().join("ran").exists());
}

#[test]
fn a_file_is_offered_by_the_name_it_has_whatever_letters_are_in_it() {
    // The bug: git writes a name past ASCII as escapes in quotes (`"\316\261.md"`), which no
    // letters typed find and no file is called.
    let dir = tempfile::tempdir().unwrap();
    let mut git = Command::new("git");
    git.args(["init", "-q"]).current_dir(dir.path());
    assert!(within(git, GIT_WAIT).is_some());
    std::fs::write(dir.path().join("αναφορα.md"), "").unwrap();
    let mut files = Files::default();
    files.loaded(list(dir.path()));
    assert_eq!(files.matching("ανα"), ["αναφορα.md"]);
}

#[cfg(unix)]
#[test]
fn a_file_with_a_quote_or_a_line_end_in_its_name_is_one_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut git = Command::new("git");
    git.args(["init", "-q"]).current_dir(dir.path());
    assert!(within(git, GIT_WAIT).is_some());
    std::fs::write(dir.path().join("say \"hi\".md"), "").unwrap();
    std::fs::write(dir.path().join("two\nlines.md"), "").unwrap();
    assert_eq!(list(dir.path()), ["say \"hi\".md", "two\nlines.md"]);
}
