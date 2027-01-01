//! What the person does with the saved sessions in the list: another name, a pin, out of the list and
//! back, or gone for good. The engine does it, and the list is read anew then. How it is drawn is in
//! `view/tidy.rs`.

use std::collections::BTreeSet;

use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::toast;
use rune::PopupAnchor;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::window::Tidy;
use skel_events::window::Trees;

use super::*;

/// Where a session's name is written.
const NAME: &str = "rename-field/input";

pub struct Tidies {
    /// What the engine was asked to do and has not answered yet, the first one first.
    asked: Vec<(String, Tidy)>,
    /// The archived sessions and whether there are older ones, once somebody wants to see them.
    pub archived: Option<Known<(Vec<Listed>, bool)>>,
    pub name: TextEdit,
    /// What says that one was archived, with the button that brings it back.
    pub undo: Option<u64>,
    /// The worktrees that Skel made, once the person wants to remove those that nobody needs.
    pub trees: Option<Known<Trees>>,
    /// The engine is removing some.
    pub clears: bool,
    /// The profiles whose context has a size now, or whose person does not want to be asked.
    sized: BTreeSet<String>,
}

impl Default for Tidies {
    fn default() -> Self {
        Self {
            asked: vec![],
            archived: None,
            name: TextEdit::new(""),
            undo: None,
            trees: None,
            clears: false,
            sized: BTreeSet::new(),
        }
    }
}

/// Where a session stands that something is to be done with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Has {
    Nobody,
    /// It is open in this window.
    Here,
    /// Another process has it.
    Other,
}

impl App {
    /// The saved session `id`, once the engine has listed it.
    pub fn listed(&self, id: &str) -> Option<&Listed> {
        let Known::Is(home) = &self.known else {
            return None;
        };
        home.sessions.iter().find(|own| own.id == id)
    }

    /// Who has this session now. One that is open can only get another name or a pin.
    pub fn has_it(&self, saved: &Listed) -> Has {
        let here = self.open_sessions().iter().any(|own| own.id == saved.id);
        match here {
            true => Has::Here,
            false if saved.busy => Has::Other,
            false => Has::Nobody,
        }
    }

    /// What can be done with the session `id`, at its row in the list or where the pointer is.
    pub fn session_menu(&mut self, id: &str, at: impl Into<PopupAnchor>, tx: &mut Tx) {
        let Some(saved) = self.listed(id).cloned() else {
            return self.mention("This session isn't in the list of saved ones", tx);
        };
        let has = self.has_it(&saved);
        let mut menu = Menu::new(short(asked(&saved), 60));
        menu = match has {
            Has::Nobody => menu,
            Has::Here => menu.group("Close it first to archive or delete it"),
            Has::Other => menu.group("Open elsewhere: close it there first"),
        };
        let pin = if saved.pinned { "Unpin" } else { "Pin" };
        let free = has == Has::Nobody;
        let menu = menu
            .item(Item::new("rename", "Rename"))
            .item(Item::new("pin", pin))
            .separator()
            .item(Item::new("archive", "Archive").enabled(free))
            .item(Item::new("delete", "Delete").enabled(free).danger(free));
        popup::open(self, menu, at, tx, move |app: &mut App, what, tx| {
            match what {
                Some("rename") => app.ask_name(&saved.id, tx),
                Some("pin") => app.tidy(&saved.id, Tidy::Pin(!saved.pinned), tx),
                Some("archive") => app.tidy(&saved.id, Tidy::Archive, tx),
                Some("delete") => app.ask_delete(saved, false, tx),
                _ => {}
            }
            tx.instant();
        });
    }

    /// Has the engine do it. The list says what came of it.
    pub fn tidy(&mut self, id: &str, what: Tidy, tx: &mut Tx) {
        let up = Up::Tidy {
            id: id.into(),
            what: what.clone(),
        };
        match self.question(up) {
            Ok(()) => self.tidies.asked.push((id.into(), what)),
            Err(why) => self.not_tidied(&what, &why, tx),
        }
        tx.instant();
    }

    fn not_tidied(&mut self, what: &Tidy, why: &str, tx: &mut Tx) {
        let did = match what {
            Tidy::Rename(_) => "Couldn't rename it",
            Tidy::Pin(true) => "Couldn't pin it",
            Tidy::Pin(false) => "Couldn't unpin it",
            Tidy::Archive => "Couldn't archive it",
            Tidy::Restore => "Couldn't unarchive it",
            Tidy::Delete => "Couldn't delete it",
        };
        let why = one_row(why);
        toast::fail(self, did, why.clone());
        tx.announce(format!("{did}. {why}"), LiveRegion::Assertive);
    }

    pub(super) fn hear_tidied(&mut self, id: &str, why: Option<String>, tx: &mut Tx) {
        let at = self.tidies.asked.iter().position(|(own, _)| own == id);
        let Some((_, what)) = at.map(|at| self.tidies.asked.remove(at)) else {
            return;
        };
        if let Some(why) = why {
            self.not_tidied(&what, &why, tx);
        } else {
            match &what {
                Tidy::Rename(name) => self.renamed(id, name),
                Tidy::Archive => self.mention_archived(id, tx),
                Tidy::Restore => self.mention("Unarchived", tx),
                Tidy::Delete => {
                    // What was written there and not sent goes with it.
                    self.drafts.keep(id, "", false);
                    self.mention("Deleted", tx);
                }
                Tidy::Pin(_) => {}
            }
        }
        self.look();
        if self.tidies.archived.is_some() {
            self.look_archived();
        }
    }

    /// The engine is gone and answers none of it any more.
    pub(super) fn tidies_failed(&mut self, why: &str) {
        self.tidies.asked.clear();
        if let Some(own @ Known::Asked) = &mut self.tidies.archived {
            *own = Known::Failed(why.into());
        }
        let waits = matches!(self.tidies.trees, Some(Known::Asked));
        if waits || std::mem::take(&mut self.tidies.clears) {
            self.tidies.trees = Some(Known::Failed(why.into()));
        }
    }

    /// An open session goes by its new name at once.
    fn renamed(&mut self, id: &str, name: &str) {
        let first = self.listed(id).map(|own| one_row(own.asked.trim()));
        let name = Some(one_row(name.trim())).filter(|own| !own.is_empty());
        let name = name.or(first.filter(|own| !own.is_empty()));
        let front = self.talk.as_ref().map(|talk| &talk.session.thread_id);
        if front.is_some_and(|own| own == id) {
            self.name = name;
        } else {
            self.name_aside(id, name);
        }
    }

    // ---- a name ----------------------------------------------------------------------------

    /// Asks for another name of the session `id`.
    pub fn ask_name(&mut self, id: &str, tx: &mut Tx) {
        let Some(saved) = self.listed(id) else {
            return self.mention("This session isn't in the list of saved ones", tx);
        };
        let name = asked(saved).to_owned();
        self.ask_words(&name, Dialog::Rename(id.into()), NAME, tx);
    }

    /// Opens a dialog in which the person writes something short, in the place of `now`.
    fn ask_words(&mut self, now: &str, dialog: Dialog, field: &'static str, tx: &mut Tx) {
        self.tidies.name = TextEdit::new(now);
        // What is written takes its place.
        let whole = self.tidies.name.text.len();
        self.tidies.name.set_selection(0, whole);
        self.tidies.name.focused = true;
        self.edit.focused = false;
        self.filter.focused = false;
        self.dialog = Some(dialog);
        tx.focus_when_shown(field, false);
        tx.instant();
    }

    // ---- worktrees that nobody needs -------------------------------------------------------

    /// Looks which of the worktrees can go. Nothing is removed by that.
    pub fn look_trees(&mut self, tx: &mut Tx) {
        self.tidies.trees = Some(match self.question(Up::Trees) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        });
        tx.scroll_into_view("trees");
        tx.focus_when_shown("trees-cancel", tx.by_keys());
        tx.instant();
    }

    /// What is being removed goes on, and is told at its end.
    pub fn leave_trees(&mut self, tx: &mut Tx) {
        if !self.tidies.clears {
            self.tidies.trees = None;
        }
        tx.instant();
    }

    /// The person said yes to those that they were shown.
    pub fn clear_trees(&mut self, tx: &mut Tx) {
        tx.instant();
        let Some(Known::Is(own)) = &self.tidies.trees else {
            return;
        };
        let trees = own.spare.iter();
        let trees: Vec<_> = trees
            .map(|own| (own.folder.clone(), own.commit.clone()))
            .collect();
        if trees.is_empty() || self.tidies.clears {
            return;
        }
        match self.question(Up::Clear { trees }) {
            Ok(()) => self.tidies.clears = true,
            Err(why) => self.tidies.trees = Some(Known::Failed(why)),
        }
    }

    pub(super) fn hear_cleared(
        &mut self,
        gone: usize,
        freed: u64,
        stayed: &[(String, String)],
        tx: &mut Tx,
    ) {
        self.tidies.clears = false;
        self.tidies.trees = None;
        let did = match gone {
            1 => format!("Removed 1 worktree, {}", words::bytes(freed)),
            _ => format!("Removed {gone} worktrees, {}", words::bytes(freed)),
        };
        let Some((folder, why)) = stayed.first() else {
            return self.mention(&did, tx);
        };
        let name = words::name(Path::new(folder));
        let why = match stayed.len() {
            1 => format!("Couldn't remove {name}: {}", one_row(why)),
            count => format!("Couldn't remove {count}, such as {name}: {}", one_row(why)),
        };
        toast::fail(self, did.clone(), why.clone());
        tx.announce(format!("{did}. {why}"), LiveRegion::Assertive);
    }

    // ---- the size of the context -----------------------------------------------------------

    /// The size that the session in front guesses its context to have, until the person set it or
    /// closed the offer. And whether it can be set: only for the model that the profile is for.
    pub fn guessed(&self) -> Option<(u64, bool)> {
        let session = &self.talk.as_ref()?.session;
        let window = session.window.filter(|_| session.assumed)?;
        let mut all = self.profiles().iter();
        let own = all.find(|own| own.name == session.profile);
        let fits = own.is_some_and(|own| own.model.as_ref() == Some(&session.model));
        (!self.tidies.sized.contains(&session.profile)).then_some((window, fits))
    }

    pub fn ask_size(&mut self, tx: &mut Tx) {
        if let Some(talk) = &self.talk {
            let dialog = Dialog::Size(talk.session.profile.clone());
            self.ask_words("", dialog, "size-field/input", tx);
        }
    }

    pub fn leave_size(&mut self, tx: &mut Tx) {
        if let Some(talk) = &self.talk {
            self.tidies.sized.insert(talk.session.profile.clone());
        }
        tx.instant();
    }

    pub fn save_size(&mut self, tx: &mut Tx) {
        let Some(Dialog::Size(profile)) = self.dialog.clone() else {
            return;
        };
        let Some(tokens) = words::many(&self.tidies.name.text) else {
            return;
        };
        let model = self.talk.as_ref().map(|own| own.session.model.clone());
        self.leave_question(tx);
        let up = Up::Size {
            profile: profile.clone(),
            model: model.unwrap_or_default(),
            tokens,
        };
        if let Err(why) = self.question(up) {
            self.hear_sized(profile, Some(why), tx);
        }
    }

    pub(super) fn hear_sized(&mut self, profile: String, why: Option<String>, tx: &mut Tx) {
        match why {
            Some(why) => {
                let did = "Couldn't save the context size";
                let why = one_row(&why);
                toast::fail(self, did, why.clone());
                tx.announce(format!("{did}. {why}"), LiveRegion::Assertive);
            }
            None => {
                self.tidies.sized.insert(profile);
                self.mention("Saved. New sessions use this context size", tx);
            }
        }
    }

    /// The same for the session in front.
    pub fn ask_own_name(&mut self, tx: &mut Tx) {
        let id = self.talk.as_ref().map(|own| own.session.thread_id.clone());
        if let Some(id) = id {
            self.ask_name(&id, tx);
        }
    }

    pub fn rename(&mut self, tx: &mut Tx) {
        let Some(Dialog::Rename(id)) = self.dialog.clone() else {
            return;
        };
        let name = self.tidies.name.text.trim().to_owned();
        let same = self.listed(&id).is_some_and(|own| asked(own) == name);
        self.leave_question(tx);
        if !same {
            self.tidy(&id, Tidy::Rename(name), tx);
        }
    }

    // ---- for good --------------------------------------------------------------------------

    /// Asks before a session is deleted. `archived` says that they came from the list of those.
    pub fn ask_delete(&mut self, saved: Listed, archived: bool, tx: &mut Tx) {
        self.edit.focused = false;
        self.filter.focused = false;
        self.dialog = Some(Dialog::Delete(Box::new(saved), archived));
        // It shows what Enter presses.
        tx.focus_when_shown("delete-cancel", true);
        tx.instant();
    }

    pub fn delete(&mut self, tx: &mut Tx) {
        if let Some(Dialog::Delete(saved, _)) = self.dialog.clone() {
            self.leave_question(tx);
            self.tidy(&saved.id, Tidy::Delete, tx);
        }
    }

    /// The question is over, however it was answered. What was there before it is there again.
    pub fn leave_question(&mut self, tx: &mut Tx) {
        self.tidies.name.focused = false;
        match self.dialog.take() {
            Some(Dialog::Delete(_, true)) => self.open_settings(Tab::Archived, tx),
            _ if self.stage == Stage::Live => self.give_back_keys(tx),
            _ => self.arrives = true,
        }
        tx.instant();
    }

    /// A key on the row of a session.
    pub fn session_key(&mut self, id: &str, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.mods != rune::Mods::NONE || tx.key_repeat() {
            return false;
        }
        match ev.key {
            Key::Function(2) => self.ask_name(id, tx),
            Key::Delete => match self.listed(id).cloned() {
                Some(saved) if self.has_it(&saved) == Has::Nobody => {
                    self.ask_delete(saved, false, tx);
                }
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    // ---- the archived ones -----------------------------------------------------------------

    pub fn look_archived(&mut self) {
        match self.question(Up::Archived { most: LISTED }) {
            Ok(()) if self.tidies.archived.is_none() => {
                self.tidies.archived = Some(Known::Asked);
            }
            // Those that are shown stay until there are others.
            Ok(()) => {}
            Err(why) => self.tidies.archived = Some(Known::Failed(why)),
        }
    }

    pub(super) fn hear_archived(&mut self, sessions: Vec<Listed>, more: bool) {
        self.tidies.archived = Some(Known::Is((sessions, more)));
    }
}

#[cfg(test)]
#[path = "tidy_tests.rs"]
mod tests;
