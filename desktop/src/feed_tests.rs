//! Unit tests for desktop turn timeline ordering, streaming preview replacement, and tool-step folding (`feed.rs`).

use opencode_kit::model::ToolStatus;

use skel_events::Retry;

use super::*;

/// The transcript, a line for each thing in it.
fn told_by(feed: &Feed) -> Vec<String> {
    let mut out = vec![];
    for message in &feed.transcript.messages {
        match message {
            Message::User { text, .. } => {
                out.push(format!("person: {}", text.with_str(str::to_owned)));
            }
            Message::Assistant(own) => {
                for part in own.parts.iter() {
                    out.push(match part {
                        Part::Text { text } => format!("text: {}", text.with_str(str::to_owned)),
                        Part::Reasoning { text, .. } => {
                            format!("thought: {}", text.as_cow())
                        }
                        Part::Tool(tool) => format!("{}: {:?}", tool.name, tool.status),
                    });
                }
                if let Some(failure) = own.failure() {
                    out.push(format!("failed {}: {}", failure.kind, failure.message));
                }
            }
            Message::Notice(notice) => {
                if let opencode_kit::model::NoticeKind::Text(text) = &notice.kind {
                    out.push(format!("note: {text}"));
                }
            }
            Message::Compaction(_) => out.push("compaction".into()),
            Message::Note { text, .. } => out.push(format!("shell note: {text}")),
        }
    }
    out
}

fn fed(events: impl IntoIterator<Item = Event>) -> Feed {
    let mut feed = Feed::new("test");
    for event in events {
        feed.take(&event, 1_700_000_000_000);
    }
    feed.settle();
    feed
}

fn thinks(text: &str) -> Event {
    Event::Thinking(text.into())
}
fn coming(text: &str) -> Event {
    Event::Preview(Piece::Text(text.into()))
}
fn coming_thought(text: &str) -> Event {
    Event::Preview(Piece::Thinking(text.into()))
}
fn answer(text: &str) -> Event {
    Event::Answer(text.into())
}
fn run(id: &str) -> Event {
    Event::Started {
        id: id.into(),
        tool: Tool::Run {
            command: "ls".into(),
        },
    }
}
fn ran(id: &str, code: i32) -> Event {
    Event::Finished {
        id: id.into(),
        finish: Finish::Ran {
            code,
            output: "out".into(),
            millis: 1,
        },
    }
}
fn ends(end: End) -> Event {
    Event::TurnEnded {
        end,
        unread: vec![],
    }
}

#[test]
fn a_turn_is_told_in_its_order() {
    let feed = fed([
        Event::TurnStarted,
        Event::Heard("fix it".into()),
        thinks("one "),
        thinks("two"),
        run("a"),
        ran("a", 1),
        thinks("three"),
        answer("done"),
        ends(End::Done),
    ]);
    assert_eq!(
        told_by(&feed),
        [
            "person: fix it",
            "thought: one two",
            "shell: Completed",
            "note: ls · exit 1",
            "thought: three",
            "text: done",
        ]
    );
    assert!(!feed.transcript.busy());
}

#[test]
fn a_preview_is_replaced_by_what_the_engine_counts() {
    let feed = fed([
        Event::Preview(Piece::Sent),
        coming_thought("think"),
        coming("An ans"),
        coming("wer"),
        Event::Preview(Piece::Over),
        thinks("thi"),
        thinks("nk"),
        answer("An answer."),
        Event::Preview(Piece::Sent),
        coming("More"),
        answer("More."),
        ends(End::Done),
    ]);
    assert_eq!(
        told_by(&feed),
        ["thought: think", "text: An answer.", "text: More."]
    );
}

#[test]
fn a_response_of_several_answers_is_told_once() {
    let preview = [
        Event::Preview(Piece::Sent),
        coming_thought("one"),
        coming("ALPHA"),
        coming_thought("two"),
        coming("OMEGA"),
    ];
    let whole = ["thought: one", "text: ALPHA", "thought: two", "text: OMEGA"];
    let mut events = preview.to_vec();
    events.push(Event::Preview(Piece::Over));
    events.extend([
        thinks("one"),
        answer("ALPHA"),
        thinks("two"),
        answer("OMEGA"),
    ]);
    events.push(ends(End::Done));
    assert_eq!(told_by(&fed(events)), whole);
    // Broken off and sent again, nothing of the first is left.
    let mut events = preview.to_vec();
    events.push(Event::Retrying(Retry::default()));
    events.extend(preview.clone());
    events.extend([
        thinks("one"),
        answer("ALPHA"),
        thinks("two"),
        answer("OMEGA"),
    ]);
    assert_eq!(told_by(&fed(events)), whole);
    // Stopped, what could be read stays, and says so once.
    let mut events = preview.to_vec();
    events.push(ends(End::Stopped));
    let told = told_by(&fed(events));
    assert_eq!(told[..4], whole);
    assert_eq!(
        told.iter().filter(|line| line.contains("Cut off")).count(),
        1
    );
}

#[test]
fn a_preview_that_was_wrong_gives_way() {
    let feed = fed([
        Event::Preview(Piece::Sent),
        coming("Preview"),
        coming_thought("late"),
        thinks("first"),
        answer("Said"),
        ends(End::Done),
    ]);
    assert_eq!(told_by(&feed), ["thought: first", "text: Said"]);
    let feed = fed([
        coming("Some"),
        Event::Text("Some more".into()),
        answer("Some more."),
    ]);
    assert_eq!(told_by(&feed), ["text: Some more."]);
}

#[test]
fn a_compaction_that_was_stopped_is_over() {
    for end in [End::Stopped, End::Failed] {
        let mut feed = fed([Event::Compacting, ends(end)]);
        assert!(!feed.compacting);
        let Some(Message::Compaction(own)) = feed.transcript.messages.first() else {
            panic!("no compaction");
        };
        let status = format!("{:?}", own.status);
        assert_eq!(status, "Failed");
        let rev = feed.rev();
        feed.lost(3);
        assert!(feed.rev() > rev);
    }
}

#[test]
fn a_previewed_thought_before_a_call_is_told_once() {
    let feed = fed([
        Event::Preview(Piece::Sent),
        coming_thought("think"),
        Event::Preview(Piece::Call("exec_command".into())),
        thinks("think"),
        run("a"),
        ran("a", 0),
        Event::Preview(Piece::Sent),
        coming("Done"),
        answer("Done"),
    ]);
    assert_eq!(
        told_by(&feed),
        ["thought: think", "shell: Completed", "text: Done"]
    );
}

#[test]
fn a_request_that_is_sent_again_leaves_nothing_of_the_first() {
    let feed = fed([
        Event::Preview(Piece::Sent),
        coming_thought("wrong"),
        coming("Wrong"),
        Event::Retrying(Retry::default()),
        Event::Preview(Piece::Sent),
        coming_thought("right"),
        coming("Right"),
        thinks("right"),
        answer("Right"),
        ends(End::Done),
    ]);
    assert_eq!(told_by(&feed), ["thought: right", "text: Right"]);
}

#[test]
fn an_answer_that_was_cut_off_stays_and_says_so() {
    for (end, last) in [(End::Stopped, "failed aborted: Stopped"), (End::Failed, "")] {
        let feed = fed([Event::Preview(Piece::Sent), coming("Half an"), ends(end)]);
        let told = told_by(&feed);
        assert_eq!(told[0], "text: Half an");
        assert!(told.iter().any(|line| line.contains("Cut off")), "{told:?}");
        assert!(
            last.is_empty() || told.contains(&last.to_string()),
            "{told:?}"
        );
        assert!(!feed.transcript.busy());
    }
}

#[test]
fn calls_that_run_side_by_side_each_get_their_own_end() {
    let mut events: Vec<Event> = ["a", "b", "c"].map(run).into();
    events.push(Event::Output {
        id: "b".into(),
        text: "of b".into(),
    });
    events.extend([ran("a", 0), ran("b", 3), ran("c", 0)]);
    let feed = fed(events);
    let shell = "shell: Completed";
    assert_eq!(told_by(&feed), [shell, shell, shell, "note: ls · exit 3"]);
    let Message::Assistant(step) = &feed.transcript.messages[0] else {
        panic!("no step");
    };
    let exits = step.parts.iter().map(|part| match part {
        Part::Tool(tool) => tool.payload.summary().exit(),
        _ => None,
    });
    assert_eq!(exits.collect::<Vec<_>>(), [Some(0), Some(3), Some(0)]);
}

#[test]
fn a_call_that_the_turn_left_open_is_stopped_with_it() {
    let feed = fed([run("a"), ends(End::Stopped)]);
    let Message::Assistant(step) = &feed.transcript.messages[0] else {
        panic!("no step");
    };
    let Some(Part::Tool(tool)) = step.parts.iter().next() else {
        panic!("no call");
    };
    assert!(matches!(tool.status, ToolStatus::Completed));
    assert!(feed.calls.is_empty());
}

#[test]
fn a_command_in_the_background_outlives_its_turn() {
    let mut feed = fed([
        run("a"),
        Event::Background { id: "a".into() },
        answer("It runs."),
        ends(End::Done),
    ]);
    let listed = feed.background();
    assert_eq!((listed.len(), listed[0].what.as_str()), (1, "ls"));
    assert!(!listed[0].behind && listed[0].ended.is_none());
    feed.take(&ran("a", 0), 2);
    assert_eq!(feed.background(), []);
}

#[test]
fn what_a_command_left_behind_is_listed_until_it_ends() {
    let tool = Tool::Run {
        command: "serve &".into(),
    };
    let left = Event::LeftBehind {
        id: "a".into(),
        tool,
    };
    // Before the command's own end, as the engine tells it.
    let mut feed = fed([run("a"), left.clone()]);
    assert_eq!(feed.background().len(), 1);
    feed.take(&ran("a", 0), 2);
    assert_eq!(feed.background().len(), 1, "it still runs");
    let over = Event::Finished {
        id: "a".into(),
        finish: Finish::Ended,
    };
    feed.take(&over, 3);
    assert_eq!(feed.background(), []);
    // And after it.
    let mut feed = fed([run("a"), ran("a", 0), left]);
    assert_eq!(feed.background().len(), 1);
    feed.take(&over, 3);
    assert_eq!(feed.background(), []);
}

#[test]
fn a_message_to_the_running_turn_stands_where_it_was_read() {
    let feed = fed([
        Event::Heard("first".into()),
        run("a"),
        ran("a", 0),
        Event::Heard("and this".into()),
        answer("Both."),
        ends(End::Done),
    ]);
    assert_eq!(
        told_by(&feed),
        [
            "person: first",
            "shell: Completed",
            "person: and this",
            "text: Both.",
        ]
    );
}

#[test]
fn a_failure_is_shown_with_its_words() {
    let mut feed = fed([Event::TurnStarted, Event::Heard("hi".into())]);
    feed.failed("connection aborted by peer", 2);
    feed.take(&ends(End::Failed), 3);
    assert_eq!(
        told_by(&feed),
        [
            "person: hi",
            "failed skel.failed: connection aborted by peer",
        ]
    );
}

#[test]
fn a_tools_failure_is_not_taken_for_a_stop() {
    for why in [
        "connection aborted",
        "Interrupted system call",
        "ABORT abort",
    ] {
        let kept = unmistaken(why);
        let lower = kept.to_ascii_lowercase();
        assert!(
            !lower.contains("abort") && !lower.contains("interrupt"),
            "{kept}"
        );
        assert_eq!(kept.replace('\u{2060}', ""), why);
    }
    assert_eq!(unmistaken("no such file"), "no such file");
}

#[test]
fn an_engine_that_is_gone_leaves_nothing_running() {
    let mut feed = fed([
        run("a"),
        Event::Background { id: "a".into() },
        run("b"),
        coming("Half"),
    ]);
    feed.lost(2);
    assert_eq!(feed.background(), []);
    assert!(feed.calls.is_empty() && feed.step.is_none());
    assert!(!feed.transcript.busy());
}

#[test]
fn only_the_end_of_a_long_output_is_kept_while_it_runs() {
    let mut feed = fed([run("a")]);
    for _ in 0..100 {
        let text = "ự\n".repeat(1_000);
        feed.take(
            &Event::Output {
                id: "a".into(),
                text,
            },
            2,
        );
    }
    feed.settle();
    let call = &feed.calls["a"];
    assert!(call.output.len() <= 2 * LIVE && call.gone > 0);
    assert!(call.printed().starts_with('…'));
    // All of it is counted, so that whoever has a part of it knows what is new.
    let count = 100 * "ự\n".repeat(1_000).len();
    let printed = Printed::Runs(count, &call.output);
    assert_eq!(feed.printed_by("a"), Some(printed));
    let rev = feed.rev();
    feed.settle();
    assert_eq!(feed.rev(), rev, "nothing new is nothing to draw");
}

#[test]
fn a_change_is_drawn_from_the_edit() {
    let change = |edit, moved_to: Option<&str>| Change {
        path: "/w/a".into(),
        moved_to: moved_to.map(Into::into),
        edit,
    };
    let diff = "--- a/w/a\n+++ b/w/a\n@@ -1,2 +1,2 @@\n x\n-a\n+b\n";
    let drawn = files(&[
        change(Edit::Added("1\n2".into()), None),
        change(Edit::Removed("1\n".into()), None),
        change(Edit::Changed(diff.into()), Some("/w/b")),
        change(Edit::Added(String::new()), None),
        change(Edit::Changed(String::new()), Some("/w/c")),
    ]);
    let of = |at: usize, name: &str| drawn[at][name].clone();
    assert_eq!(drawn.as_array().unwrap().len(), 3);
    assert_eq!(of(0, "patch"), "@@ -0,0 +1,2 @@\n+1\n+2\n");
    assert_eq!(
        (of(0, "status"), of(0, "additions")),
        ("added".into(), 2.into())
    );
    assert_eq!(of(1, "patch"), "@@ -1,1 +0,0 @@\n-1\n");
    // The names over a diff are no lines of it.
    assert_eq!(
        (of(2, "additions"), of(2, "deletions")),
        (1.into(), 1.into())
    );
    assert_eq!(of(2, "file"), "/w/b");
    let undrawn = |edit, moved| undrawn(&change(edit, moved));
    assert_eq!(undrawn(Edit::Added("x".into()), None), None);
    assert!(
        undrawn(Edit::Added(String::new()), None)
            .unwrap()
            .contains("empty")
    );
    let moved = undrawn(Edit::Changed(String::new()), Some("/w/c"));
    assert_eq!(moved.unwrap(), "Moved /w/a to /w/c");
}

#[test]
fn a_name_the_model_made_up_gets_no_picture_of_its_own() {
    for name in [
        "question",
        "todowrite",
        "generate_image",
        "evil.tool",
        "shell",
    ] {
        let tool = Tool::Other {
            name: name.into(),
            detail: String::new(),
        };
        let (drawn, input) = named(&tool);
        assert_eq!(drawn, "shell");
        assert_eq!(input["command"], format!("# {name}"));
    }
}

#[test]
fn output_keeps_its_colours_and_no_other_code() {
    assert_eq!(
        printed("\x1b[1;32mok\x1b[0m\r\nx"),
        "\x1b[1;32mok\x1b[0m\nx"
    );
    assert_eq!(printed("10%\r50%\r100%"), "100%");
    assert_eq!(printed("\x1b]52;c;eA==\x07"), "\\u{1b}]52;c;eA==\\u{7}");
    assert_eq!(printed("\x1b[2Jx\x1b["), "\\u{1b}[2Jx\\u{1b}[");
    assert_eq!(printed("a\u{202e}b"), "a\\u{202e}b");
}

#[test]
fn every_change_moves_the_revision() {
    let mut feed = Feed::new("test");
    let events = [
        Event::Heard("hi".into()),
        coming("a"),
        answer("ab"),
        run("a"),
        ran("a", 0),
        Event::Note("n".into()),
        Event::Compacting,
        Event::Compacted {
            how: Compacted::Summary,
            summary: Some("s".into()),
        },
        ends(End::Done),
    ];
    for event in events {
        let rev = feed.rev();
        feed.take(&event, 1);
        assert!(feed.rev() > rev, "{event:?}");
    }
}

#[test]
fn a_long_aside_is_told_whole_and_as_it_was_written() {
    let long = "set `model_context_window` in the profile to what the *server* has, not a guess";
    let feed = fed([
        thinks("t"),
        Event::Warning(long.into()),
        Event::Note("short".into()),
        answer("a"),
    ]);
    let told = told_by(&feed);
    assert_eq!(told.len(), 4, "{told:?}");
    assert!(
        told[1].starts_with("text: > **Skel** · set \\`model\\_context\\_window\\`"),
        "{told:?}"
    );
    assert!(told[1].contains("\\*server\\*"), "{told:?}");
    assert_eq!(told[2..], ["note: short", "text: a"]);
}

#[test]
fn an_earlier_conversation_is_over() {
    let mut feed = Feed::new("test");
    let said = [
        Said::Person("q".into()),
        Said::Model("a".into()),
        Said::Model("b".into()),
    ];
    feed.earlier(1, &said, 5);
    let told = told_by(&feed);
    assert_eq!(
        told[0],
        "note: 1 earlier message is saved but not shown here"
    );
    assert_eq!(told[1..], ["person: q", "text: a", "text: b"]);
    assert!(!feed.transcript.busy());
}

#[test]
fn a_change_is_not_told_as_made_before_it_is() {
    let changes = vec![Change {
        path: "/w/new".into(),
        moved_to: None,
        edit: Edit::Added("x".into()),
    }];
    let started = Event::Started {
        id: "a".into(),
        tool: Tool::Patch { changes },
    };
    let drawn = |feed: &Feed| {
        let tools = feed.transcript.messages.iter().flat_map(|m| match m {
            Message::Assistant(own) => own.parts.iter().collect(),
            _ => vec![],
        });
        tools.into_iter().any(|part| match part {
            Part::Tool(tool) => tool.payload.metadata().to_string().contains("/w/new"),
            _ => false,
        })
    };
    let mut feed = fed([started]);
    assert!(!drawn(&feed));
    let over = Event::Finished {
        id: "a".into(),
        finish: Finish::Patched,
    };
    feed.take(&over, 2);
    assert!(drawn(&feed));
}

#[test]
fn a_run_of_many_changed_files_comes_folded() {
    let patch = |id: &str, files: std::ops::Range<usize>| {
        let changes = files.map(|at| Change {
            path: format!("/w/{at}").into(),
            moved_to: None,
            edit: Edit::Added("x".into()),
        });
        let tool = Tool::Patch {
            changes: changes.collect(),
        };
        let started = Event::Started {
            id: id.into(),
            tool,
        };
        (started, id.to_owned())
    };
    let takes = |feed: &mut Feed, (started, id): (Event, String), finish| {
        feed.take(&started, 1);
        feed.take(&Event::Finished { id, finish }, 1);
        let folds = feed.folds().into_iter();
        folds
            .map(|card| (card.first, card.file))
            .collect::<Vec<_>>()
    };
    let is = |first: &str, files: std::ops::Range<usize>| {
        let files = files.map(|at| (first.to_owned(), format!("/w/{at}")));
        files.collect::<Vec<_>>()
    };
    // One patch of many files has all of them folded, and one of a few has none.
    let mut feed = fed([]);
    assert_eq!(takes(&mut feed, patch("1", 0..OPEN), Finish::Patched), []);
    let mut feed = fed([]);
    let many = takes(&mut feed, patch("1", 0..OPEN + 1), Finish::Patched);
    assert_eq!(many, is("1", 0..OPEN + 1));
    // In a run of patches those that are too many are, also over several responses.
    let mut feed = fed([]);
    for at in 0..OPEN {
        let id = at.to_string();
        let own = takes(&mut feed, patch(&id, at..at + 1), Finish::Patched);
        assert_eq!(own, []);
        feed.take(&Event::Preview(Piece::Sent), 1);
    }
    // One that has a card there already keeps it as it is.
    assert_eq!(takes(&mut feed, patch("a", 3..4), Finish::Patched), []);
    let one_more = takes(&mut feed, patch("b", OPEN..OPEN + 1), Finish::Patched);
    assert_eq!(one_more, is("0", OPEN..OPEN + 1));
    // A patch that failed parts them, and so does anything that is said.
    takes(&mut feed, patch("c", 50..51), Finish::Failed("no".into()));
    assert_eq!(takes(&mut feed, patch("d", 60..61), Finish::Patched), []);
    let many = takes(&mut feed, patch("e", 61..61 + OPEN), Finish::Patched);
    assert_eq!(many, is("d", 61..61 + OPEN));
    feed.take(&thinks("On to the next."), 1);
    assert_eq!(takes(&mut feed, patch("f", 90..91), Finish::Patched), []);
}

fn patch(id: &str, path: &str) -> [Event; 2] {
    let changes = vec![Change {
        path: path.into(),
        moved_to: None,
        edit: Edit::Added("a\nb\n".into()),
    }];
    let tool = Tool::Patch { changes };
    let id = id.to_owned();
    let finish = Finish::Patched;
    [
        Event::Started {
            id: id.clone(),
            tool,
        },
        Event::Finished { id, finish },
    ]
}

/// The messages of the person, by the numbers that the view knows them by.
fn said_by(feed: &Feed) -> Vec<String> {
    let messages = feed.transcript.messages.iter();
    let own = messages.filter(|own| matches!(own, Message::User { .. }));
    own.map(|own| own.id().to_owned()).collect()
}

#[test]
fn each_turn_keeps_the_files_that_it_changed() {
    let mut events = vec![Event::TurnStarted, Event::Heard("one".into())];
    events.extend(patch("a", "/w/a.rs"));
    // This is still the first turn.
    events.push(Event::Heard("and this".into()));
    events.extend(patch("b", "/w/b.rs"));
    let mut feed = fed(events);
    assert!(
        said_by(&feed)
            .iter()
            .all(|own| feed.turn_changes(own).is_none())
    );
    let mut then = vec![ends(End::Done), Event::Heard("two".into())];
    then.extend(patch("c", "/w/c.rs"));
    then.extend([
        ends(End::Stopped),
        Event::Heard("three".into()),
        ends(End::Done),
    ]);
    for event in &then {
        feed.take(event, 0);
    }
    let files = said_by(&feed).into_iter().map(|own| {
        let files = feed.turn_changes(&own)?.iter();
        Some(files.map(|own| own.file.clone().unwrap().into()).collect())
    });
    let files: Vec<Option<Vec<String>>> = files.collect();
    let of = |names: &[&str]| Some(names.iter().map(ToString::to_string).collect());
    let first = of(&["/w/a.rs", "/w/b.rs"]);
    assert_eq!(files, [first, None, of(&["/w/c.rs"]), None]);
}

#[test]
fn a_step_that_failed_is_told_on_a_row_of_its_own() {
    let command = "cargo test --workspace --all-features --no-fail-fast".to_owned();
    let long = Tool::Run { command };
    let ran = |code| Finish::Ran {
        code,
        output: String::new(),
        millis: 1,
    };
    let said = failure(&long, &ran(101)).unwrap();
    assert!(said.starts_with("cargo test") && said.ends_with("… · exit 101"));
    // A longer one would be told as a quote.
    assert_eq!(said.chars().count(), SHORT);
    let failed = Finish::Failed("why".into());
    assert!(failure(&long, &failed).unwrap().ends_with("· failed"));
    for fine in [ran(0), Finish::Stopped("".into()), Finish::Declined(None)] {
        assert_eq!(failure(&long, &fine), None);
    }
}

#[test]
fn a_command_that_takes_long_is_told_with_its_last_line() {
    let mut feed = Feed::new("s");
    feed.take(&run("a"), 1000);
    let text = "one\n\u{1b}[31mtwo\u{1b}[0m\n\n".into();
    feed.take(
        &Event::Output {
            id: "a".into(),
            text,
        },
        1100,
    );
    assert_eq!(feed.waits_for(1799), None);
    assert_eq!(feed.long_in(1799), Some(1));
    assert_eq!(feed.waits_for(1800), Some(("ls".into(), "two".into())));
    assert_eq!(feed.long_in(1800), None);
    // One that goes on behind the turn is told in another place.
    feed.take(&Event::Background { id: "a".into() }, 1900);
    assert_eq!(feed.waits_for(9000), None);
    feed.take(&run("b"), 9000);
    feed.take(&ran("b", 0), 9900);
    assert_eq!((feed.waits_for(9900), feed.long_in(9900)), (None, None));
}
