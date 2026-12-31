//! What the message box offers while it is written: the window's commands after a `/`, the files of
//! the folder after an `@`. And the palette, which finds every command and session by its words. The
//! rules are the terminal's: the arrows mark, Tab or Enter takes, Escape closes.

use std::sync::Arc;

use skel_events::one_row;

use super::*;
use crate::deeds;
use crate::deeds::Deed;
use crate::names::Names;
use crate::prompts::use_skill;
use crate::rail;
use crate::rail::Stop;

/// The most that the palette lists.
const FOUND: usize = 50;
/// The most saved sessions there before anything is written.
const RECENT: usize = 6;
/// The most messages of the session in front.
const MESSAGES: usize = 12;

/// One thing that the message box offers.
#[derive(Clone)]
pub enum Offer {
    Deed(&'static Deed),
    File(String),
    /// A message that the person kept, by its name, and how it begins.
    Prompt(String, String),
    /// A skill that they approved, and what it says of itself.
    Skill(String, String),
}

/// One thing that the palette found.
#[derive(Clone)]
pub enum Found {
    Session(Opened),
    /// A message of the session in front.
    Message(Stop),
    Deed(&'static Deed),
    Saved(Listed),
    /// To look for these words in what was said in every saved session.
    Search(String),
    /// A session that says them, and where.
    Said(Listed, String),
}

/// The element of the offer at this place.
pub fn offer_key(at: usize) -> String {
    format!("offer-{at}")
}

/// The element of what the palette found at this place.
pub fn found_key(at: usize) -> String {
    format!("found-{at}")
}

/// Where the palette is written.
pub const PALETTE: &str = "palette-input";

/// The `@` word that the caret is at the end of: where it begins, and what follows the `@`.
fn mention(edit: &TextEdit) -> Option<(usize, &str)> {
    if edit.anchor != edit.focus {
        return None;
    }
    let before = edit.text.get(..edit.focus)?;
    let start = before.rfind(char::is_whitespace).map_or(0, |at| {
        at + before[at..].chars().next().map_or(0, char::len_utf8)
    });
    Some((start, before[start..].strip_prefix('@')?))
}

/// The command that is being written: all there is, from a `/` on.
fn typed(edit: &TextEdit) -> Option<&str> {
    let name = edit.text.strip_prefix('/')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    name.chars().all(plain).then_some(name)
}

impl App {
    /// What the message box offers now.
    pub fn offers(&self) -> Vec<Offer> {
        if self.offers_closed || self.edit.is_composing() {
            return vec![];
        }
        if let Some((_, query)) = mention(&self.edit) {
            let found = self.files.matching(query);
            return found.into_iter().map(Offer::File).collect();
        }
        let Some(typed) = typed(&self.edit) else {
            return vec![];
        };
        let all = deeds::ALL.iter();
        let all = all.filter(|own| !own.name.is_empty() && own.name.starts_with(typed));
        let mut all: Vec<_> = all.filter(|own| (own.can)(self)).map(Offer::Deed).collect();
        let fits = |own: &&(String, String)| own.0.starts_with(typed);
        let kept = self.prompts.all().iter().filter(fits);
        all.extend(kept.map(|(name, text)| Offer::Prompt(name.clone(), rail::preview(text))));
        let skills = self.talk.iter().flat_map(|own| &own.session.skills);
        let skills = skills.filter(fits);
        all.extend(skills.map(|(name, says)| Offer::Skill(name.clone(), says.clone())));
        all
    }

    /// The name of the list that is open.
    pub fn offers_list(&self) -> Option<&'static str> {
        if self.offers_closed || self.edit.is_composing() {
            return None;
        }
        if mention(&self.edit).is_some() {
            return Some("mentions");
        }
        (!self.offers().is_empty()).then_some("commands")
    }

    /// Why an `@` has no file to offer.
    pub fn no_offers(&self) -> &'static str {
        match self.files.known() {
            true => "No file matches",
            false => "Loading files",
        }
    }

    /// The place of the mark in the list.
    pub fn marked(&self) -> usize {
        self.offered.min(self.offers().len().saturating_sub(1))
    }

    /// Reads the files of the folder once an `@` or an answer wants them, on a thread of its own.
    pub(super) fn poll_offers(&mut self) -> bool {
        let mut changed = false;
        if let Some((list, names)) = self.listed.as_ref().and_then(|own| own.try_iter().last()) {
            self.files.loaded(list);
            self.right.names = names;
            changed = true;
        }
        let typed = !self.offers_closed && mention(&self.edit).is_some();
        if !self.wants_names() && !typed {
            return changed;
        }
        let folder = match &self.talk {
            Some(talk) => Some(talk.session.cwd.clone()),
            None => words::typed(&self.form.folder.text, self.home_folder.as_deref()),
        };
        let (Some(folder), Some(wake)) = (folder, self.wake.clone()) else {
            return changed;
        };
        if self.files_of.as_ref() != Some(&folder) {
            let (send, listed) = mpsc::channel();
            let arrive = move |list: Vec<String>| {
                let names = Names::new(&list);
                let _ = send.send((list, names));
                wake();
            };
            self.right.names = Names::default();
            self.files = Files::new(folder.clone(), Arc::new(arrive));
            self.files_of = Some(folder);
            self.listed = Some(listed);
        }
        self.files.load();
        changed
    }

    /// A key while something is offered. Whether it was for the list.
    pub(super) fn offers_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let bare = !(ev.mods.shift || ev.mods.ctrl || ev.mods.alt || ev.mods.cmd || ev.mods.logo);
        if !bare || self.offers_list().is_none() {
            return false;
        }
        if ev.key == Key::Escape {
            self.offers_closed = true;
            tx.instant();
            return true;
        }
        let count = self.offers().len();
        if count == 0 {
            return false;
        }
        let at = self.marked();
        match ev.key {
            Key::Up => self.offered = at.checked_sub(1).unwrap_or(count - 1),
            Key::Down => self.offered = (at + 1) % count,
            Key::Tab => self.take_offer(at, false, tx),
            // The key that wrote the word may still be down.
            Key::Enter if tx.key_repeat() => {}
            Key::Enter => self.take_offer(at, true, tx),
            _ => return false,
        }
        if matches!(ev.key, Key::Up | Key::Down) {
            tx.scroll_into_view(offer_key(self.offered));
        }
        tx.instant();
        true
    }

    /// Puts the offer at this place into the message, or does it if it is a command and `does`.
    pub fn take_offer(&mut self, at: usize, does: bool, tx: &mut Tx) {
        match self.offers().into_iter().nth(at) {
            Some(Offer::File(path)) => {
                if let Some((start, _)) = mention(&self.edit) {
                    self.edit.set_selection(start, self.edit.focus);
                    self.edit.insert(&format!("{path} "));
                }
            }
            Some(Offer::Deed(own)) if does => {
                self.edit = TextEdit::new("");
                self.edit.focused = true;
                (own.does)(self, tx);
            }
            Some(Offer::Deed(own)) => {
                let typed = format!("/{}", own.name);
                self.edit.set_selection(0, self.edit.text.len());
                self.edit.insert(&typed);
            }
            Some(Offer::Prompt(name, _)) => {
                if let Some(text) = self.prompts.get(&name).map(str::to_owned) {
                    self.insert_words(&text, tx);
                }
            }
            Some(Offer::Skill(name, _)) => self.insert_words(&use_skill(&name), tx),
            None => {}
        }
        self.offered = 0;
        tx.instant();
    }

    /// A message that begins with a `/`. It is for the window, and the model never gets it.
    pub(super) fn command(&mut self, command: &str, text: &str, tx: &mut Tx) {
        let shown = one_row(command);
        let alone = text.trim() == command;
        let name = command.trim_start_matches('/');
        // The list was closed, or another one is the first in it. Nothing is sent before it was seen.
        if alone && deeds::named(name).is_none() {
            let has = |own: &&(String, String)| own.0 == name;
            let skills = self.talk.iter().flat_map(|own| &own.session.skills);
            let skill = skills.clone().find(has).map(|(name, _)| use_skill(name));
            let words = self.prompts.get(name).map(str::to_owned).or(skill);
            if let Some(words) = words {
                self.insert_words(&words, tx);
                return tx.instant();
            }
        }
        let why = match deeds::named(name) {
            Some(own) if alone && (own.can)(self) => {
                let focused = self.edit.focused;
                self.edit = TextEdit::new("");
                self.edit.focused = focused;
                self.no_command = None;
                return (own.does)(self, tx);
            }
            Some(_) if !alone => {
                format!("{shown} doesn't take any text after it, so nothing was sent.")
            }
            Some(_) => format!("{shown} can't be used right now."),
            None => {
                format!(
                    "There is no command {shown}, so nothing was sent. Type / to list the \
                     commands."
                )
            }
        };
        self.no_command = Some((command.into(), why));
        tx.instant();
    }

    // ---- the palette -----------------------------------------------------------------------

    pub fn open_palette(&mut self, tx: &mut Tx) {
        self.palette = TextEdit::new("");
        self.palette.focused = true;
        self.palette_at = 0;
        self.edit.focused = false;
        self.filter.focused = false;
        self.dialog = Some(Dialog::Palette);
        tx.focus_when_shown(PALETTE, false);
        tx.instant();
    }

    pub fn close_palette(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.palette.focused = false;
        match self.stage {
            Stage::Live => self.give_back_keys(tx),
            _ => self.arrives = true,
        }
        tx.instant();
    }

    /// What the palette lists: before anything is written the open sessions, the commands and the
    /// newest sessions, and then whatever has every word.
    pub fn found(&self) -> Vec<Found> {
        let words = self.palette.text.trim();
        let folder = |own: &Path| crate::words::folder(own, self.home_folder.as_deref());
        let has = |texts: &[&str]| crate::words::found(words, texts);
        let mut all = vec![];
        for own in self.open_sessions() {
            if !own.front && !own.leaving && has(&[&own.name, &folder(&own.folder), &own.profile]) {
                all.push(Found::Session(own));
            }
        }
        // Without a word only the bookmarks, which are few.
        let wanted = |own: &&Stop| match words.is_empty() {
            true => own.marked,
            false => has(&[&own.words]),
        };
        let stops = self.railed();
        let stops = stops.iter().filter(wanted).cloned();
        all.extend(stops.take(MESSAGES).map(Found::Message));
        for own in &deeds::ALL {
            if (own.can)(self) && has(&[own.words, own.name]) {
                all.push(Found::Deed(own));
            }
        }
        if let Known::Is(home) = &self.known {
            let profile = |own: &Listed| own.profile.clone().unwrap_or_default();
            let saved = home.sessions.iter().filter(|own| {
                self.opens(own)
                    && has(&[
                        &projects::found_by(own),
                        &folder(&own.folder),
                        &profile(own),
                    ])
            });
            let most = if words.is_empty() { RECENT } else { FOUND };
            all.extend(saved.take(most).cloned().map(Found::Saved));
        }
        all.truncate(FOUND);
        match self.said_in() {
            Some(Known::Is(own)) => {
                let here = |id: &str| self.open_sessions().iter().any(|own| own.id == id);
                let own = own.sessions.iter();
                let own = own.filter(|(own, _)| self.opens(own) || here(&own.id));
                all.extend(own.cloned().map(|(own, around)| Found::Said(own, around)));
            }
            Some(_) => {}
            None => all.extend(self.searchable().map(|own| Found::Search(own.into()))),
        }
        all
    }

    fn is_front(&self, id: &str) -> bool {
        let talk = self.talk.as_ref();
        talk.is_some_and(|talk| talk.session.thread_id == id)
    }

    /// The place of the mark among them.
    pub fn palette_marked(&self) -> usize {
        self.palette_at.min(self.found().len().saturating_sub(1))
    }

    pub fn palette_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.palette.is_composing() {
            return false;
        }
        if crate::keys::ALL[crate::keys::PALETTE].matches(ev, tx) {
            if !tx.key_repeat() {
                self.close_palette(tx);
            }
            return true;
        }
        let count = self.found().len();
        let at = self.palette_marked();
        self.palette_at = match ev.key {
            Key::Up => at.checked_sub(1).unwrap_or(count.saturating_sub(1)),
            Key::Down if at + 1 < count => at + 1,
            Key::Down => 0,
            Key::PageUp => at.saturating_sub(8),
            Key::PageDown => (at + 8).min(count.saturating_sub(1)),
            _ => return false,
        };
        tx.scroll_into_view(found_key(self.palette_at));
        tx.instant();
        true
    }

    /// Goes to what was found at this place, or does it.
    pub fn take_found(&mut self, at: usize, tx: &mut Tx) {
        let Some(own) = self.found().into_iter().nth(at) else {
            return;
        };
        if let Found::Search(words) = &own {
            return self.find_sessions(words, tx);
        }
        self.close_palette(tx);
        self.uncover(tx);
        match own {
            Found::Session(own) => self.bring(&own.id, tx),
            Found::Message(own) => self.jump(own.row, &own.words, tx),
            Found::Deed(own) => (own.does)(self, tx),
            Found::Said(own, _) if self.is_front(&own.id) => {}
            Found::Saved(own) | Found::Said(own, _) => self.resume(own, tx),
            Found::Search(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "offers_tests.rs"]
mod tests;
