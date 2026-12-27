use super::deny_private;
use super::is_private;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use pretty_assertions::assert_eq;
use std::path::Path;
use std::path::PathBuf;
use tempfile::TempDir;

fn special(value: FileSystemSpecialPath, access: FileSystemAccessMode) -> FileSystemSandboxEntry {
    FileSystemSandboxEntry::new(FileSystemPath::Special { value }, access)
}

fn denied(policy: &FileSystemSandboxPolicy) -> Vec<PathBuf> {
    policy
        .entries
        .iter()
        .filter(|entry| entry.access == FileSystemAccessMode::Deny)
        .filter_map(|entry| match &entry.path {
            FileSystemPath::Path { path } => Some(path.to_abs_path().ok()?.to_path_buf()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_sandboxed_launch_cannot_read_what_is_kept_private() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir_all(home.join("login"))?;
    std::fs::create_dir_all(&work)?;
    std::fs::write(home.join("key"), "k")?;
    std::fs::write(home.join("login/token"), "t")?;
    std::fs::write(home.join("output"), "o")?;
    let private = [home.join("key"), home.join("login"), home.join("later")];
    for profile in [
        PermissionProfile::read_only(),
        PermissionProfile::workspace_write(),
    ] {
        let (mut policy, _) = profile.to_runtime_permissions();
        let rules = policy.entries.clone();
        deny_private(&mut policy, &work, &private);
        assert_eq!(policy.entries[..rules.len()], rules[..]);
        for path in ["key", "login", "login/token"] {
            assert!(
                !policy.can_read_local_path_with_cwd(&home.join(path), &work),
                "{path}"
            );
        }
        for path in [home.join("output"), work.join("src.rs")] {
            assert!(policy.can_read_local_path_with_cwd(&path, &work));
        }
        // Linux would put an empty file in place of a missing path in a writable folder.
        let missing = denied(&policy).contains(&home.join("later"));
        assert_eq!(missing, !cfg!(target_os = "linux"));
    }
    Ok(())
}

#[test]
fn the_whole_disk_stays_the_whole_disk() {
    let dir = TempDir::new().expect("tempdir");
    let key = dir.path().join("key");
    std::fs::write(&key, "k").expect("write");
    let whole_disk = FileSystemSandboxPolicy::restricted(vec![special(
        FileSystemSpecialPath::Root,
        FileSystemAccessMode::Write,
    )]);
    for mut policy in [
        whole_disk,
        PermissionProfile::Disabled.to_runtime_permissions().0,
    ] {
        let before = policy.clone();
        deny_private(&mut policy, dir.path(), std::slice::from_ref(&key));
        assert_eq!(policy, before);
    }
}

#[test]
fn a_profile_that_already_hides_a_path_gets_no_rule() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&work)?;
    std::fs::write(home.join("key"), "k")?;
    // As the ChatGPT and Claude profiles: only the project and the system can be read.
    let mut policy = FileSystemSandboxPolicy::restricted(vec![
        special(FileSystemSpecialPath::Minimal, FileSystemAccessMode::Read),
        special(
            FileSystemSpecialPath::project_roots(/*subpath*/ None),
            FileSystemAccessMode::Read,
        ),
    ]);
    let before = policy.clone();
    deny_private(&mut policy, &work, &[home.join("key")]);
    assert_eq!(policy, before);
    Ok(())
}

#[cfg(unix)]
#[test]
fn another_name_for_a_private_file_is_private_too() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    std::fs::create_dir_all(root.join("real/login"))?;
    std::fs::write(root.join("real/key"), "k")?;
    std::os::unix::fs::symlink(root.join("real"), root.join("link"))?;
    // The home as it was given, through a link.
    let private = [root.join("link/key"), root.join("link/login")];
    let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
    deny_private(&mut policy, &root, &private);
    for path in ["real/key", "real/login/token"] {
        assert!(
            !policy.can_read_local_path_with_cwd(&root.join(path), &root),
            "{path}"
        );
        assert!(is_private(&root.join(path), &private), "{path}");
    }
    assert!(is_private(&root.join("link/key"), &private));
    assert!(!is_private(&root.join("real/other"), &private));
    assert!(!is_private(Path::new("/"), &private));
    Ok(())
}
