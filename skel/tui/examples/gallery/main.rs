//! Every state of the interface side by side, as stills on one page: the demo's scenes and what a
//! person does at the composer, in several themes and window sizes. `scripts/tui_gallery.py`
//! builds it, and draws it again whenever a source file is saved.
//!
//! ```sh
//! cargo run --offline --locked --profile dev-small -p skel-tui --features headless \
//!     --example gallery -- gallery.html
//! ```

mod ansi;
mod page;
// Only the demo has a person who can stop a scene.
#[allow(dead_code)]
#[path = "../scenes/mod.rs"]
mod scenes;

use std::io;
use std::time::Duration;

use crossterm::event::KeyCode;
use crossterm::event::KeyModifiers;
use skel_tui::Alerts;
use skel_tui::Ask;
use skel_tui::Cause;
use skel_tui::Edit;
use skel_tui::End;
use skel_tui::Event;
use skel_tui::Permissions;
use skel_tui::Piece;
use skel_tui::Said;
use skel_tui::Session;
use skel_tui::Subject;
use skel_tui::Tool;
use skel_tui::Usage;
use skel_tui::still::Palette;
use skel_tui::still::Window;

use scenes::Over;
use scenes::Play;
use scenes::Stage;

/// A window's columns and rows, and what to call it.
pub struct Size {
    pub key: &'static str,
    pub name: &'static str,
    pub cells: (u16, u16),
}

/// The first one is the one shown until others are chosen.
pub const SIZES: [Size; 5] = [
    Size {
        key: "usual",
        name: "80 × 40",
        cells: (80, 40),
    },
    Size {
        key: "standard",
        name: "80 × 24",
        cells: (80, 24),
    },
    Size {
        key: "narrow",
        name: "40 × 40",
        cells: (40, 40),
    },
    Size {
        key: "wide",
        name: "120 × 40",
        cells: (120, 40),
    },
    Size {
        key: "low",
        name: "80 × 12",
        cells: (80, 12),
    },
];

/// A row of stills: one state, and what it is.
pub struct Shot {
    pub name: &'static str,
    pub about: &'static str,
    /// The header is worth a look here too.
    headed: bool,
    session: fn(&mut Session),
    play: fn(&mut Stills),
}

const fn shot(name: &'static str, about: &'static str, play: fn(&mut Stills)) -> Shot {
    Shot {
        name,
        about,
        headed: false,
        session: |_| {},
        play,
    }
}

pub const SHOTS: [Shot; 19] = [
    Shot {
        name: "start",
        about: "A new session, before the first prompt.",
        headed: true,
        session: |session| {
            session.notes = vec![
                "/work/skel/.codex is ignored because this project is not trusted. To use its \
                 config.toml, add this to ~/.skel/config.toml:\n[projects.\"/work/skel\"]\n\
                 trust_level = \"trusted\""
                    .into(),
            ]
        },
        play: start,
    },
    Shot {
        name: "composer",
        about: "What the person types, and what it brings up.",
        headed: false,
        // Its header is printed already. A new session's is still live, and in every still.
        session: |session| session.resumed = true,
        play: composer,
    },
    shot("help", "What /help, /status and /diff print.", help),
    shot("answer", "A thought, then every kind of Markdown.", |s| {
        scene(s, "answer");
    }),
    shot(
        "drawings",
        "Formulas and diagrams, then the sources of the diagrams.",
        |s| {
            scene(s, "drawings");
            s.ctrl('o');
            s.take("ctrl+o was pressed");
        },
    ),
    shot(
        "coming",
        "A response before it is whole, and one that never is.",
        coming,
    ),
    shot(
        "tools",
        "Reads, a change, commands and a failed call.",
        |s| {
            scene(s, "tools");
            s.ctrl('o');
            s.take("unfolded with ctrl+o");
        },
    ),
    shot("approval", "A command and a change that need a yes.", |s| {
        scene(s, "approval");
    }),
    Shot {
        name: "asks",
        about: "Requests where a wrong word would do harm, in a session with full access.",
        headed: true,
        session: |session| {
            session.sandbox = "danger-full-access".into();
            session.network = true;
        },
        play: asks,
    },
    shot(
        "refusal",
        "A no with a reason, and a request too long for its card.",
        refusal,
    ),
    shot("background", "A server that outlives its call.", |s| {
        scene(s, "background");
    }),
    shot("lists", "What /ps and /effort open.", lists),
    shot(
        "read-only",
        "Read-only is turned on while two servers run that may do more.",
        read_only,
    ),
    shot(
        "queue",
        "Messages told to the running turn, and kept for after it.",
        queue,
    ),
    shot("stopped", "The person stops a turn, then leaves.", stopped),
    shot("compact", "Older context is replaced.", |s| {
        scene(s, "compact");
    }),
    shot("error", "A request that is sent again, then fails.", |s| {
        scene(s, "error");
    }),
    Shot {
        name: "status",
        about: "/status in a session with much to say, and other failures.",
        headed: false,
        session: |session| {
            session.network = true;
            session.sockets = true;
            session.writable = Some(vec!["/work/skel".into(), "/srv/site".into(), "/tmp".into()]);
            session.instructions = vec!["/work/skel/AGENTS.md".into()];
            session.unread =
                Some("/work/skel/.codex is ignored: you marked this project as untrusted".into());
            session.key = Some("DEEPSEEK_API_KEY".into());
            session.features = vec!["skel_tools".into(), "skel_checkpoint".into()];
            session.window = Some(272_000);
            session.assumed = true;
            session.rules = 1;
            session.images = Some(false);
            session.file = Some("/work/.skel/sessions/2026/12/25/rollout.jsonl".into());
        },
        play: status,
    },
    Shot {
        name: "resumed",
        about: "A session that goes on, reached over SSH.",
        headed: true,
        session: |session| {
            session.resumed = true;
            session.via = Some("workstation".into());
            session.detachable = true;
            session.usage = Usage {
                input: 480_000,
                cached: 410_000,
                output: 9_300,
                thinking: 6_100,
                context: 88_000,
            };
            session.earlier = vec![
                Said::Person("Why does the parser drop the last line?".into()),
                Said::Model(
                    "It stops at the last newline, so a file **without** one loses its end. \
                     `read_all` in `src/parse.rs` is where to fix it."
                        .into(),
                ),
            ];
        },
        play: |s| s.take("resumed, near the context limit"),
    },
];

/// One state in one window, being played.
pub struct Stills {
    window: Window,
    pub taken: Vec<(&'static str, String)>,
}

impl Stills {
    fn take(&mut self, what: &'static str) {
        self.taken.push((what, self.window.draw()));
    }

    fn pass(&mut self, millis: u64) {
        self.window.wait(Duration::from_millis(millis));
    }

    fn key(&mut self, code: KeyCode) {
        self.window.press(code, KeyModifiers::NONE);
    }

    fn ctrl(&mut self, c: char) {
        self.window.press(KeyCode::Char(c), KeyModifiers::CONTROL);
    }

    /// Marks the first choice of a card, also of one that opens with its second marked. With a draft
    /// waiting an arrow comes before an answer.
    fn mark_first(&mut self) {
        self.key(KeyCode::Up);
        self.key(KeyCode::Up);
    }

    /// Empties the composer.
    fn clear(&mut self) {
        self.ctrl('u');
    }

    /// Sends `prompt`, and the turn starts.
    fn begin(&mut self, prompt: &str) {
        self.window.enter(prompt);
        self.key(KeyCode::Enter);
        self.window.event(Event::TurnStarted);
        self.window.event(Event::Heard(prompt.into()));
    }

    fn run(&mut self, command: &str) {
        self.window.event(Event::Started {
            id: "call".into(),
            tool: Tool::Run {
                command: command.into(),
            },
        });
        self.pass(3_000);
    }

    fn ask(&mut self, id: u64, command: &str) {
        self.window.event(Event::Ask(Ask {
            id,
            title: "Run this command?".into(),
            subject: Subject::Command(command.into()),
            facts: vec![
                ("why".into(), "it writes outside the project".into()),
                ("in".into(), "/work/skel".into()),
            ],
            lasting: None,
        }));
        // Until then the card takes no key.
        self.pass(1_000);
    }
}

impl Stage for &mut Stills {
    fn show(&mut self, event: Event) {
        self.window.event(event);
    }

    fn wait(&mut self, millis: u64) -> Result<(), Over> {
        self.pass(millis);
        Ok(())
    }

    fn allowed(&mut self) -> Option<bool> {
        self.pass(1_000);
        self.key(KeyCode::Char('1'));
        Some(true)
    }

    fn moment(&mut self, what: &'static str) {
        self.take(what);
    }
}

/// Plays a scene of the demo, and takes its end too.
fn scene(stills: &mut Stills, name: &'static str) {
    stills.window.enter(name);
    stills.key(KeyCode::Enter);
    let mut play = Play::new(&mut *stills);
    // Nobody leaves here.
    let _ = play.turn(name);
    stills.take("the turn is over");
}

fn start(s: &mut Stills) {
    s.take("ready");
}

fn composer(s: &mut Stills) {
    s.window.enter("?");
    s.take("? for the keys");
    s.clear();
    s.window.enter("/");
    s.key(KeyCode::Down);
    s.take("/ for the commands");
    s.key(KeyCode::Esc);
    s.window.enter("Look at @main");
    s.take("@ for a file");
    s.key(KeyCode::Esc);
    s.clear();
    s.window.enter("/think");
    s.take("another tool's name for a command");
    s.key(KeyCode::Esc);
    s.window.enter("/sessions");
    s.key(KeyCode::Enter);
    s.window.event(scenes::sessions());
    s.take("/sessions");
    s.key(KeyCode::Esc);
    s.window.enter("/nothing");
    s.key(KeyCode::Enter);
    s.take("a command there is none of");
    s.clear();
    let lines = [
        "Make the footer shorter in a narrow window.",
        "",
        "Keep the branch and the context meter, and drop what the header says already. Then run the tests.",
    ];
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            s.ctrl('j');
        }
        s.window.enter(line);
    }
    s.pass(5_000);
    s.take("a prompt of several lines");
}

fn help(s: &mut Stills) {
    for (command, what) in [("/help", "/help"), ("/status", "/status")] {
        s.window.enter(command);
        s.key(KeyCode::Enter);
        s.take(what);
    }
    s.window.enter("/diff");
    s.key(KeyCode::Enter);
    s.window.event(scenes::compared());
    s.take("/diff");
}

fn asks(s: &mut Stills) {
    let ask = |id, title: &str, subject, facts: &[(&str, &str)], lasting: Option<&str>| {
        let facts = facts.iter();
        Event::Ask(Ask {
            id,
            title: title.into(),
            subject,
            facts: facts.map(|(a, b)| ((*a).into(), (*b).into())).collect(),
            lasting: lasting.map(Into::into),
        })
    };
    s.begin("Fetch the release notes.");
    s.window.event(ask(
        1,
        "Allow this network access?",
        Subject::Command("https://example.com:443".into()),
        &[
            ("wanted by", "npm install"),
            ("why", "a command wants to connect"),
        ],
        Some("https://example.com:443"),
    ));
    s.pass(1_000);
    s.take("a host");
    s.window.enter("wait, what is this for? ");
    s.take("words typed at a card");
    s.pass(1_000);
    s.mark_first();
    s.key(KeyCode::Char('4'));
    s.window.event(ask(
        2,
        "Allow this for this turn?",
        Subject::Facts,
        &[
            ("allows", "network on\nmay edit /srv/site"),
            ("why", "the site is outside this folder"),
        ],
        None,
    ));
    s.pass(1_000);
    s.take("permissions for a turn");
    s.mark_first();
    s.key(KeyCode::Enter);
    s.take("what was allowed");
    let change = scenes::change(
        "notes.md",
        Edit::Changed("@@ -1 +1 @@\n-Draft\n+Final\n".into()),
    );
    let subject = Subject::Changes(vec![change]);
    s.window
        .event(ask(3, "Change this file?", subject, &[], Some("this file")));
    s.pass(1_000);
    s.take("a change, with a yes that lasts");
    s.mark_first();
    s.key(KeyCode::Enter);
    s.window.event(ask(
        4,
        "Run this command?",
        Subject::Command("sudo launchctl kickstart -k system/skel".into()),
        &[
            ("runs", "outside the sandbox"),
            ("in", "/srv/site"),
            ("why", "the service has to start again"),
        ],
        Some("this command in /srv/site, outside the sandbox,"),
    ));
    s.pass(1_000);
    s.take("a command that leaves the sandbox, in another folder");
}

fn status(s: &mut Stills) {
    s.begin("Write the deploy command down.");
    let command = "rsync -avz --delete --exclude .git build/ deploy@example.com:/srv/www/releases/2026-12-25/ && ssh deploy@example.com ln -sfn";
    s.window
        .event(Event::Answer(format!("```sh\n{command}\n```\n")));
    for cause in [Cause::Key, Cause::Full] {
        let text = "Unauthorized: invalid key".into();
        s.window.event(Event::Error { text, cause });
    }
    let (end, unread) = (End::Failed, vec![]);
    s.window.event(Event::TurnEnded { end, unread });
    s.take("code wider than the window, and two failures");
    s.window.enter("/status");
    s.key(KeyCode::Enter);
    s.take("/status");
}

fn refusal(s: &mut Stills) {
    s.begin("Publish it.");
    s.ask(1, "cp build/site.tar.gz /srv/www/");
    s.key(KeyCode::Char('3'));
    s.window.enter("Copy it to staging first");
    s.take("a no, with its reason");
    s.key(KeyCode::Enter);
    let long: String = (1..=45)
        .map(|n| format!("install -m 644 build/page_{n}.html /srv/www/page_{n}.html\n"))
        .collect();
    s.ask(2, long.trim_end());
    s.take("a request too long for its card");
}

/// Two servers that go on after the turn, each by the name of its call.
fn servers(s: &mut Stills) {
    s.begin("Start both servers.");
    for (id, command, printed) in [
        (
            "web",
            "npm run dev -- --host 0.0.0.0 --port 3000",
            "  ready in 412 ms\n  listening on http://localhost:3000\n",
        ),
        ("api", "cargo run -p api", "warning: unused import\n"),
    ] {
        let id = id.to_string();
        let tool = Tool::Run {
            command: command.into(),
        };
        s.window.event(Event::Started {
            id: id.clone(),
            tool,
        });
        let text = printed.into();
        s.window.event(Event::Output {
            id: id.clone(),
            text,
        });
        s.window.event(Event::Background { id });
        s.pass(64_000);
    }
    let (end, unread) = (End::Done, vec![]);
    s.window.event(Event::TurnEnded { end, unread });
}

fn read_only(s: &mut Stills) {
    servers(s);
    s.key(KeyCode::BackTab);
    let wider = [
        ("web", "npm run dev -- --host 0.0.0.0 --port 3000"),
        ("api", "cargo run -p api"),
    ];
    s.window.event(Event::Permissions(Permissions {
        read_only: true,
        sandbox: "read-only".into(),
        approvals: "never".into(),
        wider: wider.map(|(id, own)| (id.into(), own.into())).into(),
        ..Permissions::default()
    }));
    s.pass(1_000);
    s.take("what becomes of them");
    s.key(KeyCode::Enter);
    s.take("left running");
}

fn lists(s: &mut Stills) {
    servers(s);
    s.take("two servers go on");
    s.window.enter("/ps");
    s.key(KeyCode::Enter);
    s.take("/ps");
    s.ctrl('x');
    s.key(KeyCode::Down);
    s.take("one is stopping");
    s.key(KeyCode::Up);
    s.key(KeyCode::Enter);
    s.take("its output");
    s.window.enter("/effort");
    s.key(KeyCode::Enter);
    s.take("/effort");
    s.key(KeyCode::Down);
    s.key(KeyCode::Enter);
    s.window.event(Event::Effort("max".into()));
    s.take("another effort");
}

fn queue(s: &mut Stills) {
    s.begin("Fix the failing test.");
    s.run("cargo test --workspace");
    s.window.enter("Leave the snapshots alone");
    s.key(KeyCode::Enter);
    s.window.enter("Then update the changelog");
    s.key(KeyCode::Tab);
    s.take("one told, one kept");
    s.window.enter("And one more th");
    s.take("typing another");
}

const THOUGHT: &str = "\
Where does `read_all` stop? It looks for the next newline and leaves the loop when there is none.

So whatever follows the last newline is never kept. A file that ends in one has nothing there, which \
is why the other tests pass.

The fix belongs after the loop: keep what is left, unless that is empty. I should not add an empty \
line for a file that does end in a newline.

Then run the tests again.
";

fn coming(s: &mut Stills) {
    let come = |s: &mut Stills, piece| s.window.event(Event::Preview(piece));
    s.begin("Why does the parser drop the last line?");
    come(s, Piece::Sent);
    s.pass(21_000);
    s.take("nothing came yet");
    come(s, Piece::Thinking(THOUGHT.into()));
    s.pass(14_000);
    s.take("a long thought");
    let found = "It stops at the last newline, so a file **without** one loses its end.";
    come(s, Piece::Text(found.into()));
    come(s, Piece::Call("apply_patch".into()));
    s.pass(5_000);
    s.take("a change is written");
    s.window.enter("Do not change it yet");
    s.key(KeyCode::Enter);
    s.take("a message waits for the answer");
    // Core has the response whole, so the message is told, and the next response begins.
    s.window.event(Event::Answer(found.into()));
    s.window.event(Event::Heard("Do not change it yet".into()));
    come(s, Piece::Sent);
    come(s, Piece::Text("Then this is what I would".into()));
    s.pass(1_000);
    s.take("the message was read, and the next answer comes");
    s.key(KeyCode::Esc);
    let (end, unread) = (End::Stopped, vec![]);
    s.window.event(Event::TurnEnded { end, unread });
    s.take("cut off by esc");
    s.begin("Go on, then.");
    s.window.event(Event::Thinking(THOUGHT.into()));
    s.window
        .event(Event::Answer("It keeps the last line now.".into()));
    let (end, unread) = (End::Done, vec![]);
    s.window.event(Event::TurnEnded { end, unread });
    s.take("a thought folded");
    s.ctrl('o');
    s.take("a thought opened with ctrl+o");
}

fn stopped(s: &mut Stills) {
    s.begin("Start over.");
    s.run("cargo build --release");
    s.key(KeyCode::Esc);
    s.take("stopping");
    let (end, unread) = (End::Stopped, vec![]);
    s.window.event(Event::TurnEnded { end, unread });
    s.take("stopped");
    s.ctrl('c');
    s.take("ctrl+c once");
}

/// Every still of `shot`, in a window of `size` cells.
pub fn stills(shot: &Shot, size: (u16, u16), palette: Palette) -> Vec<(&'static str, String)> {
    let mut session = Session {
        version: "0.0.0".into(),
        profile: "deepseek".into(),
        model: "deepseek-flash".into(),
        effort: Some("high".into()),
        efforts: scenes::efforts(),
        route: "api.example.com".into(),
        sandbox: "workspace-write".into(),
        approvals: "on-request".into(),
        cwd: "/work/skel".into(),
        thread_id: "0199c1d2-7a6b-7c3e-9f10-2b6a5d4e8f01".into(),
        limit: Some(100_000),
        cue: Some(85),
        motion: true,
        renews: true,
        compares: true,
        alerts: Alerts::default(),
        ..Session::default()
    };
    (shot.session)(&mut session);
    let mut window = Window::new(session, size, palette, shot.headed);
    window.files(&[
        "src/main.rs",
        "src/domain.rs",
        "docs/maintenance.md",
        "Cargo.toml",
    ]);
    window.git("# branch.head main\n# branch.ab +2 -1\n1 .M N... 1 1 1 a a a\n? f\n");
    let mut stills = Stills {
        window,
        taken: vec![],
    };
    // The logo has been drawn by then.
    stills.pass(2_000);
    (shot.play)(&mut stills);
    stills.taken
}

fn main() -> io::Result<()> {
    let Some(path) = std::env::args_os().nth(1) else {
        return Err(io::Error::other("name the file to write the page to"));
    };
    std::fs::write(path, page::whole().map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_still_fits_its_window() {
        for shot in &SHOTS {
            for size in &SIZES {
                for theme in &page::THEMES {
                    let taken = stills(shot, size.cells, theme.palette);
                    assert!(!taken.is_empty(), "{}", shot.name);
                    for (what, text) in taken {
                        let at = format!("{}, {what}, {}, {}", shot.name, size.name, theme.name);
                        let frame = ansi::read(&text, size.cells.0.into())
                            .unwrap_or_else(|err| panic!("{at}: {err}"));
                        let widest = frame.rows.iter().map(|row| row.width).max();
                        assert!(widest <= Some(size.cells.0.into()), "{at}: {widest:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_page_holds_every_scene_of_the_demo() {
        for (name, _) in scenes::scenes::<&mut Stills>() {
            assert!(SHOTS.iter().any(|shot| shot.name == name), "{name}");
        }
    }

    #[test]
    fn the_same_sources_give_the_same_page() {
        assert!(page::whole().unwrap() == page::whole().unwrap());
    }
}
