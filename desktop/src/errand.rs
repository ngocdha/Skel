//! What the engine does for a profile while the person waits: a sign-in in their browser, or a key to
//! save. Each has an engine of its own, so that nothing else waits for a browser, and to give one up is
//! to let that engine go. And what the person writes of a service that needs more than a click.

use rune::TextEdit;
use rune::Tx;
use skel_events::window::Add;
use skel_events::window::Down;
use skel_events::window::NewProfile;
use skel_events::window::Secret;
use skel_events::window::Service;
use skel_events::window::Up;

use crate::app::App;
use crate::app::Known;
use crate::engine::Engine;
use crate::engine::Word;

/// The model that a new OpenRouter profile begins with. Skel knows its context.
const OPENROUTER: &str = "deepseek/deepseek-v4.1-flash";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    SignIn,
    Key,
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
        if let Some(errand) = self.errand.take() {
            errand.engine.leave();
        }
    }

    pub fn sign_in(&mut self, profile: &str) {
        let up = Up::SignIn {
            profile: profile.into(),
        };
        self.begin(What::SignIn, profile.into(), up);
    }

    /// The person wants to give `profile` a key, or another one.
    pub fn write_key(&mut self, profile: &str, tx: &mut Tx) {
        self.refused = None;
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

    pub fn hear_errand(&mut self) -> bool {
        let Some(errand) = &self.errand else {
            return false;
        };
        let Some(word) = errand.engine.next() else {
            return false;
        };
        let profile = errand.profile.clone();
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
            Word::Says(Down::Refused { why, .. }) => why,
            Word::Says(Down::Over { error, .. }) => error.unwrap_or_else(ended),
            Word::Gone(why) => why.unwrap_or_else(ended),
            Word::Says(_) => return true,
        };
        self.give_up();
        self.refused = Some((profile, why));
        true
    }
}

fn ended() -> String {
    "The engine ended without an answer".into()
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use skel_events::window::Added;
    use skel_events::window::Home;
    use skel_events::window::Profile;
    use skel_events::window::Standing;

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
            let keyed = Standing::None { missing };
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
        assert!(w.reads("Signed out") && w.reads("The key is missing"));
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
            standing: Standing::None { missing: None },
        }))
        .unwrap();
        w.waits(0.1);
        assert!(w.reads("The key is set") && !w.has("key"));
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
            app.standings
                .insert("deepseek".into(), Known::Is(Standing::None { missing }));
        });
        w.waits(0.2);
        assert!(w.has("key") && w.reads("API key for deepseek"));
        assert_eq!(w.rt.state.form.profile.as_deref(), Some("deepseek"));
    }
}
