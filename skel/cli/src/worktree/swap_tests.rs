//! Unit tests for atomic worktree file swapping, symlink refusal, and rollback safety (`worktree/swap.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;

use super::*;

/// A checkout with a few files, and new ones beside it.
struct Checkout {
    root: tempfile::TempDir,
}

impl Checkout {
    fn new() -> Self {
        let own = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["top/.git", "top/sub", "new", "outside"] {
            std::fs::create_dir_all(own.path(folder)).unwrap();
        }
        for (name, text) in [("a", "a"), ("sub/b", "b"), ("sub/c", "c")] {
            std::fs::write(own.path("top").join(name), text).unwrap();
        }
        own
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn look(&self, name: &str) -> Found {
        look(&self.path("top"), Path::new(name)).unwrap()
    }

    /// To put `text` at `name`, or to take it away.
    fn wants(&self, name: &str, text: Option<&str>) -> Put {
        let new = match text {
            None => New::Nothing,
            Some(text) => {
                let from = self.path("new").join(name.replace('/', "-"));
                std::fs::write(&from, text).unwrap();
                New::File(from, false)
            }
        };
        let was = match self.look(name) {
            Found::File(own) => Some(own),
            _ => None,
        };
        let name = name.into();
        Put { name, was, new }
    }

    fn all(&self, puts: &[Put]) -> anyhow::Result<()> {
        all(&self.path("top"), &self.path("top/.git"), puts)
    }

    fn has(&self) -> Vec<(String, String)> {
        let mut found = vec![];
        let mut folders = vec![self.path("top")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(self.path("top")).unwrap();
                let own = path.symlink_metadata().unwrap();
                let what = match own.is_dir() {
                    true => "/".into(),
                    false => std::fs::read_to_string(&path).unwrap_or_default(),
                };
                found.push((name.to_string_lossy().into_owned(), what));
                if own.is_dir() {
                    folders.push(path);
                }
            }
        }
        found.sort();
        found
    }
}

#[test]
fn files_come_go_and_change_and_folders_with_them() {
    let own = Checkout::new();
    let mut link = own.wants("link", None);
    link.new = New::Link("nowhere".into());
    let mut puts = [
        own.wants("a", Some("A")),
        own.wants("sub/b", None),
        own.wants("sub/c", None),
        own.wants("deep/er/d", Some("d")),
        link,
    ];
    if let New::File(_, runs) = &mut puts[3].new {
        *runs = true;
    }
    own.all(&puts).unwrap();
    let left = |name: &str, what: &str| (name.to_string(), what.to_string());
    let all = [
        left(".git", "/"),
        left("a", "A"),
        left("deep", "/"),
        left("deep/er", "/"),
        left("deep/er/d", "d"),
        left("link", ""),
    ];
    assert_eq!(own.has(), all);
    let mode = |name: &str| {
        let own = own.path("top").join(name).metadata().unwrap();
        own.permissions().mode() & 0o111
    };
    assert_eq!((mode("a"), mode("deep/er/d")), (0, 0o111));
    // A file in the place of a folder, and a folder in the place of a file.
    own.all(&[
        own.wants("deep/er/d", None),
        own.wants("deep", Some("file")),
    ])
    .unwrap();
    own.all(&[own.wants("a", None), own.wants("a/b", Some("b"))])
        .unwrap();
    let all = [
        left(".git", "/"),
        left("a", "/"),
        left("a/b", "b"),
        left("deep", "file"),
        left("link", ""),
    ];
    assert_eq!(own.has(), all);
}

#[test]
fn what_came_in_between_is_kept_and_all_is_as_before() {
    let own = Checkout::new();
    let good = || {
        vec![
            own.wants("new/x", Some("x")),
            own.wants("sub/c", None),
            own.wants("a", Some("A")),
        ]
    };
    // Somebody saves the file after it was looked at: in place, and as another file.
    let mut puts = good();
    puts.push(own.wants("sub/b", Some("B")));
    std::fs::write(own.path("top/sub/b"), "mine").unwrap();
    let before = own.has();
    let error = format!("{:#}", own.all(&puts).unwrap_err());
    assert_eq!(error, "sub/b: it changed just now");
    assert_eq!(own.has(), before);
    let mut puts = good();
    puts.push(own.wants("sub/b", None));
    std::fs::write(own.path("other"), "mine").unwrap();
    std::fs::rename(own.path("other"), own.path("top/sub/b")).unwrap();
    assert!(own.all(&puts).is_err());
    assert_eq!(own.has(), before);
    // It is gone, or one is there that was not.
    let mut puts = good();
    puts.push(own.wants("sub/b", Some("B")));
    std::fs::remove_file(own.path("top/sub/b")).unwrap();
    let before = own.has();
    assert!(own.all(&puts).is_err());
    assert_eq!(own.has(), before);
    let mut puts = good();
    puts.push(own.wants("sub/b", Some("B")));
    std::fs::write(own.path("top/sub/b"), "mine").unwrap();
    let before = own.has();
    let error = format!("{:#}", own.all(&puts).unwrap_err());
    assert!(error.starts_with("sub/b: File exists"), "{error}");
    assert_eq!(own.has(), before);
    // A folder that has something else in it by now.
    let puts = [
        own.wants("sub/b", None),
        own.wants("sub/c", None),
        own.wants("sub", Some("x")),
    ];
    std::fs::write(own.path("top/sub/late"), "mine").unwrap();
    let before = own.has();
    assert!(own.all(&puts).is_err());
    assert_eq!(own.has(), before);
}

#[test]
fn no_link_is_followed_and_nothing_goes_to_git() {
    let own = Checkout::new();
    std::fs::write(own.path("outside/b"), "outside").unwrap();
    symlink(own.path("outside"), own.path("top/way")).unwrap();
    assert_eq!(own.look("way/b"), Found::Behind("way".into()));
    assert_eq!(own.look("a/b/c"), Found::Behind("a".into()));
    assert!(matches!(own.look("way"), Found::File(_)));
    assert_eq!(
        (own.look("sub"), own.look("no/thing")),
        (Found::Other, Found::Nothing)
    );
    let puts = [
        own.wants("way/b", Some("inside")),
        own.wants("way/c", Some("inside")),
    ];
    assert!(own.all(&puts[..1]).is_err() && own.all(&puts[1..]).is_err());
    // The folder became a link after it was looked at.
    let puts = [own.wants("sub/b", Some("inside")), own.wants("sub/c", None)];
    std::fs::rename(own.path("top/sub"), own.path("aside")).unwrap();
    symlink(own.path("outside"), own.path("top/sub")).unwrap();
    assert!(own.all(&puts).is_err());
    let outside = std::fs::read_dir(own.path("outside")).unwrap();
    assert_eq!(outside.count(), 1);
    assert_eq!(
        std::fs::read_to_string(own.path("outside/b")).unwrap(),
        "outside"
    );
    for name in [".git/config", "sub/.GIT/config", "../out", "/etc/x", ""] {
        assert!(look(&own.path("top"), Path::new(name)).is_err() || name.is_empty());
        let put = Put {
            name: name.into(),
            was: None,
            new: New::Link("x".into()),
        };
        assert!(own.all(&[put]).is_err(), "{name}");
    }
    // Another checkout is at the path by now.
    std::fs::create_dir(own.path("top/.git2")).unwrap();
    let error = all(&own.path("top"), &own.path("top/.git2"), &[]).unwrap_err();
    assert!(error.to_string().contains("has been replaced"), "{error}");
}

/// Somebody writes a file anew right after Skel did, and then a later one fails.
#[test]
fn what_cannot_be_put_back_is_not_called_untouched() {
    // The same file with other words in it, and another file. A new one can also get the number of
    // the one that was there, which reads like the first.
    for in_place in [true, false] {
        let own = Checkout::new();
        let mut slow = own.wants("b", Some("new"));
        // The copy waits here for a writer.
        let pipe = own.path("new/pipe");
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: the name ends in a zero.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        slow.new = New::File(pipe.clone(), false);
        let mut missing = own.wants("c", Some("new"));
        missing.new = New::File(own.path("new/none"), false);
        let puts = [own.wants("a", Some("new")), slow, missing];
        let why = std::thread::scope(|scope| {
            scope.spawn(|| {
                let writer = File::options().write(true).open(&pipe).unwrap();
                let at = own.path(if in_place { "top/a" } else { "outside/a" });
                std::fs::write(&at, "theirs").unwrap();
                std::fs::rename(&at, own.path("top/a")).unwrap();
                drop(writer);
            });
            own.all(&puts).unwrap_err()
        });
        let said = format!("{:#}", unless_lost(why, "Nothing was applied"));
        assert!(
            said.starts_with("not everything could be restored. The previous content of a is in "),
            "{in_place}: {said}"
        );
        // Both are there.
        let aside = said.split(" is in ").nth(1).unwrap();
        let aside = Path::new(aside.split(": ").next().unwrap());
        assert_eq!(std::fs::read_to_string(aside.join("0")).unwrap(), "a");
        let theirs = std::fs::read_to_string(own.path("top/a")).unwrap();
        assert_eq!(theirs, "theirs");
    }

    // Where all went back, nothing was done.
    let own = Checkout::new();
    let before = own.has();
    let mut missing = own.wants("c", Some("new"));
    missing.new = New::File(own.path("new/none"), false);
    let why = own
        .all(&[own.wants("a", Some("new")), missing])
        .unwrap_err();
    let said = format!("{:#}", unless_lost(why, "Nothing was applied"));
    assert!(said.starts_with("Nothing was applied: c: "), "{said}");
    assert_eq!(own.has(), before);
}
