//! Which of the changed files the person has seen. A mark is on what was changed and not on the file, so
//! it goes once something else is changed there, and comes back with what was seen. That helps the
//! person and guards nothing.
//!
//! The marks come back with their session, also in another window. On the disk they are digests, for the
//! person alone, and only where Skel may keep what they write (`persistence` under `[history]`).

use std::fmt;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;

use serde_json::Value;
use serde_json::json;

use crate::drafts;
use crate::engine::Wake;

/// The most sessions whose marks are kept, the newest of them.
const MOST: usize = 100;
/// The most marks of one session.
const EACH: usize = 1000;

/// What a change is known by. Should another version of Rust count it otherwise, the files are as new.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Digest([u64; 2]);

impl Digest {
    fn of(own: &impl Hash) -> Self {
        Self([0u8, 1].map(|half| {
            let mut hash = DefaultHasher::new();
            (half, own).hash(&mut hash);
            hash.finish()
        }))
    }

    fn read(text: &str) -> Option<Self> {
        let half = |at| u64::from_str_radix(text.get(at)?, 16).ok();
        (text.len() == 32).then_some(Self([half(0..16)?, half(16..32)?]))
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}{:016x}", self.0[0], self.0[1])
    }
}

/// What the person has seen in one session, the oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marks(Vec<Digest>);

impl Marks {
    pub fn has(&self, what: &impl Hash) -> bool {
        // Most sessions have no mark, and to read every change takes time.
        !self.0.is_empty() && self.0.contains(&Digest::of(what))
    }

    /// Marks the change as seen, or takes the mark back. Another file has bookmarks on messages in the
    /// same way.
    pub fn set(&mut self, what: &impl Hash, seen: bool) {
        let own = Digest::of(what);
        self.0.retain(|other| *other != own);
        self.0.extend(seen.then_some(own));
        let over = self.0.len().saturating_sub(EACH);
        self.0.drain(..over);
    }

    /// Adds those that were on the disk to the ones that were set meanwhile.
    pub fn join(&mut self, saved: Self) {
        let own = std::mem::replace(self, saved);
        self.0.retain(|other| !own.0.contains(other));
        self.0.extend(own.0);
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Kept {
    session: String,
    marks: Marks,
    /// It may be on the disk.
    keeps: bool,
    /// It is not written yet.
    news: bool,
}

/// The marks of all sessions. What takes the disk is done beside the window.
#[derive(Clone, Default)]
pub struct Seen {
    file: Option<PathBuf>,
    /// Those of this window, the oldest first.
    own: Arc<Mutex<Vec<Kept>>>,
    /// Who writes the file has this.
    turn: Arc<Mutex<()>>,
    writes: Arc<AtomicUsize>,
}

/// The file, beside that of the drafts.
pub fn file(state: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    let drafts = drafts::file(state, home)?;
    Some(drafts.with_file_name("skel-desktop-seen.json"))
}

fn lock<T>(own: &Mutex<T>) -> MutexGuard<'_, T> {
    own.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Seen {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self {
            file,
            ..Self::default()
        }
    }

    /// The marks of `session`, as far as this window has them.
    pub fn of(&self, session: &str) -> Option<Marks> {
        let own = lock(&self.own);
        let own = own.iter().find(|own| own.session == session);
        own.map(|own| own.marks.clone())
    }

    /// Reads those on the disk, where another window may have written since. `wake` is called once that is
    /// done, whether there are any or not.
    pub fn read(&self, session: &str, wake: Wake) -> Option<mpsc::Receiver<Marks>> {
        let (file, session) = (self.file.clone()?, session.to_owned());
        let (send, marks) = mpsc::channel();
        let this = self.clone();
        let read = move || {
            let turn = lock(&this.turn);
            let is_it = |own: &Kept| own.session == session;
            // What this window is yet to write is newer than what is there.
            let waits = lock(&this.own).iter().any(|own| is_it(own) && own.news);
            let saved = read(&file).into_iter().find(is_it);
            drop(turn);
            if let Some(own) = saved.filter(|_| !waits) {
                let _ = send.send(own.marks);
            }
            drop(send);
            wake();
        };
        let thread = std::thread::Builder::new().name("skel-seen".into());
        thread.spawn(read).ok().map(|_| marks)
    }

    /// Keeps the marks of `session`, on the disk too if it `keeps`.
    pub fn keep(&self, session: &str, marks: &Marks, keeps: bool) {
        put(
            &mut lock(&self.own),
            Kept {
                session: session.into(),
                marks: marks.clone(),
                keeps,
                news: true,
            },
        );
        let Some(file) = self.file.clone() else {
            return;
        };
        let this = self.clone();
        self.writes.fetch_add(1, Ordering::SeqCst);
        let write = move || {
            let turn = lock(&this.turn);
            // Whatever was marked until now is written, so the last one to write has all of it. The rest is
            // left as it is there: another window may have marked more since.
            let own: Vec<Kept> = lock(&this.own)
                .iter_mut()
                .filter_map(|own| std::mem::take(&mut own.news).then(|| own.clone()))
                .collect();
            // One that cannot remember works all the same.
            let before = read(&file);
            let mut saved = before.clone();
            for own in own {
                match own.keeps && !own.marks.0.is_empty() {
                    true => put(&mut saved, own),
                    false => saved.retain(|other| other.session != own.session),
                }
            }
            if saved != before {
                let _ = write(&file, &saved);
            }
            drop(turn);
            this.writes.fetch_sub(1, Ordering::SeqCst);
        };
        let thread = std::thread::Builder::new().name("skel-seen".into());
        if thread.spawn(write).is_err() {
            self.writes.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Whether something is still being written.
    pub fn is_writing(&self) -> bool {
        self.writes.load(Ordering::SeqCst) > 0
    }
}

fn put(all: &mut Vec<Kept>, own: Kept) {
    all.retain(|other| other.session != own.session);
    all.push(own);
    let over = all.len().saturating_sub(MOST);
    all.drain(..over);
}

/// What the file has. Whatever is not understood is as if it was not there.
fn read(file: &Path) -> Vec<Kept> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let own: Value = serde_json::from_str(&text).unwrap_or_default();
    let all = own.as_array().into_iter().flatten();
    all.filter_map(|own| {
        let marks = own["seen"].as_array()?.iter();
        let marks = marks.filter_map(|own| Digest::read(own.as_str()?));
        Some(Kept {
            session: own["session"].as_str()?.to_owned(),
            marks: Marks(marks.collect()),
            keeps: true,
            news: false,
        })
    })
    .collect()
}

fn write(file: &Path, all: &[Kept]) -> std::io::Result<()> {
    if all.is_empty() {
        return std::fs::remove_file(file);
    }
    let all = all.iter().map(|own| {
        let marks: Vec<String> = own.marks.0.iter().map(Digest::to_string).collect();
        json!({"session": own.session, "seen": marks})
    });
    drafts::replace(file, &Value::from_iter(all).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skel_events::Change;
    use skel_events::Edit;
    use std::time::Duration;

    fn change(path: &str, text: &str) -> Change {
        Change {
            path: path.into(),
            moved_to: None,
            edit: Edit::Added(text.into()),
        }
    }

    fn marks(all: &[&Change]) -> Marks {
        let mut own = Marks::default();
        all.iter().for_each(|change| own.set(change, true));
        own
    }

    impl Seen {
        fn settle(&self) {
            while self.is_writing() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// What another window finds of this session.
        fn saved(&self, session: &str) -> Marks {
            self.settle();
            let own = Self::new(self.file.clone());
            let marks = own.read(session, Arc::new(|| {}));
            let marks = marks.and_then(|own| own.recv().ok());
            marks.unwrap_or_default()
        }
    }

    #[test]
    fn a_mark_is_on_what_was_changed_and_on_nothing_else() {
        let own = change("/w/a.rs", "1\n");
        let mut all = marks(&[&own]);
        assert!(all.has(&own));
        for other in [
            change("/w/a.rs", "2\n"),
            change("/w/b.rs", "1\n"),
            Change {
                edit: Edit::Removed("1\n".into()),
                ..own.clone()
            },
            Change {
                moved_to: Some("/w/c.rs".into()),
                ..own.clone()
            },
        ] {
            assert!(!all.has(&other), "{other:?}");
        }
        all.set(&own, false);
        assert!(!all.has(&own) && all == Marks::default());
    }

    #[test]
    fn the_oldest_marks_of_a_session_go_first() {
        let own = |at: usize| change("/w/a.rs", &at.to_string());
        let mut all = Marks::default();
        for at in 0..=EACH {
            all.set(&own(at), true);
        }
        assert_eq!(all.0.len(), EACH);
        assert!(!all.has(&own(0)) && all.has(&own(1)) && all.has(&own(EACH)));
    }

    #[test]
    fn marks_come_back_in_another_window_and_are_for_the_person_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("new/seen.json");
        let (a, b) = (change("/w/a.rs", "secret"), change("/w/b.rs", "b"));
        let one = Seen::new(Some(file.clone()));
        one.keep("s", &marks(&[&a]), true);
        one.keep("s", &marks(&[&a, &b]), true);
        one.keep("other", &marks(&[&b]), true);
        assert_eq!(one.saved("s"), marks(&[&a, &b]));
        assert_eq!(one.saved("other"), marks(&[&b]));
        assert_eq!(one.saved("none"), Marks::default());
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("a.rs") && !text.contains("secret"), "{text}");
        // What was marked before the disk was read stays.
        let mut own = marks(&[&b]);
        own.join(marks(&[&a, &b]));
        assert_eq!(own, marks(&[&a, &b]));

        // The last mark that is taken back leaves nothing behind.
        one.keep("s", &Marks::default(), true);
        one.keep("other", &Marks::default(), true);
        one.settle();
        assert!(!file.exists());
    }

    #[test]
    fn a_window_leaves_what_another_one_has_marked_since() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("seen.json");
        let (one, two) = (Seen::new(Some(file.clone())), Seen::new(Some(file)));
        let (a, b) = (change("/w/a.rs", "a"), change("/w/b.rs", "b"));
        one.keep("s", &marks(&[&a]), true);
        one.settle();
        two.keep("s", &marks(&[&a, &b]), true);
        two.settle();
        // What the first one marks elsewhere is no news of this session.
        one.keep("t", &marks(&[&a]), true);
        assert_eq!(one.saved("s"), marks(&[&a, &b]));
        assert_eq!(one.saved("t"), marks(&[&a]));
        // It hears of the others once it opens that session again.
        let read = one.read("s", Arc::new(|| {})).unwrap().recv().unwrap();
        assert_eq!(read, marks(&[&a, &b]));
    }

    #[test]
    fn what_is_yet_to_be_written_is_newer_than_what_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let own = Seen::new(Some(folder.path().join("seen.json")));
        let (a, b) = (change("/w/a.rs", "a"), change("/w/b.rs", "b"));
        own.keep("s", &marks(&[&a, &b]), true);
        own.settle();
        // The mark on one is taken back, and the session is opened again before that is on the disk.
        lock(&own.own)[0].marks = marks(&[&a]);
        lock(&own.own)[0].news = true;
        let read = own.read("s", Arc::new(|| {})).unwrap();
        assert!(read.recv().is_err());
        assert_eq!(own.of("s"), Some(marks(&[&a])));
    }

    #[test]
    fn what_may_not_be_kept_stays_in_the_window() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("seen.json");
        let own = Seen::new(Some(file.clone()));
        let a = marks(&[&change("/w/a.rs", "a")]);
        // What was kept before goes, once it may not be any more.
        own.keep("s", &a, true);
        own.keep("s", &a, false);
        assert_eq!(own.saved("s"), Marks::default());
        assert!(!file.exists());
        assert_eq!(own.of("s"), Some(a.clone()));
        let nowhere = Seen::default();
        nowhere.keep("s", &a, true);
        assert_eq!(nowhere.of("s"), Some(a));
        assert!(!nowhere.is_writing());
        assert!(nowhere.read("s", Arc::new(|| {})).is_none());
    }

    #[test]
    fn nonsense_in_the_file_is_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("seen.json");
        for text in [
            "",
            "{",
            "{}",
            "[3,{\"session\":\"s\"},{\"session\":1,\"seen\":[]}]",
            "[{\"session\":\"s\",\"seen\":[1,\"\",\"xyz\",\"é000000000000000000000000000000\"]}]",
        ] {
            std::fs::write(&file, text).unwrap();
            let own = Seen::new(Some(file.clone()));
            assert_eq!(own.saved("s"), Marks::default(), "{text}");
        }
    }
}
