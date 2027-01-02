//! What differs in a folder of a checkout since a commit. Git looks at it with an index and a place for
//! new objects that are thrown away, so neither the repository nor its index changes.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;

use anyhow::Context;
use anyhow::ensure;
use skel_events::one_row;

use super::CLEANS;
use super::Checkout;
use super::Git;
use super::path;
use super::programs;

/// Whatever the person set for their own eyes would make another patch of it.
pub(super) const PLAIN: [&str; 9] = [
    "--full-index",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-renames",
    "--no-relative",
    "--submodule=short",
    "--unified=3",
    "--inter-hunk-context=0",
];
/// The index of what was [`Taken`].
pub(super) const INDEX: &str = "index";

/// The top of the checkout that `folder` is in.
pub fn top(folder: &Path) -> anyhow::Result<Option<PathBuf>> {
    Ok(Checkout::around(folder)?.map(|own| own.top))
}

/// All that differs in `folder` between `commit` and the files as they are now, those that Git does
/// not know of yet included, as a patch for `git apply` at the top of the checkout.
pub fn since(folder: &Path, commit: &str) -> anyhow::Result<Vec<u8>> {
    let checkout = Checkout::around(folder)?;
    let checkout = checkout.context("the session's folder is not in a Git checkout")?;
    checkout.has(commit)?;
    let room = tempfile::tempdir().context("could not create a temporary folder")?;
    let room = Room::new(room, &checkout, None, None)?;
    let taken = Taken::of(checkout, folder, room)?;
    let missed = &taken.missed;
    ensure!(missed.is_empty(), "Git cannot read {}", some(missed));
    let mut args = vec!["diff", "--cached", "--binary"];
    args.extend(PLAIN);
    args.extend(["--src-prefix=a/", "--dst-prefix=b/", commit, "--", "."]);
    taken.git(folder).say(&args)
}

/// A few of `names`, for a person.
pub fn some(names: &[PathBuf]) -> String {
    const SOME: usize = 3;
    let shown = names.iter().take(SOME);
    let mut shown: Vec<_> = shown.map(|own| one_row(&own.to_string_lossy())).collect();
    if names.len() > SOME {
        shown.push(format!("{} more", names.len() - SOME));
    }
    match shown.pop() {
        Some(last) if !shown.is_empty() => format!("{} and {last}", shown.join(", ")),
        last => last.unwrap_or_default(),
    }
}

impl Checkout {
    /// Fails unless its repository has `commit`.
    pub fn has(&self, commit: &str) -> anyhow::Result<()> {
        ensure!(
            !commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "{commit:?} is not a commit"
        );
        let git = self.git(&self.top);
        let known = git.ask(&["cat-file", "-e", &format!("{commit}^{{commit}}")])?;
        known.with_context(|| format!("the repository no longer has commit {commit}"))?;
        Ok(())
    }

    /// Where Git keeps its `name` for it.
    fn kept(&self, name: &str) -> anyhow::Result<PathBuf> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", name];
        let found = self.git(&self.top).path(&args)?;
        found.with_context(|| format!("Git did not say where its {name} is"))
    }
}

/// Where Git has indexes and new objects of its own, which are thrown away.
pub struct Room<'a> {
    folder: tempfile::TempDir,
    /// The other places where it finds objects.
    others: OsString,
    stop: Option<&'a AtomicBool>,
}

impl<'a> Room<'a> {
    /// One in `folder`, for a repository of which `checkout` is one. Git finds the objects in `kept`
    /// too, and is killed once `stop` is set.
    pub fn new(
        folder: tempfile::TempDir,
        checkout: &Checkout,
        kept: Option<&Path>,
        stop: Option<&'a AtomicBool>,
    ) -> anyhow::Result<Self> {
        let mut others = listed(&checkout.kept("objects")?);
        if let Some(kept) = kept.filter(|kept| kept.is_dir()) {
            others.push(if cfg!(windows) { ";" } else { ":" });
            others.push(listed(kept));
        }
        let own = Self {
            folder,
            others,
            stop,
        };
        std::fs::create_dir(own.join("objects"))?;
        Ok(own)
    }

    pub fn join(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// Git in `folder` of `checkout`, with the `index` here in the place of its own.
    pub(super) fn git<'b>(&'b self, checkout: &Checkout, folder: &'b Path, index: &str) -> Git<'b> {
        let mut git = checkout.git(folder);
        let settings = [
            // It would write to the repository.
            ("core.splitIndex", "false"),
            ("core.safecrlf", "false"),
            // An empty line among those that stayed would have no sign before it.
            ("diff.suppressBlankEmpty", "false"),
        ];
        let settings = settings.map(|(name, value)| (name.to_string(), value.to_string()));
        git.settings.extend(settings);
        git.vars.extend([
            ("GIT_INDEX_FILE", self.join(index).into()),
            ("GIT_OBJECT_DIRECTORY", self.join("objects").into()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", self.others.clone()),
        ]);
        git.stop = self.stop;
        git
    }

    /// Copies the index of `checkout` here. With it Git reads only the files that changed.
    pub fn copy_index(&self, checkout: &Checkout, index: &str) -> anyhow::Result<()> {
        let own = checkout.kept("index")?;
        if !own.exists() {
            return Ok(());
        }
        // By its time Git tells which files can have changed right after it had looked at them.
        let time = own.metadata()?.modified()?;
        let copy = self.join(index);
        std::fs::copy(&own, &copy).context("could not copy Git's index")?;
        let copy = File::options().append(true).open(copy)?;
        copy.set_modified(time)
            .context("could not copy Git's index")
    }

    /// `bytes` for a command to read. With a file nobody has to write while the command writes itself.
    pub fn input(&self, bytes: &[u8]) -> anyhow::Result<Stdio> {
        let file = self.join("input");
        std::fs::write(&file, bytes)?;
        Ok(File::open(file)?.into())
    }
}

/// `folder` as one entry of a list that has a colon between two.
fn listed(folder: &Path) -> OsString {
    let text = folder.to_string_lossy();
    if cfg!(windows) || !text.contains(':') && !text.starts_with('"') {
        return folder.into();
    }
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{text}\"").into()
}

/// The files of a checkout at one moment, as Git has them in the [`INDEX`] of a room.
pub struct Taken<'a> {
    pub checkout: Checkout,
    pub room: Room<'a>,
    /// What turns off the hooks that the repository's configuration names.
    pub(super) hooks: Vec<(String, String)>,
    /// What Git could not read, by the names from the top on.
    pub missed: Vec<PathBuf>,
}

impl<'a> Taken<'a> {
    /// Takes those in `folder`. The others are as the index of `checkout` has them.
    pub fn of(checkout: Checkout, folder: &Path, room: Room<'a>) -> anyhow::Result<Self> {
        let hooks = programs(&checkout.git(folder), CLEANS)?;
        room.copy_index(&checkout, INDEX)?;
        let mut own = Self {
            checkout,
            room,
            hooks,
            missed: vec![],
        };
        own.leave_repositories()?;
        own.missed = own.add(folder)?;
        Ok(own)
    }

    pub(super) fn git<'b>(&'b self, folder: &'b Path) -> Git<'b> {
        let mut git = self.room.git(&self.checkout, folder, INDEX);
        git.settings.extend(self.hooks.iter().cloned());
        git
    }

    /// Git would start itself in each repository inside this one, to see whether anything changed
    /// there, and go by the configuration of that one. Any command of a session can write it, and it
    /// can name a program. So what the index says of these repositories stays.
    fn leave_repositories(&self) -> anyhow::Result<()> {
        let git = self.git(&self.checkout.top);
        let files = git.say(&["ls-files", "-z", "--stage"])?;
        let mut names = vec![];
        // `MODE ID STAGE`, a tab and the name. Of one that is in conflict nothing is looked at.
        for file in files.split(|b| *b == 0) {
            if let Some(tab) = file.iter().position(|b| *b == b'\t')
                && file.starts_with(b"160000 ")
                && file[..tab].ends_with(b" 0")
            {
                names.extend(&file[tab + 1..]);
                names.push(0);
            }
        }
        if !names.is_empty() {
            let args = ["update-index", "--skip-worktree", "-z", "--stdin"];
            git.say_with(&args, self.room.input(&names)?)?;
        }
        Ok(())
    }

    /// Returns what was left out.
    fn add(&self, folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
        const TRIES: usize = 5;
        let git = self.git(folder);
        let args = ["add", "--all", "--ignore-errors", "--", "."].map(OsStr::new);
        let mut output = git.run(&args)?;
        // Git gives up when a file goes between two looks at it, as those of a command that runs can.
        for _ in 1..TRIES {
            if matches!(output.status.code(), Some(0 | 1)) {
                break;
            }
            output = git.run(&args)?;
        }
        let name = |name: &[u8]| path(name.strip_suffix(b"/").unwrap_or(name));
        // A folder that it cannot open is worth no more than this to it.
        let closed = output.stderr.split(|b| *b == b'\n').filter_map(|line| {
            let rest = line.strip_prefix(b"warning: could not open directory '")?;
            let end = rest.iter().rposition(|b| *b == b'\'')?;
            Some(name(&rest[..end]))
        });
        let mut missed: BTreeSet<PathBuf> = closed.collect();
        match output.status.code() {
            Some(0) => {}
            // A file that nobody may read, a repository with no commit yet, or one that was there and
            // then gone again.
            Some(1) => {
                let args = [
                    "ls-files",
                    "-z",
                    "--full-name",
                    "--others",
                    "--modified",
                    "--exclude-standard",
                    "--",
                    ".",
                ];
                let left = git.say(&args)?;
                let left = left.split(|b| *b == 0).filter(|own| !own.is_empty());
                missed.extend(left.map(name));
            }
            _ => {
                let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
                anyhow::bail!("git add failed: {why}");
            }
        }
        Ok(missed.into_iter().collect())
    }
}
