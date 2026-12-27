//! Files that a process keeps from what it runs in a sandbox, such as its own keys and logins.
//! The session's profile does not name them, so approvals and resume work as before: a command
//! that runs outside the sandbox reads them as the user does, and so does a profile whose
//! commands have the whole disk.

use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;

use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_utils_absolute_path::AbsolutePathBuf;

type Source = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

static SOURCE: OnceLock<Source> = OnceLock::new();

/// Name the files and folders this process keeps private. `source` is asked before every
/// sandboxed launch and guarded read, so it can list what exists now. The first call counts.
pub fn keep_private(source: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) {
    let _ = SOURCE.set(Box::new(source));
}

/// What [`keep_private`] named, as it is now.
pub fn private_paths() -> Vec<PathBuf> {
    SOURCE.get().map(|source| source()).unwrap_or_default()
}

/// Deny `private` to a launch with `policy`, unless the policy gives commands the whole disk.
///
/// Only a path the policy would let a command read gets a rule, so a profile that already
/// hides one stays as it is. The Linux sandbox covers a denied path that exists and, inside a
/// writable folder, would put an empty file in place of a missing one. So a missing path gets
/// no rule there. Each launch looks again, and a file made later is hidden from the next one.
/// So is one that is replaced by a rename: that takes the cover off in commands already running.
pub fn deny_private(policy: &mut FileSystemSandboxPolicy, cwd: &Path, private: &[PathBuf]) {
    // The Windows sandboxes have not been tried with these rules.
    if cfg!(windows) || private.is_empty() || policy.has_full_disk_write_access() {
        return;
    }
    let mut denied = Vec::new();
    for path in private {
        // The sandbox hides the file itself, whatever name leads to it.
        let resolved = path.canonicalize().ok();
        let named = (!cfg!(target_os = "linux")).then(|| path.clone());
        for path in named.into_iter().chain(resolved) {
            if !denied.contains(&path) && policy.can_read_local_path_with_cwd(&path, cwd) {
                denied.push(path);
            }
        }
    }
    for path in denied {
        let Ok(path) = AbsolutePathBuf::from_absolute_path(path) else {
            continue;
        };
        policy.entries.push(FileSystemSandboxEntry::new(
            FileSystemPath::from(path),
            FileSystemAccessMode::Deny,
        ));
    }
}

/// Whether `path` is one of `private` or lies in one.
pub fn is_private(path: &Path, private: &[PathBuf]) -> bool {
    private.iter().any(|kept| {
        path.starts_with(kept)
            || kept
                .canonicalize()
                .is_ok_and(|resolved| path.starts_with(resolved))
    })
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
