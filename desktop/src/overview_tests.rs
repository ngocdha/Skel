//! Unit tests for the desktop session overview, background command controls, and permission summaries (`overview.rs`).

use skel_events::Event;
use skel_events::Finish;
use skel_events::Parts;
use skel_events::Tool;
use skel_events::Usage;

use super::super::tests::*;
use super::*;

const SIZE: (f32, f32) = (1100.0, 760.0);

fn of(w: &Window, name: &str) -> String {
    let app = &w.rt.state;
    let all = parts(app, app.talk.as_ref().unwrap());
    let mut facts = all.into_iter().flat_map(|own| own.facts);
    facts
        .find(|own| own.name == name)
        .map(|own| own.words)
        .unwrap_or_default()
}

fn runs(w: &mut Window, id: &str, command: &str) {
    w.happens(Event::Started {
        id: id.into(),
        tool: Tool::Run {
            command: command.into(),
        },
    });
}

/// Rune closes a tab with a small button of its own, and a key does that too. The heading of a turn and
/// what the row of tabs has room for are not of this either.
fn reads_out(w: &Window) {
    let mut found = w.rt.a11y_audit();
    let theirs = |key: &str| key == "turn-heading" || key.starts_with("t-");
    found.retain(|own| own.key.as_deref().is_some_and(|key| !theirs(key)));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_command_in_the_background_is_shown_with_its_output_and_can_be_stopped() {
    let mut w = Window::live();
    runs(&mut w, "a", "npm start");
    w.happens(Event::Background { id: "a".into() });
    w.happens(Event::Output {
        id: "a".into(),
        text: "listening\non port 3000\n".into(),
    });
    w.click("running-button");
    w.waits(0.3);
    assert!(w.has("runs-a/stop") && w.has("overview-Commands"));
    let own = &w.rt.state.talk.as_ref().unwrap().feed.background()[0];
    assert_eq!(own.last, "on port 3000");
    assert_eq!(
        stands(own, false, own.began + 125_000),
        "running for 2m 05s"
    );
    assert_eq!(stands(own, true, own.began), "stopping");
    reads_out(&w);
    // It is one tab, however often it is asked for.
    w.rt.update(|app, tx| app.open_overview(tx));
    assert_eq!(w.rt.state.beside.tabs().len(), 1);
    w.click("runs-a/stop");
    assert_eq!(w.told(), [Request::Stop("a".into())]);
    w.click("runs-a/stop");
    assert_eq!(w.told(), [], "it was asked once");
    w.happens(Event::Finished {
        id: "a".into(),
        finish: Finish::Ran {
            code: 3,
            output: "listening\non port 3000\nfailed\n".into(),
            millis: 5_000,
        },
    });
    // How it went is still there, with all that it printed.
    assert!(w.has("past-a") && !w.has("past-a/stop") && !w.has("running-button"));
    let own =
        w.rt.state
            .talk
            .as_ref()
            .unwrap()
            .feed
            .past()
            .next()
            .cloned();
    assert!(stands(&own.unwrap(), false, 0).starts_with("ended with exit 3"));
    w.click("past-a/output");
    w.waits(0.3);
    let front = w.rt.state.beside.front().unwrap();
    let Holds::Output(own) = &front.holds else {
        panic!("no output");
    };
    assert!(own.text.log.plain_text().contains("on port 3000"));
}

#[test]
fn one_that_the_person_stopped_did_not_fail() {
    let mut w = Window::live();
    runs(&mut w, "a", "npm start");
    w.happens(Event::Background { id: "a".into() });
    w.rt.update(|app, _| app.stop("a"));
    w.happens(Event::Finished {
        id: "a".into(),
        finish: Finish::Ran {
            code: 143,
            output: String::new(),
            millis: 5_000,
        },
    });
    let talk = w.rt.state.talk.as_ref().unwrap();
    let own = talk.feed.past().next().unwrap();
    assert!(stands(own, false, 0).starts_with("stopped"));
    assert!(talk.stopping.is_empty());
}

#[test]
fn a_command_that_the_turn_waits_for_has_no_button_that_stops_it_alone() {
    let mut w = Window::live();
    runs(&mut w, "a", "make");
    w.rt.update(|app, tx| app.open_overview(tx));
    w.waits(0.3);
    assert!(w.has("runs-a/output") && !w.has("runs-a/stop"));
}

#[test]
fn what_skel_may_do_is_said_in_plain_words() {
    let mut own = session();
    own.cwd = "/home/you/w".into();
    own.writable = Some(vec!["/home/you/w".into(), "/home/you/data".into()]);
    own.rules = 2;
    let mut w = Window::opened(SIZE, own.clone());
    w.rt.state.home_folder = Some("/home/you".into());
    assert!(of(&w, "Sandbox").starts_with("on for every command"));
    let may = of(&w, "May change");
    assert_eq!(may, "this folder, ~/data, without asking");
    assert_eq!(of(&w, "Network"), "off");
    assert!(of(&w, "Rules").starts_with("2 files"));
    // While it is read-only nothing else holds.
    own.read_only = true;
    let w = Window::opened(SIZE, own.clone());
    assert!(of(&w, "Read-only").contains("no approvals"));
    assert_eq!(of(&w, "Network"), "");
    // What takes a guard away stands out.
    own.read_only = false;
    own.sandbox = "danger-full-access".into();
    own.approvals = "never".into();
    let w = Window::opened(SIZE, own);
    let all = parts(&w.rt.state, w.rt.state.talk.as_ref().unwrap());
    let loud = all[0].facts.iter().filter(|own| own.loud);
    let loud: Vec<_> = loud.map(|own| own.name).collect();
    assert_eq!(loud, ["Sandbox", "May change", "Asks you", "Network"]);
}

#[test]
fn estimates_say_that_they_are_ones() {
    let mut own = session();
    own.limit = Some(100_000);
    let mut w = Window::opened(SIZE, own);
    w.happens(Event::Parts(Parts {
        instructions: 3_000,
        results: 20_000,
        ..Parts::default()
    }));
    w.happens(Event::Usage(Usage {
        input: 25_000,
        context: 25_000,
        ..Usage::default()
    }));
    assert_eq!(of(&w, "Used"), "25%, 25.0k of 100k tokens");
    assert_eq!(
        of(&w, "Left"),
        "75.0k before older conversation is compacted"
    );
    assert_eq!(of(&w, "Instructions"), "about 3.0k");
    assert_eq!(of(&w, "MCP tools"), "", "there are none");
}

#[test]
fn diagnostics_have_nothing_that_was_said_and_name_nobody() {
    let mut own = session();
    let secret = "SECRET";
    own.cwd = format!("/home/you/worktrees/{secret}").into();
    own.file = Some(format!("/home/you/.skel/sessions/{secret}.jsonl").into());
    own.instructions = vec![format!("/home/you/{secret}/AGENTS.md").into()];
    own.writable = Some(vec![format!("/home/you/{secret}").into()]);
    own.account = Some(secret.into());
    own.key = Some(secret.into());
    own.login = Some(secret.into());
    own.notes = vec![secret.into()];
    own.left = Some(secret.into());
    own.unread = Some(secret.into());
    own.recalled = vec![secret.into()];
    own.version = "1.2.3 of /home/you/x".into();
    let mut w = Window::opened(SIZE, own);
    w.rt.state.home_folder = Some("/home/you".into());
    w.rt.state.name = Some(secret.into());
    w.happens(Event::Heard(secret.into()));
    runs(&mut w, "a", &format!("TOKEN={secret} serve"));
    w.happens(Event::Background { id: "a".into() });
    w.happens(Event::Output {
        id: "a".into(),
        text: secret.into(),
    });
    w.happens(Event::Error {
        text: secret.into(),
        cause: skel_events::Cause::Other,
    });
    let app = &w.rt.state;
    let text = diagnostics(app, app.talk.as_ref().unwrap());
    assert!(!text.contains(secret), "{text}");
    assert!(text.contains("engine: 1.2.3 of ~/x"), "{text}");
    assert!(text.contains("background commands: 1"), "{text}");
    assert!(text.contains("sandbox: workspace-write"), "{text}");
}

#[test]
fn every_part_can_be_read_out_at_any_width() {
    for size in [SIZE, (420.0, 500.0)] {
        let mut w = Window::opened(size, session());
        w.rt.update(|app, tx| app.open_overview(tx));
        w.waits(0.3);
        reads_out(&w);
        assert!(w.has("overview-idle") && w.has("beside-diagnostics"));
        w.key(Key::PageDown);
    }
}
