//! The keys that work wherever the person is in the window, and what they are called.

use std::sync::LazyLock;

use opencode_ui::keymap;
use rune::KeyEvent;
use rune::Keybind;
use rune::Tx;

use crate::app::App;
use crate::app::Next;
use crate::app::Tab;

pub struct Shortcut {
    /// What it does, for whoever reads the table.
    #[cfg_attr(not(test), expect(dead_code))]
    pub name: &'static str,
    keys: LazyLock<Keybind>,
    pub does: fn(&mut App, &mut Tx),
}

impl Shortcut {
    pub fn matches(&self, ev: &KeyEvent, tx: &Tx) -> bool {
        self.keys.matches_tx(ev, tx)
    }

    /// The caps of its keys.
    pub fn caps(&self) -> Vec<String> {
        let first = self.keys.chords().first();
        first.map(|own| keymap::caps(*own)).unwrap_or_default()
    }
}

/// A shortcut of the window, as it is written on this system. A Mac has them on Command, and leaves
/// Control to the text that is being written.
#[cfg(target_os = "macos")]
macro_rules! shortcut {
    ($keys:literal) => {
        concat!("cmd+", $keys)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! shortcut {
    ($keys:literal) => {
        concat!("ctrl+", $keys)
    };
}
pub(crate) use shortcut;

pub const NEW: usize = 0;
pub const SIDE: usize = 1;
pub const CHANGES: usize = 2;
pub const STEPS: usize = 4;
pub const FIND: usize = 5;
pub const READ_ONLY: usize = 6;
pub const QUIT: usize = 7;
pub const PALETTE: usize = 11;
pub const NEEDED: usize = 12;
pub const SETTINGS: usize = 13;
pub const BEFORE: usize = 14;
pub const AFTER: usize = 15;
pub const COMMENT: usize = 16;
pub const WHOLE: usize = 17;
pub const CLOSE_TAB: usize = 20;

/// What the keys do, for whoever asks. The words are those of the terminal where it has the key too.
pub const TOLD: [(&str, &str); 28] = [
    ("enter", "send, or tell Skel now"),
    ("shift+enter", "new line"),
    ("/ @", "commands, files"),
    (shortcut!("k"), "find a command or a session"),
    (shortcut!("j"), "the next session that needs you"),
    ("esc", "stop, close, or say no"),
    ("↑ ↓", "earlier messages"),
    ("1 to 4", "answer a question"),
    ("tab", "go to the next part of the window"),
    (shortcut!("l"), "write a message"),
    (shortcut!("o"), "show every step, or fold them"),
    (shortcut!("shift+r"), "read-only on or off, between turns"),
    (
        shortcut!("d"),
        "changes: ↑ ↓ line, [ ] file, v seen, enter comments",
    ),
    (shortcut!("shift+d"), "right side: whole width, and back"),
    ("ctrl+tab", "right side: the next tab"),
    ("ctrl+shift+tab", "right side: the tab before"),
    (shortcut!("w"), "right side: close the tab"),
    (shortcut!("f"), "find in the session"),
    (
        concat!(shortcut!("["), " ", shortcut!("]")),
        "go to your previous message, or the next one",
    ),
    (
        shortcut!("/"),
        "comment on the last answer, or on what is selected in one",
    ),
    (shortcut!("b"), "sessions: ↑ ↓ line, ← → fold a project"),
    ("f2 del", "in the list: rename a session, delete it"),
    ("menu", "in the list: what can be done with a session"),
    (shortcut!("n"), "new session"),
    (
        concat!(shortcut!("="), " ", shortcut!("-")),
        "larger, smaller",
    ),
    (shortcut!("0"), "normal size"),
    (shortcut!(","), "settings"),
    (shortcut!("q"), "quit"),
];

pub static ALL: [Shortcut; 21] = [
    Shortcut {
        name: "New session",
        keys: LazyLock::new(|| Keybind::new("mod+n")),
        does: App::fresh,
    },
    Shortcut {
        name: "Sessions",
        keys: LazyLock::new(|| Keybind::new("mod+b")),
        does: App::toggle_side,
    },
    Shortcut {
        name: "Changes",
        keys: LazyLock::new(|| Keybind::new("mod+d")),
        does: App::toggle_changes,
    },
    Shortcut {
        name: "Write",
        keys: LazyLock::new(|| Keybind::new("mod+l")),
        does: App::go_write,
    },
    Shortcut {
        name: "Steps",
        keys: LazyLock::new(|| Keybind::new("mod+o")),
        does: App::unfold,
    },
    Shortcut {
        name: "Find",
        keys: LazyLock::new(|| Keybind::new("mod+f")),
        does: App::open_find,
    },
    Shortcut {
        name: "Read-only",
        keys: LazyLock::new(|| Keybind::new("mod+shift+r")),
        does: App::read_only,
    },
    Shortcut {
        name: "Quit",
        keys: LazyLock::new(|| Keybind::new("mod+q")),
        does: |app, tx| app.go(Next::Quit, tx),
    },
    // The plus is on the key of the equals sign, with shift or without.
    Shortcut {
        name: "Larger",
        keys: LazyLock::new(|| Keybind::new("mod+=, mod+plus, mod+shift+=, mod+shift+plus")),
        does: |app, tx| app.zoom(Some(true), tx),
    },
    Shortcut {
        name: "Smaller",
        keys: LazyLock::new(|| Keybind::new("mod+-, mod+shift+-, mod+_")),
        does: |app, tx| app.zoom(Some(false), tx),
    },
    Shortcut {
        name: "Normal size",
        keys: LazyLock::new(|| Keybind::new("mod+0")),
        does: |app, tx| app.zoom(None, tx),
    },
    Shortcut {
        name: "Palette",
        keys: LazyLock::new(|| Keybind::new("mod+k")),
        does: App::open_palette,
    },
    Shortcut {
        name: "Needs you",
        keys: LazyLock::new(|| Keybind::new("mod+j")),
        does: App::go_needed,
    },
    Shortcut {
        name: "Settings",
        keys: LazyLock::new(|| Keybind::new("mod+,")),
        does: |app, tx| app.open_settings(Tab::General, tx),
    },
    // In the changes the same keys without the first one go from file to file. Page Up and Page Down
    // are for keyboards that have the brackets behind another key.
    Shortcut {
        name: "Previous message",
        keys: LazyLock::new(|| Keybind::new("mod+[, mod+pageup")),
        does: App::go_before,
    },
    Shortcut {
        name: "Next message",
        keys: LazyLock::new(|| Keybind::new("mod+], mod+pagedown")),
        does: App::go_after,
    },
    Shortcut {
        name: "Comment",
        keys: LazyLock::new(|| Keybind::new("mod+/")),
        does: App::comment_here,
    },
    Shortcut {
        name: "Whole width",
        keys: LazyLock::new(|| Keybind::new("mod+shift+d")),
        does: App::grow,
    },
    // Command with Tab is the system's on a Mac, and Control goes through tabs there too.
    Shortcut {
        name: "Next tab",
        keys: LazyLock::new(|| Keybind::new("ctrl+tab")),
        does: App::next_tab,
    },
    Shortcut {
        name: "Tab before",
        keys: LazyLock::new(|| Keybind::new("ctrl+shift+tab")),
        does: App::last_tab,
    },
    Shortcut {
        name: "Close tab",
        keys: LazyLock::new(|| Keybind::new("mod+w")),
        does: App::close_tab,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_is_told() {
        for own in &ALL {
            let chord = own.keys.chords().first();
            // Those with Control have it on a Mac too.
            let written = |keys: &'static str| {
                let own = keys.strip_prefix(shortcut!(""));
                let own = own.map(|key| format!("mod+{key}"));
                own.into_iter().chain([keys.to_owned()])
            };
            let told = TOLD
                .iter()
                .flat_map(|(keys, _)| keys.split(' '))
                .filter(|keys| keys.contains("+") && keys.len() > 1)
                .flat_map(written)
                .any(|keys| Keybind::new(&keys).chords().first() == chord);
            assert!(told, "{} is on {:?}", own.name, own.caps());
        }
    }

    #[test]
    fn every_name_stands_for_its_own_keys() {
        let caps: Vec<_> = ALL.iter().map(Shortcut::caps).collect();
        for (at, own) in caps.iter().enumerate() {
            assert!(own.len() > 1, "{}", ALL[at].name);
            assert_eq!(caps.iter().filter(|other| *other == own).count(), 1);
        }
        for (at, name) in [
            (NEW, "New session"),
            (SIDE, "Sessions"),
            (CHANGES, "Changes"),
            (STEPS, "Steps"),
            (FIND, "Find"),
            (READ_ONLY, "Read-only"),
            (QUIT, "Quit"),
            (PALETTE, "Palette"),
            (NEEDED, "Needs you"),
            (SETTINGS, "Settings"),
            (BEFORE, "Previous message"),
            (AFTER, "Next message"),
            (COMMENT, "Comment"),
            (WHOLE, "Whole width"),
            (CLOSE_TAB, "Close tab"),
        ] {
            assert_eq!(ALL[at].name, name);
        }
    }
}
