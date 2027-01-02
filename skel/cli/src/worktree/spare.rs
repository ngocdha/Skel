//! The worktrees that Skel made: which of them can go without a loss, and how one goes.
//!
//! Git does the removing and is never forced, so it refuses a worktree with changes itself. It
//! would take one whose commits no branch has, and one it was told to see no changes in. Those are
//! found here.

use std::ffi::OsStr;
use std::fs::File;
use std::fs::TryLockError;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;

use super::CLEANS;
use super::Git;
use super::at;
use super::beside;
use super::is_placed;
use super::main;
use super::path;
use super::place;
use super::programs;

/// A worktree with nothing in it that the repository lacks, but for what Git ignores.
#[derive(Debug)]
pub struct Spare {
    pub folder: PathBuf,
    /// The branch it has checked out, without `refs/heads/`.
    pub branch: Option<String>,
    /// The commit it is at.
    pub commit: String,
    /// The files and folders in it that Git ignores, which go with it.
    pub ignored: usize,
    /// Git's folder for it, while it is there.
    own: Option<PathBuf>,
    common: PathBuf,
    /// What turns off the hooks that the repository's configuration names.
    hooks: Vec<(String, String)>,
}

/// The folders where Skel puts worktrees, whatever is in them now.
pub fn folders(home: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = vec![];
    for repository in inside(&beside(home)?)? {
        found.extend(inside(&repository)?);
    }
    found.sort();
    Ok(found)
}

/// The folders in `folder`. A link is none, whether it is in there or is `folder` itself.
fn inside(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = vec![];
    if folder.symlink_metadata().is_ok_and(|own| own.is_dir()) {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                found.push(entry.path());
            }
        }
    }
    Ok(found)
}

/// The worktree at `folder`, one of [`folders`]. Fails with why it has to stay.
pub fn look(home: &Path, folder: &Path) -> anyhow::Result<Spare> {
    let mut git = at(folder);
    let (Some(common), Some(top)) = (git.common()?, git.top()?) else {
        anyhow::bail!("Git could not find its repository, which may have been deleted or moved");
    };
    ensure!(
        top == folder && folder.join(".git").is_file() && git.belongs(&top, &common)?,
        "its repository does not list it as a worktree"
    );
    ensure!(
        is_placed(home, &common, folder)?,
        "it is not where Skel creates worktrees for its repository"
    );
    let hooks = programs(&git, CLEANS)?;
    git.settings.extend(hooks.iter().cloned());
    let own = git.own()?.context("Git could not find its own folder")?;
    ensure!(
        !own.join("locked").exists(),
        "it is locked with git worktree lock"
    );
    // What is set aside there, such as by `git rebase --autostash`, is in no status.
    ensure!(
        !AT_WORK.iter().any(|name| own.join(name).exists()),
        "Git is in the middle of something there, such as a rebase or a merge"
    );
    ensure!(!is_held(&own), HELD);

    let listed = git
        .ask(&["ls-files", "-z", "--stage"])?
        .context("Git could not list its files")?;
    ensure!(
        !listed
            .split(|b| *b == 0)
            .any(|file| file.starts_with(b"160000 ")),
        "it has submodules, and Git does not remove such a worktree"
    );
    // The tag of a file that Git was told to take as unchanged is a small letter, and that of one
    // it was told to leave out of the checkout is `S`.
    let tagged = git
        .ask(&["ls-files", "-z", "-v"])?
        .context("Git could not list its files")?;
    let unseen = tagged.split(|b| *b == 0).any(|file| match file {
        [tag, b' ', name @ ..] if tag.is_ascii_lowercase() || *tag == b'S' => {
            folder.join(path(name)).symlink_metadata().is_ok()
        }
        _ => false,
    });
    ensure!(!unseen, "Git is set to ignore changes in some of its files");
    let status = git
        .ask(&[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=normal",
            "--ignored=traditional",
            "--ignore-submodules=all",
        ])?
        .context("Git could not check it for changes")?;
    let (ignored, changed): (Vec<&[u8]>, Vec<&[u8]>) = status
        .split(|b| *b == 0)
        .filter(|file| !file.is_empty())
        .partition(|file| file.starts_with(b"!! "));
    ensure!(changed.is_empty(), "it has uncommitted changes or files");
    // Git does not name each of those, and not all of the folders that it ignores.
    if let Some(inner) = repository_in(folder) {
        let inner = inner.strip_prefix(folder).unwrap_or(&inner);
        anyhow::bail!(
            "another repository or worktree is in it, at {}",
            inner.display()
        );
    }

    let commit = git.ask(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
    let commit = commit.context("it has no commit yet")?;
    let commit = String::from_utf8_lossy(&commit).trim_end().to_string();
    let branch = git.head()?;
    ensure!(on_a_branch(&git, &commit)?, "{}", unreachable(&commit));
    Ok(Spare {
        folder: folder.into(),
        branch: branch.and_then(|name| Some(name.strip_prefix("refs/heads/")?.to_string())),
        commit,
        ignored: ignored.len(),
        own: Some(own),
        common,
        hooks,
    })
}

/// What Git keeps in the folder of a worktree while it has not finished something.
const AT_WORK: [&str; 7] = [
    "rebase-merge",
    "rebase-apply",
    "sequencer",
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
];
const HELD: &str = "Skel is running in it";
/// The file in Git's folder for a worktree that a Skel holds while it works there. It may have saved no
/// session yet that says so.
const LOCK: &str = "skel.lock";

/// Says that this process works in the worktree that `folder` is in, for as long as the file is kept.
/// Fails if the worktree is being removed. `None` outside [`folders`], where nothing is.
pub fn hold(home: &Path, folder: &Path) -> anyhow::Result<Option<File>> {
    let (Ok(folder), Ok(all)) = (folder.canonicalize(), folders(home)) else {
        return Ok(None);
    };
    let Some(top) = all.iter().find(|top| folder.starts_with(top)) else {
        return Ok(None);
    };
    let git = at(top);
    let (Some(own), Some(common)) = (git.own()?, git.common()?) else {
        return Ok(None);
    };
    // One that lost its `.git` can be in a repository of the person's.
    if own == common {
        return Ok(None);
    }
    // Where it cannot be made, Git could not remove the worktree either.
    let Ok(file) = lock_file(&own) else {
        return Ok(None);
    };
    // Whoever only looks has it for a moment.
    let free = tries(|| !matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)));
    ensure!(free, "the worktree is being removed");
    Ok(Some(file))
}

fn lock_file(own: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    options.read(true).write(true).create(true).truncate(false);
    options.open(own.join(LOCK))
}

fn is_held(own: &Path) -> bool {
    File::open(own.join(LOCK)).is_ok_and(|file| !takes(&file))
}

/// Takes the lock for whoever has `file`, unless another one holds it.
fn takes(file: &File) -> bool {
    tries(|| !matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

/// A program that is just being started has a copy of every open file until it runs, so that one try for
/// a lock is not enough.
fn tries(mut own: impl FnMut() -> bool) -> bool {
    (0..10).any(|nth| {
        if nth > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        own()
    })
}

/// A repository or a worktree below `top`, which is one itself. No link is followed.
fn repository_in(top: &Path) -> Option<PathBuf> {
    let mut left = vec![top.to_path_buf()];
    while let Some(folder) = left.pop() {
        let has = |name: &str| folder.join(name).symlink_metadata().is_ok();
        if folder != top && (has(".git") || has("HEAD") && has("objects") && has("refs")) {
            return Some(folder);
        }
        left.extend(inside(&folder).unwrap_or_default());
    }
    None
}

fn unreachable(commit: &str) -> String {
    format!("its commit {commit} is on no local branch")
}

fn on_a_branch(git: &Git<'_>, commit: &str) -> anyhow::Result<bool> {
    let contains = format!("--contains={commit}");
    let found = git.ask(&["for-each-ref", "--count=1", &contains, "refs/heads"])?;
    Ok(found.is_some_and(|found| !found.is_empty()))
}

/// The worktrees of the repository that `from` is in which Skel made and whose folder is gone, each
/// as [`look`] would say it. `git worktree prune` would forget those of other places too, such as
/// one on a disk that is not there now.
pub fn missing(home: &Path, from: &Path) -> anyhow::Result<Vec<(PathBuf, anyhow::Result<Spare>)>> {
    // As for a new one, Git is not started where there is no repository.
    if !from.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(vec![]);
    }
    let git = at(from);
    let Some(common) = git.common()? else {
        return Ok(vec![]);
    };
    let own = place(home, &common, "x")?;
    let listed = git.ask(&["worktree", "list", "--porcelain", "-z"])?;
    let listed = listed.unwrap_or_default();
    let mut found = vec![];
    // Each attribute ends in a NUL, and each worktree in an empty one.
    for one in listed
        .split(|b| *b == 0)
        .collect::<Vec<_>>()
        .split(|line| line.is_empty())
    {
        let of = |name: &[u8]| one.iter().find_map(|line| line.strip_prefix(name));
        let (Some(folder), Some(commit)) = (of(b"worktree "), of(b"HEAD ")) else {
            continue;
        };
        let folder = path(folder);
        let gone = folder
            .symlink_metadata()
            .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound);
        if !gone || folder.parent() != own.parent() || of(b"locked").is_some() {
            continue;
        }
        let commit = String::from_utf8_lossy(commit).into_owned();
        let spare = || {
            ensure!(on_a_branch(&git, &commit)?, "{}", unreachable(&commit));
            Ok(Spare {
                folder: folder.clone(),
                // Its folder went some other way, so what it had is not Skel's to delete.
                branch: None,
                commit,
                ignored: 0,
                own: None,
                common: common.clone(),
                hooks: programs(&git, CLEANS)?,
            })
        };
        let spare = spare();
        found.push((folder, spare));
    }
    Ok(found)
}

impl Spare {
    /// The repository, as the person knows it.
    pub fn repository(&self) -> &Path {
        main(&self.common)
    }

    /// Removes the worktree. Git looks for changes once more and then refuses.
    pub fn remove(&self) -> anyhow::Result<()> {
        // Whoever wants to work there meanwhile is told. The file goes with the worktree.
        let held = self.own.as_ref().map(|own| lock_file(own)).transpose()?;
        ensure!(held.as_ref().is_none_or(takes), HELD);
        let done = self.run(&["worktree".as_ref(), "remove".as_ref(), self.folder.as_ref()]);
        if self.own.is_some() && !self.folder.join(".git").exists() && self.folder.exists() {
            done.context("only a part of it could be removed")?;
        } else {
            done?;
        }
        // Those of the repository and of the home, once they are empty.
        for around in self.folder.ancestors().skip(1).take(2) {
            if std::fs::remove_dir(around).is_err() {
                break;
            }
        }
        Ok(())
    }

    /// Deletes the branch it had. Git refuses one that is not merged.
    pub fn delete_branch(&self, branch: &str) -> anyhow::Result<()> {
        let args = [
            "for-each-ref",
            "--format=%(symref:lstrip=3)",
            "refs/remotes",
        ];
        let heads = at(&self.common).ask(&args)?.unwrap_or_default();
        let heads = String::from_utf8_lossy(&heads).into_owned();
        ensure!(
            !matches!(branch, "main" | "master") && !heads.lines().any(|head| head == branch),
            "it is the repository's main branch"
        );
        self.run(&["branch", "-d", "--", branch].map(OsStr::new))
    }

    fn run(&self, args: &[&OsStr]) -> anyhow::Result<()> {
        let mut git = at(&self.common);
        git.settings.extend(self.hooks.iter().cloned());
        // Git's own look for changes has to see new files too, whatever the person set.
        git.settings
            .push(("status.showUntrackedFiles".into(), "normal".into()));
        let output = git.run(args)?;
        // What follows the first line is how to force it.
        let why = String::from_utf8_lossy(&output.stderr);
        let why = why.lines().next().unwrap_or("Git failed");
        let why = ["error: ", "fatal: "]
            .iter()
            .fold(why, |why, kind| why.trim_start_matches(kind));
        ensure!(output.status.success(), "{why}");
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "spare_tests.rs"]
mod tests;
