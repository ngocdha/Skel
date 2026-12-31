//! `--worktree BRANCH`: the Git worktree that has the branch checked out, made when there is none.
//!
//! A worktree stays until the person deletes it or asks for `skel sessions prune --apply`, which
//! removes one of Skel's own place when nothing would be lost with it (see [`spare`]). The desktop
//! window can bring its work back into the main checkout (see `bring`). Making one
//! checks files out, for which Git can run hooks and filter programs that the repository's own
//! configuration names. The hooks are turned off. A filter changes what the files hold, so rather
//! than check them out wrong Skel stops and says how to make the worktree by hand. The person's own
//! configuration is theirs.
//!
//! Choosing between an existing and a new branch follows
//! [herdr](https://github.com/herdrdev/herdr) at `fc0f99a`, which also gave the idea.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;

use crate::terminal::complain;

#[cfg(unix)]
pub mod back;
#[cfg(unix)]
mod bring;
#[cfg(unix)]
pub mod brought;
pub mod changes;
#[cfg(unix)]
mod commit;
#[cfg(unix)]
mod files;
#[cfg(unix)]
pub mod review;
pub mod spare;
#[cfg(unix)]
mod swap;
/// Takes back what a turn did to a file.
mod undo;

/// Variables that point Git at another repository or change what it reads, as `git rev-parse
/// --local-env-vars` lists them. A Git alias or a hook that starts Skel sets some. Of those only
/// `GIT_CONFIG_COUNT` stays, to which Skel's own settings are added.
const REDIRECTS: [&str; 18] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_ATTR_SOURCE",
    "GIT_COMMON_DIR",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_NAMESPACE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_QUARANTINE_PATH",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];
/// The settings that name a program a checkout may run, or a file that may do so.
const PROGRAMS: &str = r"^(filter\..*\.(smudge|process)|includeif\..*\.path|include\.path|hook\..*\.command|lfs\.(extension|customtransfer)\..*|lfs\.standalonetransferagent|credential\.(.*\.)?helper|core\.(sshcommand|askpass))$";
/// The settings that name a program Git may run to compare a checkout with what it has saved, or a
/// file that may do so.
const CLEANS: &str =
    r"^(filter\..*\.(clean|process)|includeif\..*\.path|include\.path|hook\..*\.command)$";
/// Those of `PROGRAMS` that only a filter which fetches, such as Git LFS, makes use of.
const FETCHES: [&str; 3] = ["credential.", "core.sshcommand", "core.askpass"];
/// How often it is looked at whether Git has to stop.
const LOOKS: Duration = Duration::from_millis(50);
/// The folder in the home for what is brought back from worktrees: see [`brought`].
pub const BROUGHT: &str = "brought";

/// Git in one folder of the repository.
struct Git<'a> {
    at: &'a Path,
    /// Settings that override every file's.
    settings: Vec<(String, String)>,
    /// Variables set for it, among them some of `REDIRECTS`.
    vars: Vec<(&'static str, OsString)>,
    /// It is killed once this is set.
    stop: Option<&'a AtomicBool>,
}

impl Git<'_> {
    fn run(&self, args: &[&OsStr]) -> anyhow::Result<Output> {
        self.run_with(args, Stdio::null(), None)
    }

    /// The same with something to read. With `most`, no more of what it prints is taken than that.
    fn run_with(&self, args: &[&OsStr], input: Stdio, most: Option<u64>) -> anyhow::Result<Output> {
        let mut git = Command::new("git");
        git.arg("--no-pager")
            .args(args)
            .current_dir(self.at)
            .stdin(input);
        for name in REDIRECTS {
            git.env_remove(name);
        }
        // Nothing is fetched and nobody is asked for a password.
        git.env("GIT_ALLOW_PROTOCOL", "none")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C");
        git.envs(self.vars.iter().map(|(name, value)| (name, value)));
        // Passed this way because a name may hold a `=`, at which `-c` would split it.
        let first = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|count| count.parse::<usize>().ok())
            .unwrap_or_default();
        for (at, (name, value)) in self.settings.iter().enumerate() {
            let at = first + at;
            git.env(format!("GIT_CONFIG_KEY_{at}"), name);
            git.env(format!("GIT_CONFIG_VALUE_{at}"), value);
        }
        git.env(
            "GIT_CONFIG_COUNT",
            (first + self.settings.len()).to_string(),
        );
        // What the machine has set, such as Git LFS, must not decide a test.
        #[cfg(test)]
        git.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        let output = match (self.stop, most) {
            (None, None) => git.output(),
            (stop, most) => watched(git, stop, most),
        };
        output.context("run git")
    }

    /// What Git prints for `args`, which has to go well.
    fn say(&self, args: &[&str]) -> anyhow::Result<Vec<u8>> {
        self.say_with(args, Stdio::null())
    }

    fn say_with(&self, args: &[&str], input: Stdio) -> anyhow::Result<Vec<u8>> {
        let words: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let output = self.run_with(&words, input, None)?;
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        ensure!(output.status.success(), "git {} failed: {why}", args[0]);
        Ok(output.stdout)
    }

    /// What Git prints for `args`, or `None` when it fails.
    fn ask(&self, args: &[&str]) -> anyhow::Result<Option<Vec<u8>>> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let output = self.run(&args)?;
        Ok(output.status.success().then_some(output.stdout))
    }

    /// The path Git prints for `args`.
    fn path(&self, args: &[&str]) -> anyhow::Result<Option<PathBuf>> {
        let said = self.ask(args)?;
        Ok(said.map(|said| path(said.strip_suffix(b"\n").unwrap_or(&said))))
    }

    /// Whether there is a ref with this whole name. Git finds one by another case of it where file
    /// names have none, so the names are compared here.
    fn has_ref(&self, name: &str) -> anyhow::Result<bool> {
        let listed = self.ask(&["for-each-ref", "--format=%(refname)", name])?;
        let listed = String::from_utf8_lossy(&listed.unwrap_or_default()).into_owned();
        Ok(listed.lines().any(|own| own == name))
    }

    /// The branch checked out here, whole: `refs/heads/…`.
    fn head(&self) -> anyhow::Result<Option<String>> {
        let said = self.ask(&["symbolic-ref", "--quiet", "HEAD"])?;
        Ok(said.map(|said| String::from_utf8_lossy(&said).trim_end().to_string()))
    }

    /// The folder all worktrees of the repository share.
    fn common(&self) -> anyhow::Result<Option<PathBuf>> {
        let found = self.path(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        Ok(found.and_then(|path| path.canonicalize().ok()))
    }

    fn top(&self) -> anyhow::Result<Option<PathBuf>> {
        let found = self.path(&["rev-parse", "--path-format=absolute", "--show-toplevel"])?;
        Ok(found.and_then(|path| path.canonicalize().ok()))
    }

    /// The folder that is of this worktree alone. In the main one it is [`Self::common`].
    fn own(&self) -> anyhow::Result<Option<PathBuf>> {
        let found = self.path(&["rev-parse", "--path-format=absolute", "--git-dir"])?;
        Ok(found.and_then(|path| path.canonicalize().ok()))
    }

    /// Whether the checkout at `top` and the repository at `common` name each other. A folder can
    /// say that it belongs to any repository, but only one of its own knows of it.
    fn belongs(&self, top: &Path, common: &Path) -> anyhow::Result<bool> {
        let own = self.own()?;
        Ok(own.is_some_and(|own| name_each_other(&own, top, common)))
    }
}

/// Whether the checkout at `top`, of which Git keeps `own`, and the repository at `common` do so.
fn name_each_other(own: &Path, top: &Path, common: &Path) -> bool {
    let link = top.join(".git");
    if own == common {
        return link.is_dir() && link.canonicalize().is_ok_and(|link| link == common);
    }
    if own.parent() != Some(&common.join("worktrees")) {
        return false;
    }
    let back = std::fs::read(own.join("gitdir")).unwrap_or_default();
    // It can be relative to the folder it is in.
    let back = own.join(path(back.trim_ascii_end())).canonicalize();
    link.is_file() && back.is_ok_and(|back| link.canonicalize().is_ok_and(|l| l == back))
}

/// What `command` printed and how it ended. It is killed if `stop` is set before that. Of each of its
/// outputs only `most` bytes are taken.
fn watched(
    mut command: Command,
    stop: Option<&AtomicBool>,
    most: Option<u64>,
) -> std::io::Result<Output> {
    let stops = || stop.is_some_and(|stop| stop.load(Ordering::SeqCst));
    let stopped = || Err(std::io::ErrorKind::Interrupted.into());
    if stops() {
        return stopped();
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let out = child.stdout.take().map(|own| Box::new(own) as Box<_>);
    let err = child.stderr.take().map(|own| Box::new(own) as Box<_>);
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [out, err];
    let (tell, told) = mpsc::channel();
    for (which, pipe) in pipes.into_iter().enumerate() {
        let tell = tell.clone();
        let read = move || {
            let mut bytes = vec![];
            if let Some(pipe) = pipe {
                // It is closed at the limit, and Git ends by that.
                let _ = pipe.take(most.unwrap_or(u64::MAX)).read_to_end(&mut bytes);
            }
            let _ = tell.send((which, bytes));
        };
        // Without the thread its end of `tell` is gone too, and nothing was read.
        let _ = std::thread::Builder::new()
            .name("skel-git".into())
            .spawn(read);
    }
    drop(tell);
    let mut printed = [vec![], vec![]];
    loop {
        match told.recv_timeout(LOOKS) {
            Ok((which, bytes)) => printed[which] = bytes,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if stops() => {
                let _ = child.kill();
                let _ = child.wait();
                return stopped();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    let status = child.wait()?;
    let [stdout, stderr] = printed;
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

/// A checkout and its repository, as they were found. Git is told both from then on and looks for
/// neither, since a folder can get another `.git` at any moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkout {
    top: PathBuf,
    /// What Git keeps for this checkout alone.
    own: PathBuf,
    /// What it keeps for all of the repository's.
    common: PathBuf,
}

impl Checkout {
    /// The one that `folder` is in.
    fn around(folder: &Path) -> anyhow::Result<Option<Self>> {
        // Without a repository there is no need to start Git.
        if !folder.ancestors().any(|dir| dir.join(".git").exists()) {
            return Ok(None);
        }
        let git = at(folder);
        let (Some(top), Some(own), Some(common)) = (git.top()?, git.own()?, git.common()?) else {
            return Ok(None);
        };
        Ok(Some(Self { top, own, common }))
    }

    /// Whether it and its repository name each other.
    fn is_known(&self) -> bool {
        name_each_other(&self.own, &self.top, &self.common)
    }

    /// Git in `folder` of it.
    fn git<'a>(&self, folder: &'a Path) -> Git<'a> {
        let mut git = at(folder);
        git.vars = vec![
            ("GIT_DIR", self.own.clone().into()),
            ("GIT_WORK_TREE", self.top.clone().into()),
        ];
        git
    }
}

fn at(folder: &Path) -> Git<'_> {
    let settings = [
        (
            "core.hooksPath",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        ),
        ("core.fsmonitor", "false"),
    ];
    Git {
        at: folder,
        settings: settings.map(|(n, v)| (n.into(), v.into())).to_vec(),
        vars: vec![],
        stop: None,
    }
}

#[cfg(unix)]
fn path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    OsStr::from_bytes(bytes).into()
}

#[cfg(not(unix))]
fn path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// The most letters that the words of a session give the name of its branch.
const NAMED: usize = 40;

/// The name of a branch that is not there yet, for a session that begins with `words`: `skel/` and the
/// first of them, with a number where that is taken. T3 Code names the branches of its threads so.
pub fn fresh(words: &str, from: &Path) -> anyhow::Result<String> {
    let name = slug(words);
    // Without a repository Git is not started, and `open` says what is wrong.
    if !from.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(format!("skel/{name}"));
    }
    let listed = at(from).ask(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let listed = String::from_utf8_lossy(&listed.unwrap_or_default()).to_lowercase();
    // A branch of a remote with this name would be followed, and be no new one.
    let taken = |name: &str| {
        listed
            .lines()
            .any(|own| match own.strip_prefix("refs/heads/") {
                Some(own) => own == name || own.starts_with(&format!("{name}/")),
                None => own.ends_with(&format!("/{name}")),
            })
    };
    // Git keeps branches as files, so none can be in one that is called `skel`.
    let own = listed.lines().any(|own| own == "refs/heads/skel");
    let first = format!("skel{}{name}", if own { '-' } else { '/' });
    let numbered = (2..1000).map(|nth| format!("{first}-{nth}"));
    std::iter::once(first.clone())
        .chain(numbered)
        .find(|name| !taken(name))
        .with_context(|| format!("there are too many branches called {first}"))
}

/// The first words, as a part of a branch's name.
fn slug(words: &str) -> String {
    let mut name = String::new();
    let plain = |c: char| !c.is_ascii_alphanumeric();
    for word in words.split(plain).filter(|word| !word.is_empty()) {
        let dash = usize::from(!name.is_empty());
        if name.len() + dash + word.len() > NAMED {
            break;
        }
        if dash > 0 {
            name.push('-');
        }
        name.push_str(&word.to_ascii_lowercase());
    }
    match name.is_empty() {
        true => "session".into(),
        false => name,
    }
}

/// The folder to start in for `branch` of the repository `from` is in. `home` is the Skel home,
/// beside which new worktrees go. Without `create` only an existing one is taken.
pub fn open(branch: &str, from: &Path, home: &Path, create: bool) -> anyhow::Result<PathBuf> {
    let from = from
        .canonicalize()
        .with_context(|| format!("resolve {}", from.display()))?;
    // Without a repository there is no need to start Git, for which macOS may offer to install it.
    ensure!(
        from.ancestors().any(|dir| dir.join(".git").exists()),
        "--worktree needs a Git repository, but {} is not in one",
        from.display()
    );
    let git = at(&from);
    let wanted = format!("refs/heads/{branch}");
    // `@{-1}` names another branch, `refs/heads/x` would leave the checkout on none, and `@` is
    // `HEAD` nearly everywhere else.
    let named = git.ask(&["check-ref-format", "--branch", branch])?;
    ensure!(
        named.is_some_and(|said| said.strip_suffix(b"\n") == Some(branch.as_bytes()))
            && !branch.starts_with("refs/")
            && branch != "@",
        "{branch:?} is not a valid branch name"
    );
    let (Some(common), Some(top)) = (git.common()?, git.top()?) else {
        // Such as an owner Git does not trust.
        let why = git.run(&["rev-parse", "--show-toplevel"].map(OsStr::new))?;
        let why = String::from_utf8_lossy(&why.stderr).trim().to_string();
        bail!("Git could not find a checkout at {}: {why}", from.display());
    };
    if git.head()?.as_ref() == Some(&wanted) {
        return Ok(from);
    }
    ensure!(
        git.belongs(&top, &common)?,
        "--worktree needs a checkout that its repository lists. {} is a submodule, is kept apart \
         from its repository, or points to one that is not its own",
        top.display()
    );
    let folder = match existing(&git, &wanted, (&common, &top))? {
        Some(folder) => folder,
        None => {
            ensure!(create, "no worktree has {branch} checked out");
            make(&git, branch, (&common, &top), home)?
        }
    };
    // The same folder of the project, where the other branch has it.
    let below = from.strip_prefix(&top).unwrap_or(Path::new(""));
    let same = folder.join(below).canonicalize();
    match same {
        Ok(same) if same.is_dir() && same.starts_with(&folder) => Ok(same),
        _ => {
            complain(&format!(
                "{branch} has no folder {}; starting at the top",
                below.display()
            ));
            Ok(folder)
        }
    }
}

/// The worktree that has `wanted` checked out.
fn existing(
    git: &Git<'_>,
    wanted: &str,
    (common, top): (&Path, &Path),
) -> anyhow::Result<Option<PathBuf>> {
    let listed = git
        .ask(&["worktree", "list", "--porcelain", "-z"])?
        .context("Git could not list the worktrees, which needs version 2.36 or later")?;
    let top = quoted(top);
    // Each attribute ends in a NUL, and each worktree in an empty one.
    let mut folder = None;
    let mut locked = None;
    let mut found = false;
    for line in listed.split(|b| *b == 0) {
        if let Some(name) = line.strip_prefix(b"worktree ") {
            folder = Some(path(name));
        } else if line.strip_prefix(b"branch ") == Some(wanted.as_bytes()) {
            found = true;
        } else if let Some(why) = line.strip_prefix(b"locked") {
            locked = Some(String::from_utf8_lossy(why).trim().to_string());
        } else if line.is_empty() {
            if found {
                break;
            }
            (folder, locked) = (None, None);
        }
    }
    let Some(folder) = folder.filter(|_| found) else {
        return Ok(None);
    };
    ensure!(
        locked.as_deref() != Some("initializing"),
        "{} is being made, or was left unfinished. If no other Skel is making it, run: \
         git -C {top} worktree remove -f -f {}",
        folder.display(),
        quoted(&folder)
    );
    if !folder.is_dir() {
        // Git keeps a locked one, which may be on a disk that is not there now.
        let how = match locked {
            Some(_) => format!("worktree remove -f -f {}", quoted(&folder)),
            None => "worktree prune".into(),
        };
        bail!(
            "the worktree at {} is missing. If it is gone for good, run: git -C {top} {how}",
            folder.display()
        );
    }
    checked(&folder, wanted, common).map(Some)
}

/// `folder`, once it says itself that it is a worktree of the repository at `common`. The list is
/// only what files of the repository say, which could name any folder there is.
fn checked(folder: &Path, wanted: &str, common: &Path) -> anyhow::Result<PathBuf> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("resolve {}", folder.display()))?;
    let git = at(&folder);
    ensure!(
        git.common()?.as_deref() == Some(common)
            && git.top()?.as_ref() == Some(&folder)
            && git.belongs(&folder, common)?
            && git.head()?.as_deref() == Some(wanted),
        "Git lists {} as a worktree of this repository, but it is not one",
        folder.display()
    );
    Ok(folder)
}

/// Makes a worktree for `branch`: an existing one, one that follows a remote's, or a new one.
fn make(
    git: &Git<'_>,
    branch: &str,
    (common, top): (&Path, &Path),
    home: &Path,
) -> anyhow::Result<PathBuf> {
    let folder = place(home, common, branch)?;
    ensure!(
        !folder.starts_with(top) && !folder.starts_with(main(common)),
        "Skel creates worktrees next to the Skel home, which is inside this repository; move SKEL_HOME out of it"
    );
    let taken = std::fs::read_dir(&folder).is_ok_and(|mut held| held.next().is_some());
    ensure!(
        !taken && !folder.is_file(),
        "could not create a worktree for {branch}: {} already exists",
        folder.display()
    );
    let mut args: Vec<OsString> = vec!["worktree".into(), "add".into()];
    let what = if git.has_ref(&format!("refs/heads/{branch}"))? {
        args.extend([folder.clone().into(), branch.into()]);
        String::new()
    } else {
        // Where file names have no case the two would be one branch with two worktrees.
        if let Some(other) = alike(git, branch)? {
            bail!("the branch is called {other} here, not {branch}");
        }
        let remotes = remotes(git, branch)?;
        let (start, what) = match remotes.as_slice() {
            [] => ("HEAD".to_string(), " for a new branch".to_string()),
            [one] => (
                format!("refs/remotes/{one}/{branch}"),
                format!(" for a new branch that follows {one}/{branch}"),
            ),
            more => bail!(
                "{} have a branch {branch}; create your own from one of them first",
                more.join(" and ")
            ),
        };
        let follows = if remotes.is_empty() {
            "--no-track"
        } else {
            "--track"
        };
        args.extend([follows.into(), "-b".into(), branch.into()]);
        args.extend([folder.clone().into(), start.into()]);
        what
    };
    let by_hand = |args: &[OsString]| {
        let args = args.iter().map(|arg| quoted(Path::new(arg)));
        let args = args.collect::<Vec<_>>().join(" ");
        format!(
            "create the worktree yourself, then run Skel again: git -C {} {args}",
            quoted(top)
        )
    };
    let hooks = programs(git, PROGRAMS).with_context(|| by_hand(&args))?;
    let mut add = at(git.at);
    add.settings.extend(hooks);

    complain(&format!(
        "Creating a worktree{what} at {}",
        folder.display()
    ));
    let output = add.run(&args.iter().map(OsString::as_os_str).collect::<Vec<_>>())?;
    if !output.status.success() {
        // Git makes a new branch first and leaves it there. Files that a partial clone has yet to
        // fetch are one reason to fail after that.
        if git.has_ref(&format!("refs/heads/{branch}"))? {
            args = vec!["worktree".into(), "add".into()];
            args.extend([folder.into(), branch.into()]);
        }
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(anyhow::anyhow!("git worktree add failed: {why}").context(by_hand(&args)));
    }
    checked(&folder, &format!("refs/heads/{branch}"), common)
}

/// The branch whose name differs from `branch` only in case, on a disk that tells no case apart.
fn alike(git: &Git<'_>, branch: &str) -> anyhow::Result<Option<String>> {
    let set = git.ask(&["config", "--type=bool", "core.ignoreCase"])?;
    if set.as_deref() != Some(b"true\n") {
        return Ok(None);
    }
    let listed = git.ask(&["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"])?;
    let listed = String::from_utf8_lossy(&listed.unwrap_or_default()).into_owned();
    let mut listed = listed.lines();
    let same = listed.find(|own| own.to_lowercase() == branch.to_lowercase());
    Ok(same.map(String::from))
}

/// The remotes known to have `branch`. Their names are asked for, since one can hold a `/`.
fn remotes(git: &Git<'_>, branch: &str) -> anyhow::Result<Vec<String>> {
    let names = git.ask(&["remote"])?.unwrap_or_default();
    let mut have = vec![];
    for name in String::from_utf8_lossy(&names).lines() {
        if git.has_ref(&format!("refs/remotes/{name}/{branch}"))? {
            have.push(name.to_string());
        }
    }
    Ok(have)
}

/// Fails if the repository's own configuration names a program that Git would run, or may do so in
/// one worktree alone. `which` is `PROGRAMS` for a checkout and `CLEANS` for a look at one. Else the
/// settings that turn its hooks off: Git runs those that the configuration names even without a
/// folder of hooks.
fn programs(git: &Git<'_>, which: &str) -> anyhow::Result<Vec<(String, String)>> {
    let args = [
        "config",
        "--show-scope",
        "--includes",
        "-z",
        "--get-regexp",
        which,
    ];
    let output = git.run(&args.map(OsStr::new))?;
    // It ends with 1 and prints nothing when nothing matches.
    ensure!(
        output.status.success() || output.status.code() == Some(1) && output.stdout.is_empty(),
        "Git could not read the repository's configuration: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    // A name read wrong would leave the hook with the right one on.
    let text = String::from_utf8(output.stdout)
        .map_err(|_| anyhow::anyhow!("a setting that names a program is not UTF-8"))?;
    let mut fields = text.split_terminator('\0');
    let mut found = vec![];
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        let (name, value) = setting.split_once('\n').unwrap_or((setting, ""));
        found.push((scope, name, value));
    }
    let own = |scope: &str| matches!(scope, "local" | "worktree");
    let filters = found
        .iter()
        .any(|(_, name, value)| name.starts_with("filter.") && !matches!(*value, "" | "cat"));
    let mut hooks = BTreeSet::new();
    for (scope, name, value) in &found {
        if let Some(hook) = name.strip_suffix(".command")
            && hook.starts_with("hook.")
        {
            hooks.insert(format!("{hook}.enabled"));
            continue;
        }
        // The person may have set the same for every repository, as `git lfs install` does.
        let same = |(scope, own_name, own_value): &(&str, &str, &str)| {
            !own(scope) && own_name == name && own_value == value
        };
        let harmless = value.is_empty()
            || name.starts_with("filter.") && *value == "cat"
            || !filters && FETCHES.iter().any(|fetch| name.starts_with(fetch))
            // It was followed, so what it names is in the list too.
            || *name == "include.path" && *scope == "local"
            || !name.starts_with("include") && found.iter().any(same);
        ensure!(
            !own(scope) || harmless,
            "this repository's own Git configuration sets {name}, which lets a checkout run a \
             program"
        );
    }
    Ok(hooks
        .into_iter()
        .map(|hook| (hook, "false".into()))
        .collect())
}

/// The folder that `common` is the repository of: the one around a `.git` or a `.bare`, and a bare
/// repository itself.
fn main(common: &Path) -> &Path {
    let hidden = common
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."));
    match common.parent() {
        Some(around) if hidden => around,
        _ => common,
    }
}

/// The folder that the worktrees of this Skel home go in: outside the home, whose files commands
/// may not write.
fn beside(home: &Path) -> anyhow::Result<PathBuf> {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    let (Some(parent), Some(name)) = (home.parent(), home.file_name()) else {
        bail!("no place for worktrees beside {}", home.display());
    };
    let mut beside = name.to_os_string();
    beside.push("-worktrees");
    Ok(parent.join(beside))
}

/// Where the worktree for `branch` goes: always the same for one repository and branch.
fn place(home: &Path, common: &Path, branch: &str) -> anyhow::Result<PathBuf> {
    let main = main(common).file_name().unwrap_or_default();
    let main = main.to_string_lossy();
    let repository = format!(
        "{}-{}",
        plain(&main, 40),
        short_digest(common.as_os_str().as_encoded_bytes())
    );
    // Two branches must not share a folder, also where `A` and `a` are one name.
    let same = plain(branch, 60);
    let folder = if same == branch {
        same
    } else {
        format!("{}-{}", plain(branch, 50), short_digest(branch.as_bytes()))
    };
    Ok(beside(home)?.join(repository).join(folder))
}

/// Whether the worktree at `top` is where Skel puts those of the repository at `common`.
fn is_placed(home: &Path, common: &Path, top: &Path) -> anyhow::Result<bool> {
    Ok(place(home, common, "x")?.parent() == top.parent())
}

/// `name` as a folder's name that is safe everywhere.
fn plain(name: &str, most: usize) -> String {
    let safe = |c: char| match c.to_ascii_lowercase() {
        c @ ('a'..='z' | '0'..='9' | '.' | '_' | '-') => c,
        _ => '-',
    };
    let name: String = name.chars().map(safe).take(most).collect();
    let name = name.trim_matches(['.', '-']);
    if name.is_empty() {
        "x".into()
    } else {
        name.into()
    }
}

fn short_digest(of: &[u8]) -> String {
    let digest = format!("{:x}", Sha256::digest(of));
    digest[..8].to_string()
}

fn quoted(path: &Path) -> String {
    skel_tui::quoted(&path.to_string_lossy())
}

#[cfg(all(test, unix))]
#[path = "worktree_tests.rs"]
pub mod tests;
