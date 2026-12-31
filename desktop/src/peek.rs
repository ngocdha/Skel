//! Reads a file for the person to look at beside the session. A model writes the names and a
//! repository can hold links, so only a regular file inside the session's folder is read, and
//! nothing waits for a pipe or a device. What is wrong is told in words.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::io::Read as _;
use std::os::fd::AsRawFd as _;
use std::os::fd::FromRawFd as _;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;

use skel_events::printable;

/// The largest file that is shown, in bytes.
const MOST: u64 = 2 << 20;

fn cannot(err: io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => "There is no such file.".into(),
        _ => format!("Couldn't read this file: {err}"),
    }
}

const OTHER: &str = "This isn't a regular file, so Skel doesn't open it.";

/// Where the file `path` names in `folder` really is, if that is in there too and a regular file.
pub fn find(folder: &Path, path: &Path) -> Result<PathBuf, String> {
    let root = folder.canonicalize().map_err(cannot)?;
    let real = root.join(path).canonicalize().map_err(cannot)?;
    if !real.starts_with(&root) {
        return Err("This file is outside the session's folder, so it isn't opened here.".into());
    }
    // Before it is opened, which a device could take for more than a look.
    let kind = real.symlink_metadata().map_err(cannot)?.file_type();
    if kind.is_dir() {
        return Err("This is a folder.".into());
    }
    match kind.is_file() {
        true => Ok(real),
        false => Err(OTHER.into()),
    }
}

/// The text of the file `path` names in `folder`, as it can be shown, or why there is none. It can
/// take as long as the disk does.
pub fn read(folder: &Path, path: &Path) -> Result<String, String> {
    let real = find(folder, path)?;
    let root = folder.canonicalize().map_err(cannot)?;
    let inside = real.strip_prefix(&root).map_err(|err| err.to_string())?;
    let file = open(&root, inside).map_err(cannot)?;
    let own = file.metadata().map_err(cannot)?;
    if !own.is_file() {
        return Err(OTHER.into());
    }
    let large = |size: u64| {
        // Never as much as the most, which would be shown.
        let size = (size as f64 / f64::from(1 << 20) * 10.0).ceil() / 10.0;
        let most = MOST >> 20;
        Err(format!(
            "This file has {size:.1} MB. Files of up to {most} MB are shown here."
        ))
    };
    if own.len() > MOST {
        return large(own.len());
    }
    let mut bytes = vec![];
    // It can grow while it is read.
    let read = file.take(MOST + 1).read_to_end(&mut bytes);
    read.map_err(cannot)?;
    if bytes.len() as u64 > MOST {
        return large(bytes.len() as u64);
    }
    if bytes.contains(&0) {
        return Err("This file isn't text.".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    Ok(printable(&text.replace("\r\n", "\n")))
}

/// Opens the file `inside` of `root`, where neither has a link in it. One part is opened in the
/// other and no link is followed, so nothing that a command puts there meanwhile leads elsewhere.
fn open(root: &Path, inside: &Path) -> io::Result<File> {
    let flags =
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC;
    let mut at = OwnedFd::from(File::open(root)?);
    for part in inside {
        let name = CString::new(part.as_bytes())?;
        // SAFETY: the folder is open for as long as `at` is, and the name ends in a zero.
        let own = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), flags) };
        if own < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: it was opened just now, and nobody else has it.
        at = unsafe { OwnedFd::from_raw_fd(own) };
    }
    Ok(File::from(at))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::time::Duration;
    use std::time::Instant;

    use super::*;

    fn folder() -> tempfile::TempDir {
        let own = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(own.path().join("w/src")).unwrap();
        std::fs::write(own.path().join("w/src/a.rs"), "one\r\ntwo\u{202e}\n").unwrap();
        std::fs::write(own.path().join("secret"), "s3cret").unwrap();
        own
    }

    fn of(folder: &tempfile::TempDir, path: &str) -> Result<String, String> {
        read(&folder.path().join("w"), Path::new(path))
    }

    #[test]
    fn a_file_is_read_as_it_can_be_shown() {
        let own = folder();
        let text = Ok("one\ntwo\\u{202e}\n".into());
        assert_eq!(of(&own, "src/a.rs"), text);
        // By its whole path, also where the folder is reached through a link.
        let whole = own.path().join("w/src/a.rs");
        assert_eq!(of(&own, whole.to_str().unwrap()), text);
        symlink(own.path().join("w"), own.path().join("link")).unwrap();
        let link = own.path().join("link");
        assert_eq!(read(&link, Path::new("src/a.rs")), text);
        assert_eq!(read(&link, &link.join("src/a.rs")), text);
        // What is no letter of any kind is still a text.
        std::fs::write(own.path().join("w/old.txt"), b"caf\xe9").unwrap();
        assert_eq!(of(&own, "old.txt"), Ok("caf\u{fffd}".into()));
        std::fs::write(own.path().join("w/empty"), "").unwrap();
        assert_eq!(of(&own, "empty"), Ok(String::new()));
    }

    #[test]
    fn nothing_outside_of_the_folder_is_read() {
        let own = folder();
        let w = own.path().join("w");
        symlink("../secret", w.join("file")).unwrap();
        symlink("..", w.join("up")).unwrap();
        symlink("src/a.rs", w.join("inside")).unwrap();
        let secret = own.path().join("secret");
        for path in [
            "file",
            "up/secret",
            "../secret",
            "src/../../secret",
            secret.to_str().unwrap(),
        ] {
            let why = of(&own, path).unwrap_err();
            assert!(why.contains("outside"), "{path}: {why}");
        }
        assert!(of(&own, "inside").is_ok());
        // A folder whose name only begins like that of the session is another one.
        std::fs::create_dir(own.path().join("w2")).unwrap();
        std::fs::write(own.path().join("w2/b"), "").unwrap();
        assert!(of(&own, "../w2/b").unwrap_err().contains("outside"));
    }

    #[test]
    fn a_link_that_comes_meanwhile_is_not_followed() {
        let own = folder();
        let root = own.path().join("w").canonicalize().unwrap();
        assert!(open(&root, Path::new("src/a.rs")).is_ok());
        std::fs::rename(root.join("src"), root.join("was")).unwrap();
        std::fs::create_dir(own.path().join("other")).unwrap();
        std::fs::write(own.path().join("other/a.rs"), "s3cret").unwrap();
        symlink("../other", root.join("src")).unwrap();
        assert!(open(&root, Path::new("src/a.rs")).is_err());
        symlink("../secret", root.join("a.rs")).unwrap();
        assert!(open(&root, Path::new("a.rs")).is_err());
    }

    #[test]
    fn what_cannot_be_shown_says_why() {
        let own = folder();
        let w = own.path().join("w");
        std::fs::write(w.join("binary"), b"a\0b").unwrap();
        std::fs::write(w.join("large"), vec![b'a'; MOST as usize + 1]).unwrap();
        std::fs::write(w.join("just"), vec![b'a'; MOST as usize]).unwrap();
        symlink("round", w.join("round")).unwrap();
        for (path, why) in [
            ("no.rs", "There is no such file."),
            ("src/a.rs/b", "There is no such file."),
            ("src", "This is a folder."),
            ("", "This is a folder."),
            ("binary", "This file isn't text."),
            (
                "large",
                "This file has 2.1 MB. Files of up to 2 MB are shown here.",
            ),
        ] {
            assert_eq!(of(&own, path), Err(why.into()), "{path}");
        }
        assert!(of(&own, "round").unwrap_err().contains("read this file"));
        assert_eq!(of(&own, "just").unwrap().len() as u64, MOST);
    }

    #[test]
    fn nothing_waits_for_a_pipe_or_a_device() {
        let own = folder();
        let pipe = own.path().join("w/pipe");
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: the name ends in a zero.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let began = Instant::now();
        assert!(
            of(&own, "pipe")
                .unwrap_err()
                .contains("isn't a regular file")
        );
        // Also if it took the place of a file at the last moment.
        let root = own.path().join("w").canonicalize().unwrap();
        let file = open(&root, Path::new("pipe")).unwrap();
        assert!(!file.metadata().unwrap().is_file());
        assert!(began.elapsed() < Duration::from_secs(1));
        let why = read(Path::new("/"), Path::new("dev/zero")).unwrap_err();
        assert!(why.contains("isn't a regular file"), "{why}");
        let socket = own.path().join("w/socket");
        let _bound = std::os::unix::net::UnixListener::bind(socket).unwrap();
        assert!(
            of(&own, "socket")
                .unwrap_err()
                .contains("isn't a regular file")
        );
    }
}
