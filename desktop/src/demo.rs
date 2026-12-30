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
use skel_events::commit::Loose;
use skel_events::commit::Uncommitted;
use skel_events::window::Apart;
use skel_events::window::Brought;
use skel_events::window::Compared;
use skel_events::window::GitState;
use skel_events::window::Home;
use skel_events::window::Listed;
use skel_events::window::Profile;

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

/// The saved sessions beside it. One of their projects is long, two have one name, and in some a session
/// has another profile than the rest or cannot be opened here.
pub fn home(now_ms: i64) -> Home {
    let now = u64::try_from(now_ms / 1000).unwrap_or_default();
    let (hosted, device) = (Some("hosted"), Some("device"));
    // What was asked first, the profile, the folder, and how many hours ago it was used.
    let saved = [
        ("Fix the failing test in the parser", hosted, "parser", 0),
        ("Why is the build so slow?", hosted, "website", 2),
        ("Keep the comments of a moved file", hosted, "parser", 3),
        ("Rename the config module", device, "parser", 24),
        ("Let a list end with a comma", hosted, "parser", 26),
        ("Say where a string began", hosted, "parser", 48),
        ("Draw the header anew", hosted, "website", 50),
        ("Answer in the server's words", hosted, "work/api", 72),
        ("Read numbers with underscores", hosted, "parser", 96),
        ("Find out what allocates most", hosted, "parser", 120),
        ("Write the page about prices", None, "website", 140),
        ("Try the other tokenizer", hosted, "parser", 144),
        ("Log in without a password", device, "old/api", 200),
        ("Move the tests beside the code", device, "old/api", 220),
        ("Take the old options away", hosted, "parser", 264),
    ];
    let sessions = saved.into_iter().enumerate();
    let sessions = sessions.map(|(at, (asked, profile, folder, ago))| Listed {
        id: match at {
            0 => session().thread_id,
            at => format!("demo-{at}"),
        },
        asked: asked.into(),
        profile: profile.map(Into::into),
        folder: format!("/home/you/{folder}").into(),
        used: now.saturating_sub(ago * 3600),
        // The first is open here, and the other one in another window.
        busy: matches!(at, 0 | 6),
        ..Listed::default()
    });
    let profile = |name: &str, model: &str| Profile {
        name: name.into(),
        model: Some(model.into()),
        provider: Some(name.into()),
        ..Profile::default()
    };
    Home {
        offers: vec![],
        profiles: vec![
            profile("device", "qwen"),
            profile("hosted", "deepseek-flash"),
        ],
        sessions: sessions.collect(),
        more: false,
        archived: true,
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

/// What differs since that session began: what its turns edited, what a command wrote, and what the
/// person did. With one turn it works in the person's own folder, and otherwise in a worktree.
pub fn compared(turns: usize) -> Compared {
    let change = |path: &str, edit| Change {
        path: format!("/home/you/parser/{path}").into(),
        moved_to: None,
        edit,
    };
    if turns == 0 {
        return Compared::default();
    }
    let words = (1..60).map(|at| format!("word {at}\n"));
    let changes = vec![
        change(
            "Cargo.toml",
            Edit::Changed("@@ -7,3 +7,4 @@ edition\n \n [dependencies]\n memchr = \"2\"\n+unicode-ident = \"1\"\n".into()),
        ),
        change("docs/old-grammar.md", Edit::Removed("# The grammar before 1.0\n\nWords, and nothing else.\n".into())),
        change("src/parse.rs", Edit::Changed(DIFF.into())),
        change("src/words/table.rs", Edit::Added("//! Written by `build.rs`.\n\npub static FIRST: [bool; 4] = [true, false, false, true];\n".into())),
        change("tests/empty.rs", Edit::Added("#[test]\nfn an_empty_text_has_no_tokens() {\n    assert!(parse(\"\").is_empty());\n}\n".into())),
        change("tests/long.txt", Edit::Added(words.collect())),
    ];
    let apart = Apart {
        into: "/home/you/code/parser".into(),
        branch: Some("main".into()),
        digest: "demo".into(),
        files: changes.len(),
        blocked: None,
    };
    let files = changes.iter().map(|own: &Change| Loose {
        path: own.path.clone(),
        digest: "demo".into(),
    });
    let uncommitted = Uncommitted {
        branch: Some("skel/fix-the-failing-test".into()),
        head: "demo".into(),
        files: files.collect(),
        author: Some("You <you@example.com>".into()),
        notes: vec!["Hooks do not run: pre-commit".into()],
        blocked: None,
        branches: vec!["main".into()],
    };
    Compared {
        uncommitted: Some(Box::new(uncommitted)),
        changes,
        untold: vec!["/home/you/parser/docs/railroad.png".into()],
        fault: None,
        git: Some(GitState {
            head: "skel/fix-the-failing-test".into(),
            ahead: 1,
            staged: 1,
            changed: 2,
            untracked: 4,
            ..GitState::default()
        }),
        apart: (turns > 1).then_some(apart),
    }
}

/// What becomes of its work once it is brought back.
pub fn brought(apart: &Apart) -> Brought {
    Brought::Done {
        into: apart.into.clone(),
        files: apart.files,
    }
}
