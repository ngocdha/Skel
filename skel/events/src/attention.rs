//! What a person who looks elsewhere is told, by either interface: the window's title, and an alert
//! when the session wants them.
//!
//! An alert waits a second and is let go when what it told of is over by then, or when the person
//! looks at the window. That follows the notification policy of
//! [herdr](https://github.com/herdrdev/herdr) at `fc0f99a`, and so does taking a terminal that
//! never said whether it has the focus for one that has it.

use std::time::Duration;
use std::time::Instant;

use crate::Alert;
use crate::Alerts;
use crate::one_row;

/// How long what an alert tells of must last.
const HOLDS: Duration = Duration::from_secs(1);
/// The bytes of a folder's name in a title. Ghostty takes no title of 256 or more.
const NAME: usize = 200;

/// What the session is at, as the title says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Attention {
    /// Nothing runs, and the person has seen what did.
    #[default]
    Idle,
    Working,
    /// An approval waits.
    Asked,
    /// A turn ended, and no key was pressed since.
    Done,
    Failed,
}

impl Attention {
    fn alert(self) -> Option<Alert> {
        match self {
            Self::Asked => Some(Alert::Asked),
            Self::Done => Some(Alert::Finished),
            Self::Failed => Some(Alert::Failed),
            Self::Idle | Self::Working => None,
        }
    }

    /// The window's title. Each state has a sign of its own, and none moves: a title that changes
    /// all the time flickers in a tab bar. `ascii` is for a terminal that garbles the rest.
    pub fn title(self, folder: &str, ascii: bool) -> String {
        let folder = short(one_row(folder), NAME);
        let (sign, plain, word) = match self {
            Self::Idle => ("╱", "/", "skel"),
            Self::Working => ("○", "*", "working"),
            Self::Asked => ("▲", "!", "needs you"),
            Self::Done => ("✓", "+", "done"),
            Self::Failed => ("✗", "x", "failed"),
        };
        if !ascii {
            return format!("{sign} {word} · {folder}");
        }
        let folder = folder.chars().map(|c| if c.is_ascii() { c } else { '?' });
        format!("{plain} {word} - {}", folder.collect::<String>())
    }
}

/// Decides when the person is alerted.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    alerts: Alerts,
    pub state: Attention,
    /// The approval in front. The next one after it calls the person anew.
    card: Option<u64>,
    /// Whether the terminal has the focus, once it said so.
    pub focused: Option<bool>,
    due: Option<Instant>,
}

impl Watch {
    pub fn new(alerts: Alerts) -> Self {
        Self {
            alerts,
            ..Self::default()
        }
    }

    /// The session is at `state` now. What was to be told of an earlier one is let go.
    pub fn at(&mut self, state: Attention, card: Option<u64>, now: Instant) {
        // One about an extension can wait beside a turn, and be in front or not. That is no news of
        // how the turn ended.
        let card = card.filter(|_| state == Attention::Asked);
        if (self.state, self.card) == (state, card) {
            return;
        }
        (self.state, self.card) = (state, card);
        let wanted = match state.alert() {
            Some(Alert::Asked) => self.alerts.asked,
            Some(Alert::Finished | Alert::Failed) => self.alerts.ended,
            None => false,
        };
        self.due = wanted.then(|| now + HOLDS);
    }

    /// The alert whose time has come, once.
    pub fn due(&mut self, now: Instant) -> Option<Alert> {
        self.due.take_if(|due| now >= *due)?;
        let away = self.alerts.always || self.focused == Some(false);
        self.state.alert().filter(|_| away)
    }

    /// Whether an alert may still come.
    pub fn pending(&self) -> bool {
        self.due.is_some()
    }

    /// How long until an alert may be due.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.due.map(|due| due.saturating_duration_since(now))
    }
}

/// `text` in at most `most` bytes.
pub fn short(mut text: String, most: usize) -> String {
    if text.len() > most {
        text.truncate(text.floor_char_boundary(most - '…'.len_utf8()));
        text.push('…');
    }
    text
}

impl Alert {
    /// What it says. It names no command and quotes no answer: a desktop keeps its notifications
    /// where others may read them.
    pub fn words(self) -> &'static str {
        match self {
            Self::Asked => "Skel needs your approval",
            Self::Finished => "Skel is done",
            Self::Failed => "Skel stopped with an error",
        }
    }
}
