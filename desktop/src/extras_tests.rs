//! What makes writing and reading easier: messages that wait, kept prompts, the person's own keys, the
//! tree of files, and what a question says of the sandbox.

use skel_events::Piece;

use super::*;
use crate::keys::shortcut;

fn writes(own: &mut Window) {
    own.happens(Event::Preview(Piece::Text("an answer".into())));
}

fn chord(own: &mut Window, key: Key, shift: bool) {
    let mut mods = Mods::NONE;
    match cfg!(target_os = "macos") {
        true => mods.cmd = true,
        false => mods.ctrl = true,
    }
    mods.shift = shift;
    own.rt.key(KeyEvent { key, mods });
    own.waits(0.05);
}

fn say(text: &str) -> Request {
    Request::Say(text.into())
}

#[test]
fn enter_waits_or_cuts_and_with_ctrl_it_is_the_other_way() {
    let mut own = Window::live();
    writes(&mut own);
    own.types("a");
    own.key(Key::Enter);
    assert_eq!(own.told(), []);
    own.types("b");
    chord(&mut own, Key::Enter, false);
    assert_eq!(own.told(), [say("b")]);
    own.rt.update(|app, tx| app.set_cuts(true, tx));
    own.types("c");
    own.key(Key::Enter);
    assert_eq!(own.told(), [say("c")]);
    own.types("d");
    chord(&mut own, Key::Enter, false);
    assert_eq!(own.told(), []);
    let held = |own: &Window| own.rt.state.talk.as_ref().unwrap().held.clone();
    assert_eq!(held(&own), ["a", "d"]);
    // By key, from what moves it.
    own.rt.update(|_, tx| tx.focus("held-move-1", true));
    own.waits(0.05);
    own.key(Key::Up);
    assert_eq!(held(&own), ["d", "a"]);
    own.key(Key::Up);
    assert_eq!(held(&own), ["d", "a"]);
    own.key(Key::Down);
    assert_eq!(held(&own), ["a", "d"]);
    own.happens(Event::Answer("an answer".into()));
    assert_eq!(own.told(), [say("a"), say("d")]);
}

#[test]
fn a_message_that_waits_goes_along_with_the_pointer() {
    let mut own = Window::live();
    writes(&mut own);
    for text in ["a", "b", "c"] {
        own.types(text);
        own.key(Key::Enter);
    }
    let all = own.rt.elements();
    let grip = all
        .iter()
        .find(|own| own.key.as_deref() == Some("held-move-0"));
    let [x, y, w, h] = grip.unwrap().rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    own.rt.pointer_down(x, y);
    own.rt.pointer_move(x, y + 2.0 * HELD);
    own.waits(0.05);
    own.rt.pointer_up(x, y + 2.0 * HELD);
    own.waits(0.05);
    let talk = own.rt.state.talk.as_ref().unwrap();
    assert_eq!(talk.held, ["b", "c", "a"]);
    assert_eq!(own.rt.state.dragged, None);
}

#[test]
fn a_question_says_what_the_sandbox_does_with_the_command() {
    let place = |facts: &[(&str, &str)], sandbox: &str, title: &str| {
        let Event::Ask(mut ask) = ask(1, "ls", facts) else {
            panic!("no question");
        };
        ask.title = title.into();
        let session = Session {
            sandbox: sandbox.into(),
            ..session()
        };
        card::sandboxed(&ask, &session)
    };
    let run = "Run this command?";
    let of = |facts: &[(&str, &str)], sandbox: &str| place(facts, sandbox, run).unwrap();
    let out = [("runs", "outside the sandbox")];
    assert!(of(&out, "workspace-write").starts_with("Runs outside the sandbox"));
    assert!(of(&[], "workspace-write").starts_with("Stays in the sandbox."));
    let more = [("also allows", "may use the network")];
    assert!(of(&more, "workspace-write").contains("allows more"));
    assert!(of(&[], "danger-full-access").contains("no sandbox"));
    let wide = [("runs", "in a wider sandbox: it may edit any file")];
    assert!(of(&wide, "read-only").starts_with("Runs in a wider sandbox"));
    // Of an address, and of what is typed to a command, it says nothing.
    assert_eq!(place(&[], "read-only", "Allow this network access?"), None);

    let mut own = Window::live();
    own.is_asked(1, &out);
    assert!(own.has("ask-sandbox"));
}

#[test]
fn an_answer_that_does_not_go_out_leaves_the_question() {
    let mut own = Window::live();
    own.is_asked(1, &[]);
    let (_, asked, _) = Engine::pretend();
    // Nobody reads the pipe any more.
    drop(std::mem::replace(&mut own.asked, asked));
    own.key(Key::Text("1".into()));
    assert!(own.has("ask-unsent"));
    assert_eq!(own.rt.state.talk.as_ref().unwrap().front(), Some(1));
}

#[test]
fn how_long_a_question_waits_is_said() {
    let mut own = Window::live();
    own.is_asked(1, &[]);
    assert_eq!(own.rt.state.asked_for(), None);
    let talk = own.rt.state.talk.as_mut().unwrap();
    talk.cards[0].since -= 65 * 60_000;
    assert_eq!(own.rt.state.asked_for().as_deref(), Some("1 h 5 min"));
    // What is over it says it too.
    own.rt.update(|app, tx| app.grow(tx));
    own.waits(0.1);
    assert!(own.has("beside-asked"));
}

#[test]
fn a_kept_prompt_and_a_skill_come_by_their_names() {
    let session = Session {
        skills: vec![("notes".into(), "Write notes".into())],
        ..session()
    };
    let mut own = Window::opened((1100.0, 760.0), session);
    own.types("Look at it twice");
    own.rt.update(|app, tx| app.name_prompt(tx));
    own.types("new");
    own.key(Key::Enter);
    assert!(own.has("prompt-refused"), "that is a command");
    own.types("er");
    own.key(Key::Enter);
    assert_eq!(own.rt.state.dialog, None);
    assert_eq!(own.written(), "Look at it twice");
    own.rt.update(|app, _| app.edit = TextEdit::new(""));
    own.rt.update(|app, tx| app.write(tx));
    own.types("/newer");
    own.key(Key::Enter);
    assert_eq!(own.written(), "Look at it twice");
    assert_eq!(own.told(), []);
    own.key(Key::Enter);
    assert_eq!(own.told(), [say("Look at it twice")]);
    own.types("/notes");
    own.key(Key::Enter);
    assert!(own.written().starts_with("Use the skill `notes`"));
    assert_eq!(own.told(), []);
    // One that was approved meanwhile is there too.
    own.rt.update(|app, _| app.edit = TextEdit::new(""));
    own.rt.update(|app, tx| app.write(tx));
    own.happens(Event::Skills(vec![("deploy".into(), "Deploy".into())]));
    own.types("/dep");
    assert_eq!(own.rt.state.offers().len(), 1);
}

#[test]
fn the_person_chooses_a_key_in_the_settings() {
    let mut own = Window::opened((1100.0, 760.0), session());
    own.rt.update(|app, tx| app.open_settings(Tab::Keys, tx));
    own.waits(0.2);
    let at = keys::FIND;
    own.rt.update(move |app, tx| app.ask_key(at, tx));
    own.waits(0.05);
    chord(&mut own, Key::Text("n".into()), false);
    assert!(own.has("key-refused"), "a new session has it");
    assert_eq!(own.rt.state.asks_key, Some(at));
    chord(&mut own, Key::Text("f".into()), true);
    assert_eq!(keys::ALL[at].written(), shortcut!("shift+f"));
    assert_eq!(own.rt.state.asks_key, None);
    own.rt.update(|app, tx| app.close_settings(tx));
    own.waits(0.1);
    chord(&mut own, Key::Text("f".into()), false);
    assert!(!own.rt.state.find.is_open());
    chord(&mut own, Key::Text("f".into()), true);
    assert!(own.rt.state.find.is_open());
    own.rt.update(move |app, tx| app.reset_keys(Some(at), tx));
    assert_eq!(keys::ALL[at].written(), shortcut!("f"));
}

#[test]
fn the_tree_opens_a_file_beside_the_session() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir(folder.path().join("src")).unwrap();
    std::fs::write(folder.path().join("src/a.rs"), "fn a() {}\n").unwrap();
    let session = Session {
        cwd: folder.path().into(),
        ..session()
    };
    let mut own = Window::opened((1100.0, 760.0), session);
    let wake: Waker = std::sync::Arc::new(|| {});
    own.rt.update(move |app, _| app.wake = Some(wake));
    own.rt.update(|app, tx| app.open_tree(tx));
    for _ in 0..100 {
        own.waits(0.05);
        if own.has("tree-0") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    own.click("tree-0");
    own.click("tree-1");
    let front = own.rt.state.beside.front().unwrap();
    assert_eq!(front.name(), "a.rs");
    for _ in 0..100 {
        own.waits(0.05);
        if own.has("beside-outside") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    own.click("beside-outside");
    let asked = own.rt.take_path_requests();
    let real = folder.path().canonicalize().unwrap().join("src/a.rs");
    assert_eq!(
        asked.iter().map(|own| &own.path).collect::<Vec<_>>(),
        [&real]
    );
    // There is one tree, however often it is asked for.
    own.rt.update(|app, tx| app.open_tree(tx));
    assert_eq!(own.rt.state.beside.tabs().len(), 2);
}
