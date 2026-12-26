//! A made-up session, for looking at the window and measuring it without an engine or a model.

use skel_events::Change;
use skel_events::Edit;
use skel_events::End;
use skel_events::Event;
use skel_events::Finish;
use skel_events::Said;
use skel_events::Session;
use skel_events::Tool;
use skel_events::Usage;

pub fn session() -> Session {
    Session {
        version: "0.0.0".into(),
        profile: "hosted".into(),
        model: "deepseek-flash".into(),
        effort: Some("high".into()),
        efforts: ["low", "high", "max"]
            .map(|own| (own.into(), String::new()))
            .to_vec(),
        route: "api.example.com".into(),
        sandbox: "workspace-write".into(),
        approvals: "on-request".into(),
        writable: Some(vec!["/home/you/parser".into()]),
        cwd: "/home/you/parser".into(),
        thread_id: "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04".into(),
        window: Some(262_144),
        limit: Some(200_000),
        cue: Some(85),
        motion: true,
        resumed: true,
        before: 3,
        earlier: vec![
            Said::Person("What does `parse` do with an empty line?".into()),
            Said::Model("It skips it. The check is in `src/parse.rs`, in `next_line`.".into()),
        ],
        ..Session::default()
    }
}

const DIFF: &str = "@@ -6,7 +6,7 @@ pub fn parse(text: &str) -> Vec<Token> {
     let mut tokens = vec![];
     let mut start = 0;
-    let end = 0;
+    let end = text.len();
     while start < end {
         tokens.push(next(text, &mut start));
     }
";

const ANSWER: &str = "The test fails because `end` was **0**, so the loop never ran.

1. `end` is now the length of the text.
2. A new test covers an empty input.

```rust
let end = text.len();
```

| Input | Before | Now |
| --- | ---: | ---: |
| `a b` | 0 tokens | 2 tokens |
| *(empty)* | 0 tokens | 0 tokens |
";

/// The events of one turn, the `at`th.
pub fn turn(at: usize) -> Vec<Event> {
    let id = |own: &str| format!("{own}-{at}");
    let command = "cargo test -p parser";
    let run = |own: &str, command: &str, code, output: &str, millis| {
        [
            Event::Started {
                id: id(own),
                tool: Tool::Run {
                    command: command.into(),
                },
            },
            Event::Output {
                id: id(own),
                text: output.into(),
            },
            Event::Finished {
                id: id(own),
                finish: Finish::Ran {
                    code,
                    output: output.into(),
                    millis,
                },
            },
        ]
    };
    let failed = "running 3 tests\ntest skips_blank ... \u{1b}[32mok\u{1b}[0m\ntest parses_words ... \
                  \u{1b}[31mFAILED\u{1b}[0m\n\nassertion `left == right` failed\n  left: 0\n right: 2\n";
    let change = Change {
        path: "/home/you/parser/src/parse.rs".into(),
        moved_to: None,
        edit: Edit::Changed(DIFF.into()),
    };
    let added = Change {
        path: "/home/you/parser/tests/empty.rs".into(),
        moved_to: None,
        edit: Edit::Added("#[test]\nfn an_empty_text_has_no_tokens() {\n    assert!(parse(\"\").is_empty());\n}\n".into()),
    };
    let mut events = vec![
        Event::TurnStarted,
        Event::Heard(match at {
            0 => "Fix the failing test in the parser, and add one for an empty input.".into(),
            _ => format!("Go on with the next one ({at})."),
        }),
        Event::Thinking("**Reading the parser**\n\nThe loop may end before it begins.".into()),
        Event::Started {
            id: id("read"),
            tool: Tool::Read {
                path: "src/parse.rs".into(),
                offset: None,
                limit: None,
            },
        },
        Event::Finished {
            id: id("read"),
            finish: Finish::Read("212 lines".into()),
        },
    ];
    events.extend(run("before", command, 101, failed, 2_800));
    events.extend([
        Event::Started {
            id: id("patch"),
            tool: Tool::Patch {
                changes: vec![change, added],
            },
        },
        Event::Finished {
            id: id("patch"),
            finish: Finish::Patched,
        },
    ]);
    events.extend(run(
        "after",
        command,
        0,
        "running 4 tests\ntest result: ok. 4 passed\n",
        1_900,
    ));
    let done = at as u64 + 1;
    events.extend([
        Event::Answer(ANSWER.into()),
        Event::Usage(Usage {
            input: 18_000 * done,
            cached: 15_000 * done,
            output: 900 * done,
            thinking: 200 * done,
            context: (24_000 + 3_000 * done).min(180_000),
        }),
        Event::TurnEnded {
            end: End::Done,
            unread: vec![],
        },
    ]);
    events
}
