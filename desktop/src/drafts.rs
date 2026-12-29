//! What the person wrote and did not send, for each session. It comes back with the session, also
//! in another window. On disk it is for the person alone, and only where Skel may keep what they
//! write (`persistence` under `[history]`).

use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;

use serde_json::Value;
use serde_json::json;

/// The most drafts that are kept, the newest of them, as CodeNomad keeps them.
const MOST: usize = 24;
/// The longest text that is written to the disk, in bytes.
const LONGEST: usize = 256 << 10;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    session: String,
    text: String,
}

#[derive(Debug, Default)]
pub struct Drafts {
    file: Option<PathBuf>,
    /// Those of this window, the oldest first.
    own: Vec<Draft>,
}

/// The file, by the variables that say where such files go.
pub fn file(state: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    let state = state.filter(|own| own.is_absolute());
    let state = state.or_else(|| Some(home?.join(".local/state")))?;
    Some(state.join("skel-desktop-drafts.json"))
}

impl Drafts {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self { file, own: vec![] }
    }

    /// The draft of `session`. This window's own is newer than the one on the disk.
    pub fn of(&self, session: &str) -> Option<String> {
        let own = self.own.iter().find(|own| own.session == session);
        let own = own.cloned().or_else(|| {
            let saved = read(self.file.as_deref());
            saved.into_iter().find(|own| own.session == session)
        });
        own.map(|own| own.text).filter(|text| !text.is_empty())
    }

    /// Keeps `text` as the draft of `session`, or that there is none: on the disk too if it `keeps`.
    pub fn keep(&mut self, session: &str, text: &str, keeps: bool) {
        let text = if text.trim().is_empty() { "" } else { text };
        let draft = Draft {
            session: session.into(),
            text: text.into(),
        };
        // An empty one stays, so that the one on the disk does not come back.
        put(&mut self.own, draft.clone());
        let Some(file) = self.file.as_deref() else {
            return;
        };
        // Another window may have written it since.
        let before = read(Some(file));
        let mut saved = before.clone();
        match keeps && !text.is_empty() && text.len() <= LONGEST {
            true => put(&mut saved, draft),
            false => saved.retain(|own| own.session != session),
        }
        // A window that cannot remember works all the same.
        if saved != before {
            let _ = write(file, &saved);
        }
    }
}

fn put(drafts: &mut Vec<Draft>, draft: Draft) {
    drafts.retain(|own| own.session != draft.session);
    drafts.push(draft);
    let over = drafts.len().saturating_sub(MOST);
    drafts.drain(..over);
}

/// What the file has. Whatever is not understood is as if it was not there.
fn read(file: Option<&Path>) -> Vec<Draft> {
    let text = file.and_then(|file| std::fs::read_to_string(file).ok());
    let own: Value = serde_json::from_str(&text.unwrap_or_default()).unwrap_or_default();
    let drafts = own.as_array().into_iter().flatten();
    drafts
        .filter_map(|own| {
            Some(Draft {
                session: own["session"].as_str()?.to_owned(),
                text: own["text"].as_str()?.to_owned(),
            })
        })
        .collect()
}

fn write(file: &Path, drafts: &[Draft]) -> std::io::Result<()> {
    if drafts.is_empty() {
        return std::fs::remove_file(file);
    }
    let drafts = drafts
        .iter()
        .map(|own| json!({"session": own.session, "text": own.text}));
    replace(file, &Value::from_iter(drafts).to_string())
}

/// Writes `text` in the place of what the file has, for the person alone.
pub fn replace(file: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Another window may read it at this moment.
    let new = file.with_extension(format!("{}.new", std::process::id()));
    let _ = std::fs::remove_file(&new);
    let mut options = std::fs::OpenOptions::new();
    let options = options.write(true).create_new(true).mode(0o600);
    let written = options
        .open(&new)
        .and_then(|mut own| own.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&new, file));
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_comes_back_with_its_session_in_another_window_too() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("new/drafts.json");
        let window = || Drafts::new(Some(file.clone()));
        let mut one = window();
        one.keep("a", "for a", true);
        one.keep("b", "for b", true);
        assert_eq!(window().of("a").as_deref(), Some("for a"));
        assert_eq!(window().of("b").as_deref(), Some("for b"));
        assert_eq!(window().of("c"), None);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        // It was sent, or deleted.
        one.keep("a", " \n", true);
        assert_eq!((one.of("a"), window().of("a")), (None, None));
        one.keep("b", "", true);
        assert!(!file.exists());
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            0
        );
    }

    #[test]
    fn what_may_not_be_kept_stays_in_the_window() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        let mut own = Drafts::new(Some(file.clone()));
        own.keep("a", "secret", false);
        assert_eq!(own.of("a").as_deref(), Some("secret"));
        assert!(!file.exists());
        // One that was kept before goes.
        own.keep("b", "text", true);
        own.keep("b", "text", false);
        assert!(!file.exists());
        let long = "x".repeat(LONGEST + 1);
        own.keep("c", &long, true);
        assert!(!file.exists());
        assert_eq!(own.of("c"), Some(long));
        let mut nowhere = Drafts::default();
        nowhere.keep("a", "here", true);
        assert_eq!(nowhere.of("a").as_deref(), Some("here"));
    }

    #[test]
    fn only_the_newest_are_kept_and_nonsense_is_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("drafts.json");
        for text in ["", "{", "{}", "[3,{\"session\":1}]"] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(Drafts::new(Some(file.clone())).of("a"), None, "{text}");
        }
        let mut own = Drafts::new(Some(file.clone()));
        for at in 0..=MOST {
            own.keep(&at.to_string(), "text", true);
        }
        let own = Drafts::new(Some(file));
        assert_eq!(own.of("0"), None);
        assert!(own.of("1").is_some());
        assert_eq!(read(own.file.as_deref()).len(), MOST);
    }

    #[test]
    fn the_file_is_where_such_files_go() {
        let home = Some(Path::new("/home/you"));
        let own = "/home/you/.local/state/skel-desktop-drafts.json";
        assert_eq!(file(None, home), Some(own.into()));
        assert_eq!(file(Some("here".into()), home), Some(own.into()));
        let state = file(Some("/s".into()), home);
        assert_eq!(state, Some("/s/skel-desktop-drafts.json".into()));
        assert_eq!(file(None, None), None);
    }
}
