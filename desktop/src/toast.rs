//! Short words at the lower right that go by themselves, for what else shows nothing. How they look and
//! move is OpenCode's.

use opencode_ui::palette::Pal;
use opencode_ui::toast;
use opencode_ui::toast::ComposerClearance;
use opencode_ui::toast::StatusToast;
use opencode_ui::toast::ToastHost;
use rune::El;
use rune::LiveRegion;
use rune::Tx;
use rune::el;

use crate::app::App;
use crate::app::Stage;

impl ToastHost for App {
    type CustomAction = ();

    fn toast(&self) -> &StatusToast {
        &self.toast
    }
    fn toast_mut(&mut self) -> &mut StatusToast {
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
}

impl App {
    /// Says it on the screen, and to whoever hears the window.
    pub fn mention(&mut self, words: &str, tx: &mut Tx) {
        toast::succeed(self, words, "");
        tx.announce(words.to_owned(), LiveRegion::Polite);
    }
}

impl App {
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
