//! The changes of a session beside it, in a window whose engine says what the test wants.

use skel_events::window::Apart;
use skel_events::window::Brought;
use skel_events::window::Compared;
use skel_events::window::GitState;

use super::*;

const SCROLL: &str = "changes-view/scroll-scroll-area/scroll";

/// A new file with these lines.
fn added(path: &str, lines: &[String]) -> Change {
    Change {
        path: path.into(),
        moved_to: None,
        edit: Edit::Added(lines.iter().map(|own| format!("{own}\n")).collect()),
    }
}

/// `count` lines, each with `tag` in it.
fn lines(tag: &str, count: usize) -> Vec<String> {
    (0..count).map(|at| format!("{tag} line {at}")).collect()
}

fn long(path: &str, tag: &str) -> Change {
    added(path, &lines(tag, 80))
}

fn compared(changes: &[Change]) -> Compared {
    Compared {
        changes: changes.to_vec(),
        ..Compared::default()
    }
}

fn apart(digest: &str, changes: &[Change]) -> Compared {
    Compared {
        apart: Some(Apart {
            into: "/home/you/parser".into(),
            branch: Some("main".into()),
            digest: digest.into(),
            files: changes.len(),
            blocked: None,
        }),
        ..compared(changes)
    }
}

impl Window {
    /// One that shows what the engine compared.
    fn reviews(changes: &[Change]) -> Self {
        let mut own = Self::live();
        own.compares(compared(changes));
        own.rt.update(|app, tx| app.toggle_changes(tx));
        own.waits(0.3);
        own.answers(compared(changes));
        own
    }

    fn compares(&mut self, own: Compared) {
        self.hears(Down::Compared(own));
        self.waits(0.1);
    }

    /// Answers until the engine is asked nothing more.
    fn answers(&mut self, own: Compared) {
        while self.questions() > 0 {
            self.compares(own.clone());
        }
    }

    /// How often the engine was asked to compare since the last time. No request may be lost by that.
    fn questions(&self) -> usize {
        let own = self.asked.try_iter().map(|up| match up {
            Up::Compare { run } => assert_eq!(run, Run("r".into())),
            other => panic!("{other:?}"),
        });
        own.count()
    }

    fn scrolls(&mut self, down: f32) {
        self.rt
            .update(move |_, tx| tx.scroll_to_instant(SCROLL, 0.0, down));
        self.waits(0.2);
    }

    /// How far down in the window some text begins.
    fn at(&self, words: &str) -> Option<f32> {
        let all = self.rt.elements();
        let own = all.iter().find(|own| own.text.as_deref() == Some(words));
        own.map(|own| own.rect[1])
    }

    /// The same from the top of the view of the lines.
    fn under(&self, words: &str) -> Option<f32> {
        let all = self.rt.elements();
        let view = all
            .iter()
            .find(|own| own.key.as_deref() == Some("changes-view"))?;
        Some(self.at(words)? - view.rect[1])
    }

    /// The name on top of the lines, of the file that they are in.
    fn on_top(&self) -> Option<String> {
        let all = self.rt.elements();
        let name = "changes-view/sticky/inner/file-header/title/name";
        let own = all.iter().find(|own| own.path.ends_with(name));
        own.and_then(|own| own.text.clone())
    }

    fn files(&self) -> Vec<&str> {
        let talk = self.rt.state.talk.as_ref().unwrap();
        talk.review.names().collect()
    }

    fn folded(&self) -> Vec<&str> {
        let shown = &self.rt.state.changes_shown.state;
        let all = self.files().into_iter().enumerate();
        all.filter(|(at, _)| shown.collapsed(*at))
            .map(|(_, own)| own)
            .collect()
    }

    fn line(&self) -> Option<(usize, u32)> {
        let own = self.rt.state.changes_shown.state.cursor()?;
        Some((own.file, own.at.line))
    }

    fn progress(&self) -> (usize, usize) {
        let talk = self.rt.state.talk.as_ref().unwrap();
        talk.review.sheet.progress()
    }

    pub fn sees(&mut self, name: &'static str) {
        self.rt.update(move |app, tx| {
            app.see(name, tx);
        });
        self.waits(0.1);
    }

    /// What the button in the header says, if it is there.
    fn button(&self) -> String {
        let all = self.rt.elements();
        let mut own = all
            .iter()
            .filter(|own| own.path.contains("/header/changes-button/"));
        own.find_map(|own| own.text.clone()).unwrap_or_default()
    }

    fn said(&mut self) -> String {
        let own = self.rt.take_announcements().into_iter();
        own.map(|own| own.0).collect::<Vec<_>>().join(" / ")
    }
}

#[test]
fn the_engine_is_asked_once_at_a_time() {
    let mut w = Window::live();
    assert_eq!(w.questions(), 1, "when it opened");
    // Whatever happens until it has answered is one more question.
    w.rt.update(|app, tx| app.toggle_changes(tx));
    for id in ["a", "b", "c"] {
        for event in changes_a_file(id) {
            w.happens(event);
        }
    }
    w.happens(done());
    assert_eq!(w.questions(), 0);
    w.compares(compared(&[]));
    assert_eq!(w.questions(), 1);
    w.compares(compared(&[]));
    assert_eq!(w.questions(), 0);
    // A step that only looks changes nothing.
    w.happens(Event::TurnStarted);
    for id in ["read", "no"] {
        w.happens(Event::Started {
            id: id.into(),
            tool: Tool::Read {
                path: "/a".into(),
                offset: None,
                limit: None,
            },
        });
        w.happens(Event::Finished {
            id: id.into(),
            finish: match id {
                "read" => Finish::Read("1 line".into()),
                _ => Finish::Declined(None),
            },
        });
    }
    assert_eq!(w.questions(), 0);
    for event in runs("x", "make", 0) {
        w.happens(event);
    }
    assert_eq!(w.questions(), 1);
    w.compares(compared(&[]));
    // Nobody looks, so it is asked once the turn is over.
    w.rt.update(|app, tx| app.toggle_changes(tx));
    for event in runs("y", "make", 0) {
        w.happens(event);
    }
    assert_eq!(w.questions(), 0);
    w.happens(done());
    assert_eq!(w.questions(), 1);
    w.compares(compared(&[]));
    // Whoever comes back to the window may have changed something elsewhere.
    w.rt.update(|app, tx| on_focus(app, true, tx));
    assert_eq!(w.questions(), 0);
    w.rt.update(|app, tx| app.toggle_changes(tx));
    assert_eq!(w.questions(), 1, "when they are shown");
    w.compares(compared(&[]));
    w.rt.update(|app, tx| on_focus(app, true, tx));
    assert_eq!(w.questions(), 1);
    // An engine that is gone is asked nothing.
    w.compares(compared(&[]));
    w.says.send(Word::Gone(None)).unwrap();
    w.waits(0.1);
    w.rt.update(|app, tx| on_focus(app, true, tx));
    assert!(w.rt.state.changes && w.has("changes-none"));
}

#[test]
fn the_files_are_listed_once_with_all_that_was_done_to_them() {
    let mut w = Window::live();
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.waits(0.3);
    assert!(w.has("changes-loading") && !w.has(FILES));
    for id in ["a", "b"] {
        for event in changes_a_file(id) {
            w.happens(event);
        }
    }
    assert!(w.has("changes-loading"), "an edit is no answer");
    let all = [
        added("/w/limit.rs", &lines("limit", 3)),
        added("/w/made by a command.txt", &lines("made", 2)),
    ];
    w.compares(Compared {
        untold: vec!["/w/logo\u{202e}.png".into()],
        ..compared(&all)
    });
    let names = [
        "w/limit.rs",
        "w/made by a command.txt",
        "w/logo\\u{202e}.png",
    ];
    assert_eq!(w.files(), names);
    assert!(w.at("limit line 2").is_some() && w.at("made line 0").is_some());
    assert!(w.reads("0 of 2 seen") && w.reads("no text, or too large"));
    assert!(w.reads("others changed in this folder"));
    // The edits are another list.
    w.rt.update(|app, tx| app.choose_scope(Scope::Edits, tx));
    w.waits(0.2);
    assert_eq!(w.files(), ["w/limit.rs", "w/limit.rs · change 2"]);
    assert!(!w.reads("others changed in this folder"));
    w.rt.update(|app, tx| app.choose_scope(Scope::Began, tx));
    w.waits(0.2);
    assert_eq!(w.files(), names);

    // Without files whose lines are told there is still something to say.
    w.compares(Compared {
        untold: vec!["/w/logo.png".into()],
        ..Compared::default()
    });
    assert!(w.has(FILES) && w.reads("None of these has lines to show."));
    // In a folder of its own nobody else works.
    w.compares(apart("1", &all));
    assert!(w.at("limit line 2").is_some() && !w.has("changes-about"));
    w.compares(compared(&[]));
    assert!(!w.has(FILES) && w.reads("Nothing differs since the session began."));
}

#[test]
fn what_is_shown_can_be_chosen_by_key() {
    let mut w = Window::live();
    for id in ["a", "b"] {
        for event in changes_a_file(id) {
            w.happens(event);
        }
    }
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.answers(compared(&[added("/w/limit.rs", &lines("x", 1))]));
    assert_eq!(w.files(), ["w/limit.rs"]);
    w.tabs_to("changes-scope");
    w.key(Key::Enter);
    w.waits(0.2);
    w.key(Key::Down);
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!(w.files().len(), 2);
    assert!(w.shows("changes-scope"));
    // It opens at the first one again.
    w.key(Key::Enter);
    w.waits(0.2);
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!(w.files().len(), 1);
    // The list of files is folded in the same way.
    w.tabs_to("changes-list");
    w.key(Key::Enter);
    assert!(!w.has(FILES));
    w.key(Key::Enter);
    assert!(w.has(FILES));
}

#[test]
fn nothing_of_the_changes_is_wider_than_their_place() {
    let long_name = format!("/w/a/deep/folder/{}.rs", "with_a_long_name_".repeat(8));
    let files = [long(&long_name, "x"), long("/w/b", "b")];
    let why = "The same files have changes there that are not committed: ".to_owned() + &long_name;
    for (width, height) in [(1100.0, 700.0), (480.0, 700.0), (420.0, 400.0)] {
        let mut w = Window::live();
        w.rt.set_viewport((width, height), 1.0);
        w.rt.update(|app, tx| app.toggle_changes(tx));
        w.waits(0.3);
        let mut own = apart("one", &files);
        own.untold = vec![format!("{long_name}.png").into()];
        own.apart.as_mut().unwrap().into = long_name.clone().into();
        for blocked in [None, Some(why.clone())] {
            own.apart.as_mut().unwrap().blocked = blocked;
            w.compares(own.clone());
            let all = w.rt.elements();
            let panel = all
                .iter()
                .find(|own| own.key.as_deref() == Some("changes-panel"));
            let [x, y, wide, high] = panel.expect("the panel").rect;
            // A row that is cut at the end of its list is under what follows. The lines are drawn by the
            // view of OpenCode.
            let inside = ["changes-view/", "changes-file-rows/"];
            for own in &all {
                let is_part = own.path.contains("/changes-panel/");
                if !is_part || inside.iter().any(|part| own.path.contains(part)) {
                    continue;
                }
                let [left, top, w, h] = own.rect;
                let fits = left >= x - 0.5 && left + w <= x + wide + 0.5;
                let fits = fits && top >= y - 0.5 && top + h <= y + high + 0.5;
                assert!(fits, "{} {:?} at {width}", own.path, own.rect);
            }
            for own in all
                .iter()
                .filter(|own| own.path.contains("changes-file-rows/"))
            {
                let [left, _, w, _] = own.rect;
                assert!(left + w <= x + wide + 0.5, "{} {:?}", own.path, own.rect);
            }
            // There is still room for the lines, and the buttons are all there.
            let lines = all.iter().find(|own| own.key.as_deref() == Some(LINES));
            assert!(
                lines.unwrap().rect[3] >= 80.0,
                "{:?} at {width}",
                lines.unwrap().rect
            );
            for key in ["changes-close", "changes-scope", "changes-list", "bring"] {
                assert!(w.has(key), "{key} at {width}");
            }
        }
    }
}

#[test]
fn where_nothing_can_be_compared_the_edits_are_there() {
    let mut w = Window::live();
    for event in changes_a_file("a") {
        w.happens(event);
    }
    w.rt.update(|app, tx| app.toggle_changes(tx));
    let fault = |why: &str| Compared {
        fault: Some(why.into()),
        ..Compared::default()
    };
    w.compares(fault("This folder is in no Git repository"));
    assert_eq!(w.files(), ["w/limit.rs"]);
    assert!(w.reads("This folder is in no Git repository. So this is each edit"));
    assert!(w.reads("Each edit"));
    // More edits come in as before.
    for event in changes_a_file("b") {
        w.happens(event);
    }
    assert_eq!(w.files().len(), 2);
    // It is tried again, and there it is.
    w.answers(fault("Git took too long."));
    assert!(w.reads("Git took too long. So this is"));
    w.rt.update(|app, tx| app.choose_scope(Scope::Began, tx));
    w.compares(compared(&[added("/w/limit.rs", &lines("x", 1))]));
    assert_eq!(w.files(), ["w/limit.rs"]);
    assert!(w.reads("Since the session began") && !w.reads("Git took too long"));
}

#[test]
fn the_button_in_the_header_counts_files() {
    let saved = Session {
        resumed: true,
        ..session()
    };
    let mut w = Window::opened(WIDE_ENOUGH, saved);
    assert!(!w.has("changes-button"));
    let own = |name: &str| added(&format!("/w/{name}"), &lines("x", 1));
    w.compares(Compared {
        untold: vec!["/w/logo.png".into()],
        ..compared(&[own("a"), own("limit.rs")])
    });
    assert_eq!(w.button(), "3 files");
    // What Skel edits from now on counts at once, and each file once.
    w.happens(Event::TurnStarted);
    for id in ["1", "2"] {
        for event in changes_a_file(id) {
            w.happens(event);
        }
    }
    assert_eq!(w.button(), "3 files");
    let changes = vec![own("new")];
    w.happens(Event::Started {
        id: "3".into(),
        tool: Tool::Patch { changes },
    });
    w.happens(Event::Finished {
        id: "3".into(),
        finish: Finish::Patched,
    });
    assert_eq!(w.button(), "4 files");
    w.happens(done());
    // It was taken back by a command, so nothing is left to count.
    w.questions();
    w.compares(compared(&[own("a")]));
    assert_eq!(w.button(), "1 file");
    w.click("changes-button");
    w.waits(0.2);
    assert_eq!(w.files(), ["w/a"]);
}

#[test]
fn an_edit_that_is_not_compared_is_told_of() {
    let in_a_folder = Session {
        cwd: "/w".into(),
        ..session()
    };
    let mut w = Window::opened(WIDE_ENOUGH, in_a_folder);
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.waits(0.3);
    w.happens(Event::TurnStarted);
    let own = |path: &str| added(path, &lines("x", 1));
    // In the folder, one that Git ignores there, and one in the home folder, which is edited twice.
    let paths = [
        "/w/a",
        "/w/.env",
        "/home/you/.profile",
        "/home/you/.profile",
    ];
    for (at, path) in paths.into_iter().enumerate() {
        w.happens(Event::Started {
            id: format!("{at}"),
            tool: Tool::Patch {
                changes: vec![own(path)],
            },
        });
        w.happens(Event::Finished {
            id: format!("{at}"),
            finish: Finish::Patched,
        });
    }
    // The first answer is to what was asked before any of them.
    w.compares(compared(&[own("/w/a")]));
    assert!(w.button() == "3 files" && !w.reads("Skel also edited"));
    w.answers(compared(&[own("/w/a")]));
    assert!(w.reads("Skel also edited 2 files that are not here: see Each edit."));
    // Of the ignored one it is not known whether it still differs. The other one counts.
    assert_eq!(w.button(), "2 files");
    w.answers(compared(&[]));
    w.rt.update(|app, tx| app.choose_scope(Scope::Edits, tx));
    w.waits(0.2);
    assert_eq!(w.files().len(), 4);
    assert!(!w.reads("Skel also edited"));
    // Where only those were edited there is still a way to them.
    w.compares(compared(&[]));
    w.rt.update(|app, tx| app.choose_scope(Scope::Began, tx));
    w.waits(0.2);
    assert!(w.reads("Nothing differs since the session began.") && w.button() == "1 file");
    assert!(w.reads("Skel also edited 3 files that are not here"));
    // Once nothing is compared all of them are in the list.
    w.compares(Compared {
        fault: Some("Git is gone".into()),
        ..Compared::default()
    });
    assert!(w.button() == "3 files" && !w.reads("Skel also edited"));
}

#[test]
fn an_answer_leaves_what_is_read_where_it_is() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let without = |at: usize| {
        let mut own = files.to_vec();
        own.remove(at);
        own
    };
    let with = |at: usize, own: Change| {
        let mut all = files.to_vec();
        all.insert(at, own);
        all
    };
    let other = |at: usize, tag: &str, change: &dyn Fn(&mut Vec<String>)| {
        let mut own = lines(tag, 80);
        change(&mut own);
        let mut all = files.to_vec();
        all[at].edit = added("/x", &own).edit;
        all
    };
    let grows = |own: &mut Vec<String>| own.splice(0..0, lines("more", 7)).for_each(drop);
    for (what, now) in [
        ("the same", files.to_vec()),
        ("a file before", with(0, long("/a", "a"))),
        ("a file right before", with(1, long("/c", "c"))),
        ("a file after", with(2, long("/e", "e"))),
        ("the one before goes", without(0)),
        ("the one after goes", without(2)),
        ("the one before grows", other(0, "b", &grows)),
        ("lines above", other(1, "d", &grows)),
        (
            "the first line on the screen is another one",
            other(1, "d", &|own| own[17] = "other".into()),
        ),
        (
            "all but the last lines on the screen are others",
            other(1, "d", &|own| own[..29].fill("other".into())),
        ),
    ] {
        for split in [false, true] {
            let mut w = Window::reviews(&files);
            if split {
                w.click("changes-mode/segment1");
            }
            // In the middle of a line of the second file.
            w.scrolls(2400.0);
            let before = w.at("d line 30").expect(what);
            assert_eq!(w.on_top().as_deref(), Some("d"), "{what}");
            w.compares(compared(&now));
            assert_eq!(w.at("d line 30"), Some(before), "{what}, split {split}");
            assert_eq!(w.on_top().as_deref(), Some("d"), "{what}, split {split}");
            assert!(!w.has("changes-blind"), "{what}");
        }
    }
}

#[test]
fn whoever_reads_a_file_that_goes_sees_the_next_one() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let mut w = Window::reviews(&files);
    w.scrolls(2400.0);
    let top = w.rt.find("changes-view").unwrap().1;
    w.compares(compared(&[files[0].clone(), files[2].clone()]));
    let first = w.at("f line 0").expect("the next file");
    assert!(
        first < top,
        "{first} is not at the top of what is round {top}"
    );
    // Of one that is another now it is the beginning.
    w.scrolls(2400.0);
    w.compares(compared(&[files[0].clone(), long("/f", "other")]));
    assert!(w.at("other line 0").is_some_and(|own| own < top));
    // And after the last one the one before.
    w.compares(compared(&files[..1]));
    assert!(w.at("b line 0").is_some_and(|own| own < top));
    w.compares(compared(&[]));
    assert!(w.has("changes-none"));
}

#[test]
fn what_the_keys_are_at_stays_marked() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::reviews(&files);
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    w.key(Key::Text("]".into()));
    let shift = |w: &mut Window, key| {
        let mods = Mods {
            shift: true,
            ..Mods::NONE
        };
        w.rt.key(KeyEvent { key, mods });
        w.waits(0.05);
    };
    w.key(Key::Down);
    shift(&mut w, Key::Down);
    let marks = |w: &Window| {
        let own = w.rt.state.changes_shown.state.selection();
        own.map(|own| (own.file, own.start.line, own.end.line))
    };
    assert_eq!((w.line(), marks(&w)), (Some((1, 3)), Some((1, 2, 3))));
    // A file comes before it, and in it two lines.
    let mut own = lines("d", 80);
    own.splice(1..1, lines("new", 2));
    let now = [long("/a", "a"), files[0].clone(), added("/d", &own)];
    w.compares(compared(&now));
    assert_eq!((w.line(), marks(&w)), (Some((2, 5)), Some((2, 4, 5))));
    assert!(w.shows(LINES) && w.rt.state.lines_have_keys);
    // The comment is on these lines by their numbers now.
    w.key(Key::Enter);
    w.waits(0.2);
    w.types("Why?");
    w.key(Key::Enter);
    w.waits(0.2);
    w.rt.update(|app, tx| app.send_notes(tx));
    let said = "My comments on your changes:\n\nd, lines 4-5:\n> d line 1\n> d line 2\n\nWhy?";
    assert_eq!(w.told(), [Request::Say(said.into())]);
    // Without the keys nothing is marked, and they come back to the same line all the same.
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert_eq!(w.line(), Some((2, 5)));
    w.rt.update(|app, tx| app.write(tx));
    w.waits(0.1);
    assert_eq!(w.line(), None);
    w.compares(compared(&files));
    assert_eq!(w.line(), None);
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert_eq!(w.line(), Some((1, 3)));
    // The line goes, and one beside it is marked. The file goes, and the next one has the keys.
    own.remove(4);
    w.compares(compared(&[added("/d", &own), files[0].clone()]));
    assert_eq!(w.line(), Some((0, 5)));
    assert_eq!(marks(&w), None);
    w.compares(compared(&files[..1]));
    assert_eq!(w.line(), Some((0, 1)));
    assert!(w.shows(LINES));
    // With the last one the keys go to what is still there.
    w.compares(compared(&[]));
    w.waits(0.1);
    assert!(w.shows("changes-close"));
}

#[test]
fn a_file_that_was_folded_stays_folded() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let mut w = Window::reviews(&files);
    w.rt.update(|app, _| app.changes_shown.state.set_collapsed(1, true));
    let mut now = vec![long("/a", "a")];
    now.extend(files.iter().cloned());
    now[2] = long("/d", "other");
    w.compares(compared(&now));
    assert_eq!(w.folded(), ["d"]);
    // The place of another file is not folded for it.
    w.compares(compared(&now[1..]));
    assert_eq!(w.folded(), ["d"]);
    w.compares(compared(&[now[0].clone(), now[1].clone()]));
    assert!(w.folded().is_empty());
}

#[test]
fn the_keys_come_to_the_lines_once_there_are_any() {
    let mut w = Window::live();
    w.chord('d', false);
    w.waits(0.3);
    assert!(w.shows("changes-close") && w.has("changes-loading"));
    w.compares(compared(&[long("/a", "a")]));
    assert!(w.shows(LINES) && w.line() == Some((0, 1)));
    // They wait through answers in which nothing differs yet.
    let mut w = Window::live();
    w.compares(compared(&[]));
    w.chord('d', false);
    w.waits(0.3);
    assert!(w.shows("changes-close") && w.has("changes-none"));
    w.compares(compared(&[]));
    w.compares(compared(&[long("/a", "a")]));
    assert!(w.shows(LINES) && w.line() == Some((0, 1)));
    // Whoever went on meanwhile keeps them.
    let mut w = Window::live();
    w.chord('d', false);
    w.waits(0.3);
    w.rt.update(|app, tx| app.write(tx));
    w.waits(0.1);
    w.compares(compared(&[long("/a", "a")]));
    assert!(w.rt.state.edit.focused && !w.rt.state.lines_have_keys);
}

#[test]
fn a_comment_that_is_being_written_survives_every_answer() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::reviews(&files);
    w.scrolls(1900.0);
    w.rt.update(|app, tx| Beside.plus(app, "d", Some(Side::New), 3, tx));
    w.waits(0.2);
    w.types("Not ");
    // Its line moves down, in a file that does so too.
    let mut own = lines("d", 80);
    own.insert(0, "new".into());
    let now = [long("/a", "a"), files[0].clone(), added("/d", &own)];
    w.compares(compared(&now));
    assert_eq!(w.focused(), NOTE);
    w.types("li");
    // Its line goes, and then the whole file.
    own[3] = "other".into();
    w.compares(compared(&[now[0].clone(), added("/d", &own)]));
    assert_eq!(w.files(), ["a", "d", "d · earlier"]);
    assert_eq!(w.focused(), NOTE);
    w.types("ke ");
    w.compares(compared(&now[..1]));
    assert_eq!(w.files(), ["a", "d · earlier"]);
    w.types("this.");
    assert!(w.has(NOTE) && w.reads("Send the comment"));
    w.key(Key::Enter);
    w.waits(0.2);
    assert!(w.has("note-0"));
    w.click("notes-send");
    let said = "My comments on your changes:\n\nd, line 4:\n> d line 2\n\nNot like this.";
    assert_eq!(w.told(), [Request::Say(said.into())]);
    // Nothing holds the old lines any more.
    w.waits(0.2);
    assert_eq!(w.files(), ["a"]);
}

#[test]
fn a_comment_that_is_removed_takes_the_old_lines_along() {
    let mut w = Window::reviews(&[long("/b", "b"), long("/d", "d")]);
    w.scrolls(1900.0);
    w.rt.update(|app, tx| Beside.plus(app, "d", Some(Side::New), 1, tx));
    w.waits(0.2);
    w.types("Hm.");
    w.key(Key::Enter);
    w.compares(compared(&[long("/b", "b")]));
    assert_eq!(
        (w.files(), w.progress()),
        (vec!["b", "d · earlier"], (0, 1))
    );
    w.scrolls(9999.0);
    w.click("note-remove-0");
    w.waits(0.2);
    assert_eq!(w.files(), ["b"]);
}

#[test]
fn a_session_aside_keeps_its_answer_and_its_place() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::reviews(&files);
    w.happens(Event::Heard("work of t".into()));
    w.scrolls(2400.0);
    let first = w.under("d line 30").unwrap();
    w.click("new-session");
    assert!(w.rt.state.talk.is_none());
    // A turn ends and an answer comes, which nobody sees yet.
    w.happens(done());
    assert_eq!(w.told(), []);
    let now = [long("/a", "a"), files[0].clone(), files[1].clone()];
    w.compares(compared(&now));
    w.click("saved-t");
    w.waits(0.2);
    assert_eq!(w.files(), ["a", "b", "d"]);
    let now = w.under("d line 30").expect("where it was left");
    assert!((now - first).abs() < 24.0, "{now} was {first}");
    assert_eq!(w.on_top().as_deref(), Some("d"));
    assert_eq!(w.questions(), 1);
    // Nor does the place go when the changes are closed for a while.
    w.compares(compared(&files));
    let mut places = vec![w.under("d line 30").unwrap()];
    for _ in 0..3 {
        for _ in 0..2 {
            w.rt.update(|app, tx| app.toggle_changes(tx));
            w.waits(0.3);
        }
        places.push(w.under("d line 30").unwrap());
    }
    // It is the row and not the point, and it stays that one.
    assert!((places[1] - places[0]).abs() < 24.0, "{places:?}");
    assert_eq!(places[1..3], places[2..4], "{places:?}");
}

#[test]
fn another_session_begins_at_the_top_of_its_changes() {
    let mut w = Window::reviews(&[long("/b", "b"), long("/d", "d")]);
    w.happens(Event::Heard("work of t".into()));
    w.scrolls(2400.0);
    w.rt.update(|app, _| app.changes = false);
    w.click("new-session");
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| app.engine = Some(engine));
    let session = Session {
        thread_id: "two".into(),
        ..session()
    };
    let opened = Down::Opened {
        run: Run("two".into()),
        session: Box::new(session),
    };
    says.send(Word::Says(opened)).unwrap();
    says.send(Word::Says(Down::Event(Event::Heard("x".into()))))
        .unwrap();
    w.waits(0.1);
    says.send(Word::Says(Down::Compared(compared(&[
        long("/x", "x"),
        long("/y", "y"),
    ]))))
    .unwrap();
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.waits(0.3);
    assert!(w.at("x line 0").is_some());
    drop(asked);
}

/// The box of a file in the list.
fn box_of(name: &str) -> String {
    format!("seen-{}", file_key(name))
}

#[test]
fn a_seen_file_is_folded_until_it_is_another_one() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let mut w = Window::reviews(&files);
    assert_eq!(w.progress(), (0, 3));
    w.said();
    w.click(&box_of("d"));
    assert_eq!((w.progress(), w.folded()), ((1, 3), vec!["d"]));
    assert!(w.reads("1 of 3 seen"));
    assert_eq!(w.said(), "d seen. 1 of 3 seen");
    assert_eq!(w.questions(), 0);
    // Whatever comes beside it changes nothing of that.
    let mut now = vec![long("/a", "a")];
    now.extend(files.iter().cloned());
    now[1] = long("/b", "other");
    for _ in 0..2 {
        w.compares(compared(&now));
        assert_eq!((w.progress(), w.folded()), ((1, 4), vec!["d"]));
    }
    // It stands open for what is new in it. What was seen comes back as that.
    let mut other = now.clone();
    other[2] = long("/d", "new");
    w.compares(compared(&other));
    assert_eq!((w.progress(), w.folded()), ((0, 4), vec![]));
    w.compares(compared(&now));
    assert_eq!((w.progress(), w.folded()), ((1, 4), vec!["d"]));
    // Who opens it to look once more finds it open, and has seen it all the same.
    w.rt.update(|app, _| app.changes_shown.state.set_collapsed(2, false));
    now[0] = long("/a", "other");
    w.compares(compared(&now));
    assert_eq!((w.progress(), w.folded()), ((1, 4), vec![]));
    w.click(&box_of("d"));
    assert_eq!((w.progress(), w.folded()), ((0, 4), vec![]));
    // One that goes is no longer counted, and is as it was when it comes back.
    w.click(&box_of("f"));
    w.compares(compared(&now[..3]));
    assert_eq!(w.progress(), (0, 3));
    w.compares(compared(&now));
    assert_eq!((w.progress(), w.folded()), ((1, 4), vec!["f"]));
}

#[test]
fn an_edit_is_seen_with_the_same_edit() {
    let mut w = Window::live();
    for id in ["a", "b"] {
        for event in changes_a_file(id) {
            w.happens(event);
        }
    }
    w.rt.update(|app, tx| {
        app.toggle_changes(tx);
        app.choose_scope(Scope::Edits, tx);
    });
    w.waits(0.2);
    w.sees("w/limit.rs · change 2");
    assert_eq!((w.progress(), w.folded().len()), ((2, 2), 2));
    w.sees("w/limit.rs");
    assert_eq!((w.progress(), w.folded().len()), ((0, 2), 0));
}

#[test]
fn the_key_for_seen_goes_on_to_the_next_file() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let mut w = Window::reviews(&files);
    let v = || Key::Text("v".into());
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert!(w.reads("v seen"));
    // From the middle of a file its name is at the top, and the next one is under it.
    for _ in 0..40 {
        w.key(Key::Down);
    }
    w.key(v());
    assert_eq!((w.folded(), w.line()), (vec!["b"], Some((1, 1))));
    w.waits(0.2);
    assert!(w.at("d line 0").is_some());
    // The last one goes on to the one that was left out.
    w.key(Key::Text("]".into()));
    assert_eq!(w.line(), Some((2, 1)));
    w.key(v());
    assert_eq!((w.folded(), w.line()), (vec!["b", "f"], Some((1, 1))));
    w.key(v());
    assert_eq!((w.progress(), w.line()), ((3, 3), None));
    assert!(w.shows(LINES) && w.rt.state.lines_have_keys);
    // There is nothing left to mark, and no mark is taken back by one press too many.
    w.key(v());
    assert_eq!(w.progress(), (3, 3));
    assert!(w.written().is_empty());
    assert_eq!(w.told(), []);
    // One that is another now has the keys.
    w.compares(compared(&[
        files[0].clone(),
        files[1].clone(),
        long("/f", "new"),
    ]));
    w.key(Key::Down);
    assert_eq!(w.line(), Some((2, 1)));
    // In a file that is open and was seen the key takes that back.
    w.key(v());
    w.rt.update(|app, tx| app.show_file("d", true, tx));
    w.waits(0.1);
    assert_eq!((w.progress(), w.line()), ((3, 3), Some((1, 1))));
    w.key(v());
    assert_eq!((w.progress(), w.line()), ((2, 3), Some((1, 1))));
}

#[test]
fn the_list_of_files_works_by_key() {
    let files: Vec<Change> = (10..50)
        .map(|at| long(&format!("/{at}"), &format!("{at}")))
        .collect();
    let mut w = Window::reviews(&files);
    w.compares(Compared {
        untold: vec!["/logo.png".into()],
        ..compared(&files)
    });
    w.rt.update(|_, tx| tx.focus("changes-list", true));
    w.waits(0.1);
    w.key(Key::Tab);
    assert_eq!(w.focused(), "input", "the filter comes before them");
    w.key(Key::Tab);
    assert!(w.shows(FILES) && w.reads("enter shows it"));
    let at = |w: &Window| {
        let talk = w.rt.state.talk.as_ref().unwrap();
        talk.review.name(talk.review.marked()).map(str::to_owned)
    };
    assert_eq!(at(&w).as_deref(), Some("10"));
    let found = w.rt.a11y_audit();
    let found: Vec<_> = found
        .into_iter()
        .filter(|own| own.key.as_deref() != Some("file-header"))
        .collect();
    assert!(found.is_empty(), "{found:#?}");
    w.key(Key::Down);
    w.key(Key::Text(" ".into()));
    assert_eq!((w.progress(), w.folded()), ((1, 40), vec!["11"]));
    w.key(Key::PageDown);
    w.key(Key::Text("v".into()));
    assert_eq!((at(&w).as_deref(), w.progress()), (Some("17"), (2, 40)));
    // The row comes into sight, wherever it is.
    w.key(Key::End);
    w.waits(0.2);
    assert_eq!(at(&w).as_deref(), Some("logo.png"));
    assert!(w.has(&file_key("logo.png")) && !w.has(&file_key("10")));
    // It has no lines that could be seen or shown.
    for key in [Key::Text(" ".into()), Key::Enter] {
        w.key(key);
        assert!(w.shows(FILES) && w.progress() == (2, 40));
    }
    w.key(Key::Down);
    w.key(Key::Up);
    assert_eq!(at(&w).as_deref(), Some("49"));
    w.key(Key::Home);
    w.key(Key::Up);
    w.key(Key::Down);
    // Files that come and go do not move the keys to another one.
    w.compares(compared(&files[1..]));
    assert_eq!(at(&w).as_deref(), Some("11"));
    // Enter opens the file, and has the keys on its lines.
    w.key(Key::Enter);
    w.waits(0.2);
    assert!(w.shows(LINES) && !w.folded().contains(&"11"));
    assert_eq!((w.line(), w.progress()), (Some((0, 1)), (2, 39)));
    // Escape goes to the message, and stops nothing.
    w.rt.update(|_, tx| tx.focus(FILES, true));
    w.waits(0.1);
    w.key(Key::Escape);
    assert!(w.rt.state.edit.focused && w.rt.state.changes);
    assert_eq!(w.told(), []);
}

#[test]
fn the_list_answers_no_question_and_can_be_folded() {
    let mut w = Window::reviews(&[long("/b", "b"), long("/d", "d")]);
    w.rt.update(|_, tx| tx.focus(FILES, true));
    w.waits(0.1);
    w.is_asked(1, &[]);
    assert!(w.shows(FILES), "{}", w.focused());
    for key in [Key::Text(" ".into()), Key::Text("v".into()), Key::Down] {
        w.key(key);
    }
    assert!(w.shows(FILES) && w.told().is_empty());
    // From here it is still the no.
    w.key(Key::Escape);
    assert_eq!(w.told(), answers(1, false));
    w.click("changes-list");
    assert!(!w.has(FILES) && w.reads("of 2 seen"));
    // Without a line and without the list the keys have somewhere to be.
    w.sees("b");
    w.sees("d");
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert!(w.shows("changes-close"));
    w.click("changes-list");
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert!(w.shows(FILES));
}

#[test]
fn a_click_on_a_file_shows_it_and_takes_no_keys() {
    let files = [long("/b", "b"), long("/d", "d"), long("/f", "f")];
    let mut w = Window::reviews(&files);
    w.sees("d");
    let row = w.rt.find(&file_key("d")).unwrap();
    w.rt.pointer_down(row.0, row.1);
    w.rt.pointer_up(row.0, row.1);
    w.waits(0.2);
    assert!(w.at("d line 0").is_some() && w.folded().is_empty());
    assert_eq!((w.progress(), w.line()), ((1, 3), None));
    let talk = w.rt.state.talk.as_ref().unwrap();
    assert!(!w.rt.state.lines_have_keys && !talk.review.keyed);
}

#[test]
fn what_was_seen_stays_with_its_session() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::reviews(&files);
    w.happens(Event::Heard("work of t".into()));
    w.sees("d");
    w.click("new-session");
    w.click("saved-t");
    w.waits(0.2);
    assert_eq!((w.progress(), w.folded()), ((1, 2), vec!["d"]));
    // It ends, and is opened again in this window.
    w.answers(compared(&files));
    w.goes_to(session());
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.compares(compared(&files));
    assert_eq!((w.progress(), w.folded()), ((1, 2), vec!["d"]));
    // Another one has seen nothing of it.
    w.answers(compared(&files));
    w.goes_to(saved("other"));
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.compares(compared(&files));
    assert_eq!(w.progress(), (0, 2));
}

impl Window {
    /// Another window of the person, in which this session shows its changes again.
    fn again(file: &Path, keeps: bool, changes: &[Change]) -> Self {
        let mut own = Self::live();
        let seen = Seen::new(Some(file.to_owned()));
        own.rt.update(move |app, _| app.seen = seen);
        own.goes_to(Session {
            keeps,
            resumed: true,
            ..session()
        });
        own.rt.update(|app, tx| app.toggle_changes(tx));
        own.compares(compared(changes));
        own
    }

    /// How many files are seen, once the disk is done. It is waited for `seen` of them.
    fn settles(&mut self, seen: usize) -> usize {
        for _ in 0..400 {
            if self.progress().0 == seen && !self.rt.state.seen.is_writing() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            self.waits(0.02);
        }
        self.progress().0
    }
}

#[test]
fn what_was_seen_is_there_in_the_next_window() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("seen.json");
    let files = [long("/b", "b"), long("/d", "d")];
    let mut one = Window::again(&file, true, &files);
    assert_eq!(one.settles(0), 0);
    one.sees("d");
    assert_eq!((one.settles(1), file.exists()), (1, true));
    let mut two = Window::again(&file, true, &files);
    assert_eq!(two.settles(1), 1);
    assert_eq!(two.folded(), ["d"]);
    // What was kept goes once nothing of the session may be kept any more.
    let mut one = Window::again(&file, false, &files);
    assert_eq!(one.settles(1), 1);
    one.sees("b");
    assert_eq!((one.settles(2), file.exists()), (2, false));
    let mut two = Window::again(&file, false, &files);
    assert_eq!((two.settles(0), two.folded().len()), (0, 0));
}

#[test]
fn a_mark_that_comes_before_those_on_the_disk_is_added_to_them() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("seen.json");
    let files = [long("/b", "b"), long("/d", "d")];
    // The person is faster than the disk, and the window writes once it has answered.
    let sees_at_once = |w: &mut Window, name: &'static str| {
        let now = || std::fs::read(&file).ok();
        let before = now();
        w.rt.update(move |app, tx| {
            app.begin_changes();
            app.see(name, tx);
        });
        for _ in 0..400 {
            if now() != before {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
            w.waits(0.02);
        }
        panic!("the mark on {name} is not written");
    };
    // There is nothing yet, which is an answer too.
    let mut one = Window::again(&file, true, &files);
    assert_eq!(one.settles(0), 0);
    sees_at_once(&mut one, "d");
    let mut two = Window::again(&file, true, &files);
    assert_eq!(two.settles(1), 1);
    sees_at_once(&mut two, "b");
    assert_eq!(two.settles(2), 2);
    let mut three = Window::again(&file, true, &files);
    assert_eq!(three.settles(2), 2);
}

impl Window {
    /// The question about the work is on the screen, and was for a while.
    fn reads_the_question(&mut self) {
        self.rt.update(|app, tx| {
            let about = app.about();
            app.bring_back_shown(about.as_ref(), tx);
        });
        self.waits(0.6);
    }

    /// The digests of the work that the engine was told to bring back.
    fn brings(&self) -> Vec<String> {
        let own = self.asked.try_iter().filter_map(|up| match up {
            Up::Bring { run, digest } => {
                assert_eq!(run, Run("r".into()));
                Some(digest)
            }
            Up::Compare { .. } => None,
            other => panic!("{other:?}"),
        });
        own.collect()
    }

    /// One whose session has a worktree of its own, and shows what it changed there.
    fn works_apart(changes: &[Change]) -> Self {
        let mut own = Self::reviews(changes);
        own.compares(apart("one", changes));
        own
    }
}

#[test]
fn the_work_goes_into_the_checkout_only_after_a_yes() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::reviews(&files);
    assert!(!w.has("bring"), "it has no worktree of its own");
    w.compares(apart("one", &[]));
    assert!(!w.has("bring"), "there is nothing to bring");
    w.compares(apart("one", &files));
    w.click("bring");
    w.waits(0.3);
    assert!(w.shows("bring-not"));
    assert!(w.reads("2 files will change in /home/you/parser, which has main checked out."));
    assert!(w.reads("Nothing is committed there"));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    // Nobody can have read it yet.
    w.click("bring-yes");
    w.waits(0.6);
    w.click("bring-yes");
    assert_eq!(w.brings(), [""; 0]);
    w.reads_the_question();
    w.click("bring-yes");
    w.waits(0.3);
    assert!(w.rt.state.dialog.is_none());
    assert_eq!(w.brings(), ["one"]);
    // While it runs it cannot be pressed.
    assert!(w.reads("Bringing it there"));
    w.click("bring");
    w.rt.update(|app, tx| app.ask_bring_back(tx));
    w.waits(0.2);
    assert!(w.rt.state.dialog.is_none() && w.brings().is_empty());
    w.said();
    w.hears(Down::Brought(Brought::Done {
        into: "/home/you/parser".into(),
        files: 2,
    }));
    let said = "2 files are changed in /home/you/parser now. Nothing is committed there.";
    assert!(w.reads(said) && w.said().contains(said));
    // It is looked at again, and the work can be brought once more.
    assert_eq!(w.questions(), 1);
    w.compares(apart("one", &files));
    w.click("bring");
    w.waits(0.2);
    w.reads_the_question();
    w.click("bring-yes");
    assert_eq!(w.brings(), ["one"]);
    assert!(!w.reads(said));
    w.hears(Down::Brought(Brought::Refused {
        why: "b was changed there too\u{202e}".into(),
    }));
    assert!(w.reads("Nothing was brought there. b was changed there too\\u{202e}"));
    // What became of it is no news in the next turn.
    w.happens(done());
    w.happens(Event::TurnStarted);
    assert!(!w.reads("Nothing was brought there"));
}

#[test]
fn a_yes_is_to_the_work_that_was_shown() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = Window::works_apart(&files);
    w.click("bring");
    w.waits(0.2);
    w.reads_the_question();
    w.said();
    // It changes while they read, and they press for what it was.
    let before = w.rt.state.about();
    w.compares(apart("two", &files[..1]));
    assert!(w.reads("The work changed since this was asked"));
    assert!(w.reads("1 file will change in") && w.said().contains("The work changed"));
    w.click("bring-yes");
    w.rt.update(|app, tx| app.bring_back("one", tx));
    // The system says only now that this one was on the screen.
    w.rt.update(move |app, tx| app.bring_back_shown(before.as_ref(), tx));
    w.waits(1.0);
    w.click("bring-yes");
    assert_eq!(w.brings(), [""; 0], "it was not on the screen");
    w.reads_the_question();
    // A press that began before that is for what was there then.
    w.rt.update(|app, tx| app.bring_back("one", tx));
    assert_eq!(w.brings(), [""; 0]);
    // The same work into another branch is another question too.
    let mut own = apart("two", &files[..1]);
    own.apart.as_mut().unwrap().branch = None;
    w.compares(own.clone());
    assert!(w.reads("which has no branch checked out"));
    w.click("bring-yes");
    assert_eq!(w.brings(), [""; 0]);
    // An answer that says the same changes nothing.
    w.reads_the_question();
    w.compares(own);
    w.click("bring-yes");
    assert_eq!(w.brings(), ["two"]);
}

#[test]
fn whoever_clicks_on_has_not_read_the_question() {
    let mut w = Window::works_apart(&[long("/b", "b")]);
    w.click("bring");
    w.waits(0.2);
    w.rt.update(|app, tx| {
        let about = app.about();
        app.bring_back_shown(about.as_ref(), tx);
    });
    for _ in 0..4 {
        w.waits(0.3);
        w.click("bring-yes");
    }
    assert_eq!(w.brings(), [""; 0]);
    w.waits(0.6);
    // Nor has who was away meanwhile.
    w.rt.update(|app, tx| on_focus(app, true, tx));
    w.click("bring-yes");
    assert_eq!(w.brings(), [""; 0]);
    w.reads_the_question();
    w.click("bring-yes");
    assert_eq!(w.brings(), ["one"]);
}

#[test]
fn what_is_in_the_way_of_the_work_is_said() {
    let files = [long("/b", "b")];
    let why = "main has changes in b that are not committed";
    let blocked = |digest: &str| {
        let mut own = apart(digest, &files);
        own.apart.as_mut().unwrap().blocked = Some(why.into());
        own
    };
    let mut w = Window::reviews(&files);
    w.compares(blocked("one"));
    assert!(w.reads(why));
    w.click("bring");
    w.rt.update(|app, tx| app.ask_bring_back(tx));
    w.waits(0.2);
    assert!(w.rt.state.dialog.is_none());
    // They commit it there, and come back.
    w.questions();
    w.rt.update(|app, tx| on_focus(app, true, tx));
    assert_eq!(w.questions(), 1);
    w.compares(apart("one", &files));
    assert!(!w.reads(why));
    w.click("bring");
    w.waits(0.2);
    w.reads_the_question();
    // It can come to be in the way while they are asked, and there can be nothing left.
    w.compares(blocked("one"));
    assert!(w.reads(why) && !w.has("bring-yes") && w.has("bring-not"));
    w.compares(compared(&[]));
    assert!(w.reads("There is nothing to bring any more.") && !w.has("bring-yes"));
    w.key(Key::Enter);
    w.waits(0.2);
    assert!(w.rt.state.dialog.is_none());
    assert_eq!(w.brings(), [""; 0]);
}

#[test]
fn all_of_the_work_is_shown_before_it_can_be_brought() {
    let mut w = Window::works_apart(&[long("/b", "b"), long("/d", "d")]);
    w.rt.update(|app, tx| app.choose_scope(Scope::Edits, tx));
    w.waits(0.1);
    assert!(w.reads("Show all that it would bring"));
    w.click("bring");
    w.waits(0.2);
    assert!(w.rt.state.dialog.is_none());
    assert_eq!(w.files().len(), 2);
    assert!(w.reads("Bring into my checkout"));
    w.click("bring");
    w.waits(0.2);
    assert!(w.shows("bring-not"));
}

#[test]
fn enter_and_escape_bring_nothing() {
    let mut w = Window::works_apart(&[long("/b", "b")]);
    for closes in [Key::Enter, Key::Escape] {
        w.tabs_to("bring");
        w.key(Key::Enter);
        w.waits(0.2);
        w.reads_the_question();
        assert!(w.shows("bring-not"));
        w.key(closes);
        w.waits(0.2);
        assert!(w.rt.state.dialog.is_none() && w.rt.state.edit.focused);
    }
    assert_eq!(w.brings(), [""; 0]);
    // By key it takes a way to the yes.
    w.tabs_to("bring");
    w.key(Key::Enter);
    w.waits(0.2);
    w.reads_the_question();
    w.key(Key::Tab);
    assert!(w.shows("bring-yes"));
    w.key(Key::Enter);
    assert_eq!(w.brings(), ["one"]);
}

#[test]
fn a_question_of_skels_waits_under_the_one_about_the_work() {
    let mut w = Window::works_apart(&[long("/b", "b")]);
    w.click("bring");
    w.waits(0.2);
    w.happens(ask(1, "ls", &[]));
    w.is_shown(1);
    w.waits(1.0);
    w.key(Key::Text("1".into()));
    assert!(w.has("bring-not"));
    w.reads_the_question();
    w.click("bring-yes");
    let told: Vec<Up> = w.asked.try_iter().collect();
    let told: Vec<_> = told
        .into_iter()
        .filter(|up| !matches!(up, Up::Compare { .. }))
        .collect();
    let (run, digest) = (Run("r".into()), "one".into());
    assert_eq!(told, [Up::Bring { run, digest }]);
}

#[test]
fn work_that_is_on_its_way_when_the_session_ends_is_not_forgotten() {
    let mut w = Window::works_apart(&[long("/b", "b")]);
    w.click("bring");
    w.waits(0.2);
    w.reads_the_question();
    w.click("bring-yes");
    w.says.send(Word::Gone(None)).unwrap();
    w.waits(0.3);
    assert!(w.reads("The session ended before it said what became of its work"));
    // Without an engine nothing is offered. A question goes with it.
    assert!(!w.has("bring") && w.has("changes-view"));
    let mut w = Window::works_apart(&[long("/b", "b")]);
    w.click("bring");
    w.waits(0.2);
    w.says.send(Word::Gone(None)).unwrap();
    w.waits(0.3);
    assert!(w.rt.state.dialog.is_none() && !w.has("bring"));
}

#[test]
fn a_session_aside_hears_what_became_of_its_work() {
    let files = [long("/b", "b")];
    let mut w = Window::works_apart(&files);
    w.happens(Event::Heard("work of t".into()));
    w.click("bring");
    w.waits(0.2);
    w.reads_the_question();
    w.click("bring-yes");
    w.click("new-session");
    w.hears(Down::Brought(Brought::Done {
        into: "/home/you/parser".into(),
        files: 1,
    }));
    w.click("saved-t");
    w.waits(0.2);
    assert!(w.reads("1 file is changed in /home/you/parser now"));
    assert!(w.reads("Bring into my checkout"));
}

#[test]
fn the_row_under_the_message_says_how_the_branch_stands() {
    let git = GitState {
        head: "skel/fix-the-parser".into(),
        ahead: 1,
        changed: 2,
        untracked: 3,
        ..GitState::default()
    };
    let named = Session {
        model: "a-model".into(),
        effort: Some("high".into()),
        limit: Some(100),
        cwd: "/home/you/projects/parser".into(),
        ..session()
    };
    let mut w = Window::opened(WIDE_ENOUGH, named);
    assert!(!w.has("git") && !w.has("branch"));
    w.compares(Compared {
        git: Some(git.clone()),
        ..Compared::default()
    });
    let said = |w: &Window, key: &str| {
        let all = w.rt.elements();
        let place = all.iter().find(|own| own.key.as_deref() == Some("place"));
        let place = place.unwrap().rect;
        let part = format!("/place/#0/{key}");
        let own = |path: &str| {
            let at = path
                .find(&part)
                .or_else(|| path.find(&format!("/place/#0/branch-button/{key}")))
                .or_else(|| path.find(&format!("/place/{key}")));
            at.is_some()
        };
        let mut all = all.iter().filter(|own_| own(&own_.path));
        let own = all.find(|own| own.text.is_some());
        own.map(|own| {
            // All of it is there, and in the row.
            let end = own.rect[0] + own.rect[2];
            assert!(end <= place[0] + place[2] + 0.5, "{key} ends at {end}");
            own.text.clone().unwrap()
        })
    };
    let all = |w: &Window| {
        ["cwd", "branch", "git", "effort-button", "context"]
            .map(|key| said(w, key).unwrap_or_default())
    };
    let [cwd, branch, counts, model, context] = all(&w);
    assert_eq!(cwd, "/home/you/projects/parser");
    assert_eq!(branch, "on skel/fix-the-parser");
    assert_eq!(counts, "· 2 changed, 3 new · 1 ahead");
    assert_eq!(
        (model.as_str(), context.as_str()),
        ("a-model · high", "context 0%")
    );
    // Where there is less room each part is said shorter, and what matters least first.
    let mut ways = vec![];
    for width in (420..1100).rev().step_by(10) {
        w.rt.set_viewport((width as f32, 700.0), 1.0);
        w.waits(0.05);
        let own = all(&w);
        if ways.last() != Some(&own) {
            ways.push(own);
        }
    }
    let counts: Vec<&str> = ways.iter().map(|own| own[2].as_str()).collect();
    for way in ["· 2 changed, 3 new ↑1", "· 5 changed ↑1"] {
        assert!(counts.contains(&way), "{way} is not in {counts:?}");
    }
    let last = ways.last().unwrap();
    assert_eq!(last[0], "parser");
    assert_eq!(last[1], "on skel/fix-the-pa…");
    assert!(last[3].starts_with("a-model"), "{last:?}");
    // A clean branch says nothing more.
    w.rt.set_viewport(WIDE_ENOUGH, 1.0);
    w.compares(Compared {
        git: Some(GitState {
            head: "main".into(),
            ..GitState::default()
        }),
        ..Compared::default()
    });
    assert!(w.reads("on main") && !w.has("git"));
}

/// What the engine was asked, but not to compare.
fn told(w: &Window) -> Vec<Request> {
    let asked = w.asked.try_iter().filter_map(|up| match up {
        Up::Do { request, .. } => Some(request),
        _ => None,
    });
    asked.collect()
}

/// A session with an answer that is over, which shows these changes.
fn answered(files: &[Change]) -> Window {
    let mut w = Window::reviews(files);
    for event in [
        Event::Heard("Fix it".into()),
        Event::Answer("Done.".into()),
        done(),
    ] {
        w.happens(event);
    }
    w.answers(compared(files));
    w
}

fn notes_on(w: &mut Window, line: u32, words: &str) {
    w.rt.update(move |app, tx| Beside.plus(app, "b", Some(Side::New), line, tx));
    w.waits(0.2);
    assert_eq!(w.focused(), NOTE);
    w.types(words);
}

/// The box with the comment stays in sight, and the next digit of it allows a command.
#[test]
fn a_digit_of_a_comment_on_a_line_answers_no_question() {
    let files = [long("/b", "b"), long("/d", "d")];
    for way in ["the key for the width", "a jump"] {
        let mut w = answered(&files);
        w.happens(Event::TurnStarted);
        w.is_asked(1, &[]);
        // They go on with the changes in the whole width, over the question.
        w.chord('d', true);
        w.waits(0.2);
        notes_on(&mut w, 3, "Use ");
        match way {
            "a jump" => w.chord('[', false),
            _ => w.chord('d', true),
        }
        w.waits(0.2);
        assert!(w.has(NOTE) && !w.rt.state.covered(), "{way}");
        w.is_shown(1);
        w.waits(1.0);
        w.types("1");
        assert_eq!(told(&w), [], "{way}: a digit of the comment is an answer");
        assert_eq!(w.rt.state.notes.edit.text, "Use 1", "{way}");
    }
}

/// The same where other things close. These are old, and `main` has them too.
#[test]
fn a_comment_on_a_line_has_the_keys_again_when_something_closes() {
    for (key, escape) in [('b', false), ('k', true), ('f', true), (',', true)] {
        let mut w = answered(&[long("/b", "b"), long("/d", "d")]);
        w.happens(Event::TurnStarted);
        w.is_asked(1, &[]);
        notes_on(&mut w, 3, "Use ");
        w.chord(key, false);
        w.waits(0.3);
        if escape {
            w.key(Key::Escape);
            w.waits(0.3);
        }
        w.is_shown(1);
        w.waits(1.0);
        w.types("1");
        assert_eq!(told(&w), [], "Ctrl+{key}");
        assert_eq!(w.rt.state.notes.edit.text, "Use 1", "Ctrl+{key}");
    }
}

/// A step ends, and the rest of a comment on an answer is written into the one on a line.
#[test]
fn an_answer_of_the_engine_takes_no_keys_from_a_comment_on_an_answer() {
    let files = [long("/b", "b"), long("/d", "d")];
    let mut w = answered(&files);
    notes_on(&mut w, 3, "on the line");
    w.click("comment-answer");
    w.waits(0.2);
    w.types("on the ");
    w.compares(compared(&[
        files[0].clone(),
        files[1].clone(),
        long("/e", "e"),
    ]));
    w.types("answer");
    let notes = &w.rt.state.notes;
    let both = (notes.edit.text.as_str(), notes.words.text.as_str());
    assert_eq!(both, ("on the line", "on the answer"));
}

/// Beside the session the comment keeps the keys. In the whole width the rest of it is a message.
#[test]
fn whoever_writes_a_comment_on_a_line_goes_on_with_it_after_a_jump() {
    for whole in [false, true] {
        let mut w = answered(&[long("/b", "b"), long("/d", "d")]);
        if whole {
            w.chord('d', true);
            w.waits(0.2);
        }
        notes_on(&mut w, 3, "on the ");
        w.chord('[', false);
        w.waits(0.3);
        assert!(w.has(NOTE));
        w.types("line");
        w.key(Key::Enter);
        assert_eq!(told(&w), [], "whole {whole}: a half of it was sent");
        assert!(w.reads("on the line"), "whole {whole}");
    }
}

/// The key for comments moves one that was begun with the pointer to the first line there is.
#[test]
fn the_key_for_comments_leaves_the_one_that_is_written_on_its_line() {
    let mut w = answered(&[long("/b", "b"), long("/d", "d")]);
    notes_on(&mut w, 9, "Why nine?");
    w.chord('/', false);
    w.waits(0.2);
    let on = w.rt.state.notes.writes.as_ref();
    let on = on.map(|own| (own.file.as_str(), own.range.start));
    assert_eq!(on, Some(("b", 9)));
}

/// They were opened by key before anything differed, and closed again. The keys still wait for the
/// lines then, and get them once the pointer opens the changes.
#[test]
fn changes_that_the_pointer_opens_take_no_keys() {
    let mut w = Window::live();
    w.compares(compared(&[]));
    w.chord('d', false);
    w.waits(0.2);
    w.answers(compared(&[]));
    w.chord('d', false);
    w.waits(0.2);
    w.happens(done());
    w.answers(compared(&[long("/b", "b")]));
    w.types("and al");
    w.click("changes-button");
    w.waits(0.3);
    assert!(!w.rt.state.lines_have_keys);
    // It would mark the file as seen.
    w.types("v");
    assert_eq!(w.progress(), (0, 1));
}

/// In the whole width it goes to the lines, and only from there back beside the session.
#[test]
fn escape_in_the_list_of_files_leaves_the_whole_width() {
    let mut w = answered(&[long("/b", "b"), long("/d", "d")]);
    w.chord('d', true);
    w.waits(0.2);
    w.rt.update(|_, tx| tx.focus(FILES, true));
    w.waits(0.1);
    w.key(Key::Escape);
    w.waits(0.2);
    assert!(!w.rt.state.covered(), "the keys are at {}", w.focused());
}

/// The engine is gone before it said what differs, and the window looks for it for ever.
#[test]
fn a_session_that_ends_before_its_answer_looks_for_nothing_more() {
    let mut w = Window::live();
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.waits(0.3);
    assert!(w.has("changes-loading"));
    for event in changes_a_file("a") {
        w.happens(event);
    }
    w.says.send(Word::Gone(Some("it crashed".into()))).unwrap();
    w.waits(1.0);
    assert!(w.rt.state.changes && !w.has("changes-loading"));
    assert_eq!(w.files(), ["w/limit.rs"]);
}
