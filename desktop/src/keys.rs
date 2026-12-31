//! The keys that work wherever the person is in the window, and what they are called. The person can
//! put other keys in the place of each.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use opencode_ui::keymap;
use rune::Chord;
use rune::ChordKey;
use rune::ChordMod;
use rune::Key;
use rune::KeyEvent;
use rune::KeyPlatform;
use rune::Keybind;
use rune::Tx;

use crate::app::App;
use crate::app::Next;
use crate::app::Tab;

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

pub struct Shortcut {
    /// What it does. The person's own keys are kept under this name.
    pub name: &'static str,
    keys: LazyLock<Keybind>,
    pub does: fn(&mut App, &mut Tx),
}

thread_local! {
    /// The keys that the person chose, by the name of what they do. Only the window's own thread asks.
    static OWN: RefCell<BTreeMap<String, Chord>> = const { RefCell::new(BTreeMap::new()) };
}

/// Has these keys count from here on, as they are written in the settings. One that cannot be read, or
/// that something else has, is as if it was never chosen.
pub fn adopt(chosen: &BTreeMap<String, String>) {
    OWN.with_borrow_mut(BTreeMap::clear);
    for (at, own) in ALL.iter().enumerate() {
        let chord = chosen.get(own.name).and_then(|own| Chord::parse(own).ok());
        if let Some(chord) = chord.filter(|chord| refusal(at, chord).is_none()) {
            OWN.with_borrow_mut(|all| all.insert(own.name.into(), chord));
        }
    }
}

/// What the window's text fields and menus do with a key, so that nothing else can have it.
const TAKEN: [(&str, &str); 14] = [
    ("mod+enter", "queueing or sending now"),
    ("mod+a", "selecting all"),
    ("mod+c", "copying"),
    ("mod+x", "cutting"),
    ("mod+v", "pasting"),
    ("mod+shift+v", "pasting"),
    ("mod+z", "undoing"),
    ("mod+shift+z", "redoing"),
    ("mod+y", "redoing"),
    ("mod+g", "the next match"),
    ("mod+shift+g", "the match before"),
    ("mod+left", "moving in text"),
    ("mod+right", "moving in text"),
    ("mod+backspace", "deleting a word"),
];

/// Why the shortcut at this place cannot have these keys.
pub fn refusal(at: usize, chord: &Chord) -> Option<String> {
    let here = KeyPlatform::current();
    let function = matches!(chord.key(), ChordKey::Function(_));
    let held = [ChordMod::Primary, ChordMod::Ctrl, ChordMod::Alt];
    let mods = chord.mods_on(here);
    if !function && !mods.iter().any(|own| held.contains(own)) {
        let first = shortcut!("").trim_end_matches('+');
        return Some(format!("Shortcuts need {first} or alt"));
    }
    let same = |other: &Chord| chord.same_keys(other, here);
    let taken = TAKEN
        .iter()
        .find(|(keys, _)| Chord::parse(keys).is_ok_and(|own| same(&own)));
    if let Some((_, what)) = taken {
        return Some(format!("{} is already used for {what}", written(chord)));
    }
    let mut others = ALL.iter().enumerate().filter(|(other, _)| *other != at);
    // Those that it began with stay free too: the person can take theirs back at any time.
    let own =
        others.find(|(_, own)| own.keys.chords().iter().any(same) || own.now().iter().any(same));
    own.map(|(_, own)| format!("{} is already used for {}", written(chord), own.name))
}

/// Whether these send a message the other way than Enter does.
pub fn is_other_way(chord: &Chord) -> bool {
    let own = Chord::new(ChordKey::Enter).with(ChordMod::Primary);
    chord.same_keys(&own, KeyPlatform::current())
}

/// Keys as they are written in a sentence.
fn written(chord: &Chord) -> String {
    let first = shortcut!("").trim_end_matches('+');
    chord.to_string().replace("mod", first)
}

/// The keys that `ev` is, or nothing while only a modifier is held.
pub fn pressed(ev: &KeyEvent, tx: &Tx) -> Option<Chord> {
    let key = match &ev.key {
        Key::Text(text) => {
            // What the key types without the others that are held.
            let first = tx.key_base().or_else(|| text.chars().next())?;
            ChordKey::Char(first)
        }
        // A letter with Control or Command.
        Key::Command(own) => ChordKey::Char(tx.key_base().unwrap_or(*own)),
        Key::Enter => ChordKey::Enter,
        Key::Tab => ChordKey::Tab,
        Key::Backspace => ChordKey::Backspace,
        Key::Delete => ChordKey::Delete,
        Key::Home => ChordKey::Home,
        Key::End => ChordKey::End,
        Key::PageUp => ChordKey::PageUp,
        Key::PageDown => ChordKey::PageDown,
        Key::Left => ChordKey::Left,
        Key::Right => ChordKey::Right,
        Key::Up => ChordKey::Up,
        Key::Down => ChordKey::Down,
        Key::Function(own) => ChordKey::Function(*own),
        _ => return None,
    };
    let mac = KeyPlatform::current() == KeyPlatform::Mac;
    let mods = [
        (ev.mods.cmd || ev.mods.ctrl && !mac, ChordMod::Primary),
        (ev.mods.ctrl && mac, ChordMod::Ctrl),
        (ev.mods.alt, ChordMod::Alt),
        (ev.mods.shift, ChordMod::Shift),
        (ev.mods.logo && !mac, ChordMod::Super),
    ];
    let mods = mods.into_iter().filter(|(held, _)| *held);
    Some(mods.fold(Chord::new(key), |own, (_, more)| own.with(more)))
}

impl Shortcut {
    /// The keys that it has now, the first of them the one that is shown.
    fn now(&self) -> Vec<Chord> {
        let own = OWN.with_borrow(|all| all.get(self.name).copied());
        own.map_or_else(|| self.keys.chords().to_vec(), |own| vec![own])
    }

    /// Whether the person chose its keys.
    pub fn is_chosen(&self) -> bool {
        OWN.with_borrow(|all| all.contains_key(self.name))
    }

    pub fn matches(&self, ev: &KeyEvent, tx: &Tx) -> bool {
        match OWN.with_borrow(|all| all.get(self.name).copied()) {
            Some(own) => own.matches_tx(ev, tx),
            None => self.keys.matches_tx(ev, tx),
        }
    }

    /// The caps of its keys.
    pub fn caps(&self) -> Vec<String> {
        let first = self.now().first().copied();
        first.map(keymap::caps).unwrap_or_default()
    }

    /// Its keys in a sentence, as `ctrl+shift+r`.
    pub fn written(&self) -> String {
        self.now().first().map(written).unwrap_or_default()
    }
}

/// What the keys do as the person has them now.
pub fn told() -> Vec<(String, &'static str)> {
    let here = KeyPlatform::current();
    let one = |keys: &str| {
        // The table is written with the keys of this system.
        let own = keys.strip_prefix(shortcut!(""));
        let own = own.map_or(keys.to_owned(), |key| format!("mod+{key}"));
        let chord = Chord::parse(&own).ok().filter(|_| keys.contains('+'))?;
        let is_it = |own: &&Shortcut| {
            let first = own.keys.chords().first();
            first.is_some_and(|own| own.same_keys(&chord, here))
        };
        let own = ALL.iter().find(is_it)?;
        own.is_chosen().then(|| own.written())
    };
    let all = TOLD.iter().map(|(keys, does)| {
        let own = keys.split(' ');
        let own = own.map(|keys| one(keys).unwrap_or(keys.to_owned()));
        (own.collect::<Vec<_>>().join(" "), *does)
    });
    all.collect()
}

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
const TOLD: [(&str, &str); 29] = [
    ("enter", "send the message"),
    (
        shortcut!("enter"),
        "while Skel answers: send now if enter queues, or the reverse",
    ),
    ("shift+enter", "new line"),
    ("/ @", "commands, files"),
    (shortcut!("k"), "find a command, a message or a session"),
    (shortcut!("j"), "go to the next session that needs you"),
    ("esc", "stop, close, or say no"),
    ("↑ ↓", "earlier messages"),
    ("1 to 4", "answer an approval"),
    ("tab", "go to the next part of the window"),
    (shortcut!("l"), "go to the message box"),
    (shortcut!("o"), "show all steps, or fold them"),
    (shortcut!("shift+r"), "read-only on or off, between turns"),
    (
        shortcut!("d"),
        "changes: ↑ ↓ line, [ ] file, v viewed, enter comment",
    ),
    (shortcut!("shift+d"), "right side: full width, and back"),
    ("ctrl+tab", "right side: next tab"),
    ("ctrl+shift+tab", "right side: previous tab"),
    (shortcut!("w"), "right side: close the tab"),
    (shortcut!("f"), "find in the session"),
    (
        concat!(shortcut!("["), " ", shortcut!("]")),
        "go to your previous or next message",
    ),
    (
        shortcut!("/"),
        "comment on the last answer, or on what you selected in one",
    ),
    (shortcut!("b"), "sessions: ↑ ↓ line, ← → fold a project"),
    ("f2 del", "in the list: rename or delete a session"),
    ("menu", "in the list: open the menu of a session"),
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

    fn chosen(all: &[(&str, &str)]) -> BTreeMap<String, String> {
        let own = |(name, keys): &(&str, &str)| (name.to_string(), keys.to_string());
        all.iter().map(own).collect()
    }

    #[test]
    fn the_person_can_choose_keys_that_nothing_else_has() {
        adopt(&chosen(&[
            ("Find", "mod+shift+f"),
            // These are no keys, another's, a text field's, and those of nothing.
            ("Steps", "nonsense"),
            ("Changes", "mod+n"),
            ("Write", "mod+c"),
            ("Quit", "q"),
            ("Nobody", "mod+shift+k"),
        ]));
        let own = |at: usize| ALL[at].written();
        assert_eq!(own(FIND), shortcut!("shift+f"));
        assert!(ALL[FIND].is_chosen());
        assert_eq!(own(STEPS), shortcut!("o"));
        assert_eq!(own(CHANGES), shortcut!("d"));
        assert_eq!(own(QUIT), shortcut!("q"));
        let told = told();
        let of = |does: &str| told.iter().find(|(_, own)| *own == does).unwrap().0.clone();
        assert_eq!(of("find in the session"), shortcut!("shift+f"));
        assert_eq!(of("new session"), shortcut!("n"));
        assert_eq!(told.len(), TOLD.len());
        // Those that it had stay free for it, and so do the new ones.
        let refused = |keys: &str| refusal(NEW, &Chord::parse(keys).unwrap());
        for keys in ["mod+f", "mod+shift+f", "mod+enter", "shift+a", "a"] {
            assert!(refused(keys).is_some(), "{keys}");
        }
        assert_eq!(refused("mod+n"), None);
        assert_eq!(refused("alt+n"), None);
        assert_eq!(refused("f5"), None);
        adopt(&BTreeMap::new());
        assert_eq!(own(FIND), shortcut!("f"));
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
