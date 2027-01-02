//! Unit tests for desktop `@file` mentions, `/` command completion, and `Ctrl+K` command palette (`offers.rs`).

use super::super::tests::*;
use super::*;
use skel_events::Event;

fn files(w: &mut Window, all: &[&str]) {
    let all: Vec<String> = all.iter().map(ToString::to_string).collect();
    w.rt.update(move |app, _| {
        app.files = Files::with(all);
        app.files_of = Some("/".into());
    });
}

fn found(w: &Window) -> Vec<String> {
    let of = |own: Found| match own {
        Found::Session(own) => own.id,
        Found::Message(own) => own.words,
        Found::Deed(own) => own.words.to_owned(),
        Found::Saved(own) => own.asked,
        Found::Search(words) => format!("search {words}"),
        Found::Said(_, around) => around,
    };
    w.rt.state.found().into_iter().map(of).collect()
}

#[test]
fn a_file_is_named_by_its_letters_and_nothing_is_sent() {
    let mut w = Window::opened((1100.0, 760.0), session());
    files(&mut w, &["src/parse.rs", "src/print.rs", "README.md"]);
    w.types("look at @pr");
    assert!(w.has("mentions") && w.has("offer-0"));
    w.key(Key::Down);
    w.key(Key::Up);
    w.key(Key::Enter);
    assert_eq!(w.written(), "look at src/print.rs ");
    assert!(!w.has("offers") && w.told().is_empty());
    // By a click, in the middle of a message, with the lines that are meant.
    w.types("and @parse#2-4");
    w.click("offer-0");
    assert_eq!(w.written(), "look at src/print.rs and src/parse.rs:2-4 ");
    assert!(w.rt.state.edit.focused);
    // An address is no file. What was closed stays closed until something is written.
    w.types("me@pa");
    assert!(!w.has("offers"));
    w.types(" @none");
    assert!(w.has("mentions") && !w.has("offer-0"));
    w.types(" @pa");
    w.key(Key::Escape);
    assert!(!w.has("offers"));
    w.key(Key::Enter);
    assert_eq!(w.told().len(), 1, "a closed list takes no Enter");
}

#[test]
fn a_command_is_done_and_never_sent() {
    let mut w = Window::live();
    w.types("/");
    assert!(w.has("commands") && w.has("offer-0"));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    // Only what there is something to do to: no room is made while a turn runs.
    w.types("comp");
    assert!(!w.has("offers"));
    w.happens(done());
    assert!(w.has("offer-0"));
    w.key(Key::Enter);
    assert_eq!((w.written(), w.told()), ("", vec![Request::Compact]));
    // Tab only writes it out. More after it is no command, and no message either.
    let mut w = Window::opened((1100.0, 760.0), session());
    w.types("/he");
    w.key(Key::Tab);
    assert_eq!(w.written(), "/help");
    w.types(" me");
    w.key(Key::Enter);
    assert!(w.has("no-command") && w.told().is_empty());
    assert_eq!(w.written(), "/help me");
}

#[test]
fn escape_closes_the_list_and_answers_no_question() {
    let mut w = Window::live();
    w.types("/");
    w.is_asked(1, &[]);
    w.key(Key::Escape);
    assert!(!w.has("offers") && w.told().is_empty());
    w.key(Key::Escape);
    assert_eq!(w.told(), answers(1, false));
}

#[test]
fn the_palette_finds_commands_and_sessions() {
    let mut w = Window::opened((1100.0, 760.0), session());
    lists(&mut w.rt, 10, false);
    w.chord('k', false);
    w.waits(0.3);
    assert!(w.has("palette") && !w.rt.state.edit.focused);
    let audit = w.rt.a11y_audit();
    assert!(audit.is_empty(), "{audit:#?}");
    // Before anything is written it has the commands and the newest sessions.
    assert!(found(&w).iter().any(|own| own == "New session"));
    w.types("changes");
    assert_eq!(found(&w), ["Show the changes", "search changes"]);
    w.key(Key::Enter);
    w.waits(0.3);
    assert!(!w.has("palette") && w.rt.state.changes);
    assert_eq!((w.written(), w.told()), ("", vec![]));
    // The key that opened it closes it, and so does Escape.
    for closes in [true, false] {
        w.chord('k', false);
        w.waits(0.3);
        w.types("no such thing");
        // Only what was said can still have it. There is no engine here that knows.
        if closes {
            assert_eq!(found(&w), ["search no such thing"]);
            w.key(Key::Enter);
        }
        assert!(found(&w).is_empty());
        assert!(w.has("palette"));
        match closes {
            true => w.chord('k', false),
            false => w.key(Key::Escape),
        }
        w.waits(0.3);
        assert!(!w.has("palette") && w.rt.state.edit.focused);
    }
}

#[test]
fn a_question_under_the_palette_takes_no_key() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.chord('k', false);
    w.waits(1.0);
    w.types("1");
    w.key(Key::Escape);
    assert_eq!(w.told(), []);
    // A key that is pressed twice closes it, and answers nothing.
    w.key(Key::Text("1".into()));
    assert_eq!(w.told(), []);
}

#[test]
fn every_action_of_the_palette_can_be_done_from_it() {
    for at in 0..deeds::ALL.len() {
        let mut w = Window::opened((1100.0, 760.0), session());
        w.happens(Event::Heard("x".into()));
        let own = &deeds::ALL[at];
        if !(own.can)(&w.rt.state) || own.name == "quit" {
            continue;
        }
        w.chord('k', false);
        w.waits(0.2);
        w.types(own.words);
        assert!(found(&w).contains(&own.words.to_owned()), "{}", own.words);
        w.key(Key::Enter);
        w.waits(0.3);
        assert!(!w.has("palette"), "{}", own.words);
    }
}
