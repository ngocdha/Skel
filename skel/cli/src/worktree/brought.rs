//! What was brought back from each worktree. By this only what is new is brought the next time, and the
//! files that Skel wrote are told from the person's own. It is in Skel's home, where no command of a
//! session reads or writes it, and nothing of it is in a repository.
//!
//! ```text
//! SKEL_HOME/brought/DIGEST/record.json   what was brought from the worktree whose path has this digest
//! SKEL_HOME/brought/DIGEST/objects/      what Git needs of that and the repository may not have
//! SKEL_HOME/brought/.new-*               where Git works meanwhile
//! SKEL_HOME/brought/lock                 held by the one that brings something
//! ```

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fs::File;
use std::fs::TryLockError;
use std::io::ErrorKind;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::bail;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use super::BROUGHT;
use super::files::Entry;
use super::path;

/// What begins the name of a file or folder that is there only for a moment.
const NEW: &str = ".new-";
const VERSION: u32 = 1;
/// How many times are kept apart of one worktree.
const MOST: usize = 16;
/// How long another session that brings something is waited for.
const PATIENCE: Duration = Duration::from_secs(10);
/// After this nobody works in a folder of [`room`] any more.
const LEFT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    version: u32,
    worktree: String,
    /// The checkout that it went into.
    into: String,
    /// The latest is the last.
    brings: Vec<Bring>,
}

/// What was brought at one time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bring {
    /// The work as the checkout had it before, and as it had it then: two trees.
    pub from: String,
    pub to: String,
    /// All of it was written. Until then this only says what Skel can have written.
    pub done: bool,
    pub files: Vec<Wrote>,
}

impl Bring {
    /// Makes one time of this and the one before it.
    fn goes_on_from(&mut self, first: Self) {
        self.from = first.from;
        let files = first.files.into_iter().map(|own| (own.name.clone(), own));
        let mut files: BTreeMap<String, Wrote> = files.collect();
        for own in std::mem::take(&mut self.files) {
            let before = files
                .remove(&own.name)
                .map_or(own.before, |first| first.before);
            files.insert(own.name.clone(), Wrote { before, ..own });
        }
        // The rest is as it was before both.
        self.files = files
            .into_values()
            .filter(|own| own.before != own.after)
            .collect();
    }
}

/// A file that Skel wrote or removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wrote {
    /// As [`spelled`].
    name: String,
    pub before: Option<Entry>,
    pub after: Option<Entry>,
}

impl Wrote {
    pub fn new(name: &Path, before: Option<Entry>, after: Option<Entry>) -> Self {
        let name = spelled(name);
        Self {
            name,
            before,
            after,
        }
    }
}

/// A path as JSON can have it, whatever its bytes are: each is a letter.
fn spelled(path: &Path) -> String {
    let bytes = path.as_os_str().as_bytes();
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn unspelled(text: &str) -> PathBuf {
    let bytes = text.chars().filter_map(|c| u8::try_from(u32::from(c)).ok());
    path(&bytes.collect::<Vec<_>>())
}

/// A file as the checkout has it now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Now {
    pub entry: Option<Entry>,
    /// Git has it in the index or in the last commit there.
    pub known: bool,
}

/// What is remembered of one worktree and the checkout that its work goes into.
#[derive(Debug)]
pub struct Memory {
    folder: PathBuf,
    record: Record,
    /// Where each file is in the record as it was read: which time, and where among its files.
    files: HashMap<String, Vec<(usize, usize)>>,
}

impl Memory {
    /// What cannot be read counts as nothing. Then what Skel wrote looks like the person's own, and so
    /// nothing is written over it.
    pub fn of(home: &Path, worktree: &Path, into: &Path) -> Self {
        let folder = place(home, worktree);
        let new = Record {
            version: VERSION,
            worktree: spelled(worktree),
            into: spelled(into),
            brings: vec![],
        };
        let old = read(&folder).filter(|old| {
            old.version == new.version && old.worktree == new.worktree && old.into == new.into
        });
        let record = old.unwrap_or(new);
        let mut files: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (time, bring) in record.brings.iter().enumerate() {
            for (at, own) in bring.files.iter().enumerate() {
                files.entry(own.name.clone()).or_default().push((time, at));
            }
        }
        Self {
            folder,
            record,
            files,
        }
    }

    /// Where Git finds what it needs of that.
    pub fn objects(&self) -> PathBuf {
        self.folder.join("objects")
    }

    /// The files that Skel wrote or removed at any time.
    pub fn names(&self) -> Vec<PathBuf> {
        self.files.keys().map(|name| unspelled(name)).collect()
    }

    /// Whether the file `name` is `now` as Skel left it. What it was at an earlier time does not count:
    /// then it was the person who made it so again.
    pub fn wrote(&self, name: &Path, now: Option<&Entry>) -> bool {
        for (bring, own) in self.of_file(name) {
            if own.after.as_ref() == now || bring.done {
                return own.after.as_ref() == now;
            }
        }
        false
    }

    /// The state of the work that the file `name` is at, if Skel left it as it is `now` or found it so:
    /// what the person changed since the session began is none of it.
    pub fn state(&self, name: &Path, now: Option<&Entry>) -> Option<&str> {
        self.of_file(name).find_map(|(bring, own)| {
            if own.after.as_ref() == now {
                Some(bring.to.as_str())
            } else if own.before.as_ref() == now {
                Some(bring.from.as_str())
            } else {
                None
            }
        })
    }

    /// The latest first.
    fn of_file(&self, name: &Path) -> impl Iterator<Item = (&Bring, &Wrote)> {
        let times = self.files.get(&spelled(name)).into_iter().flatten().rev();
        times.map(|(time, at)| {
            let bring = &self.record.brings[*time];
            (bring, &bring.files[*at])
        })
    }

    /// The last time of which the checkout still has something. `now` says how it has a file, and `holds`
    /// whether what was written is in it among other changes.
    ///
    /// A person can take back what was brought, as with `git checkout .`, or go to a branch that never had
    /// it. Then the work is new to the checkout again. Where they took back only a part, that stays away
    /// until the session changes it once more.
    pub fn stands(
        &self,
        now: impl Fn(&Path) -> Now,
        holds: impl Fn(&Wrote, &Option<Entry>) -> anyhow::Result<bool>,
    ) -> anyhow::Result<Option<&Bring>> {
        // Each file of this time and those before it: what it was before each, and after the last.
        let mut were: HashMap<&str, (Vec<&Option<Entry>>, &Option<Entry>)> = HashMap::new();
        let mut times = vec![];
        for bring in &self.record.brings {
            for own in &bring.files {
                let (before, after) = were.entry(&own.name).or_insert((vec![], &own.after));
                before.push(&own.before);
                *after = &own.after;
            }
            times.push((bring, were.clone()));
        }
        for (bring, were) in times.into_iter().rev().filter(|(own, _)| own.done) {
            let was_so = |name: &str, now: &Now| {
                let was = were.get(name);
                was.is_some_and(|(before, _)| before.contains(&&now.entry))
            };
            let taken_back = were.iter().any(|(name, (_, after))| {
                let now = now(&unspelled(name));
                now.known && **after != now.entry && was_so(name, &now)
            });
            // Once something was taken back, two kinds of files say nothing: a new one that Git does not
            // know of, which `git checkout` leaves there, and one that was the same at an earlier time.
            let files = bring
                .files
                .iter()
                .map(|own| (own, now(&unspelled(&own.name))));
            let files: Vec<_> = files
                .filter(|(own, now)| !taken_back || now.known && !was_so(&own.name, now))
                .collect();
            if files.iter().any(|(own, now)| own.after == now.entry) {
                return Ok(Some(bring));
            }
            for (own, now) in &files {
                if holds(own, &now.entry)? {
                    return Ok(Some(bring));
                }
            }
        }
        Ok(None)
    }

    /// Remembers what is about to be written, with the new `objects` that Git needs of it.
    pub fn begin(&mut self, bring: Bring, objects: &Path) -> anyhow::Result<()> {
        gather(objects, &self.objects()).context("could not save what is applied")?;
        self.record.brings.push(bring);
        self.save()
    }

    /// It is written, and with it whatever a time before did not come to.
    pub fn finish(&mut self) -> anyhow::Result<()> {
        for bring in &mut self.record.brings {
            bring.done = true;
        }
        while self.record.brings.len() > MOST {
            let first = self.record.brings.remove(0);
            self.record.brings[0].goes_on_from(first);
        }
        self.save()
    }

    /// Nothing of it was written.
    pub fn undo(&mut self) -> anyhow::Result<()> {
        self.record.brings.pop();
        self.save()
    }

    fn save(&self) -> anyhow::Result<()> {
        let text = serde_json::to_vec(&self.record)?;
        let write = || -> std::io::Result<()> {
            make(&self.folder)?;
            let mut new = tempfile::Builder::new()
                .prefix(NEW)
                .tempfile_in(&self.folder)?;
            new.write_all(&text)?;
            new.as_file().sync_all()?;
            new.persist(self.folder.join(RECORD))?;
            Ok(())
        };
        write().context("could not record what is applied")
    }
}

const RECORD: &str = "record.json";

fn read(folder: &Path) -> Option<Record> {
    let text = std::fs::read(folder.join(RECORD)).ok()?;
    serde_json::from_slice(&text).ok()
}

/// Where that of `worktree` is.
fn place(home: &Path, worktree: &Path) -> PathBuf {
    let digest = Sha256::digest(worktree.as_os_str().as_bytes());
    home.join(BROUGHT).join(format!("{digest:x}"))
}

/// Makes a folder for this user alone.
fn make(folder: &Path) -> std::io::Result<()> {
    let mut own = std::fs::DirBuilder::new();
    own.recursive(true).mode(0o700).create(folder)
}

/// Moves the objects of Git in `from` to those in `to`.
fn gather(from: &Path, to: &Path) -> std::io::Result<()> {
    make(to)?;
    for folder in std::fs::read_dir(from)? {
        let folder = folder?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        let to = to.join(folder.file_name());
        make(&to)?;
        for file in std::fs::read_dir(folder.path())? {
            let file = file?;
            // One with the same name is the same.
            std::fs::rename(file.path(), to.join(file.file_name()))?;
        }
    }
    Ok(())
}

/// Makes the folder in the home. The sandbox hides it from the commands that start after that.
pub fn prepare(home: &Path) {
    let _ = make(&home.join(BROUGHT));
}

/// A folder for Git to work in, out of the reach of every command. It is removed when it is dropped.
pub fn room(home: &Path) -> anyhow::Result<tempfile::TempDir> {
    let around = home.join(BROUGHT);
    let new = || {
        make(&around)?;
        // What a process left that was killed.
        for entry in std::fs::read_dir(&around)?.flatten() {
            let name = entry.file_name();
            let time = entry.metadata().and_then(|own| own.modified());
            let age = time.ok().and_then(|time| time.elapsed().ok());
            if name.as_bytes().starts_with(NEW.as_bytes()) && age.is_some_and(|age| age > LEFT) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        tempfile::Builder::new().prefix(NEW).tempdir_in(&around)
    };
    new().with_context(|| format!("could not create a folder in {}", around.display()))
}

/// Lets one session of all bring something at a time.
pub fn lock(home: &Path) -> anyhow::Result<File> {
    let around = home.join(BROUGHT);
    let open = || {
        make(&around)?;
        let mut own = File::options();
        own.write(true).create(true).truncate(false);
        own.open(around.join("lock"))
    };
    let file = open().with_context(|| format!("could not write in {}", around.display()))?;
    let until = Instant::now() + PATIENCE;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(TryLockError::WouldBlock) => {
                bail!("another session is applying its changes right now. Try again in a moment")
            }
            Err(TryLockError::Error(err)) => {
                return Err(err).context("could not lock the record of applied changes");
            }
        }
    }
}

/// Forgets what was brought from every worktree that is gone.
pub fn forget(home: &Path) {
    let entries = std::fs::read_dir(home.join(BROUGHT)).into_iter().flatten();
    for entry in entries.flatten() {
        let gone = |record: Record| {
            let worktree = unspelled(&record.worktree).symlink_metadata();
            worktree.is_err_and(|err| err.kind() == ErrorKind::NotFound)
        };
        if read(&entry.path()).is_some_and(gone) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
