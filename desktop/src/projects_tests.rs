//! Unit tests for project grouping, worktree nesting, symlink handling, and path disambiguation (`projects.rs`).

use rune::A11yAuditOptions;
use skel_events::Event;
use skel_events::Session;

use super::super::tests::*;
use super::*;

const SIZE: (f32, f32) = (1100.0, 760.0);
const NARROW: (f32, f32) = (480.0, 760.0);

/// A saved session that is called by its id, and was used two hours ago.
fn saved(id: &str, folder: impl AsRef<Path>, profile: &str) -> Listed {
    Listed {
        id: id.into(),
        asked: id.into(),
        profile: (!profile.is_empty()).then(|| profile.into()),
        folder: folder.as_ref().into(),
        used: u64::try_from(now_ms() / 1000).unwrap() - 7_200,
        busy: false,
        ..Listed::default()
    }
}

/// The engine lists these. The person's home is `/home/you`.
fn lists(w: &mut Window, sessions: Vec<Listed>) {
    let profile = Profile {
        name: "p".into(),
        ..Profile::default()
    };
    // Whatever else it is asked has no answer yet, so the list stays as it is told here.
    let (desk, _, _) = Engine::pretend();
    w.rt.update(move |app, tx| {
        (app.desk, app.questions) = (Some(desk), 1);
        app.home_folder = Some("/home/you".into());
        app.form.profile = Some("p".into());
        app.known = Known::Is(Home {
            profiles: vec![profile],
            sessions,
            ..Home::default()
        });
        tx.instant();
    });
    w.waits(0.1);
}

/// `count` sessions of a project, the last used first.
fn many(name: &str, count: usize) -> Vec<Listed> {
    let folder = format!("/home/you/{name}");
    let all = 0..count;
    all.map(|at| saved(&format!("{name}{at}"), &folder, "p"))
        .collect()
}

/// A window with a session in front that has nothing to do, and these saved ones.
fn with(size: (f32, f32), sessions: Vec<Listed>) -> Window {
    let mut w = Window::opened(size, session());
    lists(&mut w, sessions);
    w
}

/// Another session is opened in `folder`.
fn begins(w: &mut Window, id: &'static str, folder: &str, profile: &str) -> mpsc::Sender<Word> {
    let (engine, _, says) = Engine::pretend();
    w.rt.update(move |app, tx| {
        app.fresh(tx);
        app.engine = Some(engine);
    });
    let session = Session {
        thread_id: id.into(),
        cwd: folder.into(),
        profile: profile.into(),
        ..session()
    };
    let opened = Down::Opened {
        run: Run(id.into()),
        session: Box::new(session),
    };
    says.send(Word::Says(opened)).unwrap();
    w.waits(0.2);
    says
}

/// The same, and something is said there.
fn opens(w: &mut Window, id: &'static str, folder: &str, profile: &str) -> mpsc::Sender<Word> {
    let says = begins(w, id, folder, profile);
    says.send(Word::Says(Down::Event(Event::Heard(id.into()))))
        .unwrap();
    w.waits(0.2);
    says
}

/// The list from its top: what its headings and buttons are called, and the sessions by their ids.
fn drawn(w: &Window) -> Vec<String> {
    let of = |own: rune::ElementInfo| {
        let key = own.key?;
        if let Some(id) = key.strip_prefix("saved-") {
            return Some(id.to_owned());
        }
        let named = ["fold-", "whole-"].iter().any(|own| key.starts_with(own));
        own.label.or(own.accessible_name).filter(|_| named)
    };
    w.rt.elements().into_iter().filter_map(of).collect()
}

fn number(w: &Window, name: &str) -> usize {
    let list = w.rt.state.listing();
    let own = list.shelves.iter().find(|own| own.name == name);
    own.expect(name).project.number
}

/// The element that has the keys.
fn has_keys(w: &Window) -> String {
    let all = w.rt.elements();
    let own = all.into_iter().find(|own| own.focused);
    own.and_then(|own| own.key).unwrap_or_default()
}

/// Everything that is said of a session in its row, and what a screen reader says of it.
fn row(w: &Window, id: &str) -> (Vec<String>, String) {
    let all = w.rt.elements();
    let key = saved_key(id);
    let own = all.iter().find(|own| own.key.as_ref() == Some(&key));
    let own = own.expect(id);
    let inside = all.iter().filter(|text| {
        let rest = text.path.strip_prefix(&own.path);
        rest.is_some_and(|rest| rest.starts_with('/'))
    });
    let texts = inside.filter_map(|own| own.text.clone()).collect();
    (texts, own.label.clone().unwrap_or_default())
}

/// Everything in the window has a name, room for a finger and enough contrast, in light and in dark.
fn audit(w: &mut Window) {
    for look in [Look::Light, Look::Dark] {
        w.rt.update(move |app, tx| app.set_look(look, tx));
        w.waits(0.1);
        let options = A11yAuditOptions::new().with_contrast(true);
        let mut found = w.rt.a11y_audit_with(&options);
        // OpenCode's own rows of a session are not looked at here.
        found.retain(|own| {
            let key = own.key.as_deref().unwrap_or_default();
            !["turn-heading", "text"].contains(&key) && !key.starts_with("copy-")
        });
        assert!(found.is_empty(), "{look:?}: {found:#?}");
    }
}

#[test]
fn saved_sessions_stand_under_their_projects() {
    let mut w = with(
        SIZE,
        vec![
            saved("a", "/home/you/parser", "p"),
            saved("b", "/srv/website", "p"),
            saved("c", "/home/you/parser", "p"),
            saved("d", "/home/you/parser/docs", "p"),
        ],
    );
    let all = [
        "t",
        "parser, 2 sessions",
        "a",
        "c",
        "website, 1 session",
        "b",
        "docs, 1 session",
        "d",
    ];
    assert_eq!(drawn(&w), all);
    audit(&mut w);
}

#[test]
fn a_worktree_stands_with_its_checkout_and_two_folders_of_one_name_are_two() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let at = |own: &str| root.join(own);
    std::fs::create_dir_all(at("old/harbor")).unwrap();
    let worktree = |git: &str, own: &str| {
        let git = at(git)
            .join("worktrees")
            .join(Path::new(own).file_name().unwrap());
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir_all(at(own).join("docs")).unwrap();
        std::fs::write(at(own).join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
    };
    worktree("harbor/.git", "trees/fix");
    // This repository has no checkout beside its worktrees.
    worktree("quay/.bare", "quay/one");
    worktree("quay/.bare", "quay/two");
    std::os::unix::fs::symlink(at("harbor"), at("link")).unwrap();
    let mut w = with(SIZE, vec![]);
    let sessions = vec![
        saved("a", at("trees/fix"), "p"),
        saved("b", at("old/harbor"), "p"),
        saved("c", at("harbor"), "p"),
        saved("d", at("trees/fix/docs"), "p"),
        saved("e", at("link"), "p"),
        saved("f", at("quay/two"), "p"),
        saved("g", at("quay/one"), "p"),
    ];
    lists(&mut w, sessions.clone());
    let home = root.clone();
    w.rt.update(move |app, tx| {
        app.home_folder = Some(home);
        tx.instant();
    });
    w.waits(0.1);
    let all = [
        "t",
        "~/harbor, 3 sessions",
        "a",
        "c",
        "e",
        "old/harbor, 1 session",
        "b",
        "docs, 1 session",
        "d",
        "quay, 2 sessions",
        "f",
        "g",
    ];
    assert_eq!(drawn(&w), all);
    // A new one begins in the checkout, in the same folder of it, or where the last one worked.
    let begins = |w: &Window, at: usize| w.rt.state.listing().shelves[at].project.folder.clone();
    assert_eq!(begins(&w, 0), at("harbor"));
    assert_eq!(begins(&w, 2), at("harbor/docs"));
    assert_eq!(begins(&w, 3), at("quay/two"));
    // The disk was read once. It is not when the list is drawn again, or told anew.
    std::fs::remove_dir_all(&root).unwrap();
    lists(&mut w, sessions);
    w.rt.update(move |app, tx| {
        app.home_folder = Some(root);
        tx.instant();
    });
    w.waits(0.1);
    assert_eq!(drawn(&w), all);
}

#[test]
fn a_link_gives_a_project_no_other_name() {
    let root = tempfile::tempdir().unwrap();
    let (own, link) = (root.path().join("harbor"), root.path().join("link"));
    std::fs::create_dir(&own).unwrap();
    std::os::unix::fs::symlink(&own, &link).unwrap();
    let mut w = with(SIZE, vec![saved("a", &own, "p")]);
    let _says = opens(&mut w, "b", link.to_str().unwrap(), "p");
    assert_eq!(drawn(&w), ["b", "harbor, 1 session", "a"]);
    assert_eq!(row(&w, "b").0[1], "harbor");
}

#[test]
fn folders_of_one_name_have_as_much_of_their_path_as_tells_them_apart() {
    let of = |paths: &[&str]| {
        let all = paths.iter().enumerate();
        let names = names(all.map(|(at, own)| (at, (*own).to_owned())).collect());
        names.into_values().collect::<Vec<_>>()
    };
    assert_eq!(of(&["~/a/x", "~/b/y", "~", "/"]), ["x", "y", "~", "/"]);
    assert_eq!(of(&["~/x", "~/old/x", "/x"]), ["~/x", "old/x", "/x"]);
    // No longer than it takes, for each.
    assert_eq!(
        of(&["/a/src/x", "/b/src/x", "/c/lib/x", "~/y"]),
        ["a/src/x", "b/src/x", "lib/x", "y"]
    );
    assert_eq!(of(&["/x", "/a/x", "/b/a/x"]), ["/x", "/a/x", "b/a/x"]);
    assert_eq!(of(&[]), [""; 0]);
}

#[test]
fn a_profile_is_told_where_it_is_not_the_usual_one() {
    let mut elsewhere = saved("e", "/w/parser", "p");
    elsewhere.busy = true;
    let w = with(
        SIZE,
        vec![
            saved("a", "/w/parser", "q\u{202e}"),
            saved("b", "/w/parser", "p"),
            saved("c", "/w/parser", "p"),
            saved("d", "/w/parser", ""),
            elsewhere,
            // Of two that are as many, the last used one is the usual one.
            saved("f", "/w/website", "q"),
            saved("g", "/w/website", "p"),
        ],
    );
    let under = |id: &str| {
        let (texts, _) = row(&w, id);
        assert_eq!(texts[..2], [id, "2 h"], "its name, and when it was used");
        texts[2..].join("|")
    };
    assert_eq!(under("a"), "q\\u{202e}");
    assert_eq!((under("b"), under("c")), (String::new(), String::new()));
    assert_eq!(under("d"), "opens with skel resume");
    assert_eq!(under("e"), "open elsewhere");
    assert_eq!((under("f"), under("g")), (String::new(), "p".into()));
    // Whoever hears the list, or points at a row, has all of it.
    let said = |id: &str| row(&w, id).1;
    assert_eq!(said("b"), "b, 2 h, parser, profile p, /w/parser");
    assert_eq!(
        said("e"),
        "e, 2 h, parser, profile p, open elsewhere, /w/parser"
    );
    assert_eq!(
        said("d"),
        "d, 2 h, parser, opens with skel resume, /w/parser"
    );
    let all = w.rt.elements();
    let own = all.iter().find(|own| own.key.as_deref() == Some("saved-e"));
    let help = own.unwrap().help.as_deref().unwrap_or_default();
    for part in ["/w/parser", "profile p", "open elsewhere", "2 h"] {
        assert!(help.contains(part), "{part} in {help:?}");
    }
}

#[test]
fn open_sessions_say_their_project_and_what_they_are_at() {
    let mut w = with(
        SIZE,
        vec![
            saved("one", "/home/you/parser", "p"),
            saved("b", "/home/you/old/parser", "q"),
            saved("a", "/home/you/parser", "p"),
            saved("c", "/home/you/old/parser", "q"),
        ],
    );
    let one = opens(&mut w, "one", "/home/you/parser", "p");
    let two = opens(&mut w, "two", "/home/you/old/parser", "p");
    let says = |to: &mpsc::Sender<Word>, event: Event| {
        to.send(Word::Says(Down::Event(event))).unwrap();
    };
    says(&two, Event::TurnStarted);
    says(&one, Event::TurnStarted);
    w.waits(0.1);
    // Only the first of them was saved before. Neither stands with the saved ones, and the projects
    // are in the same order as if both did.
    let all = |first: [&'static str; 2]| {
        let rest = [
            "~/parser, 1 session",
            "a",
            "old/parser, 2 sessions",
            "b",
            "c",
        ];
        first.into_iter().chain(rest).collect::<Vec<_>>()
    };
    assert_eq!(drawn(&w), all(["one", "two"]));
    assert_eq!(row(&w, "one").0, ["one", "~/parser"]);
    // The profile of this one is not the usual one there.
    assert_eq!(row(&w, "two").0, ["two", "old/parser · p"]);
    let said = "two, working, old/parser, profile p, ~/old/parser";
    assert_eq!(row(&w, "two").1, said);
    // One that waits for an answer comes first.
    says(&one, done());
    says(&two, ask(1, "ls", &[]));
    w.waits(0.1);
    assert_eq!(drawn(&w), all(["two", "one"]));
    assert_eq!(row(&w, "two").0[1], "needs you");
    // It stands out while another one is in front, and can be read in both appearances.
    w.click("saved-one");
    let ground = |w: &Window, id: &str| {
        let key = saved_key(id);
        let all = w.rt.elements();
        let own = all.into_iter().find(|own| own.key.as_ref() == Some(&key));
        own.unwrap().fill
    };
    assert_ne!(ground(&w, "two"), ground(&w, "a"));
    assert_ne!(ground(&w, "two"), ground(&w, "one"));
    let read = w.rt.accessibility_json().to_string();
    assert_eq!(read.matches("\"current\":\"true\"").count(), 1, "{read}");
    audit(&mut w);
}

#[test]
fn a_project_folds_and_stays_so() {
    let mut w = with(SIZE, [many("parser", 3), many("website", 2)].concat());
    w.types("a dra");
    let parser = fold_key(number(&w, "parser"));
    w.click(&parser);
    let folded = [
        "t",
        "parser, 3 sessions",
        "website, 2 sessions",
        "website0",
        "website1",
    ];
    assert_eq!(drawn(&w), folded);
    assert!(w.reads("3"), "it says how many it has");
    audit(&mut w);
    // Whoever writes goes on.
    w.types("ft");
    assert_eq!(w.written(), "a draft");
    // The list is told anew, and another session is opened. It is in no list of the engine yet.
    lists(&mut w, [many("website", 2), many("parser", 4)].concat());
    let _says = opens(&mut w, "new", "/home/you/parser", "p");
    let folded = [
        "new",
        "website, 2 sessions",
        "website0",
        "website1",
        "parser, 4 sessions",
    ];
    assert_eq!(drawn(&w), folded);
    let folds = |w: &Window| {
        let all = w.rt.elements();
        let own = all
            .into_iter()
            .find(|own| own.key.as_ref() == Some(&parser));
        own.and_then(|own| own.expanded)
    };
    assert_eq!(folds(&w), Some(false));
    // By key it unfolds, and folds again.
    let key = parser.clone();
    w.rt.update(move |_, tx| tx.focus(key, true));
    w.key(Key::Enter);
    assert_eq!((folds(&w), drawn(&w).len()), (Some(true), 9));
    assert_eq!(has_keys(&w), parser);
    w.key(Key::Text(" ".into()));
    assert_eq!(folds(&w), Some(false));
    w.key(Key::Right);
    assert_eq!(folds(&w), Some(true));
    w.key(Key::Left);
    assert_eq!(folds(&w), Some(false));
}

#[test]
fn what_matches_is_shown_in_a_folded_project_too() {
    let mut w = with(SIZE, [many("parser", 9), many("website", 2)].concat());
    let parser = fold_key(number(&w, "parser"));
    w.click(&parser);
    w.click("filter");
    // All of them, however many. There is nothing to fold meanwhile.
    w.types("~/");
    assert_eq!(ids(&drawn(&w)).len(), 1 + 2 + 9 + 2);
    w.types("parser");
    let found = drawn(&w);
    assert_eq!(found[..3], ["t", "parser", "parser0"]);
    assert_eq!(found.len(), 11);
    // The button of the heading is one of those that the arrows go through then.
    assert_eq!(goes(&mut w, "tab"), "saved-parser0");
    assert_eq!(goes(&mut w, "up"), new_key(number(&w, "parser")));
    w.click(&parser);
    assert_eq!(drawn(&w), found);
    audit(&mut w);
    w.click("filter");
    w.key(Key::Escape);
    let before = [
        "t",
        "parser, 9 sessions",
        "website, 2 sessions",
        "website0",
        "website1",
    ];
    assert_eq!(drawn(&w), before);
    // A session that is open is told apart from none at all.
    let _says = opens(&mut w, "website1", "/home/you/website", "p");
    w.click("filter");
    w.types("website1");
    assert!(w.reads("No other session matches."));
    w.types("no");
    assert!(w.reads("No session matches."));
}

#[test]
fn the_filter_knows_the_project_of_a_worktree() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let git = root.join("harbor/.git/worktrees/fix");
    let own = root.join("trees/fix");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
    let mut w = with(
        SIZE,
        [vec![saved("a", own, "p")], many("parser", 9)].concat(),
    );
    w.click("filter");
    w.types("harbor");
    assert_eq!(drawn(&w), ["t", "harbor", "a"]);
}

fn ids(list: &[String]) -> Vec<&str> {
    let all = list.iter().map(String::as_str);
    all.filter(|own| !own.contains(' ')).collect()
}

#[test]
fn a_long_project_shows_its_newest_sessions_until_all_are_wanted() {
    let mut w = with(SIZE, [many("parser", 9), many("web", 6)].concat());
    let parser = number(&w, "parser");
    let few = [
        "t",
        "parser, 9 sessions",
        "parser0",
        "parser1",
        "parser2",
        "parser3",
        "parser4",
        "Show all 9 sessions of parser",
        "web, 6 sessions",
    ];
    assert_eq!(drawn(&w)[..9], few);
    // A button for one more would be no shorter than that one.
    assert_eq!(
        drawn(&w)[9..],
        ["web0", "web1", "web2", "web3", "web4", "web5"]
    );
    audit(&mut w);
    w.click(&whole_key(parser));
    assert_eq!(
        drawn(&w)[2..12][8..],
        ["parser8", "Show fewer sessions of parser"]
    );
    // It is still so when the list is told anew.
    lists(&mut w, [many("parser", 10), many("web", 6)].concat());
    assert_eq!(ids(&drawn(&w)).len(), 17);
    w.click(&whole_key(parser));
    assert_eq!(ids(&drawn(&w)).len(), 12);
    // By key they go on with the first one that was not there before, or can be opened.
    let mut sessions = [many("parser", 9), many("web", 1)].concat();
    sessions[5].busy = true;
    lists(&mut w, sessions);
    let key = whole_key(parser);
    w.rt.update(move |_, tx| tx.focus(key, true));
    w.key(Key::Enter);
    w.waits(0.2);
    assert_eq!(has_keys(&w), "saved-parser6");
    // Under the only project there is nothing to make room for.
    lists(&mut w, many("other", 30));
    assert_eq!(drawn(&w).len(), 32);
    assert!(!w.reads("Show"));
    // Those that are open are no part of it.
    lists(&mut w, [many("parser", 7), many("web", 1)].concat());
    let _says = opens(&mut w, "parser3", "/home/you/parser", "p");
    let whole = whole_key(number(&w, "parser"));
    assert!(!w.has(&whole), "six are left: {:?}", drawn(&w));
}

/// What has the keys after these.
fn goes(w: &mut Window, keys: &str) -> String {
    for key in keys.split(' ') {
        w.key(match key {
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            _ => Key::Tab,
        });
    }
    has_keys(w)
}

#[test]
fn the_arrows_go_through_headings_and_sessions() {
    let mut w = with(SIZE, [many("parser", 8), many("web", 2)].concat());
    let (parser, web) = (number(&w, "parser"), number(&w, "web"));
    w.rt.update(|_, tx| tx.focus("new-session", true));
    // After the filter the list is one stop. It begins with the first session, and the one in front
    // cannot be chosen.
    assert_eq!(goes(&mut w, "tab tab"), "saved-parser0");
    assert_eq!(goes(&mut w, "up"), fold_key(parser));
    let all = (0..5).map(|at| format!("saved-parser{at}"));
    for own in all.chain([whole_key(parser), fold_key(web), "saved-web0".into()]) {
        assert_eq!(goes(&mut w, "down"), own);
    }
    assert_eq!(goes(&mut w, "home"), fold_key(parser));
    assert_eq!(goes(&mut w, "end"), "saved-web1");
    // To the heading, to the button beside it, and on from there.
    assert_eq!(goes(&mut w, "left"), fold_key(web));
    assert_eq!(goes(&mut w, "right"), new_key(web));
    assert_eq!(goes(&mut w, "right"), new_key(web));
    assert_eq!(goes(&mut w, "down"), "saved-web0");
    assert_eq!(goes(&mut w, "up right up"), whole_key(parser));
    assert_eq!(goes(&mut w, "left right left"), fold_key(parser));
    // Tab goes from a heading to its button too, and back.
    assert_eq!(goes(&mut w, "tab"), new_key(parser));
    let mods = rune::Mods {
        shift: true,
        ..rune::Mods::NONE
    };
    w.rt.key(KeyEvent {
        key: Key::Tab,
        mods,
    });
    w.waits(0.1);
    assert_eq!(has_keys(&w), fold_key(parser));
    assert_eq!(goes(&mut w, "tab tab"), "settings-button");
    // From a session it leaves the list.
    w.rt.update(|_, tx| tx.focus("new-session", true));
    assert_eq!(goes(&mut w, "tab tab"), "saved-parser0");
    assert_eq!(goes(&mut w, "tab"), "settings-button");
    // A project that is folded is one step.
    w.rt.update(move |app, tx| {
        app.fold_project(parser, tx);
        tx.focus(fold_key(parser), true);
    });
    assert_eq!(goes(&mut w, "down"), fold_key(web));
    assert_eq!(w.written(), "");
}

#[test]
fn the_keys_come_to_the_first_session_that_is_shown() {
    for size in [SIZE, NARROW] {
        let comes = |w: &mut Window| {
            if w.rt.state.side_open() {
                w.chord('b', false);
            }
            w.chord('b', false);
            w.waits(0.3);
            has_keys(w)
        };
        let mut sessions = [many("parser", 2), many("web", 2)].concat();
        sessions[2].busy = true;
        let mut w = with(size, sessions);
        let (parser, web) = (number(&w, "parser"), number(&w, "web"));
        assert_eq!(comes(&mut w), "saved-parser0", "{size:?}");
        audit(&mut w);
        w.rt.update(move |app, tx| app.fold_project(parser, tx));
        assert_eq!(comes(&mut w), "saved-web1", "{size:?}");
        w.rt.update(move |app, tx| app.fold_project(web, tx));
        assert_eq!(comes(&mut w), fold_key(parser), "{size:?}");
        w.chord('b', false);
        w.waits(0.3);
        assert_eq!(w.rt.state.headed(), None, "the keys went with the list");
        // One that is open and aside is the first of all.
        w.happens(Event::Heard("x".into()));
        let _says = opens(&mut w, "two", "/home/you/web", "p");
        assert_eq!(comes(&mut w), "saved-t", "{size:?}");
    }
}

#[test]
fn what_was_written_for_a_new_session_comes_back_once() {
    let mut w = with(SIZE, vec![saved("a", "/tmp", "p")]);
    begins_in(&mut w, "tmp");
    w.types("mend it");
    // Another session is opened in its place. The next new one there has the words, to send or not.
    w.click("saved-a");
    let one = begins(&mut w, "one", "/tmp", "p");
    assert_eq!(w.written(), "mend it");
    w.key(Key::Enter);
    one.send(Word::Says(Down::Event(Event::Heard("mend it".into()))))
        .unwrap();
    w.waits(0.1);
    let _two = begins(&mut w, "two", "/tmp", "p");
    assert_eq!(w.written(), "", "they were sent");
    // Nothing was said there, so what is written waits for the next one again.
    w.types("and this");
    let _three = begins(&mut w, "three", "/tmp", "p");
    assert_eq!(w.written(), "and this");
}

/// Presses the button on the heading of this project.
fn begins_in(w: &mut Window, name: &str) {
    let key = new_key(number(w, name));
    w.click(&key);
    w.waits(0.3);
}

#[test]
fn a_new_session_begins_in_the_project_whose_button_is_pressed() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let (git, tree) = (
        root.join("harbor/.git/worktrees/fix"),
        root.join("trees/fix"),
    );
    for own in [&git, &tree, &root.join("quay")] {
        std::fs::create_dir_all(own).unwrap();
    }
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", git.display())).unwrap();
    let sessions = vec![saved("a", &tree, "p"), saved("b", root.join("quay"), "p")];
    let folder = |w: &Window| w.rt.state.form_folder().unwrap();
    for size in [SIZE, NARROW] {
        let mut w = with(size, sessions.clone());
        w.happens(Event::Heard("x".into()));
        w.types("for the session");
        let shows = |w: &mut Window| {
            if !w.rt.state.side_open() {
                w.chord('b', false);
                w.waits(0.3);
            }
        };
        shows(&mut w);
        begins_in(&mut w, "harbor");
        // In the checkout, and not in the worktree. The session goes on aside with what was written there.
        assert_eq!(w.rt.state.stage, Stage::Home);
        assert_eq!((folder(&w), w.written()), (root.join("harbor"), ""));
        assert!(
            !w.rt.state.covered() && has_keys(&w) == "prompt",
            "{size:?}"
        );
        assert_eq!(w.rt.state.wanted().unwrap().folder, root.join("harbor"));
        // What was written for a new session goes along to another project.
        w.types("for a new one");
        shows(&mut w);
        begins_in(&mut w, "quay");
        assert_eq!(
            (folder(&w), w.written()),
            (root.join("quay"), "for a new one")
        );
        assert!(
            !w.rt.state.covered() && has_keys(&w) == "prompt",
            "{size:?}"
        );
        w.types("!");
        // It is kept where another session is opened in its place, and by the other button.
        shows(&mut w);
        w.click("saved-t");
        assert_eq!(w.written(), "for the session");
        let kept =
            w.rt.state
                .drafts
                .of(&format!("new in {}", root.join("quay").display()));
        assert_eq!(kept.as_deref(), Some("for a new one!"));
        shows(&mut w);
        match size == SIZE {
            true => w.click("new-session"),
            false => w.chord('n', false),
        }
        w.waits(0.3);
        assert_eq!(folder(&w), root.join("quay"));
        assert!(
            !w.rt.state.covered() && has_keys(&w) == "prompt",
            "{size:?}"
        );
        assert_eq!(w.told(), []);
    }
}

#[test]
fn a_list_that_the_person_closed_stays_closed() {
    for closes in [true, false] {
        let mut w = with(SIZE, many("parser", 2));
        if closes {
            w.chord('b', false);
        }
        w.rt.set_viewport(NARROW, 1.0);
        w.waits(0.2);
        if !closes {
            w.chord('b', false);
        }
        w.chord('n', false);
        w.waits(0.2);
        assert!(!w.has("side-over"));
        w.rt.set_viewport(SIZE, 1.0);
        w.waits(0.2);
        assert_eq!(w.has("side"), !closes);
    }
}

#[test]
fn a_key_for_the_list_answers_no_question() {
    let mut w = with(SIZE, many("parser", 3));
    w.happens(Event::TurnStarted);
    let fold = fold_key(number(&w, "parser"));
    let key = fold.clone();
    w.rt.update(move |_, tx| tx.focus(key, true));
    w.waits(0.2);
    w.is_asked(1, &[]);
    assert_eq!(has_keys(&w), fold);
    w.key(Key::Enter);
    assert_eq!(goes(&mut w, "right right left left"), fold);
    w.key(Key::Text(" ".into()));
    w.click(&fold);
    assert_eq!((has_keys(&w), w.told()), (fold, vec![]));
    let talk = w.rt.state.talk.as_ref().unwrap();
    assert_eq!(talk.front(), Some(1));
}

#[test]
fn a_project_whose_folder_is_gone_says_so() {
    let mut w = with(SIZE, vec![saved("a", "/no/such/parser", "p")]);
    let key = new_key(number(&w, "parser"));
    w.rt.update(move |_, tx| tx.focus(key, true));
    w.rt.take_announcements();
    w.key(Key::Enter);
    w.waits(0.3);
    let said = w.rt.take_announcements();
    let own = "The folder /no/such/parser doesn't exist";
    assert!(said.iter().any(|(words, _)| words == own), "{said:?}");
    assert!(w.reads("This folder doesn't exist") && has_keys(&w) == "prompt");
    // Nothing begins there, and what was written stays.
    w.types("do it");
    w.key(Key::Enter);
    assert_eq!(
        (w.rt.state.stage.clone(), w.written()),
        (Stage::Home, "do it")
    );
}
