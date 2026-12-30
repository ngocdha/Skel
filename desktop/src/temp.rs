//! A folder of the window's own for files that are gone again soon.
//!
//! What is dragged out of the window is a file, which OpenCode's widgets write where the system has such
//! files. A command in the sandbox can write there too, and a link that it left under the name of that
//! file would lead the window to any file of the person's.

use std::ffi::OsString;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use crate::drafts;

const NAME: &str = "TMPDIR";
/// What the widgets call theirs.
const DRAGGED: &str = "opencode-drag";

/// What the variable was before.
static WAS: OnceLock<Option<OsString>> = OnceLock::new();

/// The folder, beside the file of the drafts, where no sandbox lets a command write.
fn folder(state: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    Some(drafts::file(state, home)?.with_file_name("skel-desktop-tmp"))
}

/// Makes it, for this person alone, without what was dragged out before.
fn make(folder: &Path) -> io::Result<()> {
    let mut all = std::fs::DirBuilder::new();
    all.recursive(true).mode(0o700).create(folder)?;
    match std::fs::remove_dir_all(folder.join(DRAGGED)) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Has this process use it from here on.
///
/// # Safety
/// There is no second thread yet.
pub unsafe fn keep_apart() {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
    let Some(folder) = folder(state, std::env::home_dir().as_deref()) else {
        return;
    };
    // Where it cannot be made nothing can be dragged out, which is better than the shared one.
    if let Err(err) = make(&folder) {
        eprintln!("skel-desktop: {}: {err}", folder.display());
    }
    let _ = WAS.set(std::env::var_os(NAME));
    // SAFETY: as above.
    unsafe { std::env::set_var(NAME, folder) };
}

/// The folder that everything else has, without links, where the variable names one.
pub fn shared() -> Option<&'static Path> {
    static OWN: OnceLock<Option<PathBuf>> = OnceLock::new();
    let own = OWN.get_or_init(|| {
        let own = PathBuf::from(WAS.get()?.as_ref()?);
        Some(own.canonicalize().unwrap_or(own))
    });
    own.as_deref()
}

/// Gives a program that the window starts the folder that everything else has.
pub fn share(command: &mut Command) {
    match WAS.get() {
        Some(Some(was)) => command.env(NAME, was),
        Some(None) => command.env_remove(NAME),
        None => command,
    };
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn the_folder_is_the_persons_alone_and_begins_without_what_was_dragged() {
        let root = tempfile::tempdir().unwrap();
        let own = folder(None, Some(root.path())).unwrap();
        assert_eq!(own, root.path().join(".local/state/skel-desktop-tmp"));
        make(&own).unwrap();
        assert_eq!(own.metadata().unwrap().permissions().mode() & 0o777, 0o700);
        let victim = root.path().join("victim");
        std::fs::create_dir(&victim).unwrap();
        std::fs::write(victim.join("a"), "mine").unwrap();
        std::fs::create_dir(own.join(DRAGGED)).unwrap();
        std::fs::write(own.join(DRAGGED).join("a.patch"), "old").unwrap();
        std::os::unix::fs::symlink(&victim, own.join(DRAGGED).join("link")).unwrap();
        make(&own).unwrap();
        assert!(!own.join(DRAGGED).exists() && victim.join("a").exists());
    }

    #[test]
    fn a_program_gets_what_was_there_before() {
        let mut command = Command::new("true");
        share(&mut command);
        assert_eq!(command.get_envs().count(), 0);
        WAS.set(Some("/shared".into())).unwrap();
        share(&mut command);
        let own: Vec<_> = command.get_envs().collect();
        assert_eq!(own, [(NAME.as_ref(), Some("/shared".as_ref()))]);
    }
}
