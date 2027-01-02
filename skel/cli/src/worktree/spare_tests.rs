//! Unit tests for finding and safely pruning unused Skel worktrees and merged branches (`worktree/spare.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::super::tests::Repository;
use super::*;

fn stays(own: &Repository, folder: &Path, why: &str) {
    let error = format!("{:#}", look(&own.home(), folder).expect_err(why));
    assert!(error.contains(why), "{error}");
}

#[test]
fn a_worktree_with_something_to_lose_stays() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    assert_eq!(folders(&own.home()).unwrap(), [folder.as_path()]);
    let not_committed = "uncommitted changes";

    std::fs::write(folder.join("new"), "").unwrap();
    stays(&own, &folder, not_committed);
    own.git_in(&folder, &["add", "new"]);
    stays(&own, &folder, not_committed);
    own.git_in(&folder, &["commit", "-qm", "new"]);
    let spare = look(&own.home(), &folder).unwrap();
    assert_eq!((spare.branch.as_deref(), spare.ignored), (Some("fix"), 0));

    std::fs::write(folder.join("a.txt"), "changed\n").unwrap();
    stays(&own, &folder, not_committed);
    // Git would take it now, and the change with it.
    own.git_in(&folder, &["update-index", "--assume-unchanged", "a.txt"]);
    stays(&own, &folder, "set to ignore changes");
    own.git_in(&folder, &["update-index", "--no-assume-unchanged", "a.txt"]);
    own.git_in(&folder, &["checkout", "-q", "a.txt"]);

    own.git_in(&folder, &["checkout", "-q", "--detach"]);
    assert!(look(&own.home(), &folder).is_ok());
    own.git_in(&folder, &["commit", "-q", "--allow-empty", "-m", "lone"]);
    stays(&own, &folder, "is on no local branch");
    // What was looked at before is no reason to remove it now: Git looks itself.
    std::fs::write(folder.join("late"), "").unwrap();
    let error = spare.remove().unwrap_err().to_string();
    assert!(error.contains("modified or untracked"), "{error}");
    assert!(folder.join("late").exists());
}

#[test]
fn a_worktree_with_something_that_no_status_tells_stays() {
    let own = Repository::new();
    std::fs::write(own.work().join(".git/info/exclude"), "built\n").unwrap();
    let folder = own.open("fix").unwrap();
    // A repository of its own in a folder that Git ignores, and a worktree of another one.
    let inner = folder.join("built/deep/inner");
    std::fs::create_dir_all(&inner).unwrap();
    assert!(look(&own.home(), &folder).is_ok());
    std::fs::write(inner.join(".git"), "gitdir: /elsewhere").unwrap();
    stays(&own, &folder, "at built/deep/inner");
    std::fs::remove_file(inner.join(".git")).unwrap();
    for name in ["objects", "refs"] {
        std::fs::create_dir(inner.join(name)).unwrap();
    }
    std::fs::write(inner.join("HEAD"), "").unwrap();
    stays(&own, &folder, "another repository");
    std::fs::remove_dir_all(folder.join("built")).unwrap();

    // A rebase that stopped has set the person's changes aside.
    own.git_in(&folder, &["commit", "-q", "--allow-empty", "-m", "more"]);
    std::fs::write(folder.join("a.txt"), "mine\n").unwrap();
    let rebase = ["rebase", "-q", "--autostash", "-x", "false", "HEAD~1"];
    let stopped = std::process::Command::new("git")
        .args(rebase)
        .current_dir(&folder)
        .output()
        .unwrap();
    assert!(!stopped.status.success());
    stays(&own, &folder, "in the middle of something");
    own.git_in(&folder, &["rebase", "--abort"]);
    stays(&own, &folder, "uncommitted changes");
    own.git_in(&folder, &["checkout", "-q", "a.txt"]);

    own.git(&["worktree", "lock", folder.to_str().unwrap()]);
    stays(&own, &folder, "is locked");
    own.git(&["worktree", "unlock", folder.to_str().unwrap()]);

    // A Skel that waits for its first message there.
    let spare = look(&own.home(), &folder).unwrap();
    let inside = folder.join("deep");
    std::fs::create_dir(&inside).unwrap();
    let held = hold(&own.home(), &inside).unwrap();
    assert!(held.is_some() && hold(&own.home(), &own.work()).unwrap().is_none());
    stays(&own, &folder, HELD);
    assert_eq!(spare.remove().unwrap_err().to_string(), HELD);
    drop(held);
    // Git sees a new file also where the person does not want to be told of those.
    own.git(&["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(folder.join("late"), "").unwrap();
    assert!(spare.remove().is_err() && folder.join("late").exists());
    std::fs::remove_file(folder.join("late")).unwrap();
    spare.remove().unwrap();
    assert!(!folder.exists());
}

#[test]
fn a_spare_worktree_goes_and_its_branch_only_when_merged() {
    let own = Repository::new();
    let work = own.work();
    std::fs::write(own.home().join("keep"), "").unwrap();
    for (branch, commits) in [("merged", false), ("ahead", true)] {
        let folder = own.open(branch).unwrap();
        if commits {
            own.git_in(&folder, &["commit", "-q", "--allow-empty", "-m", "more"]);
        }
        // Git's own list of what to ignore, which all worktrees share.
        std::fs::write(work.join(".git/info/exclude"), "built\n").unwrap();
        std::fs::create_dir(folder.join("built")).unwrap();
        std::fs::write(folder.join("built/x"), "").unwrap();
        let spare = look(&own.home(), &folder).unwrap();
        assert_eq!((spare.ignored, spare.repository()), (1, work.as_path()));
        spare.remove().unwrap();
        assert!(!folder.exists());
        let deleted = spare.delete_branch(branch);
        assert_eq!(deleted.is_err(), commits, "{deleted:?}");
        let there = at(&work).has_ref(&format!("refs/heads/{branch}")).unwrap();
        assert_eq!(there, commits);
        if let Err(why) = deleted {
            assert!(why.to_string().contains("not fully merged"), "{why}");
        }
    }
    // The empty folders around them are gone too, and nothing else is.
    assert!(!own.worktrees().exists());
    assert!(own.home().join("keep").exists());

    // The main branch is merged by nature.
    own.git(&["checkout", "-q", "-b", "other"]);
    let folder = own.open("main").unwrap();
    let spare = look(&own.home(), &folder).unwrap();
    spare.remove().unwrap();
    let error = spare.delete_branch("main").unwrap_err().to_string();
    assert!(error.contains("main branch"), "{error}");
}

#[test]
fn only_skels_own_place_is_looked_at() {
    let own = Repository::new();
    let other = own.path().join("other");
    own.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        other.to_str().unwrap(),
    ]);
    assert_eq!(folders(&own.home()).unwrap(), [""; 0].map(PathBuf::from));
    stays(&own, &other, "not where Skel creates worktrees");

    // Neither a link in the place nor the place itself as a link leads out of it.
    let folder = own.open("fix").unwrap();
    let repository = folder.parent().unwrap();
    std::os::unix::fs::symlink(&other, repository.join("link")).unwrap();
    std::fs::create_dir(repository.join("mine")).unwrap();
    let mine = repository.join("mine");
    assert_eq!(
        folders(&own.home()).unwrap(),
        [folder.clone(), mine.clone()]
    );
    stays(&own, &mine, "Git could not find its repository");
    own.git_in(&mine, &["init", "-q"]);
    stays(&own, &mine, "does not list it as a worktree");
    let aside = own.path().join("aside");
    std::fs::rename(own.worktrees(), &aside).unwrap();
    std::os::unix::fs::symlink(&aside, own.worktrees()).unwrap();
    assert_eq!(folders(&own.home()).unwrap(), [""; 0].map(PathBuf::from));
    assert!(other.join("a.txt").exists());
}

#[test]
fn looking_runs_no_program_of_the_repository() {
    let own = Repository::new();
    let folder = own.open("fix").unwrap();
    let (program, mark) = own.marks("cleaned");
    // The file has another time now, so Git reads it, through the filter if it can.
    std::fs::write(folder.join("a.txt"), "one\n").unwrap();
    own.git(&["config", "filter.own.clean", &format!("{program}; cat")]);
    stays(&own, &folder, "filter.own.clean");
    own.git(&["config", "--unset", "filter.own.clean"]);
    own.git(&["config", "core.fsmonitor", &program]);
    own.git(&["config", "hook.own.command", &program]);
    own.git(&["config", "hook.own.event", "reference-transaction"]);
    let spare = look(&own.home(), &folder).unwrap();
    spare.remove().unwrap();
    spare.delete_branch("fix").unwrap();
    assert!(!mark.exists(), "a program ran");
}

#[test]
fn git_forgets_only_skels_worktrees_that_are_gone() {
    let own = Repository::new();
    let other = own.path().join("other");
    own.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "other",
        other.to_str().unwrap(),
    ]);
    let gone = own.open("gone").unwrap();
    let lone = own.open("lone").unwrap();
    own.open("there").unwrap();
    own.git_in(&lone, &["checkout", "-q", "--detach"]);
    own.git_in(&lone, &["commit", "-q", "--allow-empty", "-m", "lone"]);
    for folder in [&other, &gone, &lone] {
        std::fs::remove_dir_all(folder).unwrap();
    }
    let found = missing(&own.home(), &own.work()).unwrap();
    let names: Vec<_> = found
        .iter()
        .map(|(folder, spare)| (folder, spare.is_ok()))
        .collect();
    assert_eq!(names, [(&gone, true), (&lone, false)]);
    found[0].1.as_ref().unwrap().remove().unwrap();
    let left = missing(&own.home(), &own.work()).unwrap();
    assert_eq!(left.len(), 1);
    let entries = std::fs::read_dir(own.work().join(".git/worktrees")).unwrap();
    assert_eq!(entries.count(), 3);
    assert_eq!(missing(&own.home(), Path::new("/")).unwrap().len(), 0);
}
