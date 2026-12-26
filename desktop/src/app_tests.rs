use std::path::Path;
use std::sync::mpsc;

use rune::Env;
use rune::Mods;
use rune::Runtime;
use skel_events::Ask;
use skel_events::Event;
use skel_events::Session;
use skel_events::Subject;

use super::*;

/// A window without a screen, and the far ends of its session's pipe.
struct Window {
    rt: Runtime<App>,
    asked: mpsc::Receiver<Up>,
    says: mpsc::Sender<Word>,
    now: f64,
}

fn profile(name: &str, confirms: Confirms) -> Profile {
    Profile {
        name: name.into(),
        confirms,
        ..Profile::default()
    }
}

fn session() -> Session {
    Session {
        profile: "p".into(),
        model: "m".into(),
        route: "example.com".into(),
        sandbox: "workspace-write".into(),
        approvals: "on-request".into(),
        thread_id: "t".into(),
        cwd: "/".into(),
        ..Session::default()
    }
}

fn runtime(size: (f32, f32)) -> Runtime<App> {
    crate::theme::register();
    let mut state = App::new(Err("no engine here".into()), Some("/".into()));
    // Nothing of these tests is remembered.
    state.prefs_file = None;
    state.known = Known::Is(Home {
        profiles: vec![
            profile("claude", Confirms::TeamCredits),
            profile("p", Confirms::Nothing),
        ],
        ..Home::default()
    });
    crate::window(state, false).headless_runtime(size, Env::new(true, 1.0))
}

impl Window {
    /// One with a session that has a turn running.
    fn live() -> Self {
        Self::sized((1100.0, 760.0))
    }

    fn sized(size: (f32, f32)) -> Self {
        let mut rt = runtime(size);
        let (engine, asked, says) = Engine::pretend();
        rt.update(move |app, _| {
            app.engine = Some(engine);
            app.opened = Some(Open {
                profile: "p".into(),
                folder: "/".into(),
                ..Open::default()
            });
        });
        let mut own = Self {
            rt,
            asked,
            says,
            now: 0.0,
        };
        own.hears(Down::Opened {
            run: Run("r".into()),
            session: Box::new(session()),
        });
        own.happens(Event::TurnStarted);
        own
    }

    fn hears(&mut self, down: Down) {
        self.says.send(Word::Says(down)).unwrap();
        self.waits(0.1);
    }

    fn happens(&mut self, event: Event) {
        self.hears(Down::Event(event));
    }

    fn waits(&mut self, seconds: f64) {
        let end = self.now + seconds;
        while self.now < end {
            self.now += 1.0 / 60.0;
            self.rt.frame(self.now);
        }
    }

    /// A question that has been on the screen for a while.
    fn is_asked(&mut self, id: u64, facts: &[(&str, &str)]) {
        self.happens(ask(id, "ls", facts));
        self.is_shown(id);
        self.waits(1.0);
    }

    /// No screen shows anything here, so it has to be said.
    fn is_shown(&mut self, id: u64) {
        self.rt.update(move |app, tx| app.on_screen(id, tx));
    }

    fn key(&mut self, key: Key) {
        let mods = Mods::NONE;
        self.rt.key(KeyEvent { key, mods });
        self.waits(0.05);
    }

    fn types(&mut self, text: &str) {
        for own in text.chars() {
            self.key(Key::Text(own.to_string()));
        }
    }

    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.waits(0.05);
    }

    /// What the engine was asked since the last time.
    fn told(&self) -> Vec<Request> {
        let own = self.asked.try_iter().map(|up| match up {
            Up::Do { run, request } => {
                assert_eq!(run, Run("r".into()));
                request
            }
            other => panic!("{other:?}"),
        });
        own.collect()
    }

    fn has(&self, key: &str) -> bool {
        self.rt.find(key).is_some()
    }
}

fn ask(id: u64, command: &str, facts: &[(&str, &str)]) -> Event {
    let own = |(name, value): &(&str, &str)| ((*name).into(), (*value).into());
    Event::Ask(Ask {
        id,
        title: "Run this command?".into(),
        subject: Subject::Command(command.into()),
        facts: facts.iter().map(own).collect(),
        lasting: None,
    })
}

fn answers(id: u64, allow: bool) -> Vec<Request> {
    vec![Request::Answer {
        id,
        allow,
        lasting: false,
        why: None,
    }]
}

#[test]
fn a_click_answers_the_question_it_was_made_on_and_once() {
    let mut w = Window::live();
    w.happens(ask(1, "ls", &[]));
    // Nobody can have read it yet.
    w.click("answer-1");
    assert_eq!(w.told(), []);
    w.is_shown(1);
    w.click("answer-1");
    assert_eq!(w.told(), []);
    w.waits(1.0);
    w.click("answer-1");
    assert_eq!(w.told(), answers(1, true));
    assert!(w.rt.state.talk.as_ref().unwrap().front().is_none());
    // The next one comes up where the first was, and takes no second click of the same kind.
    w.happens(ask(2, "rm x", &[]));
    w.click("answer-1");
    assert_eq!(w.told(), []);
    // One that was meant for the first is for none.
    w.is_shown(2);
    w.waits(1.0);
    w.rt.update(|app, tx| app.answer(1, 0, tx));
    assert_eq!(w.told(), []);
}

#[test]
fn enter_alone_gives_no_guard_up() {
    let mut w = Window::live();
    w.is_asked(1, &[("runs", "outside the sandbox")]);
    w.key(Key::Enter);
    assert_eq!(w.told(), answers(1, false));
}

#[test]
fn what_is_typed_goes_to_the_message_and_answers_nothing() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.types("a1");
    w.waits(1.0);
    w.types("1");
    assert_eq!(w.told(), []);
    assert_eq!(w.rt.state.edit.text, "a11");
    // Enter ends the message, and says it to the turn.
    w.key(Key::Enter);
    assert_eq!(w.told(), [Request::Say("a11".into())]);
    assert_eq!(w.rt.state.talk.as_ref().unwrap().front(), Some(1));
}

#[test]
fn a_message_that_is_being_written_keeps_the_keys() {
    let mut w = Window::live();
    w.types("dra");
    w.is_asked(1, &[]);
    w.types("1");
    w.key(Key::Enter);
    assert_eq!(w.told(), [Request::Say("dra1".into())]);
}

#[test]
fn a_window_that_was_away_shows_its_question_anew() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.rt.update(|app, tx| on_focus(app, true, tx));
    w.click("answer-1");
    assert_eq!(w.told(), []);
    w.is_shown(1);
    w.waits(1.0);
    w.click("answer-1");
    assert_eq!(w.told(), answers(1, true));
}

#[test]
fn a_long_request_is_read_to_its_end_before_it_is_allowed() {
    let mut w = Window::live();
    let command: Vec<_> = (0..200).map(|at| format!("echo {at}")).collect();
    w.happens(ask(1, &command.join("\n"), &[]));
    w.is_shown(1);
    w.waits(1.0);
    w.click("answer-1");
    w.key(Key::Text("1".into()));
    assert_eq!(w.told(), []);
    let (x, y) = w.rt.find("ask-1-3").unwrap();
    for _ in 0..60 {
        w.rt.wheel(x, y, -200.0);
        w.waits(0.05);
    }
    w.waits(0.5);
    let card = w.rt.state.talk.as_ref().unwrap().cards.front().unwrap();
    assert!(card.is_seen(), "the end was not reached");
    w.click("answer-1");
    assert_eq!(w.told(), answers(1, true));
}

#[test]
fn a_reason_is_sent_with_the_no() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.click("answer-3");
    assert!(w.has(WHY) && w.told().is_empty());
    w.types("use 1 file");
    w.key(Key::Enter);
    let no = Request::Answer {
        id: 1,
        allow: false,
        lasting: false,
        why: Some("use 1 file".into()),
    };
    assert_eq!(w.told(), [no]);
}

#[test]
fn a_reason_is_kept_when_its_question_goes_away() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.click("answer-3");
    w.types("not that");
    w.happens(Event::Withdrawn { id: 1 });
    assert_eq!(w.rt.state.edit.text, "not that");
    assert!(!w.has(WHY) && w.told().is_empty());
}

#[test]
fn an_engine_that_is_gone_takes_its_questions_along() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.says.send(Word::Gone(Some("killed".into()))).unwrap();
    w.waits(1.0);
    assert!(!w.has(CARD) && w.has("over-resume"));
    assert_eq!(
        w.rt.state.stage,
        Stage::Over {
            why: Some("killed".into())
        }
    );
    w.key(Key::Text("1".into()));
    w.key(Key::Enter);
    assert_eq!(w.told(), []);
}

#[test]
fn escape_stops_the_turn_and_not_a_question() {
    let mut w = Window::live();
    w.key(Key::Escape);
    assert_eq!(w.told(), [Request::Interrupt]);
    w.is_asked(1, &[]);
    w.key(Key::Escape);
    assert_eq!(w.told(), answers(1, false));
}

#[test]
fn closing_asks_first_while_something_runs() {
    let mut w = Window::live();
    w.rt.request_close();
    w.waits(0.5);
    assert!(w.has("leave-stay") && w.told().is_empty());
    w.click("leave-stay");
    w.waits(0.5);
    assert!(!w.has("leave-stay") && w.rt.state.engine.is_some());
    w.rt.request_close();
    w.waits(0.5);
    w.click("leave-stop");
    assert_eq!(w.told(), [Request::Quit]);
}

#[test]
fn a_turn_that_ends_by_itself_leaves_nothing_to_ask() {
    let mut w = Window::live();
    w.click("new-session");
    w.waits(0.5);
    assert!(w.has("leave-stay") && w.told().is_empty());
    let ended = Event::TurnEnded {
        end: skel_events::End::Done,
        unread: vec![],
    };
    w.happens(ended);
    w.waits(0.5);
    assert!(!w.has("leave-stay"));
    assert_eq!(w.told(), [Request::Quit]);
}

#[test]
fn the_next_session_waits_until_the_last_is_saved() {
    let mut w = Window::live();
    let ended = Event::TurnEnded {
        end: skel_events::End::Done,
        unread: vec![],
    };
    w.happens(ended);
    w.click("new-session");
    assert_eq!(w.told(), [Request::Quit]);
    assert!(w.rt.state.talk.is_some());
    let over = Down::Over {
        code: 0,
        error: None,
    };
    w.hears(over);
    w.says.send(Word::Gone(None)).unwrap();
    w.waits(0.5);
    assert_eq!(w.rt.state.stage, Stage::Home);
    // The page of what to open, which finds no engine here.
    assert!(w.rt.state.talk.is_none() && w.has("home-again"));
}

#[test]
fn a_session_opens_only_with_what_was_confirmed_for_it() {
    let mut rt = runtime((1100.0, 760.0));
    let ready = || {
        Known::Is(Standing::Ready {
            labels: vec!["own".into()],
        })
    };
    rt.update(move |app, _| {
        let app: &mut App = app;
        app.standings.insert("claude".into(), Known::Asked);
        app.choose("claude");
        assert!(app.wanted().is_err(), "it is not checked yet");
        for unfit in [
            Standing::SignedOut { login: "l".into() },
            Standing::WrongAccount {
                why: "w".into(),
                login: "l".into(),
            },
            Standing::CreditsOn { why: "w".into() },
            Standing::Unknown { why: "w".into() },
        ] {
            app.form.confirmed = true;
            app.standings.insert("claude".into(), Known::Is(unfit));
            assert!(app.wanted().is_err());
        }
        app.form.confirmed = false;
        app.standings.insert("claude".into(), ready());
        assert!(app.wanted().is_err(), "nothing was confirmed");
        app.form.confirmed = true;
        let open = app.wanted().unwrap();
        assert!(open.team_credits_disabled && open.chatgpt_account.is_none());
        // It was said of this account, and of no other profile.
        app.choose("p");
        assert!(!app.form.confirmed);
        let open = app.wanted().unwrap();
        assert!(!open.team_credits_disabled && open.chatgpt_account.is_none());
        app.choose("claude");
        assert!(app.wanted().is_err());
        if let Known::Is(home) = &mut app.known {
            home.profiles[0].confirms = Confirms::ChatgptAccount;
        }
        app.form.confirmed = true;
        let open = app.wanted().unwrap();
        assert!(!open.team_credits_disabled);
        assert_eq!(open.chatgpt_account.as_deref(), Some("own"));
    });
}

#[test]
fn what_was_confirmed_counts_for_one_session() {
    let mut rt = runtime((1100.0, 760.0));
    rt.update(|app, tx| {
        let ready = Standing::Ready { labels: vec![] };
        app.standings.insert("claude".into(), Known::Is(ready));
        app.choose("claude");
        app.form.confirmed = true;
        app.open_form(tx);
        assert!(!app.form.confirmed);
        // To go on with that session it has to be said again.
        app.again(tx);
        assert!(!app.form.confirmed && app.wanted().is_err());
        assert_eq!(app.stage, Stage::Home);
    });
}

#[test]
fn the_form_says_what_is_missing() {
    let mut rt = runtime((1100.0, 760.0));
    rt.update(|app, _| {
        app.standings.insert("p".into(), Known::Asked);
        app.choose("p");
        assert_eq!(app.wanted().unwrap().folder, Path::new("/"));
        app.form.folder = TextEdit::new("here");
        assert_eq!(app.wanted(), Err("Name a folder, from / or ~"));
        app.form.folder = TextEdit::new("/no/such/folder");
        assert_eq!(app.wanted(), Err("There is no such folder"));
        app.form.folder = TextEdit::new("/");
        let missing = Standing::None {
            missing: Some("KEY".into()),
        };
        app.standings.insert("p".into(), Known::Is(missing));
        assert_eq!(app.wanted(), Err("The key is missing"));
        app.form.profile = Some("gone".into());
        assert_eq!(app.wanted(), Err("Choose a profile"));
    });
}

#[test]
fn a_question_that_gets_no_answer_says_so() {
    let mut rt = runtime((1100.0, 760.0));
    rt.update(|app, _| {
        app.known = Known::Asked;
        app.look();
        assert!(matches!(&app.known, Known::Failed(why) if why == "no engine here"));
        app.check("p");
        assert!(matches!(&app.standings["p"], Known::Failed(_)));
        // One that dies in the middle leaves nothing that is still waited for.
        let (engine, _asked, says) = Engine::pretend();
        app.desk = Some(engine);
        app.look();
        app.check("p");
        assert!(matches!(app.known, Known::Asked));
        says.send(Word::Gone(Some("why".into()))).unwrap();
        assert!(app.hear_desk());
        assert!(matches!(&app.known, Known::Failed(why) if why == "why"));
        assert!(matches!(&app.standings["p"], Known::Failed(why) if why == "why"));
        assert!(app.desk.is_none());
    });
}

#[test]
fn only_addresses_on_the_web_open() {
    for good in ["https://example.com", "http://127.0.0.1:1/a?b#c"] {
        assert!(is_web(good), "{good}");
    }
    for bad in [
        "file:///etc/passwd",
        "/etc/passwd",
        "javascript:alert(1)",
        "vscode://open",
        "https://",
        "https://good.com@evil.com",
        "https://evil.com\\@good.com",
        "https://a b",
        "https://exam\u{202e}ple.com",
        " https://example.com",
    ] {
        assert!(!is_web(bad), "{bad}");
    }
}

#[test]
fn every_page_can_be_read_out_and_used_by_key() {
    for size in [(1100.0, 760.0), (420.0, 500.0)] {
        let mut rt = runtime(size);
        for step in 0..30 {
            rt.frame(f64::from(step) / 60.0);
        }
        let found = rt.a11y_audit();
        assert!(found.is_empty(), "{size:?}: {found:#?}");
        let mut w = Window::sized(size);
        w.is_asked(1, &[("reason", "x")]);
        let found = w.rt.a11y_audit();
        assert!(found.is_empty(), "{size:?}: {found:#?}");
        for key in ["prompt", "answer-1", "answer-3", "more-button"] {
            assert!(w.has(key), "{key} at {size:?}");
        }
    }
}
