//! What the person does to a turn that is over, to messages that wait and at the row under the message box.
//! And that every part of the window holds in each state that a system can ask for.

use skel_events::Usage;
use skel_events::window::Compared;
use skel_events::window::GitState;

use super::*;

const WIDE: (f32, f32) = (1100.0, 760.0);

fn change(path: &str, edit: Edit) -> Change {
    Change {
        path: path.into(),
        moved_to: None,
        edit,
    }
}

impl Window {
    fn does(&mut self, id: &str, tool: Tool, finish: Finish) {
        let id = id.to_owned();
        self.happens(Event::Started {
            id: id.clone(),
            tool,
        });
        self.happens(Event::Finished { id, finish });
    }

    fn patches(&mut self, id: &str, changes: Vec<Change>) {
        self.does(id, Tool::Patch { changes }, Finish::Patched);
    }

    fn ends(&mut self) {
        self.happens(Event::Answer("Done.".into()));
        self.happens(Event::TurnEnded {
            end: End::Done,
            unread: vec![],
        });
        self.waits(0.5);
    }

    /// The keys of the buttons that are called so.
    fn called(&self, label: &str) -> Vec<String> {
        let all = self.rt.elements();
        let own = all.iter().filter(|own| own.label.as_deref() == Some(label));
        own.filter_map(|own| own.key.clone()).collect()
    }

    fn tells(&self, words: &str) -> bool {
        self.rt.accessibility_json().to_string().contains(words)
    }

    /// What cannot be read out or used by key, but for two things of OpenCode's own timeline: its turns
    /// have names that take the keys, and its button to copy is small.
    fn faults(&self) -> Vec<String> {
        let all = self.rt.a11y_audit().into_iter();
        let theirs = |key: &str| key == "turn-heading" || key.starts_with("copy");
        let own = all.filter(|own| !own.key.as_deref().is_some_and(theirs));
        own.map(|own| format!("{own:?}")).collect()
    }

    fn undoes(&self) -> Vec<Vec<Change>> {
        let asked = self.asked.try_iter();
        let own = asked.filter_map(|up| match up {
            Up::Undo { changes, .. } => Some(changes),
            _ => None,
        });
        own.collect()
    }
}

/// A turn that changed two files, one of them twice.
fn changed_twice() -> (Window, Vec<Change>) {
    let mut w = Window::live();
    w.happens(Event::Heard("go".into()));
    let one = change("/a.rs", Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into()));
    let two = change("/a.rs", Edit::Changed("@@ -1 +1 @@\n-b\n+c\n".into()));
    let other = change("/b.rs", Edit::Added("x\n".into()));
    w.patches("p", vec![one.clone(), other]);
    w.patches("q", vec![two.clone()]);
    w.hears(Down::Compared(Compared::default()));
    w.ends();
    (w, vec![one, two])
}

#[test]
fn what_a_turn_did_to_a_file_is_undone_after_a_yes() {
    let (mut w, own) = changed_twice();
    let undo = w.called("Undo this turn's changes to a.rs");
    // In the card of the turn alone.
    assert_eq!(undo.len(), 1, "{undo:?}");
    assert_eq!(w.called("Undo this turn's changes to b.rs").len(), 1);
    w.click(&undo[0]);
    w.waits(0.3);
    assert!(w.has("undo-yes") && w.tells("Undo this turn's changes to the file?"));
    assert_eq!(w.faults(), [""; 0]);
    // No is what the keys are at.
    w.key(Key::Enter);
    w.waits(0.3);
    assert!(w.rt.state.dialog.is_none() && w.undoes().is_empty());
    w.click(&undo[0]);
    w.waits(0.3);
    w.click("undo-yes");
    assert_eq!(w.undoes(), std::slice::from_ref(&own));
    // It is asked for once.
    w.click(&undo[0]);
    assert!(w.rt.state.dialog.is_none());

    let why = "Nothing was undone: a.rs changed since".to_owned();
    w.hears(Down::Undone { why: Some(why) });
    w.waits(0.5);
    assert!(w.tells("a.rs changed since"));
    let undo = w.called("Undo this turn's changes to a.rs");
    w.click(&undo[0]);
    w.waits(0.3);
    w.click("undo-yes");
    assert_eq!(w.undoes(), [own]);
    w.hears(Down::Undone { why: None });
    w.waits(0.5);
    assert!(w.tells("Undid that turn's changes to a.rs. The model wasn't told."));
    assert!(w.called("Undo this turn's changes to a.rs").is_empty());
    assert_eq!(w.called("Undo this turn's changes to b.rs").len(), 1);
}

#[test]
fn nothing_is_undone_while_skel_works_or_cannot_tell() {
    let (mut w, _) = changed_twice();
    let undo = w.called("Undo this turn's changes to a.rs");
    w.click(&undo[0]);
    w.waits(0.3);
    // A turn begins while the question is open.
    w.happens(Event::TurnStarted);
    w.waits(0.3);
    assert!(w.tells("Wait until it is done, or stop it first"));
    w.click("undo-yes");
    assert!(w.has("undo-yes") && w.undoes().is_empty());
    // Once it is over the same question can be answered.
    w.ends();
    assert!(w.tells("This restores a.rs to how it was before this turn"));
    w.click("undo-yes");
    assert_eq!(w.undoes().len(), 1);

    let mut w = Window::live();
    w.happens(Event::Heard("go".into()));
    w.hears(Down::Compared(Compared {
        fault: Some("no Git here".into()),
        ..Compared::default()
    }));
    w.patches("p", vec![change("/a.rs", Edit::Added("x\n".into()))]);
    w.ends();
    assert!(w.called("Undo this turn's changes to a.rs").is_empty());
}

#[test]
fn a_file_that_was_moved_goes_back_whole() {
    let mut w = Window::live();
    w.happens(Event::Heard("go".into()));
    let edit = |line: &str| Edit::Changed(format!("@@ -1 +1 @@\n-{line}\n+{line}{line}\n"));
    let mut moved = change("/old.rs", edit("a"));
    moved.moved_to = Some("/new.rs".into());
    let after = change("/new.rs", edit("aa"));
    let again = change("/old.rs", Edit::Added("other\n".into()));
    w.patches("p", vec![moved.clone()]);
    w.patches("q", vec![after.clone(), again.clone()]);
    w.hears(Down::Compared(Compared::default()));
    w.ends();
    for (name, own) in [("new.rs", vec![moved, after]), ("old.rs", vec![again])] {
        let undo = w.called(&format!("Undo this turn's changes to {name}"));
        w.click(&undo[0]);
        w.waits(0.3);
        w.click("undo-yes");
        assert_eq!(w.undoes(), [own], "{name}");
        w.hears(Down::Undone {
            why: Some("no".into()),
        });
        w.waits(0.5);
    }
}

#[test]
fn each_message_that_waits_has_its_buttons() {
    let mut w = Window::live();
    w.happens(Event::Preview(skel_events::Piece::Text("The ans".into())));
    for own in ["one", "two", "three"] {
        w.types(own);
        w.key(Key::Enter);
    }
    w.waits(0.3);
    assert_eq!(w.told(), []);
    assert_eq!(w.faults(), [""; 0]);
    let held = |w: &Window| w.rt.state.talk.as_ref().unwrap().held.clone();
    w.click("held-remove-0");
    assert_eq!(held(&w), ["two", "three"]);
    w.click("held-send-1");
    assert_eq!(w.told(), [Request::Say("three".into())]);
    w.types("draft");
    w.click("held-edit-0");
    assert!(held(&w).is_empty());
    assert_eq!(w.written(), "two\n\ndraft");
    assert!(w.rt.state.edit.focused);
}

#[test]
fn the_context_tells_what_was_used_and_makes_room() {
    let mut own = session();
    own.limit = Some(100_000);
    let mut w = Window::opened(WIDE, own);
    let usage = |input, output, context| {
        Event::Usage(Usage {
            input,
            output,
            context,
            ..Usage::default()
        })
    };
    w.happens(Event::TurnStarted);
    w.happens(usage(20_000, 1_000, 21_000));
    w.ends();
    w.happens(Event::TurnStarted);
    w.happens(usage(50_000, 3_000, 40_000));
    w.click("context");
    w.waits(0.3);
    assert!(w.tells("This turn: 30.0k in, 2.0k out"));
    w.key(Key::Escape);
    w.ends();
    w.click("context");
    w.waits(0.3);
    for words in [
        "40% used: 40.0k of 100k tokens",
        "Last turn: 30.0k in, 2.0k out",
        "Session: 50.0k in, 3.0k out",
    ] {
        assert!(w.tells(words), "{words}");
    }
    assert_eq!(w.faults(), [""; 0]);
    w.key(Key::Down);
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!(w.told(), [Request::Compact]);
}

#[test]
fn a_step_says_how_long_it_took_from_a_second_on() {
    let mut w = Window::live();
    w.rt.update(|app, _| app.unfolded = true);
    w.happens(Event::Heard("go".into()));
    for (id, code, millis) in [("long", 0, 72_000), ("short", 0, 900), ("fails", 2, 3_000)] {
        let tool = Tool::Run {
            command: format!("run {id}"),
        };
        let output = "x\n".into();
        let finish = Finish::Ran {
            code,
            output,
            millis,
        };
        w.does(id, tool, finish);
    }
    w.ends();
    assert!(w.has("took-long") && w.has("took-fails") && !w.has("took-short"));
    assert!(w.tells("1m 12s") && w.tells("3s"));
}

#[test]
fn the_branch_opens_the_changes() {
    let mut w = Window::opened(WIDE, session());
    let git = GitState {
        head: "main".into(),
        changed: 2,
        ..GitState::default()
    };
    w.hears(Down::Compared(Compared {
        git: Some(git),
        ..Compared::default()
    }));
    w.click("branch-button");
    w.waits(0.3);
    assert!(w.rt.state.shows_changes());
}

/// Each state that a change to the window has to be looked at in.
#[test]
fn every_part_holds_in_every_state_of_the_system() {
    let mut own = session();
    own.limit = Some(100_000);
    for state in 0..32 {
        let is = |bit: u32| state >> bit & 1 == 1;
        let [light, minimal, contrast, still, away] = std::array::from_fn(|at| is(at as u32));
        let mut w = Window::opened(WIDE, own.clone());
        w.rt.set_system_increased_contrast(contrast);
        w.rt.set_system_reduced_motion(still);
        w.rt.window_focus(!away);
        w.rt.update(move |app, tx| {
            app.prefs.look = if light { Look::Light } else { Look::Dark };
            app.prefs.minimal = minimal;
            tx.instant();
        });
        w.happens(Event::TurnStarted);
        w.happens(Event::Heard("go".into()));
        w.patches("p", vec![change("/a.rs", Edit::Added("x\n".into()))]);
        w.is_asked(1, &[("reason", "x")]);
        let found = w.faults();
        let names = "light, minimal, contrast, still, away";
        assert!(found.is_empty(), "{names} {state:05b}: {found:#?}");
        for key in ["side", "prompt", "answer-1", "context", "more-button"] {
            assert!(w.has(key), "{key} in {state:05b}");
        }
        // The list is of glass for whoever asks for no plain ground.
        let shown = cfg!(target_os = "macos") && !minimal && !contrast;
        assert_eq!(w.has("side-coat"), shown, "{state:05b}");
    }
}
