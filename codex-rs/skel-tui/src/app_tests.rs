use std::path::PathBuf;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use super::*;
use crate::Ask;
use crate::Change;
use crate::Edit;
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
        }));
    }
}

fn say(text: &str) -> Request {
    Request::Say(text.into())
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
        live.contains("Run(cargo test)") && live.contains("running 1 test"),
        "{live}"
    );
    assert!(live.contains("Working 2s · esc to stop"), "{live}");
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
        "◌ Thought · Look at the test.",
        "✗ Run(cargo test)",
        "exit 101 · 2 lines · 40ms",
        "● Edit(src/lib.rs) +1 −1",
        "Fixed.",
        "The sort was missing.",
        "─ ✓ 2.3s · 2 calls ─",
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
    assert!(live.contains("↳ two") && live.contains("⏎ three"), "{live}");
    person.tell(Event::Heard("one".into()));
    person.tell(Event::Heard("two".into()));
    assert!(!person.draw().contains("↳"));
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
    assert!(person.transcript().contains("■ stopped after"));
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
    assert!(all.find("✓").unwrap() < all.find("╱ two").unwrap(), "{all}");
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
        live.contains("rm -rf target") && live.contains("in /w"),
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
    assert!(live.contains("more rows, printed whole above"), "{live}");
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
    assert!(person.draw().contains("1 command in the background"));
    person.tell(ran("1", 0, "bye"));
    assert!(!person.draw().contains("in the background"));
    let all = person.transcript();
    assert_eq!(all.matches("Run(make serve)").count(), 2, "{all}");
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
    person.enter("/status");
    assert!(
        person
            .transcript()
            .contains("skel resume --profile studio abc")
    );
    person.enter("/etc/hosts says what?");
    assert_eq!(person.requests(), [say("/etc/hosts says what?")]);
    person.tell(Event::Answer("Localhost.".into()));
    assert_eq!(
        person.enter("/copy"),
        Some(Action::Copy("Localhost.".into()))
    );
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
        person.tell(Event::Retrying("busy ".repeat(40)));
        person.draw();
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
    assert!(person.draw().contains("❯ src/parse.rs"));
    person.hit(KeyCode::Esc);
    assert_eq!(person.requests(), []);
    assert!(!person.draw().contains("src/parse.rs"));
    // Closed, it takes no Enter either: the words are sent as they are.
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("see @par")]);
    for c in "@pr".chars() {
        person.hit(KeyCode::Char(c));
    }
    assert!(person.draw().contains("❯ src/print.rs"));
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
    assert!(person.draw().contains("no file matches"));
    person.app.composer.clear();
    person.hit(KeyCode::Char('?'));
    let live = person.draw();
    assert!(
        live.contains("ctrl+o") && live.contains("/help tells more"),
        "{live}"
    );
    // It is text all the same.
    person.hit(KeyCode::Char('?'));
    assert!(!person.draw().contains("/help tells more"));
    person.hit(KeyCode::Enter);
    assert_eq!(person.requests(), [say("??")]);
}

#[test]
fn a_question_mark_shows_the_keys_and_escape_puts_them_away() {
    let mut person = Person::new();
    assert!(person.draw().contains("? for keys"));
    person.enter("one");
    person.requests();
    person.hit(KeyCode::Char('?'));
    person.hit(KeyCode::Esc);
    assert!(person.app.composer.is_empty());
    assert_eq!(person.requests(), []);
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
    assert!(person.draw().contains("↑ takes the last back"));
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
    assert!(person.draw().contains("no earlier prompt with these words"));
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
    assert!(person.draw().contains("Yes, this once"));
    person.tell(Event::Withdrawn { id: 1 });
    person.tell(Event::Ask(Ask {
        id: 2,
        title: "Allow this for the rest of the turn?".into(),
        subject: Subject::Facts,
        facts: vec![("network".into(), "true".into())],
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
                typed == "?" || height < 6 || shown.contains('❯'),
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
    assert!(person.draw().contains("reading the files…"));
    read(&mut person);
    assert!(person.draw().contains("❯ one.rs"));
    // A command that was cut off can have made one as well.
    person.hit(KeyCode::Esc);
    person.hit(KeyCode::Enter);
    person.tell(run("1", "make"));
    std::fs::write(dir.path().join("two.rs"), "").unwrap();
    person.tell(ended(End::Stopped));
    person.app.composer.clear();
    person.app.paste("@two", person.now);
    assert!(person.draw().contains("reading the files…"));
    read(&mut person);
    assert!(person.draw().contains("❯ two.rs"));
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
    assert_eq!(person.ctrl('d'), Some(Action::Quit));
}

#[test]
fn ctrl_p_and_ctrl_n_are_up_and_down_everywhere() {
    let mut person = Person::new();
    person.hit(KeyCode::Char('/'));
    person.ctrl('n');
    assert!(person.draw().contains("❯ /status"));
    person.ctrl('p');
    assert!(person.draw().contains("❯ /help"));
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
