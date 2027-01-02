//! Unit tests for TUI session state transitions, turn lifecycle, steering, queuing, and approvals (`app.rs`).

use std::path::PathBuf;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use super::*;
use crate::Ask;
use crate::Cause;
use crate::Change;
use crate::Edit;
use crate::Retry;
use crate::Subject;
use crate::live;
use crate::text::Line;
use crate::wrap::line_width;

struct Person {
    app: App,
    now: Instant,
    printed: Vec<String>,
}

impl Person {
    fn new() -> Self {
        Self::sized(80, 40)
    }

    fn sized(width: u16, height: u16) -> Self {
        let session = Session {
            version: "0.1.0".into(),
            profile: "studio".into(),
            model: "model".into(),
            cwd: PathBuf::from("/w"),
            thread_id: "abc".into(),
            limit: Some(1_000),
            ..Session::default()
        };
        let now = Instant::now();
        Self {
            app: App::new(session, (width, height), false, now),
            now,
            printed: vec![],
        }
    }

    fn wait(&mut self, millis: u64) {
        self.now += Duration::from_millis(millis);
    }

    fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Option<Action> {
        self.app.key(KeyEvent::new(code, modifiers), self.now)
    }

    fn hit(&mut self, code: KeyCode) -> Option<Action> {
        self.press(code, KeyModifiers::NONE)
    }

    fn ctrl(&mut self, c: char) -> Option<Action> {
        self.press(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn enter(&mut self, text: &str) -> Option<Action> {
        for c in text.chars() {
            self.hit(KeyCode::Char(c));
        }
        self.hit(KeyCode::Enter)
    }

    fn tell(&mut self, event: Event) {
        self.app.event(event, self.now);
    }

    /// One frame: what is printed is kept, and the live rows are the answer.
    fn draw(&mut self) -> String {
        self.app.frame(self.now);
        let width = self.app.width;
        for block in self.app.take_finished() {
            let rows = (block.draw)(width);
            self.printed.extend(rows.iter().map(Line::plain));
            self.printed.push(String::new());
        }
        let (rows, cursor) = live::render(&self.app, self.now);
        for row in &rows {
            // The screen breaks what a window this narrow cannot hold.
            assert!(line_width(row) <= width.max(28), "{width}: {}", row.plain());
        }
        assert!(cursor.is_none_or(|cursor| cursor.row < rows.len()));
        let front = self.app.front_card();
        self.app.card_drawn(front, self.now);
        let rows: Vec<String> = rows.iter().map(Line::plain).collect();
        rows.join("\n")
    }

    fn transcript(&mut self) -> String {
        self.draw();
        self.printed.join("\n")
    }

    fn requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.app.outbox)
    }

    fn ask(&mut self, id: u64, command: &str) {
        self.tell(Event::Ask(Ask {
            id,
            title: "Run this command?".into(),
            subject: Subject::Command(command.into()),
            facts: vec![("in".into(), "/w".into())],
            lasting: None,
        }));
    }
}

fn say(text: &str) -> Request {
    Request::Say(text.into())
}

/// A request that is sent again, of which nothing more is known.
fn again(why: &str) -> Event {
    let why = why.into();
    Event::Retrying(Retry {
        why,
        ..Retry::default()
    })
}

fn run(id: &str, command: &str) -> Event {
    Event::Started {
        id: id.into(),
        tool: Tool::Run {
            command: command.into(),
        },
    }
}

fn ran(id: &str, code: i32, output: &str) -> Event {
    Event::Finished {
        id: id.into(),
        finish: Finish::Ran {
            code,
            output: output.into(),
            millis: 40,
        },
    }
}

fn ended(end: End) -> Event {
    Event::TurnEnded {
        end,
        unread: vec![],
    }
}

fn answer(id: u64, allow: bool, why: Option<&str>) -> Request {
    Request::Answer {
        id,
        allow,
        lasting: false,
        why: why.map(str::to_string),
    }
}

#[test]
fn a_turn_from_the_prompt_to_its_tally() {
    let mut person = Person::new();
    assert!(person.draw().contains("Down to the bone."));
    person.enter("fix the median");
    assert_eq!(person.requests(), [say("fix the median")]);
    person.tell(Event::TurnStarted);
    person.tell(Event::Thinking("**Look** at the test.".into()));
    person.draw();
    person.draw();
    person.wait(200);
    assert!(person.draw().contains("Look at the test."));
    person.tell(run("1", "cargo test"));
    person.tell(Event::Output {
        id: "1".into(),
        text: "running 1 test\n".into(),
    });
    person.wait(2_000);
    let live = person.draw();
    assert!(
        live.contains("Run cargo test") && live.contains("running 1 test"),
        "{live}"
    );
    assert!(
        live.contains("Working 2s") && live.contains("esc stop"),
        "{live}"
    );
    person.tell(ran("1", 101, "running 1 test\nFAILED\n"));
    let change = Change {
        path: "/w/src/lib.rs".into(),
        moved_to: None,
        edit: Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into()),
    };
    person.tell(Event::Started {
        id: "2".into(),
        tool: Tool::Patch {
            changes: vec![change],
        },
    });
    person.tell(Event::Finished {
        id: "2".into(),
        finish: Finish::Patched,
    });
    person.tell(Event::Text("Fixed.\n\nThe **sort".into()));
    person.wait(80);
    person.draw();
    person.tell(Event::Answer("Fixed.\n\nThe **sort** was missing.".into()));
    person.tell(ended(End::Done));
    let all = person.transcript();
    let order = [
        "Down to the bone.",
        "╱ fix the median",
        "  Thought · Look at the test.",
        "✗ Run cargo test · exit 101 · 40ms",
        "✓ Edit src/lib.rs +1 −1",
        "Fixed.",
        "The sort was missing.",
        "✓ 2.3s · 1 file edited · 2 actions, 1 failed",
    ];
    let mut from = 0;
    for part in order {
        let at = all[from..].find(part);
        assert!(at.is_some(), "{part} in {all}");
        from += at.unwrap() + part.len();
    }
    assert_eq!(all.matches("Fixed.").count(), 1, "{all}");
    assert!(!person.draw().contains("Working"));
}

#[test]
fn a_copy_of_what_the_turn_has_yet_to_read_says_so() {
    let has = "Skel already has this · enter send again";
    let mut person = Person::new();
    person.enter("one");
    person.enter("two");
    assert!(!person.draw().contains(has));
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "two");
    assert!(person.draw().contains(has));
    // The one before it was read, and changed words are new ones.
    person.hit(KeyCode::Up);
    assert!(!person.draw().contains(has));
    person.hit(KeyCode::Down);
    person.hit(KeyCode::Char('!'));
    assert!(!person.draw().contains(has));
    person.hit(KeyCode::Backspace);
    // Nothing is held back: the same words twice are two messages.
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("one"), say("two"), say("two")]);
    // Once it was read, a copy is one of an earlier message like any other.
    for text in ["one", "two", "two"] {
        person.tell(Event::Heard(text.into()));
    }
    person.hit(KeyCode::Up);
    assert!(!person.draw().contains(has));
}

#[test]
fn words_for_a_running_turn_wait_until_it_reads_them() {
    let mut person = Person::new();
    person.enter("one");
    person.enter("two");
    for c in "three".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Tab);
    assert_eq!(person.requests(), [say("one"), say("two")]);
    let live = person.draw();
    assert!(
        live.contains("╱ two · Skel reads this next") && live.contains("╱ three · queued until"),
        "{live}"
    );
    person.tell(Event::Heard("one".into()));
    person.tell(Event::Heard("two".into()));
    assert!(!person.draw().contains("reads this next"));
    assert_eq!(person.transcript().matches("╱ one").count(), 1);
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [say("three")]);
    assert!(person.app.turn.is_some());
}

#[test]
fn what_a_stopped_turn_did_not_read_comes_back() {
    let mut person = Person::new();
    person.enter("one");
    person.enter("two");
    person.app.later.push_back("three".into());
    for c in "typing".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.tell(run("1", "sleep 9"));
    person.requests();
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), [Request::Interrupt]);
    person.tell(Event::TurnEnded {
        end: End::Stopped,
        unread: vec!["two".into()],
    });
    assert_eq!(person.app.composer.text(), "two\nthree\ntyping");
    assert_eq!(person.requests(), []);
    assert!(person.app.calls.is_empty());
    let all = person.transcript();
    assert!(all.lines().any(|row| row.starts_with("□ ")), "{all}");
}

#[test]
fn words_sent_as_a_turn_ended_begin_the_next() {
    let mut person = Person::new();
    person.enter("one");
    person.enter("two");
    person.tell(ended(End::Done));
    assert!(person.app.composer.is_empty());
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("two".into()));
    assert!(person.app.told.is_empty() && person.app.turn.is_some());
    let all = person.transcript();
    // A turn that only answered has no tally: the next message follows the first.
    assert!(
        all.find("╱ one").unwrap() < all.find("╱ two").unwrap(),
        "{all}"
    );
    assert!(!all.contains('✓'), "{all}");
}

#[test]
fn a_refused_prompt_comes_back() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::Refused {
        text: "one".into(),
        why: "busy".into(),
    });
    assert!(person.app.turn.is_none());
    assert_eq!(person.app.composer.text(), "one");
    assert!(person.transcript().contains("✗ busy"));
}

#[test]
fn a_card_lets_typing_go_until_the_keyboard_rests() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(7, "rm -rf target");
    // Not on the screen yet: no key can be meant for it, however late.
    person.wait(5_000);
    person.hit(KeyCode::Char('1'));
    person.draw();
    for _ in 0..5 {
        person.wait(300);
        person.hit(KeyCode::Char('1'));
        person.hit(KeyCode::Enter);
    }
    assert_eq!(person.requests(), []);
    let live = person.draw();
    assert!(
        live.contains("rm -rf target") && !live.contains("in  /w"),
        "{live}"
    );
    person.wait(500);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [answer(7, true, None)]);
}

#[test]
fn a_no_can_say_why_and_ctrl_c_also_stops_the_turn() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(1, "a");
    person.ask(2, "b");
    person.ask(3, "c");
    assert!(person.draw().contains("2 more after this"));
    person.wait(500);
    person.hit(KeyCode::Char('3'));
    person.enter("use make");
    // The next card waits for the keyboard again.
    person.hit(KeyCode::Enter);
    person.draw();
    assert_eq!(person.requests(), [answer(1, false, Some("use make"))]);
    person.wait(1_000);
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), [answer(2, false, None)]);
    person.ctrl('c');
    assert_eq!(
        person.requests(),
        [answer(3, false, None), Request::Interrupt]
    );
}

#[test]
fn a_low_window_never_hides_what_is_asked() {
    for width in [30, 80] {
        for height in 4..14 {
            let mut person = Person::sized(width, height);
            person.enter("one");
            person.ask(1, "rm -rf precious");
            person.draw();
            let live = person.draw();
            // The screen shows the last rows, less one.
            let rows: Vec<&str> = live.lines().collect();
            let kept = rows.len().saturating_sub(usize::from(height) - 1);
            let on_screen = rows[kept..].join("\n").contains("rm -rf precious");
            let above = person
                .printed
                .iter()
                .any(|row| row.contains("rm -rf precious"));
            assert!(on_screen || above, "{width} by {height}: {live}");
        }
    }
}

#[test]
fn a_background_end_does_not_cut_the_answer() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(run("1", "serve"));
    person.tell(Event::Background { id: "1".into() });
    person.tell(Event::Text("Alpha one.\n\nBeta ".into()));
    for _ in 0..9 {
        person.draw();
    }
    person.tell(ran("1", 0, "bye"));
    person.draw();
    person.tell(Event::Text("two.".into()));
    person.tell(Event::Answer("Alpha one.\n\nBeta two.".into()));
    let all = person.transcript();
    assert_eq!(all.matches("Alpha one.").count(), 1, "{all}");
    assert!(all.contains("Beta two."), "{all}");
}

#[test]
fn a_request_taller_than_the_card_is_printed_whole_once() {
    let mut person = Person::sized(60, 20);
    let command: String = (1..=50).map(|n| format!("step {n}\n")).collect();
    person.enter("one");
    person.ask(1, &command);
    let live = person.draw();
    assert!(live.lines().count() < 20, "{live}");
    assert!(live.contains("more rows · full request above"), "{live}");
    let all = person.transcript();
    for n in 1..=50 {
        assert_eq!(all.matches(&format!("step {n}\n")).count(), 1, "{n}");
    }
}

#[test]
fn an_approval_withdrawn_or_a_turn_ended_closes_the_card() {
    let mut person = Person::new();
    person.enter("one");
    person.ask(1, "a");
    person.ask(2, "b");
    person.tell(Event::Withdrawn { id: 1 });
    assert_eq!(person.app.approvals[0].ask.id, 2);
    person.tell(ended(End::Stopped));
    assert!(person.app.approvals.is_empty());
}

#[test]
fn a_command_in_the_background_ends_later() {
    let mut person = Person::new();
    person.enter("serve");
    person.tell(run("1", "make serve"));
    person.tell(Event::Background { id: "1".into() });
    person.tell(ended(End::Done));
    assert!(person.draw().contains("1 running · /ps"));
    person.tell(ran("1", 0, "bye"));
    assert!(!person.draw().contains("running"));
    let all = person.transcript();
    assert_eq!(all.matches("Run make serve").count(), 2, "{all}");
}

#[test]
fn what_a_command_left_behind_is_in_the_background() {
    let mut person = Person::new();
    person.enter("serve");
    person.tell(run("1", "serve &"));
    person.tell(ran("1", 0, "up"));
    let tool = Tool::Run {
        command: "serve &".into(),
    };
    person.tell(Event::LeftBehind {
        id: "1".into(),
        tool,
    });
    person.tell(ended(End::Done));
    assert!(person.draw().contains("1 running · /ps"));
    // One key does not end the session, and with it the server.
    assert_eq!(person.ctrl('d'), None);
    assert!(
        person
            .draw()
            .contains("ctrl+d again to leave · stops serve &")
    );
    person.tell(Event::Finished {
        id: "1".into(),
        finish: Finish::Ended,
    });
    assert!(!person.draw().contains("running"));
    let all = person.transcript();
    assert!(all.contains("Run serve & · ended"), "{all}");
}

#[test]
fn leaving_takes_two_and_a_draft_first() {
    let mut person = Person::new();
    person.hit(KeyCode::Char('x'));
    assert_eq!(person.ctrl('c'), None);
    assert!(person.app.composer.is_empty());
    assert_eq!(person.ctrl('c'), None);
    assert!(person.draw().contains("ctrl+c again to leave"));
    person.wait(3_000);
    person.draw();
    assert_eq!(person.ctrl('c'), None);
    assert_eq!(person.ctrl('c'), Some(Action::Quit));
    assert_eq!(person.app.farewell(), None);
}

#[test]
fn commands_run_and_a_path_is_a_prompt() {
    let mut person = Person::new();
    assert_eq!(person.enter("/q"), Some(Action::Quit));
    assert_eq!(person.enter("/exit"), Some(Action::Quit));
    person.enter("/nope");
    assert_eq!(person.app.composer.text(), "/nope");
    person.app.composer.clear();
    assert_eq!(person.requests(), []);
    // Nothing is saved before the first message, so there is nothing to come back to.
    person.enter("/status");
    let all = person.transcript();
    assert!(
        !all.contains("skel resume") && all.contains("nothing yet"),
        "{all}"
    );
    assert_eq!(person.app.farewell(), None);
    person.enter("/etc/hosts says what?");
    assert_eq!(person.requests(), [say("/etc/hosts says what?")]);
    person.tell(Event::Answer("Localhost.".into()));
    assert_eq!(
        person.enter("/copy"),
        Some(Action::Copy("Localhost.".into()))
    );
}

#[test]
fn copy_with_a_name_writes_the_last_answer_to_that_file() {
    let mut person = Person::new();
    // Nothing to write yet, and what was typed stays to be sent again.
    assert_eq!(person.enter("/copy out.md"), None);
    assert!(person.draw().contains("no answer to write yet"));
    assert_eq!(person.app.composer.text(), "/copy out.md");
    person.app.composer.clear();
    person.enter("one");
    let answer = "# So\n\n- `a`\n";
    person.tell(Event::Answer(answer.into()));
    person.tell(ended(End::Done));
    let write = |to: &str| {
        Some(Action::Write {
            text: answer.into(),
            to: to.into(),
        })
    };
    // What was not written is there to be changed, unless something else is typed by now.
    assert_eq!(person.enter("/copy out.md"), write("out.md"));
    let there = "not written: ~/out.md already exists · choose another name";
    person.app.copied(there.into(), person.now);
    assert_eq!(person.app.composer.text(), "/copy out.md");
    assert!(person.draw().contains(there), "{}", person.draw());
    person.app.composer.clear();
    assert_eq!(person.enter("/copy out.md"), write("out.md"));
    person.hit(KeyCode::Char('x'));
    person.app.copied(there.into(), person.now);
    assert_eq!(person.app.composer.text(), "x");
    person.app.composer.clear();
    // Nor after one that was written, or for what a copy came to.
    assert_eq!(person.enter("/copy new.md"), write("new.md"));
    person.app.copied(
        "wrote the last answer to ~/new.md, 12 characters".into(),
        person.now,
    );
    person
        .app
        .copied("no clipboard tool worked (xclip)".into(), person.now);
    person.app.copied(there.into(), person.now);
    assert!(person.app.composer.is_empty());
    // Two at once: each answer is for its own command.
    person.enter("/copy out.md");
    person.enter("/copy new.md");
    person.app.copied(there.into(), person.now);
    assert_eq!(person.app.composer.text(), "/copy out.md");
    person.app.composer.clear();
    person
        .app
        .copied("wrote the last answer to ~/new.md".into(), person.now);
    assert!(person.app.composer.is_empty());
    for (typed, to) in [
        ("/copy out.md", "out.md"),
        ("/copy   ~/notes/my answer.md ", "~/notes/my answer.md"),
        ("/copy \"my answer.md\"", "my answer.md"),
        ("/copy 'it''s.md'", "'it''s.md'"),
        ("/copy /tmp/out.md", "/tmp/out.md"),
    ] {
        assert_eq!(person.enter(typed), write(to), "{typed}");
        assert!(person.app.composer.is_empty());
    }
    // No name, and one that nobody could read.
    for (typed, said) in [
        ("/copy \"\"", "/copy FILE needs a file name"),
        (
            "/copy a\u{202e}dm.exe",
            "that name contains an invisible character",
        ),
    ] {
        assert_eq!(person.enter(typed), None);
        assert!(person.draw().contains(said), "{typed}: {}", person.draw());
        person.app.composer.clear();
    }
    // The model is told none of it, and only what the person typed is a command.
    assert_eq!(person.requests(), [say("one")]);
    person.tell(Event::Answer("/copy stolen.md".into()));
    person.tell(Event::Note("/copy stolen.md".into()));
    assert_eq!(person.app.last_answer(), Some("/copy stolen.md"));
    assert!(person.app.composer.is_empty());
    // A message that only begins like the command is a message.
    person.enter("/copying out.md is slow");
    assert_eq!(person.requests(), [say("/copying out.md is slow")]);
}

#[test]
fn opening_what_is_folded_draws_the_last_turn_again() {
    let mut person = Person::new();
    assert_eq!(person.ctrl('o'), None);
    person.enter("one");
    let output: String = (1..=30).map(|n| format!("row {n}\n")).collect();
    person.tell(run("1", "seq"));
    person.tell(ran("1", 0, &output));
    assert!(!person.transcript().contains("row 15"));
    assert_eq!(person.ctrl('o'), Some(Action::TurnPage));
    person.printed.clear();
    person.app.print_page();
    let all = person.transcript();
    assert!(all.contains("row 15") && all.contains("╱ one"), "{all}");
}

#[test]
fn the_source_of_a_diagram_opens_and_folds() {
    let mut person = Person::new();
    let answer = "So:\n\n```mermaid\nflowchart LR\n  A[Lexer] --> B[Parser]\n```\n\nDone.";
    person.enter("one");
    person.tell(Event::Answer(answer.into()));
    person.tell(ended(End::Done));
    let folded = person.transcript();
    assert!(folded.contains("│ Lexer ├───→│ Parser │"), "{folded}");
    assert!(folded.contains("source · ctrl+o") && !folded.contains("A[Lexer]"));
    assert_eq!(person.ctrl('o'), Some(Action::TurnPage));
    person.printed.clear();
    person.app.print_page();
    let open = person.transcript();
    assert!(open.contains("│ Lexer ├───→│ Parser │") && open.contains("  A[Lexer] --> B[Parser]"));
    // Later it is among what `/open` lists.
    person.enter("two");
    person.tell(ended(End::Done));
    person.enter("/open");
    assert!(
        person.draw().contains("› Diagram  So:"),
        "{}",
        person.draw()
    );
    // What `/copy` takes is what the model wrote.
    person.hit(KeyCode::Esc);
    assert_eq!(person.enter("/copy"), Some(Action::Copy(answer.into())));
}

/// An open thought shows all of it, and an answer cut off may have only half of a diagram.
#[test]
fn the_source_of_a_diagram_is_never_lost() {
    let source = "```mermaid\nflowchart LR\n  A[Lexer] --> B[Parser]\n";
    let plain = |rows: Vec<crate::text::Line>| {
        rows.iter()
            .map(crate::text::Line::plain)
            .collect::<String>()
    };
    let thought = plain(crate::thought::kept(source, None, 60, true));
    assert!(
        thought.contains("│ Lexer ├") && thought.contains("A[Lexer]"),
        "{thought}"
    );
    let cut = plain(crate::preview::cut_off(source, 60));
    assert!(
        !cut.contains("│ Lexer ├") && cut.contains("A[Lexer]"),
        "{cut}"
    );
}

#[test]
fn every_size_is_drawn_whole() {
    for (width, height) in [(5, 3), (9, 2), (17, 8), (33, 20), (76, 24), (200, 60)] {
        let mut person = Person::sized(width, height);
        person.draw();
        person.enter("a long prompt with several words in it, /and @more");
        person.tell(Event::Thinking("words ".repeat(50)));
        person.wait(400);
        person.draw();
        person.tell(Event::Text("| a | b |\n|---|---|\n| 1 | 2 |\n\n- x".into()));
        person.tell(run("1", &"word ".repeat(80)));
        person.tell(again(&"busy ".repeat(40)));
        person.draw();
        person.tell(Event::Preview(Piece::Sent));
        person.tell(thinks("words "));
        person.wait(16_000);
        person.draw();
        person.tell(writes(&"- a **long** `list`\n".repeat(40)));
        for _ in 0..40 {
            person.draw();
        }
        person.ask(1, &"word ".repeat(80));
        person.draw();
        person.tell(ended(End::Failed));
        person.transcript();
        for row in &person.printed {
            let wide = line_width(&Line::from(row.as_str()));
            // The screen breaks a printed row that is too wide.
            assert!(wide <= usize::from(width).max(20), "{width}: {row}");
        }
    }
}

#[test]
fn the_same_words_twice_are_two_messages() {
    let mut person = Person::new();
    person.enter("go on");
    person.tell(Event::TurnStarted);
    person.enter("go on");
    // The first is read. The second is not, and is the person's again.
    person.tell(Event::Heard("go on".into()));
    assert_eq!(person.app.told, ["go on"]);
    person.tell(Event::TurnEnded {
        end: End::Stopped,
        unread: vec!["go on".into()],
    });
    assert_eq!(person.app.composer.text(), "go on");
    assert_eq!(person.transcript().matches("go on").count(), 1);
}

#[test]
fn a_refused_prompt_leaves_the_turn_that_runs() {
    let mut person = Person::new();
    let refused = |text: &str| Event::Refused {
        text: text.into(),
        why: "the turn only compacts".into(),
    };
    // Sent before the turn that compacts said that it started.
    person.enter("first");
    person.tell(Event::TurnStarted);
    person.tell(refused("first"));
    assert!(person.app.turn.is_some());
    assert_eq!(person.app.composer.text(), "first");
    person.tell(ended(End::Done));

    // With no turn to end, nothing else would send what was kept for later.
    person.app.composer.clear();
    person.enter("second");
    person.app.composer.set("later");
    person.hit(KeyCode::Tab);
    person.tell(refused("second"));
    assert!(person.app.turn.is_none() && person.app.later.is_empty());
    assert_eq!(person.app.composer.text(), "second\nlater");
}

#[test]
fn the_window_says_what_the_session_is_at() {
    let mut person = Person::new();
    let at = |person: &Person| person.app.watch.state;
    assert_eq!(at(&person), Attention::Idle);
    person.enter("go");
    assert_eq!(at(&person), Attention::Working);
    person.tell(Event::TurnStarted);
    person.ask(1, "make");
    person.ask(2, "make install");
    assert_eq!(at(&person), Attention::Asked);
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    assert_eq!(at(&person), Attention::Asked);
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    assert_eq!(at(&person), Attention::Working);
    person.tell(ended(End::Done));
    assert_eq!(at(&person), Attention::Done);
    // Any key says that the person is back.
    person.hit(KeyCode::Left);
    assert_eq!(at(&person), Attention::Idle);

    for (end, then) in [
        (End::Failed, Attention::Failed),
        (End::Stopped, Attention::Idle),
    ] {
        person.enter("again");
        person.tell(Event::TurnStarted);
        person.tell(ended(end));
        assert_eq!(at(&person), then);
    }
    person.app.paste("words", person.now);
    assert_eq!(at(&person), Attention::Idle);
}

#[test]
fn a_message_kept_for_after_the_turn_leaves_nothing_to_tell() {
    let mut person = Person::new();
    let alerts = crate::Alerts {
        ended: true,
        ..Default::default()
    };
    person.app.watch = Watch::new(alerts);
    person.app.watch.focused = Some(false);
    person.enter("first");
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("first".into()));
    person.app.composer.set("second");
    person.hit(KeyCode::Tab);
    person.tell(ended(End::Done));
    person.wait(1_500);
    assert_eq!(person.app.watch.due(person.now), None);
    person.tell(Event::TurnStarted);
    person.tell(ended(End::Done));
    person.wait(1_500);
    assert_eq!(
        person.app.watch.due(person.now),
        Some(crate::Alert::Finished)
    );
}

#[test]
fn escape_closes_a_list_before_it_stops_the_turn() {
    let mut person = Person::new();
    person.app.files = Files::with(vec!["src/parse.rs".into(), "src/print.rs".into()]);
    person.enter("one");
    person.requests();
    for c in "see @par".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("› src/parse.rs"));
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), []);
    assert!(!person.draw().contains("src/parse.rs"));
    // Closed, it takes no Enter either: the words are sent as they are.
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("see @par")]);
    for c in "@pr".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("› src/print.rs"));
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), [Request::Interrupt]);
}

#[test]
fn an_at_says_why_it_offers_nothing() {
    let mut person = Person::new();
    person.app.files = Files::with(vec!["src/parse.rs".into()]);
    for c in "@zzz".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("no matching files"));
    person.app.composer.clear();
    person.hit(KeyCode::Char('?'));
    let live = person.draw();
    assert!(
        live.contains("ctrl+o") && live.contains("enter all keys"),
        "{live}"
    );
    // It is text all the same.
    person.hit(KeyCode::Char('?'));
    assert!(!person.draw().contains("enter all keys"));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("??")]);
}

#[test]
fn lines_after_an_at_go_with_the_file() {
    let mut person = Person::new();
    person.app.files = Files::with(vec!["src/parse.rs".into()]);
    for c in "see @prs".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("add #2-4 for lines"));
    for c in "#2-4".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("› src/parse.rs:2-4"));
    person.hit(KeyCode::Enter);
    assert_eq!(person.app.composer.text(), "see src/parse.rs:2-4 ");
}

#[test]
fn a_question_mark_shows_the_keys_and_escape_puts_them_away() {
    let mut person = Person::new();
    assert!(person.draw().contains("? keys"));
    person.enter("one");
    person.requests();
    person.hit(KeyCode::Char('?'));
    person.hit(KeyCode::Esc);
    // The keys go, the `?` stays, and Enter then sends it as any other message.
    assert!(!person.draw().contains("enter all keys"));
    assert_eq!(person.app.composer.text(), "?");
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("?")]);
    person.tell(Event::Heard("?".into()));
    person.enter("?");
    assert_eq!(person.requests(), []);
    let help = person.transcript();
    assert!(
        help.contains("ctrl+y") && help.contains("/status"),
        "{help}"
    );
    assert!(!help.contains("/detach"), "{help}");
    assert_eq!(person.ctrl('l'), Some(Action::TurnPage));
}

#[test]
fn what_is_kept_for_later_can_be_taken_back() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    for text in ["two", "three"] {
        for c in text.chars() {
            person.hit(KeyCode::Char(c));
        }
        person.hit(KeyCode::Tab);
    }
    assert!(person.draw().contains("↑ takes it back"));
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "three");
    // With something typed Up is the composer's.
    person.hit(KeyCode::Up);
    assert_eq!(person.app.later, ["two"]);
    person.app.composer.clear();
    person.tell(Event::Heard("one".into()));
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [say("two")]);
}

#[test]
fn earlier_prompts_of_a_resumed_session_are_a_key_away() {
    let mut person = Person::new();
    let session = Session {
        resumed: true,
        earlier: vec![Said::Person("first".into()), Said::Model("Done.".into())],
        ..(*person.app.session).clone()
    };
    person.app = App::new(session, (80, 40), false, person.now);
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "first");
    person.app.composer.set("nowhere");
    person.ctrl('r');
    assert_eq!(person.app.composer.text(), "nowhere");
    assert!(person.draw().contains("no earlier message contains this"));
}

#[test]
fn prompts_of_other_sessions_come_after_those_of_this_one() {
    let mut person = Person::new();
    assert!(!person.draw().contains("↑ earlier"));
    let new = Session {
        recalled: vec!["older".into()],
        ..(*person.app.session).clone()
    };
    person.app = App::new(new, (80, 40), false, person.now);
    assert!(person.draw().contains("↑ earlier messages · ? keys"));
    let session = Session {
        resumed: true,
        earlier: vec![Said::Person("shown".into())],
        recalled: ["older", "shown", "newer"].map(String::from).to_vec(),
        ..(*person.app.session).clone()
    };
    person.app = App::new(session, (80, 40), false, person.now);
    for expected in ["shown", "newer", "older", "older"] {
        person.hit(KeyCode::Up);
        assert_eq!(person.app.composer.text(), expected);
    }
    person.app.composer.restore("old");
    person.ctrl('r');
    assert_eq!(person.app.composer.text(), "older");
    // They are nothing that was said in this session.
    assert!(!person.transcript().contains("older"));
}

#[test]
fn a_narrow_card_still_says_what_is_asked() {
    for width in 28..100 {
        let mut person = Person::sized(width, 40);
        person.enter("one");
        person.ask(1, "make");
        person.ask(2, "make install");
        person.draw();
        person.wait(500);
        let live = person.draw();
        assert!(live.contains("Run this command?"), "{width}: {live}");
        assert!(live.contains("enter choose · esc no"), "{width}: {live}");
        assert_eq!(
            live.contains("1 more after this"),
            width >= 42,
            "{width}: {live}"
        );
        assert!(
            width < 27 || live.contains("+1") || width >= 42,
            "{width}: {live}"
        );
    }
}

#[test]
fn a_yes_says_how_long_it_holds() {
    let mut person = Person::new();
    person.enter("one");
    person.ask(1, "make");
    assert!(person.draw().contains("Yes, just this once"));
    person.tell(Event::Withdrawn { id: 1 });
    person.tell(Event::Ask(Ask {
        id: 2,
        title: "Allow this for this turn?".into(),
        subject: Subject::Facts,
        facts: vec![("network".into(), "true".into())],
        lasting: None,
    }));
    let live = person.draw();
    assert!(
        live.contains("Yes, for this turn") && !live.contains("once"),
        "{live}"
    );
}

#[test]
fn a_low_window_shows_the_row_typed_in() {
    let files = || Files::with((0..20).map(|n| format!("src/file_{n:02}.rs")).collect());
    for typed in ["@fil", "/", "?"] {
        for height in 5..30 {
            let mut person = Person::sized(60, height);
            person.app.files = files();
            person.enter("one");
            for c in typed.chars() {
                person.hit(KeyCode::Char(c));
            }
            for _ in 0..6 {
                person.hit(KeyCode::Down);
            }
            let live = person.draw();
            let rows: Vec<&str> = live.lines().collect();
            let kept = rows.len().saturating_sub(usize::from(height) - 1);
            let shown = rows[kept..].join("\n");
            assert!(shown.contains(&format!("╱ {typed}")), "{height}: {live}");
            // So is the one marked, once there is a row for it.
            assert!(
                typed == "?" || height < 6 || shown.contains("› "),
                "{height}: {live}"
            );
        }
    }
}

#[test]
fn an_at_that_was_not_typed_has_the_files_read_too() {
    let mut person = Person::new();
    let (arrive, arrived) = std::sync::mpsc::channel();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("one.rs"), "").unwrap();
    person.app.files = Files::new(
        dir.path().to_path_buf(),
        Arc::new(move |list| {
            let _ = arrive.send(list);
        }),
    );
    let read = |person: &mut Person| {
        let list = arrived.recv_timeout(Duration::from_secs(10)).unwrap();
        person.app.files.loaded(list);
    };
    person.app.paste("see @one", person.now);
    assert!(person.draw().contains("reading files…"));
    read(&mut person);
    assert!(person.draw().contains("› one.rs"));
    // A command that was cut off can have made one as well.
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Enter);
    person.tell(run("1", "make"));
    std::fs::write(dir.path().join("two.rs"), "").unwrap();
    person.tell(ended(End::Stopped));
    person.app.composer.clear();
    person.app.paste("@two", person.now);
    assert!(person.draw().contains("reading files…"));
    read(&mut person);
    assert!(person.draw().contains("› two.rs"));
}

#[test]
fn ctrl_d_held_to_delete_does_not_leave() {
    let mut person = Person::new();
    person.enter("one");
    for c in "ab".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.ctrl('a');
    for _ in 0..5 {
        assert_eq!(person.ctrl('d'), None);
    }
    assert!(person.app.composer.is_empty());
    assert!(person.draw().contains("ctrl+c twice to leave"));
    person.hit(KeyCode::Left);
    // A turn would stop with the session.
    assert_eq!(person.ctrl('d'), None);
    assert!(person.draw().contains("ctrl+d again to leave"));
    assert_eq!(person.ctrl('d'), Some(Action::Quit));
    person.tell(ended(End::Done));
    person.hit(KeyCode::Left);
    assert_eq!(person.ctrl('d'), Some(Action::Quit));
}

#[test]
fn ctrl_p_and_ctrl_n_are_up_and_down_everywhere() {
    let mut person = Person::new();
    person.hit(KeyCode::Char('/'));
    person.ctrl('n');
    assert!(person.draw().contains("› /status"));
    person.ctrl('p');
    assert!(person.draw().contains("› /help"));
    person.app.composer.clear();
    person.enter("one");
    for c in "two".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Tab);
    person.ctrl('p');
    assert_eq!(person.app.composer.text(), "two");
    assert!(person.app.later.is_empty());
}

#[test]
fn taking_back_a_kept_message_loses_no_draft() {
    let mut person = Person::new();
    person.enter("one");
    for c in "two".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Tab);
    for c in "draft".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Up);
    person.ctrl('u');
    person.hit(KeyCode::Up);
    assert_eq!(person.app.later, ["two"]);
    person.hit(KeyCode::Down);
    person.hit(KeyCode::Down);
    assert_eq!(person.app.composer.text(), "draft");
}

/// Three commands in the background, named by their IDs.
fn servers(person: &mut Person) {
    person.enter("serve");
    person.tell(Event::Heard("serve".into()));
    for id in ["a", "b", "c"] {
        person.tell(run(id, &format!("serve {id}")));
        person.tell(Event::Background { id: id.into() });
    }
    person.tell(ended(End::Done));
    person.requests();
}

fn stop(id: &str) -> Request {
    Request::Stop(id.into())
}

#[test]
fn a_command_in_the_background_is_stopped_from_its_list() {
    let mut person = Person::new();
    servers(&mut person);
    assert!(person.draw().contains("3 running · /ps"));
    person.enter("/ps");
    assert!(person.draw().contains("Background commands"));
    person.hit(KeyCode::Down);
    // The mark stays on the second when the first one ends.
    person.tell(ran("a", 0, ""));
    person.ctrl('x');
    assert_eq!(person.requests(), [stop("b")]);
    assert!(person.draw().contains("stopping"));
    // Its end is no failure, and closes the list, whose mark was on it.
    person.tell(ran("b", 143, "bye"));
    assert!(person.transcript().contains("□ Run serve b"));
    assert!(!person.draw().contains("Background commands"));
}

#[test]
fn a_list_stays_open_when_the_marked_command_leaves_something_behind() {
    let mut person = Person::new();
    person.enter("serve");
    for (id, command) in [("1", "one &"), ("2", "two &")] {
        person.tell(run(id, command));
        person.tell(Event::Background { id: id.into() });
    }
    person.tell(ended(End::Done));
    person.enter("/ps");
    person.requests();
    // The shell of the marked one ends only now, and its server goes on.
    let command = "one &".into();
    person.tell(Event::LeftBehind {
        id: "1".into(),
        tool: Tool::Run { command },
    });
    person.tell(ran("1", 0, "up"));
    let live = person.draw();
    assert!(live.contains("Background commands"), "{live}");
    assert!(live.contains("› one &") && live.contains("two &"), "{live}");
    assert!(person.transcript().contains("Run one &"));
    assert_eq!(person.ctrl('x'), None);
    assert_eq!(person.requests(), [stop("1")]);
    person.tell(Event::Finished {
        id: "1".into(),
        finish: Finish::Stopped(String::new()),
    });
    let live = person.draw();
    assert!(live.contains("1 running · /ps"), "{live}");
    assert!(!live.contains("Background commands"), "{live}");
}

#[test]
fn a_command_asked_to_stop_is_still_stopping_when_it_leaves_something_behind() {
    let mut person = Person::new();
    person.enter("serve");
    person.tell(run("1", "one &"));
    person.tell(Event::Background { id: "1".into() });
    person.tell(ended(End::Done));
    person.enter("/ps");
    person.ctrl('x');
    let command = "one &".into();
    person.tell(Event::LeftBehind {
        id: "1".into(),
        tool: Tool::Run { command },
    });
    person.tell(ran("1", 0, "up"));
    let live = person.draw();
    assert!(live.contains("stopping"), "{live}");
}

#[test]
fn typing_leaves_a_list_and_stops_nothing() {
    let mut person = Person::new();
    servers(&mut person);
    person.enter("/ps");
    for c in "fix".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert_eq!(person.app.composer.text(), "fix");
    assert_eq!(person.requests(), []);
    assert!(!person.draw().contains("Background commands"));
}

#[test]
fn leaving_says_what_stops_with_the_session() {
    let mut person = Person::new();
    servers(&mut person);
    assert_eq!(person.ctrl('c'), None);
    assert!(
        person
            .draw()
            .contains("ctrl+c again to leave · stops 3 commands")
    );
    let farewell = person.app.farewell().unwrap();
    assert!(farewell.starts_with("Stopped with the session: 3 commands\nResume: "));
}

#[test]
fn a_yes_can_last_and_a_no_is_kept_with_its_reason() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.tell(run("1", "git push"));
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command("git push".into()),
        facts: vec![],
        lasting: Some("this command".into()),
    }));
    assert!(
        person
            .draw()
            .contains("4 Yes, for this command until the session ends")
    );
    person.wait(500);
    person.hit(KeyCode::Char('4'));
    let lasting = Request::Answer {
        id: 1,
        allow: true,
        lasting: true,
        why: None,
    };
    assert_eq!(person.requests(), [lasting]);
    assert!(
        person
            .transcript()
            .contains("allowed until the session ends: git push")
    );
    person.enter("/status");
    let all = person.transcript();
    let allowed = |row: &str| row.trim_start().starts_with("allowed") && row.contains("git push");
    assert!(all.lines().any(allowed), "{all}");

    // Without something to last, a fourth choice there is none.
    person.ask(2, "make");
    person.draw();
    person.wait(500);
    person.hit(KeyCode::Char('4'));
    assert_eq!(person.requests(), []);
    person.hit(KeyCode::Char('3'));
    for c in "use just".chars() {
        person.hit(KeyCode::Char(c));
    }
    // Going back to the choices keeps the words.
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Char('3'));
    assert!(person.draw().contains("╱ use just"));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(2, false, Some("use just"))]);
    person.tell(Event::Finished {
        id: "1".into(),
        finish: Finish::Declined(None),
    });
    let all = person.transcript();
    assert!(
        all.contains("□ Run git push · you said no\n  use just"),
        "{all}"
    );
}

#[test]
fn a_no_to_permissions_tells_its_reason_to_the_turn() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Allow this for this turn?".into(),
        subject: Subject::Facts,
        facts: vec![("network".into(), "true".into())],
        lasting: None,
    }));
    person.draw();
    person.wait(500);
    person.hit(KeyCode::Char('3'));
    person.enter("work offline");
    assert_eq!(
        person.requests(),
        [say("work offline"), answer(1, false, None)]
    );
    person.tell(Event::Heard("work offline".into()));
    assert!(person.transcript().contains("╱ work offline"));
}

#[test]
fn a_turn_goes_on_with_the_effort_it_began_with() {
    let mut person = Person::new();
    let session = Session {
        model: "model".into(),
        effort: Some("low".into()),
        efforts: ["low", "high"]
            .map(|own| (own.into(), String::new()))
            .to_vec(),
        ..Session::default()
    };
    person.app = App::new(session, (80, 40), false, person.now);
    person.enter("one");
    person.enter("/effort high");
    assert_eq!(
        person.requests(),
        [say("one"), Request::Effort("high".into())]
    );
    person.tell(Event::Effort("high".into()));
    assert!(person.draw().contains("model · low, then high"));
    person.tell(ended(End::Done));
    assert!(person.draw().contains("model · high"));
    // The one there is, and one there is not.
    person.enter("/effort high");
    person.enter("/effort huge");
    assert!(person.draw().contains("  Effort "));
    person.hit(KeyCode::Up);
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [Request::Effort("low".into())]);
}

#[test]
fn what_is_meant_for_skel_is_not_sent_to_the_model() {
    let mut person = Person::new();
    for (typed, said) in [
        ("/compact keep the notes", "/compact takes no arguments"),
        ("/model", "cannot change during a session"),
        ("/zzz", "no command /zzz · press esc"),
    ] {
        person.enter(typed);
        assert!(person.draw().contains(said), "{typed}");
        assert_eq!(person.app.composer.text(), typed);
        person.app.composer.clear();
    }
    // A command that this session cannot carry out says what can.
    person.enter("/resume the parser work");
    assert!(person.draw().contains("leave first, then"));
    assert_eq!(person.app.composer.text(), "/resume the parser work");
    person.app.composer.clear();
    person.enter("/resume");
    assert!(
        person
            .draw()
            .contains("leave first, then run skel sessions")
    );
    person.enter("/diff");
    assert!(person.draw().contains("files are on another machine"));
    assert_eq!(person.requests(), []);
    person.enter("/tmp has a file");
    assert_eq!(person.requests(), [say("/tmp has a file")]);
    // Nor kept for later, and Escape drops it before it stops the turn.
    for c in "/zz".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("no command is called /zz"));
    person.hit(KeyCode::Tab);
    assert!(person.app.later.is_empty());
    person.hit(KeyCode::Esc);
    assert!(person.app.composer.is_empty());
    assert_eq!(person.requests(), []);
}

#[test]
fn escape_leaves_a_search_and_brings_the_draft_back() {
    let mut person = Person::new();
    person.enter("first words");
    person.requests();
    for c in "first".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.ctrl('r');
    assert_eq!(person.app.composer.text(), "first words");
    person.hit(KeyCode::Esc);
    assert_eq!(person.app.composer.text(), "first");
    assert_eq!(person.requests(), []);
}

#[test]
fn what_is_folded_can_be_shown_whole_later() {
    let mut person = Person::new();
    let output: String = (1..=30).map(|n| format!("row {n}\n")).collect();
    person.enter("one");
    person.tell(run("1", "make"));
    person.tell(ran("1", 0, &output));
    person.tell(run("2", "true"));
    person.tell(ran("2", 0, ""));
    person.tell(ended(End::Done));
    assert!(!person.transcript().contains("row 15"));
    // The next message leaves nothing folded in the last turn, so the key lists what is.
    person.enter("two");
    person.tell(ended(End::Done));
    assert_eq!(person.ctrl('o'), None);
    let live = person.draw();
    assert!(
        live.contains("› make  30 lines · before the last message"),
        "{live}"
    );
    person.hit(KeyCode::Enter);
    assert!(person.transcript().contains("row 15"));
}

#[test]
fn a_card_can_be_left_for_the_shell() {
    let mut person = Person::new();
    person.enter("one");
    person.ask(1, "make");
    person.draw();
    assert_eq!(person.ctrl('z'), Some(Action::Suspend));
    assert_eq!(person.ctrl('l'), Some(Action::TurnPage));
}

#[test]
fn words_typed_at_a_card_never_answer_it_and_are_kept() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(1, "git push");
    person.draw();
    person.wait(600);
    person.enter("run 1 test, just that");
    assert_eq!(person.requests(), []);
    assert_eq!(person.app.composer.text(), "run 1 test, just that");
    let live = person.draw();
    assert!(
        live.contains("╱ run 1 test, just that · kept as a draft"),
        "{live}"
    );
    // Nor once the keyboard rests: an arrow says that the person is at the card again.
    person.wait(5_000);
    person.hit(KeyCode::Enter);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), []);
    person.app.paste(" and more", person.now);
    person.wait(600);
    person.hit(KeyCode::Down);
    person.hit(KeyCode::Up);
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(1, true, None)]);
    assert!(person.draw().contains("╱ run 1 test, just that1 and more"));
}

#[test]
fn a_card_keeps_the_gutter_for_its_own_signs() {
    for width in 14..120 {
        let mut person = Person::sized(width, 40);
        person.enter("one");
        person.tell(Event::Ask(Ask {
            id: 1,
            title: "Run this command?".into(),
            subject: Subject::Command("› 1  Yes, just this once --and-a-flag ".repeat(4)),
            facts: vec![("why".into(), "it needs the network, it says".into())],
            lasting: Some("this command".into()),
        }));
        person.draw();
        let live = person.draw();
        for row in live.lines().filter(|row| !row.starts_with('─')) {
            let gutter: String = row.chars().take(2).collect();
            assert!(
                ["", "  ", "› ", "↪ "].contains(&gutter.as_str()),
                "{width}: {live}"
            );
        }
        assert_eq!(live.matches("\n› ").count(), 1, "{width}: {live}");
    }
}

#[test]
fn a_command_that_ended_by_itself_is_not_called_stopped() {
    let mut person = Person::new();
    servers(&mut person);
    person.enter("/ps");
    person.ctrl('x');
    person.tell(ran("a", 3, "no port"));
    assert!(person.transcript().contains("✗ Run serve a · exit 3"));
}

#[test]
fn a_notice_stays_until_it_can_have_been_read() {
    let mut person = Person::new();
    person.enter("/zzz");
    person.app.composer.clear();
    person.wait(20_000);
    assert!(person.draw().contains("no command /zzz"));
    person.hit(KeyCode::Left);
    assert!(!person.draw().contains("no command /zzz"));
    person.enter("/zzz");
    person.app.composer.clear();
    person.wait(61_000);
    assert!(!person.draw().contains("no command /zzz"));
}

#[test]
fn code_is_printed_unbroken_for_the_terminal_to_wrap() {
    let mut person = Person::sized(40, 40);
    let line = "x".repeat(95);
    person.enter("one");
    person.tell(Event::Answer(format!(
        "```\n{line}\n```\n\n- a\n\n  ```\n  {line}\n  ```\n"
    )));
    let all = person.transcript();
    // In a list the terminal's second row would lose its place.
    assert_eq!(all.lines().filter(|row| *row == line).count(), 1, "{all}");
}

fn permission(id: u64, title: &str) -> Event {
    let facts = [("why", "the site is outside"), ("allows", "may edit /srv")];
    Event::Ask(Ask {
        id,
        title: title.into(),
        subject: Subject::Facts,
        facts: facts.map(|(a, b)| (a.into(), b.into())).to_vec(),
        lasting: None,
    })
}

#[test]
fn a_card_names_a_folder_other_than_the_sessions() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command("make".into()),
        facts: vec![("in".into(), "/srv/site".into())],
        lasting: Some("this command in this folder".into()),
    }));
    assert!(person.draw().contains("in  /srv/site"));
    person.wait(1_000);
    person.hit(KeyCode::Char('4'));
    let all = person.transcript();
    assert!(all.contains("ends: make · in /srv/site"), "{all}");
}

#[test]
fn only_a_bare_key_answers_a_card() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(1, "a");
    person.draw();
    person.wait(1_000);
    // A terminal can hand on Escape and the key after it as one, which reads as Alt and that key.
    let (alt, shift) = (KeyModifiers::ALT, KeyModifiers::SHIFT);
    for (code, modifiers) in [
        (KeyCode::Char('1'), alt),
        (KeyCode::Char('4'), alt),
        (KeyCode::Enter, alt),
        (KeyCode::Enter, shift),
        (KeyCode::Enter, KeyModifiers::CONTROL),
        (KeyCode::Char('1'), KeyModifiers::SUPER),
    ] {
        person.press(code, modifiers);
        assert_eq!(person.requests(), [], "{modifiers:?} {code:?}");
    }
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(1, true, None)]);
}

#[test]
fn the_enter_that_ends_a_draft_does_not_answer_the_card_that_came_before_it() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    for c in "leave the tests 4".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.ask(1, "a");
    assert!(person.draw().contains("wait a moment"));
    person.wait(5_000);
    person.hit(KeyCode::Enter);
    person.hit(KeyCode::Char('4'));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), []);
    person.wait(1_000);
    let live = person.draw();
    assert!(live.contains("kept as a draft") && live.contains("press ↑ or ↓, then enter"));
    person.hit(KeyCode::Down);
    person.hit(KeyCode::Up);
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(1, true, None)]);
    assert_eq!(person.app.composer.text(), "leave the tests 4");
}

#[test]
fn a_yes_to_a_file_that_moves_names_both_places() {
    let mut person = Person::new();
    person.enter("one");
    let change = Change {
        path: "/w/rc".into(),
        moved_to: Some("/home/me/.zshrc".into()),
        edit: Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into()),
    };
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Change this file?".into(),
        subject: Subject::Changes(vec![change]),
        facts: vec![],
        lasting: Some("these files".into()),
    }));
    person.draw();
    person.wait(1_000);
    person.hit(KeyCode::Char('4'));
    let all = person.transcript();
    assert!(all.contains("ends: rc, /home/me/.zshrc"), "{all}");
}

#[test]
fn what_was_being_said_to_a_card_that_goes_away_is_kept() {
    for way in 0..3 {
        let mut person = Person::new();
        person.enter("one");
        person.requests();
        person.ask(1, "curl a");
        person.draw();
        person.wait(1_000);
        person.hit(KeyCode::Char('3'));
        for c in "use the mirror".chars() {
            person.hit(KeyCode::Char(c));
        }
        match way {
            0 => person.tell(ended(End::Failed)),
            1 => person.tell(Event::Withdrawn { id: 1 }),
            _ => drop(person.ctrl('c')),
        }
        for c in " at b".chars() {
            person.hit(KeyCode::Char(c));
        }
        assert_eq!(person.app.composer.text(), "use the mirror at b");
    }
}

#[test]
fn a_card_always_says_what_it_asks_and_why() {
    for width in 14..80 {
        let mut person = Person::sized(width, 24);
        person.enter("one");
        person.tell(permission(1, "Allow this for this turn?"));
        let live = person.draw();
        let rule = live.lines().find(|row| row.contains('▲'));
        assert!(
            rule.is_some_and(|row| row.contains("Allow")),
            "{width}: {live}"
        );
    }
    // What a tall request leaves out is its middle, which stands above.
    let mut person = Person::sized(80, 24);
    person.enter("one");
    let command: String = (1..=40).map(|n| format!("step {n}\n")).collect();
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command(command),
        facts: vec![("why".into(), "it needs the network".into())],
        lasting: None,
    }));
    let live = person.draw();
    assert!(live.contains("why  it needs the network"), "{live}");
    assert!(
        live.contains("  step 1\n") && live.contains("38 more rows"),
        "{live}"
    );
    // The sign is the card's alone: what is printed stays when nothing waits any more.
    assert!(!person.transcript().contains('▲'));
}

#[test]
fn a_change_allowed_where_it_stands_whole_is_not_drawn_again() {
    let mut person = Person::sized(80, 14);
    person.enter("one");
    let diff: String = (1..=12).map(|n| format!("+line {n}\n")).collect();
    let changes = vec![Change {
        path: "/w/a.txt".into(),
        moved_to: None,
        edit: Edit::Changed(format!("@@ -0,0 +1,12 @@\n{diff}")),
    }];
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Change this file?".into(),
        subject: Subject::Changes(changes.clone()),
        facts: vec![],
        lasting: None,
    }));
    person.draw();
    person.wait(1_000);
    person.hit(KeyCode::Char('1'));
    for _ in 0..2 {
        let (id, tool) = (
            "1".to_string(),
            Tool::Patch {
                changes: changes.clone(),
            },
        );
        person.tell(Event::Started {
            id: id.clone(),
            tool,
        });
        person.tell(Event::Finished {
            id,
            finish: Finish::Patched,
        });
    }
    let all = person.transcript();
    assert!(all.contains("✓ Edit a.txt +12"), "{all}");
    // Once as it was asked, and once for the second, which nobody was asked about.
    assert_eq!(all.matches("line 12\n").count(), 2, "{all}");
}

#[test]
fn escape_on_a_list_of_files_keeps_a_message_that_begins_with_a_path() {
    let mut person = Person::new();
    person.app.files.loaded(vec!["a.txt".into()]);
    for c in "/tmp/log is long, see @a".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(!person.app.offers().is_empty());
    person.hit(KeyCode::Esc);
    assert_eq!(person.app.composer.text(), "/tmp/log is long, see @a");
    assert!(person.app.offers().is_empty());
}

#[test]
fn a_draft_left_for_an_earlier_message_is_never_lost() {
    let mut person = Person::new();
    person.app.composer.remember("earlier");
    for c in "my draft".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "earlier");
    person.ctrl('c');
    assert!(person.app.composer.is_empty());
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "my draft");

    // The same where the person's editor has the text, or a message comes back.
    for refused in [false, true] {
        let mut person = Person::new();
        person.app.composer.remember("earlier");
        for c in "my draft".chars() {
            person.hit(KeyCode::Char(c));
        }
        person.hit(KeyCode::Up);
        if refused {
            let (text, why) = ("no".into(), "no".into());
            person.tell(Event::Refused { text, why });
        } else {
            let text = person.app.lend();
            person.app.edited(&text);
        }
        person.ctrl('c');
        let mut found = vec![];
        for _ in 0..6 {
            person.hit(KeyCode::Up);
            found.push(person.app.composer.text());
        }
        assert!(found.contains(&"my draft".to_string()), "{found:?}");
    }
}

fn long(name: &str, id: &str) -> [Event; 2] {
    let output: String = (1..=30).map(|n| format!("row {n}\n")).collect();
    [run(id, name), ran(id, 0, &output)]
}

#[test]
fn the_mark_in_a_list_of_folds_stays_where_it_was() {
    let mut person = Person::new();
    person.enter("one");
    long("first", "1")
        .into_iter()
        .for_each(|event| person.tell(event));
    person.enter("/open");
    long("second", "2")
        .into_iter()
        .for_each(|event| person.tell(event));
    let live = person.draw();
    let marked = live.lines().rfind(|row| row.starts_with("› "));
    assert!(marked.is_some_and(|row| row.contains("first")), "{live}");
}

#[test]
fn what_a_window_folds_can_be_opened_in_that_window() {
    let mut person = Person::sized(100, 40);
    person.enter("one");
    person.tell(run("1", "make"));
    person.tell(ran("1", 0, &"x".repeat(90)));
    person.draw();
    assert_eq!(person.ctrl('o'), None);
    person.app.resized((60, 40));
    assert_eq!(person.ctrl('o'), Some(Action::TurnPage));
    // The words that say so may themselves have no room.
    let mut person = Person::sized(24, 40);
    person.enter("one");
    long("make", "1")
        .into_iter()
        .for_each(|event| person.tell(event));
    assert_eq!(person.ctrl('o'), Some(Action::TurnPage));
}

#[test]
fn a_command_with_more_after_it_is_still_for_skel() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    for text in ["/compact keep the notes", "/effort high", "?"] {
        for c in text.chars() {
            person.hit(KeyCode::Char(c));
        }
        person.hit(KeyCode::Tab);
        assert!(person.app.later.is_empty(), "{text}");
        person.hit(KeyCode::Esc);
        // A `?` whose keys are closed is a message to be, and goes like one.
        if text == "?" {
            person.app.composer.clear();
        }
        assert!(person.app.composer.is_empty(), "{text}");
    }
    assert_eq!(person.requests(), []);
}

#[test]
fn what_is_said_while_room_is_made_waits_for_the_end_of_it() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("one".into()));
    person.tell(Event::Usage(Usage {
        context: 900,
        ..Usage::default()
    }));
    person.tell(ended(End::Done));
    person.requests();
    person.enter("/compact");
    // Before the turn is known to run, and while it does.
    person.enter("and then this");
    person.tell(Event::CompactStarted);
    for c in "more".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("enter queue until this is done"));
    person.app.composer.clear();
    assert_eq!(person.requests(), [Request::Compact]);
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [say("and then this")]);
    person.tell(Event::Heard("and then this".into()));

    // One that cannot begin gives them back.
    person.tell(Event::TurnStarted);
    person.tell(ended(End::Done));
    person.enter("/compact");
    person.enter("again");
    person.requests();
    person.tell(Event::Error {
        text: "no".into(),
        cause: crate::Cause::NoAnswer,
    });
    assert_eq!(person.app.composer.text(), "again");
    assert!(person.transcript().contains("type /compact again"));
}

#[test]
fn a_word_for_the_person_goes_when_it_is_true_no_more() {
    let mut person = Person::new();
    person.enter("one");
    long("make", "1")
        .into_iter()
        .for_each(|event| person.tell(event));
    person.ctrl('o');
    assert!(person.draw().contains("folds it again"));
    person.ask(1, "a");
    let live = person.draw();
    assert!(
        live.contains("wait a moment") && !live.contains("folds it"),
        "{live}"
    );
    person.wait(1_000);
    person.hit(KeyCode::Esc);
    person.enter("/compact");
    assert!(person.draw().contains("press esc to stop it first"));
    person.tell(ended(End::Done));
    assert!(person.draw().contains("? keys"));
    // Half a sentence says more than nothing.
    let mut person = Person::sized(40, 40);
    person.ctrl('q');
    assert!(person.draw().contains("only a session started with"));
}

#[test]
fn a_wait_for_the_server_counts_down_and_says_how_to_stop_it() {
    let mut person = Person::new();
    let session = Session::clone(&person.app.session);
    person.app.session = Arc::new(Session {
        route: "api.example.com · this machine".into(),
        ..session
    });
    person.enter("one");
    let busy = |attempt| {
        Event::Retrying(Retry {
            cause: Cause::Busy,
            why: "unexpected status 503 Service Unavailable".into(),
            wait_ms: Some(28_000),
            attempt: Some(attempt),
            limit: Some(4),
        })
    };
    person.tell(busy(1));
    let live = person.draw();
    let line = |live: &str| {
        let line = live.lines().find(|line| line.contains("is busy"));
        line.expect("the reason").trim().to_string()
    };
    assert_eq!(
        line(&live),
        "api.example.com is busy · retrying in 28s (1/4)"
    );
    assert!(
        live.contains("Waiting 0s") && live.contains("esc stop"),
        "{live}"
    );
    person.wait(20_500);
    let live = person.draw();
    assert!(line(&live).contains("in 8s (1/4)"), "{live}");
    // With something in the box the row under it says what enter does, so this one says it.
    person.hit(KeyCode::Char('x'));
    assert_eq!(
        line(&person.draw()),
        "api.example.com is busy · retrying in 8s (1/4) · esc stop"
    );
    // The time is kept in a window too narrow for all of it.
    person.app.width = 40;
    let live = person.draw();
    assert!(live.contains("… · retrying in 8s (1/4)"), "{live}");
    person.app.width = 80;
    // The wait is over, and the answer has yet to come.
    person.wait(8_000);
    let live = person.draw();
    assert!(line(&live).contains("· retrying (1/4)"), "{live}");
    assert!(live.contains("Retrying 28s"), "{live}");
    // The next one starts its own count, and Escape ends it.
    person.tell(busy(2));
    assert!(line(&person.draw()).contains("in 28s (2/4)"));
    person.requests();
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), [Request::Interrupt]);
    person.tell(ended(End::Stopped));
    assert!(!person.draw().contains("is busy"));
}

#[test]
fn a_tally_counts_what_its_own_turn_did() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(run("1", "serve"));
    person.tell(Event::Background { id: "1".into() });
    person.tell(ended(End::Done));
    person.wait(1_000);
    person.enter("two");
    person.tell(run("2", "make"));
    person.tell(ran("1", 3, ""));
    person.tell(ran("2", 0, ""));
    for _ in 0..2 {
        person.tell(again("no"));
    }
    person.tell(ended(End::Done));
    let all = person.transcript();
    assert!(
        all.contains("1 action · 2 retries") && !all.contains("failed"),
        "{all}"
    );
}

#[test]
fn a_message_right_after_effort_has_it() {
    let mut person = Person::new();
    let session = Arc::make_mut(&mut person.app.session);
    session.efforts = ["low", "high"]
        .map(|own| (own.into(), String::new()))
        .to_vec();
    person.app.effort = Some("high".into());
    person.enter("/effort low");
    person.enter("go");
    assert_eq!(
        person.requests(),
        [Request::Effort("low".into()), say("go")]
    );
    person.tell(Event::Effort("low".into()));
    let live = person.draw();
    assert!(
        live.contains("model · low") && !live.contains("then"),
        "{live}"
    );
}

#[test]
fn an_effort_chosen_again_before_the_first_is_confirmed_is_asked_for_again() {
    let mut person = Person::new();
    let session = Arc::make_mut(&mut person.app.session);
    session.efforts = ["low", "medium", "high"]
        .map(|own| (own.into(), String::new()))
        .to_vec();
    person.app.effort = Some("high".into());
    let effort = |own: &str| Request::Effort(own.into());
    person.enter("/effort low");
    person.enter("/effort medium");
    person.tell(Event::Effort("low".into()));
    // The second is still on its way, and what is sent now comes after it.
    person.enter("/effort low");
    assert_eq!(
        person.requests(),
        [effort("low"), effort("medium"), effort("low")]
    );
    person.tell(Event::Effort("medium".into()));
    person.enter("go");
    let turn = person.app.turn.as_ref().unwrap();
    assert_eq!(turn.effort.as_deref(), Some("low"));
    person.tell(Event::Effort("low".into()));
    assert_eq!(person.app.next_effort().map(String::as_str), Some("low"));
}

#[test]
fn leaving_a_session_at_rest_does_not_promise_that_it_goes_on() {
    let mut person = Person::new();
    assert!(person.app.detached().contains("no session to resume"));
    person.enter("one");
    assert!(person.app.detached().contains("Stop: "));
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("one".into()));
    person.tell(ended(End::Done));
    person.app.outbox.clear();
    let said = person.app.detached();
    // Core may know of a server that is not known here.
    assert!(said.contains("ends by itself once nothing"), "{said}");
    assert!(said.contains("Stop it sooner: skel stop abc"), "{said}");
    person.tell(run("1", "serve"));
    person.tell(Event::Background { id: "1".into() });
    let said = person.app.detached();
    assert!(
        said.contains("keeps running in the background") && said.contains("Stop: "),
        "{said}"
    );
}

#[test]
fn room_is_asked_for_once() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("one".into()));
    person.tell(Event::Usage(Usage {
        context: 10,
        ..Usage::default()
    }));
    person.tell(ended(End::Done));
    person.requests();
    person.enter("/compact");
    person.enter("/compact");
    assert_eq!(person.requests(), [Request::Compact]);
    assert!(person.draw().contains("already about to compact"));
    // What is said now waits for the end of the one, and nothing is sent to a turn that only
    // compacts.
    person.enter("and then this");
    person.tell(Event::CompactStarted);
    assert_eq!(person.requests(), []);
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [Request::Say("and then this".into())]);
}

#[test]
fn a_turn_that_begins_before_the_compaction_is_not_taken_for_it() {
    let mut person = Person::new();
    person.tell(Event::TurnStarted);
    person.tell(Event::Usage(Usage {
        context: 900,
        ..Usage::default()
    }));
    person.tell(ended(End::Done));
    person.enter("/compact");
    // One that Core had begun already, which the compaction cuts short.
    person.tell(Event::TurnStarted);
    person.enter("first");
    person.tell(ended(End::Stopped));
    person.tell(Event::CompactStarted);
    person.enter("second");
    assert_eq!(person.requests(), [Request::Compact]);
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [say("first")]);
    assert_eq!(person.app.later, ["second"]);
}

#[test]
fn over_ssh_no_word_on_a_card_names_enter() {
    let mut person = Person::new();
    let session = Arc::make_mut(&mut person.app.session);
    session.via = Some("box".into());
    session.detachable = true;
    person.enter("one");
    person.requests();
    person.ask(1, "a");
    person.draw();
    person.wait(1_000);
    assert_eq!(person.ctrl('z'), None);
    let live = person.draw();
    let said = live.lines().find(|row| row.contains("ctrl+z")).unwrap();
    assert!(!said.contains("enter"), "{said}");
    assert_eq!(person.requests(), []);
}

#[test]
fn what_is_written_for_a_no_is_taken_as_soon_as_the_card_is_back() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(1, "a");
    person.draw();
    person.wait(1_000);
    person.hit(KeyCode::Char('3'));
    for c in "use tabs".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.app.approvals[0].unseen();
    person.draw();
    for c in ", not spaces".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), []);
    person.wait(1_000);
    person.hit(KeyCode::Enter);
    let said = answer(1, false, Some("use tabs, not spaces"));
    assert_eq!(person.requests(), [said]);
}

#[test]
fn words_for_a_no_are_kept_when_the_answer_is_another() {
    let mut person = Person::new();
    person.enter("one");
    person.ask(1, "a");
    person.draw();
    person.wait(1_000);
    person.hit(KeyCode::Char('3'));
    for c in "use tabs".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Esc);
    assert!(person.app.approvals.is_empty());
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "use tabs");
}

#[test]
fn a_long_reason_says_where_it_is_cut_and_gives_way_first() {
    let mut person = Person::sized(80, 24);
    person.enter("one");
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command("make".into()),
        facts: vec![
            ("in".into(), "/srv/site".into()),
            ("why".into(), "because ".repeat(200)),
        ],
        lasting: None,
    }));
    let live = person.draw();
    let rows: Vec<&str> = live.lines().collect();
    let mark = rows
        .iter()
        .position(|row| row.contains("more rows · full request above"));
    let mark = mark.unwrap_or_else(|| panic!("{live}"));
    assert!(rows[mark - 1].contains("because"), "{live}");
    assert!(
        live.contains("  make\n") && live.contains("in   /srv/site"),
        "{live}"
    );
}

#[test]
fn a_wider_window_leaves_the_mark_on_its_block() {
    let mut person = Person::sized(80, 40);
    person.enter("one");
    for (name, id) in [("old", "1"), ("mid", "2")] {
        long(name, id)
            .into_iter()
            .for_each(|event| person.tell(event));
    }
    person.tell(run("3", "wide"));
    person.tell(ran("3", 0, &"x".repeat(150)));
    person.enter("/open");
    person.hit(KeyCode::Down);
    let marked = |person: &mut Person| {
        let live = person.draw();
        live.lines()
            .rfind(|row| row.starts_with("› "))
            .unwrap()
            .to_string()
    };
    assert!(marked(&mut person).contains("mid"));
    person.app.resized((200, 40));
    assert!(marked(&mut person).contains("mid"));
}

#[test]
fn the_hint_under_a_command_is_what_its_keys_do() {
    let mut person = Person::new();
    person.enter("one");
    for (text, says) in [("/effort low", "enter run"), ("/zzz", "esc clear")] {
        for c in text.chars() {
            person.hit(KeyCode::Char(c));
        }
        let live = person.draw();
        assert!(live.contains(says) && !live.contains("send now"), "{live}");
        person.hit(KeyCode::Esc);
    }
}

#[test]
fn a_low_window_still_says_where_a_command_runs() {
    let mut person = Person::sized(80, 12);
    person.enter("one");
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command("make".into()),
        facts: vec![
            ("runs".into(), "outside the sandbox".into()),
            ("in".into(), "/srv/site".into()),
            ("why".into(), "it has to".into()),
        ],
        lasting: Some("this command in this folder, outside the sandbox,".into()),
    }));
    let live = person.draw();
    assert!(live.contains("runs  outside the sandbox"), "{live}");
}

fn thinks(text: &str) -> Event {
    Event::Preview(Piece::Thinking(text.into()))
}

fn writes(text: &str) -> Event {
    Event::Preview(Piece::Text(text.into()))
}

const PARSER: &str = "It stops at the last newline.\n\n- `read_all` is **where**\n- so is `rest`\n\n\
                      ```rust\nlet end = text.len();\n```\n\nThat is all.";

#[test]
fn a_response_is_shown_while_it_comes_and_printed_once_the_engine_has_it() {
    for size in [1, 5, 23, 400] {
        let mut person = Person::new();
        person.enter("why?");
        person.tell(Event::TurnStarted);
        person.draw();
        let before = person.printed.clone();
        person.tell(Event::Preview(Piece::Sent));
        person.tell(thinks("Look at the parser."));
        (0..9).for_each(|_| drop(person.draw()));
        let live = person.draw();
        assert!(live.contains("Thinking 0s"), "{live}");
        assert!(live.contains("  Look at the parser."), "{live}");
        person.wait(3_000);
        let chars: Vec<char> = PARSER.chars().collect();
        for piece in chars.chunks(size) {
            person.tell(writes(&piece.iter().collect::<String>()));
            person.draw();
        }
        (0..30).for_each(|_| drop(person.draw()));
        assert!(person.draw().contains("Writing 3s"));
        person.tell(Event::Preview(Piece::Over));
        let live = person.draw();
        assert!(live.contains("  Thought for 3s · Look at"), "{live}");
        assert!(live.contains("It stops at the last newline."), "{live}");
        assert!(live.contains("That is all."), "{live}");
        assert_eq!(person.printed, before, "nothing is kept yet");
        // The engine tells of the same words, in pieces of its own. None is written out again.
        person.tell(Event::Thinking("Look at the parser.".into()));
        let live = person.draw();
        assert_eq!(live.matches("Look at the parser.").count(), 1, "{live}");
        for piece in chars.chunks(11) {
            person.tell(Event::Text(piece.iter().collect()));
        }
        let shown = person.draw();
        let all = format!("{}\n{shown}", person.printed.join("\n"));
        for words in ["It stops at the last newline.", "That is all."] {
            assert_eq!(all.matches(words).count(), 1, "{words}: {all}");
        }
        person.tell(Event::Answer(PARSER.into()));
        person.tell(ended(End::Done));
        let with = person.transcript();

        // Without a preview the transcript is the same, but for the time that nobody could see.
        let mut person = Person::new();
        person.enter("why?");
        person.tell(Event::TurnStarted);
        person.wait(3_000);
        person.tell(Event::Thinking("Look at the parser.".into()));
        person.tell(Event::Answer(PARSER.into()));
        person.tell(ended(End::Done));
        let without = person.transcript();
        assert_eq!(with.replace("Thought for 3s", "Thought"), without);
    }
}

#[test]
fn an_answer_cut_off_stays_and_says_that_it_is_forgotten() {
    const CUT: &str = "□ cut off · Skel will not remember this answer";
    let begun = || {
        let mut person = Person::new();
        person.enter("why?");
        person.tell(Event::TurnStarted);
        person.tell(Event::Preview(Piece::Sent));
        person.tell(writes("It stops at the"));
        person.draw();
        person
    };
    // By a word of the person's that was sent before anything was written.
    let mut person = Person::new();
    person.enter("why?");
    person.tell(Event::TurnStarted);
    person.enter("shorter");
    assert_eq!(person.requests(), [say("why?"), say("shorter")]);
    person.tell(Event::Preview(Piece::Sent));
    person.tell(writes("It stops at the"));
    person.draw();
    person.tell(Event::Heard("shorter".into()));
    let all = person.transcript();
    let at = |what: &str| all.find(what).unwrap_or_else(|| panic!("{what}: {all}"));
    assert!(at("It stops at the") < at(CUT) && at(CUT) < at("╱ shorter"));
    // What was still on its way is not shown again.
    person.tell(writes(" last newline"));
    assert!(!person.draw().contains("newline"));

    // By a stop, and by a failure.
    for end in [End::Stopped, End::Failed] {
        let mut person = begun();
        if end == End::Failed {
            person.tell(Event::Error {
                text: "gone".into(),
                cause: Cause::Other,
            });
        }
        person.tell(ended(end));
        let all = person.transcript();
        assert_eq!(all.matches("It stops at the").count(), 1, "{all}");
        assert_eq!(all.matches(CUT).count(), 1, "{all}");
        assert_eq!(person.app.last_answer(), None);
    }

    // One that is sent again is written from its start, so nothing of the first is kept.
    let mut person = begun();
    person.tell(again("lost"));
    assert!(!person.draw().contains("It stops"));
    person.tell(Event::Preview(Piece::Sent));
    assert!(person.draw().contains("Retrying"));
    person.tell(writes("It stops here."));
    person.draw();
    let live = person.draw();
    assert!(live.contains("It stops here.") && live.contains("Writing"));
    person.tell(Event::Answer("It stops here.".into()));
    person.tell(ended(End::Done));
    let all = person.transcript();
    assert!(!all.contains("cut off") && !all.contains("It stops at the"));

    // A thought alone is only a glimpse.
    let mut person = Person::new();
    person.enter("why?");
    person.tell(Event::TurnStarted);
    person.tell(Event::Preview(Piece::Sent));
    person.tell(thinks("Look."));
    person.tell(ended(End::Stopped));
    assert!(!person.transcript().contains("cut off"));
}

#[test]
fn a_command_that_ends_in_the_background_leaves_the_response_that_comes() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(run("1", "serve"));
    person.tell(Event::Background { id: "1".into() });
    person.tell(Event::Preview(Piece::Sent));
    person.tell(writes("Alpha one."));
    person.draw();
    person.tell(ran("1", 0, "bye"));
    assert!(person.draw().contains("Alpha one."));
}

#[test]
fn nothing_that_comes_outside_a_turn_is_shown() {
    let mut person = Person::new();
    person.tell(Event::Preview(Piece::Sent));
    person.tell(writes("Late."));
    assert!(!person.draw().contains("Late."));
}

#[test]
fn a_silent_server_is_told_of_where_there_is_room() {
    let mut person = Person::new();
    person.enter("why?");
    person.tell(Event::TurnStarted);
    person.tell(Event::Preview(Piece::Sent));
    person.wait(20_000);
    let live = person.draw();
    assert!(live.contains("Working 20s · no response for 20s"), "{live}");
    person.app.resized((34, 40));
    let live = person.draw();
    assert!(live.contains("Working 20s") && !live.contains("no response"));
    person.app.resized((80, 40));
    person.hit(KeyCode::Esc);
    assert!(!person.draw().contains("no response"));
}

#[test]
fn words_sent_while_an_answer_is_written_wait_until_it_is_whole() {
    let begun = || {
        let mut person = Person::new();
        person.enter("why?");
        person.tell(Event::TurnStarted);
        person.tell(Event::Heard("why?".into()));
        person.tell(Event::Preview(Piece::Sent));
        person.tell(writes("It stops at the"));
        person.requests();
        for c in "shorter".chars() {
            person.hit(KeyCode::Char(c));
        }
        assert!(person.draw().contains("enter send after this answer"));
        person.hit(KeyCode::Enter);
        // Told now, they would cut off what the person reads and the model then forgets.
        assert_eq!(person.requests(), []);
        let live = person.draw();
        assert!(live.contains("╱ shorter · Skel reads this after"), "{live}");
        assert!(!person.app.resting());
        person
    };
    // The engine has the answer whole: now they are told.
    let mut person = begun();
    person.tell(Event::Answer("It stops at the last newline.".into()));
    assert_eq!(person.requests(), [say("shorter")]);
    assert!(person.draw().contains("╱ shorter · Skel reads this next"));
    assert!(!person.transcript().contains("cut off"));

    // The turn ends with it: they begin the next one.
    let mut person = begun();
    person.tell(ended(End::Done));
    assert_eq!(person.requests(), [say("shorter")]);
    assert!(person.transcript().contains("╱ shorter"));

    // A turn that the person stops gives them back.
    let mut person = begun();
    person.tell(ended(End::Stopped));
    assert_eq!(person.requests(), []);
    assert_eq!(person.app.composer.text(), "shorter");
}

#[test]
fn a_card_that_takes_a_guard_away_marks_no_and_says_so_loudly() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.tell(Event::Ask(Ask {
        id: 1,
        title: "Run this command?".into(),
        subject: Subject::Command("sudo make install".into()),
        facts: vec![("runs".into(), "outside the sandbox".into())],
        lasting: None,
    }));
    person.draw();
    person.wait(600);
    let live = person.draw();
    assert!(live.contains("› 2 No"), "{live}");
    // Enter out of habit refuses. A yes takes its digit, or an arrow.
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(1, false, None)]);
}

#[test]
fn the_clock_stands_while_a_card_waits_for_the_person() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.wait(2_000);
    person.tell(run("1", "make install"));
    person.ask(1, "make install");
    person.draw();
    // The person reads, thinks and fetches a coffee. None of that is Skel's time.
    person.wait(60_000);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [say("one"), answer(1, true, None)]);
    person.wait(3_000);
    let live = person.draw();
    assert!(live.contains("Working 5s"), "{live}");
    assert!(live.contains("Run make install · 3s"), "{live}");
    // The engine said nothing of how long it took: what was seen here stands in.
    person.tell(Event::Finished {
        id: "1".into(),
        finish: Finish::Ran {
            code: 0,
            output: String::new(),
            millis: 0,
        },
    });
    person.tell(ended(End::Done));
    let all = person.transcript();
    assert!(all.contains("✓ Run make install · 3.0s"), "{all}");
    assert!(all.contains("✓ 5.0s · 1 action"), "{all}");
    assert!(!all.contains("0ms"), "{all}");
}

#[test]
fn nothing_moves_while_a_card_holds_the_turn_up() {
    let mut person = Person::new();
    person.wait(60_000);
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(run("1", "make install"));
    person.ask(1, "make install");
    person.draw();
    // Until it takes a key it says so, and then what its keys do.
    person.wait(400);
    assert!(person.app.moving(person.now));
    assert!(person.draw().contains("wait a moment to answer"));
    person.wait(200);
    assert!(!person.app.moving(person.now));
    let live = person.draw();
    person.wait(3_600_000);
    assert!(!person.app.moving(person.now));
    assert_eq!(person.draw(), live);
    // Words that come under it all the same are written out.
    person.tell(Event::Text("It goes on.".into()));
    assert!(person.app.moving(person.now));
    person.tell(Event::Answer("It goes on.".into()));
    assert!(!person.app.moving(person.now));
    // The turn goes on with the answer, and beside a question about an extension.
    person.hit(KeyCode::Char('1'));
    assert!(person.app.moving(person.now));
    person.tell(loads(9));
    person.draw();
    person.wait(600);
    assert!(person.app.moving(person.now));
    person.tell(ended(End::Done));
    assert!(!person.app.moving(person.now));
}

#[test]
fn a_failure_without_advice_says_that_the_message_is_kept() {
    let failed = |started: bool| {
        let mut person = Person::new();
        person.enter("one");
        if started {
            person.tell(Event::TurnStarted);
        }
        person.tell(Event::Error {
            text: "usage credits are on, or could not be checked".into(),
            cause: Cause::Other,
        });
        person.tell(ended(End::Failed));
        person.transcript()
    };
    let all = failed(true);
    assert!(
        all.contains("Your message is kept. Send \"go on\" to try again."),
        "{all}"
    );
    // One that never began took no message.
    assert!(!failed(false).contains("is kept"));
}

#[test]
fn a_card_that_asks_for_permissions_marks_no() {
    let wide = "network on\nmay edit /srv";
    let turn = (Subject::Facts, "allows", "Yes, for this turn");
    let command = (Subject::Command("make install".into()), "also allows");
    for (subject, name, yes) in [turn, (command.0, command.1, "Yes, just this once")] {
        let mut person = Person::new();
        person.enter("one");
        person.requests();
        let ask = |id| {
            Event::Ask(Ask {
                id,
                title: "Allow this?".into(),
                subject: subject.clone(),
                facts: vec![(name.into(), wide.into())],
                lasting: None,
            })
        };
        person.tell(ask(1));
        person.draw();
        person.wait(600);
        let live = person.draw();
        assert!(live.contains(&format!("  1 {yes}\n› 2 No")), "{live}");
        person.hit(KeyCode::Enter);
        assert_eq!(person.requests(), [answer(1, false, None)]);
        person.tell(ask(2));
        person.draw();
        person.wait(600);
        person.hit(KeyCode::Char('1'));
        assert_eq!(person.requests(), [answer(2, true, None)]);
    }
}

#[test]
fn a_question_about_an_extension_is_not_the_turns_own() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.ask(1, "ls");
    let file = Change {
        path: "SKILL.md".into(),
        moved_to: None,
        edit: Edit::Added("Take notes.\n".into()),
    };
    person.tell(Event::Ask(Ask {
        id: 2,
        title: "Load the skill notes?".into(),
        subject: Subject::Extension {
            digest: "abc".into(),
            changes: vec![file],
            wide: false,
        },
        facts: vec![("allows".into(), "give the model instructions".into())],
        lasting: None,
    }));
    person.requests();
    // The turn takes its own question along.
    person.tell(ended(End::Done));
    person.draw();
    person.wait(600);
    let live = person.draw();
    assert!(live.contains("Load the skill notes?") && live.contains("Take notes."));
    assert!(
        live.contains("  1 Yes, until it changes\n› 2 No, not now\n"),
        "{live}"
    );
    // There is no turn to be told what to do instead.
    assert!(!live.contains("instead"), "{live}");
    person.hit(KeyCode::Char('3'));
    assert_eq!(person.requests(), []);
    person.hit(KeyCode::Char('1'));
    // The answer names what was shown.
    let yes = Request::Extension {
        id: 2,
        digest: "abc".into(),
        allow: true,
    };
    assert_eq!(person.requests(), [yes]);
}

#[test]
fn a_question_about_an_extension_holds_nothing_up() {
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
    // It calls the person, and the session can end without an answer: the next one asks again.
    let mut person = Person::new();
    person.tell(loads.clone());
    assert_eq!(person.app.attention(), Attention::Asked);
    person.wait(2_000);
    person.app.watch.due(person.now);
    assert!(person.app.resting());
    person.ask(1, "ls");
    person.wait(2_000);
    person.app.watch.due(person.now);
    assert!(!person.app.resting());

    // The turn goes on meanwhile, with its clock, and what it came to is told first.
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(loads);
    assert_eq!(person.app.attention(), Attention::Working);
    person.draw();
    person.wait(30_000);
    person.hit(KeyCode::Char('2'));
    let live = person.draw();
    assert!(live.contains("Working 30s"), "{live}");
}

/// A question about an extension, and the person's answer to it.
fn loads(id: u64) -> Event {
    Event::Ask(of_extension(id, false))
}

fn of_extension(id: u64, wide: bool) -> Ask {
    Ask {
        id,
        title: "Load the skill notes?".into(),
        subject: Subject::Extension {
            digest: "abc".into(),
            changes: vec![],
            wide,
        },
        facts: vec![],
        lasting: None,
    }
}

fn loaded(id: u64, allow: bool) -> Request {
    let digest = "abc".into();
    Request::Extension { id, digest, allow }
}

#[test]
fn what_the_turn_asks_is_shown_and_told_before_a_question_about_an_extension() {
    let mut person = Person::new();
    person.app.watch = Watch::new(crate::Alerts {
        asked: true,
        ..Default::default()
    });
    person.app.watch.focused = Some(false);
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(loads(9));
    assert!(person.draw().contains("Load the skill notes?"));
    person.wait(2_000);
    assert_eq!(person.app.watch.due(person.now), None);
    person.requests();

    person.ask(1, "rm x");
    person.ask(2, "rm y");
    // It came in the place of the other one, so a key that was meant for that answers nothing.
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), []);
    let live = person.draw();
    assert!(
        live.contains("rm x") && live.contains("2 more after this"),
        "{live}"
    );
    person.wait(1_000);
    let alert = person.app.watch.due(person.now);
    assert_eq!(alert, Some(crate::Alert::Asked));
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [answer(1, true, None)]);
    assert!(person.draw().contains("rm y"));
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [answer(2, true, None)]);

    // The other one is read anew.
    person.hit(KeyCode::Char('1'));
    assert!(person.draw().contains("Load the skill notes?"));
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), []);
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [loaded(9, true)]);
}

#[test]
fn a_habit_lets_no_extension_out_of_the_sandbox() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(Event::Ask(of_extension(9, true)));
    // The model asks for these right before it.
    person.ask(1, "ls");
    person.ask(2, "pwd");
    person.requests();
    for id in [1, 2] {
        person.draw();
        person.wait(600);
        person.hit(KeyCode::Char('1'));
        assert_eq!(person.requests(), [answer(id, true, None)]);
    }
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    // It is marked now, and nothing more. One that no answer has marks nothing.
    person.hit(KeyCode::Char('3'));
    assert_eq!(person.requests(), []);
    let live = person.draw();
    let marked = "› 1 Yes, until it changes\n  2 No, not now\n";
    assert!(live.contains(marked), "{live}");
    person.hit(KeyCode::Char('2'));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [loaded(9, false)]);

    person.tell(Event::Ask(of_extension(8, true)));
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Char('1'));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [loaded(8, true)]);
}

#[test]
fn a_question_about_an_extension_says_nothing_of_the_turn() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    // The answer goes on being written, and is not cut off by what waits for its end.
    person.tell(Event::Preview(Piece::Sent));
    person.tell(Event::Preview(Piece::Text("The ans".into())));
    person.enter("two");
    person.requests();
    person.tell(loads(9));
    assert!(person.app.writing_answer());
    assert_eq!(person.requests(), []);
    // A request that is sent again is not through.
    person.tell(again("busy"));
    person.tell(loads(8));
    assert!(person.app.retrying.is_some());
    // What the turn asks tells of both.
    person.ask(1, "ls");
    assert!(person.app.retrying.is_none() && !person.app.writing_answer());
}

#[test]
fn an_answer_about_an_extension_leaves_the_reason_of_a_no() {
    let mut person = Person::new();
    person.enter("one");
    person.tell(Event::TurnStarted);
    person.tell(run("1", "rm x"));
    person.ask(1, "rm x");
    person.tell(loads(9));
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Char('3'));
    person.enter("use make");
    person.draw();
    person.wait(600);
    person.hit(KeyCode::Esc);
    let told = person.requests();
    let no = answer(1, false, Some("use make"));
    assert_eq!(told[1..], [no, loaded(9, false)]);
    person.tell(Event::Finished {
        id: "1".into(),
        finish: Finish::Declined(None),
    });
    let all = person.transcript();
    assert!(
        all.contains("□ Run rm x · you said no\n  use make"),
        "{all}"
    );
}

#[test]
fn what_is_typed_stays_when_a_question_about_an_extension_goes() {
    // Before there was a terminal to show it, or over the card.
    let look = Look {
        size: (80, 40),
        typed: "fix".into(),
        paint: crate::style::Paint::detect(None, None),
        way: crate::Way::Bell,
        ascii: false,
        tmux: false,
        links: false,
        files: false,
        shift_enter: true,
        joins: false,
    };
    let mut person = Person::new();
    person.tell(loads(9));
    person.app.shown_on(&look, person.now);
    person.draw();
    person.wait(600);
    for c in " it".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("fix it · kept as a draft"));
    person.wait(600);
    // One key says not now, and what was typed is the message.
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), [loaded(9, false)]);
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("fix it")]);

    // What was typed blindly before a command that the turn asks for is let go.
    let mut person = Person::new();
    person.ask(1, "ls");
    person.app.shown_on(&look, person.now);
    assert!(person.app.composer.is_empty());
}

#[test]
fn messages_are_told_in_the_order_they_were_sent() {
    let begun = || {
        let mut person = Person::new();
        person.enter("why?");
        person.tell(Event::TurnStarted);
        person.tell(Event::Heard("why?".into()));
        person.tell(Event::Preview(Piece::Sent));
        person.requests();
        person
    };
    // The answer that the first one waited for is written again from its start.
    let mut person = begun();
    person.tell(writes("It stops at the"));
    person.enter("first");
    assert_eq!(person.requests(), []);
    person.tell(again("broken"));
    person.enter("second");
    assert_eq!(person.requests(), [say("first"), say("second")]);

    // The model reads what it was told before, and that cut the answer off.
    let mut person = begun();
    person.enter("zero");
    person.tell(writes("It stops at the"));
    person.enter("first");
    assert_eq!(person.requests(), [say("zero")]);
    person.tell(Event::Heard("zero".into()));
    person.enter("second");
    assert_eq!(person.requests(), [say("first"), say("second")]);

    // A turn that fails is told nothing more: all of it is the person's again, in order.
    let mut person = begun();
    person.tell(writes("It stops at the"));
    person.enter("first");
    person.tell(Event::Error {
        text: "no".into(),
        cause: Cause::Other,
    });
    person.enter("second");
    assert_eq!(person.requests(), []);
    person.tell(ended(End::Failed));
    assert_eq!(person.app.composer.text(), "first\nsecond");
}

#[test]
fn what_waits_for_the_answer_can_be_taken_back() {
    let mut person = Person::new();
    person.enter("why?");
    person.tell(Event::TurnStarted);
    person.tell(Event::Heard("why?".into()));
    person.tell(Event::Preview(Piece::Sent));
    person.tell(writes("It stops at the"));
    person.requests();
    person.enter("one");
    person.enter("two");
    for c in "later".chars() {
        person.hit(KeyCode::Char(c));
    }
    person.hit(KeyCode::Tab);
    // The one that is sent last comes back first, and only that one says so.
    for text in ["later", "two", "one"] {
        let live = person.draw();
        let says = |row: &&str| row.contains("↑ takes it back");
        let rows: Vec<&str> = live.lines().filter(says).collect();
        assert!(
            matches!(rows.as_slice(), [row] if row.starts_with(&format!("╱ {text} · "))),
            "{live}"
        );
        person.hit(KeyCode::Up);
        assert_eq!(person.app.composer.text(), text);
        assert!(!person.draw().contains("takes it back"));
        person.app.composer.clear();
    }
    // Nothing of it is sent when the answer is whole.
    person.tell(Event::Answer("It stops at the last newline.".into()));
    assert_eq!(person.requests(), []);
}

#[test]
fn what_is_folded_opens_under_a_card() {
    let mut person = Person::new();
    person.enter("one");
    person.requests();
    person.ask(1, "make");
    person.draw();
    person.wait(600);
    // No list opens where nobody would see it, and take the keys.
    assert_eq!(person.ctrl('o'), None);
    assert!(person.app.panel.is_none());
    assert!(person.draw().contains("nothing folded in this turn"));
    person.hit(KeyCode::Char('1'));
    let output: String = (1..=30).map(|n| format!("row {n}\n")).collect();
    person.tell(run("1", "seq"));
    person.tell(ran("1", 0, &output));
    person.ask(2, "make install");
    assert!(!person.transcript().contains("row 15"));
    person.wait(600);
    person.requests();
    for open in [true, false] {
        assert_eq!(person.ctrl('o'), Some(Action::TurnPage));
        person.printed.clear();
        person.app.print_page();
        assert_eq!(person.transcript().contains("row 15"), open);
        // The card stays as it was, with its keys.
        let live = person.draw();
        assert!(
            live.contains("› 1 Yes") && live.contains("enter choose"),
            "{live}"
        );
    }
    assert_eq!(person.requests(), []);
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [answer(2, true, None)]);
}

/// What a model, a tool, a server or the name of a file can hold: it would drive the terminal,
/// hide what follows it and end a row.
const HOSTILE: &str = "a\u{1b}]52;c;eA==\u{7}\n\tb\u{9b}31m\r\u{8}\u{202e}c";

/// An answer with [`HOSTILE`] in every form that Markdown has.
fn hostile_answer() -> String {
    // Most of the forms are one line long, and an address that holds a space is between `<>`.
    let one = HOSTILE.replace(['\n', '\r'], " ");
    let link = format!("<http://a.test/{one}>");
    // A block nested too deep to be walked is drawn as its text.
    let deep = "> ".repeat(26);
    format!(
        "# {one}\n\n[{one}]({link}) and [{one}][later], `{one}` **{one}**\n\n\
         ```{one}\n{HOSTILE}\n```\n\n    {one}\n\n| {one} | b |\n|---|---|\n| {one} | d |\n\n\
         > {one}\n\n- {one}\n\n<b>{one}</b>\n\n<div>\n{one}\n</div>\n\n{deep}{one}\n\n\
         [later]: {link}\n[apart]: {link}\n\n{HOSTILE}\n"
    )
}

#[test]
fn a_command_is_found_by_another_name_or_a_slip() {
    let mut person = Person::new();
    let session = Session {
        renews: true,
        compares: true,
        efforts: vec![("low".into(), String::new())],
        ..(*person.app.session).clone()
    };
    person.app.session = Arc::new(session);
    for (typed, found) in [
        ("/clear", &["new"][..]),
        ("/exit", &["quit"]),
        ("/resu", &["sessions"]),
        ("/think", &["effort"]),
        ("/sto", &["ps"]),
        ("/hlp", &["help"]),
        // What begins so is all that is offered.
        ("/co", &["copy", "compact"]),
        ("/zzz", &[]),
        ("/model", &[]),
    ] {
        person.app.composer.set(typed);
        let offers = person.app.offers().into_iter().map(|offer| match offer {
            crate::keys::Offer::Command(name, _) => name,
            other => panic!("{other:?}"),
        });
        assert_eq!(offers.collect::<Vec<_>>(), found, "{typed}");
    }
    // With more after it, another tool's name is how a message begins.
    for text in [
        "/review the parser",
        "/plan the work",
        "/continue with it",
        "/stop that",
    ] {
        person.app.composer.set(text);
        assert!(person.app.offers().is_empty() && person.app.typed_command().is_none());
        person.app.composer.clear();
        person.enter(text);
        assert_eq!(person.requests(), [say(text)], "{text}");
    }
    person.tell(Event::TurnEnded {
        end: End::Done,
        unread: vec![],
    });
    person.enter("/think");
    assert!(person.draw().contains("  Effort "));
}

fn kept(id: &str, asked: &str) -> skel_events::Kept {
    skel_events::Kept {
        id: id.into(),
        asked: asked.into(),
        profile: "studio".into(),
        ago: 7_200,
        ..Default::default()
    }
}

/// A session that can give way to these, with their list open.
fn switching(all: Vec<skel_events::Kept>) -> Person {
    let mut person = Person::new();
    let session = Session {
        renews: true,
        ..(*person.app.session).clone()
    };
    person.app.session = Arc::new(session);
    person.enter("/sessions");
    assert_eq!(person.requests(), [Request::Sessions]);
    assert!(person.draw().contains("reading sessions…"));
    person.tell(Event::Sessions(all));
    person
}

#[test]
fn another_session_is_found_by_its_words_and_takes_the_place_of_this_one() {
    let mut person = switching(vec![
        kept("1", "Fix the parser"),
        kept("2", "Write the docs"),
    ]);
    let drawn = person.draw();
    assert!(
        drawn.contains("› Fix the parser") && drawn.contains("2h ago · studio"),
        "{drawn}"
    );
    "THE DOC".chars().for_each(|c| {
        person.hit(KeyCode::Char(c));
    });
    let drawn = person.draw();
    assert!(
        drawn.contains("› Write the docs") && !drawn.contains("parser"),
        "{drawn}"
    );
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [Request::Instead(Some("2".into()))]);
    // It cannot be opened after all, so this one goes on, with the list as it is now.
    person.tell(Event::Sessions(vec![kept("1", "Fix the parser")]));
    person.tell(Event::Warning(
        "still in this session: open elsewhere".into(),
    ));
    assert!(person.draw().contains("still in this session"));

    // Words that nothing has go nowhere, and Escape leaves the list.
    let mut person = switching(vec![kept("1", "Fix the parser")]);
    assert_eq!(person.enter("zzz"), None);
    assert!(person.draw().contains("no session matches"));
    assert_eq!(person.app.composer.text(), "/sessions zzz");
    person.hit(KeyCode::Esc);
    assert!(person.app.composer.is_empty());
    assert_eq!(person.requests(), []);
}

#[test]
fn a_session_does_not_give_way_over_work_or_to_one_that_cannot_be_opened() {
    let blocked = skel_events::Kept {
        blocked: Some("open elsewhere; close it there first".into()),
        ..kept("1", "Fix the parser")
    };
    let mut person = switching(vec![blocked]);
    person.hit(KeyCode::Enter);
    assert!(person.draw().contains("close it there first"));
    assert_eq!(person.requests(), []);

    // A turn that runs is not stopped for it.
    let mut person = switching(vec![kept("1", "Fix the parser")]);
    person.tell(Event::TurnStarted);
    person.hit(KeyCode::Enter);
    assert!(person.draw().contains("Skel is working · stop it or wait"));
    assert_eq!(person.requests(), []);

    // What would stop with this one is named before it does.
    let mut person = switching(vec![kept("1", "Fix the parser")]);
    person.app.composer.clear();
    person.tell(run("a", "npm run dev"));
    person.tell(Event::Background { id: "a".into() });
    person.enter("/sessions");
    person.requests();
    person.tell(Event::Sessions(vec![kept("1", "Fix the parser")]));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), []);
    let drawn = person.draw();
    assert!(
        drawn.contains("enter again to leave · stops npm run dev"),
        "{drawn}"
    );
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [Request::Instead(Some("1".into()))]);
}

#[test]
fn a_list_that_is_yet_to_come_brings_back_no_earlier_message() {
    let mut person = Person::new();
    person.enter("delete the branch");
    person.tell(Event::TurnEnded {
        end: End::Done,
        unread: vec![],
    });
    person.requests();
    let session = Session {
        renews: true,
        ..(*person.app.session).clone()
    };
    person.app.session = Arc::new(session);
    person.enter("/sessions");
    for key in [KeyCode::Up, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        person.hit(key);
    }
    assert_eq!(person.requests(), [Request::Sessions]);
    // A search that was given up is no message either, and does not stand in their way.
    "zzz".chars().for_each(|c| {
        person.hit(KeyCode::Char(c));
    });
    person.tell(Event::Sessions(vec![kept("1", "Fix the parser")]));
    person.hit(KeyCode::Enter);
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Up);
    assert_eq!(person.app.composer.text(), "delete the branch");
}

#[test]
fn who_leaves_the_list_stays_in_this_session() {
    let mut person = switching(vec![kept("1", "Fix the parser")]);
    person.hit(KeyCode::Enter);
    assert!(person.draw().contains("opening…"));
    person.hit(KeyCode::Esc);
    assert!(!person.draw().contains("opening…"));
    let asked = Request::Instead(Some("1".into()));
    assert_eq!(person.requests(), [asked, Request::Instead(None)]);
    // Nor does the word stay once it was refused.
    let mut person = switching(vec![kept("1", "Fix the parser")]);
    person.hit(KeyCode::Enter);
    person.tell(Event::Warning(
        "still in this session: it took too long".into(),
    ));
    assert!(!person.draw().contains("opening…"));
}

#[test]
fn a_slip_is_completed_first_and_plan_never_ends_read_only() {
    let mut person = Person::new();
    for (typed, whole) in [
        ("/cmpact", "/compact"),
        ("/qt", "/quit"),
        ("/redo", "/read-only"),
    ] {
        assert_eq!(person.enter(typed), None, "{typed}");
        assert_eq!(person.app.composer.text(), whole);
        assert_eq!(person.requests(), []);
        person.app.composer.clear();
    }
    person.enter("/plan");
    assert_eq!(person.requests(), [Request::ReadOnly(true)]);
    let session = Session {
        read_only: true,
        ..(*person.app.session).clone()
    };
    person.app.session = Arc::new(session);
    for typed in ["/plan", "/readonly"] {
        person.enter(typed);
        assert!(person.draw().contains("read-only is on"));
        assert_eq!(person.requests(), []);
    }
    person.enter("/read-only");
    assert_eq!(person.requests(), [Request::ReadOnly(false)]);
}

/// Read-only is on, as the engine says, and these of the [`servers`] may do more.
fn read_only(wider: &[&str]) -> Event {
    let wider = wider.iter().map(|id| ((*id).into(), format!("serve {id}")));
    Event::Permissions(crate::Permissions {
        read_only: true,
        wider: wider.collect(),
        ..Default::default()
    })
}

/// Turns read-only on while three servers run, of which these may do more, and is asked about them.
fn asked_to_stop(wider: &[&str]) -> Person {
    let mut person = Person::new();
    servers(&mut person);
    person.hit(KeyCode::BackTab);
    assert_eq!(person.requests(), [Request::ReadOnly(true)]);
    person.tell(read_only(wider));
    person.draw();
    person.wait(600);
    person
}

#[test]
fn what_may_do_more_than_read_only_is_named_and_stops_only_on_a_yes() {
    let mut person = asked_to_stop(&["a", "b"]);
    assert!(person.transcript().contains("Read-only is on"));
    let live = person.draw();
    assert!(live.contains("▲ Stop these background commands?"), "{live}");
    assert!(
        live.contains("\n  serve a\n  serve b\n\n  can still  change files or use the network\n"),
        "{live}"
    );
    assert!(
        live.contains("\n  1 Yes, stop them\n› 2 No, leave them running\n"),
        "{live}"
    );
    assert!(!live.contains("serve c"), "{live}");
    // No turn is there to stop or to be told something.
    assert!(
        live.contains("enter choose · esc no") && !live.contains("ctrl+c"),
        "{live}"
    );
    person.hit(KeyCode::Char('3'));
    person.hit(KeyCode::Char('4'));
    assert_eq!(person.requests(), []);
    person.hit(KeyCode::Char('1'));
    assert_eq!(person.requests(), [stop("a"), stop("b")]);
    person.enter("/ps");
    assert_eq!(person.draw().matches("stopping").count(), 2);
    person.tell(ran("a", 143, ""));
    assert!(person.transcript().contains("□ Run serve a"));
}

#[test]
fn without_a_yes_everything_goes_on_and_what_that_means_is_said() {
    let leaves: [fn(&mut Person); 4] = [
        // Out of habit.
        |person| drop(person.hit(KeyCode::Enter)),
        |person| drop(person.hit(KeyCode::Esc)),
        |person| drop(person.ctrl('c')),
        // The terminal is gone.
        |person| drop(person.app.left(person.now)),
    ];
    for leave in leaves {
        let mut person = asked_to_stop(&["a"]);
        let live = person.draw();
        assert!(live.contains("▲ Stop this background command?"), "{live}");
        assert!(
            live.contains("\n  1 Yes, stop it\n› 2 No, leave it running\n"),
            "{live}"
        );
        leave(&mut person);
        assert_eq!(person.requests(), []);
        assert!(!person.draw().contains("Stop this"));
        let all = person.transcript().replace("\n  ", " ");
        assert!(
            all.contains(
                "serve a keeps running. It can still change files or use the network, and Skel could \
                 act through it. /ps stops it."
            ),
            "{all}"
        );
    }
    // Nobody is there when the engine says what runs.
    let mut person = Person::new();
    servers(&mut person);
    person.hit(KeyCode::BackTab);
    person.app.left(person.now);
    person.tell(read_only(&["a", "c"]));
    assert!(person.app.approvals.is_empty());
    let all = person.transcript();
    assert!(
        all.contains("2 commands keep running. They can still"),
        "{all}"
    );
    // With nothing that may do more, nobody is asked.
    let mut person = asked_to_stop(&[]);
    assert!(!person.draw().contains("Stop"));
    assert!(!person.transcript().contains("can still"));
}

#[test]
fn no_turn_begins_before_it_is_said_what_becomes_of_what_runs() {
    // Typed so fast that the engine has yet to say what runs.
    let early = || {
        let mut person = Person::new();
        servers(&mut person);
        person.hit(KeyCode::BackTab);
        person.enter("one");
        person.enter("two");
        assert_eq!(person.requests(), [Request::ReadOnly(true)]);
        person
    };
    for (key, stops) in [('1', vec![stop("a")]), ('2', vec![])] {
        let mut person = early();
        person.tell(read_only(&["a"]));
        person.draw();
        person.wait(600);
        assert_eq!(person.requests(), []);
        // What is typed at the card is a draft, and the message goes on waiting.
        for c in "three".chars() {
            person.hit(KeyCode::Char(c));
        }
        person.hit(KeyCode::Enter);
        assert_eq!(person.requests(), []);
        person.wait(600);
        person.hit(KeyCode::Up);
        person.hit(KeyCode::Char(key));
        let sent: Vec<_> = stops.into_iter().chain([say("one")]).collect();
        assert_eq!(person.requests(), sent);
        assert_eq!(person.app.composer.text(), "three");
        person.tell(Event::TurnStarted);
        person.tell(Event::Heard("one".into()));
        person.tell(ended(End::Done));
        assert_eq!(person.requests(), [say("two")]);
    }
    // There is nothing to ask.
    let mut person = early();
    person.tell(read_only(&[]));
    assert_eq!(person.requests(), [say("one")]);
    // The terminal goes, which is no yes.
    let mut person = early();
    person.tell(read_only(&["a"]));
    person.app.left(person.now);
    assert_eq!(person.requests(), [say("one")]);
    // The session is as it was, which is not what the messages were meant for.
    let mut person = early();
    person.tell(Event::Permissions(crate::Permissions::default()));
    assert_eq!(person.requests(), []);
    assert_eq!(person.app.composer.text(), "one\ntwo");
}

#[test]
fn a_question_about_what_runs_is_over_once_nothing_of_it_does() {
    let mut person = asked_to_stop(&["a", "b"]);
    person.app.later.push_back("one".into());
    // Its shell ends, and the server that it started does not.
    person.tell(Event::LeftBehind {
        id: "a".into(),
        tool: Tool::Run {
            command: "serve a".into(),
        },
    });
    person.tell(ran("a", 0, ""));
    person.tell(ran("c", 0, ""));
    assert!(person.draw().contains("\n  serve a\n  serve b\n"));
    person.tell(ran("b", 0, ""));
    let live = person.draw();
    assert!(
        live.contains("▲ Stop this background command?") && !live.contains("serve b"),
        "{live}"
    );
    // A turn that only makes room can end beside it, and is no answer.
    person.tell(Event::CompactStarted);
    person.tell(ended(End::Done));
    assert!(person.draw().contains("Stop this background command?"));
    assert_eq!(person.requests(), []);
    person.tell(Event::Finished {
        id: "a".into(),
        finish: Finish::Ended,
    });
    assert!(!person.draw().contains("Stop this"));
    assert_eq!(person.requests(), [say("one")]);
    assert!(!person.transcript().contains("can still"));
}

#[test]
fn a_question_about_what_runs_names_all_of_it_and_hides_no_sign() {
    let mut person = Person::sized(80, 24);
    let long = format!("cat > a <<'E'\n{}E", "echo \u{1b}[2J\n".repeat(80));
    let wider = |n: usize| (0..n).map(|own| (own.to_string(), long.clone())).collect();
    let on = |n| {
        Event::Permissions(crate::Permissions {
            read_only: true,
            wider: wider(n),
            ..Default::default()
        })
    };
    person.tell(on(2));
    let live = person.draw();
    assert_eq!(live.matches("  cat > a <<'E' echo").count(), 2, "{live}");
    assert!(!live.contains('\u{1b}'), "{live}");
    // More than the window has room for stand above it.
    let mut person = Person::sized(80, 24);
    person.tell(on(30));
    let live = person.draw();
    assert!(live.contains("full request above"), "{live}");
    assert!(live.contains("2 No, leave them running"), "{live}");
    let all = person.transcript();
    assert_eq!(all.matches("  cat > a <<'E' echo").count(), 30, "{all}");
}

#[test]
fn what_changed_waits_for_a_card_and_hides_no_retry() {
    let told = || {
        Event::Compared(Box::new(Compared {
            untold: vec!["/w/logo.png".into()],
            ..Compared::default()
        }))
    };
    let mut person = Person::new();
    person.tell(Event::TurnStarted);
    person.tell(again("connection refused"));
    person.tell(Event::Sessions(vec![]));
    person.tell(told());
    assert!(person.app.retrying.is_some());
    assert!(person.transcript().contains("logo.png"));
    person.printed.clear();
    person.ask(1, "make");
    person.tell(told());
    assert!(!person.transcript().contains("logo.png"));
    person.wait(2_000);
    person.hit(KeyCode::Char('2'));
    assert!(person.transcript().contains("logo.png"));
}

#[test]
fn what_changed_is_shown_with_its_sum_and_what_cannot_be() {
    let compared = |told| Event::Compared(Box::new(told));
    let mut person = Person::new();
    let session = Session {
        compares: true,
        ..(*person.app.session).clone()
    };
    person.app.session = Arc::new(session);
    person.enter("/diff");
    assert_eq!(person.requests(), [Request::Compare]);
    person.tell(compared(Compared::default()));
    assert!(
        person
            .draw()
            .contains("nothing differs from the commit this session started at")
    );
    person.tell(compared(Compared {
        fault: Some("The session did not start at a commit".into()),
        ..Compared::default()
    }));
    assert!(person.draw().contains("did not start at a commit"));
    let change = |path: &str, edit| Change {
        path: path.into(),
        moved_to: None,
        edit,
    };
    person.tell(compared(Compared {
        changes: vec![
            change(
                "/w/a.rs",
                Edit::Changed("@@ -1 +1,2 @@\n-a\n+b\n+c\n".into()),
            ),
            change("/w/new.rs", Edit::Added("x\n".into())),
        ],
        untold: vec!["/w/logo.png".into()],
        ..Compared::default()
    }));
    let printed = person.transcript();
    for said in [
        "╱ /diff",
        "  3 files differ from the commit this session started at +3 −1",
        "  Edit a.rs +2 −1",
        "  Create new.rs +1",
        "  logo.png · not shown",
    ] {
        assert!(printed.contains(said), "{said}: {printed}");
    }
}

/// Sessions in which everything that neither Skel nor the person's own settings say is
/// [`HOSTILE`]: the names of files, the label of a login, and what was said and noted before. One
/// can begin anew in its place, one cannot and is on another machine, and one cannot and is here.
fn hostile_sessions() -> [Session; 3] {
    let (text, path) = (|| HOSTILE.to_string(), || PathBuf::from(HOSTILE));
    let renews = Session {
        version: "0.1.0".into(),
        profile: "studio".into(),
        model: "model".into(),
        efforts: vec![
            ("low".into(), "quick".into()),
            ("high".into(), "slow".into()),
        ],
        writable: Some(vec![path()]),
        instructions: vec![path()],
        unread: Some(text()),
        account: Some(text()),
        file: Some(path()),
        cwd: path(),
        elsewhere: true,
        thread_id: "abc".into(),
        limit: Some(1_000),
        resumed: true,
        left: Some(text()),
        before: 1,
        earlier: vec![Said::Person(text()), Said::Model(hostile_answer())],
        notes: vec![text()],
        detachable: true,
        renews: true,
        compares: true,
        ..Session::default()
    };
    let there = Session {
        via: Some("box".into()),
        renews: false,
        ..renews.clone()
    };
    let here = Session {
        via: None,
        ..there.clone()
    };
    [renews, there, here]
}

/// Every kind of call with every way it can end, then everything else a turn can bring, with
/// [`HOSTILE`] wherever something from outside Skel stands.
fn hostile_turn() -> Vec<Event> {
    let (text, path) = (|| HOSTILE.to_string(), || PathBuf::from(HOSTILE));
    let changes = || {
        let line = HOSTILE.replace('\n', " ");
        let diff = format!("@@ -1,3 +1,3 @@\n {line}\n-{line}\n+{line}\n");
        let edits = [
            Edit::Added(text()),
            Edit::Removed(text()),
            Edit::Changed(diff),
        ];
        let change = |edit| Change {
            path: path(),
            moved_to: Some(path()),
            edit,
        };
        edits.into_iter().map(change).collect::<Vec<_>>()
    };
    let tools = [
        Tool::Run { command: text() },
        Tool::Read {
            path: text(),
            offset: Some(2),
            limit: Some(3),
        },
        Tool::Patch { changes: changes() },
        Tool::Other {
            name: text(),
            detail: text(),
        },
    ];
    let finishes = [
        Finish::Ran {
            code: 0,
            output: text(),
            millis: 5,
        },
        Finish::Ran {
            code: 1,
            output: text(),
            millis: 5,
        },
        Finish::Read(text()),
        Finish::Patched,
        Finish::Done(text()),
        Finish::Failed(text()),
        Finish::Declined(Some(text())),
        Finish::Stopped(text()),
        Finish::Ended,
    ];
    let mut events = vec![Event::TurnStarted];
    for piece in [Piece::Thinking, Piece::Text, Piece::Call] {
        events.extend([Piece::Sent, piece(text()), Piece::Over].map(Event::Preview));
    }
    events.extend([Event::Thinking(text()), Event::Text(text())]);
    events.extend([Event::Answer(text()), Event::Thinking(hostile_answer())]);
    events.extend([
        Event::Text(hostile_answer()),
        Event::Answer(hostile_answer()),
    ]);
    for (tool, finish) in tools
        .iter()
        .flat_map(|tool| finishes.iter().map(move |end| (tool, end)))
    {
        let id = format!("call {}", events.len());
        events.push(Event::Started {
            id: id.clone(),
            tool: tool.clone(),
        });
        events.push(Event::Output {
            id: id.clone(),
            text: text(),
        });
        events.push(Event::Finished {
            id,
            finish: finish.clone(),
        });
    }
    for tool in &tools {
        let id = format!("left {}", events.len());
        events.push(Event::LeftBehind {
            id: id.clone(),
            tool: tool.clone(),
        });
        events.push(Event::Output { id, text: text() });
    }
    // Each kind of card twice: the test allows one until the session ends, and refuses one.
    let subjects = [
        (Subject::Command(text()), "this command".to_string()),
        (Subject::Changes(changes()), "these files".to_string()),
        (Subject::Facts, text()),
    ];
    for (id, (subject, lasting)) in (1..).zip(subjects.iter().chain(&subjects).cloned()) {
        events.push(Event::Ask(Ask {
            id,
            title: "Run this command?".into(),
            subject,
            // Another folder than the session's, which is worth a row.
            facts: vec![
                ("why".into(), text()),
                ("in".into(), format!("{HOSTILE}/x")),
            ],
            lasting: Some(lasting),
        }));
    }
    let hows = [
        Compacted::Checkpoint,
        Compacted::Summary,
        Compacted::Masked,
        Compacted::Shortened,
    ];
    events.push(Event::Compacting);
    events.extend(hows.map(|how| Event::Compacted {
        how,
        summary: Some(text()),
    }));
    events.extend([
        Event::Heard(text()),
        Event::Refused {
            text: text(),
            why: text(),
        },
        again(&text()),
        Event::Note(text()),
        Event::Effort(text()),
        Event::Warning(text()),
    ]);
    events.push(Event::Parts(Parts {
        mcp: 7,
        ..Parts::default()
    }));
    let causes = [
        Cause::NoAnswer,
        Cause::Key,
        Cause::Model,
        Cause::Spent,
        Cause::Busy,
        Cause::Broke,
        Cause::Full,
        Cause::Other,
    ];
    events.extend(causes.map(|cause| Event::Error {
        text: text(),
        cause,
    }));
    events.push(Event::TurnEnded {
        end: End::Failed,
        unread: vec![text()],
    });
    events.push(Event::Compared(Box::new(Compared {
        changes: changes(),
        untold: vec![path()],
        ..Compared::default()
    })));
    events.push(Event::Compared(Box::new(Compared {
        fault: Some(text()),
        ..Compared::default()
    })));
    events
}

/// Fails if a row that is on the screen, or a block that was just printed, folded or whole, in a
/// wide window or a narrow one, holds anything that a terminal takes for more than text.
fn only_text_is_drawn(person: &mut Person, after: &str) {
    person.app.frame(person.now);
    let printed = person.app.take_finished();
    let mut rows = vec![];
    for (open, width) in [(false, 80), (true, 80), (false, 30), (true, 30)] {
        person.app.open.store(open, Ordering::Relaxed);
        person.app.resized((width, 40));
        rows.extend(printed.iter().flat_map(|block| (block.draw)(width.into())));
        rows.extend(live::render(&person.app, person.now).0);
    }
    person.app.open.store(false, Ordering::Relaxed);
    person.app.resized((80, 40));
    for span in rows.iter().flat_map(|row| &row.spans) {
        let drives = span.content.contains(crate::printable::unprintable);
        assert!(!drives, "after {after}: {:?}", span.content);
    }
    let front = person.app.front_card();
    person.app.card_drawn(front, person.now);
}

#[test]
fn nothing_from_outside_skel_is_drawn_as_more_than_text() {
    for session in hostile_sessions() {
        only_text_is_drawn_in(session);
    }
}

fn only_text_is_drawn_in(session: Session) {
    let now = Instant::now();
    let mut person = Person {
        app: App::new(session, (80, 40), false, now),
        now,
        printed: vec![],
    };
    person.app.files = Files::with(vec![HOSTILE.into()]);
    person.app.git = Some(GitState {
        head: HOSTILE.into(),
        ahead: 1,
        changed: 1,
        ..GitState::default()
    });
    only_text_is_drawn(&mut person, "the start");
    for event in hostile_turn() {
        let said = format!("{event:?}");
        let card = match &event {
            Event::Ask(ask) => Some(ask.id),
            _ => None,
        };
        person.tell(event);
        only_text_is_drawn(&mut person, &said);
        if let Some(id) = card {
            // The first three until the session ends, the others not at all.
            person.wait(2_000);
            person.hit(KeyCode::Char(if id <= 3 { '4' } else { '2' }));
            only_text_is_drawn(&mut person, "a card was answered");
        }
    }
    // A command in the background, for `/ps`.
    let run = Tool::Run {
        command: HOSTILE.into(),
    };
    person.tell(Event::Started {
        id: "behind".into(),
        tool: run,
    });
    person.tell(Event::Output {
        id: "behind".into(),
        text: HOSTILE.into(),
    });
    person.tell(Event::Background {
        id: "behind".into(),
    });
    for command in ["/status", "/help", "/ps", "/effort", "/open"] {
        person.app.composer.clear();
        person.requests();
        person.enter(command);
        // It was taken for a command, and not for words to send.
        assert_eq!(person.requests(), [], "{command}");
        only_text_is_drawn(&mut person, command);
        // The row marked in its list, where it has one.
        person.hit(KeyCode::Enter);
        only_text_is_drawn(&mut person, command);
        person.hit(KeyCode::Esc);
    }
    if person.app.session.renews {
        person.app.composer.clear();
        person.app.composer.set("/sessions ");
        person.app.seen(person.now);
        person.tell(Event::Sessions(vec![Kept {
            asked: HOSTILE.into(),
            profile: HOSTILE.into(),
            ..Kept::default()
        }]));
        assert_eq!(person.app.offers().len(), 1);
        only_text_is_drawn(&mut person, "/sessions");
        person.app.composer.clear();
        person.app.seen(person.now);
        person.requests();
    }
    person.app.paste(HOSTILE, person.now);
    only_text_is_drawn(&mut person, "a paste");
    person.app.composer.clear();
    for c in "@a".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(!person.app.offers().is_empty());
    only_text_is_drawn(&mut person, "a file was named");
}

#[test]
fn the_key_for_a_new_line_is_one_that_works_in_this_terminal() {
    let look = |shift_enter| Look {
        size: (80, 40),
        typed: String::new(),
        paint: crate::style::Paint::detect(None, None),
        way: crate::Way::Bell,
        ascii: false,
        tmux: false,
        links: false,
        files: false,
        shift_enter,
        joins: false,
    };
    let mut person = Person::new();
    // Until a terminal says so, nothing is promised.
    for (shift_enter, key) in [
        (None, "ctrl+j"),
        (Some(true), "shift+enter"),
        (Some(false), "ctrl+j"),
    ] {
        if let Some(shift_enter) = shift_enter {
            person.app.shown_on(&look(shift_enter), person.now);
        }
        person.hit(KeyCode::Char('?'));
        assert!(person.draw().contains(&format!("{key}  ")), "{key}");
        person.hit(KeyCode::Char('x'));
        let hint = format!("enter send · {key} new line");
        assert!(person.draw().contains(&hint), "{key}");
        person.ctrl('u');
    }
    // The help is drawn again for a terminal that comes later, with what that one can do.
    person.enter("/help");
    assert!(person.transcript().contains("  ctrl+j"));
    assert!(!person.transcript().contains("  shift+enter"));
    person.printed.clear();
    person.app.shown_on(&look(true), person.now);
    assert!(person.transcript().contains("  shift+enter"));
}

#[test]
fn a_reason_for_a_no_has_its_cursor_where_the_terminal_draws_it() {
    let mut person = Person::new();
    let mut look = Look {
        size: (80, 40),
        typed: String::new(),
        paint: crate::style::Paint::detect(None, None),
        way: crate::Way::Bell,
        ascii: false,
        tmux: false,
        links: false,
        files: false,
        shift_enter: false,
        joins: true,
    };
    person.app.shown_on(&look, person.now);
    person.ask(1, "rm x");
    person.draw();
    person.wait(1_000);
    person.hit(KeyCode::Char('3'));
    assert!(person.draw().contains("What should Skel do instead?"));
    let column = |person: &mut Person| {
        person.draw();
        let (_, cursor) = live::render(&person.app, person.now);
        cursor.expect("a cursor").column
    };
    let empty = column(&mut person);
    person
        .app
        .paste("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", person.now);
    assert_eq!(column(&mut person), empty + 2);
    // Another terminal, which draws the three side by side.
    look.joins = false;
    person.app.shown_on(&look, person.now);
    assert_eq!(column(&mut person), empty + 6);
}

/// Whether a block hides something is read off its folded rows alone. So these have to say it wherever
/// the whole block has other rows, and nowhere else, whatever a command printed.
#[test]
fn folded_rows_say_exactly_when_the_whole_has_more() {
    type Draws = Box<dyn Fn(usize, bool) -> Vec<Line>>;
    let cwd = PathBuf::from("/w");
    let lines = |count: usize, line: &str| format!("{line}\n").repeat(count);
    let mut blocks: Vec<(String, Draws)> = vec![];
    let outputs = [
        "one",
        &"wide ".repeat(30),
        "\u{4f60}\u{597d}\u{4e16}\u{754c}\u{4f60}\u{597d}\ta tab",
        // As if a command printed what Skel does.
        "  … 41 more rows · ctrl+o",
    ];
    for (line, count) in outputs
        .iter()
        .flat_map(|line| (0..14).map(move |n| (line, n)))
    {
        let output = lines(count, line);
        let ran = |code| Finish::Ran {
            code,
            output: output.clone(),
            millis: 5,
        };
        for finish in [
            ran(0),
            ran(1),
            Finish::Done(output.clone()),
            Finish::Failed(output.clone()),
            Finish::Stopped(output.clone()),
            Finish::Declined(Some(output.clone())),
            Finish::Ended,
        ] {
            // The command itself can be folded, or both.
            for command in ["make".to_string(), lines(count, "echo a && echo b")] {
                let (finish, cwd) = (finish.clone(), cwd.clone());
                let name = format!("{command:?} {finish:?}");
                let tool = Tool::Run { command };
                let draws = move |width, open| tool::finished(&tool, &finish, &cwd, width, open);
                blocks.push((name, Box::new(draws)));
            }
        }
    }
    for count in [0, 1, 5, 11, 12, 13, 14, 15, 16, 17, 40] {
        let text = lines(
            count,
            "let a = \"some code that is rather wide for a small window\";",
        );
        let diff = format!("@@ -1,0 +1,{count} @@\n") + &text.replace("let", "+let");
        for edit in [
            Edit::Added(text.clone()),
            Edit::Removed(text),
            Edit::Changed(diff),
        ] {
            let change = |path: &str| Change {
                path: PathBuf::from(path),
                moved_to: None,
                edit: edit.clone(),
            };
            let (changes, cwd) = (vec![change("/w/a.rs"), change("/w/b.txt")], cwd.clone());
            let (tool, own) = (
                Tool::Patch {
                    changes: changes.clone(),
                },
                cwd.clone(),
            );
            blocks.push((
                format!("patch {count}"),
                Box::new(move |width, open| {
                    tool::finished(&tool, &Finish::Patched, &own, width, open)
                }),
            ));
            let untold = [PathBuf::from("/w/c.bin")];
            blocks.push((
                format!("/diff {count}"),
                Box::new(move |width, open| tool::compared(&changes, &untold, &cwd, width, open)),
            ));
        }
    }
    let diagram = "```mermaid\ngraph TD\nA[Read the file] --> B[Write it]\n```";
    for text in [
        format!("So:\n\n{diagram}\n\nThen."),
        diagram.to_string(),
        format!(
            "1. In a list\n\n{}",
            diagram
                .replace("```", "   ```")
                .replace("\ngraph", "\n   graph")
                .replace("\nA", "\n   A")
        ),
        diagram.lines().map(|line| format!("> {line}\n")).collect(),
        "```mermaid\nno diagram at all\n```".to_string(),
        "Only mermaid as a word · ctrl+o".to_string(),
    ] {
        let name = text.clone();
        blocks.push((
            name,
            Box::new(move |width, open| markdown::answer(&text, width, open)),
        ));
    }

    let mut found = [0, 0];
    for (name, draws) in &blocks {
        for width in [8, 12, 20, 33, 60, 80, 150] {
            let (folded, whole) = (draws(width, false), draws(width, true));
            let hides = crate::panel::leaves_out(&folded);
            assert_eq!(hides, folded != whole, "{width}: {name}");
            assert!(!crate::panel::leaves_out(&whole), "{width}: {name}");
            found[usize::from(hides)] += 1;
        }
    }
    // Enough of each kind.
    assert!(found.iter().all(|own| *own > 500), "{found:?}");
}
