//! Puts files into a checkout: all of them, or none.
//!
//! No link on the way to a file is followed, since a command can make one at any moment where it may
//! write. What was there is moved aside before it is compared with what was looked at, and a new file is
//! only made where there is none, so nothing that comes in between is lost. If anything fails, all that
//! was done is undone.

use std::collections::HashSet;
use std::ffi::CStr;
use std::ffi::CString;
use std::fs::File;
use std::io;
use std::io::Read as _;
use std::os::fd::AsRawFd as _;
use std::os::fd::FromRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;
use skel_events::one_row;

/// What tells a file from any other, and from itself once something was written to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    device: libc::dev_t,
    file: libc::ino_t,
    size: libc::off_t,
    time: (libc::time_t, libc::c_long),
}

impl Stamp {
    fn of(own: &libc::stat) -> Self {
        Self {
            device: own.st_dev,
            file: own.st_ino,
            size: own.st_size,
            time: (own.st_mtime, own.st_mtime_nsec),
        }
    }

    /// Whether it is the same file, whatever is in it by now.
    fn is(&self, other: &Self) -> bool {
        (self.device, self.file) == (other.device, other.file)
    }
}

/// What is at a name in a checkout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Nothing,
    /// A file or a link.
    File(Stamp),
    /// A folder, or something else that Git keeps nothing of.
    Other,
    /// This is no folder, and it is where the name has one.
    Behind(PathBuf),
}

/// Looks at `name` in the checkout at `top`, and at no other place that a link leads to.
pub fn look(top: &Path, name: &Path) -> io::Result<Found> {
    let mut folder = Folder::open(top)?;
    let parts = parts(name)?;
    for (at, part) in parts.iter().enumerate() {
        let Some(own) = folder.stat(part)? else {
            return Ok(Found::Nothing);
        };
        let kind = own.st_mode & libc::S_IFMT;
        if at + 1 == parts.len() {
            return Ok(match kind {
                libc::S_IFREG | libc::S_IFLNK => Found::File(Stamp::of(&own)),
                _ => Found::Other,
            });
        }
        if kind != libc::S_IFDIR {
            return Ok(Found::Behind(name.components().take(at + 1).collect()));
        }
        folder = folder.enter(part)?;
    }
    Ok(Found::Other)
}

/// The largest file that [`read`] takes.
const MOST: u64 = 16 << 20;

/// A file as it was read.
#[derive(Debug)]
pub struct Read {
    pub stamp: Stamp,
    pub mode: libc::mode_t,
    pub text: String,
}

/// Reads the text at `name` in the checkout at `top`, if anything is there.
pub fn read(top: &Path, name: &Path) -> anyhow::Result<Option<Read>> {
    let stamp = match look(top, name)? {
        Found::Nothing => return Ok(None),
        Found::File(stamp) => stamp,
        Found::Other | Found::Behind(_) => anyhow::bail!("it is not a file"),
    };
    ensure!(stamp.size as u64 <= MOST, "it is too large");
    let mut parts = parts(name)?;
    let own = parts.pop().context("it has no name")?;
    let mut folder = Folder::open(top)?;
    for part in &parts {
        folder = folder.enter(part)?;
    }
    // One that waits for a writer would never open.
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    let file = folder.file(&own, flags, 0).context("could not read it")?;
    let own = stat(&file)?;
    ensure!(
        own.st_mode & libc::S_IFMT == libc::S_IFREG,
        "it is not a file"
    );
    let mut text = String::new();
    let count = (&file).take(MOST + 1).read_to_string(&mut text);
    ensure!(
        count.context("it is not text")? as u64 <= MOST,
        "it is too large"
    );
    // Neither another file by now, nor written to while it was read.
    ensure!(self::stamp(&file)? == stamp, "it changed just now");
    Ok(Some(Read {
        stamp,
        mode: own.st_mode & 0o7777,
        text,
    }))
}

/// The folders on the way to `name` and its own name there. None of them may lead up, or to what Git keeps.
fn parts(name: &Path) -> io::Result<Vec<CString>> {
    let parts = name.components().map(|part| match part {
        Component::Normal(own) if !own.eq_ignore_ascii_case(".git") => {
            Ok(CString::new(own.as_bytes())?)
        }
        _ => Err(io::Error::other("no file can have this name")),
    });
    parts.collect()
}

/// What a name is to have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum New {
    Nothing,
    /// What this file has. It can be run as a program or not.
    File(PathBuf, bool),
    /// The same, with these permissions.
    Like(PathBuf, libc::mode_t),
    /// A link that leads there.
    Link(PathBuf),
}

/// A file that is to be put somewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Put {
    /// From the top of the checkout on.
    pub name: PathBuf,
    /// What was there when it was looked at.
    pub was: Option<Stamp>,
    pub new: New,
}

/// Puts all of `puts` into the checkout at `top`, the one that has the repository `git` in it.
pub fn all(top: &Path, git: &Path, puts: &[Put]) -> anyhow::Result<()> {
    let folder = Folder::open(top).context("could not open the checkout")?;
    // Whatever its path leads to by now, this is the one that was looked at.
    let own = folder.look(c".git")?.context("it has no .git")?;
    let git = Folder::open(git).context("could not open its .git")?;
    ensure!(own.is(&stamp(&git.0)?), "its .git has been replaced");
    swap(folder, top, puts)
}

/// The same for a checkout that has no repository in it, as a worktree.
pub fn into(top: &Path, puts: &[Put]) -> anyhow::Result<()> {
    swap(
        Folder::open(top).context("could not open the checkout")?,
        top,
        puts,
    )
}

/// Not all could be put back after a failure, and where the rest is.
#[derive(Debug)]
struct Lost(String);

impl std::fmt::Display for Lost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Adds `nothing`, that nothing was done, to why [`all`] or [`into`] failed. That is so unless not all
/// could be put back, which the failure then says itself.
pub fn unless_lost(why: anyhow::Error, nothing: &'static str) -> anyhow::Error {
    match why.is::<Lost>() {
        true => why,
        false => why.context(nothing),
    }
}

fn swap(folder: Folder, top: &Path, puts: &[Put]) -> anyhow::Result<()> {
    let aside = format!(".skel-{}.tmp", uuid::Uuid::new_v4().simple());
    let name = CString::new(aside.as_str())?;
    folder
        .make(&name, 0o700)
        .context("could not create a folder in the checkout")?;
    let mut swap = Swap {
        aside: folder.enter(&name)?,
        top: folder,
        did: vec![],
    };
    let done = swap.all(puts);
    let lost = match &done {
        Ok(()) => {
            swap.forget();
            vec![]
        }
        Err(_) => swap.undo(),
    };
    // It is empty, unless something could not be put back.
    let _ = swap.top.remove(&name, libc::AT_REMOVEDIR);
    if !lost.is_empty() {
        let lost: Vec<_> = lost
            .iter()
            .map(|own| one_row(&own.to_string_lossy()))
            .collect();
        return done.with_context(|| {
            Lost(format!(
                "not everything could be restored. The previous content of {} is in {}",
                lost.join(", "),
                top.join(&aside).display()
            ))
        });
    }
    done
}

/// A step that was done.
enum Did {
    /// A folder was made.
    Made(PathBuf),
    /// An empty one was removed that had these permissions.
    Removed(PathBuf, libc::mode_t),
    /// A file was moved aside, to this name there.
    Moved(PathBuf, CString),
    /// This was put there, and is whole or still being written.
    Put(PathBuf, Stamp, bool),
}

struct Swap {
    top: Folder,
    /// Where what was there goes until all is done.
    aside: Folder,
    did: Vec<Did>,
}

impl Swap {
    fn all(&mut self, puts: &[Put]) -> anyhow::Result<()> {
        let shown = |put: &Put| one_row(&put.name.to_string_lossy());
        let comes = |put: &&Put| put.new != New::Nothing;
        let files: HashSet<&Path> = puts
            .iter()
            .filter(comes)
            .map(|p| p.name.as_path())
            .collect();
        // What goes can be in the way of what comes: a file of a folder, and the other way round.
        for put in puts.iter().filter(|put| !comes(put)) {
            self.take(put).with_context(|| shown(put))?;
            self.tidy(&put.name, |folder| {
                folder.ancestors().any(|own| files.contains(own))
            });
        }
        for put in puts.iter().filter(comes) {
            self.put(put).with_context(|| shown(put))?;
        }
        for put in puts.iter().filter(|put| !comes(put)) {
            self.tidy(&put.name, |_| true);
        }
        Ok(())
    }

    /// Moves what is at the name of `put` aside. It has to be what was looked at.
    fn take(&mut self, put: &Put) -> anyhow::Result<()> {
        let Some(was) = &put.was else {
            return Ok(());
        };
        let (folder, name) = self.reach(&put.name, false)?;
        let aside = CString::new(self.did.len().to_string())?;
        folder.rename(&name, &self.aside, &aside)?;
        self.did.push(Did::Moved(put.name.clone(), aside.clone()));
        let own = self.aside.look(&aside)?;
        ensure!(own.as_ref() == Some(was), "it changed just now");
        Ok(())
    }

    fn put(&mut self, put: &Put) -> anyhow::Result<()> {
        self.take(put)?;
        let (folder, name) = self.reach(&put.name, true)?;
        match &put.new {
            New::Nothing => {}
            New::File(from, runs) => {
                let mode = if *runs { 0o777 } else { 0o666 };
                let mut file = folder.create(&name, mode)?;
                self.did
                    .push(Did::Put(put.name.clone(), stamp(&file)?, false));
                io::copy(&mut File::open(from)?, &mut file)?;
                self.wrote(&file)?;
            }
            New::Like(from, mode) => {
                // Nobody else reads it before it has them.
                let mut file = folder.create(&name, 0o600)?;
                self.did
                    .push(Did::Put(put.name.clone(), stamp(&file)?, false));
                io::copy(&mut File::open(from)?, &mut file)?;
                // SAFETY: the file is open.
                went_well(unsafe { libc::fchmod(file.as_raw_fd(), mode & 0o777) })?;
                self.wrote(&file)?;
            }
            New::Link(to) => {
                folder.link(&name, &CString::new(to.as_os_str().as_bytes())?)?;
                let own = folder.look(&name)?.context("it no longer exists")?;
                self.did.push(Did::Put(put.name.clone(), own, true));
            }
        }
        Ok(())
    }

    /// The `file` that was put last is whole now. By this it is known from one that somebody writes
    /// there since, which can be the same file, or have the number that this one had.
    fn wrote(&mut self, file: &File) -> io::Result<()> {
        if let Some(Did::Put(_, own, whole)) = self.did.last_mut() {
            (*own, *whole) = (stamp(file)?, true);
        }
        Ok(())
    }

    /// Removes the folders around `name` that are empty now, as far as they are `wanted` to go.
    fn tidy(&mut self, name: &Path, wanted: impl Fn(&Path) -> bool) {
        let around = name.ancestors().skip(1);
        for path in around.take_while(|path| *path != Path::new("") && wanted(path)) {
            let Ok((folder, name)) = self.reach(path, false) else {
                break;
            };
            let own = folder.stat(&name).ok().flatten();
            if folder.remove(&name, libc::AT_REMOVEDIR).is_err() {
                break;
            }
            let mode = own.map_or(0o777, |own| own.st_mode & 0o7777);
            self.did.push(Did::Removed(path.into(), mode));
        }
    }

    /// The folder that `name` is in, and its name there. With `make` the folders on the way are made.
    fn reach(&mut self, name: &Path, make: bool) -> io::Result<(Folder, CString)> {
        let mut parts = parts(name)?;
        let own = parts.pop().ok_or(io::ErrorKind::InvalidInput)?;
        let mut folder = self.top.again()?;
        for (at, part) in parts.iter().enumerate() {
            folder = match folder.enter(part) {
                Err(err) if make && err.kind() == io::ErrorKind::NotFound => {
                    folder.make(part, 0o777)?;
                    let made = name.components().take(at + 1).collect();
                    self.did.push(Did::Made(made));
                    folder.enter(part)?
                }
                entered => entered?,
            };
        }
        Ok((folder, own))
    }

    /// All is done, so what was there before goes.
    fn forget(&mut self) {
        for did in std::mem::take(&mut self.did) {
            if let Did::Moved(_, aside) = did {
                let _ = self.aside.remove(&aside, 0);
            }
        }
    }

    /// Undoes all, the last first. Returns the names that could not get back what they had.
    fn undo(&mut self) -> Vec<PathBuf> {
        let mut lost = vec![];
        for did in std::mem::take(&mut self.did).into_iter().rev() {
            let path = match &did {
                Did::Made(path) | Did::Removed(path, _) => path,
                Did::Moved(path, _) | Did::Put(path, ..) => path,
            };
            let reached = self.reach(path, false);
            match (did, reached) {
                (Did::Made(_), Ok((folder, name))) => {
                    let _ = folder.remove(&name, libc::AT_REMOVEDIR);
                }
                (Did::Removed(_, mode), Ok((folder, name))) => {
                    let _ = folder.make(&name, mode);
                }
                (Did::Put(_, own, whole), Ok((folder, name))) => {
                    // Unless somebody wrote it or put another one there since.
                    let ours = |now: Stamp| if whole { now == own } else { now.is(&own) };
                    if folder.look(&name).is_ok_and(|now| now.is_some_and(ours)) {
                        let _ = folder.remove(&name, 0);
                    }
                }
                (Did::Moved(path, aside), Ok((folder, name))) => {
                    let free = folder.look(&name).is_ok_and(|now| now.is_none());
                    if !free || self.aside.rename(&aside, &folder, &name).is_err() {
                        lost.push(path);
                    }
                }
                (Did::Moved(path, _), Err(_)) => lost.push(path),
                (_, Err(_)) => {}
            }
        }
        lost
    }
}

/// An open folder. What is in it is reached from here by one name at a time.
struct Folder(File);

impl Folder {
    fn open(path: &Path) -> io::Result<Self> {
        let mut own = File::options();
        own.read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        own.open(path).map(Self)
    }

    fn again(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    fn enter(&self, name: &CStr) -> io::Result<Self> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        self.file(name, flags, 0).map(Self)
    }

    /// Makes a file where there is none.
    fn create(&self, name: &CStr, mode: libc::c_uint) -> io::Result<File> {
        let new = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL;
        self.file(name, new | libc::O_NOFOLLOW | libc::O_CLOEXEC, mode)
    }

    fn file(&self, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<File> {
        // SAFETY: the name ends with a zero, and what is opened is owned by the file alone.
        unsafe {
            let own = libc::openat(self.0.as_raw_fd(), name.as_ptr(), flags, mode);
            went_well(own)?;
            Ok(File::from_raw_fd(own))
        }
    }

    fn make(&self, name: &CStr, mode: libc::mode_t) -> io::Result<()> {
        // SAFETY: the name ends with a zero.
        went_well(unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), mode) })
    }

    fn link(&self, name: &CStr, to: &CStr) -> io::Result<()> {
        // SAFETY: both end with a zero.
        went_well(unsafe { libc::symlinkat(to.as_ptr(), self.0.as_raw_fd(), name.as_ptr()) })
    }

    fn remove(&self, name: &CStr, flags: libc::c_int) -> io::Result<()> {
        // SAFETY: the name ends with a zero.
        went_well(unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), flags) })
    }

    fn rename(&self, name: &CStr, folder: &Self, to: &CStr) -> io::Result<()> {
        let (from, there) = (self.0.as_raw_fd(), folder.0.as_raw_fd());
        // SAFETY: both names end with a zero.
        went_well(unsafe { libc::renameat(from, name.as_ptr(), there, to.as_ptr()) })
    }

    fn look(&self, name: &CStr) -> io::Result<Option<Stamp>> {
        Ok(self.stat(name)?.as_ref().map(Stamp::of))
    }

    /// What `name` is, and not what it leads to.
    fn stat(&self, name: &CStr) -> io::Result<Option<libc::stat>> {
        let link = libc::AT_SYMLINK_NOFOLLOW;
        // SAFETY: a `stat` can be all zeros, and the call writes to nothing else.
        unsafe {
            let mut own: libc::stat = std::mem::zeroed();
            let told = libc::fstatat(self.0.as_raw_fd(), name.as_ptr(), &mut own, link);
            match went_well(told) {
                Ok(()) => Ok(Some(own)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err),
            }
        }
    }
}

fn stamp(file: &File) -> io::Result<Stamp> {
    Ok(Stamp::of(&stat(file)?))
}

fn stat(file: &File) -> io::Result<libc::stat> {
    // SAFETY: as above.
    unsafe {
        let mut own: libc::stat = std::mem::zeroed();
        went_well(libc::fstat(file.as_raw_fd(), &mut own))?;
        Ok(own)
    }
}

fn went_well(returned: libc::c_int) -> io::Result<()> {
    match returned {
        -1 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
#[path = "swap_tests.rs"]
mod tests;
