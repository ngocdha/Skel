//! A program that the window starts, which is its engine or the one that runs panels.
//!
//! The window starts them outside every sandbox, and long after it began. A command in the sandbox of a
//! session can write their folder where that is part of the project, or was granted. So the window
//! remembers what each one was as it began, and starts no other in its place.

use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use crate::temp;

#[derive(Clone, Debug)]
pub struct Program {
    path: PathBuf,
    /// `None` if there was no such file.
    was: Option<Mark>,
}

/// Tells a file from any other one, and from what it is after a change. No program can choose the time
/// that the system keeps of a file's last change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mark {
    device: u64,
    inode: u64,
    size: u64,
    changed: (i64, i64),
}

impl Mark {
    fn of(path: &Path) -> io::Result<Self> {
        // Where a link leads is what would be started.
        let own = path.metadata()?;
        Ok(Self {
            device: own.dev(),
            inode: own.ino(),
            size: own.size(),
            changed: (own.ctime(), own.ctime_nsec()),
        })
    }
}

impl Program {
    /// The one at `path`, as it is now.
    pub fn now(path: PathBuf) -> Self {
        let was = Mark::of(&path).ok();
        Self { path, was }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What starts it, if it still is what it was. Call it right before the start: whoever changes the
    /// file in between is not noticed.
    pub fn command(&self) -> io::Result<Command> {
        let is = Mark::of(&self.path)?;
        if self.was != Some(is) {
            let why = "it changed since this window opened. Restart the window if you updated Skel";
            return Err(io::Error::other(why));
        }
        let mut command = Command::new(&self.path);
        temp::share(&mut command);
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_program_that_is_not_what_it_was_is_not_started() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        let write = |name: &str, text: &str| std::fs::write(path(name), text).unwrap();
        for name in ["same", "written", "replaced", "linked", "gone", "other"] {
            write(name, "one");
        }
        std::os::unix::fs::symlink(path("linked"), path("link")).unwrap();
        // The system's clock for files goes in steps.
        std::thread::sleep(Duration::from_millis(50));
        let of = |name: &str| Program::now(path(name));
        let same = of("same");
        let changed = ["written", "replaced", "link", "new"].map(of);
        let gone = of("gone");

        // To read it, or to look at it, is no change.
        assert_eq!(std::fs::read(path("same")).unwrap(), b"one");
        write("written", "two");
        std::fs::rename(path("other"), path("replaced")).unwrap();
        std::fs::remove_file(path("link")).unwrap();
        std::os::unix::fs::symlink(path("same"), path("link")).unwrap();
        write("new", "one");
        std::fs::remove_file(path("gone")).unwrap();

        let command = same.command().unwrap();
        assert_eq!(command.get_program(), same.path());
        for own in changed {
            let why = own.command().unwrap_err().to_string();
            assert!(why.contains("Restart the window"), "{own:?}: {why}");
        }
        let why = gone.command().unwrap_err();
        assert_eq!(why.kind(), io::ErrorKind::NotFound);
    }
}
