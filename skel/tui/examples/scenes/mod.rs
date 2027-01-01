//! What the demo plays and the gallery takes stills of: scenes of a turn, told as the engine tells
//! them. No model is asked, no command is run and no file is changed.

use std::path::PathBuf;

use skel_events::Kept;
use skel_events::window::Compared;
use skel_tui::Ask;
use skel_tui::Cause;
use skel_tui::Change;
use skel_tui::Compacted;
use skel_tui::Edit;
use skel_tui::End;
use skel_tui::Event;
use skel_tui::Finish;
use skel_tui::Piece;
use skel_tui::Retry;
use skel_tui::Subject;
use skel_tui::Tool;
use skel_tui::Usage;

const ANSWER: &str = "\
## What the demo shows

A paragraph long enough to wrap in most windows, with **bold**, *italic*, `inline code` and a \
[link](https://example.com). Wide characters keep their columns: 日本語, tiếng Việt, 🦀.

1. A numbered item
2. Another, with a list in it
   - one
   - two

> A quote, for its rule and colour.

| Crate | Lines | What it does |
| --- | ---: | --- |
| `skel-tui` | 9,000 | Draws the interface |
| `skel` | 12,000 | Runs the session |

```rust
/// Adds two numbers.
fn add(a: u32, b: u32) -> u32 {
    a + b // no overflow check
}
```

That is all of it.
";

const DRAWN: &str = "\
The parser runs in three stages, and a source that is not valid never reaches the last one.

```mermaid
flowchart LR
  A[Source] --> B[Lexer]
  B --> C{Valid?}
  C -->|yes| D[Parser]
  C -.->|no| E[Report]
```

Sorting costs $O(n \\log n)$, so for $n \\le 10^6$ it is never the slow part. The variance is

$$\\sigma^2 = \\frac{1}{n}\\sum_{i=1}^{n}(x_i - \\mu)^2$$

A request goes like this:

```mermaid
sequenceDiagram
  participant U as User
  participant S as Server
  U->>S: GET /items
  S-->>U: 200 OK
```
";

const SUMMARY: &str = "\
**Task.** Fix the parser, which drops the last line of a file without a newline.

- `read_all` in `src/parse.rs` stops at the last newline. Fixed, with a test.
- Still open: the changelog.
";

const DIFF: &str = "\
@@ -8,5 +8,6 @@
 fn main() {
-    let name = \"world\";
-    println!(\"hello {name}\");
+    let name = std::env::args().nth(1);
+    let name = name.as_deref().unwrap_or(\"world\");
+    println!(\"hello, {name}\");
 }
 
@@ -31,3 +32,3 @@
 fn server() -> Server {
-    Server::connect(\"localhost\", 8080).retries(3) // plain
+    Server::connect(\"localhost\", 8443).retries(3) // plain
 }
";

/// Why a scene did not play to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// The person stopped the turn.
    Stopped,
    /// The request failed.
    Failed,
    /// The person left, or the terminal is gone.
    Left,
}

/// Where a scene is played.
pub trait Stage {
    fn show(&mut self, event: Event);
    /// Lets `millis` pass, and takes what the person does meanwhile.
    fn wait(&mut self, millis: u64) -> Result<(), Over>;
    /// What the person said to the approval that waits, once.
    fn allowed(&mut self) -> Option<bool>;
    /// The screen is worth a look now.
    fn moment(&mut self, _what: &'static str) {}
}

/// What `/diff` is told.
pub fn compared() -> Event {
    let change = |path: &str, edit| Change {
        path: path.into(),
        moved_to: None,
        edit,
    };
    Event::Compared(Box::new(Compared {
        changes: vec![
            change("src/main.rs", Edit::Changed(DIFF.into())),
            change(
                "src/new.rs",
                Edit::Added("pub const NEW: bool = true;\n".into()),
            ),
        ],
        untold: vec!["docs/logo.png".into()],
        ..Compared::default()
    }))
}

/// What `/sessions` is told.
pub fn sessions() -> Event {
    let kept = |ago, asked: &str, blocked: Option<&str>| Kept {
        id: asked.into(),
        asked: asked.into(),
        profile: "deepseek".into(),
        ago,
        runs: false,
        codex: false,
        blocked: blocked.map(Into::into),
    };
    Event::Sessions(vec![
        kept(
            1_500,
            "Fix the parser, which drops the last line of a file",
            None,
        ),
        kept(
            9_000,
            "Write the release notes",
            Some("open elsewhere; close it there first"),
        ),
        kept(200_000, "Why is the first request so slow?", None),
    ])
}

/// The efforts of a model in the catalog.
pub fn efforts() -> Vec<(String, String)> {
    [
        ("none", "No reasoning"),
        ("low", "Fast answers with light reasoning"),
        ("high", "More depth for complex problems"),
        ("max", "All the depth there is"),
    ]
    .map(|(effort, about)| (effort.to_string(), about.to_string()))
    .to_vec()
}

pub type Scene<S> = fn(&mut Play<S>) -> Result<(), Over>;

/// `error` is last, because it ends its turn.
pub fn scenes<S: Stage>() -> [(&'static str, Scene<S>); 7] {
    [
        ("answer", answer),
        ("drawings", drawings),
        ("tools", tools),
        ("approval", approval),
        ("background", background),
        ("compact", compact),
        ("error", error),
    ]
}

pub struct Play<S> {
    pub stage: S,
    usage: Usage,
    /// The last number given to a call or an approval.
    last: u64,
    /// How long the scenes have waited, in milliseconds.
    waited: u64,
    /// The thought of the response that is coming.
    thought: Option<String>,
}

impl<S: Stage> Play<S> {
    pub fn new(stage: S) -> Self {
        Self {
            stage,
            usage: Usage::default(),
            last: 0,
            waited: 0,
            thought: None,
        }
    }

    /// Plays the scene that `prompt` names, or else all of them.
    pub fn turn(&mut self, prompt: &str) -> Result<(), Over> {
        self.show(Event::TurnStarted);
        self.show(Event::Heard(prompt.to_string()));
        let named = scenes()
            .into_iter()
            .find(|(name, _)| *name == prompt.trim());
        let played = match named {
            Some((_, scene)) => scene(self),
            None => scenes().iter().try_for_each(|(_, scene)| scene(self)),
        };
        self.end(played)
    }

    /// A turn that only compacts.
    pub fn compact(&mut self) -> Result<(), Over> {
        self.show(Event::TurnStarted);
        let played = compact(self);
        self.end(played)
    }

    fn end(&mut self, played: Result<(), Over>) -> Result<(), Over> {
        let end = match played {
            Ok(()) => End::Done,
            Err(Over::Stopped) => End::Stopped,
            Err(Over::Failed) => End::Failed,
            Err(Over::Left) => return Err(Over::Left),
        };
        let unread = vec![];
        self.show(Event::TurnEnded { end, unread });
        Ok(())
    }

    fn show(&mut self, event: Event) {
        self.stage.show(event);
    }

    fn wait(&mut self, millis: u64) -> Result<(), Over> {
        self.waited += millis;
        self.stage.wait(millis)
    }

    /// Shows `text` in pieces of a word each, as a response comes.
    fn stream(&mut self, text: &str, piece: fn(String) -> Piece) -> Result<(), Over> {
        let words = text.split_inclusive(' ');
        let long = words.clone().count() > 60;
        for (at, word) in words.enumerate() {
            self.show(Event::Preview(piece(word.to_string())));
            self.wait(25)?;
            if long && at == 60 {
                self.stage.moment("writing");
            }
        }
        Ok(())
    }

    fn think(&mut self, text: &str) -> Result<(), Over> {
        self.show(Event::Preview(Piece::Sent));
        self.wait(300)?;
        self.stream(text, Piece::Thinking)?;
        self.stage.moment("thinking");
        self.wait(1_000)?;
        self.thought = Some(text.to_string());
        Ok(())
    }

    fn say(&mut self, text: &str) -> Result<(), Over> {
        if self.thought.is_none() {
            self.show(Event::Preview(Piece::Sent));
        }
        self.stream(text, Piece::Text)?;
        // The response is whole, and the engine tells what was said in it.
        self.show(Event::Preview(Piece::Over));
        if let Some(thought) = self.thought.take() {
            self.show(Event::Thinking(thought));
        }
        self.show(Event::Text(text.to_string()));
        self.show(Event::Answer(text.to_string()));
        self.usage.input += 12_000;
        self.usage.cached += 9_000;
        self.usage.output += 400;
        self.usage.context += 12_000;
        self.show(Event::Usage(self.usage));
        Ok(())
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn call(&mut self, tool: Tool) -> String {
        let id = format!("call_{}", self.number());
        let started = id.clone();
        self.show(Event::Started { id: started, tool });
        id
    }

    /// Runs `command` as far as the screen can tell: a line of `output` at a time.
    fn run(&mut self, command: &str, code: i32, output: &str) -> Result<(), Over> {
        let id = self.call(ran(command));
        let since = self.waited;
        self.wait(400)?;
        for line in output.split_inclusive('\n') {
            let (id, text) = (id.clone(), line.to_string());
            self.show(Event::Output { id, text });
            self.wait(80)?;
        }
        if output.lines().count() > 20 {
            self.stage.moment("a command runs");
        }
        let finish = Finish::Ran {
            code,
            output: output.to_string(),
            millis: self.waited - since,
        };
        self.show(Event::Finished { id, finish });
        Ok(())
    }

    /// Asks the person and waits for a yes or a no.
    fn ask(&mut self, title: &'static str, subject: Subject, reason: &str) -> Result<bool, Over> {
        let lasting = match &subject {
            Subject::Command(_) => Some("this command in this folder".to_string()),
            _ => None,
        };
        let ask = Ask {
            id: self.number(),
            title: title.to_string(),
            subject,
            facts: vec![("why".into(), reason.to_string())],
            lasting,
        };
        self.show(Event::Ask(ask));
        // Until the keyboard has rested the card takes no answer, and says so.
        self.wait(600)?;
        self.stage.moment(title);
        loop {
            if let Some(allowed) = self.stage.allowed() {
                return Ok(allowed);
            }
            self.wait(50)?;
        }
    }
}

fn ran(command: &str) -> Tool {
    let command = command.to_string();
    Tool::Run { command }
}

pub fn change(path: &str, edit: Edit) -> Change {
    Change {
        path: PathBuf::from(path),
        moved_to: None,
        edit,
    }
}

fn answer<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.think(
        "The person wants to see the interface. I will use every kind of Markdown it draws.",
    )?;
    play.say(ANSWER)
}

fn drawings<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.say(DRAWN)
}

fn tools<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.say("I'll read the code, change it and run the tests.")?;
    for path in ["src/main.rs", "src/lib.rs"] {
        let id = play.call(Tool::Read {
            path: path.into(),
            offset: None,
            limit: Some(40),
        });
        play.wait(500)?;
        let finish = Finish::Read("40 lines".into());
        play.show(Event::Finished { id, finish });
    }

    let changes = vec![
        change("src/main.rs", Edit::Changed(DIFF.into())),
        change(
            "src/new.rs",
            Edit::Added("pub const NEW: bool = true;\n".into()),
        ),
        change(
            "src/old.rs",
            Edit::Removed("pub const OLD: bool = true;\n".into()),
        ),
    ];
    let id = play.call(Tool::Patch { changes });
    play.wait(600)?;
    let finish = Finish::Patched;
    play.show(Event::Finished { id, finish });

    let passed: String = (1..=30)
        .map(|n| format!("test case_{n} ... ok\n"))
        .collect();
    play.run("cargo test", 0, &passed)?;
    play.run(
        "cargo clippy -- -D warnings",
        101,
        "error: unused variable: `name`\n --> src/main.rs:9:9\nerror: could not compile\n",
    )?;

    let id = play.call(Tool::Other {
        name: "lookup".into(),
        detail: "a tool with no drawing of its own".into(),
    });
    play.wait(500)?;
    let finish = Finish::Failed("no such tool".into());
    play.show(Event::Finished { id, finish });
    play.say("The tests pass, and one lint is left.")
}

fn approval<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.say("Two things need your approval. Nothing is run or changed, whatever you pick.")?;
    let command = "git push origin main";
    let subject = Subject::Command(command.into());
    if play.ask("Run this command?", subject, "it needs the network")? {
        play.run(
            command,
            0,
            "To example.com:demo.git\n   1a2b3c4..5d6e7f8  main -> main\n",
        )?;
    } else {
        let id = play.call(ran(command));
        let finish = Finish::Declined(None);
        play.show(Event::Finished { id, finish });
    }

    let changes = vec![change("/etc/demo.conf", Edit::Changed(DIFF.into()))];
    let subject = Subject::Changes(changes.clone());
    let allowed = play.ask("Change this file?", subject, "it is outside the project")?;
    let id = play.call(Tool::Patch { changes });
    let finish = if allowed {
        Finish::Patched
    } else {
        Finish::Declined(None)
    };
    play.show(Event::Finished { id, finish });
    play.say("Thank you.")
}

fn background<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    let id = play.call(ran("npm run dev"));
    play.wait(800)?;
    let served = "listening on http://localhost:3000\n";
    let (server, text) = (id.clone(), served.to_string());
    play.show(Event::Output { id: server, text });
    play.show(Event::Background { id: id.clone() });
    play.say("The server is up. It runs on while I write this, and then it ends.")?;
    play.wait(1_500)?;
    play.stage.moment("the server goes on in the background");
    let finish = Finish::Ran {
        code: 0,
        output: served.into(),
        millis: 4_000,
    };
    play.show(Event::Finished { id, finish });
    Ok(())
}

fn compact<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.show(Event::Compacting);
    play.wait(2_000)?;
    play.stage.moment("compacting");
    play.show(Event::Compacted {
        how: Compacted::Summary,
        summary: Some(SUMMARY.into()),
    });
    play.usage.context = 8_000;
    let usage = play.usage;
    play.show(Event::Usage(usage));
    Ok(())
}

fn error<S: Stage>(play: &mut Play<S>) -> Result<(), Over> {
    play.think("This request is about to fail.")?;
    play.show(Event::Retrying(Retry {
        cause: Cause::NoAnswer,
        why: "Connection failed".into(),
        wait_ms: Some(8_000),
        attempt: Some(1),
        limit: Some(4),
    }));
    play.wait(2_000)?;
    play.stage.moment("retrying");
    play.show(Event::Error {
        text: "Connection failed: error sending request for url (https://api.example.com/v1/responses)".into(),
        cause: Cause::NoAnswer,
    });
    Err(Over::Failed)
}
