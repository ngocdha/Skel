//! The interface with a script in place of the engine, to see a change to how it looks or moves
//! without building Skel. No model is asked, no command is run and no file is changed.
//!
//! ```sh
//! cargo run --offline --locked --profile dev-small -p skel-tui --example demo -- tools
//! ```
//!
//! A prompt that names a scene plays it, and any other plays them all. Set `DEMO_STILL=1` to see
//! it as with `animations = false`, and `DEMO_THEME` to `dark`, `light` or `terminal` for the
//! other colours.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use std::time::Instant;

use skel_tui::Alerts;
use skel_tui::Ask;
use skel_tui::Change;
use skel_tui::Compacted;
use skel_tui::Edit;
use skel_tui::End;
use skel_tui::Event;
use skel_tui::Finish;
use skel_tui::Request;
use skel_tui::Session;
use skel_tui::Subject;
use skel_tui::Theme;
use skel_tui::Tool;
use skel_tui::Ui;
use skel_tui::Usage;

type Scene = fn(&mut Demo) -> Result<(), Over>;

/// `error` is last, because it ends its turn.
const SCENES: [(&str, Scene); 5] = [
    ("answer", answer),
    ("tools", tools),
    ("approval", approval),
    ("background", background),
    ("error", error),
];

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
enum Over {
    /// The person stopped the turn.
    Stopped,
    /// The request failed.
    Failed,
    /// The person left, or the terminal is gone.
    Left,
}

struct Demo {
    ui: Ui,
    asked: Receiver<Request>,
    /// Said by the person and not played yet.
    prompts: VecDeque<String>,
    usage: Usage,
    /// The answer to the approval that waits.
    allowed: Option<bool>,
    /// The last number given to a call or an approval.
    last: u64,
}

fn main() -> io::Result<()> {
    let prompt = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let names = SCENES.map(|(name, _)| name).join(", ");
    let session = Session {
        version: "demo".into(),
        profile: "demo".into(),
        model: "scripted-model".into(),
        effort: Some("high".into()),
        route: "nowhere · demo".into(),
        sandbox: "workspace-write".into(),
        approvals: "on-request".into(),
        cwd: std::env::current_dir()?,
        thread_id: "demo".into(),
        limit: Some(100_000),
        cue: Some(85),
        notes: vec![format!("this is a demo. Scenes: {names}")],
        motion: std::env::var_os("DEMO_STILL").is_none(),
        theme: match std::env::var("DEMO_THEME").as_deref() {
            Ok("dark") => Theme::Dark,
            Ok("light") => Theme::Light,
            Ok("terminal") => Theme::Terminal,
            _ => Theme::Auto,
        },
        prompt: (!prompt.is_empty()).then_some(prompt),
        alerts: Alerts {
            asked: true,
            ended: true,
            ..Alerts::default()
        },
        ..Session::default()
    };
    let (requests, asked) = mpsc::channel();
    let ui = skel_tui::start(session, move |request| {
        let _ = requests.send(request);
    })?;
    let mut demo = Demo {
        ui,
        asked,
        prompts: VecDeque::new(),
        usage: Usage::default(),
        allowed: None,
        last: 0,
    };
    while demo.next().is_ok() {}
    Ok(())
}

impl Demo {
    /// Waits for what the person asks for next, and plays it.
    fn next(&mut self) -> Result<(), Over> {
        if let Some(prompt) = self.prompts.pop_front() {
            return self.turn(&prompt);
        }
        match self.asked.recv() {
            Ok(Request::Say(text)) => self.turn(&text),
            Ok(Request::Compact) => self.compact(),
            // The turn these were for is over.
            Ok(
                Request::Interrupt
                | Request::Answer { .. }
                | Request::Alert(_)
                | Request::Resting(_),
            ) => Ok(()),
            Ok(Request::Quit | Request::Lost) | Err(_) => Err(Over::Left),
        }
    }

    fn show(&self, event: Event) {
        self.ui.send(event);
    }

    fn turn(&mut self, prompt: &str) -> Result<(), Over> {
        self.show(Event::TurnStarted);
        self.show(Event::Heard(prompt.to_string()));
        let named = SCENES.iter().find(|(name, _)| *name == prompt.trim());
        let played = match named {
            Some((_, scene)) => scene(self),
            None => SCENES.iter().try_for_each(|(_, scene)| scene(self)),
        };
        self.end(played)
    }

    fn compact(&mut self) -> Result<(), Over> {
        self.show(Event::TurnStarted);
        self.show(Event::Compacting);
        let waited = self.wait(2_000);
        if waited.is_ok() {
            self.show(Event::Compacted(Compacted::Summary));
            self.usage.context = 8_000;
            self.show(Event::Usage(self.usage));
        }
        self.end(waited)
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

    /// Lets `millis` pass, and takes what the person asks for meanwhile.
    fn wait(&mut self, millis: u64) -> Result<(), Over> {
        let until = Instant::now() + Duration::from_millis(millis);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.asked.recv_timeout(left) {
                Ok(request) => self.meanwhile(request)?,
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => return Err(Over::Left),
            }
        }
    }

    /// Takes a request that came while a turn runs.
    fn meanwhile(&mut self, request: Request) -> Result<(), Over> {
        match request {
            Request::Say(text) => self.show(Event::Heard(text)),
            Request::Interrupt => return Err(Over::Stopped),
            Request::Answer { allow, .. } => self.allowed = Some(allow),
            Request::Compact => self.show(Event::Note("the demo compacts between turns".into())),
            Request::Alert(_) | Request::Resting(_) => {}
            Request::Quit | Request::Lost => return Err(Over::Left),
        }
        Ok(())
    }

    /// Sends `text` in pieces of a word each. Skel sends a response only once it is complete.
    fn stream(&mut self, text: &str, event: fn(String) -> Event) -> Result<(), Over> {
        for word in text.split_inclusive(' ') {
            self.show(event(word.to_string()));
            self.wait(25)?;
        }
        Ok(())
    }

    fn think(&mut self, text: &str) -> Result<(), Over> {
        self.stream(text, Event::Thinking)
    }

    fn say(&mut self, text: &str) -> Result<(), Over> {
        self.stream(text, Event::Text)?;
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
        let since = Instant::now();
        self.wait(400)?;
        for line in output.split_inclusive('\n') {
            let (id, text) = (id.clone(), line.to_string());
            self.show(Event::Output { id, text });
            self.wait(80)?;
        }
        let finish = Finish::Ran {
            code,
            output: output.to_string(),
            millis: since.elapsed().as_millis() as u64,
        };
        self.show(Event::Finished { id, finish });
        Ok(())
    }

    /// Asks the person and waits for a yes or a no.
    fn ask(&mut self, title: &str, subject: Subject, reason: &str) -> Result<bool, Over> {
        self.allowed = None;
        let ask = Ask {
            id: self.number(),
            title: title.to_string(),
            subject,
            facts: vec![("reason".into(), reason.to_string())],
        };
        self.show(Event::Ask(ask));
        loop {
            if let Some(allowed) = self.allowed.take() {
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

fn change(path: &str, edit: Edit) -> Change {
    Change {
        path: PathBuf::from(path),
        moved_to: None,
        edit,
    }
}

fn answer(demo: &mut Demo) -> Result<(), Over> {
    demo.think(
        "The person wants to see the interface. I will use every kind of Markdown it draws.",
    )?;
    demo.say(ANSWER)
}

fn tools(demo: &mut Demo) -> Result<(), Over> {
    demo.say("I'll read the code, change it and run the tests.")?;
    for path in ["src/main.rs", "src/lib.rs"] {
        let id = demo.call(Tool::Read {
            path: path.into(),
            offset: None,
            limit: Some(40),
        });
        demo.wait(500)?;
        let finish = Finish::Read("fn main() {\n    println!(\"hello\");\n}\n".into());
        demo.show(Event::Finished { id, finish });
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
    let id = demo.call(Tool::Patch { changes });
    demo.wait(600)?;
    let finish = Finish::Patched;
    demo.show(Event::Finished { id, finish });

    let passed: String = (1..=30)
        .map(|n| format!("test case_{n} ... ok\n"))
        .collect();
    demo.run("cargo test", 0, &passed)?;
    demo.run(
        "cargo clippy -- -D warnings",
        101,
        "error: unused variable: `name`\n --> src/main.rs:9:9\nerror: could not compile\n",
    )?;

    let id = demo.call(Tool::Other {
        name: "lookup".into(),
        detail: "a tool with no drawing of its own".into(),
    });
    demo.wait(500)?;
    let finish = Finish::Failed("no such tool".into());
    demo.show(Event::Finished { id, finish });
    demo.say("The tests pass, and one lint is left.")
}

fn approval(demo: &mut Demo) -> Result<(), Over> {
    demo.say("Two things need your approval. Nothing is run or changed, whatever you pick.")?;
    let command = "git push origin main";
    let subject = Subject::Command(command.into());
    if demo.ask("Run this command?", subject, "it needs the network")? {
        demo.run(
            command,
            0,
            "To example.com:demo.git\n   1a2b3c4..5d6e7f8  main -> main\n",
        )?;
    } else {
        let id = demo.call(ran(command));
        let finish = Finish::Declined;
        demo.show(Event::Finished { id, finish });
    }

    let changes = vec![change("/etc/demo.conf", Edit::Changed(DIFF.into()))];
    let subject = Subject::Changes(changes.clone());
    let allowed = demo.ask("Make these changes?", subject, "it is outside the project")?;
    let id = demo.call(Tool::Patch { changes });
    let finish = if allowed {
        Finish::Patched
    } else {
        Finish::Declined
    };
    demo.show(Event::Finished { id, finish });
    demo.say("Thank you.")
}

fn background(demo: &mut Demo) -> Result<(), Over> {
    let id = demo.call(ran("npm run dev"));
    demo.wait(800)?;
    let served = "listening on http://localhost:3000\n";
    let (server, text) = (id.clone(), served.to_string());
    demo.show(Event::Output { id: server, text });
    demo.show(Event::Background { id: id.clone() });
    demo.say("The server is up. It runs on while I write this, and then it ends.")?;
    demo.wait(1_500)?;
    let finish = Finish::Ran {
        code: 0,
        output: served.into(),
        millis: 4_000,
    };
    demo.show(Event::Finished { id, finish });
    Ok(())
}

fn error(demo: &mut Demo) -> Result<(), Over> {
    demo.think("This request is about to fail.")?;
    demo.show(Event::Retrying(
        "connection reset, trying again (1/2)".into(),
    ));
    demo.wait(2_000)?;
    demo.show(Event::Error(
        "the model could not be reached: connection reset".into(),
    ));
    Err(Over::Failed)
}
