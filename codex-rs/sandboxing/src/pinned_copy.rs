//! macOS has no `/proc/self/exe`, so nothing starts the file that a process runs once another one is
//! at its path. Skel keeps a copy of that file in its home, where no command writes, and starts it.
//!
//! The copy is a clone, which takes no space on the disk of the home. It is one for each version and
//! not for each session, since macOS checks a program at its first start, which takes seconds for a
//! large one. A hard link would not do: macOS lets others write into a program that runs.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use std::time::SystemTime;

/// The path to start, and the lock that says this process may still do so.
static PINNED: OnceLock<(PathBuf, Option<File>)> = OnceLock::new();

const NAME: &str = "skel";
/// A copy that no process holds stays this long, for somebody who goes between two versions.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// Keep a copy of the program that this process runs in `folder`, which no command may write. The
/// first call counts.
///
/// Where no copy can be made, as in a home that is read-only, the file goes by its number. That
/// leads nowhere once another file is at the path, so then nothing starts.
pub fn pin_itself(folder: &Path) -> io::Result<()> {
    if PINNED.get().is_some() {
        return Ok(());
    }
    let own = running()?;
    let pinned = match keep(folder, own) {
        Ok((path, lock)) => (path, Some(lock)),
        Err(_) => (format!("/.vol/{}/{}", own.0, own.1).into(), None),
    };
    let _ = PINNED.set(pinned);
    Ok(())
}

pub(crate) fn pinned() -> Option<&'static Path> {
    PINNED.get().map(|(path, _)| path.as_path())
}

/// Device and number of the file that this code was loaded from, whatever is at its path by now.
fn running() -> io::Result<(u64, u64)> {
    /// `proc_regionwithpathinfo` in `sys/proc_info.h`. The first part says where the region is.
    #[repr(C)]
    struct Region {
        place: [u64; 12],
        file: libc::vnode_info_path,
    }
    const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
    let size = size_of::<Region>() as libc::c_int;
    // SAFETY: all of it is plain numbers, for which zero is a value.
    let mut region: Region = unsafe { std::mem::zeroed() };
    // SAFETY: the system writes at most `size` bytes to a buffer of that size.
    let written = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            PROC_PIDREGIONPATHINFO,
            running as *const () as u64,
            (&raw mut region).cast(),
            size,
        )
    };
    if written != size {
        return Err(io::Error::last_os_error());
    }
    let file = region.file.vip_vi.vi_stat;
    match file.vst_ino {
        0 => Err(io::Error::other("cannot tell which file this program is")),
        number => Ok((u64::from(file.vst_dev), number)),
    }
}

/// The copy of the file `own` in `folder`, made if it is not there, and the lock on it.
fn keep(folder: &Path, own: (u64, u64)) -> io::Result<(PathBuf, File)> {
    // A command can have changed the path since this process started, so the file decides.
    let source = File::open(std::env::current_exe()?)?;
    let about = source.metadata()?;
    if (about.dev(), about.ino()) != own {
        return Err(io::Error::other("another program is at the path"));
    }
    std::fs::create_dir_all(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    // Started from a copy already, as for `/new`.
    let current = std::env::current_exe()?.canonicalize()?;
    let name = match current.parent().and_then(Path::parent) {
        Some(above) if above == folder.canonicalize()? => {
            let own = current.parent().and_then(Path::file_name);
            own.unwrap_or_default().to_owned()
        }
        // Whatever changes a file changes the last of these, which nobody can set.
        _ => format!(
            "{}-{}-{}-{}.{}",
            own.0,
            own.1,
            about.len(),
            about.ctime(),
            about.ctime_nsec()
        )
        .into(),
    };
    let place = folder.join(name);
    let copy = place.join(NAME);
    // Another process can remove it between a look and the lock, or make it at the same time.
    for _ in 0..5 {
        match hold(&copy, about.len()) {
            Ok(lock) => {
                clean(folder, &place);
                return Ok((copy, lock));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        let new = folder.join(format!(".new-{}", std::process::id()));
        let made = make(&source, &new).and_then(|()| std::fs::rename(&new, &place));
        let _ = std::fs::remove_dir_all(&new);
        // One that another process made in the meantime is as good.
        if let Err(err) = made
            && !copy.exists()
        {
            return Err(err);
        }
    }
    Err(io::Error::other("the copy went away again and again"))
}

/// A lock on `copy` for as long as this process runs. No process that it starts has it.
fn hold(copy: &Path, len: u64) -> io::Result<File> {
    let file = File::open(copy)?;
    file.lock_shared()?;
    let (held, there) = (file.metadata()?, copy.symlink_metadata()?);
    if (held.dev(), held.ino()) != (there.dev(), there.ino()) {
        return Err(io::ErrorKind::NotFound.into());
    }
    // SAFETY: geteuid has no preconditions.
    if !held.is_file() || held.len() != len || held.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other("the copy is not one of this program"));
    }
    // Says when it was last of use.
    let _ = file.set_modified(SystemTime::now());
    Ok(file)
}

/// Put a copy of `source` in the new folder `place`.
fn make(source: &File, place: &Path) -> io::Result<()> {
    // What a process with the same number left behind.
    let _ = std::fs::remove_dir_all(place);
    std::fs::create_dir(place)?;
    let copy = place.join(NAME);
    let name = std::ffi::CString::new(copy.as_os_str().as_bytes())?;
    // SAFETY: the name ends with a zero, and the file is open.
    let cloned =
        unsafe { libc::fclonefileat(source.as_raw_fd(), libc::AT_FDCWD, name.as_ptr(), 0) };
    if cloned != 0 {
        // The home is on another disk, or on one that has no clones.
        let mut source = source.try_clone()?;
        io::Seek::rewind(&mut source)?;
        io::copy(&mut source, &mut File::create_new(&copy)?)?;
    }
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o500))
}

/// Remove the copies in `folder` that nobody uses or used lately, but not `own`.
fn clean(folder: &Path, own: &Path) {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    for place in entries.map(|entry| entry.path()) {
        let copy = place.join(NAME);
        let old = |path: &Path| {
            let changed = path
                .symlink_metadata()
                .and_then(|own| own.modified())
                .ok()?;
            Some(changed.elapsed().ok()? > KEPT)
        };
        if place == own {
            continue;
        }
        match File::open(&copy) {
            // Whoever waits for the lock looks again once it has it.
            Ok(file) => {
                if old(&copy) == Some(true) && file.try_lock().is_ok() {
                    let _ = std::fs::remove_dir_all(&place);
                }
            }
            Err(_) if old(&place) == Some(true) => {
                let _ = std::fs::remove_dir_all(&place);
            }
            Err(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "pinned_copy_tests.rs"]
mod tests;
