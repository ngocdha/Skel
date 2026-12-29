//! What a terminal is sent to alert the person, and what is known of the terminals. When it is
//! alerted, and what its title says, is in [`skel_events::attention`], for the desktop window too.

pub(crate) use skel_events::attention::Attention;
pub(crate) use skel_events::attention::Watch;
use skel_events::attention::short;

use crate::Alert;
use crate::Way;
use crate::printable::one_row;

/// The bytes Ghostty takes in a notification.
const BODY: usize = 255;

/// What the terminal is sent for `alert`. In tmux a notification is wrapped, and reaches the
/// terminal where tmux has `allow-passthrough` on.
pub(crate) fn sequence(alert: Alert, folder: &str, way: Way, tmux: bool) -> String {
    let what = alert.words();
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
