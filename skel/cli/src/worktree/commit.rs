//! A commit of what the person was shown in the desktop window, and going to another branch.
//!
//! Git makes the commit from the files as they were taken, elsewhere, and only its objects and the name
//! of the branch go into the repository. So a file that changes meanwhile changes nothing of it. It runs
//! no hook and no program that signs: any of them can be a file that a command of the session wrote. The
//! window says so where there are some. Nothing is pushed.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use skel_events::commit::Commit;
use skel_events::commit::Committed;
use skel_events::commit::Loose;
use skel_events::commit::Uncommitted;
use skel_events::one_row;

use super::CLEANS;
use super::Checkout;
use super::Git;
use super::PROGRAMS;
use super::alike;
use super::bring;
use super::bring::Wanted;
use super::brought;
use super::changes::Room;
use super::changes::Taken;
use super::changes::some;
use super::existing;
use super::files::Differs;
use super::files::Entry;
use super::files::LIST;
use super::files::listed;
use super::files::put;
use super::programs;
use super::quoted;
use super::review::Work;
use super::swap;
use super::swap::Found;

/// The most branches that are offered.
const BRANCHES: &str = "--count=100";
/// Hooks that a `git commit` of the person's own would run.
const HOOKS: [&str; 4] = [
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
];
/// What stands in the repository while something is under way that a plain commit would spoil.
const UNDER_WAY: [(&str, &str); 6] = [
    ("MERGE_HEAD", "a merge"),
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
    ("BISECT_LOG", "a bisect"),
];

/// What of `taken` is not committed below `folder`, and what there is to know before it is.
pub fn look(
    taken: &Taken<'_>,
    folder: &Path,
    whole: impl Fn(&Path) -> PathBuf,
) -> anyhow::Result<Uncommitted> {
    let own = &taken.checkout;
    let git = own.git(&own.top);
    let Some(head) = bring::commit(&git)? else {
        return Ok(Uncommitted {
            blocked: Some("This repository has no commit yet. Make the first one yourself".into()),
            ..Uncommitted::default()
        });
    };
    let files = differ(taken, folder, &head)?.into_iter().map(|own| Loose {
        path: whole(&own.name),
        digest: digest(own.is.as_ref()),
    });
    let branch = bring::branch(&git)?;
    let listed = git.say(&[
        "for-each-ref",
        BRANCHES,
        "--sort=-committerdate",
        "--format=%(refname:lstrip=2)",
        "refs/heads",
    ])?;
    let listed = String::from_utf8_lossy(&listed).into_owned();
    let others = listed.lines().filter(|own| branch.as_deref() != Some(*own));
    Ok(Uncommitted {
        files: files.collect(),
        author: author(&git)?,
        notes: notes(own, &git)?,
        blocked: blocked(own, &git)?,
        branches: others.map(String::from).collect(),
        branch,
        head,
    })
}

/// The files below `folder` that are not as `head` has them. A repository in there is not told.
fn differ(taken: &Taken<'_>, folder: &Path, head: &str) -> anyhow::Result<Vec<Differs>> {
    let args = [&["diff-index", "--cached"], &LIST[..], &[head, "--", "."]];
    let mut all = listed(&taken.git(folder).say(&args.concat())?)?;
    all.retain(|own| !own.both().any(Entry::is_repository));
    Ok(all)
}

/// Names what a file is.
fn digest(own: Option<&Entry>) -> String {
    own.map_or("gone".into(), |own| format!("{:o} {}", own.mode, own.id))
}

/// Why nothing can be committed or switched now.
fn blocked(own: &Checkout, git: &Git<'_>) -> anyhow::Result<Option<String>> {
    if !own.is_known() {
        return Ok(Some(format!(
            "The checkout {} and its repository do not refer to each other, so commit there yourself",
            own.top.display()
        )));
    }
    let under_way = UNDER_WAY
        .iter()
        .find(|(name, _)| own.own.join(name).symlink_metadata().is_ok());
    if let Some((_, what)) = under_way {
        return Ok(Some(format!(
            "This checkout is in the middle of {what}. Finish it yourself first"
        )));
    }
    if !git.say(&["ls-files", "--unmerged", "-z"])?.is_empty() {
        return Ok(Some("Some files have conflicts. Resolve them first".into()));
    }
    let locked = own.own.join("index.lock").symlink_metadata().is_ok();
    Ok(locked.then(|| {
        "Another Git command is running in this checkout. Try again when it is done".into()
    }))
}

fn setting(git: &Git<'_>, name: &str) -> anyhow::Result<Option<String>> {
    let said = git.ask(&["config", "--get", name])?;
    let said = said.map(|own| String::from_utf8_lossy(&own).trim().to_string());
    Ok(said.filter(|own| !own.is_empty()))
}

fn author(git: &Git<'_>) -> anyhow::Result<Option<String>> {
    // Without this Git makes an address up, of the names of the user and of this machine.
    let args = ["-c", "user.useConfigOnly=true", "var", "GIT_AUTHOR_IDENT"];
    let said = git.ask(&args)?.unwrap_or_default();
    let said = String::from_utf8_lossy(&said).into_owned();
    // The time follows.
    Ok(said.rfind('>').map(|end| said[..=end].to_string()))
}

/// What a commit of the person's own would do besides.
fn notes(own: &Checkout, git: &Git<'_>) -> anyhow::Result<Vec<String>> {
    let mut notes = vec![];
    let said = git.ask(&["config", "--null", "--get-all", "core.hooksPath"])?;
    let said = said.unwrap_or_default();
    let mut paths: Vec<&[u8]> = said.split(|b| *b == 0).filter(|p| !p.is_empty()).collect();
    // The last is Skel's own, which turns them off.
    paths.pop();
    let folder = match paths.last() {
        Some(path) => own.top.join(super::path(path)),
        None => own.common.join("hooks"),
    };
    let mut hooks: Vec<String> = HOOKS
        .iter()
        .filter(|name| folder.join(name).is_file())
        .map(ToString::to_string)
        .collect();
    // Git runs those that a configuration names too.
    let set = git.ask(&[
        "config",
        "--name-only",
        "--get-regexp",
        r"^hook\..*\.event$",
    ])?;
    if set.is_some_and(|set| !set.is_empty()) {
        hooks.push("those in your Git configuration".into());
    }
    if !hooks.is_empty() {
        notes.push(format!(
            "These hooks do not run: {}. Run their checks yourself, or commit in a terminal",
            hooks.join(", ")
        ));
    }
    let signs = git.ask(&["config", "--type=bool", "--get", "commit.gpgSign"])?;
    if signs.as_deref() == Some(b"true\n") {
        notes
            .push("The commit is not signed, although your Git configuration signs commits".into());
    }
    Ok(notes)
}

/// Commits what `wanted` names, just as it was shown, or changes nothing.
pub fn commit(work: &Work, wanted: &Commit) -> anyhow::Result<Committed> {
    ensure!(!wanted.files.is_empty(), "No file is selected");
    let message = wanted.message.trim();
    ensure!(!message.is_empty(), "A commit needs a message");
    ensure!(!message.contains('\0'), "The message is not plain text");
    let _lock = brought::lock(&work.home)?;
    let (taken, _) = work.take()?;
    let own = &taken.checkout;
    let git = own.git(&own.top);
    if let Some(why) = blocked(own, &git)? {
        bail!("{why}");
    }
    let hooks = programs(&git, CLEANS)?;
    let mut git = git;
    git.settings.extend(hooks.iter().cloned());
    stands(&git, &wanted.head, wanted.branch.as_deref())?;
    ensure!(
        author(&git)?.is_some(),
        "Git does not know who you are. Set it once: git config --global user.name \"Your Name\", \
         and user.email"
    );
    let branch = match (&wanted.fresh, &wanted.branch) {
        (Some(fresh), _) => {
            is_free(&git, fresh)?;
            fresh.clone()
        }
        (None, Some(branch)) => branch.clone(),
        (None, None) => bail!("This checkout is not on a branch. Name a new one for the commit"),
    };

    let folder = work.folder.canonicalize()?;
    let whole = whole(work, &taken)?;
    let now = differ(&taken, &folder, &wanted.head)?;
    let mut now: BTreeMap<PathBuf, Differs> =
        now.into_iter().map(|own| (whole(&own.name), own)).collect();
    let mut files = vec![];
    for loose in &wanted.files {
        let own = now.remove(&loose.path);
        let own = own.filter(|own| digest(own.is.as_ref()) == loose.digest);
        files.push(own.with_context(|| {
            let name = loose.path.file_name().unwrap_or_default();
            format!(
                "The file {} has changed since you looked at it. Look at it again, then commit",
                one_row(&name.to_string_lossy())
            )
        })?);
    }
    let files: Vec<_> = files
        .iter()
        .map(|own| (own.name.as_path(), own.is.as_ref()))
        .collect();

    // In an index of its own there is the last commit, and then these files.
    const NEXT: &str = "next";
    let room = &taken.room;
    let mut next = room.git(own, &own.top, NEXT);
    next.settings.extend(hooks);
    next.say(&["read-tree", &wanted.head])?;
    put(room, &next, &files)?;
    let tree = text(next.say(&["write-tree"])?);
    let args = [
        "commit-tree",
        "--no-gpg-sign",
        "-p",
        &wanted.head,
        "-F",
        "-",
        &tree,
    ];
    let message = format!("{message}\n");
    let new = text(next.say_with(&args, room.input(message.as_bytes())?)?);
    keep(room, &next, &git, &new, &wanted.head)?;

    let subject = message.lines().next().unwrap_or_default();
    let told = format!("commit: {subject}");
    let name = format!("refs/heads/{branch}");
    // Where the branch is at another commit by now, or is there already, this fails.
    let was = match wanted.fresh {
        Some(_) => "",
        None => wanted.head.as_str(),
    };
    git.say(&["update-ref", "-m", &told, &name, &new, was])
        .context("Nothing was committed")?;
    let mut note = None;
    if wanted.fresh.is_some()
        && let Err(why) = git.say(&["symbolic-ref", "-m", &told, "HEAD", &name])
    {
        note = Some(format!(
            "The commit is on {branch}, but the checkout could not switch to it: {why:#}"
        ));
    } else if let Err(why) = put(room, &git, &files) {
        note = Some(format!(
            "The commit was made, but Git's index could not be updated: {why:#}. Run: git reset"
        ));
    }
    let short = git.say(&["rev-parse", "--short", &new])?;
    Ok(Committed::Done {
        push: push(&git, own, &branch)?,
        branch,
        commit: text(short),
        files: files.len(),
        note,
    })
}

/// How a file is called where the session is, by its name from the top of the checkout on.
pub fn whole(work: &Work, taken: &Taken<'_>) -> anyhow::Result<impl Fn(&Path) -> PathBuf> {
    let folder = work.folder.canonicalize()?;
    let below = folder.strip_prefix(&taken.checkout.top)?.to_path_buf();
    let own = work.folder.clone();
    Ok(move |name: &Path| own.join(name.strip_prefix(&below).unwrap_or(name)))
}

fn text(said: Vec<u8>) -> String {
    String::from_utf8_lossy(&said).trim_end().to_string()
}

/// Fails unless the checkout is where the person saw it.
fn stands(git: &Git<'_>, head: &str, branch: Option<&str>) -> anyhow::Result<()> {
    ensure!(
        bring::commit(git)?.as_deref() == Some(head) && bring::branch(git)?.as_deref() == branch,
        "The branch has moved since you looked at it. Look at the changes again"
    );
    Ok(())
}

fn is_name(git: &Git<'_>, branch: &str) -> anyhow::Result<()> {
    let named = git.ask(&["check-ref-format", "--branch", branch])?;
    ensure!(
        named.is_some_and(|said| said.strip_suffix(b"\n") == Some(branch.as_bytes()))
            && !branch.starts_with("refs/")
            && !matches!(branch, "@" | "HEAD"),
        "{branch:?} cannot name a branch"
    );
    Ok(())
}

/// Fails unless a new branch can have this name.
fn is_free(git: &Git<'_>, branch: &str) -> anyhow::Result<()> {
    is_name(git, branch)?;
    let same = match git.has_ref(&format!("refs/heads/{branch}"))? {
        true => Some(branch.to_string()),
        false => alike(git, branch)?,
    };
    match same {
        Some(own) => bail!("A branch {own} already exists"),
        None => Ok(()),
    }
}

/// Puts the commit `new` and all that is new with it into the repository of `git`.
fn keep(
    room: &Room<'_>,
    next: &Git<'_>,
    git: &Git<'_>,
    new: &str,
    head: &str,
) -> anyhow::Result<()> {
    let pack = room.join("pack");
    let wanted = format!("{new}\n^{head}\n");
    let args = [
        "pack-objects".as_ref(),
        "--revs".as_ref(),
        "-q".as_ref(),
        pack.as_os_str(),
    ];
    let made = next.run_with(&args, room.input(wanted.as_bytes())?, None)?;
    let why = String::from_utf8_lossy(&made.stderr).trim().to_string();
    ensure!(made.status.success(), "git pack-objects failed: {why}");
    let mut file = pack.into_os_string();
    file.push(format!("-{}.pack", text(made.stdout)));
    let file: Stdio = File::open(file)
        .context("could not read the new objects")?
        .into();
    git.say_with(&["unpack-objects", "-q"], file)?;
    Ok(())
}

/// What the person types to push `branch`.
fn push(git: &Git<'_>, own: &Checkout, branch: &str) -> anyhow::Result<String> {
    let at = quoted(&own.top);
    let follows = setting(git, &format!("branch.{branch}.merge"))?;
    if follows.as_deref() == Some(&format!("refs/heads/{branch}")) {
        return Ok(format!("git -C {at} push"));
    }
    let remotes = text(git.ask(&["remote"])?.unwrap_or_default());
    let all: Vec<&str> = remotes.lines().collect();
    let to = match all.as_slice() {
        [one] => one,
        _ => "origin",
    };
    let words = format!("{} {}", skel_tui::quoted(to), skel_tui::quoted(branch));
    Ok(format!("git -C {at} push -u {words}"))
}

/// Takes the checkout to another branch that is there. What is not committed comes along, and nothing is
/// done where the branch has one of those files otherwise.
pub fn switch(work: &Work, head: &str, branch: &str) -> anyhow::Result<Committed> {
    let _lock = brought::lock(&work.home)?;
    let own = Checkout::around(&work.folder)?;
    let own = own.context("the session's folder is not in a Git checkout")?;
    let top = own.top.clone();
    let mut git = own.git(&top);
    if let Some(why) = blocked(&own, &git)? {
        bail!("{why}");
    }
    git.settings.extend(programs(&git, PROGRAMS)?);
    let was = bring::branch(&git)?;
    stands(&git, head, was.as_deref())?;
    is_name(&git, branch)?;
    let name = format!("refs/heads/{branch}");
    ensure!(git.has_ref(&name)?, "Could not find the branch {branch}");
    if let Some(there) = existing(&git, &name, (&own.common, &own.top))? {
        bail!("The branch {branch} is checked out in {}", there.display());
    }
    let to = text(git.say(&["rev-parse", "--verify", &format!("{name}^{{commit}}")])?);

    let room = Room::new(brought::room(&work.home)?, &own, None, Some(&*work.stop))?;
    let taken = Taken::of(own, &top, room)?;
    let own = &taken.checkout;
    let news = taken.between(&format!("{head}^{{tree}}"), &format!("{to}^{{tree}}"))?;
    let loose = differ(&taken, &top, head)?;
    let loose: BTreeMap<&Path, &Differs> =
        loose.iter().map(|own| (own.name.as_path(), own)).collect();
    // A folder can be where the branch has a file, or the other way round.
    let is_near = |name: &Path| {
        name.ancestors().any(|own| loose.contains_key(own))
            || loose.keys().any(|own| own.starts_with(name))
    };
    let mine: Vec<PathBuf> = news
        .iter()
        .filter(|own| is_near(&own.name))
        .map(|own| own.name.clone())
        .collect();
    ensure!(
        mine.is_empty(),
        "The branch {branch} has different versions of files that you have not committed: {}. Commit them \
         first",
        some(&mine)
    );
    let goes = news.iter().filter(|own| own.is.is_none());
    let goes: BTreeSet<PathBuf> = goes.map(|own| own.name.clone()).collect();
    let mut wanted = vec![];
    let mut way = vec![];
    for own in news {
        ensure!(
            !own.both().any(Entry::is_repository),
            "The folder {} is a Git repository of its own, so switch yourself: git -C {} switch {}",
            one_row(&own.name.to_string_lossy()),
            quoted(&top),
            skel_tui::quoted(branch)
        );
        let found = swap::look(&top, &own.name)?;
        // Git ignores what is there, or it has just come.
        let fits = match &found {
            Found::Nothing => own.was.is_none(),
            Found::File(_) => own.was.is_some(),
            Found::Behind(other) => own.was.is_none() && goes.contains(other),
            Found::Other => false,
        };
        if !fits {
            way.push(own.name.clone());
        }
        wanted.push(Wanted {
            name: own.name,
            found,
            before: own.was,
            after: own.is,
        });
    }
    ensure!(
        way.is_empty(),
        "These paths are in the way: {}. Move them first",
        some(&way)
    );
    let puts = bring::stage(&wanted, &taken, own)?;
    swap::all(&top, &own.common, &puts)
        .map_err(|why| swap::unless_lost(why, "The checkout was not switched"))?;
    let told = format!("checkout: moving to {branch}");
    let files: Vec<_> = wanted
        .iter()
        .map(|own| (own.name.as_path(), own.after.as_ref()))
        .collect();
    let moved = git
        .say(&["symbolic-ref", "-m", &told, "HEAD", &name])
        .map(drop)
        .and_then(|()| put(&taken.room, &git, &files));
    Ok(Committed::Switched {
        branch: branch.into(),
        files: files.len(),
        note: moved.err().map(|why| {
            format!(
                "The files are those of {branch}, but Git's own record could not be updated: \
                 {why:#}. Check git status"
            )
        }),
    })
}

#[cfg(test)]
#[path = "commit_tests.rs"]
mod tests;
