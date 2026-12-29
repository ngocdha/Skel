use std::sync::mpsc;

use super::super::tests::*;
use super::*;
use skel_events::Event;
use skel_events::Session;

/// The far ends of the pipe of a session that is open.
struct End {
    run: &'static str,
    asked: mpsc::Receiver<Up>,
    says: mpsc::Sender<Word>,
}

impl End {
    fn told(&self) -> Vec<Request> {
        let own = self.asked.try_iter().map(|up| match up {
            Up::Do { run, request } => {
                assert_eq!(run.0, self.run, "it went to another session");
                request
            }
            other => panic!("{other:?}"),
        });
        own.collect()
    }

    fn says(&self, w: &mut Window, event: Event) {
        self.says.send(Word::Says(Down::Event(event))).unwrap();
        w.waits(0.1);
    }
}

fn called(id: &'static str) -> Session {
    Session {
        thread_id: id.into(),
        ..session()
    }
}

/// The person begins another session, and says something in it.
fn begins(w: &mut Window, run: &'static str) -> End {
    w.click("new-session");
    assert!(w.rt.state.talk.is_none());
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| app.engine = Some(engine));
    let own = End { run, asked, says };
    let opened = Down::Opened {
        run: Run(run.into()),
        session: Box::new(called(run)),
    };
    own.says.send(Word::Says(opened)).unwrap();
    w.waits(0.1);
    own.says(w, Event::TurnStarted);
    own.says(w, Event::Heard(format!("work of {run}")));
    own
}

/// A window with a session `t` that works, and then `two`, which is in front.
fn both() -> (Window, End) {
    let mut w = Window::live();
    w.happens(Event::Heard("work of t".into()));
    let two = begins(&mut w, "two");
    (w, two)
}

fn order(w: &Window) -> Vec<String> {
    let all = w.rt.state.open_sessions();
    all.into_iter().map(|own| own.id).collect()
}

fn done() -> Event {
    Event::TurnEnded {
        end: skel_events::End::Done,
        unread: vec![],
    }
}

fn front(w: &Window) -> &str {
    let talk = w.rt.state.talk.as_ref();
    talk.map_or("", |talk| &talk.session.thread_id)
}

#[test]
fn a_session_goes_on_while_another_one_is_in_front() {
    let (mut w, two) = both();
    // Nothing was asked and nothing was ended.
    assert!(!w.has("leave-stay") && w.told().is_empty());
    assert_eq!(
        (front(&w), order(&w)),
        ("two", vec!["t".into(), "two".into()])
    );
    assert!(w.has("open") && w.has("saved-t") && w.has("saved-two"));
    w.happens(done());
    let sessions = w.rt.state.open_sessions();
    assert_eq!(sessions[0].at, Some(Attention::Done));
    assert_eq!(sessions[1].at, Some(Attention::Working));
    // It says that it is done until the person looks.
    w.click("saved-t");
    w.waits(0.1);
    assert_eq!(front(&w), "t");
    assert_eq!(w.rt.state.open_sessions()[0].at, Some(Attention::Idle));
    // What is said goes to the one in front, and to no other.
    w.types("more");
    w.key(Key::Enter);
    assert_eq!(
        (w.told(), two.told()),
        (vec![Request::Say("more".into())], vec![])
    );
    // OpenCode's own rows of a session have small buttons, which are not looked at here.
    let mut found = w.rt.a11y_audit();
    found.retain(|own| {
        own.key
            .as_deref()
            .is_some_and(|key| key.starts_with("saved"))
    });
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_question_aside_waits_and_comes_first_in_the_list() {
    let (mut w, two) = both();
    let three = begins(&mut w, "three");
    two.says(&mut w, ask(1, "rm x", &[]));
    assert_eq!(order(&w), ["two", "t", "three"]);
    // It takes no key and no click while it is not on the screen.
    w.rt.update(|app, tx| {
        app.on_screen(1, tx);
        app.answer(1, 0, tx);
    });
    w.waits(1.0);
    w.key(Key::Escape);
    assert_eq!(two.told(), []);
    assert_eq!(three.told(), [Request::Interrupt]);
    // The key for it goes there. What was pressed for something else does not count yet.
    w.chord('j', false);
    assert_eq!(front(&w), "two");
    w.key(Key::Enter);
    w.key(Key::Text("1".into()));
    assert_eq!(two.told(), []);
    w.is_shown(1);
    w.waits(1.0);
    w.key(Key::Text("1".into()));
    assert_eq!(two.told(), answers(1, true));
    assert!(w.told().is_empty() && three.told().is_empty());
}

#[test]
fn questions_of_two_sessions_with_one_number_are_two_questions() {
    let (mut w, two) = both();
    two.says(&mut w, ask(1, "ls", &[]));
    w.is_shown(1);
    w.waits(1.0);
    // The same number in the session aside.
    w.happens(ask(1, "rm -r x", &[]));
    w.click("saved-t");
    // It was on no screen yet, whatever the other one was.
    w.click("answer-1");
    w.waits(1.0);
    assert_eq!((w.told(), two.told()), (vec![], vec![]));
    assert!(w.has("ask-r-1") && !w.has("ask-two-1"));
    w.is_shown(1);
    w.waits(1.0);
    w.click("answer-2");
    assert_eq!((w.told(), two.told()), (answers(1, false), vec![]));
    // The other one is shown anew too.
    w.click("saved-two");
    w.key(Key::Text("1".into()));
    assert_eq!(two.told(), []);
}

#[test]
fn what_is_written_stays_with_its_session() {
    let (mut w, two) = both();
    w.types("for two");
    w.click("saved-t");
    assert_eq!(w.written(), "");
    w.types("for t");
    w.click("saved-two");
    assert_eq!(w.written(), "for two");
    // Words that a session did not read come back in that session.
    w.happens(Event::TurnEnded {
        end: skel_events::End::Stopped,
        unread: vec!["unread".into()],
    });
    assert_eq!(w.written(), "for two");
    w.click("saved-t");
    assert_eq!(w.written(), "unread\n\nfor t");
    // On the way out all of it is a draft.
    w.rt.update(|app, _| app.quit());
    let drafts = &w.rt.state.drafts;
    assert_eq!(drafts.of("t").as_deref(), Some("unread\n\nfor t"));
    assert_eq!(drafts.of("two").as_deref(), Some("for two"));
    assert_eq!(two.told(), [Request::Quit]);
}

#[test]
fn a_session_without_a_word_is_not_kept_aside() {
    let mut w = Window::opened((1100.0, 760.0), session());
    w.types("idea");
    w.click("new-session");
    assert_eq!(w.told(), [Request::Quit]);
    assert!(w.rt.state.asides.is_empty() && !w.has("open"));
    assert_eq!(w.rt.state.drafts.of("new in /").as_deref(), Some("idea"));
}

#[test]
fn closing_the_window_names_every_session_that_works() {
    let (mut w, two) = both();
    two.says(&mut w, done());
    // The one in front is done, and the other one is not.
    w.rt.request_close();
    w.waits(0.5);
    assert!(w.has("leave-stay") && w.reads("stops 1 session"));
    w.click("leave-stay");
    w.waits(0.5);
    w.happens(done());
    assert_eq!(w.rt.state.at_work(), 0);
    w.rt.update(|app, _| app.quit());
    assert_eq!(
        (w.told(), two.told()),
        (vec![Request::Quit], vec![Request::Quit])
    );
}

#[test]
fn an_engine_that_ends_aside_says_so_and_leaves_the_front_alone() {
    let (mut w, two) = both();
    w.types("draft");
    w.says.send(Word::Gone(Some("why".into()))).unwrap();
    w.waits(0.1);
    assert_eq!((front(&w), w.written()), ("two", "draft"));
    assert_eq!(w.rt.state.stage, Stage::Live);
    assert_eq!(w.rt.state.open_sessions()[0].at, None);
    w.click("saved-t");
    let why = Some("why".to_owned());
    assert_eq!(w.rt.state.stage, Stage::Over { why });
    // Whoever goes on leaves nothing of it.
    w.click("saved-two");
    assert_eq!(order(&w), ["two"]);
    assert_eq!(two.told(), []);
}

#[test]
fn of_many_idle_sessions_the_first_left_is_saved_and_ended() {
    let mut w = Window::live();
    w.happens(Event::Heard("work of t".into()));
    w.happens(done());
    w.waits(0.1);
    let mut ends = vec![];
    for run in ["1", "2", "3", "4", "5", "6"] {
        let own = begins(&mut w, run);
        if run != "2" {
            own.says(&mut w, done());
        }
        ends.push(own);
    }
    // Four idle ones are aside, and one that works.
    assert_eq!(w.told(), [Request::Quit]);
    assert!(ends.iter().all(|own| own.told().is_empty()));
    w.click("saved-t");
    assert_eq!(front(&w), "6", "one that is being saved is not chosen");
    w.says.send(Word::Gone(None)).unwrap();
    w.waits(0.1);
    assert_eq!(order(&w), ["1", "2", "3", "4", "5", "6"]);
    // The next one is not the one that works.
    let last = begins(&mut w, "7");
    last.says(&mut w, done());
    assert_eq!(ends[0].told(), [Request::Quit]);
    assert!(ends[1].told().is_empty());
}

#[test]
fn a_narrow_window_says_that_another_session_waits() {
    let (mut w, two) = both();
    w.rt.update(App::toggle_side);
    w.waits(0.3);
    assert!(!w.has("side") && !w.has("needed-button"));
    w.happens(ask(1, "ls", &[]));
    assert!(w.has("needed-button"));
    w.click("needed-button");
    assert_eq!(front(&w), "t");
    assert!(!w.has("needed-button") && w.has("answer-1"));
    drop(two);
}

#[test]
fn an_alert_of_a_session_aside_names_its_folder() {
    let (mut w, two) = both();
    let (says, hears) = mpsc::channel();
    w.rt.update(move |app, _| {
        app.focused = false;
        app.alert = Some(Box::new(move |what| drop(says.send(what))));
        let alerts = skel_events::Alerts {
            asked: true,
            ..skel_events::Alerts::default()
        };
        app.asides[0].watch = Watch::new(alerts);
    });
    w.happens(ask(1, "ls", &[]));
    w.waits(1.5);
    let told: Vec<_> = hears.try_iter().flatten().collect();
    assert_eq!(told, [(Alert::Asked, words::name(Path::new("/")))]);
    assert!(w.rt.state.titled().contains("needs you"));
    drop(two);
}

/// The form of a new session, with a Git repository in its folder.
fn repository() -> (tempfile::TempDir, Window) {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join(".git")).unwrap();
    let mut w = Window::over(form());
    let folder = root.path().display().to_string();
    w.rt.update(move |app, tx| {
        app.form.folder = TextEdit::new(folder);
        app.standings
            .insert("p".into(), Known::Is(Standing::None { missing: None }));
        app.choose("p");
        app.edit = TextEdit::new("  Fix it\nnow");
        tx.instant();
    });
    w.waits(0.2);
    (root, w)
}

#[test]
fn a_new_session_can_work_in_a_worktree_of_its_own() {
    let (_root, mut w) = repository();
    assert!(w.has("place-button"));
    let wanted = |w: &Window| w.rt.state.wanted().unwrap().worktree;
    assert_eq!(wanted(&w), None);
    w.rt.update(|app, tx| app.set_apart(true, tx));
    w.waits(0.1);
    assert_eq!(wanted(&w).as_deref(), Some("Fix it"));
    assert!(w.has("shared") && w.reads("new branch from the last commit"));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    // One that goes on has its folder already.
    w.rt.update(|app, _| {
        app.form.resume = Some(Listed {
            folder: "/".into(),
            ..Listed::default()
        });
    });
    assert_eq!(wanted(&w), None);
    // Nor is there one without a repository.
    w.rt.update(|app, _| {
        app.form.resume = None;
        app.form.folder = TextEdit::new("/");
    });
    w.waits(0.1);
    assert_eq!(wanted(&w), None);
    assert!(!w.has("place-button"));
}

#[test]
fn a_folder_that_is_worked_in_offers_a_worktree() {
    let (root, mut w) = repository();
    let cwd = root.path().to_path_buf();
    let (engine, _asked, says) = Engine::pretend();
    w.rt.update(move |app, _| app.engine = Some(engine));
    let opened = Down::Opened {
        run: Run("one".into()),
        session: Box::new(Session {
            cwd,
            ..called("one")
        }),
    };
    says.send(Word::Says(opened)).unwrap();
    says.send(Word::Says(Down::Event(Event::Heard("x".into()))))
        .unwrap();
    w.waits(0.2);
    w.click("new-session");
    w.rt.update(|app, tx| {
        app.known = Known::Is(Home {
            profiles: vec![skel_events::window::Profile {
                name: "p".into(),
                ..skel_events::window::Profile::default()
            }],
            ..Home::default()
        });
        tx.instant();
    });
    w.waits(0.2);
    assert!(w.reads("Both would change the same files"));
    w.click("use-worktree");
    assert!(w.rt.state.is_apart() && !w.has("use-worktree"));
}
