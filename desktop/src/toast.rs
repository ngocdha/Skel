//! Short words at the lower right that go by themselves, for what else shows nothing. How they look and
//! move is OpenCode's.

use opencode_ui::palette::Pal;
use opencode_ui::toast;
use opencode_ui::toast::ActionMeta;
use opencode_ui::toast::ComposerClearance;
use opencode_ui::toast::Entry;
use opencode_ui::toast::StatusToast;
use opencode_ui::toast::ToastAction;
use opencode_ui::toast::ToastHost;
use rune::El;
use rune::LiveRegion;
use rune::Tx;
use rune::el;
use skel_events::window::Tidy;

use crate::app::App;
use crate::app::Stage;

/// What the button of a toast takes back: the archiving of this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unarchive(pub String);

/// How long one stays whose button takes something back, in seconds.
const TO_UNDO: f64 = 10.0;

impl ToastHost for App {
    type CustomAction = Unarchive;

    fn toast(&self) -> &StatusToast<Unarchive> {
        &self.toast
    }
    fn toast_mut(&mut self) -> &mut StatusToast<Unarchive> {
        &mut self.toast
    }
    fn clock(&self) -> f64 {
        self.clock
    }
    fn viewport_width(&self) -> f32 {
        self.width.get()
    }
    fn composer_clearance(&self) -> ComposerClearance {
        match self.stage {
            Stage::Live => ComposerClearance::Session,
            _ => ComposerClearance::None,
        }
    }
    fn custom_action_meta(&self, action: &Unarchive) -> ActionMeta {
        ActionMeta {
            key: "toast-undo",
            label: "Undo".into(),
            dedup: action.0.clone(),
        }
    }
    fn on_custom_action(&mut self, id: u64, action: Unarchive, tx: &mut Tx) {
        toast::dismiss_id(self, id);
        self.tidy(&action.0, Tidy::Restore, tx);
    }
}

impl App {
    /// Says it on the screen, and to whoever hears the window.
    pub fn mention(&mut self, words: &str, tx: &mut Tx) {
        toast::succeed(self, words, "");
        tx.announce(words.to_owned(), LiveRegion::Polite);
    }
}

impl App {
    /// Says that the session `id` was archived, with a button that brings it back.
    pub fn mention_archived(&mut self, id: &str, tx: &mut Tx) {
        let where_to = "It is in Settings \u{2192} Archived.".to_owned();
        let mut own = Entry::new("Archived", Some(where_to), false);
        own.action = Some(ToastAction::Custom(Unarchive(id.into())));
        // One takes the place of the last, so that there is one such button.
        let last = self.tidies.undo.take();
        let last = last.filter(|last| toast::update_id(self, *last, own.clone(), Some(TO_UNDO)));
        let now = last.unwrap_or_else(|| toast::show(self, own, Some(TO_UNDO)));
        self.tidies.undo = Some(now);
        tx.announce("Archived. Undo is available", LiveRegion::Polite);
    }

    /// The same for what did not work.
    pub fn mention_trouble(&mut self, words: &str, tx: &mut Tx) {
        toast::fail(self, words, "");
        tx.announce(words.to_owned(), LiveRegion::Assertive);
    }
}

/// How far from the bottom OpenCode puts them in a window that is not narrow.
const LOW: f32 = 48.0;
const NARROW: f32 = 600.0;

/// None while a question waits or a menu is open: nothing may lie over those.
pub fn view(app: &App, p: &Pal) -> Option<El> {
    let asked = app.talk.as_ref().is_some_and(|own| own.front().is_some());
    let asked = asked || app.popup.is_open();
    let own = (!asked).then(|| toast::view(app, p)).flatten()?;
    // They keep clear of the message box by themselves in a narrow window alone.
    let top = rune::memo::layout_with("composer", |own| own[1]);
    let lift = match top {
        Some(top) if app.stage == Stage::Live && app.width.get() > NARROW => {
            (app.height.get() - top + 8.0 - LOW).max(0.0)
        }
        _ => 0.0,
    };
    let around = el().pin(Some(0.0), Some(0.0), Some(0.0), Some(lift));
    Some(around.key("toasts").paint_order(4).child(own))
}
