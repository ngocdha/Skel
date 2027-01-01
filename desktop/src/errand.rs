//! What the engine does for a profile while the person waits: a sign-in in their browser, a key to save,
//! or either to be gone again. Each has an engine of its own, so that nothing else waits for a browser, and to give one up is
//! to let that engine go. And what the person writes of a service that needs more than a click.

use opencode_ui::toast;
use rune::LiveRegion;
use rune::TextEdit;
use rune::Tx;
use skel_events::one_row;
use skel_events::window::Add;
use skel_events::window::Confirms;
use skel_events::window::Down;
use skel_events::window::NewProfile;
use skel_events::window::Secret;
use skel_events::window::Service;
use skel_events::window::Standing;
use skel_events::window::Up;

use crate::app::App;
use crate::app::Dialog;
use crate::app::Known;
use crate::engine::Engine;
use crate::engine::Word;

/// The model that a new OpenRouter profile begins with. Skel knows its context.
const OPENROUTER: &str = "deepseek/deepseek-v4.1-flash";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    SignIn,
    Key,
    SignOut,
    Forget,
}

impl What {
    /// Whether a login or a key goes.
    fn lets_go(self) -> bool {
        matches!(self, Self::SignOut | Self::Forget)
    }
}

pub struct Errand {
    pub what: What,
    pub profile: String,
    engine: Engine,
}

/// What the person writes of a service.
pub struct Writes {
    pub service: Service,
    pub name: TextEdit,
    pub url: TextEdit,
    pub model: TextEdit,
    pub chat: bool,
    pub key: bool,
}

/// Where the person writes a key. It is shown as dots, cannot be copied, and is wiped once it goes.
pub fn no_key() -> TextEdit {
    TextEdit::new("").secure()
}

impl App {
    /// Whether the engine is at `what` for `profile`.
    pub fn is_at(&self, what: What, profile: &str) -> bool {
        let own = self.errand.as_ref();
        own.is_some_and(|own| own.what == what && own.profile == profile)
    }

    /// Why the last errand for `profile` came to nothing.
    pub fn refusal(&self, profile: &str) -> Option<&str> {
        let (of, why) = self.refused.as_ref()?;
        (of == profile).then_some(why.as_str())
    }

    fn begin(&mut self, what: What, profile: String, up: Up) {
        // That cannot be taken back, and the engine that is at it has to say what came of it.
        if let Some(own) = self.errand.as_ref().filter(|own| own.what.lets_go()) {
            let why = format!("Wait until \u{201c}{}\u{201d} is done", own.profile);
            self.refused = Some((profile, why));
            return;
        }
        self.give_up();
        match self.start() {
            Ok(engine) => self.send_out(what, profile, up, engine),
            Err(why) => self.refused = Some((profile, why)),
        }
    }

    fn send_out(&mut self, what: What, profile: String, up: Up, engine: Engine) {
        engine.say(up);
        self.errand = Some(Errand {
            what,
            profile,
            engine,
        });
    }

    /// Lets go of what is under way.
    pub fn give_up(&mut self) {
        self.refused = None;
        self.after_leaving = None;
        if let Some(errand) = self.errand.take() {
            errand.engine.leave();
        }
    }

    pub fn sign_in(&mut self, profile: &str) {
        let up = Up::SignIn {
            profile: profile.into(),
        };
        self.leaves = None;
        self.begin(What::SignIn, profile.into(), up);
    }

    /// Asks the person whether the login or the key of `profile` should go.
    pub fn ask_to_let_go(&mut self, profile: &str, tx: &mut Tx) {
        self.leave_key(tx);
        self.leaves = Some(profile.into());
        tx.scroll_into_view("account");
        tx.focus_when_shown("leave-cancel", tx.by_keys());
    }

    pub fn keep_account(&mut self, tx: &mut Tx) {
        if let Some(profile) = self.leaves.take() {
            tx.focus_when_shown(format!("leave-{profile}"), tx.by_keys());
        }
        tx.instant();
    }

    /// The person said yes. What they were shown goes along, since the profile can have changed.
    pub fn let_go(&mut self, tx: &mut Tx) {
        tx.instant();
        let Some(name) = self.leaves.take() else {
            return;
        };
        let profile = self.profiles().iter().find(|own| own.name == name);
        let Some(profile) = profile.cloned() else {
            return;
        };
        let (what, up) = match profile.confirms {
            Confirms::Nothing => (
                What::Forget,
                Up::Forget {
                    profile: name.clone(),
                    key: profile.key.unwrap_or_default(),
                },
            ),
            login => (
                What::SignOut,
                Up::SignOut {
                    profile: name.clone(),
                    login,
                    label: self.label(&name).map(Into::into),
                },
            ),
        };
        // The button that was pressed is gone, and this is what there is to do next.
        let next = match what {
            What::Forget => format!("key-for-{name}"),
            _ => format!("sign-in-{name}"),
        };
        self.begin(what, name, up);
        tx.focus_when_shown(next, tx.by_keys());
    }

    /// The account that `profile` is signed in to, where it has a name.
    pub fn label(&self, profile: &str) -> Option<&str> {
        match self.standings.get(profile) {
            Some(Known::Is(Standing::Ready { labels })) => labels.first().map(String::as_str),
            _ => None,
        }
    }

    /// The person wants to give `profile` a key, or another one.
    pub fn write_key(&mut self, profile: &str, tx: &mut Tx) {
        self.refused = None;
        self.leaves = None;
        self.key = no_key();
        self.key.focused = true;
        self.key_for = Some(profile.into());
        tx.scroll_into_view("account");
        tx.instant();
    }

    pub fn leave_key(&mut self, tx: &mut Tx) {
        self.key = no_key();
        self.key_for = None;
        self.refused = None;
        tx.instant();
    }

    /// Sends the key that was written to be saved, and keeps none of it.
    pub fn save_key(&mut self, profile: &str, tx: &mut Tx) {
        let key = std::mem::replace(&mut self.key, no_key());
        let key = key.text.trim();
        if !key.is_empty() {
            let up = Up::Key {
                profile: profile.into(),
                key: Secret(key.to_owned()),
            };
            self.begin(What::Key, profile.into(), up);
        }
        tx.instant();
    }

    /// The person picked something to add. What is known is added at once, and of the rest they write
    /// what it needs.
    pub fn pick(&mut self, wanted: Add, tx: &mut Tx) {
        self.writes = None;
        self.not_added = None;
        let Add::Service(own) = &wanted else {
            return self.add(wanted, tx);
        };
        let model = match own.service {
            Service::Openrouter => OPENROUTER,
            Service::Other => "",
            _ => return self.add(wanted, tx),
        };
        let mut writes = Writes {
            service: own.service,
            name: TextEdit::new(""),
            url: TextEdit::new(""),
            model: TextEdit::new(model),
            chat: true,
            key: false,
        };
        // The keys go to the first thing to write.
        let first = match own.service {
            Service::Other => &mut writes.name,
            _ => &mut writes.model,
        };
        first.focused = true;
        self.writes = Some(writes);
        // It opens under its service, which can be the last thing on the screen.
        tx.scroll_into_view("adding");
        tx.instant();
    }

    /// Adds the service with what was written of it.
    pub fn add_written(&mut self, tx: &mut Tx) {
        let Some(writes) = &self.writes else {
            return;
        };
        let said = |own: &TextEdit| {
            let own = own.text.trim();
            (!own.is_empty()).then(|| own.to_owned())
        };
        let wanted = NewProfile {
            service: writes.service,
            name: said(&writes.name),
            url: said(&writes.url),
            model: said(&writes.model),
            chat: writes.chat,
            key: writes.key,
        };
        self.add(Add::Service(wanted), tx);
    }

    pub fn leave_writes(&mut self, tx: &mut Tx) {
        self.writes = None;
        self.not_added = None;
        tx.instant();
    }

    pub fn hear_errand(&mut self, tx: &mut Tx) -> bool {
        let Some(errand) = &self.errand else {
            return false;
        };
        let Some(word) = errand.engine.next() else {
            return false;
        };
        let (what, profile) = (errand.what, errand.profile.clone());
        let why = match word {
            Word::Says(Down::Standing { profile, standing }) => {
                self.give_up();
                // It can be another account than the one that was confirmed.
                if self.form.profile.as_ref() == Some(&profile) {
                    self.form.confirmed = None;
                }
                self.key_for.take_if(|own| *own == profile);
                self.standings.insert(profile, Known::Is(standing));
                return true;
            }
            Word::Says(Down::Left { profile, note }) => {
                self.give_up();
                let did = match what {
                    What::Forget => "Key removed",
                    _ => "Signed out",
                };
                match note {
                    // On the page it stays beside the account. Elsewhere nobody would see it there.
                    Some(note) if self.dialog != Some(Dialog::Settings) => {
                        let note = one_row(&note);
                        toast::fail(self, did, note.clone());
                        tx.announce(format!("{did}. {note}"), LiveRegion::Assertive);
                    }
                    note => {
                        self.mention(did, tx);
                        self.after_leaving = note.map(|note| (profile, note));
                    }
                }
                self.look_again();
                return true;
            }
            Word::Says(Down::Refused { why, .. }) => why,
            Word::Says(Down::Over { error, .. }) => error.unwrap_or_else(ended),
            Word::Gone(why) => why.unwrap_or_else(ended),
            Word::Says(_) => return true,
        };
        self.give_up();
        self.refused = Some((profile, why));
        if what.lets_go() {
            // Some of it can be done all the same.
            self.look_again();
        }
        true
    }

    /// Asks anew how every account stands. Several profiles can have shared what is gone, and whoever
    /// signs in next has to confirm their own.
    fn look_again(&mut self) {
        self.form.confirmed = None;
        self.standings.clear();
        self.check_all(/*again*/ true);
    }
}

fn ended() -> String {
    "The engine stopped without an answer".into()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use skel_events::window::Added;
    use skel_events::window::Home;
    use skel_events::window::Profile;

    use super::*;
    use crate::app::Tab;
    use crate::app::tests::Window;
    use crate::app::tests::form;

    fn profile(name: &str, key: Option<&str>) -> Profile {
        Profile {
            name: name.into(),
            key: key.map(Into::into),
            ..Profile::default()
        }
    }

    /// The Providers page, with one of each kind.
    fn page() -> Window {
        let mut w = Window::over(form());
        w.rt.update(|app, tx| {
            app.known = Known::Is(Home {
                profiles: vec![profile("claude", None), profile("keyed", Some("KEY"))],
                offers: vec![Service::Deepseek, Service::Openrouter, Service::Other],
                ..Home::default()
            });
            let login = "l".to_owned();
            let signed_out = Standing::SignedOut { login };
            app.standings.insert("claude".into(), Known::Is(signed_out));
            let missing = Some("KEY".to_owned());
            let keyed = Standing::None {
                missing,
                saved: false,
            };
            app.standings.insert("keyed".into(), Known::Is(keyed));
            app.servers = Some(Known::Is(vec![]));
            app.open_settings(Tab::Providers, tx);
        });
        w.waits(0.3);
        w
    }

    /// Sends out an errand to an engine that is only a pair of channels.
    fn errand(w: &mut Window, what: What, profile: &'static str) -> mpsc::Sender<Word> {
        let (engine, _, says) = Engine::pretend();
        w.rt.update(move |app, _| {
            app.give_up();
            let up = Up::Check {
                profile: profile.into(),
            };
            app.send_out(what, profile.into(), up, engine);
        });
        w.waits(0.1);
        says
    }

    #[test]
    fn each_provider_says_how_it_stands_and_has_one_button() {
        let mut w = page();
        let found = w.rt.a11y_audit();
        assert!(found.is_empty(), "{found:#?}");
        assert!(w.reads("Signed out") && w.reads("API key missing"));
        assert!(w.has("sign-in-claude") && w.has("key-for-keyed"));
        assert!(!w.has("key") && w.has("add-deepseek"));
        // A sign-in that is given up or fails leaves the button there, and says why.
        let says = errand(&mut w, What::SignIn, "claude");
        assert!(w.has("signing-in") && !w.has("sign-in-claude"));
        let why = "no".to_owned();
        let profile = "claude".to_owned();
        let refused = Down::Refused { profile, why };
        says.send(Word::Says(refused)).unwrap();
        w.waits(0.1);
        assert!(w.has("sign-in-claude") && w.has("refused"));
        let says = errand(&mut w, What::SignIn, "claude");
        w.click("sign-in-cancel");
        assert!(w.rt.state.errand.is_none(), "it was not given up");
        assert!(!w.has("refused"));
        assert!(w.has("sign-in-claude"));
        // What comes after that is heard by nobody.
        let _ = says.send(Word::Gone(None));
        let says = errand(&mut w, What::SignIn, "claude");
        let labels = vec!["me".to_owned()];
        says.send(Word::Says(Down::Standing {
            profile: "claude".into(),
            standing: Standing::Ready { labels },
        }))
        .unwrap();
        w.waits(0.1);
        assert!(w.reads("Signed in as me") && !w.has("sign-in-claude"));
    }

    #[test]
    fn a_key_is_written_for_one_profile_and_none_of_it_stays() {
        let mut w = page();
        w.click("key-for-keyed");
        w.waits(0.2);
        assert!(w.has("key") && w.rt.state.key.focused);
        w.types("sk-secret");
        assert!(!w.reads("sk-secret"), "the window shows the key");
        // There is no engine here, which it says. The key is gone all the same.
        w.click("key-save");
        assert_eq!(w.rt.state.key.text, "");
        assert!(w.rt.state.refusal("keyed").is_some());
        let says = errand(&mut w, What::Key, "keyed");
        says.send(Word::Says(Down::Standing {
            profile: "keyed".into(),
            standing: Standing::None {
                missing: None,
                saved: true,
            },
        }))
        .unwrap();
        w.waits(0.1);
        assert!(w.reads("API key set") && !w.has("key"));
        // One that was begun and left is gone too.
        w.click("key-for-keyed");
        w.types("half");
        w.click("key-cancel");
        assert!(w.rt.state.key.text.is_empty() && w.rt.state.key_for.is_none());
        w.click("key-for-keyed");
        w.types("half");
        w.key(rune::Key::Escape);
        w.waits(0.3);
        assert!(w.rt.state.dialog.is_none() && w.rt.state.key.text.is_empty());
    }

    #[test]
    fn a_service_that_was_added_is_asked_for_its_key() {
        let mut w = page();
        // One of which more has to be said opens its form.
        w.click("add-other");
        w.waits(0.2);
        assert!(w.has("add-name") && w.has("add-url") && w.has("add-model"));
        w.click("add-cancel");
        assert!(!w.has("add-name"));
        w.rt.update(|app, _| {
            app.hear_added(Added::Profile {
                name: "deepseek".into(),
                notes: vec![],
            });
            app.known = Known::Is(Home {
                profiles: vec![profile("deepseek", Some("DEEPSEEK_API_KEY"))],
                ..Home::default()
            });
            let missing = Some("DEEPSEEK_API_KEY".to_owned());
            let own = Standing::None {
                missing,
                saved: false,
            };
            app.standings.insert("deepseek".into(), Known::Is(own));
        });
        w.waits(0.2);
        assert!(w.has("key") && w.reads("API key for deepseek"));
        assert_eq!(w.rt.state.form.profile.as_deref(), Some("deepseek"));
    }
    #[test]
    fn a_login_and_a_key_go_only_after_a_yes() {
        let mut w = page();
        // There is nothing to let go of yet.
        assert!(!w.has("leave-claude") && !w.has("leave-keyed"));
        w.rt.update(|app, _| {
            app.known = Known::Is(Home {
                profiles: vec![
                    Profile {
                        confirms: Confirms::TeamCredits,
                        ..profile("claude", None)
                    },
                    Profile {
                        confirms: Confirms::TeamCredits,
                        ..profile("work", None)
                    },
                    profile("keyed", Some("KEY")),
                    profile("other", Some("KEY")),
                    profile("mine", Some("MINE")),
                    profile("google", None),
                ],
                ..Home::default()
            });
            let keyed = |saved| Standing::None {
                missing: None,
                saved,
            };
            for (name, own) in [
                ("claude", Standing::Ready { labels: vec![] }),
                ("work", Standing::Ready { labels: vec![] }),
                ("keyed", keyed(true)),
                ("other", keyed(true)),
                ("mine", keyed(false)),
                ("google", Standing::Ready { labels: vec![] }),
            ] {
                app.standings.insert(name.into(), Known::Is(own));
            }
        });
        w.waits(0.2);
        // The login of a plan that needs no confirming is its own program's.
        assert!(!w.has("leave-google") && w.has("leave-claude"));
        // A key of the person's own environment is not Skel's to remove.
        assert!(!w.has("leave-mine") && w.reads("API key set in your environment"));
        w.click("leave-keyed");
        w.waits(0.2);
        assert!(
            w.reads("Remove the API key?")
                && w.reads("The profile \u{201c}other\u{201d} uses it too.")
        );
        assert!(w.rt.state.errand.is_none() && !w.has("leave-keyed"));
        let found = w.rt.a11y_audit();
        assert!(found.is_empty(), "{found:#?}");
        w.click("leave-cancel");
        assert!(w.has("leave-keyed") && w.rt.state.errand.is_none());
        // To write another key takes the question back, and the other way round.
        w.click("leave-keyed");
        w.click("key-for-other");
        assert!(!w.has("leave-yes") && w.has("key"));
        w.click("leave-claude");
        w.waits(0.2);
        assert!(!w.has("key") && w.reads("Sign out of Claude?"));
        assert!(
            w.reads("in your terminal too")
                && w.reads("The profile \u{201c}work\u{201d} uses it too.")
        );
        // There is no engine here, which it says.
        w.click("leave-yes");
        assert!(w.rt.state.refusal("claude").is_some() && w.has("leave-claude"));
        w.rt.update(|app, _| app.form.confirmed = Some(("claude".into(), None)));
        let says = errand(&mut w, What::SignOut, "claude");
        assert!(w.reads("Signing out") && !w.has("leave-claude"));
        // Nothing else is begun until it is known what came of it.
        w.click("leave-keyed");
        w.click("leave-yes");
        assert!(w.rt.state.refusal("keyed").unwrap().contains("Wait until"));
        assert!(w.rt.state.is_at(What::SignOut, "claude"));
        let note = Some("Disconnect it there.".to_owned());
        let profile = "claude".to_owned();
        says.send(Word::Says(Down::Left { profile, note })).unwrap();
        w.waits(0.1);
        assert!(w.reads("Disconnect it there.") && w.rt.state.form.confirmed.is_none());
        // All are asked about anew, since the login was not of one alone.
        let own = &w.rt.state.standings;
        assert!(own.values().all(|own| !matches!(own, Known::Is(_))));
        // The same where it failed, since a part of it can be done.
        let ready = || Known::Is(Standing::Ready { labels: vec![] });
        w.rt.update(move |app, _| {
            app.standings.insert("claude".into(), ready());
        });
        let says = errand(&mut w, What::SignOut, "claude");
        says.send(Word::Gone(None)).unwrap();
        w.waits(0.1);
        assert!(w.rt.state.refusal("claude").is_some());
        assert!(!matches!(
            w.rt.state.standings.get("claude"),
            Some(Known::Is(_))
        ));
    }
}
