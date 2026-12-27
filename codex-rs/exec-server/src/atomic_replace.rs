//! Replaces a file as a whole, so that a crash leaves the old file or the new one, never a mix.
//!
//! The new contents go to a temporary file beside the target. It is given the target's owner, mode
//! and extended attributes, synced, and renamed over the target; then the directory is synced.
//! Whatever stops that leaves nothing behind and [`Attempt::InPlace`] tells the caller to write
//! into the file as before, which also reports the error, if there is one.
//!
//! Linux only. On macOS the same steps would work once the attributes are copied with `fcopyfile`
//! (`COPYFILE_ACL | COPYFILE_XATTR`) and [`Staged::publish`] uses `RENAME_EXCL` for a new file;
//! neither can be built or run where this was written.

use codex_utils_path::RegularFileMode;
use codex_utils_path::open_regular_file;
use codex_utils_path::replace_contents;
use rustix::fs::AtFlags;
use rustix::fs::Gid;
use rustix::fs::IFlags;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::RenameFlags;
use rustix::fs::Stat;
use rustix::fs::Uid;
use rustix::fs::XattrFlags;
use rustix::fs::fchmod;
use rustix::fs::fchown;
use rustix::fs::fgetxattr;
use rustix::fs::flistxattr;
use rustix::fs::fremovexattr;
use rustix::fs::fsetxattr;
use rustix::fs::fstat;
use rustix::fs::ioctl_getflags;
use rustix::fs::ioctl_setflags;
use rustix::fs::openat;
use rustix::fs::renameat;
use rustix::fs::renameat_with;
use rustix::fs::statat;
use rustix::fs::unlinkat;
use rustix::io::Errno;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use uuid::Uuid;

/// A leftover file with this name is a write that did not finish. It can be deleted.
const TEMPORARY_PREFIX: &str = ".skel-";
const TEMPORARY_SUFFIX: &str = ".tmp";

/// The owner that stands for every owner a user namespace cannot name, as in the sandbox.
/// Two files that show it may have different owners.
const OVERFLOW_ID: u32 = 65534;

/// Extended attributes and their lists are at most 64 KiB on Linux.
const MAX_ATTRIBUTE_BYTES: usize = 1 << 17;

/// What [`replace`] did.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Attempt {
    /// The name holds the new contents, and they are on disk.
    Replaced,
    /// Nothing changed and no temporary file is left. Write into the file, as before.
    InPlace {
        /// The file did not exist, so that writing it in place creates it.
        is_new: bool,
    },
}

/// The steps of a replacement, in order, for tests to watch and to fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Create,
    Write,
    Attributes,
    SyncFile,
    Rename,
    SyncDirectory,
}

#[cfg(not(test))]
fn reached(_at: impl AsFd, _step: Step) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
fn reached(at: impl AsFd, step: Step) -> io::Result<()> {
    tests::reached(at, step)
}

/// Replaces `leaf` in `directory` by a new file with `contents`, or changes nothing.
///
/// An error means that the new file is in place and could not be made durable.
pub(crate) fn replace(directory: &OwnedFd, leaf: &OsStr, contents: &[u8]) -> io::Result<Attempt> {
    // Opening the file for writing comes first: a rename would replace a file that is read-only
    // or immutable, and writing in place refuses it.
    let existing = match open_existing(directory, leaf) {
        Ok(existing) => Some(existing),
        Err(Errno::NOENT) => None,
        Err(_) => return Ok(Attempt::InPlace { is_new: false }),
    };
    let is_new = existing.is_none();
    let staged = match &existing {
        Some(existing) => Staged::over(directory, existing, contents),
        None => Staged::new_file(directory, contents),
    };
    publish(staged, leaf, is_new)
}

/// Creates `leaf` as a whole if it does not exist, and leaves a file that does to be written in
/// place.
///
/// For a write that was approved to run outside the sandbox. A command that still runs inside may
/// have this very file mounted read-only. A rename over the file would remove that mount.
pub(crate) fn create(directory: &OwnedFd, leaf: &OsStr, contents: &[u8]) -> io::Result<Attempt> {
    match statat(directory, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Err(Errno::NOENT) => publish(
            Staged::new_file(directory, contents),
            leaf,
            /*is_new*/ true,
        ),
        _ => Ok(Attempt::InPlace { is_new: false }),
    }
}

fn publish(staged: io::Result<Staged<'_>>, leaf: &OsStr, is_new: bool) -> io::Result<Attempt> {
    let published = staged.and_then(|staged| {
        let directory = staged.directory;
        staged.publish(leaf).map(|()| directory)
    });
    match published {
        Ok(directory) => sync_directory(directory).map(|()| Attempt::Replaced),
        Err(err) => {
            tracing::debug!("writing {leaf:?} in place, as it cannot be done as a whole: {err}");
            Ok(Attempt::InPlace { is_new })
        }
    }
}

/// Writes `contents` to `path` through any links: a link stays and the file it names is replaced.
pub(crate) fn write_followed(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = resolve(path);
    let mut may_be_new = true;
    if let Some((directory, leaf)) = &target {
        match replace(directory, leaf, contents)? {
            Attempt::Replaced => return Ok(()),
            Attempt::InPlace { is_new } => may_be_new = is_new,
        }
    }
    let open = |readable| open_regular_file(path, RegularFileMode::Update { readable });
    let mut file = match open(true) {
        // It may be writable and not readable.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => open(false)?,
        opened => opened?,
    };
    replace_contents(&mut file, contents)?;
    sync_file(&file)?;
    if may_be_new
        && let Ok(real) = std::fs::canonicalize(path)
        && let Some(parent) = real.parent()
    {
        sync_directory_at(parent)?;
    }
    Ok(())
}

/// Creates the directory `path`, and with `recursive` the missing ones above it, and syncs what
/// holds them, so that a file made in them survives a power loss.
pub(crate) fn create_directory(path: &Path, recursive: bool) -> io::Result<()> {
    if !recursive {
        std::fs::create_dir(path)?;
        return path.parent().map_or(Ok(()), sync_directory_at);
    }
    let missing = path.ancestors().take_while(|above| !above.exists());
    let missing = missing.count();
    std::fs::create_dir_all(path)?;
    let mut holders = path.ancestors().skip(1).take(missing);
    holders.try_for_each(sync_directory_at)
}

/// The directory that holds the file `path` leads to, and the file's name in it.
///
/// `None` keeps the in-place route: a link that names nothing, a missing parent, a name that
/// cannot be a file.
fn resolve(path: &Path) -> Option<(OwnedFd, OsString)> {
    let real = match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name()?;
            // `dir/missing/.` and `dir/missing/` do not name a file to create.
            let names_a_file = path.as_os_str().as_bytes().ends_with(name.as_bytes());
            if !names_a_file || path.symlink_metadata().is_ok() {
                return None;
            }
            std::fs::canonicalize(path.parent()?).ok()?.join(name)
        }
        Err(_) => return None,
    };
    let directory = rustix::fs::open(
        real.parent()?,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .ok()?;
    Some((directory, real.file_name()?.to_os_string()))
}

fn open_existing(directory: &OwnedFd, leaf: &OsStr) -> rustix::io::Result<File> {
    openat(
        directory,
        leaf,
        OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(File::from)
}

/// A complete temporary file beside its target. Dropping it removes it.
struct Staged<'a> {
    directory: &'a OwnedFd,
    name: OsString,
    file: File,
    /// The file to replace; `None` for a target that does not exist.
    replaces: Option<Stat>,
    published: bool,
}

impl<'a> Staged<'a> {
    /// Stages a file to replace `existing`, which it matches in all but contents.
    fn over(directory: &'a OwnedFd, existing: &File, contents: &[u8]) -> io::Result<Self> {
        let old = fstat(existing)?;
        let unsuitable = |reason| Err(io::Error::other(reason));
        if old.st_mode & libc::S_IFMT != libc::S_IFREG {
            return unsuitable("not a regular file");
        }
        if old.st_nlink > 1 {
            return unsuitable("the file has other names, which must see what is written");
        }
        if old.st_mode & (libc::S_ISUID | libc::S_ISGID) != 0 {
            return unsuitable(
                "writing in place clears these bits, and a new file would keep them",
            );
        }
        if old.st_uid == OVERFLOW_ID || old.st_gid == OVERFLOW_ID {
            return unsuitable("the owner may be one that this process cannot name");
        }
        let mut staged = Self::create(directory, Mode::from_raw_mode(0o600), Some(old))?;
        staged.write(contents)?;
        reached(directory, Step::Attributes)?;
        staged.match_attributes(existing, &old)?;
        staged.sync()?;
        Ok(staged)
    }

    /// Stages a file for a name that is free. The umask applies, as when a file is created.
    fn new_file(directory: &'a OwnedFd, contents: &[u8]) -> io::Result<Self> {
        let mut staged = Self::create(
            directory,
            Mode::from_raw_mode(0o666),
            /*replaces*/ None,
        )?;
        staged.write(contents)?;
        staged.sync()?;
        Ok(staged)
    }

    // The same process creates this file, in the same directory, as writes the target: a sandbox
    // that forbids one forbids the other.
    fn create(directory: &'a OwnedFd, mode: Mode, replaces: Option<Stat>) -> io::Result<Self> {
        reached(directory, Step::Create)?;
        let name = format!(
            "{TEMPORARY_PREFIX}{}{TEMPORARY_SUFFIX}",
            Uuid::new_v4().simple()
        );
        let file = openat(
            directory,
            name.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            mode,
        )?;
        Ok(Self {
            directory,
            name: name.into(),
            file: File::from(file),
            replaces,
            published: false,
        })
    }

    fn write(&mut self, contents: &[u8]) -> io::Result<()> {
        reached(self.directory, Step::Write)?;
        self.file.write_all(contents)
    }

    fn sync(&self) -> io::Result<()> {
        reached(self.directory, Step::SyncFile)?;
        sync_file(&self.file)
    }

    fn match_attributes(&self, existing: &File, old: &Stat) -> io::Result<()> {
        let new = fstat(&self.file)?;
        let owner = (new.st_uid != old.st_uid).then(|| Uid::from_raw(old.st_uid));
        let group = (new.st_gid != old.st_gid).then(|| Gid::from_raw(old.st_gid));
        if owner.is_some() || group.is_some() {
            fchown(&self.file, owner, group)?;
        }
        copy_extended_attributes(existing, &self.file)?;
        // Btrfs sets the no-compression flag by itself on a file that does not compress well.
        let flags = inode_flags(existing);
        if let Some(flags) = flags.filter(|_| flags != inode_flags(&self.file)) {
            ioctl_setflags(&self.file, flags)?;
        }
        // Last: a change of owner clears mode bits, an access list sets them, and a mode without
        // write permission would refuse the attributes.
        fchmod(&self.file, Mode::from_raw_mode(old.st_mode & 0o7777))?;

        let new = fstat(&self.file)?;
        let same = (new.st_mode, new.st_uid, new.st_gid) == (old.st_mode, old.st_uid, old.st_gid)
            && extended_attributes(&self.file)? == extended_attributes(existing)?
            && inode_flags(&self.file) == inode_flags(existing);
        if same {
            Ok(())
        } else {
            Err(io::Error::other(
                "the new file could not be made to match the old one",
            ))
        }
    }

    /// Gives the staged file its name. On an error the name is as it was.
    fn publish(mut self, leaf: &OsStr) -> io::Result<()> {
        reached(self.directory, Step::Rename)?;
        match &self.replaces {
            Some(old) => {
                // The name must still be the file that was opened, not one put there since.
                let named = statat(self.directory, leaf, AtFlags::SYMLINK_NOFOLLOW)?;
                if (named.st_dev, named.st_ino) != (old.st_dev, old.st_ino) {
                    return Err(io::Error::other("the file was replaced meanwhile"));
                }
                renameat(self.directory, &self.name, self.directory, leaf)?;
            }
            None => renameat_with(
                self.directory,
                &self.name,
                self.directory,
                leaf,
                RenameFlags::NOREPLACE,
            )?,
        }
        self.published = true;
        Ok(())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = unlinkat(self.directory, &self.name, AtFlags::empty());
        }
    }
}

/// Makes the attributes of `to` those of `from`. They carry access control lists on Linux.
fn copy_extended_attributes(from: &File, to: &File) -> io::Result<()> {
    let wanted = extended_attributes(from)?;
    let present = extended_attributes(to)?;
    for name in present.keys().filter(|name| !wanted.contains_key(*name)) {
        fremovexattr(to, name.as_os_str())?;
    }
    for (name, value) in &wanted {
        if present.get(name) == Some(value) {
            continue;
        }
        // Labels and capabilities are the system's to give, and writing in place drops some.
        if name.as_bytes().starts_with(b"security.") {
            return Err(io::Error::other("a security attribute differs"));
        }
        fsetxattr(to, name.as_os_str(), value, XattrFlags::empty())?;
    }
    Ok(())
}

fn extended_attributes(file: &File) -> io::Result<BTreeMap<OsString, Vec<u8>>> {
    let names = match read_attribute(|buffer| flistxattr(file, buffer)) {
        Ok(names) => names,
        // The file system has none.
        Err(Errno::NOTSUP) => return Ok(BTreeMap::new()),
        Err(err) => return Err(err.into()),
    };
    names
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| {
            let name = OsStr::from_bytes(name);
            let value = read_attribute(|buffer| fgetxattr(file, name, buffer))?;
            Ok((name.to_os_string(), value))
        })
        .collect()
}

fn read_attribute(
    mut read: impl FnMut(&mut [u8]) -> rustix::io::Result<usize>,
) -> rustix::io::Result<Vec<u8>> {
    let mut buffer = vec![0; 256];
    loop {
        match read(&mut buffer) {
            Ok(len) => {
                buffer.truncate(len);
                return Ok(buffer);
            }
            Err(Errno::RANGE) if buffer.len() < MAX_ATTRIBUTE_BYTES => {
                buffer.resize(buffer.len() * 2, 0);
            }
            Err(err) => return Err(err),
        }
    }
}

/// Flags such as no-copy-on-write and compression, which a new file takes from its directory.
/// `None` where the file system has none; both files are on the same one.
fn inode_flags(file: &File) -> Option<IFlags> {
    ioctl_getflags(file).ok()
}

/// Syncs a file that was written. A file that cannot be synced at all is not an error.
pub(crate) fn sync_file(file: &File) -> io::Result<()> {
    reached(file, Step::SyncFile)?;
    ignore_unsupported(file.sync_all())
}

/// Syncs a directory after an entry in it changed, so that the change survives a power loss.
///
/// A directory that cannot be opened for reading is left alone.
pub(crate) fn sync_directory(directory: impl AsFd) -> io::Result<()> {
    // The descriptor at hand only names the directory (`O_PATH`), which is not enough to sync it.
    sync_opened_directory(openat(directory, ".", SYNC_DIRECTORY, Mode::empty()))
}

/// [`sync_directory`] for the directory at `path`.
pub(crate) fn sync_directory_at(path: &Path) -> io::Result<()> {
    sync_opened_directory(rustix::fs::open(path, SYNC_DIRECTORY, Mode::empty()))
}

const SYNC_DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

fn sync_opened_directory(opened: rustix::io::Result<OwnedFd>) -> io::Result<()> {
    match opened {
        Ok(directory) => {
            reached(&directory, Step::SyncDirectory)?;
            ignore_unsupported(File::from(directory).sync_all())
        }
        Err(_) => Ok(()),
    }
}

fn ignore_unsupported(synced: io::Result<()>) -> io::Result<()> {
    match synced {
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) =>
        {
            Ok(())
        }
        synced => synced,
    }
}

#[cfg(test)]
#[path = "atomic_replace_tests.rs"]
mod tests;
