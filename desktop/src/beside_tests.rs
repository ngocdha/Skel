//! Unit tests for split-pane divider dragging, keyboard resizing, and window-width persistence (`beside.rs`).

use rune::Mods;
use rune::runtime::ElementInfo;
use skel_events::Change;
use skel_events::Edit;
use skel_events::Session;
use skel_events::Tool;

use super::super::tests::*;
use super::*;
use crate::changes::Scope;

const WIDE: (f32, f32) = (1400.0, 900.0);
const NARROW: (f32, f32) = (480.0, 760.0);

/// A folder with files, and a window with a session that works in it.
struct Place {
    folder: tempfile::TempDir,
    w: Window,
}

fn numbered(lines: std::ops::RangeInclusive<usize>) -> String {
    lines.map(|line| format!("line {line}\n")).collect()
}

impl Place {
    fn new(size: (f32, f32)) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("src/view")).unwrap();
        for (path, text) in [
            ("README.md", "# Read\n"),
            ("src/a.rs", "fn a() {}\n"),
            ("src/mod.rs", "mod a;\n"),
            ("src/view/mod.rs", "mod b;\n"),
        ] {
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(root.join("src/long.txt"), numbered(1..=400)).unwrap();
        let session = Session {
            cwd: root,
            ..session()
        };
        let mut own = Self {
            w: Window::opened(size, session),
            folder,
        };
        own.w.happens(Event::Heard("do it".into()));
        lists_edits(&mut own.w);
        own
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.folder.path().join(path), text).unwrap();
    }

    /// Opens it as a click in an answer does, and waits until it is there.
    fn opens(&mut self, path: &str, lines: Option<Lines>) {
        let own = PathBuf::from(path);
        self.w
            .rt
            .update(move |app, tx| app.open_file(&own, lines, tx));
        self.settles();
    }

    /// The threads that read are done, and what they read is drawn.
    fn settles(&mut self) {
        for _ in 0..400 {
            self.w.waits(0.02);
            let app = &mut self.w.rt.state;
            let shown = app.changes.then_some(app.beside.front).flatten();
            let waits = |own: &Sheet| own.reads.is_some() || own.stale;
            let mut sheets = app.beside.sheets();
            let reads = sheets.any(|(number, own)| Some(number) == shown && waits(own));
            drop(sheets);
            if !reads {
                return self.w.waits(0.1);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("a file is still read");
    }

    /// The names in the row of tabs. The one in front stands in brackets.
    fn tabs(&self) -> Vec<String> {
        tabs(&self.w)
    }
}

fn tabs(w: &Window) -> Vec<String> {
    let beside = &w.rt.state.beside;
    let front = beside.front().map(|own| own.number);
    let told = |name: String, own: Option<u64>| match front == own {
        true => format!("[{name}]"),
        false => name,
    };
    let others = beside.tabs().iter();
    let others = others.map(|own| told(own.name(), Some(own.number)));
    std::iter::once(told("changes".into(), None))
        .chain(others)
        .collect()
}

fn element(w: &Window, key: &str) -> ElementInfo {
    let all = w.rt.elements();
    let own = all.into_iter().find(|own| own.key.as_deref() == Some(key));
    own.unwrap_or_else(|| panic!("no {key}"))
}

fn width(w: &Window, key: &str) -> f32 {
    element(w, key).rect[2]
}

fn focused(w: &Window) -> String {
    let all = w.rt.elements();
    let own = all.iter().find(|own| own.focused);
    own.and_then(|own| own.key.clone()).unwrap_or_default()
}

fn presses(w: &mut Window, key: Key, ctrl: bool, shift: bool) {
    let mods = Mods {
        ctrl,
        shift,
        cmd: ctrl && !cfg!(target_os = "macos"),
        ..Mods::NONE
    };
    w.rt.key(KeyEvent { key, mods });
    w.waits(0.1);
}

/// The events of a patch that adds this file.
fn adds(path: &str, text: &str) -> [Event; 2] {
    let change = Change {
        path: path.into(),
        moved_to: None,
        edit: Edit::Added(text.into()),
    };
    let id = format!("adds {path}");
    [
        Event::Started {
            id: id.clone(),
            tool: Tool::Patch {
                changes: vec![change],
            },
        },
        Event::Finished {
            id,
            finish: Finish::Patched,
        },
    ]
}

/// A window with a session that changed a file, which is not shown.
fn changed(size: (f32, f32)) -> Window {
    let mut w = Window::opened(size, session());
    w.happens(Event::Heard("do it".into()));
    adds("/b.rs", "one\ntwo\n")
        .into_iter()
        .for_each(|own| w.happens(own));
    lists_edits(&mut w);
    w
}

/// No engine is there to tell what differs since the session began.
fn lists_edits(w: &mut Window) {
    w.rt.update(|app, tx| app.choose_scope(Scope::Edits, tx));
}

fn shows_changes(size: (f32, f32)) -> Window {
    let mut w = changed(size);
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.waits(0.2);
    w
}

// ---- how much room it has ------------------------------------------------------------------

#[test]
fn the_divider_is_dragged_and_both_sides_stay_usable() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("skel-desktop.json");
    let mut w = shows_changes(WIDE);
    let kept = file.clone();
    w.rt.update(move |app, _| app.prefs_file = Some(kept));
    let room = WIDE.0 - SIDE;
    assert_eq!(width(&w, "changes-panel").round(), (room * 0.46).round());
    let drags = |w: &mut Window, by: f32, ends: bool| {
        let (x, y) = w.rt.find(DIVIDER).unwrap();
        w.rt.pointer_move(x, y);
        w.rt.pointer_down(x, y);
        for step in 1..=4 {
            w.rt.pointer_move(x + by * step as f32 / 4.0, y);
            w.waits(0.02);
        }
        if ends {
            w.rt.pointer_up(x + by, y);
        }
        w.waits(0.1);
    };
    // To the left it gets wider by just as much, and that is remembered once it is let go.
    let before = width(&w, "changes-panel");
    drags(&mut w, -100.0, false);
    assert!((width(&w, "changes-panel") - before - 100.0).abs() < 2.0);
    assert!(!file.exists());
    w.rt.pointer_up(0.0, 0.0);
    w.waits(0.1);
    assert_eq!(Prefs::load(Some(&file)).share, w.rt.state.prefs.share);
    // However far it goes, neither side is lost.
    drags(&mut w, -2_000.0, true);
    assert_eq!(width(&w, "session").round(), 360.0);
    drags(&mut w, 2_000.0, true);
    assert_eq!(width(&w, "changes-panel").round(), 360.0);
    // Escape takes it back.
    let chosen = w.rt.state.prefs.share;
    drags(&mut w, -200.0, false);
    assert_ne!(w.rt.state.prefs.share, chosen);
    w.key(Key::Escape);
    assert_eq!(w.rt.state.prefs.share, chosen);
    w.rt.pointer_up(0.0, 0.0);
    assert!(w.rt.state.changes && w.told().is_empty());
    // Pressed twice it is as wide as at first.
    let (x, y) = w.rt.find(DIVIDER).unwrap();
    for _ in 0..2 {
        w.rt.pointer_down(x, y);
        w.rt.pointer_up(x, y);
    }
    w.waits(0.1);
    assert_eq!(w.rt.state.prefs.share, SHARE);
    assert_eq!(Prefs::load(Some(&file)).share, SHARE);
}

#[test]
fn the_scroll_bar_beside_the_divider_is_still_there() {
    let mut p = Place::new(WIDE);
    p.answers(&"Some `words` of an answer.\n\n".repeat(100));
    p.w.rt.update(|app, tx| app.toggle_changes(tx));
    p.w.waits(0.3);
    // The list of sessions has one too.
    let thumb = |w: &Window| {
        let all = w.rt.elements();
        let of = |own: &ElementInfo| {
            own.path.contains("/timeline-area/") && own.path.ends_with("/thumb")
        };
        all.into_iter().find(of).unwrap().rect[1]
    };
    let (before, x) = (thumb(&p.w), element(&p.w, DIVIDER).rect[0]);
    let drags = |w: &mut Window, x: f32| {
        w.rt.wheel(500.0, 300.0, -20_000.0);
        w.waits(0.5);
        w.rt.pointer_move(x, 700.0);
        w.waits(0.1);
        w.rt.pointer_down(x, 700.0);
        for step in 1..=10 {
            w.rt.pointer_move(x - step as f32, 700.0 - 20.0 * step as f32);
            w.waits(0.02);
        }
        w.rt.pointer_up(x - 10.0, 500.0);
        w.waits(0.2);
    };
    // The first time the bar takes none, also where nothing is beside it.
    drags(&mut p.w, x - 2.0);
    for (at, moves) in [(x - 2.0, true), (x + 1.0, false)] {
        drags(&mut p.w, at);
        assert_eq!(thumb(&p.w) < before - 100.0, moves, "at {at}");
        assert_eq!(p.w.rt.state.prefs.share == SHARE, moves, "at {at}");
    }
}

#[test]
fn the_divider_is_moved_by_key() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("skel-desktop.json");
    let kept = || Prefs::load(Some(&file)).share;
    let mut w = shows_changes(WIDE);
    let own = file.clone();
    w.rt.update(move |app, _| app.prefs_file = Some(own));
    w.rt.update(|_, tx| tx.focus(DIVIDER, true));
    w.waits(0.1);
    assert_eq!(focused(&w), DIVIDER);
    let share = |w: &Window| w.rt.state.prefs.share;
    for (key, shift, to) in [
        (Key::Left, false, 480),
        (Key::Left, true, 580),
        (Key::Right, true, 480),
        (Key::Right, false, 460),
    ] {
        presses(&mut w, key.clone(), false, shift);
        assert_eq!(share(&w), to);
        // It is remembered once the key is let go.
        let mods = Mods::NONE;
        w.rt.key_up(KeyEvent { key, mods });
        w.waits(0.05);
        assert_eq!(kept(), to);
    }
    presses(&mut w, Key::Home, false, false);
    assert_eq!(width(&w, "session").round(), 360.0);
    presses(&mut w, Key::End, false, false);
    assert_eq!(width(&w, "changes-panel").round(), 360.0);
    presses(&mut w, Key::Enter, false, false);
    assert_eq!(share(&w), SHARE);
    assert_eq!(kept(), SHARE);
    // It is told as what it is, and Escape goes on from it.
    let own = element(&w, DIVIDER);
    assert_eq!(
        (own.role, own.label.as_deref()),
        ("separator", Some("Width of the right side"))
    );
    w.happens(Event::TurnStarted);
    w.rt.update(|_, tx| tx.focus(DIVIDER, true));
    w.waits(0.1);
    w.key(Key::Escape);
    assert!(w.rt.state.edit.focused && w.told().is_empty());
}

#[test]
fn a_smaller_window_forgets_no_width() {
    let mut w = shows_changes((1800.0, 900.0));
    w.rt.update(|app, tx| app.set_share(0.75, tx));
    w.waits(0.1);
    let wide = width(&w, "changes-panel");
    assert_eq!(wide.round(), ((1800.0 - SIDE) * 0.75_f32).round());
    // There is less room, and then less than both would need. Then they are alike.
    w.rt.set_viewport((1200.0, 900.0), 1.0);
    w.waits(0.1);
    assert_eq!(width(&w, "session").round(), 360.0);
    w.rt.set_viewport((900.0, 900.0), 1.0);
    w.waits(0.1);
    let half = (900.0 - SIDE) / 2.0;
    assert_eq!(width(&w, "session").round(), half.round());
    assert_eq!(width(&w, "changes-panel").round(), half.round());
    // Without the list there is room again.
    w.rt.update(|app, _| app.side = Some(false));
    w.waits(0.1);
    assert_eq!(width(&w, "session").round(), 360.0);
    w.rt.update(|app, _| app.side = None);
    w.rt.set_viewport((1800.0, 900.0), 1.0);
    // Larger letters leave fewer points of it.
    w.rt.update(|app, _| app.prefs.zoom = 150);
    w.waits(0.1);
    assert_eq!(width(&w, "window").round(), 1200.0);
    assert_eq!(width(&w, "session").round(), 360.0);
    w.rt.update(|app, _| app.prefs.zoom = 100);
    w.waits(0.1);
    assert_eq!(width(&w, "changes-panel"), wide);
    assert_eq!(w.rt.state.prefs.share, 750);
}

#[test]
fn it_lies_over_the_session_and_stands_beside_it_again() {
    let mut w = shows_changes(WIDE);
    let before = w.rt.state.prefs.share;
    w.happens(Event::TurnStarted);
    w.types("ab");
    w.chord('d', true);
    w.waits(0.2);
    // All of the room is its own, but the list of sessions stays.
    assert_eq!(element(&w, "changes-panel").rect[0], SIDE);
    assert_eq!(width(&w, "changes-panel"), WIDE.0 - SIDE);
    assert!(w.has("side") && w.rt.state.covered());
    assert!(element(&w, "prompt").inert && !w.has(DIVIDER));
    // Nothing goes to what is under it.
    w.types("c");
    for _ in 0..12 {
        w.key(Key::Tab);
        assert!(!["prompt", "more-button"].contains(&focused(&w).as_str()));
    }
    assert_eq!(w.written(), "ab");
    // Escape has it beside the session, then goes to the message, and only then stops the turn.
    w.rt.update(|app, tx| app.enter_beside(tx));
    w.waits(0.1);
    w.key(Key::Escape);
    assert!(!w.rt.state.covered() && w.rt.state.changes);
    assert_eq!(w.rt.state.prefs.share, before);
    w.key(Key::Escape);
    assert!(w.rt.state.edit.focused && w.rt.state.changes);
    assert_eq!(w.told(), []);
    w.key(Key::Escape);
    assert_eq!(w.told(), [Request::Interrupt]);
    // The button and the key do it as well, back and forth, and from nothing too.
    w.click("beside-whole");
    assert!(w.rt.state.covered());
    w.click("beside-whole");
    assert!(!w.rt.state.covered() && w.rt.state.changes);
    w.click("changes-close");
    w.chord('d', true);
    w.waits(0.2);
    assert!(w.rt.state.covered());
    w.chord('d', true);
    assert!(!w.rt.state.covered() && w.rt.state.changes);
    // It is closed for good by its own key, and is beside the session the next time.
    w.chord('d', true);
    w.chord('d', false);
    assert!(!w.rt.state.changes && !w.rt.state.covered());
    w.chord('d', false);
    assert!(w.rt.state.changes && !w.rt.state.covered());
}

#[test]
fn a_question_comes_out_from_under_it() {
    for keys in [false, true] {
        let mut w = shows_changes(WIDE);
        w.happens(Event::TurnStarted);
        w.chord('d', true);
        w.waits(0.2);
        if !keys {
            // They read with the pointer.
            w.rt.update(|_, tx| tx.blur());
            w.waits(0.1);
        }
        w.rt.take_announcements();
        w.happens(ask(1, "ls", &[]));
        let said = w.rt.take_announcements();
        assert!(said.iter().any(|(own, _)| own.contains("Skel needs you")));
        assert!(!w.rt.state.covered() && w.has("answer-1") && w.rt.state.changes);
        // It was not seen before that, so nothing that is pressed now is an answer. By key they are
        // still in the changes.
        assert_eq!(focused(&w) == LINES, keys);
        w.click("answer-1");
        assert_eq!(w.told(), []);
        w.key(Key::Escape);
        assert_eq!(w.told(), [], "Escape was for what lay over it");
        w.is_shown(1);
        w.waits(1.0);
        w.click("answer-1");
        assert_eq!(w.told(), answers(1, true));
    }
}

#[test]
fn no_question_is_answered_from_over_it() {
    for size in [WIDE, NARROW] {
        let mut w = changed(size);
        w.happens(Event::TurnStarted);
        w.is_asked(1, &[]);
        // The person covers it themselves.
        w.chord('d', true);
        w.waits(1.0);
        assert!(w.rt.state.covered() && w.has("beside-asked"), "{size:?}");
        assert_eq!(focused(&w), LINES);
        for key in [Key::Text("1".into()), Key::Home, Key::Enter, Key::Escape] {
            w.key(key);
        }
        w.rt.update(|app, tx| app.answer(1, 0, tx));
        w.is_shown(1);
        assert_eq!(w.told(), [], "{size:?}");
        assert!(w.rt.state.covered());
        let found = w.rt.a11y_audit();
        let found = found.iter().filter_map(|own| own.key.as_deref());
        assert_eq!(found.filter(|own| own.contains("beside")).count(), 0);
        // It says that there is one, and goes there. It counts only once it was seen again.
        w.click("beside-asked");
        w.waits(0.1);
        assert!(!w.rt.state.covered() && w.has("answer-1"), "{size:?}");
        w.click("answer-1");
        assert_eq!(w.told(), [], "{size:?}");
        w.is_shown(1);
        w.waits(1.0);
        w.click("answer-1");
        assert_eq!(w.told(), answers(1, true), "{size:?}");
    }
}

#[test]
fn a_narrow_window_has_no_other_width() {
    let mut w = changed(NARROW);
    w.chord('d', true);
    w.waits(0.2);
    assert!(w.rt.state.changes && !w.has("beside-whole") && !w.has(DIVIDER));
    assert_eq!(width(&w, "changes-panel"), NARROW.0);
    // There is nothing to give it, and nothing is kept for later.
    w.chord('d', true);
    assert!(w.rt.state.changes);
    w.rt.set_viewport(WIDE, 1.0);
    w.waits(0.2);
    assert!(!w.rt.state.covered());
    // What had the keys has them on both sides of that.
    let had = focused(&w);
    assert!(!had.is_empty());
    w.rt.set_viewport(NARROW, 1.0);
    w.waits(0.2);
    assert!(w.rt.state.covered() && focused(&w) == had);
}

// ---- the tabs ------------------------------------------------------------------------------

#[test]
fn a_file_opens_at_its_lines_beside_the_changes() {
    let mut p = Place::new(WIDE);
    p.opens("src/long.txt", Some((200, 202)));
    assert_eq!(p.tabs(), ["changes", "[long.txt]"]);
    assert!(p.w.rt.state.changes && !p.w.rt.state.covered());
    // The lines are in sight and marked, and others are not even drawn.
    assert!(p.w.reads("line 200") && !p.w.reads("line 2\n") && !p.w.has("cl2"));
    let marked = |w: &Window| {
        let front = w.rt.state.beside.front().unwrap();
        let own = w.rt.state.sheet(front.number).selection();
        own.map(|own| (own.start, own.end))
    };
    assert_eq!(marked(&p.w), Some((200, 202)));
    // Who wrote with the pointer in hand goes on writing.
    p.w.types("x");
    assert_eq!(p.w.written(), "x");
    // The same file has one tab, which goes to other lines.
    p.opens("src/a.rs", None);
    let whole = p.folder.path().canonicalize().unwrap().join("src/long.txt");
    p.opens(whole.to_str().unwrap(), Some((5, 5)));
    assert_eq!(p.tabs(), ["changes", "[long.txt]", "a.rs"]);
    assert!(p.w.reads("line 5") && p.w.has("cl2"));
    assert_eq!(marked(&p.w), Some((5, 5)));
}

#[test]
fn tabs_are_gone_through_and_closed_by_key() {
    let mut p = Place::new(WIDE);
    for path in ["src/a.rs", "src/long.txt", "README.md"] {
        p.opens(path, None);
    }
    p.w.rt.update(|app, tx| app.write(tx));
    p.w.waits(0.1);
    let next = |p: &mut Place, back: bool| {
        presses(&mut p.w, Key::Tab, true, back);
        p.settles();
        p.tabs()
    };
    assert_eq!(
        next(&mut p, false),
        ["[changes]", "a.rs", "long.txt", "README.md"]
    );
    assert_eq!(
        next(&mut p, false),
        ["changes", "[a.rs]", "long.txt", "README.md"]
    );
    // A key puts the keys there, on a line that can be read on from.
    assert_eq!(focused(&p.w), "cl1");
    assert_eq!(
        next(&mut p, true),
        ["[changes]", "a.rs", "long.txt", "README.md"]
    );
    assert_eq!(
        next(&mut p, true),
        ["changes", "a.rs", "long.txt", "[README.md]"]
    );
    assert_eq!(
        next(&mut p, true),
        ["changes", "a.rs", "[long.txt]", "README.md"]
    );
    p.w.key(Key::Down);
    p.w.key(Key::Down);
    assert_eq!(focused(&p.w), "cl3");
    // The one that comes in its place is the next, then the one before, and the changes stay.
    let closes = |p: &mut Place| {
        p.w.chord('w', false);
        p.settles();
        p.tabs()
    };
    assert_eq!(closes(&mut p), ["changes", "a.rs", "[README.md]"]);
    assert_eq!(closes(&mut p), ["changes", "[a.rs]"]);
    assert_eq!(focused(&p.w), "cl1");
    assert_eq!(closes(&mut p), ["[changes]"]);
    assert!(p.w.rt.state.changes);
    assert_eq!(closes(&mut p), ["[changes]"]);
    assert!(!p.w.rt.state.changes && p.w.rt.state.edit.focused);
    assert!(p.w.told().is_empty() && p.w.written().is_empty());
    // With nothing to close the key is somebody else's.
    let taken = p.w.rt.state.changes;
    p.w.chord('w', false);
    assert_eq!(p.w.rt.state.changes, taken);
}

#[test]
fn escape_and_the_key_of_the_changes_do_what_they_did() {
    let mut p = Place::new(WIDE);
    p.w.happens(Event::TurnStarted);
    p.opens("src/a.rs", None);
    p.w.rt.update(|app, tx| app.enter_beside(tx));
    p.w.waits(0.1);
    assert_eq!(focused(&p.w), "cl1");
    p.w.key(Key::Escape);
    assert!(p.w.rt.state.edit.focused && p.w.rt.state.changes);
    // The changes come in front of the file, and then the side goes with all of its tabs.
    p.w.chord('d', false);
    assert_eq!(p.tabs(), ["[changes]", "a.rs"]);
    p.w.chord('d', false);
    assert!(!p.w.rt.state.changes);
    p.w.chord('d', false);
    assert_eq!(p.tabs(), ["[changes]", "a.rs"]);
    // The key for the next one brings back what was read last.
    presses(&mut p.w, Key::Tab, true, false);
    p.w.click("changes-close");
    assert!(!p.w.rt.state.changes);
    presses(&mut p.w, Key::Tab, true, false);
    p.settles();
    assert!(p.w.rt.state.changes);
    assert_eq!(p.tabs(), ["changes", "[a.rs]"]);
    assert_eq!(p.w.told(), []);
}

#[test]
fn a_tab_is_closed_and_chosen_with_the_pointer() {
    let mut p = Place::new(WIDE);
    p.opens("src/a.rs", None);
    p.opens("README.md", None);
    let number = |p: &Place, at: usize| p.w.rt.state.beside.tabs()[at].number;
    p.w.click(&format!("t-{}", number(&p, 0)));
    p.settles();
    assert_eq!(p.tabs(), ["changes", "[a.rs]", "README.md"]);
    p.w.click("t-changes");
    assert_eq!(p.tabs(), ["[changes]", "a.rs", "README.md"]);
    // One that is not in front goes without a word.
    p.w.rt.click_by_role("button", "Close README.md");
    p.w.waits(0.2);
    assert_eq!(p.tabs(), ["[changes]", "a.rs"]);
}

#[test]
fn the_row_of_tabs_is_gone_through_with_the_arrows() {
    let mut p = Place::new(WIDE);
    p.opens("src/a.rs", None);
    p.opens("src/long.txt", None);
    p.w.rt.update(|app, tx| app.enter_beside(tx));
    p.w.waits(0.2);
    assert_eq!(focused(&p.w), "cl1");
    // A click takes the keys along to the tab.
    let (x, y) = p.w.rt.find("t-changes").unwrap();
    p.w.rt.pointer_move(x, y);
    p.w.rt.pointer_down(x, y);
    p.w.rt.pointer_up(x, y);
    p.w.waits(0.2);
    assert_eq!(
        (p.tabs()[0].as_str(), focused(&p.w).as_str()),
        ("[changes]", "pill")
    );
    for (key, front) in [
        (Key::Right, "[a.rs]"),
        (Key::Right, "[long.txt]"),
        (Key::Left, "[a.rs]"),
        (Key::Home, "[changes]"),
        (Key::End, "[long.txt]"),
    ] {
        p.w.key(key);
        p.settles();
        assert!(p.tabs().contains(&front.into()), "{:?}", p.tabs());
        assert_eq!(focused(&p.w), "pill", "{front}");
    }
    // Enter goes into what it shows, and Escape leaves.
    p.w.key(Key::Enter);
    p.settles();
    assert_eq!(focused(&p.w), "cl1");
    p.w.key(Key::Escape);
    assert!(p.w.rt.state.edit.focused && p.w.told().is_empty());
}

#[test]
fn of_many_tabs_the_one_seen_longest_ago_goes() {
    let mut p = Place::new(WIDE);
    for at in 0..TABS {
        p.write(&format!("{at}.txt"), "x\n");
        p.opens(&format!("{at}.txt"), None);
    }
    assert_eq!(p.tabs().len(), TABS + 1);
    // The first one is looked at again, so it is the second that goes.
    p.opens("0.txt", None);
    p.w.rt.take_announcements();
    p.opens("README.md", None);
    let tabs = p.tabs();
    assert_eq!(tabs.len(), TABS + 1);
    assert!(tabs.contains(&"0.txt".into()) && !tabs.contains(&"1.txt".into()));
    let said = p.w.rt.take_announcements();
    assert!(
        said.iter().any(|(own, _)| own.contains("Closed 1.txt")),
        "{said:?}"
    );
    // Not all of them are in sight, but the one in front is.
    let own = element(&p.w, &format!("t-{}", p.w.rt.state.beside.front.unwrap()));
    let panel = element(&p.w, "changes-panel").rect;
    let inside = own.rect[0] >= panel[0] && own.rect[0] + own.rect[2] <= panel[0] + panel[2];
    assert!(inside, "{:?} in {panel:?}", own.rect);
}

/// The first line of the file in front that begins in sight, and how far below the top of the view.
fn top(w: &Window) -> (u32, i32) {
    let front = w.rt.state.beside.front().unwrap();
    let seen = Seen::of(&w.rt.elements(), &front.scrolls()).unwrap();
    (seen.first, seen.top.round() as i32)
}

/// How far below the top of the view that line begins.
fn begins(w: &Window, line: u32) -> i32 {
    let below = |key: &str| element(w, key).rect[1];
    (below(&line_key(line)) - below(BODY)).round() as i32
}

fn scrolls(w: &mut Window, by: f32) {
    let (x, y) = w.rt.find(BODY).unwrap();
    w.rt.wheel(x, y, -by);
    w.waits(0.5);
}

/// Prose, with a paragraph in each line.
fn paragraphs() -> String {
    let line = |line: usize| format!("{line} {}\n", "word ".repeat(line * 7 % 60));
    (1..=300).map(line).collect()
}

#[test]
fn a_tab_is_where_it_was_left() {
    for (path, by) in [("src/long.rs", 2_407.0), ("plan.md", 5_000.0)] {
        let mut p = Place::new(WIDE);
        p.write("src/long.rs", &numbered(1..=400));
        p.write("plan.md", &paragraphs());
        p.opens(path, None);
        scrolls(&mut p.w, by);
        let was = top(&p.w);
        assert!(was.0 > 40, "{path}: {was:?}");
        // Behind another tab, and by key.
        p.opens("src/a.rs", None);
        presses(&mut p.w, Key::Tab, true, true);
        p.settles();
        assert_eq!(top(&p.w), was, "{path}: after another tab");
        // Behind the changes, which are gone through with the pointer.
        p.w.click("t-changes");
        p.w.click(&format!("t-{}", p.w.rt.state.beside.tabs()[0].number));
        p.settles();
        assert_eq!(top(&p.w), was, "{path}: after the changes");
        // Closed, and there again. So are the changes.
        p.w.click("changes-close");
        presses(&mut p.w, Key::Tab, true, false);
        p.settles();
        assert_eq!(top(&p.w), was, "{path}: after it was closed");
        // In the whole width and out of it.
        for _ in 0..2 {
            p.w.chord('d', true);
            p.w.waits(0.2);
            let now = begins(&p.w, was.0);
            assert_eq!(now, was.1, "{path}: in the whole width or out of it");
        }
        // Wider, by key and with the pointer.
        p.w.rt.update(|_, tx| tx.focus(DIVIDER, true));
        p.w.waits(0.1);
        for key in [Key::Left, Key::Left, Key::Right, Key::Enter] {
            presses(&mut p.w, key, false, false);
            let now = begins(&p.w, was.0);
            assert_eq!(now, was.1, "{path}: after the divider moved");
        }
    }
}

#[test]
fn long_lines_and_the_changes_are_where_they_were_left_too() {
    let mut p = Place::new(WIDE);
    p.write(
        "src/wide.rs",
        &format!("{}\n", "word ".repeat(200)).repeat(50),
    );
    for own in adds("/b.rs", &paragraphs()) {
        p.w.happens(own);
    }
    p.opens("src/wide.rs", None);
    let (x, y) = p.w.rt.find(BODY).unwrap();
    p.w.rt.wheel_xy(x, y, -400.0, 0.0);
    p.w.waits(0.5);
    let left = |w: &Window| element(w, "code").rect[0];
    let was = left(&p.w);
    p.w.rt.update(|app, tx| app.choose_tab(None, tx));
    p.w.waits(0.2);
    // The same for the changes, whose lines are wrapped.
    let rows = |w: &Window| {
        let (all, panel) = (w.rt.elements(), element(w, LINES).rect);
        let mut rows = all.iter().filter(|own| own.path.contains("/scroll/rows/"));
        let row = rows.find(|own| own.rect[1] >= panel[1]).unwrap();
        (row.path.clone(), row.rect[1])
    };
    let (x, y) = p.w.rt.find(LINES).unwrap();
    p.w.rt.wheel(x, y, -3_000.0);
    p.w.waits(0.5);
    let row = rows(&p.w);
    presses(&mut p.w, Key::Tab, true, false);
    p.settles();
    assert_eq!(left(&p.w), was);
    presses(&mut p.w, Key::Tab, true, true);
    p.w.waits(0.2);
    assert_eq!(rows(&p.w), row);
}

#[test]
fn what_is_read_stays_where_it_is_when_the_file_changes() {
    for path in ["src/long.rs", "plan.md"] {
        let mut p = Place::new(WIDE);
        let text = match path {
            "plan.md" => paragraphs(),
            _ => numbered(1..=400),
        };
        let lines: Vec<_> = text.lines().collect();
        p.write(path, &text);
        p.opens(path, Some((150, 151)));
        scrolls(&mut p.w, 300.0);
        p.w.rt.update(|app, tx| app.enter_beside(tx));
        p.w.waits(0.1);
        p.w.key(Key::Down);
        let (was, keys) = (top(&p.w), focused(&p.w));
        let keys: u32 = keys.strip_prefix("cl").unwrap().parse().unwrap();
        let reads = |p: &Place| {
            let front = p.w.rt.state.beside.front().unwrap().number;
            let text = p.w.rt.state.sheet(front);
            let marked = text
                .selection()
                .map(|own| text.line(own.start).unwrap().to_owned());
            (text.line(top(&p.w).0).unwrap().to_owned(), marked)
        };
        let read = reads(&p);
        assert_eq!(read.1.as_deref(), Some(lines[149]), "{path}");
        // Lines come before it and after it, some go, and all are there again.
        let more = [&["new"; 40][..], &lines[..200], &["new"], &lines[200..]].concat();
        let fewer = [&lines[30..200], &lines[290..]].concat();
        for (now, by) in [(more, 40), (fewer, -30), (lines.clone(), 0)] {
            p.write(path, &(now.join("\n") + "\n"));
            p.w.happens(done());
            p.settles();
            assert_eq!(reads(&p), read, "{path}: {by} lines before it");
            assert_eq!(
                top(&p.w),
                (was.0.strict_add_signed(by), was.1),
                "{path}: {by}"
            );
            // The keys stay on their line.
            let line = line_key(keys.strict_add_signed(by));
            assert_eq!(focused(&p.w), line, "{path}: {by}");
        }
        // The lines that were marked are gone, and none is for them.
        p.write(path, &(lines[160..].join("\n") + "\n"));
        p.w.happens(done());
        p.settles();
        assert_eq!(reads(&p).1, None, "{path}");
    }
}

#[test]
fn a_place_is_kept_in_large_letters_too() {
    let mut p = Place::new(WIDE);
    p.write("plan.md", &paragraphs());
    p.w.rt.update(|app, _| app.prefs.zoom = 150);
    p.opens("plan.md", None);
    scrolls(&mut p.w, 3_000.0);
    let (line, at) = top(&p.w);
    assert!(line > 10 && at > 0, "{line} at {at}");
    p.w.chord('d', true);
    p.w.waits(0.2);
    assert_eq!(begins(&p.w, line), at);
}

// ---- what opens a tab ----------------------------------------------------------------------

/// The links in the answers, by what is written there.
fn links(w: &Window) -> Vec<String> {
    let all = w.rt.elements();
    let links = all.iter().filter(|own| own.role == "link");
    links.filter_map(|own| own.label.clone()).collect()
}

impl Place {
    /// The model answers this, and the turn is over.
    fn answers(&mut self, text: &str) {
        self.w.happens(Event::TurnStarted);
        self.w.happens(Event::Answer(text.into()));
        self.w.happens(done());
        for _ in 0..400 {
            self.w.waits(0.02);
            if self.w.rt.state.files.known() && self.w.rt.state.has_names() {
                return self.w.waits(0.2);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the files are still listed");
    }

    fn fault(&self) -> Option<String> {
        match &self.w.rt.state.beside.front()?.holds {
            Holds::File(own) => own.fault.clone(),
            Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => None,
        }
    }
}

#[test]
fn a_file_that_an_answer_names_is_a_click_away() {
    let mut p = Place::new(WIDE);
    p.answers(
        "See `src/long.txt:120-122`, `long.txt`, `mod.rs`, `src/none.rs`, `cargo test` \
         and [the notes](README.md#L1).",
    );
    // One that could be several files is none, and neither is what is not there.
    assert_eq!(
        links(&p.w),
        ["src/long.txt:120-122", "long.txt", "the notes"]
    );
    p.w.rt.click_by_role("link", "src/long.txt:120-122");
    p.settles();
    assert_eq!(p.tabs(), ["changes", "[long.txt]"]);
    assert!(p.w.reads("line 120\n") || p.w.reads("line 120"));
    assert!(!p.w.has("cl1"));
    // With the pointer in hand the keys stay where they were. By key they go along, to that line.
    p.w.types("x");
    assert_eq!(p.w.written(), "x");
    p.w.rt.focus_by_role("link", "src/long.txt:120-122");
    p.w.key(Key::Enter);
    p.settles();
    assert_eq!(focused(&p.w), "cl120");
    p.w.rt.click_by_role("link", "the notes");
    p.settles();
    assert_eq!(p.tabs(), ["changes", "long.txt", "[README.md]"]);
    // It asks about no program and opens none.
    assert!(p.w.rt.state.dialog.is_none() && p.w.told().is_empty());
}

#[test]
fn what_was_answered_before_names_files_while_a_turn_runs() {
    let mut p = Place::new(WIDE);
    p.w.happens(Event::TurnStarted);
    p.w.happens(Event::Answer("See `src/a.rs`.".into()));
    p.w.happens(starts("a", "make"));
    for _ in 0..200 {
        p.w.waits(0.02);
        std::thread::sleep(Duration::from_millis(5));
        if !links(&p.w).is_empty() {
            break;
        }
    }
    assert_eq!(links(&p.w), ["src/a.rs"]);
}

#[test]
fn an_answer_learns_of_a_file_that_a_turn_made() {
    let mut p = Place::new(WIDE);
    p.answers("It will be in `src/new.rs`.");
    assert!(links(&p.w).is_empty());
    p.w.happens(Event::TurnStarted);
    p.write("src/new.rs", "fn new() {}\n");
    for event in adds("/src/new.rs", "fn new() {}\n") {
        p.w.happens(event);
    }
    p.answers("It is there.");
    for _ in 0..100 {
        p.w.waits(0.05);
        std::thread::sleep(Duration::from_millis(5));
        if !links(&p.w).is_empty() {
            break;
        }
    }
    assert_eq!(links(&p.w), ["src/new.rs"]);
}

#[test]
fn a_link_opens_nothing_outside_of_the_folder_and_no_program() {
    let mut p = Place::new(WIDE);
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().canonicalize().unwrap().join("secret");
    std::fs::write(&secret, "s3cret").unwrap();
    std::os::unix::fs::symlink(&secret, p.folder.path().join("link.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), p.folder.path().join("away")).unwrap();
    let absolute = secret.to_str().unwrap().to_owned();
    for url in [
        "link.txt",
        "away/secret",
        "../secret",
        "src/../../secret",
        "/etc/passwd",
        "file:///etc/passwd",
        &absolute,
        &format!("file://{absolute}"),
        "src",
        ".",
        "/dev/zero",
    ] {
        let own = url.to_owned();
        p.w.rt
            .update(move |app, tx| session_view::TimelineHost::open_link(app, &own, tx));
        p.settles();
        assert!(p.fault().is_some(), "{url} was opened");
        assert!(!p.w.reads("s3cret") && !p.w.reads("root:"), "{url}");
        assert!(
            p.w.reads(&p.fault().unwrap()),
            "nobody sees why {url} is not"
        );
    }
    // What is no file does nothing at all, and the web is asked about.
    let tabs = p.tabs();
    for url in [
        "javascript:alert(1)",
        "vscode://file/a",
        "mailto:a@b.c",
        "#top",
        "",
    ] {
        p.w.rt
            .update(move |app, tx| session_view::TimelineHost::open_link(app, url, tx));
        p.w.waits(0.1);
        assert_eq!(p.tabs(), tabs, "{url}");
        assert!(p.w.rt.state.dialog.is_none(), "{url}");
    }
    let web = "https://example.com/a.rs";
    p.w.rt
        .update(move |app, tx| session_view::TimelineHost::open_link(app, web, tx));
    assert!(p.w.rt.state.dialog == Some(Dialog::Link(web.into())));
    assert_eq!(p.tabs(), tabs);
}

#[test]
fn a_file_that_cannot_be_shown_says_why_and_comes_once_it_can() {
    let mut p = Place::new(WIDE);
    p.w.rt.update(|app, tx| app.write(tx));
    p.write("b.bin", "a\0b");
    p.write("big.txt", &"x".repeat((2 << 20) + 1));
    for (path, why) in [
        ("none.rs", "There is no such file."),
        ("b.bin", "This file isn't text."),
        (
            "big.txt",
            "This file has 2.1 MB. Files of up to 2 MB are shown here.",
        ),
    ] {
        p.opens(path, None);
        assert_eq!(p.fault().as_deref(), Some(why));
        assert!(p.w.reads(why), "{why}");
    }
    p.write("empty.txt", "");
    p.opens("empty.txt", None);
    assert!(p.w.reads("This file is empty."));
    // The keys are in there also while there is no line, and Escape is no stop of the turn.
    p.w.happens(Event::TurnStarted);
    p.opens("none.rs", Some((2, 2)));
    p.w.rt.update(|app, tx| app.enter_beside(tx));
    p.w.waits(0.1);
    assert_eq!(focused(&p.w), BODY);
    p.write("none.rs", "one\ntwo\n");
    p.w.happens(Event::TurnEnded {
        end: skel_events::End::Done,
        unread: vec![],
    });
    p.settles();
    assert_eq!(p.fault(), None);
    assert!(p.w.reads("two"));
    // It goes to the line that was asked for as soon as that is there.
    assert_eq!(focused(&p.w), "cl2");
    p.w.key(Key::Escape);
    assert!(p.w.rt.state.edit.focused && p.w.told().is_empty());
    // It can go too.
    std::fs::remove_file(p.folder.path().join("none.rs")).unwrap();
    p.w.rt.update(|app, tx| on_focus(app, true, tx));
    p.settles();
    assert_eq!(p.fault().as_deref(), Some("There is no such file."));
    p.write("none.rs", "one\ntwo\n");
    p.w.rt.update(|app, tx| on_focus(app, true, tx));
    p.settles();
    assert!(p.fault().is_none() && p.w.reads("two"));
}

#[test]
fn a_step_that_names_a_file_opens_it() {
    let mut p = Place::new(WIDE);
    p.w.rt.update(|app, _| app.unfolded = true);
    let root = p.w.rt.state.talk.as_ref().unwrap().session.cwd.clone();
    let within = |path: &str| root.join(path).to_str().unwrap().to_owned();
    let read = |path: String, offset, limit| Tool::Read {
        path,
        offset,
        limit,
    };
    p.w.happens(Event::TurnStarted);
    for (id, tool, finish) in [
        (
            "whole",
            read("src/a.rs".into(), None, None),
            Finish::Read("1 line".into()),
        ),
        (
            "part",
            read(within("src/long.txt"), Some(100), Some(40)),
            Finish::Read("40 lines".into()),
        ),
        (
            "away",
            read("/etc/hosts".into(), None, None),
            Finish::Read("9 lines".into()),
        ),
        (
            "image",
            read("a.png".into(), None, None),
            Finish::Read("image, 3 KB".into()),
        ),
        (
            "none",
            read("b.rs".into(), None, None),
            Finish::Failed("no such file".into()),
        ),
    ] {
        p.w.happens(Event::Started {
            id: id.into(),
            tool,
        });
        p.w.happens(Event::Finished {
            id: id.into(),
            finish,
        });
    }
    let [starts, ends] = adds(&within("src/new.rs"), "fn new() {}\n");
    p.write("src/new.rs", "fn new() {}\n");
    p.w.happens(starts);
    p.w.happens(ends);
    p.w.happens(done());
    p.w.waits(0.5);
    // Each has a button, unless nothing would come of it.
    let has = |p: &Place, id: &str| p.w.has(&format!("opens-{id}"));
    assert!(has(&p, "whole") && has(&p, "part"));
    for id in ["away", "image", "none"] {
        assert!(!has(&p, id), "{id}");
    }
    p.w.click("opens-part");
    p.settles();
    assert_eq!(p.tabs(), ["changes", "[long.txt]"]);
    let front = p.w.rt.state.beside.front().unwrap().number;
    let marked = p.w.rt.state.sheet(front).selection().unwrap();
    assert_eq!((marked.start, marked.end), (100, 139));
    let all = p.w.rt.elements();
    let changed = all
        .iter()
        .filter(|own| own.label.as_deref() == Some("Open new.rs on the right"));
    let changed: Vec<_> = changed.filter_map(|own| own.key.clone()).collect();
    // In the card of the step, and in what the turn changed.
    assert_eq!(changed.len(), 2, "{changed:?}");
    for key in changed {
        p.w.click(&key);
        p.settles();
        assert_eq!(p.tabs(), ["changes", "long.txt", "[new.rs]"]);
        assert_eq!(p.fault(), None);
        presses(&mut p.w, Key::Tab, true, true);
    }
}

#[test]
fn lines_are_wrapped_where_that_is_asked_for() {
    let mut p = Place::new(WIDE);
    p.write("src/long.rs", &paragraphs());
    p.write("src/b.rs", &paragraphs());
    p.write("plan.md", &paragraphs());
    p.opens("src/long.rs", None);
    let wraps = |p: &Place| {
        let front = p.w.rt.state.beside.front().unwrap().number;
        p.w.rt.state.sheet(front).wrap()
    };
    assert!(!wraps(&p));
    scrolls(&mut p.w, 2_400.0);
    let (line, at) = top(&p.w);
    p.w.click("beside-wrap");
    p.w.waits(0.2);
    assert!(wraps(&p));
    assert_eq!(begins(&p.w, line), at);
    // The next one of its kind is as they want it, and prose is as it was.
    p.opens("src/b.rs", None);
    assert!(wraps(&p));
    p.opens("plan.md", None);
    assert!(wraps(&p));
    p.w.click("beside-wrap");
    p.w.waits(0.2);
    assert!(!wraps(&p));
    // It opens at a line that has long ones before it, wrapped or not.
    p.w.click("beside-wrap");
    for path in ["plan.md", "src/b.rs"] {
        p.opens(path, Some((251, 251)));
        let at = begins(&p.w, 251);
        assert!((0..150).contains(&at), "{path}: {at}");
    }
}

// ---- what a command prints -----------------------------------------------------------------

fn starts(id: &str, command: &str) -> Event {
    Event::Started {
        id: id.into(),
        tool: Tool::Run {
            command: command.into(),
        },
    }
}

fn prints(id: &str, text: &str) -> Event {
    Event::Output {
        id: id.into(),
        text: text.into(),
    }
}

fn ends(id: &str, code: i32, output: &str) -> Event {
    Event::Finished {
        id: id.into(),
        finish: Finish::Ran {
            code,
            output: output.into(),
            millis: 1,
        },
    }
}

/// What the output in front says, and how it ended.
fn printed(w: &Window) -> (String, Option<String>) {
    match &w.rt.state.beside.front().unwrap().holds {
        Holds::Output(own) => (own.text.log.plain_text(), own.how.clone()),
        Holds::File(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => {
            panic!("no output")
        }
    }
}

/// Whether the output in front shows this line now.
fn shows(w: &Window, line: &str) -> bool {
    let body = element(w, BODY).path;
    let all = w.rt.elements();
    let mut lines = all.iter().filter(|own| own.path.starts_with(&body));
    lines.any(|own| own.text.as_deref() == Some(line))
}

/// How far the output in front is from its end, in points.
fn from_end(w: &mut Window) -> f32 {
    let scrolls = w.rt.state.beside.front().unwrap().scrolls();
    let (send, read) = mpsc::channel();
    w.rt.update(move |_: &mut App, tx| {
        tx.read_scroll_offset(scrolls, move |_: &mut App, pos, _| {
            let pos = pos.unwrap();
            send.send(pos.max[1] - pos.offset[1]).unwrap();
        });
    });
    w.waits(0.05);
    read.try_recv().unwrap()
}

#[test]
fn an_output_is_followed_while_the_command_runs() {
    let mut w = Window::live();
    // A click by name would put everything to its end first, which nobody's does.
    let leaves = |w: &mut Window| presses(w, Key::Tab, true, true);
    w.rt.update(|app, _| app.unfolded = true);
    w.happens(starts("a", "make\tall"));
    // It can be opened before it printed anything.
    w.waits(0.5);
    w.click("opens-a");
    assert_eq!(tabs(&w), ["changes", "[make all]"]);
    assert_eq!(printed(&w), (String::new(), None));
    assert!(w.reads("running"));
    let mut all = String::new();
    for line in 1..=300 {
        let line = format!("\x1b[32mok\x1b[0m line {line}\r\n");
        all.push_str(&line);
        w.happens(prints("a", &line));
    }
    w.waits(0.3);
    assert!(printed(&w).0.ends_with("ok line 299\nok line 300\n"));
    assert!(shows(&w, "ok line 300") && !shows(&w, "ok line 1"));
    assert!(from_end(&mut w) < 1.0);
    // Whoever reads further up stays there, also when more comes.
    let (x, y) = w.rt.find(BODY).unwrap();
    w.rt.wheel(x, y, 1_000.0);
    w.waits(0.5);
    let far = from_end(&mut w);
    assert!(far > 900.0);
    let seen = shows(&w, "ok line 270");
    w.happens(prints("a", "more\n"));
    all.push_str("more\n");
    w.waits(0.3);
    assert!(from_end(&mut w) > far);
    assert_eq!(shows(&w, "ok line 270"), seen);
    // Behind another tab too. It comes back to where that was.
    leaves(&mut w);
    assert_eq!(tabs(&w)[0], "[changes]");
    w.happens(prints("a", "and more\n"));
    all.push_str("and more\n");
    presses(&mut w, Key::Tab, true, false);
    w.waits(0.3);
    assert!(from_end(&mut w) > far && shows(&w, "ok line 270") == seen);
    // From the end it is followed again, and also after it was behind another one.
    w.key(Key::End);
    w.waits(0.3);
    assert!(from_end(&mut w) < 1.0);
    leaves(&mut w);
    assert_eq!(tabs(&w)[0], "[changes]");
    w.happens(prints("a", &"late\n".repeat(100)));
    all.push_str(&"late\n".repeat(100));
    presses(&mut w, Key::Tab, true, false);
    w.waits(0.3);
    assert!(from_end(&mut w) < 1.0);
    // The end has all of it, and how it went.
    w.happens(ends("a", 2, &all));
    w.waits(0.3);
    let (text, how) = printed(&w);
    assert!(text.starts_with("ok line 1\nok line 2\n") && text.ends_with("late\n"));
    assert!(!text.contains('\x1b') && !text.contains("\\u"));
    assert_eq!(how.as_deref(), Some("exit 2"));
    assert!(w.reads("exit 2") && !w.reads("running"));
    assert!(from_end(&mut w) < 1.0);
}

#[test]
fn a_command_in_the_background_is_followed_too() {
    let mut w = Window::live();
    w.happens(starts("a", "serve"));
    w.happens(prints("a", "ready\n"));
    w.happens(Event::Background { id: "a".into() });
    w.happens(done());
    // The transcript says no more of it than that it goes on.
    w.rt.update(|app, tx| app.open_output("a", tx));
    w.waits(0.2);
    assert_eq!(printed(&w), ("ready\n".into(), None));
    w.happens(prints("a", "asked\n"));
    assert_eq!(printed(&w), ("ready\nasked\n".into(), None));
    w.happens(ends("a", 0, "ready\nasked\nbye\n"));
    let all = ("ready\nasked\nbye\n".into(), Some("exit 0".into()));
    assert_eq!(printed(&w), all);
}

#[test]
fn an_output_stays_where_it_is_read_when_the_command_ends() {
    let mut w = Window::live();
    w.happens(starts("a", "make"));
    w.happens(prints("a", &paragraphs()));
    w.rt.update(|app, tx| app.open_output("a", tx));
    w.waits(0.3);
    let (x, y) = w.rt.find(BODY).unwrap();
    w.rt.wheel(x, y, 5_000.0);
    w.waits(0.5);
    let read = |w: &Window| {
        let (all, body) = (w.rt.elements(), element(w, BODY));
        let mut rows = all.iter().filter(|own| own.path.starts_with(&body.path));
        let row = rows.find(|own| own.text.is_some() && own.rect[1] >= body.rect[1]);
        row.map(|own| (own.text.clone(), own.rect[1])).unwrap()
    };
    let was = read(&w);
    w.happens(ends("a", 0, &paragraphs()));
    w.waits(0.3);
    assert_eq!(read(&w), was);
    assert_eq!(printed(&w).1.as_deref(), Some("exit 0"));
}

#[test]
fn an_output_is_read_and_copied_by_key() {
    let mut w = Window::live();
    w.happens(starts("a", "seq 200"));
    w.happens(ends("a", 0, &numbered(1..=200)));
    w.happens(starts("b", "true"));
    w.happens(ends("b", 0, ""));
    // The last command printed nothing, which it says.
    w.types("/output");
    w.key(Key::Enter);
    assert_eq!(tabs(&w), ["changes", "[true]"]);
    assert_eq!(focused(&w), BODY);
    w.rt.update(|app, tx| app.open_output("a", tx));
    w.waits(0.3);
    assert_eq!(tabs(&w), ["changes", "true", "[seq 200]"]);
    assert!(shows(&w, "line 200"));
    w.rt.update(|app, tx| app.enter_beside(tx));
    w.waits(0.1);
    assert_eq!(focused(&w), BODY);
    w.key(Key::Home);
    w.waits(0.2);
    assert!(shows(&w, "line 1") && !shows(&w, "line 200"));
    let far = from_end(&mut w);
    w.key(Key::Down);
    w.waits(0.2);
    assert_eq!(from_end(&mut w), far - ROWS);
    w.key(Key::PageDown);
    w.waits(0.2);
    assert!(from_end(&mut w) < far - 400.0);
    w.key(Key::PageUp);
    w.key(Key::Up);
    w.waits(0.2);
    assert_eq!(from_end(&mut w), far);
    w.click("beside-copy");
    let copied = w.rt.take_copy_request();
    assert_eq!(copied.as_deref(), Some(&*numbered(1..=200)));
    // Of a call that is none there is nothing to open.
    w.rt.update(|app, tx| app.open_output("c", tx));
    assert_eq!(tabs(&w).len(), 3);
    w.key(Key::Escape);
    assert!(w.rt.state.edit.focused && w.told().is_empty());
}

#[test]
fn an_output_draws_none_of_what_a_program_hides() {
    let mut w = Window::live();
    w.happens(starts("a", "cat \u{202e}x"));
    w.happens(ends(
        "a",
        0,
        "a\x1b[8mb\x1b[0mc\u{202e}d\n\x1b]8;;http://x\x07link\x1b]8;;\x07\n",
    ));
    w.rt.update(|app, tx| app.open_last_output(tx));
    w.waits(0.3);
    let (text, _) = printed(&w);
    assert!(
        !text
            .chars()
            .any(|own| own != '\n' && skel_events::unprintable(own)),
        "{text:?}"
    );
    assert!(w.reads("abc"));
    assert!(tabs(&w)[1].is_ascii(), "{:?}", tabs(&w));
}

// ---- its session ---------------------------------------------------------------------------

#[test]
fn tabs_go_aside_with_their_session_and_are_closed_with_it() {
    let mut p = Place::new(WIDE);
    p.write("src/long.rs", &numbered(1..=400));
    p.w.happens(Event::TurnStarted);
    p.w.happens(starts("a", "make"));
    p.w.rt.update(|app, tx| app.open_output("a", tx));
    p.opens("src/long.rs", None);
    scrolls(&mut p.w, 2_400.0);
    let was = top(&p.w);
    p.w.chord('d', true);
    let own = p.tabs();
    // Another session has none of it, and none of its width.
    p.w.click("new-session");
    assert!(p.w.rt.state.talk.is_none() && !p.w.has("changes-panel"));
    let (engine, _asked, says) = Engine::pretend();
    p.w.rt.update(move |app, _| app.engine = Some(engine));
    let other = Session {
        thread_id: "two".into(),
        ..session()
    };
    let opened = Down::Opened {
        run: Run("two".into()),
        session: Box::new(other),
    };
    says.send(Word::Says(opened)).unwrap();
    p.w.waits(0.1);
    says.send(Word::Says(Down::Event(Event::Heard("other".into()))))
        .unwrap();
    p.w.waits(0.1);
    p.w.chord('d', false);
    assert_eq!(p.tabs(), ["[changes]"]);
    assert!(!p.w.rt.state.covered());
    // The first goes on aside: its command ends, and its file is another one.
    p.w.happens(prints("a", "half"));
    p.w.happens(ends("a", 0, "\x1b[1mdone\x1b[0m"));
    p.write("src/long.rs", &format!("new\n{}", numbered(1..=400)));
    p.w.happens(done());
    p.w.click("saved-t");
    p.settles();
    assert_eq!(p.tabs(), own);
    assert!(p.w.rt.state.covered(), "it was in the whole width");
    assert_eq!(top(&p.w), (was.0 + 1, was.1));
    presses(&mut p.w, Key::Tab, true, true);
    assert_eq!(printed(&p.w), ("done".into(), Some("exit 0".into())));
    // With the session its tabs are gone.
    p.w.rt.update(|app, _| app.close());
    assert!(p.w.rt.state.beside.tabs().is_empty() && !p.w.rt.state.beside.whole);
}

#[test]
fn all_of_it_has_names_and_room() {
    for size in [WIDE, NARROW] {
        for dark in [false, true] {
            let mut p = Place::new(size);
            p.w.rt.set_system_dark(dark);
            p.w.happens(Event::TurnStarted);
            p.w.happens(starts("a", "make"));
            p.w.happens(prints("a", &numbered(1..=100)));
            p.opens("src/a.rs", None);
            p.opens("none.rs", None);
            p.w.rt.update(|app, tx| app.open_output("a", tx));
            for at in 0..=3 {
                presses(&mut p.w, Key::Tab, true, false);
                p.settles();
                for whole in [false, true] {
                    p.w.rt.update(move |app, _| app.beside.whole = whole);
                    p.w.waits(0.2);
                    let mut found = p.w.rt.a11y_audit();
                    // The rows of the transcript are OpenCode's, and Rune closes a tab with a
                    // button of 20 points. A key does that too. Of the first tab it takes the place
                    // off the size.
                    let theirs = ["turn-heading", "copy-message_000001", "t-changes"];
                    let small = "hit target 20.0x20.0 pt is smaller than 24x24 pt";
                    found.retain(|own| match own.key.as_deref() {
                        None => own.detail != small,
                        Some(key) => !theirs.contains(&key),
                    });
                    assert!(found.is_empty(), "{size:?} {dark} {at} {whole}: {found:#?}");
                    let panel = element(&p.w, "changes-panel").rect;
                    let close = element(&p.w, "changes-close").rect;
                    assert!(close[0] + close[2] <= panel[0] + panel[2]);
                }
            }
        }
    }
}

/// The first changed line that begins in sight.
fn first_row(w: &Window) -> String {
    let (all, view) = (w.rt.elements(), element(w, "changes-view").rect);
    let rows = all.iter().filter_map(|own| {
        let row = own.path.split("/scroll/rows/").nth(1)?;
        let line = row.contains(".n") && !row.contains('/');
        (line && own.rect[1] >= view[1] - 0.5).then(|| (own.rect[1], row.to_owned()))
    });
    rows.min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
}

fn scrolls_changes(w: &mut Window, by: f32) {
    let (x, y) = w.rt.find(LINES).unwrap();
    w.rt.wheel(x, y, -by);
    w.waits(0.5);
}

/// Prose, with a paragraph of up to 200 words in each line.
fn long_paragraphs() -> String {
    let line = |line: usize| format!("{line} {}\n", "word ".repeat(100 + line * 7 % 100));
    (1..=300).map(line).collect()
}

/// The place is a block of 18 lines and points in it, which says nothing at another width.
#[test]
fn a_wrapped_file_is_where_it_was_left_at_another_width() {
    for line in [32, 50, 70] {
        let mut p = Place::new((1100.0, 760.0));
        for own in adds("/b.rs", &numbered(1..=40)) {
            p.w.happens(own);
        }
        p.write("plan.md", &long_paragraphs());
        p.opens("plan.md", Some((line + 2, line + 2)));
        p.w.waits(0.3);
        let was = top(&p.w);
        assert_eq!(was.0, line);
        // To the changes, to the whole width there, and back.
        p.w.chord('d', false);
        p.w.waits(0.2);
        p.w.chord('d', true);
        p.w.waits(0.2);
        presses(&mut p.w, Key::Tab, true, true);
        p.settles();
        p.w.waits(0.3);
        assert_eq!(top(&p.w), was);
    }
}

/// Whatever says `leave_tab` where nothing is left keeps an old place, and that is where the changes
/// are when they come back.
#[test]
fn the_changes_are_where_they_were_left_and_not_where_they_once_were() {
    for way in ["message", "palette", "find", "question"] {
        let mut p = Place::new(WIDE);
        for own in adds("/b.rs", &numbered(1..=400)) {
            p.w.happens(own);
        }
        p.w.rt.update(|app, tx| app.choose_tab(None, tx));
        p.w.waits(0.2);
        scrolls_changes(&mut p.w, 1_000.0);
        match way {
            "message" => p.w.chord('l', false),
            "palette" => {
                p.w.chord('k', false);
                p.w.waits(0.2);
                p.w.types("show all steps");
                p.w.key(Key::Enter);
            }
            "find" => {
                p.w.chord('f', false);
                p.w.waits(0.2);
                p.w.key(Key::Escape);
            }
            _ => {
                p.w.happens(Event::TurnStarted);
                p.w.happens(ask(1, "ls", &[]));
                p.w.happens(Event::Withdrawn { id: 1 });
            }
        }
        p.w.waits(0.3);
        // They read on, look at a file, and come back.
        scrolls_changes(&mut p.w, 3_000.0);
        let was = first_row(&p.w);
        p.opens("src/a.rs", None);
        presses(&mut p.w, Key::Tab, true, true);
        p.w.waits(0.3);
        assert_eq!(first_row(&p.w), was, "{way}");
    }
}

/// In a narrow window a jump and a comment close the right side without keeping where it was.
#[test]
fn a_file_is_where_it_was_after_a_jump_in_a_narrow_window() {
    for key in ['[', '/'] {
        let mut p = Place::new(NARROW);
        p.answers("Done in `src/a.rs`.");
        p.opens("src/long.txt", None);
        scrolls(&mut p.w, 3_000.0);
        let was = top(&p.w);
        assert!(was.0 > 40, "{was:?}");
        p.w.chord(key, false);
        p.w.waits(0.3);
        assert!(!p.w.rt.state.changes);
        presses(&mut p.w, Key::Tab, true, false);
        p.settles();
        assert_eq!(top(&p.w), was, "Ctrl+{key}");
    }
}

/// Only the key and the button for the whole width hold the line that is read. Whatever else ends it
/// has the lines wrapped anew without that.
#[test]
fn a_wrapped_file_stays_where_it_is_read_when_something_else_ends_the_whole_width() {
    for way in ["message", "jump", "comment", "find", "question"] {
        let mut p = Place::new(WIDE);
        p.write("plan.md", &long_paragraphs());
        p.answers("Done in `src/a.rs`.");
        p.opens("plan.md", None);
        p.w.chord('d', true);
        p.w.waits(0.2);
        scrolls(&mut p.w, 10_000.0);
        let was = top(&p.w);
        match way {
            "message" => p.w.chord('l', false),
            "jump" => p.w.chord('[', false),
            "comment" => p.w.chord('/', false),
            "find" => p.w.chord('f', false),
            _ => {
                p.w.happens(Event::TurnStarted);
                p.w.happens(ask(1, "ls", &[]));
            }
        }
        p.w.waits(0.3);
        assert!(!p.w.rt.state.covered(), "{way}");
        assert_eq!(begins(&p.w, was.0), was.1, "{way}");
    }
}
