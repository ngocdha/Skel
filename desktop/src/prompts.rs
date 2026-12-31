//! Messages that the person keeps under a name, to have them again after a `/`. They are in a file of
//! the window's own, for the person alone. Nothing of a repository gets in there.

use std::path::Path;
use std::path::PathBuf;

use rune::LiveRegion;
use rune::TextEdit;
use rune::Tx;
use serde_json::Value;
use serde_json::json;

use crate::app::App;
use crate::app::Dialog;
use crate::deeds;
use crate::drafts;

/// The most that are kept, the longest name in letters, and the longest text in bytes.
const MOST: usize = 200;
const NAME: usize = 40;
const LONGEST: usize = 256 << 10;
/// Where the name of a new one is written.
pub const PROMPT_NAME: &str = "prompt-name";

/// The messages by their names, in the order of those.
#[derive(Debug, Default)]
pub struct Prompts {
    file: Option<PathBuf>,
    all: Vec<(String, String)>,
}

/// The file, beside that of the settings.
pub fn file(prefs: Option<&Path>) -> Option<PathBuf> {
    Some(prefs?.with_file_name("skel-desktop-prompts.json"))
}

impl Prompts {
    pub fn load(file: Option<PathBuf>) -> Self {
        let all = read(file.as_deref());
        Self { file, all }
    }

    pub fn all(&self) -> &[(String, String)] {
        &self.all
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        let own = self.all.iter().find(|(own, _)| own == name);
        own.map(|(_, text)| text.as_str())
    }

    /// Keeps `text` under `name`, or nothing under it any more.
    fn set(&mut self, name: &str, text: Option<&str>) -> Result<(), String> {
        // Another window may have kept more since.
        let mut all = match &self.file {
            Some(file) if file.exists() => read(Some(file)),
            _ => self.all.clone(),
        };
        all.retain(|(own, _)| own != name);
        if let Some(text) = text {
            if all.len() >= MOST {
                return Err(format!(
                    "You can save at most {MOST} prompts. Remove one first."
                ));
            }
            all.push((name.to_owned(), text.to_owned()));
            all.sort();
        }
        if let Some(file) = &self.file {
            let own = all
                .iter()
                .map(|(name, text)| json!({"name": name, "text": text}));
            let own = format!("{:#}\n", Value::from_iter(own));
            drafts::replace(file, &own).map_err(|err| format!("Couldn't save it: {err}"))?;
        }
        self.all = all;
        Ok(())
    }
}

/// What the file has. Whatever is not understood is as if it was not there.
fn read(file: Option<&Path>) -> Vec<(String, String)> {
    let text = file.and_then(|file| std::fs::read_to_string(file).ok());
    let own: Value = serde_json::from_str(&text.unwrap_or_default()).unwrap_or_default();
    let all = own.as_array().into_iter().flatten();
    let all = all.filter_map(|own| Some((own["name"].as_str()?, own["text"].as_str()?)));
    let all = all.filter(|(name, _)| refusal(name).is_none());
    let mut all: Vec<_> = all.map(|(name, text)| (name.into(), text.into())).collect();
    all.sort();
    all.dedup_by(|one, other| one.0 == other.0);
    all.truncate(MOST);
    all
}

/// Whether this can be written after a `/`.
pub fn is_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    name.chars().all(plain)
}

/// Why no message can be kept under this name.
fn refusal(name: &str) -> Option<&'static str> {
    match () {
        () if name.is_empty() => Some("Enter a name."),
        () if !is_name(name) => Some("Use only a-z, 0-9 and hyphens."),
        () if name.len() > NAME => Some("This name is too long."),
        () if deeds::named(name).is_some() => {
            Some("The window already has a command with this name.")
        }
        () => None,
    }
}

impl App {
    /// Asks for a name to keep the message in the box under.
    pub fn name_prompt(&mut self, tx: &mut Tx) {
        self.prompt_name = TextEdit::new("");
        self.prompt_name.focused = true;
        self.edit.focused = false;
        self.no_prompt = None;
        self.dialog = Some(Dialog::KeepPrompt);
        tx.focus_when_shown(PROMPT_NAME, false);
        tx.instant();
    }

    /// The name as it would be kept.
    pub fn new_name(&self) -> String {
        let own = self.prompt_name.text.trim().trim_start_matches('/');
        own.to_ascii_lowercase().replace(' ', "-")
    }

    pub fn keep_prompt(&mut self, tx: &mut Tx) {
        let name = self.new_name();
        // Pictures are gone with their session, so only words are kept.
        let text = self.pasted.words(&self.edit.text);
        let why = match refusal(&name) {
            Some(why) => Err(why.to_owned()),
            None if text.is_empty() => Err("The message has no text.".into()),
            None if text.len() > LONGEST => {
                Err(format!("The message is longer than {} KB.", LONGEST >> 10))
            }
            None => self.prompts.set(&name, Some(&text)),
        };
        match why {
            Err(why) => self.no_prompt = Some(why),
            Ok(()) => {
                self.leave_prompt(tx);
                self.mention(&format!("Saved as /{name}"), tx);
            }
        }
        tx.instant();
    }

    pub fn leave_prompt(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.write(tx);
        tx.instant();
    }

    /// Asks once more before a kept message is gone, and then takes it away.
    pub fn drop_prompt(&mut self, name: &str, tx: &mut Tx) {
        if self.drops_prompt.as_deref() != Some(name) {
            self.drops_prompt = Some(name.to_owned());
        } else {
            self.drops_prompt = None;
            self.no_prompt = self.prompts.set(name, None).err();
            tx.announce(format!("Removed /{name}"), LiveRegion::Polite);
        }
        tx.instant();
    }

    /// Puts words in the place of what is in the message box, which can be undone there.
    pub fn insert_words(&mut self, words: &str, tx: &mut Tx) {
        self.edit.set_selection(0, self.edit.text.len());
        self.edit.insert(words);
        self.no_command = None;
        // Else the list would be there again for a message that begins with the sign.
        self.offers_closed = true;
        tx.follow_edge();
    }
}

/// What the model is told of a skill that the person names. It has the list of them already.
pub fn use_skill(name: &str) -> String {
    format!("Use the skill `{name}` for this: read it with `read_skill` first. ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_comes_back_by_its_name_in_another_window_too() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().unwrap();
        let path = file(Some(&folder.path().join("new/skel-desktop.json"))).unwrap();
        let window = || Prompts::load(Some(path.clone()));
        let (mut one, mut two) = (window(), window());
        one.set("review", Some("Look\nat it")).unwrap();
        two.set("b", Some("text")).unwrap();
        two.set("b", Some("other")).unwrap();
        assert_eq!(window().get("review"), Some("Look\nat it"));
        assert_eq!(window().all().len(), 2);
        assert_eq!(two.get("b"), Some("other"));
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        one.set("b", None).unwrap();
        assert_eq!(window().get("b"), None);
        // The last one goes too.
        one.set("review", None).unwrap();
        assert!(window().all().is_empty());
    }

    #[test]
    fn a_name_is_one_that_nothing_else_has() {
        for name in ["review", "a-1"] {
            assert_eq!(refusal(name), None, "{name}");
        }
        let long = "a".repeat(NAME + 1);
        for name in ["", "a b", "/a", "Ä", "new", "clear", "compact", &long] {
            assert!(refusal(name).is_some(), "{name}");
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("p.json");
        for text in [
            "",
            "{",
            "[1]",
            r#"[{"name":"new","text":"x"},{"name":"a"}]"#,
        ] {
            std::fs::write(&path, text).unwrap();
            assert!(Prompts::load(Some(path.clone())).all().is_empty(), "{text}");
        }
    }
}
