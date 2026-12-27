use super::Attempt;
use super::Staged;
use super::Step;
use super::replace;
use crate::CreateDirectoryOptions;
use crate::ExecutorFileSystem;
use crate::LocalFileSystem;
use crate::RemoveOptions;
use crate::WriteFileOptions;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;
use rustix::fs::IFlags;
use rustix::fs::Mode;
use rustix::fs::OFlags;
use rustix::fs::XattrFlags;
use rustix::fs::fstat;
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::AsFd;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::LazyLock;
use std::sync::Mutex;
use tempfile::TempDir;

const ROUTES: [bool; 2] = [true, false];
const EXISTING: [Step; 6] = [
    Step::Create,
    Step::Write,
    Step::Attributes,
    Step::SyncFile,
    Step::Rename,
    Step::SyncDirectory,
];

/// What a test asked of the writes in one directory or file, and the steps they reached.
#[derive(Default)]
struct Watch {
    fail: Option<(Step, io::ErrorKind)>,
    trace: Vec<Step>,
}

// Keyed by device and inode, as the file system runs a write on another thread than the test's.
static WATCHED: LazyLock<Mutex<HashMap<(u64, u64), Watch>>> = LazyLock::new(Mutex::default);

pub(super) fn reached(at: impl AsFd, step: Step) -> io::Result<()> {
    let at = fstat(at)?;
    let mut watched = WATCHED.lock().unwrap();
    let Some(watch) = watched.get_mut(&(at.st_dev, at.st_ino)) else {
        return Ok(());
    };
    watch.trace.push(step);
    match watch.fail {
        Some((at, kind)) if at == step => Err(kind.into()),
        _ => Ok(()),
    }
}

struct Watcher((u64, u64));

impl Watcher {
    fn new(path: &Path, fail: Option<(Step, io::ErrorKind)>) -> Self {
        let metadata = fs::metadata(path).unwrap();
        let key = (metadata.dev(), metadata.ino());
        let watch = Watch {
            fail,
            ..Default::default()
        };
        WATCHED.lock().unwrap().insert(key, watch);
        Self(key)
    }

    fn trace(&self) -> Vec<Step> {
        WATCHED.lock().unwrap()[&self.0].trace.clone()
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        WATCHED.lock().unwrap().remove(&self.0);
    }
}

fn open_directory(path: &Path) -> OwnedFd {
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    rustix::fs::open(path, flags, Mode::empty()).unwrap()
}

fn names(directory: &Path) -> Vec<OsString> {
    let mut names: Vec<_> = fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

fn inode(path: &Path) -> u64 {
    fs::symlink_metadata(path).unwrap().ino()
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().mode() & 0o7777
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

async fn write(path: &Path, contents: &str, follow_symlinks: bool) -> io::Result<()> {
    LocalFileSystem::unsandboxed()
        .write_file(
            &PathUri::from_host_native_path(path)?,
            contents.as_bytes().to_vec(),
            WriteFileOptions { follow_symlinks },
            /*sandbox*/ None,
        )
        .await
}

#[test]
fn a_failure_before_the_rename_leaves_the_old_file_and_nothing_else() {
    for step in [
        Step::Create,
        Step::Write,
        Step::Attributes,
        Step::SyncFile,
        Step::Rename,
    ] {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("file");
        fs::write(&path, "old contents").unwrap();
        let before = inode(&path);
        let _watcher = Watcher::new(directory.path(), Some((step, io::ErrorKind::Other)));

        let attempt = replace(
            &open_directory(directory.path()),
            "file".as_ref(),
            b"the new contents",
        );

        assert_eq!(attempt.unwrap(), Attempt::InPlace { is_new: false });
        assert_eq!(fs::read_to_string(&path).unwrap(), "old contents");
        assert_eq!(inode(&path), before);
        assert_eq!(names(directory.path()), ["file"], "failed at {step:?}");
    }
}

#[test]
fn a_crash_before_the_rename_leaves_the_old_file_whole() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("file");
    fs::write(&path, "old contents").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let directory_fd = open_directory(directory.path());
    let existing = fs::OpenOptions::new().write(true).open(&path).unwrap();

    // A process that is killed runs no cleanup.
    let staged = Staged::over(&directory_fd, &existing, b"the new contents").unwrap();
    let temporary = directory.path().join(&staged.name);
    std::mem::forget(staged);

    assert_eq!(fs::read_to_string(&path).unwrap(), "old contents");
    assert_eq!(mode(&path), 0o640);
    assert_eq!(names(directory.path()).len(), 2);
    let name = temporary.file_name().unwrap().to_str().unwrap();
    assert!(
        name.starts_with(".skel-") && name.ends_with(".tmp"),
        "{name}"
    );
    assert_eq!(fs::read_to_string(&temporary).unwrap(), "the new contents");
    assert_eq!(mode(&temporary), 0o640);
}

#[tokio::test]
async fn the_file_is_synced_before_the_rename_and_the_directory_after() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("file");
        let watcher = Watcher::new(directory.path(), /*fail*/ None);

        write(&path, "created", follow).await?;
        let created = [
            Step::Create,
            Step::Write,
            Step::SyncFile,
            Step::Rename,
            Step::SyncDirectory,
        ];
        assert_eq!(watcher.trace(), created);

        assert_eq!(names(directory.path()), ["file"]);
        if !follow {
            continue;
        }

        let before = inode(&path);
        write(&path, "replaced", follow).await?;
        assert_eq!(watcher.trace(), [&created[..], &EXISTING[..]].concat());
        assert_eq!(fs::read_to_string(&path)?, "replaced");
        // A new file took the name: the old one was never written to.
        assert_ne!(inode(&path), before);
        assert_eq!(names(directory.path()), ["file"]);
    }
    Ok(())
}

#[tokio::test]
async fn a_write_outside_the_sandbox_keeps_the_file_that_a_running_one_has_mounted()
-> io::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().join("file");
    fs::write(&path, "old contents")?;
    let before = inode(&path);
    let in_directory = Watcher::new(directory.path(), /*fail*/ None);
    let in_file = Watcher::new(&path, /*fail*/ None);

    write(&path, "the new contents", /*follow_symlinks*/ false).await?;

    // A rename over the file would remove its read-only mount in the sandbox of another process.
    assert_eq!(fs::read_to_string(&path)?, "the new contents");
    assert_eq!(inode(&path), before);
    assert_eq!(in_directory.trace(), []);
    assert_eq!(in_file.trace(), [Step::SyncFile]);
    Ok(())
}

#[tokio::test]
async fn a_new_directory_and_a_deleted_file_are_synced() -> io::Result<()> {
    let file_system = LocalFileSystem::unsandboxed();
    for follow_symlinks in ROUTES {
        let directory = TempDir::new()?;
        let watcher = Watcher::new(directory.path(), /*fail*/ None);
        let nested = directory.path().join("a").join("b");
        file_system
            .create_directory(
                &PathUri::from_host_native_path(&nested)?,
                CreateDirectoryOptions {
                    recursive: true,
                    follow_symlinks,
                },
                /*sandbox*/ None,
            )
            .await?;
        assert_eq!(watcher.trace(), [Step::SyncDirectory]);

        let nested_watcher = Watcher::new(&nested, /*fail*/ None);
        let path = nested.join("file");
        fs::write(&path, "contents")?;
        file_system
            .remove(
                &PathUri::from_host_native_path(&path)?,
                RemoveOptions {
                    recursive: false,
                    force: false,
                    follow_symlinks,
                },
                /*sandbox*/ None,
            )
            .await?;
        assert_eq!(names(&nested), Vec::<OsString>::new());
        assert_eq!(nested_watcher.trace(), [Step::SyncDirectory]);
    }
    Ok(())
}

#[tokio::test]
async fn inode_flags_survive() -> io::Result<()> {
    let directory = TempDir::new()?;
    let path = directory.path().join("file");
    fs::write(&path, "old contents")?;
    let file = fs::File::open(&path)?;
    let Ok(flags) = rustix::fs::ioctl_getflags(&file) else {
        return Ok(());
    };
    // Not every file system has this one.
    if rustix::fs::ioctl_setflags(&file, flags | IFlags::NODUMP).is_err() {
        return Ok(());
    }
    let before = inode(&path);

    write(&path, "the new contents", /*follow_symlinks*/ true).await?;

    assert_eq!(fs::read_to_string(&path)?, "the new contents");
    assert_ne!(inode(&path), before, "the file was replaced as a whole");
    let after = rustix::fs::ioctl_getflags(&fs::File::open(&path)?)?;
    assert!(after.contains(IFlags::NODUMP));
    Ok(())
}

#[tokio::test]
async fn a_new_file_gets_the_mode_that_creating_it_gives() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let created_directly = directory.path().join("direct");
        fs::write(&created_directly, "")?;
        let path = directory.path().join("file");

        write(&path, "contents", follow).await?;

        assert_eq!(mode(&path), mode(&created_directly));
        assert_eq!(fs::read_to_string(&path)?, "contents");
        assert_eq!(names(directory.path()), ["direct", "file"]);
    }
    Ok(())
}

#[test]
fn a_new_file_does_not_replace_one_that_appeared_meanwhile() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("file");
    let directory_fd = open_directory(directory.path());

    let staged = Staged::new_file(&directory_fd, b"ours").unwrap();
    fs::write(&path, "theirs").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();

    assert!(staged.publish("file".as_ref()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    assert_eq!(names(directory.path()), ["file"]);
}

#[test]
fn a_file_that_was_swapped_meanwhile_is_not_replaced() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("file");
    fs::write(&path, "old contents").unwrap();
    let directory_fd = open_directory(directory.path());
    let existing = fs::OpenOptions::new().write(true).open(&path).unwrap();

    let staged = Staged::over(&directory_fd, &existing, b"ours").unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, "theirs").unwrap();

    assert!(staged.publish("file".as_ref()).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    assert_eq!(names(directory.path()), ["file"]);
}

/// An access list for the owner, one more user, the group and the rest, as the kernel stores it.
fn access_list(user: u32) -> Vec<u8> {
    let entries: [(u16, u16, u32); 5] = [
        (0x01, 6, u32::MAX), // the owner: read and write
        (0x02, 4, user),     // one more user: read
        (0x04, 4, u32::MAX), // the group: read
        (0x10, 4, u32::MAX), // the most that the user and the group above get
        (0x20, 0, u32::MAX), // the rest: nothing
    ];
    let mut list = 2_u32.to_le_bytes().to_vec();
    for (tag, permissions, id) in entries {
        list.extend(tag.to_le_bytes());
        list.extend(permissions.to_le_bytes());
        list.extend(id.to_le_bytes());
    }
    list
}

#[tokio::test]
async fn mode_group_and_extended_attributes_survive() -> io::Result<()> {
    let own_group = rustix::process::getegid();
    let other_group = rustix::process::getgroups()?
        .into_iter()
        .find(|group| *group != own_group);
    let directory = TempDir::new()?;
    let path = directory.path().join("file");
    fs::write(&path, "old contents")?;
    // Not every file system or kernel has these; what it has must survive.
    let has_attribute =
        rustix::fs::setxattr(&path, "user.skel.test", b"kept", XattrFlags::empty()).is_ok();
    let has_access_list = rustix::fs::setxattr(
        &path,
        "system.posix_acl_access",
        &access_list(/*user*/ 0),
        XattrFlags::empty(),
    )
    .is_ok();
    if let Some(group) = other_group {
        rustix::fs::chown(&path, /*owner*/ None, Some(group))?;
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    let before = fs::metadata(&path)?;
    let attributes_before = super::extended_attributes(&fs::File::open(&path)?)?;
    assert_eq!(
        attributes_before.contains_key("user.skel.test".as_ref() as &std::ffi::OsStr),
        has_attribute
    );
    assert_eq!(
        attributes_before.contains_key("system.posix_acl_access".as_ref() as &std::ffi::OsStr),
        has_access_list
    );

    write(&path, "the new contents", /*follow_symlinks*/ true).await?;

    let after = fs::metadata(&path)?;
    assert_ne!(
        after.ino(),
        before.ino(),
        "the file was replaced as a whole"
    );
    assert_eq!(fs::read_to_string(&path)?, "the new contents");
    assert_eq!(
        (after.mode(), after.uid(), after.gid()),
        (before.mode(), before.uid(), before.gid())
    );
    assert_eq!(
        super::extended_attributes(&fs::File::open(&path)?)?,
        attributes_before
    );
    assert_eq!(names(directory.path()), ["file"]);
    Ok(())
}

#[tokio::test]
async fn a_link_stays_and_the_file_it_names_is_replaced() -> io::Result<()> {
    let directory = TempDir::new()?;
    let links = directory.path().join("links");
    let files = directory.path().join("files");
    fs::create_dir(&links)?;
    fs::create_dir(&files)?;
    let target = files.join("target");
    let link = links.join("link");
    fs::write(&target, "old contents")?;
    symlink("../files/target", &link)?;
    let before = inode(&target);

    write(&link, "the new contents", /*follow_symlinks*/ true).await?;

    assert_eq!(fs::read_link(&link)?, Path::new("../files/target"));
    assert_eq!(fs::read_to_string(&target)?, "the new contents");
    assert_ne!(inode(&target), before, "the file was replaced as a whole");
    assert_eq!(names(&links), ["link"]);
    assert_eq!(names(&files), ["target"]);

    // Without following links, a link is refused, as before.
    let refused = write(&link, "never written", /*follow_symlinks*/ false).await;
    assert!(refused.is_err());
    assert_eq!(fs::read_link(&link)?, Path::new("../files/target"));
    assert_eq!(fs::read_to_string(&target)?, "the new contents");
    assert_eq!(names(&links), ["link"]);
    Ok(())
}

#[tokio::test]
async fn a_link_to_nothing_creates_the_file_it_names() -> io::Result<()> {
    let directory = TempDir::new()?;
    let link = directory.path().join("link");
    symlink("target", &link)?;

    write(&link, "contents", /*follow_symlinks*/ true).await?;

    assert_eq!(fs::read_link(&link)?, Path::new("target"));
    assert_eq!(
        fs::read_to_string(directory.path().join("target"))?,
        "contents"
    );
    assert_eq!(names(directory.path()), ["link", "target"]);
    Ok(())
}

#[tokio::test]
async fn a_read_only_file_in_a_writable_directory_is_still_refused() -> io::Result<()> {
    if is_root() {
        return Ok(());
    }
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("file");
        fs::write(&path, "old contents")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444))?;
        let before = inode(&path);
        let watcher = Watcher::new(directory.path(), /*fail*/ None);

        let refused = write(&path, "the new contents", follow).await;

        assert_eq!(
            refused.map_err(|err| err.kind()),
            Err(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(fs::read_to_string(&path)?, "old contents");
        assert_eq!((inode(&path), mode(&path)), (before, 0o444));
        assert_eq!(names(directory.path()), ["file"]);
        // No temporary file was even created.
        assert_eq!(watcher.trace(), []);
    }
    Ok(())
}

#[tokio::test]
async fn a_file_in_a_directory_that_cannot_be_written_is_written_in_place() -> io::Result<()> {
    if is_root() {
        return Ok(());
    }
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("file");
        fs::write(&path, "old contents")?;
        let before = inode(&path);
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o555))?;

        let written = write(&path, "the new contents", follow).await;

        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755))?;
        written?;
        assert_eq!(fs::read_to_string(&path)?, "the new contents");
        assert_eq!(inode(&path), before);
        assert_eq!(names(directory.path()), ["file"]);
    }
    Ok(())
}

#[tokio::test]
async fn a_full_disk_for_the_temporary_file_falls_back_to_writing_in_place() -> io::Result<()> {
    for follow in ROUTES {
        for step in [Step::Create, Step::Write, Step::SyncFile] {
            let directory = TempDir::new()?;
            let path = directory.path().join("file");
            fs::write(&path, "old contents")?;
            let before = inode(&path);
            let _watcher = Watcher::new(directory.path(), Some((step, io::ErrorKind::StorageFull)));

            write(&path, "new", follow).await?;

            assert_eq!(fs::read_to_string(&path)?, "new");
            assert_eq!(inode(&path), before);
            assert_eq!(names(directory.path()), ["file"]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_file_with_another_name_keeps_both_names() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("file");
        let other_name = directory.path().join("other name");
        fs::write(&path, "old contents")?;
        fs::hard_link(&path, &other_name)?;
        let before = inode(&path);
        let watcher = Watcher::new(directory.path(), /*fail*/ None);

        write(&path, "the new contents", follow).await?;

        assert_eq!(fs::read_to_string(&path)?, "the new contents");
        assert_eq!(fs::read_to_string(&other_name)?, "the new contents");
        assert_eq!((inode(&path), inode(&other_name)), (before, before));
        assert_eq!(watcher.trace(), []);
        assert_eq!(names(directory.path()), ["file", "other name"]);
    }
    Ok(())
}

#[tokio::test]
async fn a_file_that_runs_as_its_owner_is_written_in_place() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("file");
        fs::write(&path, "old contents")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o4755))?;
        let before = inode(&path);

        write(&path, "the new contents", follow).await?;

        assert_eq!(fs::read_to_string(&path)?, "the new contents");
        assert_eq!(inode(&path), before);
        assert_eq!(names(directory.path()), ["file"]);
    }
    Ok(())
}

#[tokio::test]
async fn a_missing_parent_is_still_not_found() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("missing").join("file");

        let missing = write(&path, "contents", follow).await;

        assert_eq!(
            missing.map_err(|err| err.kind()),
            Err(io::ErrorKind::NotFound)
        );
        assert_eq!(names(directory.path()), Vec::<OsString>::new());
    }
    Ok(())
}

#[tokio::test]
async fn a_directory_is_still_refused() -> io::Result<()> {
    for follow in ROUTES {
        let directory = TempDir::new()?;
        let path = directory.path().join("directory");
        fs::create_dir(&path)?;

        assert!(write(&path, "contents", follow).await.is_err());
        assert!(fs::metadata(&path)?.is_dir());
        assert_eq!(names(directory.path()), ["directory"]);
    }
    Ok(())
}
