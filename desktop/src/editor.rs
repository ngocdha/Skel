//! Opens the file of a tab in the person's own program for such files, as their file manager would. The
//! system knows which that is, and nothing in the repository is asked.
//!
//! That program runs with all of the person's rights, and for some files the system's way to open one is
//! to run it. A command of the session can have written the file. So those are left alone, and so is
//! whatever could not be shown in the tab.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use rune::Tx;

use crate::app::App;
use crate::app::Holds;
use crate::peek;

/// The endings of files that some system runs, installs or follows somewhere when it opens them, or
/// whose scripts a browser runs.
const RUN: [&str; 50] = [
    "action",
    "app",
    "appimage",
    "applescript",
    "bash",
    "bat",
    "bundle",
    "cmd",
    "com",
    "command",
    "csh",
    "deb",
    "desktop",
    "dmg",
    "exe",
    "fileloc",
    "fish",
    "flatpakref",
    "flatpakrepo",
    "htm",
    "html",
    "inetloc",
    "jar",
    "jnlp",
    "ksh",
    "lnk",
    "mht",
    "mhtml",
    "mobileconfig",
    "mpkg",
    "msi",
    "pkg",
    "ps1",
    "pyw",
    "reg",
    "rpm",
    "run",
    "scpt",
    "scptd",
    "service",
    "sh",
    "svg",
    "terminal",
    "tool",
    "url",
    "vbs",
    "webloc",
    "workflow",
    "xhtml",
    "zsh",
];

/// The whole path of the file `path` names in `folder`, if it can be opened elsewhere, or why not.
fn opened(folder: &Path, path: &Path) -> Result<PathBuf, String> {
    // Links are followed here, so that the ending is that of the file itself.
    let real = peek::find(folder, path)?;
    let about = real.metadata().map_err(|err| err.to_string())?;
    let ending = real.extension().unwrap_or_default().to_string_lossy();
    let ending = ending.to_ascii_lowercase();
    if about.permissions().mode() & 0o111 != 0 || RUN.contains(&ending.as_str()) {
        return Err(
            "Opening this file could run something. Open it from your editor instead.".into(),
        );
    }
    Ok(real)
}

impl App {
    /// The file in front, if it is shown.
    fn shown_file(&self) -> Option<&Path> {
        match &self.beside.front().filter(|_| self.changes)?.holds {
            Holds::File(own) if own.fault.is_none() => Some(&own.path),
            _ => None,
        }
    }

    pub fn can_open_outside(&self) -> bool {
        self.shown_file().is_some()
    }

    /// Opens the file in front in the person's own editor.
    pub fn open_outside(&mut self, tx: &mut Tx) {
        let (Some(path), Some(talk)) = (self.shown_file(), &self.talk) else {
            return;
        };
        let done = opened(&talk.session.cwd, path)
            .and_then(|own| tx.open_path(own).map_err(|err| err.to_string()));
        match done {
            Ok(()) => self.mention("Opening it in the default app", tx),
            Err(why) => self.mention_trouble(&why, tx),
        }
        tx.instant();
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn only_a_file_of_the_folder_that_nothing_runs_is_opened() {
        let own = tempfile::tempdir().unwrap();
        let w = own.path().join("w");
        std::fs::create_dir(&w).unwrap();
        let file = |name: &str, mode: u32| {
            let path = w.join(name);
            std::fs::write(&path, "x").unwrap();
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(&path, mode).unwrap();
        };
        file("a.rs", 0o644);
        file("README", 0o600);
        file("run.rs", 0o755);
        file("x.desktop", 0o644);
        file("x.Command", 0o644);
        file("page.html", 0o644);
        std::fs::write(own.path().join("secret.txt"), "x").unwrap();
        symlink("x.desktop", w.join("notes.txt")).unwrap();
        symlink("../secret.txt", w.join("out.txt")).unwrap();
        let of = |name: &str| opened(&w, Path::new(name));
        assert_eq!(of("a.rs"), Ok(w.canonicalize().unwrap().join("a.rs")));
        assert!(of("README").is_ok());
        for name in [
            "run.rs",
            "x.desktop",
            "x.Command",
            "page.html",
            "notes.txt",
            "out.txt",
            "none",
            ".",
        ] {
            assert!(of(name).is_err(), "{name}");
        }
        assert!(RUN.is_sorted());
    }
}
