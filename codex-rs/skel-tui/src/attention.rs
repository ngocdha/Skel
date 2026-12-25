//! What a person who looks elsewhere is told: the window's title, and an alert when the session
//! wants them.
//!
//! An alert waits a second and is let go when what it told of is over by then, or when the person
//! looks at the window. That follows the notification policy of
//! [herdr](https://github.com/herdrdev/herdr) at `fc0f99a`, and so does taking a terminal that
//! never said whether it has the focus for one that has it.

use std::time::Duration;
use std::time::Instant;

use crate::Alert;
use crate::Alerts;
use crate::Way;
use crate::printable::one_row;

/// How long what an alert tells of must last.
const HOLDS: Duration = Duration::from_secs(1);
/// The bytes Ghostty takes in a notification.
const BODY: usize = 255;
/// The bytes of a folder's name in a title. Ghostty takes no title of 256 or more.
const NAME: usize = 200;

/// What the session is at, as the title says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum Attention {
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
    pub(crate) fn title(self, folder: &str, ascii: bool) -> String {
        let folder = short(one_row(folder), NAME);
        let (sign, plain, word) = match self {
            Self::Idle => ("╱", "/", "skel"),
            Self::Working => ("●", "*", "working"),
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
pub(crate) struct Watch {
    alerts: Alerts,
    pub(crate) state: Attention,
    /// The approval in front. The next one after it calls the person anew.
    card: Option<u64>,
    /// Whether the terminal has the focus, once it said so.
    pub(crate) focused: Option<bool>,
    due: Option<Instant>,
}

impl Watch {
    pub(crate) fn new(alerts: Alerts) -> Self {
        Self {
            alerts,
            ..Self::default()
        }
    }

    /// The session is at `state` now. What was to be told of an earlier one is let go.
    pub(crate) fn at(&mut self, state: Attention, card: Option<u64>, now: Instant) {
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
    pub(crate) fn due(&mut self, now: Instant) -> Option<Alert> {
        self.due.take_if(|due| now >= *due)?;
        let away = self.alerts.always || self.focused == Some(false);
        self.state.alert().filter(|_| away)
    }

    /// Whether an alert may still come.
    pub(crate) fn pending(&self) -> bool {
        self.due.is_some()
    }

    /// How long until an alert may be due.
    pub(crate) fn wait(&self, now: Instant) -> Option<Duration> {
        self.due.map(|due| due.saturating_duration_since(now))
    }
}

/// `text` in at most `most` bytes.
fn short(mut text: String, most: usize) -> String {
    if text.len() > most {
        text.truncate(text.floor_char_boundary(most - '…'.len_utf8()));
        text.push('…');
    }
    text
}

/// What the terminal is sent for `alert`. It names no command and quotes no answer: a desktop
/// keeps its notifications where others may read them. In tmux a notification is wrapped, and
/// reaches the terminal where tmux has `allow-passthrough` on.
pub(crate) fn sequence(alert: Alert, folder: &str, way: Way, tmux: bool) -> String {
    let what = match alert {
        Alert::Asked => "Skel needs your approval",
        Alert::Finished => "Skel is done",
        Alert::Failed => "Skel stopped on an error",
    };
    // A semicolon would end a field of OSC 777.
    let body = format!("{what} in {}", one_row(folder).replace(';', ","));
    let body = short(body, BODY);
    let sequence = match way {
        Way::Osc9 => format!("\x1b]9;{body}\x07"),
        Way::Osc777 => format!("\x1b]777;notify;Skel;{body}\x07"),
        Way::Bell => return "\x07".into(),
    };
    if tmux {
        format!("\x1bPtmux;{}\x1b\\", sequence.replace('\x1b', "\x1b\x1b"))
    } else {
        sequence
    }
}

/// How the terminal described by the environment is best alerted: by a notification where it is
/// known to show one for OSC 9, else by its bell. `env` reads a variable.
///
/// The list is that of the stock Codex interface. A multiplexer keeps such a sequence to itself,
/// and passes the bell on. Over SSH only `TERM` arrives, which names Ghostty, kitty and WezTerm.
pub(crate) fn way(env: impl Fn(&str) -> Option<String>) -> Way {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let term = set("TERM").unwrap_or_default();
    if multiplexed(&set) {
        return Way::Bell;
    }
    // Every terminal sets `TERM`, and one started from another keeps the rest of its variables.
    // So they count only where `TERM` does not name a terminal of its own.
    let known = matches!(term.as_str(), "xterm-ghostty" | "xterm-kitty" | "wezterm")
        || (term.is_empty() || term.starts_with("xterm"))
            && match set("TERM_PROGRAM") {
                Some(program) => matches!(
                    program.to_ascii_lowercase().as_str(),
                    "ghostty" | "iterm.app" | "kitty" | "warpterminal" | "wezterm"
                ),
                None => set("KITTY_WINDOW_ID").is_some(),
            };
    if known { Way::Osc9 } else { Way::Bell }
}

/// Whether a multiplexer stands between Skel and the terminal.
fn multiplexed(set: &impl Fn(&str) -> Option<String>) -> bool {
    let term = set("TERM").unwrap_or_default();
    ["TMUX", "STY", "ZELLIJ"]
        .iter()
        .any(|name| set(name).is_some())
        || term.starts_with("tmux")
        || term.starts_with("screen")
}

/// Whether the terminal is known to open an address that comes with a text (OSC 8). Others should
/// pass over the sequence, but some print it, so only those that are known get one. A multiplexer
/// can keep it to itself.
pub(crate) fn links(env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    if multiplexed(&set) {
        return false;
    }
    let term = set("TERM").unwrap_or_default();
    let named = [
        "xterm-ghostty",
        "xterm-kitty",
        "wezterm",
        "alacritty",
        "alacritty-direct",
        "foot",
        "foot-extra",
        "foot-direct",
    ];
    if named.contains(&term.as_str()) {
        return true;
    }
    // As for the alerts: a terminal started from another keeps the rest of its variables.
    if !term.starts_with("xterm") {
        return false;
    }
    let program = set("TERM_PROGRAM").map(|own| own.to_ascii_lowercase());
    // VTE draws the terminals of GNOME and others, and knows links since 0.50.
    let vte = set("VTE_VERSION").and_then(|own| own.parse::<u32>().ok());
    match program.as_deref() {
        Some(own) => matches!(
            own,
            "ghostty" | "iterm.app" | "kitty" | "wezterm" | "vscode"
        ),
        None => vte.is_some_and(|version| version >= 5_000) || set("WT_SESSION").is_some(),
    }
}

/// Whether the terminal is GNU Screen, which garbles a title that is not plain. Over SSH only its
/// `TERM` arrives.
pub(crate) fn garbles(env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name| env(name).filter(|value| !value.is_empty());
    set("STY").is_some()
        || set("TMUX").is_none() && set("TERM").is_some_and(|term| term.starts_with("screen"))
}

#[cfg(test)]
#[path = "attention_tests.rs"]
mod tests;
