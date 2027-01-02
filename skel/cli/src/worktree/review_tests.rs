//! Unit tests for diff enumeration, subfolder paths, binary/large-file skipping, and Git review state (`worktree/review.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::time::SystemTime;

use skel_events::Edit;

use super::super::tests::Repository;
use super::*;

/// A session, in a worktree that Skel made for it unless its folder is said to be another one.
struct Session {
    own: Repository,
    folder: PathBuf,
    base: String,
}

fn git_says(folder: &Path, args: &[&str]) -> String {
    let git = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    let why = String::from_utf8_lossy(&git.stderr);
    assert!(git.status.success(), "{args:?}: {why}");
    String::from_utf8_lossy(&git.stdout).trim_end().to_string()
}

impl Session {
    fn new() -> Self {
        Self::of(Repository::new())
    }

    fn of(own: Repository) -> Self {
        let folder = own.open("skel/fix").unwrap();
        Self::at(own, folder)
    }

    fn at(own: Repository, folder: PathBuf) -> Self {
        let base = git_says(&folder, &["rev-parse", "HEAD"]);
        Self { own, folder, base }
    }

    fn work(&self) -> Work {
        Work {
            home: self.own.home(),
            folder: self.folder.clone(),
            base: self.base.clone(),
            stop: Arc::default(),
        }
    }

    fn compared(&self) -> Compared {
        let own = self.work().compared();
        assert_eq!(own.fault, None);
        own
    }

    fn apart(&self) -> Apart {
        self.compared()
            .apart
            .expect("it is in a worktree of Skel's")
    }

    /// Brings back what is there now. Returns how many files that changed, or why it was refused.
    fn bring(&self) -> Result<usize, String> {
        let apart = self.apart();
        let brought = self.work().bring(&apart.digest);
        match brought {
            Brought::Done { into, files } => {
                assert_eq!((into, apart.blocked), (self.own.work(), None));
                assert_eq!(files, apart.files, "the window said other");
                Ok(files)
            }
            Brought::Refused { why } => {
                assert_eq!(apart.blocked.as_ref(), Some(&why), "the window said other");
                assert_eq!(why.contains("nothing new"), apart.files == 0, "{why}");
                Err(why)
            }
        }
    }

    /// Nothing is written when it is refused, and nothing stays behind.
    fn refused(&self, why: &str) {
        let before = all(&self.own.work());
        let said = self.bring().expect_err(why);
        assert!(said.contains(why), "{said}");
        same(&all(&self.own.work()), &before);
    }

    fn write(&self, name: &str, text: &str) {
        write(&self.folder, name, text);
    }

    /// What the main checkout has under this name.
    fn there(&self, name: &str) -> Option<String> {
        let own = std::fs::read(self.own.work().join(name)).ok()?;
        Some(String::from_utf8_lossy(&own).into_owned())
    }

    /// How Git sees the main checkout.
    fn status(&self) -> Vec<String> {
        let args = ["status", "--porcelain", "--untracked-files=all"];
        git_says(&self.own.work(), &args)
            .lines()
            .map(String::from)
            .collect()
    }
}

/// A name that is no UTF-8. A disk on a Mac has none of these.
fn odd_name() -> &'static OsStr {
    OsStr::from_bytes(if cfg!(target_os = "macos") {
        b"bytes"
    } else {
        b"bytes \xff"
    })
}

/// Whoever is root reads and writes a file whatever its mode is.
fn is_root() -> bool {
    // SAFETY: it only says who this process runs as.
    unsafe { libc::geteuid() == 0 }
}

fn write(folder: &Path, name: &str, text: &str) {
    let file = folder.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// Lines from 1 to 20, with others in the place of some.
fn lines(others: &[(usize, &str)]) -> String {
    let line = |at: usize| {
        let other = others.iter().find(|(own, _)| *own == at);
        other.map_or(format!("{at}\n"), |(_, text)| format!("{text}\n"))
    };
    (1..=20).map(line).collect()
}

/// All there is in `folder`, Git's own files too: what each is, what it has, and since when.
fn all(folder: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>, SystemTime)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let own = path.symlink_metadata().unwrap();
            let what = match own.file_type() {
                kind if kind.is_dir() => vec![],
                kind if kind.is_symlink() => {
                    path.read_link().unwrap().as_os_str().as_bytes().into()
                }
                _ => std::fs::read(&path).unwrap_or_default(),
            };
            // That of a folder says that something was in it for a moment. An object of Git gets a new
            // one when Git finds that it has it already, so that nothing removes it meanwhile.
            let is_object = path.to_string_lossy().contains("/objects/");
            let time = match own.is_dir() || is_object {
                true => SystemTime::UNIX_EPOCH,
                false => own.modified().unwrap(),
            };
            found.insert(path.clone(), (own.permissions().mode(), what, time));
            if own.is_dir() {
                folders.push(path);
            }
        }
    }
    found
}

/// Fails with the names of what is not the same.
fn same<T: PartialEq>(now: &BTreeMap<PathBuf, T>, before: &BTreeMap<PathBuf, T>) {
    let names: std::collections::BTreeSet<_> = now.keys().chain(before.keys()).collect();
    let other: Vec<_> = names
        .into_iter()
        .filter(|own| now.get(*own) != before.get(*own))
        .collect();
    assert!(other.is_empty(), "not the same: {other:?}");
}

/// What is told of the file `name`.
fn edit<'a>(own: &'a Compared, folder: &Path, name: &str) -> &'a Edit {
    let path = folder.join(name);
    let mut changes = own.changes.iter().filter(|own| own.path == path);
    let change = changes
        .next()
        .unwrap_or_else(|| panic!("{name} is not told"));
    assert_eq!(changes.next(), None, "{name}");
    assert_eq!(change.moved_to, None);
    &change.edit
}

fn changed(text: &str) -> Edit {
    Edit::Changed(text.into())
}

#[test]
fn each_file_that_differs_is_told_once() {
    let own = Repository::new();
    let work = own.work();
    write(&work, ".gitignore", "*.log\n");
    write(&work, "gone", "x\ny\n");
    write(&work, "mode", "m\n");
    write(&work, "both", "m\n");
    write(&work, "kind", "k\n");
    write(&work, "end", "e");
    write(&work, "same", "s\n");
    write(&work, "long", &lines(&[]));
    std::fs::write(work.join("bin"), [0, 1, 2]).unwrap();
    std::fs::write(work.join("latin"), b"caf\xe9\n").unwrap();
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let session = Session::at(own, work.clone());
    let own = session.compared();
    assert_eq!((own.changes, own.untold), (vec![], vec![]));
    assert_eq!(own.apart, None, "it is the main checkout");

    // Committed, staged, and neither.
    write(&work, "a.txt", "uno\n");
    session.own.git(&["commit", "-qam", "more"]);
    write(&work, "sub/b.txt", "due\n");
    session.own.git(&["add", "."]);
    std::fs::remove_file(work.join("gone")).unwrap();
    let runs = |name: &str| {
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(work.join(name), mode).unwrap();
    };
    runs("mode");
    write(&work, "both", "n\n");
    runs("both");
    std::fs::remove_file(work.join("kind")).unwrap();
    symlink("a.txt", work.join("kind")).unwrap();
    write(&work, "end", "f");
    write(&work, "long", &lines(&[(2, "two"), (19, "nineteen")]));
    std::fs::write(work.join("bin"), [0, 1, 3]).unwrap();
    std::fs::write(work.join("latin"), b"caf\xe8\n").unwrap();
    write(&work, "empty", "");
    write(&work, "x.log", "ignored");
    // Lines that look like the beginning of a patch, and names that Git writes in quotes.
    let patch = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n";
    write(&work, "patch @@ -1 +1 @@", patch);
    write(&work, "sp ace/né\t\"q\"\n@@ x", "odd");
    let bytes = work.join(odd_name());
    std::fs::write(&bytes, "b\n").unwrap();
    std::fs::write(work.join("new.bin"), [b'x', 0]).unwrap();
    // A repository of its own, one that has no commit yet, and what nobody may read.
    for name in ["inner", "unborn"] {
        write(&work, &format!("{name}/x"), "x");
        session.own.git_in(&work.join(name), &["init", "-q"]);
    }
    session.own.git_in(&work.join("inner"), &["add", "."]);
    session
        .own
        .git_in(&work.join("inner"), &["commit", "-qm", "x"]);
    write(&work, "secret", "s");
    let closed = std::fs::Permissions::from_mode(0o000);
    std::fs::set_permissions(work.join("secret"), closed).unwrap();

    let own = session.compared();
    let of = |name: &str| edit(&own, &work, name).clone();
    assert_eq!(of("a.txt"), changed("@@ -1 +1 @@\n-one\n+uno\n"));
    assert_eq!(of("sub/b.txt"), changed("@@ -1 +1 @@\n-two\n+due\n"));
    assert_eq!(of("gone"), Edit::Removed("x\ny\n".into()));
    let mode = "old mode 100644\nnew mode 100755\n";
    assert_eq!(of("mode"), changed(mode));
    assert_eq!(of("both"), changed(&format!("{mode}@@ -1 +1 @@\n-m\n+n\n")));
    let no_end = "\\ No newline at end of file\n";
    let kind = "old mode 100644\nnew mode 120000\n--- a\n+++ b\n@@ -1,1 +1,1 @@\n-k\n+a.txt\n";
    assert_eq!(of("kind"), changed(&format!("{kind}{no_end}")));
    let end = format!("@@ -1 +1 @@\n-e\n{no_end}+f\n{no_end}");
    assert_eq!(of("end"), changed(&end));
    let Edit::Changed(long) = of("long") else {
        panic!("not changed");
    };
    assert_eq!(long.matches("\n@@ ").count() + 1, 2, "{long}");
    assert!(
        long.starts_with("@@ -1,5 +1,5 @@\n 1\n-2\n+two\n 3\n"),
        "{long}"
    );
    assert_eq!(
        of("latin"),
        changed("@@ -1 +1 @@\n-caf\u{fffd}\n+caf\u{fffd}\n")
    );
    assert_eq!(of("empty"), Edit::Added(String::new()));
    assert_eq!(of("patch @@ -1 +1 @@"), Edit::Added(patch.into()));
    assert_eq!(of("sp ace/né\t\"q\"\n@@ x"), Edit::Added("odd".into()));
    let odd = own.changes.iter().find(|own| own.path == bytes).unwrap();
    assert_eq!(odd.edit, Edit::Added("b\n".into()));
    assert_eq!(own.changes.len(), 13 + usize::from(is_root()), "{own:?}");
    let mut untold = vec!["bin", "inner", "new.bin", "secret", "unborn"];
    untold.retain(|name| *name != "secret" || !is_root());
    let untold: Vec<_> = untold.iter().map(|name| work.join(name)).collect();
    assert_eq!(own.untold, untold);
    let git = own.git.unwrap();
    assert_eq!((git.head.as_str(), git.staged), ("main", 1));
    assert!(git.changed > 5 && git.untracked > 5, "{git:?}");
}

#[test]
fn a_folder_below_the_top_is_told_by_its_own_name() {
    let own = Repository::new();
    // As a session that was opened through a link knows it.
    let link = own.path().join("link");
    symlink(own.work(), &link).unwrap();
    let session = Session::at(own, link.join("sub"));
    write(&session.own.work(), "a.txt", "outside\n");
    session.write("b.txt", "inside\n");
    session.write("new/c", "");
    let own = session.compared();
    let paths: Vec<_> = own.changes.iter().map(|own| own.path.clone()).collect();
    assert_eq!(
        paths,
        ["b.txt", "new/c"].map(|name| link.join("sub").join(name))
    );
}

#[test]
fn what_is_too_large_is_only_named() {
    let own = Repository::new();
    let large = "0123456789abcde\n".repeat(100_000);
    write(&own.work(), "large", &large);
    write(&own.work(), "other", &large);
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let work = own.work();
    let session = Session::at(own, work.clone());
    // A small change in a large file is one that a person can read.
    write(&work, "large", &large.replacen('0', "O", 1));
    write(&work, "other", &large.replace('0', "O"));
    write(&work, "new", &large);
    // Each fits by itself, and all of them do not.
    let part = "x".repeat(1 << 20);
    for at in 10..27 {
        write(&work, &format!("part{at}"), &part);
    }
    let own = session.compared();
    let Edit::Changed(lines) = edit(&own, &work, "large") else {
        panic!("not changed");
    };
    assert!(
        lines.contains("\n+O123456789abcde\n") && lines.len() < 200,
        "{lines}"
    );
    let named = ["new", "other", "part25", "part26"];
    assert_eq!(own.untold, named.map(|name| work.join(name)));
    let line = serde_json::to_vec(&own).unwrap().len();
    assert!(line < skel_events::window::MOST_DOWN, "{line}");
}

/// Git tells a change by the size and the time of a file, and looks closer at one that has the time at
/// which it looked last. A copy of its index has to keep that time.
#[test]
fn a_change_in_the_moment_that_git_looked_is_seen() {
    let own = Repository::new();
    let work = own.work();
    own.git(&["config", "core.trustctime", "false"]);
    let at_once = |name: &str| {
        let file = std::fs::File::options()
            .append(true)
            .open(work.join(name))
            .unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000))
            .unwrap();
    };
    at_once("a.txt");
    own.git(&["update-index", "--refresh"]);
    write(&work, "a.txt", "uno\n");
    at_once("a.txt");
    at_once(".git/index");
    let session = Session::at(own, work.clone());
    assert_eq!(session.compared().changes.len(), 1);
}

#[test]
fn a_session_cannot_hide_what_it_changed() {
    let session = Session::new();
    session.write(".gitattributes", "* -diff\n");
    session.write("a.txt", "uno\n");
    session.write("sub/.gitattributes", "* binary\n");
    session.write("sub/b.txt", "due\n");
    let own = session.compared();
    assert_eq!(own.untold, [""; 0].map(PathBuf::from));
    assert_eq!(own.changes.len(), 4);
}

#[test]
fn why_nothing_can_be_compared_is_said_in_words() {
    let session = Session::new();
    let fault = |work: Work| {
        let own = work.compared();
        let fault = own.fault.clone().unwrap();
        assert_eq!(
            own,
            Compared {
                fault: own.fault.clone(),
                ..Compared::default()
            }
        );
        fault
    };
    let other = |folder: PathBuf| Work {
        folder,
        ..session.work()
    };
    let lost = Work {
        base: "0".repeat(40),
        ..session.work()
    };
    assert!(fault(lost).contains("no longer has commit"));
    let folder = session.own.path().join("nowhere");
    assert!(fault(other(folder)).contains("folder no longer exists"));
    let outside = fault(other(session.own.home()));
    assert!(outside.contains("not in a Git checkout"), "{outside}");
    session.own.git(&["config", "filter.own.clean", "cat -A"]);
    let filter = fault(session.work());
    assert!(filter.contains("filter.own.clean"), "{filter}");
    let stopped = session.work();
    stopped
        .stop
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(stopped.compared().fault.is_some());
}

/// The repository, the person's index and the worktree stay as they were, and none of the programs that
/// their files name is started.
#[test]
fn looking_changes_nothing_and_starts_no_program() {
    let own = Repository::new();
    let inner = own.path().join("inner");
    own.git(&[
        "clone",
        "-q",
        own.work().to_str().unwrap(),
        inner.to_str().unwrap(),
    ]);
    let allow = ["-c", "protocol.file.allow=always"];
    let add = ["submodule", "add", "-q", inner.to_str().unwrap(), "part"];
    own.git(&[&allow[..], &add].concat());
    own.git(&["commit", "-qm", "with a part"]);
    let session = Session::of(own);
    let (program, mark) = session.own.marks("ran");
    // What a command of the session can do: the commit that is wanted there, in a repository of its own.
    let part = session.folder.join("part");
    std::fs::remove_dir_all(&part).unwrap();
    session.own.git(&[
        "clone",
        "-q",
        inner.to_str().unwrap(),
        part.to_str().unwrap(),
    ]);
    let program = format!("{program}; cat");
    for (name, value) in [("filter.x.clean", &program), ("core.fsmonitor", &program)] {
        session.own.git_in(&part, &["config", name, value]);
    }
    write(&part, ".git/info/attributes", "* filter=x\n");
    let touched = part.join("a.txt");
    let file = std::fs::File::options().append(true).open(touched).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH).unwrap();
    // And what the repository has set.
    for name in [
        "core.fsmonitor",
        "hook.x.command",
        "diff.external",
        "diff.x.textconv",
    ] {
        session.own.git(&["config", name, &program]);
    }
    session
        .own
        .git(&["config", "hook.x.event", "post-index-change"]);
    session.write(".gitattributes", "*.txt diff=x\n");
    session.write("a.txt", "uno\n");
    // Git writes another index for the lines of some, without those that are new.
    session.write("new.txt", "new\n");

    let folders = || [all(&session.own.work()), all(&session.folder)];
    let before = folders();
    let own = session.compared();
    assert_eq!(own.changes.len(), 3, "{own:?}");
    assert_eq!(own.apart.unwrap().blocked, None);
    assert!(!mark.exists(), "a program ran");
    let now = folders();
    same(&now[0], &before[0]);
    same(&now[1], &before[1]);
    // Nor does anything stay behind in the home.
    let left = std::fs::read_dir(session.own.home().join("brought")).unwrap();
    assert_eq!(left.count(), 0);
    // The same by hand starts it, so the test would notice.
    let index = session.own.path().join("index");
    let own = git_says(&session.folder, &["rev-parse", "--git-path", "index"]);
    std::fs::copy(session.folder.join(own), &index).unwrap();
    let by_hand = std::process::Command::new("git")
        .args(["-c", "core.fsmonitor=false", "add", "--all"])
        .env("GIT_INDEX_FILE", &index)
        .current_dir(&session.folder)
        .status();
    assert!(by_hand.unwrap().success() && mark.exists());
}

#[test]
fn work_comes_back_whole_and_once() {
    let own = Repository::new();
    let work = own.work();
    write(&work, "gone/deep/x", "x\n");
    write(&work, "stays/x", "x\n");
    write(&work, "stays/y", "y\n");
    write(&work, "run", "#!/bin/sh\n");
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let session = Session::of(own);
    let nothing = "nothing new";
    session.refused(nothing);

    // Committed there, staged there, and neither.
    session.write("a.txt", "uno\n");
    session
        .own
        .git_in(&session.folder, &["commit", "-qam", "uno"]);
    session.write("new/deep/file", "new");
    session.own.git_in(&session.folder, &["add", "."]);
    session.write("sub/b.txt", "due\n");
    std::fs::remove_dir_all(session.folder.join("gone")).unwrap();
    std::fs::remove_file(session.folder.join("stays/x")).unwrap();
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(session.folder.join("run"), mode).unwrap();
    std::fs::write(session.folder.join("bin"), [0, 159, 146, 150, 10, 13]).unwrap();
    session.write("né w\t\"x\"\n", "odd\n");
    let bytes = odd_name();
    std::fs::write(session.folder.join(bytes), "b\n").unwrap();
    symlink("/etc/passwd", session.folder.join("link")).unwrap();
    // The person works on something else meanwhile.
    write(&work, "mine", "mine");
    session.own.git(&["add", "mine"]);
    let git = all(&work.join(".git"));

    let apart = session.apart();
    assert_eq!(
        (&apart.into, apart.branch.as_deref()),
        (&work, Some("main"))
    );
    assert_eq!(session.bring(), Ok(10));
    same(&all(&work.join(".git")), &git);
    assert_eq!(session.there("a.txt").as_deref(), Some("uno\n"));
    assert_eq!(session.there("sub/b.txt").as_deref(), Some("due\n"));
    assert_eq!(session.there("new/deep/file").as_deref(), Some("new"));
    assert_eq!(session.there("né w\t\"x\"\n").as_deref(), Some("odd\n"));
    assert!(!work.join("gone").exists() && !work.join("stays/x").exists());
    assert!(work.join("stays/y").exists() && work.join(bytes).exists());
    let bin = std::fs::read(work.join("bin")).unwrap();
    assert_eq!(bin, [0, 159, 146, 150, 10, 13]);
    let run = work.join("run").metadata().unwrap().permissions().mode();
    assert_eq!(run & 0o111, 0o111);
    assert_eq!(
        work.join("link").read_link().unwrap(),
        Path::new("/etc/passwd")
    );
    assert!(session.status().contains(&"A  mine".to_string()));
    // What is there is what the worktree has, and nothing else came along.
    let files = |folder: &Path| -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
        let all = all(folder).into_iter();
        let own = all.map(|(path, (mode, what, _))| {
            (
                path.strip_prefix(folder).unwrap().to_path_buf(),
                (mode, what),
            )
        });
        own.filter(|(path, _)| !path.starts_with(".git") && path != Path::new("mine"))
            .collect()
    };
    same(&files(&work), &files(&session.folder));

    session.refused(nothing);
    session.write("a.txt", "eins\n");
    session.write("more", "more\n");
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("a.txt").as_deref(), Some("eins\n"));
    session.refused(nothing);
    // Once it is committed there it is no less there.
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "brought"]);
    session.refused(nothing);
    session.write("a.txt", "one\n");
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("a.txt").as_deref(), Some("one\n"));
}

#[test]
fn a_repository_with_longer_ids_is_like_any_other() {
    let own = Repository::new();
    let work = own.path().join("Long");
    std::fs::create_dir(&work).unwrap();
    own.git_in(
        &work,
        &["init", "-q", "-b", "main", "--object-format=sha256"],
    );
    write(&work, "a.txt", "one\n");
    write(&work, "gone", "x\n");
    own.git_in(&work, &["add", "."]);
    own.git_in(&work, &["commit", "-qm", "first"]);
    let folder = super::super::open("skel/fix", &work, &own.home(), true).unwrap();
    let session = Session::at(own, folder.clone());
    session.write("a.txt", "uno\n");
    session.write(".gitattributes", "* -diff\n");
    std::fs::remove_file(folder.join("gone")).unwrap();
    let own = session.compared();
    assert_eq!(
        edit(&own, &folder, "a.txt"),
        &changed("@@ -1 +1 @@\n-one\n+uno\n")
    );
    assert_eq!((own.changes.len(), own.untold.len()), (3, 0));
    let digest = own.apart.unwrap().digest;
    let brought = session.work().bring(&digest);
    assert_eq!(
        brought,
        Brought::Done {
            into: work.clone(),
            files: 3
        }
    );
    assert!(!work.join("gone").exists());
}

#[test]
fn what_git_says_is_cut_in_its_middle() {
    assert_eq!(said(&anyhow::anyhow!("\u{e4}h")), "\u{c4}h");
    let long = format!("git add failed: {}fatal: the end", "error: x\n".repeat(900));
    let text = said(&anyhow::anyhow!(long));
    assert!(text.starts_with("Git add failed: error: x") && text.ends_with("fatal: the end"));
    assert!(text.len() < 700);
}

#[test]
fn a_session_below_the_top_brings_the_whole_worktree() {
    let mut session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    session.folder = session.folder.join("sub");
    let own = session.compared();
    assert_eq!(own.changes.len(), 1, "only its folder is told");
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("a.txt").as_deref(), Some("uno\n"));
}

#[test]
fn only_a_worktree_that_skel_made_has_a_way_back() {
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
    let session = Session::at(own, other);
    session.write("a.txt", "uno\n");
    assert_eq!(session.compared().apart, None);
    let why = Brought::Refused {
        why: "This session is not in a worktree that Skel made".into(),
    };
    assert_eq!(session.work().bring(""), why);

    // A bare repository has no main checkout.
    let own = Repository::new();
    let bare = own.path().join("bare.git");
    let source = own.work();
    own.git(&[
        "clone",
        "-q",
        "--bare",
        source.to_str().unwrap(),
        bare.to_str().unwrap(),
    ]);
    let main = own.path().join("main");
    own.git_in(
        &bare,
        &["worktree", "add", "-q", main.to_str().unwrap(), "main"],
    );
    let folder = super::super::open("fix", &main, &own.home(), true).unwrap();
    let session = Session::at(own, folder);
    session.write("a.txt", "uno\n");
    assert_eq!(session.compared().apart, None);
}

#[test]
fn work_fits_a_branch_that_went_on() {
    let own = Repository::new();
    write(&own.work(), "long", &lines(&[]));
    write(&own.work(), "mode", "m\n");
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let session = Session::of(own);
    let work = session.own.work();
    session.write("long", &lines(&[(3, "three")]));
    let mode = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(session.folder.join("mode"), mode).unwrap();
    session.write("same", "the same\n");
    // Others changed the same files in other places, and one in the same way.
    write(&work, "long", &lines(&[(18, "eighteen")]));
    write(&work, "mode", "n\n");
    write(&work, "same", "the same\n");
    write(&work, "a.txt", "theirs\n");
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "went on"]);
    let apart = session.apart();
    assert_eq!(session.bring(), Ok(2));
    let both = lines(&[(3, "three"), (18, "eighteen")]);
    assert_eq!(session.there("long"), Some(both));
    assert_eq!(session.there("mode").as_deref(), Some("n\n"));
    let mode = work.join("mode").metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o111, 0o111);
    assert_eq!(session.there("a.txt").as_deref(), Some("theirs\n"));

    // What Skel wrote there is known again, though it is not what the worktree has.
    session.write("long", &lines(&[(3, "three"), (4, "four")]));
    assert_ne!(session.apart().digest, apart.digest);
    assert_eq!(session.bring(), Ok(1));
    let all = lines(&[(3, "three"), (4, "four"), (18, "eighteen")]);
    assert_eq!(session.there("long"), Some(all));

    // The worktree can have what the branch has by now, too.
    session.own.git(&["commit", "-qam", "brought"]);
    session.own.git_in(&session.folder, &["add", "."]);
    session
        .own
        .git_in(&session.folder, &["commit", "-qm", "work"]);
    session
        .own
        .git_in(&session.folder, &["merge", "-q", "-Xtheirs", "main"]);
    session.refused("nothing new");
    session.write(
        "long",
        &lines(&[(3, "three"), (4, "vier"), (18, "eighteen")]),
    );
    assert_eq!(session.bring(), Ok(1));
}

#[test]
fn a_change_in_the_same_place_is_left_to_the_person() {
    let session = Session::new();
    let work = session.own.work();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    session.write("new", "new\n");
    write(&work, "a.txt", "eins\n");
    session.own.git(&["commit", "-qam", "theirs"]);
    session.refused(&format!(
        "the same lines: a.txt. Commit the work in its worktree, then merge it yourself: git -C {} merge \
         skel/fix",
        work.display()
    ));
    // They do what they are told to, and from then on it goes by itself again.
    session.own.git_in(&session.folder, &["add", "."]);
    session
        .own
        .git_in(&session.folder, &["commit", "-qm", "work"]);
    session.own.git(&["merge", "-q", "-Xours", "skel/fix"]);
    session.refused("nothing new");
    session.write("sub/b.txt", "tre\n");
    assert_eq!(session.bring(), Ok(1));

    let session = Session::new();
    let work = session.own.work();
    session.write("a.txt", "uno\n");
    session.write("new", "new\n");
    // One side removed what the other changed, and both have a new file with this name.
    session.own.git(&["rm", "-q", "a.txt"]);
    write(&work, "new", "another\n");
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "theirs"]);
    session.refused("the same lines: a.txt and new.");
}

#[test]
fn a_worktree_that_was_brought_up_to_date_fits_again() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    write(&session.own.work(), "a.txt", "eins\n");
    write(&session.own.work(), "theirs", "theirs\n");
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "theirs"]);
    session.refused("the same lines: a.txt.");
    // The session merges the branch, and says there how the two go together.
    session
        .own
        .git_in(&session.folder, &["commit", "-qam", "work"]);
    session
        .own
        .git_in(&session.folder, &["merge", "-q", "-s", "ours", "main"]);
    session.write("a.txt", "uno, eins\n");
    session.write("theirs", "theirs\n");
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("a.txt").as_deref(), Some("uno, eins\n"));
    assert_eq!(session.there("theirs").as_deref(), Some("theirs\n"));
}

#[test]
fn a_commit_that_was_taken_over_alone_is_known_again() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    session
        .own
        .git_in(&session.folder, &["commit", "-qam", "work"]);
    // As the button of a website does it.
    session.own.git(&["merge", "-q", "--squash", "skel/fix"]);
    session.refused("nothing new");
    session.write("a.txt", "eins\n");
    session.refused("not committed: a.txt.");
    session.own.git(&["commit", "-qm", "all in one"]);
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("a.txt").as_deref(), Some("eins\n"));
}

#[test]
fn work_of_the_persons_own_is_never_written_over() {
    let session = Session::new();
    let work = session.own.work();
    write(&work, ".git/info/exclude", "ignored\n");
    session.write("a.txt", "uno\n");
    session.write("fine", "fine\n");
    let restore = || {
        session.own.git(&["reset", "-q", "--hard"]);
        session.own.git(&["clean", "-qfdx"]);
    };
    let not_committed = "not committed: a.txt. Commit or stash them first";
    write(&work, "a.txt", "mine\n");
    session.refused(not_committed);
    // Git does not look at it any more, and so says that nothing changed.
    session
        .own
        .git(&["update-index", "--assume-unchanged", "a.txt"]);
    session.refused(not_committed);
    session
        .own
        .git(&["update-index", "--no-assume-unchanged", "a.txt"]);
    session.own.git(&["add", "a.txt"]);
    session.refused(not_committed);
    // Staged only: the file itself is as it was.
    write(&work, "a.txt", "one\n");
    session.refused(not_committed);
    restore();
    std::fs::remove_file(work.join("a.txt")).unwrap();
    session.refused(not_committed);
    restore();

    let in_the_way = ": notes. Move them first";
    session.write("notes", "theirs\n");
    write(&work, "notes", "mine\n");
    session.refused(in_the_way);
    std::fs::remove_file(session.folder.join("notes")).unwrap();
    // `git add` leaves it out in the worktree, unless it is forced to take it.
    session.write("ignored", "theirs\n");
    session
        .own
        .git_in(&session.folder, &["add", "-f", "ignored"]);
    write(&work, "ignored", "mine\n");
    session.refused("in the way");
    session
        .own
        .git_in(&session.folder, &["rm", "-qf", "ignored"]);
    // A folder where the file would be, and a file where the folder would be.
    session.write("place", "file\n");
    write(&work, "place/mine", "mine\n");
    session.refused(": place. Move them first");
    std::fs::remove_file(session.folder.join("place")).unwrap();
    session.write("other/file", "file\n");
    write(&work, "other", "mine\n");
    session.refused(": other. Move them first");
    let _ = std::fs::remove_dir_all(session.folder.join("other"));
    // What is the same on both sides is no reason.
    write(&work, "a.txt", "uno\n");
    assert_eq!(session.bring(), Ok(1));

    for at in 0..5 {
        session.write(&format!("many{at}"), "theirs\n");
        write(&work, &format!("many{at}"), "mine\n");
    }
    session.refused(": many0, many1, many2 and 2 more. Move them first");
}

#[test]
fn what_the_person_did_with_it_since_is_kept() {
    let own = Repository::new();
    write(&own.work(), "long", &lines(&[]));
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let session = Session::of(own);
    let work = session.own.work();
    session.write("long", &lines(&[(3, "three")]));
    session.write("a.txt", "uno\n");
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(3));

    // They work on in a file that has nothing new.
    write(&work, "a.txt", "uno, but better\n");
    session.write("more", "more\n");
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("a.txt").as_deref(), Some("uno, but better\n"));
    // And in one that has.
    session.write("a.txt", "due\n");
    session.refused("not committed: a.txt.");
    session.write("a.txt", "uno\n");
    write(&work, "long", &lines(&[(3, "drei"), (18, "eighteen")]));
    session.write("long", &lines(&[(3, "three"), (10, "ten")]));
    session.refused("not committed: long.");
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "with changes"]);
    assert_eq!(session.bring(), Ok(1));
    let all = lines(&[(3, "drei"), (10, "ten"), (18, "eighteen")]);
    assert_eq!(session.there("long"), Some(all));
    assert_eq!(session.there("a.txt").as_deref(), Some("uno, but better\n"));

    // They take one file back, which then stays so until the session works on it again.
    session.own.git(&["commit", "-qam", "ten"]);
    session.write("sub/b.txt", "due\n");
    session.write("long", &lines(&[(3, "three"), (10, "ten"), (11, "eleven")]));
    assert_eq!(session.bring(), Ok(2));
    session.own.git(&["checkout", "sub/b.txt"]);
    session.refused("nothing new");
    session.write("more", "still more\n");
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("sub/b.txt").as_deref(), Some("two\n"));
    session.write("sub/b.txt", "due\ntre\n");
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("sub/b.txt").as_deref(), Some("due\ntre\n"));
}

#[test]
fn work_that_was_taken_back_is_new_again() {
    let session = Session::new();
    let work = session.own.work();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(3));
    session.write("a.txt", "eins\n");
    assert_eq!(session.bring(), Ok(1));
    // New files stay behind when a person does this.
    session.own.git(&["checkout", "."]);
    assert_eq!(session.status(), ["?? new"]);
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("a.txt").as_deref(), Some("eins\n"));
    session.own.git(&["reset", "-q", "--hard"]);
    session.own.git(&["clean", "-qfd"]);
    assert_eq!(session.bring(), Ok(3));

    // Only the last time is taken back, as the one before is committed.
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "brought"]);
    session.write("a.txt", "zwei\n");
    session.write("more", "more\n");
    assert_eq!(session.bring(), Ok(2));
    session.own.git(&["reset", "-q", "--hard"]);
    session.own.git(&["clean", "-qfd"]);
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("a.txt").as_deref(), Some("zwei\n"));

    // On a branch that never had it all of it is new, and where it is it is not.
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "brought again"]);
    session
        .own
        .git(&["checkout", "-q", "-b", "older", "HEAD~2"]);
    write(&work, "sub/b.txt", "two\nfor the older branch\n");
    session.own.git(&["commit", "-qam", "older"]);
    write(&work, "a.txt", "one\n");
    session.refused("the same lines: sub/b.txt.");
    session.own.git(&["checkout", "-q", "HEAD~1"]);
    assert_eq!(session.apart().branch, None);
    assert_eq!(session.bring(), Ok(4));
    session.own.git(&["reset", "-q", "--hard"]);
    session.own.git(&["clean", "-qfd"]);
    session.own.git(&["checkout", "-q", "main"]);
    session.refused("nothing new");
}

#[test]
fn a_yes_is_for_the_work_that_was_shown() {
    let session = Session::new();
    let changed = |digest: &str| {
        let before = all(&session.own.work());
        let Brought::Refused { why } = session.work().bring(digest) else {
            panic!("it was brought back");
        };
        assert!(why.contains("changed since you looked at it"), "{why}");
        same(&all(&session.own.work()), &before);
    };
    session.write("a.txt", "uno\n");
    let shown = session.apart().digest;
    assert_eq!(session.apart().digest, shown, "nothing changed");
    changed("");
    changed(&shown.replace(|c: char| c.is_ascii_digit(), "a"));
    session.write("a.txt", "due\n");
    changed(&shown);
    session.write("a.txt", "uno\n");
    std::fs::rename(
        session.folder.join("sub/b.txt"),
        session.folder.join("sub/c.txt"),
    )
    .unwrap();
    changed(&shown);
    std::fs::rename(
        session.folder.join("sub/c.txt"),
        session.folder.join("sub/b.txt"),
    )
    .unwrap();
    session.own.git(&["checkout", "-q", "-b", "another"]);
    changed(&shown);
    session.own.git(&["checkout", "-q", "main"]);
    // What others do on the branch makes no other work of it.
    session
        .own
        .git(&["commit", "-q", "--allow-empty", "-m", "more"]);
    assert_eq!(session.apart().digest, shown);
    assert_eq!(
        session.work().bring(&shown),
        Brought::Done {
            into: session.own.work(),
            files: 1
        }
    );
    // Said twice, as by a double click.
    let Brought::Refused { why } = session.work().bring(&shown) else {
        panic!("it was brought back twice");
    };
    assert!(why.contains("nothing new"), "{why}");
}

#[test]
fn a_link_leads_nothing_out_of_the_checkout() {
    let session = Session::new();
    let work = session.own.work();
    let outside = session.own.path().join("outside");
    write(&outside, "x", "outside\n");
    symlink(&outside, work.join("way")).unwrap();
    symlink(outside.join("x"), work.join("file")).unwrap();
    session.own.git(&["add", "."]);
    session.own.git(&["commit", "-qm", "links"]);
    session.write("way/x", "inside\n");
    session.refused(": way. Move them first");
    std::fs::remove_dir_all(session.folder.join("way")).unwrap();
    // The link itself is another file by now, and what it leads to is not.
    session.write("file", "inside\n");
    session.refused("the same lines: file.");
    std::fs::remove_file(session.folder.join("file")).unwrap();

    // One that comes back with the work, and then a folder in its place.
    symlink(&outside, session.folder.join("late")).unwrap();
    assert_eq!(session.bring(), Ok(1));
    std::fs::remove_file(session.folder.join("late")).unwrap();
    session.write("late/x", "inside\n");
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("late/x").as_deref(), Some("inside\n"));
    assert!(!work.join("late").is_symlink());
    // And the other way round, where the folder goes with what is in it.
    std::fs::remove_dir_all(session.folder.join("late")).unwrap();
    session.write("late", "a file\n");
    write(&work, "late/mine", "mine\n");
    session.refused(": late. Move them first");
    std::fs::remove_file(work.join("late/mine")).unwrap();
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("late").as_deref(), Some("a file\n"));
    assert_eq!(
        std::fs::read_to_string(outside.join("x")).unwrap(),
        "outside\n"
    );
}

#[test]
fn if_one_file_cannot_be_written_none_is() {
    if is_root() {
        return;
    }
    let session = Session::new();
    let work = session.own.work();
    session.write("a.txt", "uno\n");
    session.write("new/deep/x", "x\n");
    std::fs::remove_file(session.folder.join(".gitattributes")).unwrap();
    session.write("sub/b.txt", "due\n");
    let closed = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(work.join("sub"), mode).unwrap();
    };
    closed(0o555);
    let before = all(&work);
    let digest = session.apart().digest;
    let Brought::Refused { why } = session.work().bring(&digest) else {
        panic!("it was brought back");
    };
    assert!(
        why.contains("Nothing was applied: sub/b.txt: Permission denied"),
        "{why}"
    );
    same(&all(&work), &before);
    closed(0o755);
    // Nothing of that try counts for the next one.
    assert_eq!(session.bring(), Ok(4));
}

#[test]
fn what_a_crash_left_half_written_is_finished_the_next_time() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(3));
    // As if Skel had been killed when it had written one of them.
    let folders = std::fs::read_dir(session.own.home().join("brought")).unwrap();
    let mut records = folders.map(|own| own.unwrap().path().join("record.json"));
    let record = records.find(|own| own.exists()).unwrap();
    let text = std::fs::read_to_string(&record).unwrap();
    std::fs::write(&record, text.replace("\"done\":true", "\"done\":false")).unwrap();
    session.own.git(&["checkout", "sub/b.txt"]);
    std::fs::remove_file(session.own.work().join("new")).unwrap();
    session.write("a.txt", "eins\n");
    assert_eq!(session.bring(), Ok(3));
    assert_eq!(session.there("a.txt").as_deref(), Some("eins\n"));
    assert_eq!(session.there("sub/b.txt").as_deref(), Some("due\n"));
    // Without its record what Skel wrote is taken for the person's own.
    std::fs::write(&record, "{").unwrap();
    session.write("a.txt", "zwei\n");
    session.refused("not committed: a.txt.");
}

#[test]
fn what_cannot_be_brought_back_is_named() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    let inner = session.folder.join("inner");
    std::fs::create_dir(&inner).unwrap();
    session.own.git_in(&inner, &["init", "-q"]);
    session.refused("cannot read these files in the worktree: inner");
    session
        .own
        .git_in(&inner, &["commit", "-q", "--allow-empty", "-m", "x"]);
    session.refused("Git repository inside the worktree: inner");
    std::fs::remove_dir_all(&inner).unwrap();
    for name in ["secret", "closed/x"].iter().filter(|_| !is_root()) {
        session.write(name, "s");
        let own = session.folder.join(name.trim_end_matches("/x"));
        let mode = |mode| std::fs::set_permissions(&own, std::fs::Permissions::from_mode(mode));
        mode(0o000).unwrap();
        session.refused(&format!("the worktree: {}", name.trim_end_matches("/x")));
        mode(0o700).unwrap();
        std::fs::remove_file(session.folder.join(name)).unwrap();
    }

    // A program that the repository names would make other files of them.
    let (program, mark) = session.own.marks("ran");
    let program = format!("{program}; cat");
    session.own.git(&["config", "filter.own.smudge", &program]);
    session.refused(
        "Skel cannot write there: this repository's own Git configuration sets filter.own.smudge",
    );
    session.own.git(&["config", "--unset", "filter.own.smudge"]);
    session.own.git(&["config", "core.fsmonitor", &program]);
    session.own.git(&["config", "hook.x.command", &program]);
    session
        .own
        .git(&["config", "hook.x.event", "post-checkout"]);
    assert_eq!(session.bring(), Ok(1));
    assert!(!mark.exists(), "a program ran");
}

#[test]
fn lines_end_as_they_would_in_the_checkout() {
    let own = Repository::new();
    write(&own.work(), ".gitattributes", "*.bat text eol=crlf\n");
    write(&own.work(), "old.bat", "a\r\nb\r\n");
    own.git(&["add", "."]);
    own.git(&["commit", "-qm", "base"]);
    let session = Session::of(own);
    session.write("old.bat", "a\r\nc\r\n");
    session.write("new.bat", "n\n");
    session.write("new.cmd", "n\n");
    // The rule for this one comes with the work.
    session.write(
        ".gitattributes",
        "*.bat text eol=crlf\n*.cmd text eol=crlf\n",
    );
    assert_eq!(session.bring(), Ok(4));
    assert_eq!(session.there("old.bat").as_deref(), Some("a\r\nc\r\n"));
    assert_eq!(session.there("new.bat").as_deref(), Some("n\r\n"));
    assert_eq!(session.there("new.cmd").as_deref(), Some("n\r\n"));
    session.refused("nothing new");
}

#[test]
fn a_worktree_that_is_gone_is_forgotten() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    assert_eq!(session.bring(), Ok(1));
    let kept = || {
        let entries = std::fs::read_dir(session.own.home().join("brought")).unwrap();
        entries
            .filter(|own| own.as_ref().unwrap().path().is_dir())
            .count()
    };
    assert_eq!(kept(), 1);
    brought::forget(&session.own.home());
    assert_eq!(kept(), 1);
    std::fs::remove_dir_all(&session.folder).unwrap();
    brought::forget(&session.own.home());
    assert_eq!(kept(), 0);
}

/// What was brought says less of what is still there than it seems, once a file came and went.
#[test]
fn a_file_that_came_and_went_tells_nothing_of_the_rest() {
    let takes_back = |session: &Session, new_ones: bool| {
        session.own.git(&["reset", "-q", "--hard"]);
        if new_ones {
            session.own.git(&["clean", "-qfd"]);
        }
    };
    // It is gone on both sides, though all was taken back.
    let session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(2));
    std::fs::remove_file(session.folder.join("new")).unwrap();
    assert_eq!(session.bring(), Ok(1));
    takes_back(&session, true);
    session.write("sub/b.txt", "due\n");
    assert_eq!(session.bring(), Ok(2));

    // It went first, and what came later is not what the person has again.
    let session = Session::new();
    std::fs::remove_file(session.folder.join("a.txt")).unwrap();
    assert_eq!(session.bring(), Ok(1));
    session.write("a.txt", "another\n");
    session.write("sub/b.txt", "due\n");
    assert_eq!(session.bring(), Ok(2));
    takes_back(&session, false);
    session.write("a.txt", "yet another\n");
    assert_eq!(session.bring(), Ok(2));

    // The last time brought a new file alone, which stays when what Git knows is taken back.
    let session = Session::new();
    session.write("a.txt", "uno\n");
    assert_eq!(session.bring(), Ok(1));
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(1));
    takes_back(&session, false);
    assert_eq!(session.bring(), Ok(1));
    assert_eq!(session.there("a.txt").as_deref(), Some("uno\n"));
    // And it goes when the session removes it, whatever became of the rest.
    takes_back(&session, false);
    std::fs::remove_file(session.folder.join("new")).unwrap();
    assert_eq!(session.bring(), Ok(2));
    assert_eq!(session.there("new"), None);
}

#[test]
fn a_file_that_the_person_removed_is_not_one_that_skel_removed_before() {
    let session = Session::new();
    std::fs::remove_file(session.folder.join("a.txt")).unwrap();
    assert_eq!(session.bring(), Ok(1));
    session.write("a.txt", "uno\n");
    session.write("sub/b.txt", "due\n");
    assert_eq!(session.bring(), Ok(2));
    session.own.git(&["commit", "-qam", "brought"]);
    std::fs::remove_file(session.own.work().join("a.txt")).unwrap();
    session.write("a.txt", "due\n");
    session.refused("not committed: a.txt.");
}

#[test]
fn many_times_are_remembered_as_fewer() {
    let session = Session::new();
    session.write("a.txt", "uno\n");
    session.write("new", "new\n");
    assert_eq!(session.bring(), Ok(2));
    for at in 0..20 {
        session.write("sub/b.txt", &format!("{at}\n"));
        assert_eq!(session.bring(), Ok(1));
    }
    // What was written long ago is no less Skel's.
    session.write("a.txt", "due\n");
    std::fs::remove_file(session.folder.join("new")).unwrap();
    assert_eq!(session.bring(), Ok(2));
    session.own.git(&["checkout", "."]);
    assert_eq!(session.bring(), Ok(2));
}

/// The working files and what is in them.
fn files(folder: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let files = all(folder).into_iter().filter(|(path, own)| {
        let below = path.strip_prefix(folder).unwrap();
        !below.starts_with(".git") && own.0 & 0o040000 == 0
    });
    let files = files.map(|(path, own)| {
        let name = path.strip_prefix(folder).unwrap().to_path_buf();
        (name, (own.0, own.1))
    });
    files.collect()
}

/// A session and a person who do things in an order that nobody thought of. The plain tests above were
/// not enough: five of them are here because such games went wrong.
#[test]
fn in_any_order_nothing_of_the_persons_own_is_lost() {
    const NAMES: [&str; 5] = ["a.txt", "sub/b.txt", "long", "new", "sub/new"];
    let play = |seed: u64| {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut dice = |sides: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % sides as u64) as usize
        };
        let own = Repository::new();
        write(&own.work(), "long", &lines(&[]));
        own.git(&["add", "."]);
        own.git(&["commit", "-qm", "base"]);
        let session = Session::of(own);
        let work = session.own.work();
        let known = |name: &Path, from: &str| {
            let mut git = std::process::Command::new("git");
            let own = git.args(["cat-file", "blob", &format!("{from}:{}", name.display())]);
            let own = own.current_dir(&work).output().unwrap();
            own.status.success().then_some(own.stdout)
        };
        let mut wrote: BTreeMap<PathBuf, Option<(u32, Vec<u8>)>> = BTreeMap::new();
        // The person did nothing of their own, but for taking all back.
        let (mut alone, mut in_part) = (true, false);
        let mut told = vec![format!("game {seed}")];
        for _ in 0..30 {
            let (step, name, line) = (dice(13), NAMES[dice(NAMES.len())], dice(20));
            let (folder, who) = match step {
                5 => (&work, "person"),
                _ => (&session.folder, "session"),
            };
            match step {
                0..=5 if line == 0 => {
                    let _ = std::fs::remove_file(folder.join(name));
                    told.push(format!("{who} removes {name}"));
                }
                0..=5 => {
                    let text = std::fs::read_to_string(folder.join(name));
                    let text = text.unwrap_or_else(|_| lines(&[]));
                    let mut text: Vec<String> = text.lines().map(String::from).collect();
                    let at = line % text.len();
                    text[at] = format!("{who} {}", dice(1000));
                    write(folder, name, &(text.join("\n") + "\n"));
                    told.push(format!("{who} changes line {at} of {name}"));
                }
                6 | 7 => {
                    let folder = if step == 6 { &work } else { &session.folder };
                    session.own.git_in(folder, &["add", "--all"]);
                    session
                        .own
                        .git_in(folder, &["commit", "-q", "--allow-empty", "-m", "x"]);
                    alone &= step == 7 || !in_part;
                    told.push(format!("commit {step}"));
                }
                8 => {
                    session.own.git(&["reset", "-q", "--hard"]);
                    in_part = line % 2 == 0;
                    if !in_part {
                        session.own.git(&["clean", "-qfd"]);
                    }
                    told.push(format!("person takes it back, in part: {in_part}"));
                }
                _ => {
                    let before = files(&work);
                    let git = all(&work.join(".git"));
                    let is_clean = |name: &Path| {
                        let now = before.get(name).map(|own| own.1.clone());
                        now == known(name, "HEAD") && now == known(name, "")
                    };
                    let clean = NAMES.map(|name| is_clean(Path::new(name)));
                    let brought = session.bring();
                    told.push(format!("{brought:?}"));
                    let now = files(&work);
                    same(&all(&work.join(".git")), &git);
                    let mut changed = 0;
                    for (name, clean) in NAMES.iter().zip(clean) {
                        let name = Path::new(name);
                        let (was, is) = (before.get(name).cloned(), now.get(name).cloned());
                        if was != is {
                            changed += 1;
                            assert!(
                                clean || wrote.get(name) == Some(&was),
                                "{name:?}: {told:#?}"
                            );
                            wrote.insert(name.into(), is);
                        }
                    }
                    let nothing = |own: &Result<usize, String>| {
                        own.as_ref().is_err_and(|why| why.contains("nothing new"))
                    };
                    assert_eq!(changed, brought.clone().unwrap_or(0), "{told:#?}");
                    assert!(brought.is_err() || nothing(&session.bring()), "{told:#?}");
                    in_part &= brought.is_err();
                    if alone {
                        assert!(brought.is_ok() || nothing(&brought), "{told:#?}");
                        assert!(in_part || now == files(&session.folder), "{told:#?}");
                    }
                }
            }
            alone &= step != 5;
        }
    };
    std::thread::scope(|scope| {
        for seed in 1..=8 {
            scope.spawn(move || play(seed));
        }
    });
}
