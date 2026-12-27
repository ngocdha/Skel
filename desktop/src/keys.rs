//! The keys that work wherever the person is in the window, and what they are called.

use std::sync::LazyLock;

use opencode_ui::keymap;
use rune::KeyEvent;
use rune::Keybind;
use rune::Tx;

use crate::app::App;
use crate::app::Next;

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

pub const NEW: usize = 0;
pub const SIDE: usize = 1;
pub const CHANGES: usize = 2;

pub static ALL: [Shortcut; 8] = [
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
        does: App::write,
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
];

#[cfg(test)]
mod tests {
    use super::*;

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
        ] {
            assert_eq!(ALL[at].name, name);
        }
    }
}
