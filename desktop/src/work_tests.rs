//! Commits, going back, side chats, and what is read from the saved sessions.

use skel_events::Piece;
use skel_events::Said;
use skel_events::Usage;
use skel_events::commit::Commit;
use skel_events::commit::Committed;
use skel_events::commit::Loose;
use skel_events::commit::Uncommitted;
use skel_events::past::Back;
use skel_events::past::Fork;
use skel_events::past::Limit;
use skel_events::past::Limits;
use skel_events::past::Point;
use skel_events::past::Saying;
use skel_events::past::Spending;
use skel_events::past::Spent;
use skel_events::window::Compared;

use super::*;
use crate::narrow::Kind;

fn change(name: &str, edit: Edit) -> Change {
    Change {
        path: format!("/{name}").into(),
        moved_to: None,
        edit,
    }
}

fn loose(name: &str, digest: &str) -> Loose {
    Loose {
        path: format!("/{name}").into(),
        digest: digest.into(),
    }
}

/// Three files differ, and one more was changed before the session began.
fn compared(digest: &str) -> Compared {
    let own = Uncommitted {
        branch: Some("main".into()),
        head: "h".into(),
        files: vec![
            loose("a.rs", digest),
            loose("b.rs", "b"),
            loose("before.rs", "x"),
        ],
        author: Some("Ada <ada@localhost>".into()),
        notes: vec!["Hooks do not run: pre-commit".into()],
        blocked: None,
        branches: vec!["other".into()],
    };
    Compared {
        changes: vec![
            change("a.rs", Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into())),
            change("b.rs", Edit::Added("b\n".into())),
            change("c.rs", Edit::Changed("@@ -1 +1 @@\n-a\n+ a\n".into())),
        ],
        uncommitted: Some(Box::new(own)),
        ..Compared::default()
    }
}

impl Window {
    /// What the engine was asked besides requests and to compare.
    fn wants(&self) -> Vec<Up> {
        let own = self.asked.try_iter();
        own.filter(|up| !matches!(up, Up::Compare { .. })).collect()
    }

    fn talks(&self) -> &Talk {
        self.rt.state.talk.as_ref().unwrap()
    }

    fn sound(&mut self) {
        // The rows of the session and of the changes are OpenCode's.
        let own = |key: &str| {
            let all = [
                "commit", "changes-", "rewind", "point", "side-", "export", "usage",
            ];
            all.iter().any(|own| key.starts_with(own))
        };
        let mut found = self.rt.a11y_audit();
        found.retain(|issue| issue.key.as_deref().is_some_and(own));
        assert!(found.is_empty(), "{found:#?}");
    }

    /// A session with two turns behind it, in which nothing runs.
    fn saved() -> Self {
        let own = Session {
            file: Some("/s.jsonl".into()),
            resumed: true,
            earlier: vec![
                Said::Person("The same".into()),
                Said::Model("One.".into()),
                Said::Person("The same".into()),
                Said::Model("Two.".into()),
            ],
            ..session()
        };
        let mut own = Self::opened((1100.0, 760.0), own);
        // No engine is here to say it.
        own.rt.update(|app, _| {
            let profiles = vec![
                profile("claude", Confirms::TeamCredits),
                profile("p", Confirms::Nothing),
            ];
            app.known = Known::Is(Home {
                profiles,
                ..Home::default()
            });
        });
        own
    }
}

fn point(turn: &str, said: &str, files: usize) -> Point {
    Point {
        turn: turn.into(),
        said: said.into(),
        files,
        ..Point::default()
    }
}

#[test]
fn a_commit_has_the_files_that_were_chosen_as_they_were_shown() {
    let mut w = Window::opened((1100.0, 900.0), session());
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.hears(Down::Compared(compared("one")));
    w.waits(0.3);
    assert!(
        w.reads("Commit 2 files"),
        "the one from before is not chosen"
    );
    w.click("commit-open");
    w.waits(0.3);
    assert_eq!(w.focused(), crate::app::MESSAGE);
    assert!(w.reads("By Ada <ada@localhost>. Hooks do not run: pre-commit."));
    w.sound();
    // Without a message there is none.
    w.click("commit-yes");
    assert_eq!(w.wants(), []);
    w.click(crate::app::MESSAGE);
    w.types("Say b");
    w.rt.update(|app, tx| app.tick_loose(Path::new("/b.rs"), tx));
    // While they wrote a file became another one. A press right then does nothing.
    w.hears(Down::Compared(compared("two")));
    assert!(w.reads("Look at them again: a.rs"));
    w.click("commit-yes");
    assert_eq!(w.wants(), []);
    w.waits(0.6);
    w.click("commit-yes");
    let commit = Commit {
        branch: Some("main".into()),
        head: "h".into(),
        fresh: None,
        message: "Say b".into(),
        files: vec![loose("a.rs", "two")],
    };
    let run = Run("r".into());
    assert_eq!(w.wants(), [Up::Commit { run, commit }]);
    // Once is enough.
    w.click("commit-yes");
    assert_eq!(w.wants(), []);
    w.hears(Down::Committed(Committed::Refused {
        why: "no\u{202e}".into(),
    }));
    assert!(w.reads("Nothing was changed. no\\u{202e}") && w.reads("Say b"));
    w.hears(Down::Committed(Committed::Done {
        branch: "main".into(),
        commit: "abc1234".into(),
        files: 1,
        push: "git push".into(),
        note: None,
    }));
    assert!(w.reads("1 file committed to main as abc1234.") && w.reads("git push"));
    assert!(!w.has("commit-yes"));
    assert_eq!(w.talks().review.commit.message, "");
}

#[test]
fn a_new_branch_is_named_and_nothing_is_done_while_skel_works() {
    let mut w = Window::opened((1100.0, 900.0), session());
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.hears(Down::Compared(compared("one")));
    w.click("commit-open");
    w.types("Fix it: all");
    w.rt.update(|app, tx| app.commit_anew(true, tx));
    w.waits(0.2);
    assert_eq!(w.focused(), crate::app::BRANCH);
    assert_eq!(w.rt.state.past.branch.text, "fix-it-all");
    w.happens(Event::TurnStarted);
    w.click("commit-yes");
    w.rt.update(|app, tx| app.switch_branch("other", tx));
    assert_eq!(w.wants(), []);
    w.happens(done());
    w.click("commit-yes");
    let wants = w.wants();
    assert!(
        matches!(&wants[..], [Up::Commit { commit, .. }] if commit.fresh.as_deref() == Some("fix-it-all")),
        "{wants:?}"
    );
    w.hears(Down::Committed(Committed::Refused { why: "x".into() }));
    w.rt.update(|app, tx| app.switch_branch("other", tx));
    let (run, head) = (Run("r".into()), "h".into());
    let branch = "other".into();
    assert_eq!(w.wants(), [Up::Switch { run, head, branch }]);
}

#[test]
fn the_changes_can_be_narrowed_and_come_back() {
    let mut w = Window::opened((1100.0, 900.0), session());
    w.rt.update(|app, tx| app.toggle_changes(tx));
    w.hears(Down::Compared(compared("one")));
    let names =
        |w: &Window| -> Vec<String> { w.talks().review.names().map(str::to_owned).collect() };
    assert_eq!(names(&w), ["a.rs", "b.rs", "c.rs"]);
    w.rt.update(|app, tx| app.narrow_changes(|own| own.no_space = true, tx));
    w.waits(0.2);
    assert_eq!(names(&w), ["a.rs", "b.rs"]);
    assert!(w.reads("1 file differs only in white space"));
    w.sound();
    // What was seen stays seen, whatever else is shown.
    w.sees("b.rs");
    w.rt.update(|app, tx| app.narrow_changes(|own| own.kind = Kind::New, tx));
    w.waits(0.2);
    assert_eq!(names(&w), ["b.rs"]);
    assert_eq!(w.talks().review.sheet.progress(), (1, 1));
    // An answer of the engine changes nothing of what is wanted.
    w.hears(Down::Compared(compared("two")));
    assert_eq!(names(&w), ["b.rs"]);
    w.click("changes-names");
    w.types("nothing");
    w.waits(0.2);
    assert!(names(&w).is_empty() && w.reads("No file matches the filter."));
    w.rt.update(|app, tx| app.show_all_changes(tx));
    w.waits(0.2);
    assert_eq!(names(&w), ["a.rs", "b.rs", "c.rs"]);
    assert_eq!(w.talks().review.sheet.progress(), (1, 3));
}

#[test]
fn a_session_goes_back_to_the_message_that_was_meant() {
    let mut w = Window::saved();
    let rows = w.talks().feed.transcript().messages.iter();
    let own = rows.filter_map(|own| match own {
        opencode_kit::model::Message::User { id, .. } => Some(id.clone()),
        _ => None,
    });
    let first = own.collect::<Vec<_>>()[0].clone();
    w.rt.update(move |app, tx| app.rewind_to(&first, tx));
    let run = || Run("r".into());
    assert_eq!(w.wants(), [Up::Points { run: run() }]);
    // Both say the same, so the place counts too.
    let points = vec![
        point("zero", "Not shown here", 0),
        point("one", "The same", 2),
        point("two", "The same", 1),
    ];
    w.hears(Down::Points(points));
    let turn = || "one".to_owned();
    assert_eq!(
        w.wants(),
        [Up::Back {
            run: run(),
            turn: turn()
        }]
    );
    let back = Back {
        turn: turn(),
        digest: "d".into(),
        files: vec!["a.rs".into()],
        stays: vec!["b.rs changed since".into()],
        commands: vec!["make\u{202e}".into()],
        fault: None,
    };
    w.hears(Down::Back(back.clone()));
    w.waits(0.3);
    assert!(w.reads("b.rs changed since") && w.reads("make\\u{202e}"));
    assert!(w.reads("These files will be restored: a.rs"));
    w.sound();
    // A yes counts only once that could be read.
    w.click("rewind-both");
    w.waits(0.6);
    w.click("rewind-both");
    assert_eq!(w.wants(), []);
    w.rt.update(move |app, tx| app.back_shown(&back, tx));
    w.waits(0.6);
    w.click("rewind-both");
    let digest = "d".to_owned();
    let restore = Up::Restore {
        run: run(),
        turn: turn(),
        digest,
    };
    assert_eq!(w.wants(), [restore]);
    // Nothing takes it back now, and it cannot be asked twice.
    w.key(Key::Escape);
    w.click("rewind-both");
    assert!(w.rt.state.past.rewind.is_some() && w.wants().is_empty());
    // It did not work, and the question stands.
    w.hears(Down::Restored {
        why: Some("a.rs changed".into()),
    });
    assert!(w.reads("a.rs changed") && w.rt.state.stage == Stage::Live);
    w.click("rewind-words");
    let opened = w.rt.state.opened.clone().unwrap();
    let fork = Fork {
        session: "t".into(),
        before: Some(turn()),
    };
    assert_eq!((opened.fork, opened.resume), (Some(fork), None));
    // The old one is still here.
    assert!(w.rt.state.is_aside("t"));
}

#[test]
fn the_new_session_begins_with_the_words_of_the_message() {
    for again in [false, true] {
        let mut w = Window::saved();
        w.rt.update(move |app, tx| match again {
            true => app.answer_again(tx),
            false => app.rewind(tx),
        });
        w.hears(Down::Points(vec![point("two", "The same", 0)]));
        if !again {
            w.click("rewind-words");
        }
        let (engine, asked, says) = Engine::pretend();
        w.rt.update(move |app, _| {
            app.engine = Some(engine);
            app.stage = Stage::Opening;
        });
        (w.asked, w.says) = (asked, says);
        w.hears(Down::Opened {
            run: Run("r".into()),
            session: Box::new(Session {
                thread_id: "new".into(),
                ..session()
            }),
        });
        let said = vec![Request::Say("The same".into())];
        assert_eq!(w.told(), if again { said } else { vec![] });
        assert_eq!(w.written(), if again { "" } else { "The same" });
    }
}

#[test]
fn nothing_goes_back_while_skel_works() {
    let mut w = Window::saved();
    w.happens(Event::TurnStarted);
    w.rt.update(|app, tx| app.rewind(tx));
    assert!(w.rt.state.dialog.is_none() && w.wants().is_empty());
}

#[test]
fn a_side_chat_says_nothing_to_the_session() {
    let mut w = Window::saved();
    w.rt.update(|app, tx| app.ask_beside(tx));
    w.waits(0.3);
    assert_eq!(w.focused(), crate::app::ASK);
    w.sound();
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| {
        let own = app.beside.chats().next().unwrap();
        own.about = vec!["Two.".into()];
        own.pretend(engine);
    });
    w.types("Why");
    w.key(Key::Enter);
    let tell = |w: &mut Window, down: Down| {
        says.send(Word::Says(down)).unwrap();
        w.waits(0.1);
    };
    // It waits for the engine, and says what it is about.
    assert!(asked.try_recv().is_err());
    tell(
        &mut w,
        Down::Opened {
            run: Run("s".into()),
            session: Box::new(session()),
        },
    );
    let said = [Request::Say("> Two.\n\nWhy".into())];
    assert_eq!(requests(&asked, "s"), said);
    // What it wants beyond reading gets a no.
    tell(&mut w, Down::Event(ask(7, "rm x", &[])));
    let no = requests(&asked, "s");
    assert!(
        matches!(
            &no[..],
            [Request::Answer {
                id: 7,
                allow: false,
                ..
            }]
        ),
        "{no:?}"
    );
    tell(&mut w, Down::Event(Event::Answer("Because **so**.".into())));
    tell(&mut w, Down::Event(done()));
    w.waits(0.2);
    assert!(w.reads("so") && w.reads("Why"));
    w.sound();
    w.types("And now");
    w.key(Key::Enter);
    assert_eq!(requests(&asked, "s"), [Request::Say("And now".into())]);
    assert_eq!((w.told(), w.written()), (vec![], ""));
    // It is not saved, so it does not go by one key.
    w.chord('w', false);
    w.waits(0.2);
    assert!(w.rt.state.chat().is_some() && w.reads("Close this side chat?"));
    w.click("end-chat-yes");
    w.waits(0.2);
    assert!(w.rt.state.chat().is_none() && w.rt.state.dialog.is_none());
    assert_eq!(requests(&asked, "s"), [Request::Quit]);
}

#[test]
fn a_side_chat_asks_for_the_account_like_any_session() {
    let mut w = Window::saved();
    w.rt.update(|app, tx| {
        app.opened.as_mut().unwrap().profile = "claude".into();
        app.ask_beside(tx);
        let labels = vec![];
        let ready = Known::Is(Standing::Ready { labels });
        app.standings.insert("claude".into(), ready);
    });
    w.waits(0.2);
    w.rt.update(|app, _| app.past.ask = TextEdit::new("Why"));
    w.rt.update(|app, tx| app.send_ask(tx));
    let open = |w: &Window| w.rt.state.chat().is_some_and(|own| own.over.is_some());
    assert!(!open(&w) && w.has("confirm"));
    w.rt.update(|app, _| app.toggle_confirmed());
    w.rt.update(|app, tx| app.send_ask(tx));
    // There is no engine here, so that is as far as it comes.
    assert!(open(&w) && w.rt.state.form.confirmed.is_none());
}

#[test]
fn what_was_said_is_searched_only_when_it_is_asked_for() {
    let mut w = Window::opened((1100.0, 760.0), session());
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| (app.desk, app.questions) = (Some(engine), 1));
    w.chord('k', false);
    w.types("sentinel");
    assert!(asked.try_recv().is_err());
    w.key(Key::Enter);
    let words = "sentinel".to_owned();
    assert_eq!(
        asked.try_recv(),
        Ok(Up::Find {
            words: words.clone()
        })
    );
    assert!(w.reads("Searching your sessions") && w.has("palette"));
    let listed = Listed {
        id: "far".into(),
        asked: "Fix it".into(),
        name: None,
        pinned: false,
        profile: Some("p".into()),
        folder: "/".into(),
        used: 1,
        busy: false,
    };
    let sessions = vec![(listed, "… a sentinel\u{202e} here".to_owned())];
    let cut = true;
    says.send(Word::Says(Down::Saying(Saying {
        words,
        sessions,
        cut,
    })))
    .unwrap();
    w.waits(0.2);
    assert!(w.reads("a sentinel\\u{202e} here") && w.reads("There may be more"));
    w.sound();
    // Other words are another search.
    w.types("s");
    assert!(!w.reads("There may be more"));
}

#[test]
fn what_the_sessions_used_is_told_by_model_and_day() {
    let mut w = Window::opened((1100.0, 760.0), session());
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, tx| {
        (app.desk, app.questions) = (Some(engine), 1);
        app.open_settings(Tab::Usage, tx);
    });
    assert_eq!(asked.try_recv(), Ok(Up::Spend { days: 7 }));
    let row = |day: &str, model: &str, cost| Spent {
        day: day.into(),
        model: model.into(),
        profile: "p".into(),
        requests: 3,
        input: 40_000,
        cached: 30_000,
        output: 2_000,
        written: 0,
        cost,
    };
    let rows = vec![
        row("2026-12-30", "big", Some(0.5)),
        row("2026-12-30", "free", None),
        row("2026-12-29", "big", Some(1.0)),
    ];
    let spending = |days| Spending {
        days,
        rows: rows.clone(),
        sessions: 2,
        cut: true,
    };
    // The answer to another question is none to this.
    says.send(Word::Says(Down::Spending(spending(30)))).unwrap();
    w.waits(0.2);
    assert!(!w.has("usage-models"));
    says.send(Word::Says(Down::Spending(spending(7)))).unwrap();
    w.waits(0.2);
    assert!(w.reads("$1.50") && w.reads("$1.50 and more") && w.reads("2026-12-29"));
    assert!(w.reads("the real numbers are higher"));
    w.sound();
}

#[test]
fn the_context_says_how_fast_the_answer_came_and_what_is_left_of_the_plan() {
    let mut w = Window::live();
    let preview = |piece| Event::Preview(piece);
    w.happens(preview(Piece::Sent));
    w.happens(preview(Piece::Text("a".into())));
    w.rt.update(|app, _| app.now_ms += 2_000);
    let talk = |w: &mut Window, event: Event| {
        w.rt.update(move |app, _| {
            let now = app.now_ms + 2_000;
            app.talk.as_mut().unwrap().happened(event, now);
        });
    };
    let usage = |output| {
        Event::Usage(Usage {
            input: 1_000,
            output,
            context: 1_000,
            ..Usage::default()
        })
    };
    talk(&mut w, usage(100));
    let speed = w.talks().speed.unwrap();
    assert!((20..=60).contains(&speed), "{speed}");
    // One that is counted again without a new answer changes nothing.
    talk(&mut w, usage(100));
    assert_eq!(w.talks().speed, Some(speed));
    let limits = Limits(vec![Limit {
        minutes: Some(300),
        used: 18,
        resets: None,
    }]);
    w.happens(Event::Limits(limits));
    w.rt.update(crate::view::footer::context_menu);
    w.waits(0.2);
    assert!(w.reads("Plan, 5 hours: 18% used") && w.reads("tokens a second"));
}

#[test]
fn a_conversation_goes_only_to_the_file_that_was_named() {
    let mut w = Window::saved();
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, tx| {
        (app.desk, app.questions) = (Some(engine), 1);
        app.ask_export(tx);
    });
    w.waits(0.2);
    w.sound();
    w.rt.update(|app, _| app.past.export = TextEdit::new("here.md"));
    w.click("export-yes");
    assert!(w.reads("Enter a file path that starts with / or ~") && asked.try_recv().is_err());
    w.rt.update(|app, _| app.past.export = TextEdit::new("/x/here.md"));
    w.click("export-yes");
    let (session, file) = ("t".into(), "/x/here.md".into());
    assert_eq!(asked.try_recv(), Ok(Up::Export { session, file }));
    let why = Some("/x/here.md already exists".into());
    says.send(Word::Says(Down::Exported { why })).unwrap();
    w.waits(0.2);
    assert!(w.reads("already exists"));
}
