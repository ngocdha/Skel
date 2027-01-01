//! Which model a new session has, and how hard it thinks: any model of any provider there is, found by
//! its name. The layout follows T3 Code's picker, with what the person starred first and a way to a
//! provider that is not ready. A session keeps its model. Another one takes another session.

use skel_events::window::Model;

use super::*;

/// The most models of one provider that are listed before anything is written.
const FIRST: usize = 6;
/// The most that are listed at all.
const MOST: usize = 80;

/// Where a model is written.
pub const MODELS: &str = "models-input";

/// One thing the picker lists.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Model {
        profile: String,
        model: Model,
    },
    /// A provider that needs something first, and what.
    Setup {
        profile: String,
        why: &'static str,
    },
    /// A model by the name that the person wrote, which nobody listed.
    Named {
        profile: String,
        id: String,
    },
}

/// A part of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub name: String,
    pub picks: Vec<Pick>,
    /// How many more there are.
    pub more: usize,
}

impl App {
    /// Asks which models `profile` has, unless that is known.
    pub(super) fn ask_models(&mut self, profile: &str) {
        if self.models.contains_key(profile) {
            return;
        }
        let up = Up::Models {
            profile: profile.into(),
        };
        let asked = match self.question(up) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        };
        self.models.insert(profile.into(), asked);
    }

    /// The model that a new session gets, as far as it is known.
    pub fn chosen_model(&self) -> Option<Model> {
        let profile = self.chosen()?;
        let id = self.form.model.as_ref().or(profile.model.as_ref())?;
        let known = match self.models.get(&profile.name) {
            Some(Known::Is(all)) => all.iter().find(|own| own.id == *id).cloned(),
            _ => None,
        };
        Some(known.unwrap_or_else(|| Model {
            id: id.clone(),
            name: id.clone(),
            ..Model::default()
        }))
    }

    /// The effort that it begins with: the one the person chose, if that model takes it.
    pub fn chosen_effort(&self) -> Option<String> {
        let model = self.chosen_model()?;
        let own = self.form.effort.clone();
        let own = own.filter(|own| model.efforts.iter().any(|(has, _)| has == own));
        own.or(model.effort)
    }

    /// What the person picked for the chosen profile the last time.
    pub(super) fn recall_pick(&mut self) {
        let own = self.form.profile.as_ref();
        let own = own.and_then(|own| self.prefs.picks.get(own)).cloned();
        let own = own.unwrap_or_default();
        (self.form.model, self.form.effort) = (own.model, own.effort);
    }

    fn keep_pick(&mut self) {
        let Some(profile) = self.form.profile.clone() else {
            return;
        };
        let own = crate::prefs::Picked {
            model: self.form.model.clone(),
            effort: self.form.effort.clone(),
        };
        self.prefs.picks.insert(profile, own);
        self.save_prefs();
    }

    pub fn choose_effort(&mut self, effort: &str, tx: &mut Tx) {
        self.form.effort = Some(effort.into());
        self.keep_pick();
        tx.instant();
    }

    // ---- the picker ------------------------------------------------------------------------

    pub fn open_models(&mut self, tx: &mut Tx) {
        self.palette = TextEdit::new("");
        self.palette.focused = true;
        self.palette_at = 0;
        self.edit.focused = false;
        self.filter.focused = false;
        self.dialog = Some(Dialog::Models);
        let fits = |own: &&Profile| own.fault.is_none();
        let all: Vec<String> = self
            .profiles()
            .iter()
            .filter(fits)
            .map(|own| own.name.clone())
            .collect();
        for name in all {
            self.ask_models(&name);
        }
        self.check_all(false);
        tx.focus_when_shown(MODELS, false);
        tx.instant();
    }

    pub fn close_models(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.palette.focused = false;
        self.arrives = true;
        tx.instant();
    }

    /// Picks a model: for the new session of the form, or for one beside the session that is open.
    pub fn pick_model(&mut self, tx: &mut Tx) {
        if self.stage != Stage::Home {
            self.fresh(tx);
        }
        self.open_models(tx);
    }

    /// What `profile` needs before it answers.
    fn unready(&self, profile: &Profile) -> Option<&'static str> {
        if profile.fault.is_some() {
            return Some("Fix its profile file");
        }
        match self.standings.get(&profile.name) {
            Some(Known::Is(own)) => match own {
                Standing::None {
                    missing: Some(_), ..
                } => Some("Add its API key"),
                Standing::None { missing: None, .. } | Standing::Ready { .. } => None,
                Standing::SignedOut { .. } => Some("Sign in"),
                Standing::NotInstalled { .. } => Some("Install Claude Code"),
                Standing::WrongAccount { .. } => Some("Sign in again"),
                Standing::CreditsOn { .. } | Standing::Unknown { .. } => Some("See what is wrong"),
            },
            // It may well be ready.
            _ => None,
        }
    }

    pub fn is_starred(&self, profile: &str, model: &str) -> bool {
        let own = |own: &(String, String)| own.0 == profile && own.1 == model;
        self.prefs.starred.iter().any(own)
    }

    pub fn star(&mut self, profile: &str, model: &str, tx: &mut Tx) {
        match self.is_starred(profile, model) {
            true => {
                let own = |own: &(String, String)| own.0 == profile && own.1 == model;
                self.prefs.starred.retain(|other| !own(other));
            }
            false => self.prefs.starred.push((profile.into(), model.into())),
        }
        self.save_prefs();
        tx.instant();
    }

    /// The models that fit what is written: what was starred, then those of each provider, the chosen
    /// one first.
    pub fn picks(&self) -> Vec<Group> {
        let words = self.palette.text.trim();
        let mut profiles: Vec<&Profile> = self.profiles().iter().collect();
        profiles.sort_by_key(|own| self.form.profile.as_ref() != Some(&own.name));
        let mut starred = vec![];
        let mut groups = vec![];
        let mut left = MOST;
        for profile in profiles {
            let name = &profile.name;
            let mut group = Group {
                name: name.clone(),
                picks: vec![],
                more: 0,
            };
            if let Some(why) = self.unready(profile) {
                if crate::words::found(words, &[name]) {
                    let profile = name.clone();
                    group.picks.push(Pick::Setup { profile, why });
                    groups.push(group);
                }
                continue;
            }
            let all = match self.models.get(name) {
                Some(Known::Is(all)) => all.clone(),
                // Its own model is known all the same.
                _ => profile
                    .model
                    .iter()
                    .map(|id| Model {
                        id: id.clone(),
                        name: id.clone(),
                        ..Model::default()
                    })
                    .collect(),
            };
            let provider = profile.provider.as_deref().unwrap_or_default();
            for model in all {
                if !crate::words::found(words, &[&model.name, &model.id, name, provider]) {
                    continue;
                }
                let star = words.is_empty() && self.is_starred(name, &model.id);
                let own = Pick::Model {
                    profile: name.clone(),
                    model,
                };
                match () {
                    () if star => starred.push(own),
                    () if words.is_empty() && group.picks.len() >= FIRST || left == 0 => {
                        group.more += 1;
                    }
                    () => {
                        left -= 1;
                        group.picks.push(own);
                    }
                }
            }
            if !group.picks.is_empty() {
                groups.push(group);
            }
        }
        if !starred.is_empty() {
            let own = Group {
                name: "Starred".into(),
                picks: starred,
                more: 0,
            };
            groups.insert(0, own);
        }
        // A provider can have what Skel never heard of.
        let one = !words.is_empty() && !words.contains(char::is_whitespace);
        let listed = groups.iter().flat_map(|own| &own.picks);
        let mut listed = listed.filter_map(|own| match own {
            Pick::Model { model, .. } => Some(&model.id),
            _ => None,
        });
        if one
            && !listed.any(|id| id == words)
            && let Some(profile) = self.chosen().filter(|own| self.unready(own).is_none())
        {
            groups.push(Group {
                name: "By model ID".into(),
                picks: vec![Pick::Named {
                    profile: profile.name.clone(),
                    id: words.into(),
                }],
                more: 0,
            });
        }
        groups
    }

    pub fn models_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.palette.is_composing() {
            return false;
        }
        let count: usize = self.picks().iter().map(|own| own.picks.len()).sum();
        let last = count.saturating_sub(1);
        let at = self.palette_at.min(last);
        self.palette_at = match ev.key {
            Key::Up => at.checked_sub(1).unwrap_or(last),
            Key::Down if at < last => at + 1,
            Key::Down => 0,
            Key::PageUp => at.saturating_sub(8),
            Key::PageDown => (at + 8).min(last),
            _ => return false,
        };
        tx.scroll_into_view(found_key(self.palette_at));
        tx.instant();
        true
    }

    /// Takes what is at this place of the whole list.
    pub fn take_pick(&mut self, at: usize, tx: &mut Tx) {
        let own = self.picks().into_iter().flat_map(|own| own.picks).nth(at);
        let (profile, id) = match own {
            Some(Pick::Model { profile, model }) => (profile, model.id),
            Some(Pick::Named { profile, id }) => (profile, id),
            Some(Pick::Setup { .. }) => {
                self.palette.focused = false;
                return self.open_settings(Tab::Providers, tx);
            }
            None => return,
        };
        self.choose(&profile);
        let own = self.chosen().and_then(|own| own.model.clone());
        self.form.model = (own.as_ref() != Some(&id)).then_some(id);
        self.keep_pick();
        self.close_models(tx);
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
