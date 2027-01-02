//! Unit tests for desktop message queuing, steering, draft restoration, and turn cancellation (`talk.rs`).

use skel_events::Ask;
use skel_events::Edit;
use skel_events::Subject;

use skel_events::Cause;

use super::*;
use crate::keys::shortcut;

fn talk() -> Talk {
    Talk::new(Run("r".into()), Session::default(), 1)
}

fn ask(id: u64) -> Event {
    Event::Ask(Ask {
        id,
        title: "Run this command?".into(),
        subject: Subject::Command("ls".into()),
        facts: vec![],
        lasting: None,
    })
}

fn writes(text: &str) -> Event {
    Event::Preview(Piece::Text(text.into()))
}

fn ends(end: End, unread: &[&str]) -> Event {
    Event::TurnEnded {
        end,
        unread: unread.iter().map(ToString::to_string).collect(),
    }
}

fn says(text: &str) -> Act {
    Act::Send(Request::Say(text.into()))
}

fn back(texts: &[&str]) -> Act {
    Act::GiveBack(texts.iter().map(ToString::to_string).collect())
}

/// Everything that the events lead to.
fn after(talk: &mut Talk, events: impl IntoIterator<Item = Event>) -> Vec<Act> {
    events
        .into_iter()
        .flat_map(|own| talk.happened(own, 2))
        .collect()
}

#[test]
fn a_message_waits_until_it_is_heard() {
    let mut talk = talk();
    assert_eq!(talk.say("hi".into(), false), [says("hi")]);
    assert_eq!(talk.told, ["hi"]);
    let acts = after(&mut talk, [Event::TurnStarted, Event::Heard("hi\n".into())]);
    assert!(acts.is_empty() && talk.told.is_empty() && talk.running());
}

#[test]
fn a_message_does_not_cut_an_answer_off() {
    let mut talk = talk();
    after(&mut talk, [Event::TurnStarted, writes("The ans")]);
    assert_eq!(talk.say("also this".into(), false), []);
    assert_eq!(talk.held, ["also this"]);
    let acts = after(
        &mut talk,
        [writes("wer"), Event::Answer("The answer".into())],
    );
    assert_eq!(acts, [says("also this")]);
    assert!(talk.held.is_empty() && talk.told == ["also this"]);
    // Thoughts are cut off by nothing.
    after(&mut talk, [Event::Preview(Piece::Thinking("t".into()))]);
    assert_eq!(talk.say("and".into(), false), [says("and")]);
}

#[test]
fn a_held_message_can_be_taken_back() {
    let mut talk = talk();
    after(&mut talk, [Event::TurnStarted, writes("x")]);
    talk.say("one".into(), false);
    talk.say("two".into(), false);
    assert_eq!(talk.take_back().as_deref(), Some("two"));
    let acts = after(&mut talk, [ends(End::Done, &[])]);
    assert_eq!(acts, [says("one")]);
}

#[test]
fn what_a_turn_did_not_read_comes_back() {
    for (end, expected) in [
        (End::Done, vec![says("held"), back(&["unread"])]),
        (End::Stopped, vec![back(&["unread", "held"])]),
        (End::Failed, vec![back(&["unread", "held"])]),
    ] {
        let mut talk = talk();
        talk.say("unread".into(), false);
        after(&mut talk, [Event::TurnStarted, writes("x")]);
        talk.say("held".into(), false);
        let acts = after(&mut talk, [ends(end, &["unread"])]);
        assert_eq!(acts, expected, "{end:?}");
        assert!(!talk.running());
    }
}

#[test]
fn a_refused_message_comes_back_once() {
    let mut talk = talk();
    talk.say("a".into(), false);
    talk.say("a".into(), false);
    let refused = Event::Refused {
        text: "a".into(),
        why: "no".into(),
    };
    assert_eq!(after(&mut talk, [refused]), [back(&["a"])]);
    assert_eq!(talk.told, ["a"]);
}

#[test]
fn questions_wait_in_their_order_and_go_with_the_turn() {
    let mut talk = talk();
    let acts = after(&mut talk, [Event::TurnStarted, ask(1), ask(2)]);
    assert_eq!((acts, talk.front()), (vec![Act::Asked], Some(1)));
    assert_eq!(talk.attention(), Attention::Asked);
    // One that is not in front goes without a word.
    assert_eq!(after(&mut talk, [ask(3), Event::Withdrawn { id: 2 }]), []);
    assert_eq!(after(&mut talk, [Event::Withdrawn { id: 1 }]), [Act::Asked]);
    assert_eq!(talk.front(), Some(3));
    talk.answered(false, 2);
    assert_eq!(talk.front(), None);
    after(&mut talk, [ask(4)]);
    assert_eq!(after(&mut talk, [ends(End::Stopped, &[])]), [Act::Asked]);
    assert_eq!(talk.front(), None);
}

#[test]
fn nothing_can_be_answered_once_the_engine_is_gone() {
    let mut talk = talk();
    after(&mut talk, [Event::TurnStarted, ask(1), writes("x")]);
    talk.say("held".into(), false);
    talk.told.push("told".into());
    assert_eq!(talk.lost(3), [Act::Asked, back(&["told", "held"])]);
    assert!(talk.front().is_none() && !talk.running());
    assert_eq!(talk.lost(4), []);
}

fn reads(read: u64) -> Event {
    Event::Preview(Piece::Reading(Reading {
        total: 100,
        cached: 0,
        read,
        millis: 5_000,
    }))
}

#[test]
fn a_turn_says_what_it_does() {
    let mut talk = talk();
    assert_eq!(talk.doing(0), None);
    after(&mut talk, [Event::TurnStarted]);
    assert_eq!(talk.doing(0), Some("Working"));
    for (event, doing) in [
        (Event::Preview(Piece::Thinking("t".into())), "Thinking"),
        (Event::Usage(Usage::default()), "Thinking"),
        (writes("w"), "Writing"),
        (
            Event::Preview(Piece::Call("apply_patch".into())),
            "Writing a change",
        ),
        (
            Event::Preview(Piece::Call("exec_command".into())),
            "Writing a command",
        ),
        (Event::Preview(Piece::Over), "Working"),
        (Event::Retrying(Retry::default()), "Retrying"),
        (Event::Preview(Piece::Sent), "Working"),
        (reads(20), "Reading"),
        (Event::Usage(Usage::default()), "Reading"),
        // There is nothing left to read, so what comes next is an answer.
        (reads(100), "Working"),
        (reads(20), "Reading"),
        (Event::Preview(Piece::Text("w".into())), "Writing"),
    ] {
        after(&mut talk, [event.clone()]);
        assert_eq!(talk.doing(0), Some(doing), "{event:?}");
    }
    after(&mut talk, [Event::CompactStarted]);
    assert_eq!(talk.doing(0), Some("Compacting"));
}

#[test]
fn a_wait_for_the_server_runs_out() {
    let mut talk = talk();
    let retry = Retry {
        cause: Cause::Busy,
        wait_ms: Some(28_000),
        attempt: Some(1),
        limit: Some(4),
        ..Retry::default()
    };
    after(&mut talk, [Event::TurnStarted]);
    assert_eq!(talk.retry(2), None);
    // What broke off is told after it, and what was used.
    let rest = [Event::Preview(Piece::Over), Event::Usage(Usage::default())];
    after(&mut talk, [Event::Retrying(retry.clone())]);
    after(&mut talk, rest);
    let left = |millis| Some((&retry, Some(Duration::from_millis(millis))));
    assert_eq!(talk.retry(2), left(28_000));
    assert_eq!(talk.retry(20_002), left(8_000));
    assert_eq!(talk.doing(20_002), Some("Waiting"));
    assert_eq!(talk.retry(99_000), left(0));
    assert_eq!(talk.doing(99_000), Some("Retrying"));
    after(&mut talk, [Event::Preview(Piece::Sent)]);
    assert_eq!((talk.retry(2), talk.doing(2)), (None, Some("Working")));
    // A turn that ends takes it along.
    after(&mut talk, [Event::Retrying(retry), ends(End::Stopped, &[])]);
    assert_eq!(talk.retry(2), None);
}

#[test]
fn a_turn_that_ended_is_news_until_someone_looks() {
    for (end, news) in [
        (End::Done, Attention::Done),
        (End::Failed, Attention::Failed),
        (End::Stopped, Attention::Idle),
    ] {
        let mut talk = talk();
        after(&mut talk, [Event::TurnStarted]);
        assert_eq!(talk.attention(), Attention::Working);
        after(&mut talk, [ends(end, &[])]);
        assert_eq!(talk.attention(), news);
        assert_eq!(talk.looked(), news != Attention::Idle);
        assert_eq!(talk.attention(), Attention::Idle);
    }
}

#[test]
fn a_question_about_an_extension_holds_no_turn_up() {
    let loads = Event::Ask(Ask {
        id: 1 << 63,
        title: "Load the skill notes?".into(),
        subject: Subject::Extension {
            digest: "abc".into(),
            changes: vec![],
            wide: false,
        },
        facts: vec![],
        lasting: None,
    });
    let mut talk = talk();
    after(&mut talk, [loads]);
    assert_eq!(talk.attention(), Attention::Asked);
    after(&mut talk, [Event::TurnStarted]);
    assert_eq!(talk.attention(), Attention::Working);
    after(&mut talk, [ask(1)]);
    assert_eq!(talk.attention(), Attention::Asked);
    // The end of the turn takes its own question along and leaves the other. It is told first.
    assert_eq!(after(&mut talk, [ends(End::Done, &[])]), [Act::Asked]);
    assert_eq!(talk.front(), Some(1 << 63));
    assert_eq!(talk.attention(), Attention::Done);
    talk.looked();
    assert_eq!(talk.attention(), Attention::Asked);
}

fn loads(id: u64) -> Event {
    Event::Ask(Ask {
        id,
        title: "Load the panel p?".into(),
        subject: Subject::Extension {
            digest: "abc".into(),
            changes: vec![],
            wide: false,
        },
        facts: vec![],
        lasting: None,
    })
}

#[test]
fn what_the_turn_asks_goes_before_a_question_about_an_extension() {
    let mut talk = talk();
    let acts = after(&mut talk, [Event::TurnStarted, loads(9)]);
    assert_eq!(acts, [Act::Asked]);
    talk.cards[0].drawn(0.0);
    assert!(!talk.cards[0].settling(5.0));
    // It takes the place on the screen, so the other one is shown anew after it.
    assert_eq!(after(&mut talk, [ask(1)]), [Act::Asked]);
    assert!(talk.cards[1].settling(5.0));
    // One more of the turn's waits behind the first one, and so does one about an extension.
    talk.cards[0].drawn(5.0);
    assert_eq!(after(&mut talk, [ask(2), loads(10)]), []);
    assert!(!talk.cards[0].settling(9.0));
    let ids: Vec<_> = talk.cards.iter().map(|card| card.ask.id).collect();
    assert_eq!(ids, [1, 2, 9, 10]);
}

#[test]
fn a_question_about_an_extension_says_nothing_of_the_turn() {
    let mut talk = talk();
    let thinks = Event::Preview(Piece::Thinking("t".into()));
    after(&mut talk, [Event::TurnStarted, thinks, loads(9)]);
    assert_eq!(talk.doing(2), Some("Thinking"));
    // A request that is sent again is not through.
    after(&mut talk, [Event::Retrying(Retry::default()), loads(8)]);
    assert!(talk.retry(2).is_some());
    after(&mut talk, [ask(1)]);
    assert!(talk.retry(2).is_none() && talk.doing(2) == Some("Working"));
}

#[test]
fn only_changes_that_were_made_are_listed() {
    let mut talk = talk();
    let patch = |id: &str, path: &str| Event::Started {
        id: id.into(),
        tool: Tool::Patch {
            changes: vec![Change {
                path: path.into(),
                moved_to: None,
                edit: Edit::Added("x".into()),
            }],
        },
    };
    let over = |id: &str, finish| Event::Finished {
        id: id.into(),
        finish,
    };
    after(
        &mut talk,
        [
            patch("1", "/a"),
            patch("2", "/b"),
            over("2", Finish::Declined(None)),
            over("1", Finish::Patched),
            patch("3", "/c"),
            over("3", Finish::Failed("no".into())),
        ],
    );
    let paths: Vec<_> = talk.changes.iter().map(|own| own.path.clone()).collect();
    assert_eq!(paths, [std::path::PathBuf::from("/a")]);
}

#[test]
fn a_failure_says_whether_the_message_is_kept() {
    for (heard, kept) in [(true, true), (false, false)] {
        let mut talk = talk();
        after(&mut talk, [Event::TurnStarted]);
        if heard {
            after(&mut talk, [Event::Heard("hi".into())]);
        }
        let error = Event::Error {
            text: "why".into(),
            cause: Cause::Other,
        };
        after(&mut talk, [error]);
        let said = format!("{:?}", talk.feed.transcript().messages);
        assert_eq!(said.contains("is kept"), kept, "{said}");
    }
}

#[test]
fn the_context_is_a_share_of_the_limit() {
    let mut talk = talk();
    assert_eq!(talk.context(), None);
    talk.session.limit = Some(200);
    talk.usage.context = 25;
    assert_eq!(talk.context(), Some(13));
    talk.session.limit = Some(0);
    assert_eq!(talk.context(), None);
}

#[test]
fn a_session_that_is_opened_twice_has_two_transcripts() {
    let session = Session {
        thread_id: "t".into(),
        notes: vec!["mind this".into()],
        ..Session::default()
    };
    let first = Talk::new(Run("1".into()), session.clone(), 1);
    let second = Talk::new(Run("2".into()), session, 1);
    assert_ne!(first.feed.name(), second.feed.name());
    // The page of a new session tells the notes, until there is something else to show.
    let mut new = first;
    assert!(new.feed.is_empty() && new.notes == ["mind this"]);
    after(&mut new, [Event::TurnStarted]);
    assert!(!new.feed.is_empty() && new.notes.is_empty());
    // One that goes on has its notes after what was said.
    let session = Session {
        earlier: vec![skel_events::Said::Person("q".into())],
        ..second.session.clone()
    };
    let old = Talk::new(Run("3".into()), session, 1);
    assert!(old.notes.is_empty());
    assert!(format!("{:?}", old.feed.transcript().messages).contains("mind this"));
}

#[test]
fn a_message_waits_while_room_is_made() {
    let mut talk = talk();
    assert_eq!(talk.compact(), [Act::Send(Request::Compact)]);
    assert_eq!(talk.compact(), [], "once is enough");
    // Before the engine says that it began, and after.
    assert_eq!(talk.say("one".into(), false), []);
    after(&mut talk, [Event::CompactStarted]);
    assert_eq!(talk.say("two".into(), false), []);
    let acts = after(&mut talk, [ends(End::Done, &[])]);
    assert_eq!(acts, [says("one"), says("two")]);
    // One that cannot begin gives them back.
    talk.compact();
    talk.say("three".into(), false);
    let error = Event::Error {
        text: "no".into(),
        cause: Cause::Other,
    };
    assert_eq!(after(&mut talk, [error]), [back(&["three"])]);
    assert!(!talk.running());
}

#[test]
fn read_only_replaces_what_the_session_may_do_and_is_said_once() {
    use skel_events::Permissions;
    let mut talk = talk();
    let may = |read_only: bool| Permissions {
        read_only,
        sandbox: if read_only {
            "read-only"
        } else {
            "workspace-write"
        }
        .into(),
        approvals: if read_only { "never" } else { "on-request" }.into(),
        ..Permissions::default()
    };
    let rev = talk.feed.rev();
    after(&mut talk, [Event::Permissions(may(true))]);
    assert!(talk.session.read_only && talk.feed.rev() > rev);
    assert_eq!(
        crate::view::footer::may(&talk.session),
        [(
            format!("read-only · {} turns it off", shortcut!("shift+r")),
            false
        )]
    );
    // The engine says it again when it refuses a change, and that is no news.
    let rev = talk.feed.rev();
    after(&mut talk, [Event::Permissions(may(true))]);
    assert_eq!(talk.feed.rev(), rev);
    after(&mut talk, [Event::Permissions(may(false))]);
    assert!(!talk.session.read_only && talk.session.sandbox == "workspace-write");
    assert!(talk.feed.rev() > rev);
}

#[test]
fn a_full_context_says_which_part_filled_it() {
    let full = |parts: Option<Parts>| {
        let mut talk = talk();
        let error = Event::Error {
            text: "ctrl+c".into(),
            cause: Cause::Full,
        };
        after(&mut talk, [Event::TurnStarted]);
        after(&mut talk, parts.map(Event::Parts));
        after(&mut talk, [error]);
        format!("{:?}", talk.feed.transcript().messages)
    };
    let parts = Parts {
        results: 9,
        messages: 1,
        ..Parts::default()
    };
    let said = full(Some(parts));
    assert!(said.contains("Start a new session"), "{said}");
    assert!(said.contains("Command output") && said.contains("90%"));
    assert!(!full(None).contains("estimate"));
}

/// Read-only is on or off, and these commands still run with more than that, each named as its call.
fn may(read_only: bool, wider: &[&str]) -> Event {
    let own = |name: &&str| (format!("call {name}"), name.to_string());
    Event::Permissions(skel_events::Permissions {
        read_only,
        wider: wider.iter().map(own).collect(),
        ..Default::default()
    })
}

#[test]
fn what_may_still_change_things_is_asked_about_and_holds_the_next_message() {
    for stops in [true, false] {
        let mut talk = talk();
        assert_eq!(talk.read_only(), Request::ReadOnly(true));
        // The engine has yet to say what still runs.
        assert_eq!(talk.say("go".into(), false), []);
        let acts = after(&mut talk, [may(true, &["serve", "watch"])]);
        assert_eq!(acts, [Act::Asked]);
        assert_eq!(talk.attention(), Attention::Asked);
        assert!(!talk.held_up() && talk.cards[0].at == 1);
        assert_eq!(talk.say("and".into(), true), []);
        assert_eq!(talk.held, ["go", "and"]);
        // Nor can one be sent by hand, or by the end of a summary.
        assert!(!talk.reads() && talk.send_held(0, "go").is_empty());
        talk.compact();
        assert_eq!(
            after(&mut talk, [Event::CompactStarted, ends(End::Done, &[])]),
            []
        );
        assert_eq!(talk.held, ["go", "and"]);

        let left = talk.cards[0].left_running();
        assert!(
            left.starts_with("2 commands keep running. They can still"),
            "{left}"
        );
        let rev = talk.feed.rev();
        assert_eq!(talk.answered(stops, 2), [says("go"), says("and")]);
        assert_eq!(talk.stopping.len(), if stops { 2 } else { 0 });
        // Only a no says what it means.
        assert_eq!(talk.feed.rev() > rev, !stops);
    }
}

#[test]
fn nothing_is_asked_where_nothing_runs_or_the_mode_did_not_change() {
    let mut talk = talk();
    talk.read_only();
    talk.say("go".into(), false);
    assert_eq!(after(&mut talk, [may(true, &[])]), [says("go")]);
    after(&mut talk, [Event::TurnStarted, ends(End::Done, &[])]);
    // It was on already, and then it goes off.
    assert_eq!(after(&mut talk, [may(true, &["serve"])]), []);
    assert_eq!(talk.read_only(), Request::ReadOnly(false));
    assert_eq!(after(&mut talk, [may(false, &[])]), []);
    assert!(talk.cards.is_empty());

    // The engine could not turn it on. What was sent was meant for a session that changes nothing.
    talk.read_only();
    talk.say("look".into(), false);
    assert_eq!(after(&mut talk, [may(false, &[])]), [back(&["look"])]);
}

#[test]
fn a_command_that_ends_is_asked_about_no_more() {
    let over = |name: &str| Event::Finished {
        id: format!("call {name}"),
        finish: Finish::Ended,
    };
    let mut talk = talk();
    talk.read_only();
    after(&mut talk, [may(true, &["serve", "watch"])]);
    talk.say("go".into(), false);
    assert_eq!(after(&mut talk, [over("serve"), over("other")]), []);
    let card = &talk.cards[0];
    assert_eq!(card.ask.title, "Stop this background command?");
    assert_eq!(card.stops().collect::<Vec<_>>(), ["call watch"]);
    assert_eq!(after(&mut talk, [over("watch")]), [Act::Asked, says("go")]);

    // With the engine gone there is nobody to stop anything.
    talk.read_only();
    after(&mut talk, [may(false, &[])]);
    talk.read_only();
    after(&mut talk, [may(true, &["serve"])]);
    talk.say("more".into(), false);
    let acts = talk.lost(3);
    assert!(
        acts.contains(&Act::Asked) && talk.cards.is_empty(),
        "{acts:?}"
    );
    assert!(matches!(acts.last(), Some(Act::GiveBack(own)) if own.contains(&"more".to_string())));
}
