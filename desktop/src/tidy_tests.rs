//! Unit tests for desktop session renaming, search matching, archiving, and delete confirmation (`tidy.rs`).

use skel_events::Event;

use super::super::tests::*;
use super::*;

const SIZE: (f32, f32) = (1100.0, 760.0);

/// A window with these saved sessions, and what its engine for questions is asked. The session that is
/// open is called `t`.
fn window(sessions: &[(&str, bool, bool)]) -> (Window, mpsc::Receiver<Up>, mpsc::Sender<Word>) {
    let mut w = Window::opened(SIZE, session());
    w.happens(Event::Heard("first words".into()));
    let (desk, asked, says) = Engine::pretend();
    let own = |(id, pinned, busy): &(&str, bool, bool)| Listed {
        id: (*id).into(),
        asked: format!("asked {id}"),
        pinned: *pinned,
        busy: *busy,
        profile: Some("p".into()),
        folder: "/w".into(),
        ..Listed::default()
    };
    let sessions = sessions.iter().map(own).collect();
    w.rt.update(move |app, tx| {
        // One more than it ever answers here, so that it stays.
        (app.desk, app.questions) = (Some(desk), 1);
        app.known = Known::Is(Home {
            profiles: app.profiles().to_vec(),
            sessions,
            archived: true,
            ..Home::default()
        });
        tx.instant();
    });
    w.waits(0.1);
    (w, asked, says)
}

/// What was asked to be done, without the looks at the list.
fn done(asked: &mpsc::Receiver<Up>) -> Vec<(String, Tidy)> {
    let all = asked.try_iter().filter_map(|up| match up {
        Up::Tidy { id, what } => Some((id, what)),
        _ => None,
    });
    all.collect()
}

fn answers(w: &mut Window, says: &mpsc::Sender<Word>, down: Down) {
    says.send(Word::Says(down)).unwrap();
    w.waits(0.1);
}

fn tidied(id: &str, why: Option<&str>) -> Down {
    Down::Tidied {
        id: id.into(),
        why: why.map(Into::into),
    }
}

fn menu(w: &mut Window, id: &'static str) {
    let (x, y) = w.rt.find(&saved_key(id)).unwrap();
    w.rt.secondary_down(x, y);
    w.rt.secondary_up(x, y);
    w.waits(0.3);
}

/// The rows of the menu that is open, and whether each can be chosen.
fn offered(w: &Window) -> Vec<(String, bool)> {
    let all = w.rt.elements().into_iter();
    let rows = all.filter(|own| own.role == "menuitem");
    rows.map(|own| {
        let name = own.label.or(own.accessible_name).unwrap_or_default();
        (name, !own.disabled)
    })
    .collect()
}

fn choose(w: &mut Window, downs: usize) {
    for _ in 0..downs {
        w.key(Key::Down);
    }
    w.key(Key::Enter);
    w.waits(0.3);
}

#[test]
fn a_session_gets_another_name_by_key() {
    let (mut w, asked, says) = window(&[("a", false, false), ("t", false, true)]);
    w.rt.update(|_, tx| tx.focus("saved-a", true));
    w.waits(0.1);
    w.key(Key::Function(2));
    w.waits(0.3);
    assert_eq!(w.rt.state.dialog, Some(Dialog::Rename("a".into())));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    // It begins with the name that it has, which the first letter takes the place of.
    assert_eq!(w.rt.state.tidies.name.text, "asked a");
    w.types("Parser");
    w.key(Key::Enter);
    assert_eq!(w.rt.state.dialog, None);
    assert_eq!(done(&asked), [("a".into(), Tidy::Rename("Parser".into()))]);
    assert_eq!(w.told(), [], "nothing of it is for the session");
    // The session in front has its new name at once, and by an empty one what was asked first.
    for (name, called) in [("Mine", "Mine"), ("", "asked t")] {
        w.rt.update(|app, tx| app.ask_own_name(tx));
        w.waits(0.3);
        w.rt.update(move |app, tx| {
            app.tidies.name = TextEdit::new(name);
            app.rename(tx);
        });
        assert_eq!(done(&asked), [("t".into(), Tidy::Rename(name.into()))]);
        answers(&mut w, &says, tidied("t", None));
        assert_eq!(w.rt.state.called(), called);
    }
}

#[test]
fn a_name_is_what_the_session_is_found_by() {
    let (mut w, ..) = window(&[("a", false, false)]);
    w.rt.update(|app, _| {
        if let Known::Is(home) = &mut app.known {
            home.sessions[0].name = Some("Parser \u{202e}work".into());
        }
    });
    let own = w.rt.state.listed("a").unwrap();
    assert_eq!(asked(own), "Parser \\u{202e}work");
    let has = |words: &str| words::found(words, &[&projects::found_by(own)]);
    assert!(has("parser") && has("asked a") && !has("asked b"));
}

#[test]
fn deleting_asks_first_and_enter_alone_keeps_it() {
    let (mut w, asked, says) = window(&[("a", false, false)]);
    w.rt.update(|_, tx| tx.focus("saved-a", true));
    w.waits(0.1);
    w.key(Key::Delete);
    w.waits(0.3);
    assert!(matches!(w.rt.state.dialog, Some(Dialog::Delete(_, false))));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!((done(&asked), w.rt.state.dialog.clone()), (vec![], None));

    w.rt.update(|app, tx| {
        app.drafts.keep("a", "not sent", false);
        let saved = app.listed("a").cloned().unwrap();
        app.ask_delete(saved, false, tx);
    });
    w.waits(0.3);
    w.click("delete-yes");
    assert_eq!(done(&asked), [("a".into(), Tidy::Delete)]);
    // One that stays keeps its draft too.
    answers(&mut w, &says, tidied("a", Some("a fork needs it")));
    assert_eq!(w.rt.state.drafts.of("a").as_deref(), Some("not sent"));
    w.rt.update(|app, tx| app.tidy("a", Tidy::Delete, tx));
    answers(&mut w, &says, tidied("a", None));
    assert_eq!(w.rt.state.drafts.of("a"), None);
}

#[test]
fn one_that_is_open_is_neither_archived_nor_deleted() {
    let (mut w, asked, _says) =
        window(&[("a", false, false), ("b", false, true), ("t", false, true)]);
    let can = |free: bool| {
        let own = [
            ("Rename", true),
            ("Pin", true),
            ("Archive", free),
            ("Delete", free),
        ];
        own.map(|(name, can)| (name.to_owned(), can)).to_vec()
    };
    for (id, free) in [("a", true), ("b", false), ("t", false)] {
        menu(&mut w, id);
        assert_eq!(offered(&w), can(free), "{id}");
        w.key(Key::Escape);
        w.waits(0.3);
    }
    // The key that deletes does nothing there either.
    w.rt.update(|app, tx| {
        let key = KeyEvent {
            key: Key::Delete,
            mods: rune::Mods::NONE,
        };
        assert!(!app.session_key("b", &key, tx) && app.dialog.is_none());
    });
    menu(&mut w, "a");
    choose(&mut w, 3);
    assert_eq!(done(&asked), [("a".into(), Tidy::Archive)]);
}

#[test]
fn pinned_sessions_stand_first_and_once() {
    let (mut w, asked, _says) =
        window(&[("a", false, false), ("b", true, false), ("c", false, false)]);
    let order = |w: &Window| -> Vec<String> {
        let all = w.rt.elements().into_iter().filter_map(|own| own.key);
        all.filter(|key| key.starts_with("saved-")).collect()
    };
    let order = order(&w);
    assert_eq!(order[order.len() - 3..], ["saved-b", "saved-a", "saved-c"]);
    let mut found = w.rt.a11y_audit();
    // What is in the session is the view's.
    found.retain(|own| {
        own.key
            .as_deref()
            .is_some_and(|key| key.starts_with("saved-"))
    });
    assert!(found.is_empty(), "{found:#?}");
    // The arrows come through them as they stand.
    let first = w.rt.state.first_listed(&w.rt.state.listing());
    assert_eq!(first.as_deref(), Some("saved-b"));
    menu(&mut w, "b");
    choose(&mut w, 2);
    assert_eq!(done(&asked), [("b".into(), Tidy::Pin(false))]);
}

#[test]
fn unused_worktrees_go_only_after_they_were_shown() {
    let (mut w, asked, says) = window(&[]);
    let opens = |w: &mut Window| {
        w.rt.update(|app, tx| {
            app.open_settings(Tab::General, tx);
            app.look_trees(tx);
        });
        w.waits(0.3);
    };
    opens(&mut w);
    assert!(w.has("trees-loading") && asked.try_iter().any(|up| up == Up::Trees));
    let tree = |name: &str, size| skel_events::window::Tree {
        folder: format!("/trees/{name}"),
        of: "/src/project".into(),
        branch: Some(name.into()),
        commit: format!("c-{name}"),
        size,
        ignored: 1,
    };
    let found = Trees {
        spare: vec![tree("one", 1_200_000_000), tree("two", 5_000_000)],
        kept: vec![("/trees/mine".into(), "a session uses it".into())],
    };
    answers(&mut w, &says, Down::Trees(found.clone()));
    for words in [
        "Remove 2 unused worktrees, 1.2 GB?",
        "project · one",
        "One stays: a session uses it.",
    ] {
        assert!(w.reads(words), "{words}");
    }
    assert!(!asked.try_iter().any(|up| matches!(up, Up::Clear { .. })));
    let mut issues = w.rt.a11y_audit();
    issues.retain(|own| own.key.as_ref().is_some_and(|key| key.contains("tree")));
    assert!(issues.is_empty(), "{issues:#?}");
    w.waits(1.0);
    w.click("trees-cancel");
    assert!(!w.has("trees") && w.rt.state.tidies.trees.is_none());
    // An answer that nobody waits for any more opens nothing.
    opens(&mut w);
    w.rt.update(|app, tx| app.close_settings(tx));
    answers(&mut w, &says, Down::Trees(found.clone()));
    assert!(!w.has("trees") && w.rt.state.tidies.trees.is_none());
    opens(&mut w);
    answers(&mut w, &says, Down::Trees(found));
    w.waits(1.0);
    w.click("trees-yes");
    // Another yes, as by a second click, is none.
    w.rt.update(|app, tx| app.clear_trees(tx));
    w.waits(0.2);
    let sent: Vec<Up> = asked.try_iter().collect();
    let trees = ["one", "two"].map(|own| (format!("/trees/{own}"), format!("c-{own}")));
    let clear = Up::Clear {
        trees: trees.to_vec(),
    };
    assert_eq!(sent.iter().filter(|own| **own == clear).count(), 1);
    assert!(w.has("trees-clearing"));
    let stayed = vec![(
        "/trees/two".into(),
        "it has uncommitted changes or files".into(),
    )];
    let done = Down::Cleared {
        gone: 1,
        freed: 1_200_000_000,
        stayed,
    };
    answers(&mut w, &says, done);
    assert!(!w.has("trees") && w.reads("Removed 1 worktree, 1.2 GB"));
    assert!(w.reads("Couldn't remove two: it has uncommitted changes or files"));
}

#[test]
fn a_context_size_that_is_a_guess_can_be_set() {
    for (text, tokens) in [
        ("32768", Some(32_768)),
        (" 32K ", Some(32_768)),
        ("1m", Some(1_048_576)),
        ("200,000", Some(200_000)),
        ("", None),
        ("k", None),
        ("-5", None),
        ("0", None),
        ("99999999999999m", None),
    ] {
        assert_eq!(words::many(text), tokens, "{text}");
    }
    let (mut w, asked, says) = window(&[]);
    assert!(!w.has("guessed"));
    let guess = |w: &mut Window, model: &'static str| {
        w.rt.update(move |app, tx| {
            let own = app.talk.as_mut().unwrap();
            (own.session.window, own.session.assumed) = (Some(272_000), true);
            if let Known::Is(home) = &mut app.known {
                let all = &mut home.profiles;
                all.retain(|own| own.name != "p");
                all.push(skel_events::window::Profile {
                    name: "p".into(),
                    model: Some(model.into()),
                    ..Default::default()
                });
            }
            tx.instant();
        });
        w.waits(0.2);
    };
    // With another model than the profile's there is nothing to set.
    guess(&mut w, "other");
    assert!(w.has("guessed") && !w.has("size-set"));
    guess(&mut w, "m");
    assert!(w.reads("assumes 272k tokens"));
    w.click("size-set");
    w.waits(0.3);
    let found = w.rt.a11y_audit();
    let own = |key: &Option<String>| key.as_ref().is_some_and(|key| key.starts_with("size"));
    assert!(!found.iter().any(|one| own(&one.key)), "{found:#?}");
    w.types("32k");
    w.click("size-yes");
    w.waits(0.3);
    assert!(w.rt.state.dialog.is_none());
    let sent: Vec<Up> = asked.try_iter().collect();
    let size = Up::Size {
        profile: "p".into(),
        model: "m".into(),
        tokens: 32_768,
    };
    assert!(sent.contains(&size), "{sent:?}");
    let sized = |why: Option<&str>| Down::Sized {
        profile: "p".into(),
        why: why.map(Into::into),
    };
    answers(&mut w, &says, sized(Some("no")));
    assert!(w.has("guessed") && w.reads("Couldn't save the context size"));
    answers(&mut w, &says, sized(None));
    assert!(!w.has("guessed"));
}

#[test]
fn an_archived_session_is_brought_back_by_undo() {
    let (mut w, asked, says) = window(&[("a", false, false), ("b", false, false)]);
    for id in ["a", "b"] {
        w.rt.update(move |app, tx| app.tidy(id, Tidy::Archive, tx));
        answers(&mut w, &says, tidied(id, None));
    }
    assert_eq!(done(&asked).len(), 2);
    w.waits(0.5);
    assert!(w.reads("Archived") && w.has("toast-undo"));
    let mut found = w.rt.a11y_audit();
    found.retain(|own| own.key.as_ref().is_some_and(|key| key == "toast-undo"));
    assert!(found.is_empty(), "{found:#?}");
    // The button belongs to the one that was archived last.
    w.click("toast-undo");
    assert_eq!(done(&asked), [("b".into(), Tidy::Restore)]);
    answers(&mut w, &says, tidied("b", None));
    w.waits(0.5);
    assert!(w.reads("Unarchived"));
    // One that could not be archived offers nothing.
    w.waits(12.0);
    w.rt.update(|app, tx| app.tidy("b", Tidy::Archive, tx));
    answers(&mut w, &says, tidied("b", Some("no")));
    w.waits(0.5);
    assert!(!w.has("toast-undo"));
}

#[test]
fn an_archived_session_comes_back_or_goes_from_the_settings() {
    let (mut w, asked, says) = window(&[("a", false, false)]);
    w.click("archived-button");
    w.waits(0.3);
    assert!(w.has("archived-loading"));
    assert!(asked.try_iter().any(|up| matches!(up, Up::Archived { .. })));
    let old = Listed {
        id: "old".into(),
        asked: "long ago".into(),
        ..Listed::default()
    };
    let archived = |sessions| Down::Archived {
        sessions,
        more: false,
    };
    answers(&mut w, &says, archived(vec![old]));
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    w.click("archived-old/restore");
    assert_eq!(done(&asked), [("old".into(), Tidy::Restore)]);
    w.click("archived-old/delete");
    w.waits(0.3);
    assert!(matches!(w.rt.state.dialog, Some(Dialog::Delete(_, true))));
    // Whoever keeps it is where they were.
    w.key(Key::Escape);
    w.waits(0.3);
    assert_eq!(w.rt.state.dialog, Some(Dialog::Settings));
    assert_eq!((w.rt.state.tab, done(&asked)), (Tab::Archived, vec![]));
    answers(&mut w, &says, archived(vec![]));
    assert!(w.has("archived-none"));
}
