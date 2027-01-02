//! Unit tests for Git worktree creation, branch name validation, and remote branch tracking (`worktree.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;

/// A repository with one commit, and a Skel home beside it.
pub struct Repository {
    root: tempfile::TempDir,
}

impl Repository {
    pub fn new() -> Self {
        let own = Self {
            root: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(own.work().join("sub")).unwrap();
        std::fs::create_dir(own.home()).unwrap();
        own.git(&["init", "-q", "-b", "main"]);
        // A commit would start it, and it goes on, with files of its own, after the commit is done.
        own.git(&["config", "maintenance.auto", "false"]);
        std::fs::write(own.work().join("a.txt"), "one\n").unwrap();
        std::fs::write(own.work().join("sub/b.txt"), "two\n").unwrap();
        std::fs::write(own.work().join(".gitattributes"), "*.txt filter=own\n").unwrap();
        own.git(&["add", "."]);
        own.git(&["commit", "-qm", "first"]);
        own
    }

    pub fn path(&self) -> PathBuf {
        self.root.path().canonicalize().unwrap()
    }

    pub fn work(&self) -> PathBuf {
        self.path().join("Work")
    }

    pub fn home(&self) -> PathBuf {
        self.path().join(".skel")
    }

    pub fn git_in(&self, folder: &Path, args: &[&str]) {
        let git = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@localhost"])
            .args(args)
            .current_dir(folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&git.stderr);
        assert!(git.status.success(), "{args:?}: {said}");
    }

    pub fn git(&self, args: &[&str]) {
        self.git_in(&self.work(), args);
    }

    pub fn open(&self, branch: &str) -> anyhow::Result<PathBuf> {
        open(branch, &self.work(), &self.home(), true)
    }

    pub fn refused(&self, branch: &str, why: &str) {
        let error = format!("{:#}", self.open(branch).expect_err(branch));
        assert!(error.contains(why), "{branch}: {error}");
    }

    pub fn worktrees(&self) -> PathBuf {
        self.path().join(".skel-worktrees")
    }

    /// A program that leaves a mark, and whether it ran.
    pub fn marks(&self, name: &str) -> (String, PathBuf) {
        let mark = self.path().join(name);
        (format!("touch '{}'", mark.display()), mark)
    }
}

fn head(folder: &Path) -> String {
    at(folder).head().unwrap().unwrap()
}

#[test]
fn a_branch_gets_one_worktree_that_is_found_again() {
    let own = Repository::new();
    let made = own.open("feature/One").unwrap();
    assert!(made.starts_with(own.worktrees()), "{}", made.display());
    assert_eq!(head(&made), "refs/heads/feature/One");
    assert_eq!(
        std::fs::read_to_string(made.join("a.txt")).unwrap(),
        "one\n"
    );
    assert_eq!(own.open("feature/One").unwrap(), made);

    // From a folder of the project, and from another worktree.
    let sub = own.work().join("sub");
    let found = open("feature/One", &sub, &own.home(), true).unwrap();
    assert_eq!(found, made.join("sub"));
    let back = open("main", &found, &own.home(), true).unwrap();
    assert_eq!(back, sub);
    // The branch here is where the person is already.
    assert_eq!(open("main", &sub, &own.home(), true).unwrap(), sub);

    own.git(&["branch", "old"]);
    assert_eq!(head(&own.open("old").unwrap()), "refs/heads/old");
    let error = open("none", &own.work(), &own.home(), false).unwrap_err();
    assert!(error.to_string().contains("no worktree has none"));
    // A folder that the other branch lacks.
    let lone = own.work().join("lone");
    std::fs::create_dir(&lone).unwrap();
    assert_eq!(
        open("old", &lone, &own.home(), true).unwrap(),
        own.open("old").unwrap()
    );
}

#[test]
fn branches_that_look_alike_get_folders_of_their_own() {
    let home = Path::new("/h/.skel");
    let common = Path::new("/w/Work/.git");
    let of = |branch: &str| place(home, common, branch).unwrap();
    assert!(of("fix").ends_with("fix"));
    assert!(of("fix").starts_with("/h/.skel-worktrees"));
    let long = "x".repeat(61);
    let alike = ["a/b", "a-b", "A-b", "a_b", "dự/án", "...x", "x", &long];
    let places: BTreeSet<PathBuf> = alike.iter().map(|branch| of(branch)).collect();
    assert_eq!(places.len(), alike.len(), "{places:?}");
    let other = place(home, Path::new("/v/Work/.git"), "fix").unwrap();
    assert_ne!(other, of("fix"));
}

#[test]
fn what_names_no_branch_is_refused() {
    let own = Repository::new();
    for name in [
        "",
        "-b",
        "--force",
        "a..b",
        "a b",
        "x.lock",
        "HEAD",
        "@",
        "@{-1}",
        "refs/heads/x",
    ] {
        own.refused(name, "is not a valid branch name");
    }
    assert!(!own.worktrees().exists());
    // The message depends on whether anything above the test's folder has a `.git`.
    assert!(open("x", &own.path(), &own.home(), true).is_err());
    assert!(!own.worktrees().exists());
}

#[test]
fn a_remotes_branch_is_followed() {
    let own = Repository::new();
    own.git(&["branch", "shared"]);
    let clone = own.path().join("clone");
    let source = own.work();
    own.git(&[
        "clone",
        "-q",
        source.to_str().unwrap(),
        clone.to_str().unwrap(),
    ]);
    let made = open("shared", &clone, &own.home(), true).unwrap();
    let follows = at(&made)
        .ask(&["rev-parse", "--abbrev-ref", "@{upstream}"])
        .unwrap();
    assert_eq!(follows.as_deref(), Some(&b"origin/shared\n"[..]));

    own.git(&["branch", "both"]);
    own.git_in(
        &clone,
        &["remote", "add", "team/up", source.to_str().unwrap()],
    );
    own.git_in(&clone, &["fetch", "-q", "--all"]);
    let error = open("both", &clone, &own.home(), true).unwrap_err();
    assert!(error.to_string().contains("origin and team/up"), "{error}");
}

#[test]
fn the_repository_runs_no_program() {
    let own = Repository::new();
    let (hook, hooked) = own.marks("hooked");
    let script = own.work().join(".git/hooks/post-checkout");
    std::fs::create_dir_all(script.parent().unwrap()).unwrap();
    std::fs::write(&script, format!("#!/bin/sh\n{hook}\n")).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&script, mode).unwrap();
    own.git(&["config", "hook.a=b.command", &hook]);
    own.git(&["config", "hook.a=b.event", "post-checkout"]);
    own.git(&["config", "core.fsmonitor", &hook]);
    own.open("quiet").unwrap();
    assert!(!hooked.exists(), "a hook ran");

    // The same checkout by hand runs a filter, so the test would notice one.
    own.git(&["config", "hook.a=b.enabled", "false"]);
    own.git(&["config", "core.fsmonitor", "false"]);
    std::fs::remove_file(&script).unwrap();
    let (filter, filtered) = own.marks("filtered");
    let filter = format!("{filter}; cat");
    for (at, setting) in ["filter.own.smudge", "filter.own.process"]
        .iter()
        .enumerate()
    {
        own.git(&["config", setting, &filter]);
        own.refused(&format!("filtered{at}"), "worktree add --no-track -b");
        own.refused(&format!("filtered{at}"), setting);
        assert!(!filtered.exists(), "{setting} ran");
        own.git(&["config", "--unset", setting]);
    }
    own.git(&["config", "filter.own.smudge", &filter]);
    let by_hand = own.path().join("by hand");
    own.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "by-hand",
        by_hand.to_str().unwrap(),
    ]);
    assert!(filtered.exists());
    // A worktree that exists needs no checkout.
    assert_eq!(own.open("by-hand").unwrap(), by_hand);
    own.git(&["config", "filter.own.smudge", "cat"]);
    own.open("harmless").unwrap();
    own.git(&["config", "--unset", "filter.own.smudge"]);

    // One that only the new worktree would read.
    let include = own.path().join("include");
    std::fs::write(
        &include,
        format!("[filter \"own\"]\nsmudge = \"{filter}\"\n"),
    )
    .unwrap();
    std::fs::remove_file(&filtered).unwrap();
    let include = include.to_str().unwrap();
    own.git(&["config", "includeIf.onbranch:sly.path", include]);
    own.refused("sly", "includeif.onbranch:sly.path");
    own.git(&["config", "--unset", "includeIf.onbranch:sly.path"]);
    own.git(&["config", "include.path", include]);
    own.refused("sly", "filter.own.smudge");
    assert!(!filtered.exists());
}

#[test]
fn a_worktree_that_is_only_listed_is_refused() {
    let own = Repository::new();
    // The repository's own files say where its worktrees are, and can name any folder.
    let victim = own.path().join("victim");
    std::fs::create_dir(&victim).unwrap();
    own.git_in(&victim, &["init", "-q", "-b", "sly"]);
    let entry = own.work().join(".git/worktrees/sly");
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::write(entry.join("gitdir"), format!("{}/.git\n", victim.display())).unwrap();
    std::fs::write(entry.join("commondir"), "../..\n").unwrap();
    std::fs::write(entry.join("HEAD"), "ref: refs/heads/sly\n").unwrap();
    own.refused("sly", "but it is not one");

    let gone = own.open("gone").unwrap();
    std::fs::remove_dir_all(&gone).unwrap();
    own.refused("gone", "worktree prune");
    own.git(&["worktree", "lock", gone.to_str().unwrap()]);
    own.refused("gone", "worktree remove -f -f");
    let place = place(&own.home(), &own.work().join(".git"), "taken").unwrap();
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(place.join("mine"), "").unwrap();
    own.refused("taken", "already exists");
    // As on a disk where file names have no case.
    own.git(&["config", "core.ignoreCase", "true"]);
    own.refused("Main", "called main here");
    assert!(place.join("mine").exists());
}

#[test]
fn a_hook_whose_name_cannot_be_read_stops_the_checkout() {
    use std::io::Write;
    let own = Repository::new();
    let (hook, hooked) = own.marks("hooked");
    let config = std::fs::OpenOptions::new()
        .append(true)
        .open(own.work().join(".git/config"));
    let rest = format!("command = \"{hook}\"\nevent = post-checkout\n");
    let setting = [&b"[hook \"\xff\"]\n"[..], rest.as_bytes()];
    config.unwrap().write_all(&setting.concat()).unwrap();
    own.refused("sly", "not UTF-8");
    assert!(!hooked.exists());
}

#[test]
fn a_filter_that_fetches_takes_no_program_from_the_repository() {
    let own = Repository::new();
    // On its own it is only for when the person fetches or pushes.
    own.git(&["config", "core.sshCommand", "ssh -i key"]);
    own.open("quiet").unwrap();
    own.git(&["config", "extensions.worktreeConfig", "true"]);
    let mut git = at(Path::new("/"));
    let work = own.work();
    git.at = &work;
    git.settings
        .push(("filter.lfs.process".into(), "git-lfs filter-process".into()));
    let error = programs(&git, PROGRAMS).unwrap_err().to_string();
    assert!(error.contains("core.sshcommand"), "{error}");
}

#[test]
fn a_folder_cannot_send_skel_to_another_repository() {
    let own = Repository::new();
    let evil = own.path().join("evil");
    std::fs::create_dir_all(evil.join(".git")).unwrap();
    let common = format!("{}\n", own.work().join(".git").display());
    std::fs::write(evil.join(".git/commondir"), common).unwrap();
    std::fs::write(evil.join(".git/HEAD"), "ref: refs/heads/zz\n").unwrap();
    for branch in ["main", "new"] {
        let error = open(branch, &evil, &own.home(), true).unwrap_err();
        assert!(error.to_string().contains("not its own"), "{error}");
    }
    assert!(!own.worktrees().exists());
}

#[test]
fn a_bare_repository_with_worktrees_works() {
    let own = Repository::new();
    let project = own.path().join("project");
    std::fs::create_dir(&project).unwrap();
    let source = own.work();
    own.git_in(
        &project,
        &["clone", "-q", "--bare", source.to_str().unwrap(), ".bare"],
    );
    let bare = project.join(".bare");
    own.git_in(&bare, &["worktree", "add", "-q", "../main", "main"]);
    let main = project.join("main");
    assert_eq!(open("main", &main, &own.home(), true).unwrap(), main);
    let made = open("fix", &main, &own.home(), true).unwrap();
    assert!(made.starts_with(own.worktrees()), "{}", made.display());
    assert_eq!(open("fix", &main, &own.home(), true).unwrap(), made);
}

#[test]
fn a_home_in_the_repository_is_no_place_for_worktrees() {
    let own = Repository::new();
    let home = own.work().join(".skel");
    std::fs::create_dir(&home).unwrap();
    let error = open("x", &own.work(), &home, true).unwrap_err();
    assert!(error.to_string().contains("move SKEL_HOME"), "{error}");
}

#[test]
fn a_session_gets_a_branch_that_nobody_has() {
    let own = Repository::new();
    let name = |words: &str| fresh(words, &own.work()).unwrap();
    assert_eq!(
        name("Fix the *failing* test,\nplease"),
        "skel/fix-the-failing-test-please"
    );
    assert_eq!(name("../../.. -f @{-1}"), "skel/f-1");
    assert_eq!(name("ự 🦀"), "skel/session");
    assert!(name(&"word ".repeat(50)).len() <= NAMED + 5);
    // The name of another one, of one below it and of a remote's is not taken.
    own.git(&["branch", "skel/Fix-it"]);
    own.git(&["branch", "skel/below/x"]);
    own.git(&["update-ref", "refs/remotes/origin/skel/far", "HEAD"]);
    assert_eq!(name("fix it"), "skel/fix-it-2");
    assert_eq!(name("below"), "skel/below-2");
    assert_eq!(name("far"), "skel/far-2");
    let folder = own.open(&name("fix it")).unwrap();
    assert_ne!(folder, own.work());
    assert_eq!(name("fix it"), "skel/fix-it-3");
    // Where one is called skel, none can be in it.
    let other = Repository::new();
    other.git(&["branch", "skel"]);
    assert_eq!(fresh("a", &other.work()).unwrap(), "skel-a");
    assert_eq!(fresh("a", &other.home()).unwrap(), "skel/a");
}

#[test]
fn git_is_killed_once_nobody_waits_for_it() {
    let say = |words: &str| {
        let mut own = Command::new("sh");
        own.args(["-c", words]);
        own
    };
    let stop = AtomicBool::new(false);
    let told = watched(say("echo out; echo err >&2; exit 3"), Some(&stop), None).unwrap();
    assert_eq!(told.status.code(), Some(3));
    assert_eq!(
        (&told.stdout[..], &told.stderr[..]),
        (&b"out\n"[..], &b"err\n"[..])
    );
    // What comes after the limit is not waited for.
    let told = watched(say("yes"), Some(&stop), Some(1000)).unwrap();
    assert_eq!(told.stdout.len(), 1000);
    let began = std::time::Instant::now();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(200));
            stop.store(true, Ordering::SeqCst);
        });
        assert!(watched(say("exec sleep 60"), Some(&stop), None).is_err());
    });
    assert!(watched(say("exec sleep 60"), Some(&stop), None).is_err());
    assert!(began.elapsed() < Duration::from_secs(20));
}
