//! What the person sets for their own comfort: the font of code, the width of the session, and the keys
//! of the window.

use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::style::Width;
use rune::Key;
use rune::KeyEvent;
use rune::LiveRegion;
use rune::Tx;

use crate::app::App;
use crate::app::Dialog;
use crate::app::Tab;
use crate::keys;
use crate::prefs;

/// The most fonts that are listed.
const FONTS: usize = 200;
/// What the menu calls the font that comes with the window. No font has this name.
const OWN: &str = "";

/// The fonts of this system whose letters are all of one width.
fn installed() -> impl Iterator<Item = &'static str> {
    let all = rune::text::installed_families().iter();
    let all = all.filter(|own| own.monospace()).map(|own| own.name());
    all.filter(|own| prefs::is_font(own)).take(FONTS)
}

impl App {
    /// Has code drawn in the font that was chosen, once that is another one.
    pub fn poll_font(&mut self, tx: &mut Tx) {
        if self.font == self.prefs.font {
            return;
        }
        self.font.clone_from(&self.prefs.font);
        let (sans, mono) = rune_theme_opencode::FAMILIES;
        // A letter that it lacks comes from the window's own. So does all of it if it is gone.
        let mono = match &self.font {
            Some(own) => format!("{own}, {mono}"),
            None => mono.to_owned(),
        };
        tx.set_font_families(sans, mono);
        tx.instant();
    }

    pub fn pick_font(&mut self, tx: &mut Tx) {
        let now = self.prefs.font.clone();
        let mut menu = Menu::new("Font of code").rows_before_scroll(10.0);
        menu = menu.item(Item::new(OWN, "The window's own").radio(now.is_none()));
        for own in installed() {
            let chosen = now.as_deref() == Some(own);
            menu = menu.item(Item::new(own, own).radio(chosen));
        }
        popup::open(self, menu, "set-font", tx, |app: &mut App, id, tx| {
            if let Some(id) = id {
                app.prefs.font = Some(id.to_owned()).filter(|own| own != OWN);
                app.save_prefs();
                tx.wake_after(std::time::Duration::ZERO);
            }
            tx.instant();
        });
    }

    pub fn set_width(&mut self, width: Width, tx: &mut Tx) {
        self.prefs.width = width;
        self.save_prefs();
        tx.instant();
    }

    pub fn set_cuts(&mut self, cuts: bool, tx: &mut Tx) {
        self.prefs.cuts = cuts;
        self.save_prefs();
        tx.instant();
    }

    /// The next keys that are pressed are for the shortcut at this place.
    pub fn ask_key(&mut self, at: usize, tx: &mut Tx) {
        self.no_key = None;
        // A second press gives it up.
        self.asks_key = (self.asks_key != Some(at)).then_some(at);
        if self.asks_key.is_some() {
            tx.announce("Press the new keys".to_owned(), LiveRegion::Assertive);
        }
        tx.instant();
    }

    /// Keys while one is asked for. They do nothing else then.
    pub fn takes_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let there = self.dialog == Some(Dialog::Settings) && self.tab == Tab::Keys;
        let Some(at) = self.asks_key.filter(|_| there) else {
            return false;
        };
        if ev.key == Key::Escape {
            self.asks_key = None;
            tx.instant();
            return true;
        }
        // Tab and the arrows alone go on through the page.
        let bare = ev.mods == rune::Mods::NONE || ev.mods.shift && ev.key == Key::Tab;
        if bare && !matches!(ev.key, Key::Function(_) | Key::Text(_)) {
            return false;
        }
        let Some(chord) = keys::pressed(ev, tx) else {
            return true;
        };
        match keys::refusal(at, &chord) {
            Some(why) => {
                tx.announce(why.clone(), LiveRegion::Assertive);
                self.no_key = Some((at, why));
            }
            None => {
                let name = keys::ALL[at].name.to_owned();
                self.prefs.keys.insert(name, chord.to_string());
                self.keep_keys();
                let said = format!("{} is {}", keys::ALL[at].name, keys::ALL[at].written());
                tx.announce(said, LiveRegion::Polite);
            }
        }
        tx.instant();
        true
    }

    /// Gives one shortcut the keys that it began with, or all of them.
    pub fn reset_keys(&mut self, at: Option<usize>, tx: &mut Tx) {
        match at {
            Some(at) => drop(self.prefs.keys.remove(keys::ALL[at].name)),
            None => self.prefs.keys.clear(),
        }
        self.keep_keys();
        tx.instant();
    }

    fn keep_keys(&mut self) {
        self.asks_key = None;
        self.no_key = None;
        keys::adopt(&self.prefs.keys);
        self.save_prefs();
    }
}
