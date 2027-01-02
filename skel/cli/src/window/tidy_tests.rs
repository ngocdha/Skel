//! Unit tests for desktop session rename, pin, archive, unarchive, and delete operations (`window/tidy.rs`).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use skel_events::window::Home;
use skel_events::window::Listed;

use super::*;
use crate::window::look;

/// A Skel home with sessions, the last of which was used last.
struct Saved {
    _dir: tempfile::TempDir,
    home: AbsolutePathBuf,
    ids: Vec<String>,
    files: Vec<PathBuf>,
}

fn saved(asked: &[&str]) -> Saved {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let mut own = Saved {
        _dir: dir,
        home: AbsolutePathBuf::from_absolute_path(&home).unwrap(),
        ids: vec![],
        files: vec![],
    };
    for (nth, asked) in asked.iter().enumerate() {
        let nth = u32::try_from(nth).unwrap();
        let (id, file) = sessions::tests::save(&home, &home, nth, "p", asked, "Done.");
        let used =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000 + u64::from(nth));
        let open = std::fs::File::options().append(true).open(&file).unwrap();
        open.set_modified(used).unwrap();
        own.ids.push(id.to_string());
        own.files.push(file);
    }
    own
}

impl Saved {
    async fn tidy(&self, nth: usize, what: Tidy) -> Result<(), String> {
        let done = tidy(&self.home, &self.ids[nth], &what).await;
        done.map_err(|why| format!("{why:#}"))
    }

    async fn look(&self, most: usize) -> Home {
        look(&self.home, None, most).await.unwrap()
    }

    async fn archived(&self) -> Vec<Listed> {
        match archived(&self.home, 10).await.unwrap() {
            Down::Archived { sessions, .. } => sessions,
            other => panic!("{other:?}"),
        }
    }
}

fn names(all: &[Listed]) -> Vec<&str> {
    all.iter()
        .map(|own| own.name.as_deref().unwrap_or(&own.asked))
        .collect()
}

#[tokio::test]
async fn a_name_and_a_pin_are_kept_and_taken_back() {
    let own = saved(&["one", "two", "three"]);
    assert_eq!(names(&own.look(10).await.sessions), ["three", "two", "one"]);
    own.tidy(0, Tidy::Rename("  the\nfirst ".into()))
        .await
        .unwrap();
    let found = own.look(10).await.sessions;
    // It is no use of the session, so it stays where it was.
    assert_eq!(found[2].name.as_deref(), Some("the first"));
    assert_eq!(found[2].asked, "one");
    own.tidy(0, Tidy::Rename(" ".into())).await.unwrap();
    assert_eq!(names(&own.look(10).await.sessions), ["three", "two", "one"]);

    // A pinned one is listed however old it is, and once.
    own.tidy(0, Tidy::Pin(true)).await.unwrap();
    let found = own.look(1).await;
    assert_eq!(names(&found.sessions), ["three", "one"]);
    assert!(found.more && found.sessions[1].pinned && !found.sessions[0].pinned);
    assert_eq!(own.look(10).await.sessions.len(), 3);
    own.tidy(0, Tidy::Pin(false)).await.unwrap();
    assert_eq!(names(&own.look(1).await.sessions), ["three"]);
}

#[tokio::test]
async fn an_archived_session_is_out_of_the_list_until_it_is_brought_back() {
    let own = saved(&["one", "two"]);
    assert!(!own.look(10).await.archived);
    own.tidy(0, Tidy::Rename("kept".into())).await.unwrap();
    let text = std::fs::read(&own.files[0]).unwrap();
    own.tidy(0, Tidy::Archive).await.unwrap();
    let found = own.look(10).await;
    assert_eq!(names(&found.sessions), ["two"]);
    assert!(found.archived);
    let archived = own.archived().await;
    assert_eq!(names(&archived), ["kept"]);
    assert_eq!(archived[0].profile.as_deref(), Some("p"));

    own.tidy(0, Tidy::Restore).await.unwrap();
    assert!(own.archived().await.is_empty() && !own.look(10).await.archived);
    // It is where it was in the order too.
    let found = own.look(10).await.sessions;
    assert_eq!(names(&found), ["two", "kept"]);
    assert_eq!(std::fs::read(&own.files[0]).unwrap(), text);
}

#[tokio::test]
async fn a_deleted_session_leaves_nothing_and_takes_no_other() {
    let own = saved(&["one", "two", "three"]);
    let output = own.home.join("skel-output");
    use std::os::unix::fs::DirBuilderExt as _;
    let mut private = std::fs::DirBuilder::new();
    private.recursive(true).mode(0o700);
    private.create(output.join(&own.ids[0])).unwrap();
    std::fs::write(output.join(&own.ids[0]).join("call.txt"), "x").unwrap();
    for folder in ["efforts", "models"] {
        std::fs::create_dir_all(own.home.join(folder)).unwrap();
        for id in &own.ids[..2] {
            std::fs::write(own.home.join(folder).join(id), "x").unwrap();
        }
    }
    own.tidy(0, Tidy::Delete).await.unwrap();
    assert_eq!(names(&own.look(10).await.sessions), ["three", "two"]);
    assert!(!own.files[0].exists() && !output.join(&own.ids[0]).exists());
    for folder in ["efforts", "models"] {
        assert!(!own.home.join(folder).join(&own.ids[0]).exists());
        assert!(own.home.join(folder).join(&own.ids[1]).exists());
    }
    assert!(own.tidy(0, Tidy::Delete).await.is_err());
    // An archived one goes from where it is.
    own.tidy(1, Tidy::Archive).await.unwrap();
    own.tidy(1, Tidy::Delete).await.unwrap();
    assert!(own.archived().await.is_empty());
    assert_eq!(names(&own.look(10).await.sessions), ["three"]);
}

#[tokio::test]
async fn one_that_a_process_has_stays() {
    let own = saved(&["one"]);
    let thread = ThreadId::from_string(&own.ids[0]).unwrap();
    let lock = acquire_skel_output_lock(&own.home, &thread).unwrap();
    for what in [Tidy::Archive, Tidy::Delete] {
        let why = own.tidy(0, what).await.unwrap_err();
        assert!(
            why.contains("open") || why.contains("seems to be running"),
            "{why}"
        );
        assert!(!why.contains("one"), "it says the prompt again: {why}");
    }
    assert!(own.files[0].exists());
    // A name changes nothing for that process.
    own.tidy(0, Tidy::Rename("named".into())).await.unwrap();
    assert_eq!(names(&own.look(10).await.sessions), ["named"]);
    drop(lock);
    own.tidy(0, Tidy::Archive).await.unwrap();
}

#[tokio::test]
async fn nothing_moves_through_a_link_and_no_other_name_is_taken() {
    let own = saved(&["one"]);
    let elsewhere = own._dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, own.home.join("archived_sessions")).unwrap();
    for what in [Tidy::Archive, Tidy::Delete] {
        let why = own.tidy(0, what).await.unwrap_err();
        assert!(why.contains("is a link"), "{why}");
    }
    assert!(own.files[0].exists());
    for id in ["", "../x", "latest"] {
        assert!(tidy(&own.home, id, &Tidy::Delete).await.is_err());
    }
}
