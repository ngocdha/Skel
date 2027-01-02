//! Unit tests for `skel sessions prune`, fork-dependency retention, and symlink safety (`prune.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::os::unix::fs::DirBuilderExt;
use std::time::Duration;
use std::time::SystemTime;

use super::*;
use crate::worktree::tests::Repository;

fn options(apply: bool) -> Options {
    Options {
        older_than: 30,
        all: false,
        branches: false,
        apply,
    }
}

/// Saves a session of `folder` that was last used `days` ago.
fn save(home: &Path, folder: &Path, days: u64, asked: &str) -> ThreadId {
    let (id, path) = sessions::tests::save(home, folder, 0, "p", asked, "Done.");
    let used = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60);
    let file = std::fs::File::options().append(true).open(path).unwrap();
    file.set_modified(used).unwrap();
    id
}

/// Everything a session can have beside its record, as it would be after a crash.
fn leave(home: &Path, thread: ThreadId) -> Vec<PathBuf> {
    let output = home.join("skel-output");
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(output.join(thread.to_string())).unwrap();
    let files = [
        format!("detached/{thread}.log"),
        format!("efforts/{thread}"),
        format!("models/{thread}"),
        format!("shell_snapshots/{thread}.17.sh"),
        format!("skel-output/{thread}/call.txt"),
        format!("skel-output/{thread}.lock"),
    ];
    let files = files.map(|name| home.join(name));
    for file in &files {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "left").unwrap();
    }
    files.to_vec()
}

fn listed(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        found.push(path.clone());
        if is_folder(&path) {
            listed(&path, found);
        }
    }
}

/// All there is in and beside the home, but for the databases.
fn all(own: &Repository) -> Vec<PathBuf> {
    let mut found = vec![];
    listed(&own.path(), &mut found);
    found.retain(|path| !path.to_string_lossy().contains(".sqlite"));
    found.sort();
    found
}

async fn prune(own: &Repository, options: &Options) -> Report {
    let home = AbsolutePathBuf::from_absolute_path(own.home()).unwrap();
    super::prune(&home, &own.work(), options).await.unwrap()
}

fn says(rows: &[String], thread: ThreadId, why: &str) -> bool {
    let thread = thread.to_string();
    rows.iter()
        .any(|row| row.contains(&thread) && row.contains(why))
}

/// A process that starts meanwhile has the lock's file too, until it runs its program.
#[test]
fn looking_whether_a_session_runs_does_not_make_it_look_so() {
    let own = Repository::new();
    let (home, thread) = (own.home(), ThreadId::new());
    leave(&home, thread);
    let starting = || (0..200).for_each(|_| drop(std::process::Command::new("true").status()));
    std::thread::scope(|scope| {
        let others = [(); 4].map(|()| scope.spawn(starting));
        while !others.iter().all(|other| other.is_finished()) {
            assert!(!held(&home, &thread));
        }
    });
}

#[tokio::test]
async fn an_old_session_goes_with_all_that_is_beside_it() {
    let own = Repository::new();
    let (home, work) = (own.home(), own.work());
    let old = save(&home, &work, 31, "the old one");
    let recent = save(&home, &work, 29, "the recent one");
    let running = save(&home, &work, 90, "the running one");
    let elsewhere = save(&home, &own.path(), 90, "the one elsewhere");
    let of_old = leave(&home, old);
    let of_recent = leave(&home, recent);
    let of_running = leave(&home, running);
    let _lock = acquire_skel_output_lock(&home, &running).unwrap();
    // What a session with no record left.
    let nobody = leave(&home, ThreadId::new());

    let before = all(&own);
    let report = prune(&own, &options(false)).await;
    assert_eq!(all(&own), before, "it changed something");
    let text = report.text(false);
    assert!(
        text.contains("the old one") && text.contains("add --apply"),
        "{text}"
    );
    assert!(
        !text.contains("the recent one") && !text.contains("elsewhere"),
        "{text}"
    );
    assert!(
        says(&report.left, running, "it seems to be running"),
        "{text}"
    );
    assert_eq!(report.failed, [""; 0]);

    let applied = prune(&own, &options(true)).await;
    assert_eq!(applied.failed, [""; 0]);
    assert_eq!(applied.gone, report.gone, "it did not do what it said");
    assert!(
        applied.text(true).contains("\nRemoved 7"),
        "{}",
        applied.text(true)
    );
    let there = |thread: ThreadId| {
        let thread = thread.to_string();
        all(&own)
            .into_iter()
            .filter(move |path| path.to_string_lossy().contains(&thread))
    };
    assert_eq!(
        there(old).count(),
        0,
        "{:?}",
        there(old).collect::<Vec<_>>()
    );
    assert!(of_old.iter().chain(&nobody).all(|file| !file.exists()));
    assert!(of_running.iter().all(|file| file.exists()));
    // The next start would remove this session's output too.
    let kept: Vec<bool> = of_recent.iter().map(|file| file.exists()).collect();
    assert_eq!(kept, [true, true, true, true, false, false]);
    for thread in [recent, running, elsewhere] {
        assert!(there(thread).any(|path| path.extension().is_some_and(|end| end == "jsonl")));
    }

    let everywhere = Options {
        all: true,
        ..options(true)
    };
    let report = prune(&own, &everywhere).await;
    assert_eq!(report.gone.len(), 1, "{report:?}");
    assert_eq!(there(elsewhere).count(), 0);
    let again = prune(&own, &everywhere).await;
    assert_eq!(again.text(true).lines().last(), Some("Nothing was removed"));
}

#[tokio::test]
async fn a_session_that_a_fork_needs_goes_with_the_fork_and_not_before() {
    let own = Repository::new();
    let (home, work) = (own.home(), own.work());
    // The fork is the older one, so it comes up for deletion last.
    let source = save(&home, &work, 40, "the source");
    let fork = save(&home, &work, 50, "the fork");
    let mut files = vec![];
    records(&home.join("sessions"), 0, &mut files).unwrap();
    let file = |thread: ThreadId| {
        let thread = thread.to_string();
        let mut files = files.iter();
        files
            .find(|file| file.to_string_lossy().contains(&thread))
            .unwrap()
    };
    let text = std::fs::read_to_string(file(fork)).unwrap();
    let base = serde_json::json!({
        "thread_id": source,
        "end_ordinal_exclusive": 1,
        "end_byte_offset": file(source).metadata().unwrap().len(),
    });
    let text = text.replacen(
        "\"payload\":{",
        &format!("\"payload\":{{\"history_base\":{base},"),
        1,
    );
    std::fs::write(file(fork), text).unwrap();
    let used = |days: u64| {
        let used = SystemTime::now() - Duration::from_secs(days * 24 * 60 * 60 + 60);
        let own = std::fs::File::options()
            .append(true)
            .open(file(fork))
            .unwrap();
        own.set_modified(used).unwrap();
    };

    used(1);
    for apply in [false, true] {
        let report = prune(&own, &options(apply)).await;
        assert!(
            report.left.iter().any(|row| row.contains("forked history")),
            "{report:?}"
        );
        assert_eq!(report.failed, [""; 0]);
    }
    assert!(file(source).exists() && file(fork).exists());
    // The database has when they were used by now.
    let report = prune(
        &own,
        &Options {
            older_than: 0,
            ..options(true)
        },
    )
    .await;
    assert_eq!((report.gone.len(), report.left.len()), (2, 0), "{report:?}");
    assert!(!file(source).exists() && !file(fork).exists());
}

#[tokio::test]
async fn no_link_leads_out_of_the_home() {
    let own = Repository::new();
    let (home, outside) = (own.home(), own.path().join("outside"));
    let thread = ThreadId::new();
    leave(&outside, thread);
    save(&outside, &own.work(), 90, "outside");
    for name in [
        "sessions",
        "detached",
        "efforts",
        "models",
        "shell_snapshots",
        "skel-output",
    ] {
        std::os::unix::fs::symlink(outside.join(name), home.join(name)).unwrap();
    }
    let before = all(&own);
    for apply in [false, true] {
        let report = prune(&own, &options(apply)).await;
        assert_eq!(report.gone, [], "{report:?}");
    }
    // The session itself could be deleted only through the link.
    std::fs::remove_file(home.join("skel-output")).unwrap();
    let report = prune(&own, &options(true)).await;
    assert!(
        report.left[0].contains("sessions in the Skel home is a link"),
        "{report:?}"
    );
    let mut after = all(&own);
    after.push(home.join("skel-output"));
    after.sort();
    after.dedup();
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_worktree_goes_only_when_no_session_needs_it() {
    let own = Repository::new();
    let home = own.home();
    let [spare, used, dirty, soon] = ["spare", "used", "dirty", "soon"].map(|branch| {
        let folder = own.open(branch).unwrap();
        (folder.clone(), folder)
    });
    std::fs::write(dirty.0.join("mine"), "").unwrap();
    let recent = save(&home, &used.0.join("sub"), 1, "in a worktree");
    // An old one of another folder is not looked at without --all, and keeps its worktree.
    save(&home, &soon.0, 90, "in another one");
    let other = own.path().join("other");
    own.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        other.to_str().unwrap(),
    ]);

    let report = prune(&own, &options(false)).await;
    let gone: Vec<&String> = report.gone.iter().map(|(what, _)| what).collect();
    assert_eq!(gone, [&format!("worktree {}", spare.0.display())]);
    assert!(report.hints[0].contains("branch spare of"), "{report:?}");
    assert!(spare.0.exists());

    // A session that has said nothing yet can be in any of them.
    let draft = acquire_skel_output_lock(&home, &ThreadId::new()).unwrap();
    let report = prune(&own, &options(true)).await;
    assert_eq!(report.gone, [], "{report:?}");
    assert!(
        report
            .left
            .iter()
            .any(|row| row.contains("has not saved its folder yet")),
        "{report:?}"
    );
    drop(draft);

    let report = prune(&own, &options(true)).await;
    assert_eq!(report.failed, [""; 0]);
    assert!(!spare.0.exists());
    assert!(at_branch(&own, "spare"));
    assert!(
        [&used.0, &dirty.0, &soon.0, &other]
            .iter()
            .all(|folder| folder.exists())
    );
    let left = report.left.join("\n");
    assert!(left.contains("used: a session uses it"), "{left}");
    assert!(
        left.contains("dirty: it has uncommitted changes or files"),
        "{left}"
    );
    assert!(
        !left.contains(&recent.to_string()) && !left.contains("/other"),
        "{left}"
    );

    // With its last session a worktree goes, and with --branches its branch.
    let report = prune(
        &own,
        &Options {
            all: true,
            branches: true,
            ..options(true)
        },
    )
    .await;
    let text = report.text(true);
    assert!(!soon.0.exists() && used.0.exists(), "{text}");
    assert!(
        !at_branch(&own, "soon") && at_branch(&own, "used"),
        "{text}"
    );
    assert!(text.contains("To recreate it: git branch soon "), "{text}");
}

#[tokio::test]
async fn what_was_brought_back_from_a_worktree_goes_with_it() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    let work = crate::worktree::review::Work {
        home: own.home(),
        folder: folder.clone(),
        base: crate::worktree::review::head(&folder).unwrap(),
        stop: std::sync::Arc::default(),
    };
    std::fs::write(folder.join("a.txt"), "uno\n").unwrap();
    own.git_in(&folder, &["commit", "-qam", "uno"]);
    let apart = work.compared().apart.unwrap();
    let brought = work.bring(&apart.digest);
    assert!(
        matches!(brought, skel_events::window::Brought::Done { files: 1, .. }),
        "{brought:?}"
    );
    let kept = || {
        let entries = std::fs::read_dir(own.home().join("brought")).unwrap();
        entries
            .filter(|own| is_folder(&own.as_ref().unwrap().path()))
            .count()
    };
    prune(&own, &options(false)).await;
    assert_eq!((kept(), folder.exists()), (1, true));
    prune(&own, &options(true)).await;
    assert_eq!((kept(), folder.exists()), (0, false));
}

#[tokio::test]
async fn the_window_removes_only_what_it_was_shown_and_still_can_go() {
    let own = Repository::new();
    let (root, home) = (
        own.home(),
        AbsolutePathBuf::from_absolute_path(own.home()).unwrap(),
    );
    let [spare, used, dirty, moved] =
        ["spare", "used", "dirty", "moved"].map(|branch| own.open(branch).unwrap());
    save(&root, &used, 400, "an old one counts too");
    std::fs::write(dirty.join("mine"), "").unwrap();
    let found = trees(&home).await.unwrap();
    let can = |folder: &Path| found.iter().find(|own| own.0 == folder).unwrap().1.is_ok();
    assert_eq!(
        [&spare, &used, &dirty, &moved].map(|own| can(own)),
        [true, false, false, true]
    );
    let commit = crate::worktree::review::head(&spare).unwrap();
    // Since it was shown, one of them got work of its own.
    std::fs::write(moved.join("a.txt"), "new\n").unwrap();
    own.git_in(&moved, &["commit", "-qam", "new"]);
    let all = [&spare, &used, &dirty, &moved].map(|own| (own.clone(), commit.clone()));
    let done = clear(&home, &all).await.unwrap();
    let gone = done.iter().map(|(_, own)| own.is_ok()).collect::<Vec<_>>();
    assert_eq!(gone, [true, false, false, false], "{done:?}");
    assert!(!spare.exists() && used.exists() && dirty.exists() && moved.exists());
    // Its branch stays, and a folder of somebody else's is none of them.
    assert!(at_branch(&own, "spare"));
    let other = own.work();
    let done = clear(&home, &[(other.clone(), commit)]).await.unwrap();
    assert!(done[0].1.is_err() && other.exists());
}

#[tokio::test]
async fn sessions_on_a_disk_that_is_not_there_keep_every_worktree() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    std::os::unix::fs::symlink(own.path().join("gone"), own.home().join("sessions")).unwrap();
    let report = prune(&own, &options(true)).await;
    assert!(
        report.failed.iter().any(|row| row.contains("is not there")),
        "{report:?}"
    );
    let home = AbsolutePathBuf::from_absolute_path(own.home()).unwrap();
    assert!(trees(&home).await.is_err());
    let wanted = [(folder.clone(), String::new())];
    assert!(clear(&home, &wanted).await.is_err() && folder.exists());
}

#[test]
fn a_file_with_two_names_counts_once() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("a");
    std::fs::write(&file, [0; 1000]).unwrap();
    std::fs::hard_link(&file, folder.path().join("b")).unwrap();
    assert_eq!(size(folder.path()), 1000);
}

fn at_branch(own: &Repository, branch: &str) -> bool {
    own.work().join(".git/refs/heads").join(branch).exists()
}

#[tokio::test]
async fn a_session_file_that_cannot_be_read_keeps_every_worktree() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    let id = save(&own.home(), &folder, 1, "unreadable");
    let mut files = vec![];
    records(&own.home().join("sessions"), 0, &mut files).unwrap();
    std::fs::write(&files[0], "{not json}\n").unwrap();
    let report = prune(&own, &options(true)).await;
    assert!(
        says(&report.left, id, "does not say which folder"),
        "{report:?}"
    );
    assert!(folder.exists());
}

#[tokio::test]
async fn without_the_locks_nobody_knows_which_worktree_is_in_use() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    std::os::unix::fs::symlink(own.path().join("gone"), own.home().join("skel-output")).unwrap();
    let report = prune(&own, &options(true)).await;
    assert!(
        report.left[0].contains("cannot tell which sessions are running"),
        "{report:?}"
    );
    assert!(folder.exists());
}

#[test]
fn a_size_is_said_in_its_largest_unit() {
    for (size, said) in [
        (0, "0 B"),
        (999, "999 B"),
        (1_250, "1.2 KB"),
        (3_000_000_000, "3.0 GB"),
    ] {
        assert_eq!(bytes(size), said);
    }
}
