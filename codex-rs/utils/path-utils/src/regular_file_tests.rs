#![cfg(test)]

use super::RegularFileMode;
use super::Replaceable;
use super::open_regular_file_with_validation;
use super::replace_contents;
use super::replace_regular_file;
use pretty_assertions::assert_eq;
use std::io;
use std::io::Cursor;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use tempfile::TempDir;

#[test]
fn replace_preserves_contents_when_metadata_is_denied() -> std::io::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().join("existing");
    std::fs::write(&path, b"original")?;

    let error = open_regular_file_with_validation(&path, RegularFileMode::Replace, |_, _| {
        Err(std::io::ErrorKind::PermissionDenied.into())
    })
    .expect_err("metadata should be denied");
    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(std::fs::read(&path)?, b"original");
    Ok(())
}

/// A file on a disk that takes `room` more bytes, once, and then only bytes that go back.
struct FullDisk {
    file: Cursor<Vec<u8>>,
    room: usize,
    failed: bool,
    /// Whether old bytes are written elsewhere, so that replacing them needs room too.
    copies: bool,
}

impl Read for FullDisk {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.file.read(buffer)
    }
}

impl Seek for FullDisk {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.file.seek(to)
    }
}

impl Write for FullDisk {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let end = self.file.get_ref().len() as u64;
        let needs_room = self.copies || self.file.position() >= end;
        if self.failed || !needs_room {
            return self.file.write(bytes);
        }
        if self.room == 0 {
            self.failed = true;
            return Err(io::ErrorKind::StorageFull.into());
        }
        // One byte at a time, so that a write can fail anywhere.
        self.room -= 1;
        self.file.write(&bytes[..1])
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Replaceable for FullDisk {
    fn resize(&mut self, len: u64) -> io::Result<()> {
        self.file.get_mut().resize(len as usize, 0);
        Ok(())
    }
}

#[test]
fn a_full_disk_leaves_the_old_contents() {
    let old = b"the old contents";
    for new in [
        b"new".as_slice(),
        b"sixteen new byte",
        b"new contents that are longer",
    ] {
        for copies in [false, true] {
            let needed = if copies {
                new.len()
            } else {
                new.len().saturating_sub(old.len())
            };
            for room in 0..=needed {
                let mut disk = FullDisk {
                    file: Cursor::new(old.to_vec()),
                    room,
                    failed: false,
                    copies,
                };
                let result = replace_contents(&mut disk, new);
                let (expected, kind) = if room == needed {
                    (new, None)
                } else {
                    (old.as_slice(), Some(io::ErrorKind::StorageFull))
                };
                assert_eq!(result.map_err(|err| err.kind()).err(), kind);
                assert_eq!(
                    disk.file.get_ref(),
                    expected,
                    "room {room}, copies {copies}"
                );
            }
        }
    }
}

#[test]
fn replacing_a_file_keeps_the_file_itself() -> io::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().join("file");
    let other_name = directory.path().join("other name");
    replace_regular_file(&path, b"created")?;
    std::fs::hard_link(&path, &other_name)?;
    for contents in [b"longer than before".as_slice(), b"short", b""] {
        replace_regular_file(&path, contents)?;
        assert_eq!(std::fs::read(&other_name)?, contents);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_can_be_replaced() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let directory = TempDir::new()?;
    let path = directory.path().join("file");
    std::fs::write(&path, "old contents")?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o200))?;
    replace_regular_file(&path, b"new")?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    assert_eq!(std::fs::read(&path)?, b"new");
    Ok(())
}
