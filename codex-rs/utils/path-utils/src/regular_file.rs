//! Regular file opens for ordinary I/O and reads that reject a final symlink.

use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::path::Path;

#[derive(Clone, Copy)]
pub enum RegularFileMode {
    Read,
    /// Only the final path component is protected against symlink traversal.
    ReadNoFollow,
    /// Create or truncate the file, following symlinks.
    Replace,
    /// Create the file or open it as it is, for [`replace_contents`], following symlinks.
    Update {
        readable: bool,
    },
}

/// Open without waiting for a Unix FIFO writer or allowing Windows pipe impersonation.
pub fn open_regular_file(path: &Path, mode: RegularFileMode) -> io::Result<File> {
    open_regular_file_with_validation(path, mode, validate_regular_file)
}

fn open_regular_file_with_validation(
    path: &Path,
    mode: RegularFileMode,
    validate: impl FnOnce(&File, &Path) -> io::Result<()>,
) -> io::Result<File> {
    let mut options = OpenOptions::new();
    match mode {
        RegularFileMode::Read | RegularFileMode::ReadNoFollow => {
            options.read(true);
        }
        RegularFileMode::Replace => {
            options.write(true).create(true).truncate(false);
        }
        RegularFileMode::Update { readable } => {
            options
                .read(readable)
                .write(true)
                .create(true)
                .truncate(false);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = match mode {
            RegularFileMode::ReadNoFollow => libc::O_NONBLOCK | libc::O_NOFOLLOW,
            RegularFileMode::Read | RegularFileMode::Replace | RegularFileMode::Update { .. } => {
                libc::O_NONBLOCK
            }
        };
        options.custom_flags(flags);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
        options.security_qos_flags(SECURITY_IDENTIFICATION);
        if matches!(mode, RegularFileMode::ReadNoFollow) {
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
    }
    let file = options.open(path)?;
    validate(&file, path)?;
    // Metadata access can be denied even when opening the file for writing succeeds.
    if matches!(mode, RegularFileMode::Replace) {
        file.set_len(/*size*/ 0)?;
    }
    Ok(file)
}

/// A file whose contents [`replace_contents`] can replace.
pub trait Replaceable: Read + Write + Seek {
    fn resize(&mut self, len: u64) -> io::Result<()>;
}

impl Replaceable for File {
    fn resize(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)
    }
}

/// Replaces what is in `file`, or leaves it as it was, as when the disk is full.
///
/// What goes past the old end is written first, so the space is there before an old byte is lost.
/// The rest takes the place of old bytes, which can still fail where a file system writes them
/// elsewhere. The old bytes then go back, which needs a `file` that is open for reading too.
/// This guards against a failed write, not against a crash in the middle of one. On Linux the
/// file system of `codex-exec-server` guards against that by replacing the file as a whole, and
/// uses this for the files it cannot replace, such as one with hard links. On macOS and Windows
/// this is still the only write.
pub fn replace_contents(file: &mut impl Replaceable, contents: &[u8]) -> io::Result<()> {
    let old_len = file.seek(SeekFrom::End(0))?;
    let shared = usize::try_from(old_len).map_or(contents.len(), |len| len.min(contents.len()));
    let (head, tail) = contents.split_at(shared);
    if let Err(err) = file.write_all(tail) {
        file.resize(old_len)?;
        return Err(err);
    }
    let mut old_head = Vec::new();
    file.rewind()?;
    let readable = Read::by_ref(file)
        .take(shared as u64)
        .read_to_end(&mut old_head);
    let replaced = file
        .rewind()
        .and_then(|()| file.write_all(head))
        .and_then(|()| file.resize(contents.len() as u64));
    let Err(err) = replaced else {
        return Ok(());
    };
    let restored = readable
        .and_then(|_| file.rewind())
        .and_then(|()| file.write_all(&old_head))
        .and_then(|()| file.resize(old_len));
    match restored {
        Ok(()) => Err(err),
        Err(restore) => Err(io::Error::new(
            err.kind(),
            format!(
                "{err}; the file is damaged, as its old contents could not be put back: {restore}"
            ),
        )),
    }
}

/// Opens a regular file and [replaces its contents](replace_contents), creating it if need be.
pub fn replace_regular_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let open = |readable| open_regular_file(path, RegularFileMode::Update { readable });
    let mut file = match open(true) {
        // It may be writable and not readable.
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => open(false)?,
        opened => opened?,
    };
    replace_contents(&mut file, contents)
}

/// Validate the opened handle so a path change cannot redirect the check.
pub fn validate_regular_file(file: &File, path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::FILE_TYPE_DISK;
        use windows_sys::Win32::Storage::FileSystem::GetFileType;

        // SAFETY: file owns this handle for the duration of the call.
        if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("path `{}` is not a disk file", path.display()),
            ));
        }
    }
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path `{}` is not a file", path.display()),
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "regular_file_tests.rs"]
mod tests;
