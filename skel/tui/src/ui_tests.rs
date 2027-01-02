//! Unit tests for terminal frame coalescing and backpressure under fast model/command output (`ui.rs`).

use std::sync::mpsc::Receiver;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use super::*;
use crate::Alerts;
use crate::Ask;
use crate::End;
use crate::Finish;
use crate::Piece;
use crate::Subject;
use crate::Tool;
use crate::Way;
use crate::style::Depth;
use crate::style::Paint;

const SOON: Duration = Duration::from_secs(5);

/// An interface without a process around it, and what it asks for.
struct Hosted {
    ui: Ui,
    asked: Receiver<Request>,
}

/// A terminal as the test plays it.
struct Terminal {
    number: u64,
    inbox: Sender<Input>,
    down: Sender<Down>,
    downs: Receiver<Down>,
}

impl Hosted {
    fn new(detachable: bool) -> Self {
        let session = Session {
            profile: "p".into(),
            thread_id: "id".into(),
            cwd: "/w".into(),
            keep: 12,
            detachable,
            alerts: Alerts {
                asked: true,
                ended: true,
                ..Alerts::default()
            },
            ..Session::default()
        };
        let (requests, asked) = mpsc::channel();
        let ui = host(session, move |request| {
            let _ = requests.send(request);
        });
        Self {
            ui: ui.unwrap(),
            asked,
        }
    }

    fn claim(&self, visitor: Option<(&str, u32)>, take_over: bool) -> Claim {
        let visitor = visitor.map(|(name, visit)| Visitor {
            name: name.into(),
            visit,
        });
        self.ui.entrance.claim(visitor, take_over)
    }

    /// A terminal that has its place, and has yet to say that it is ready.
    fn comes(&self, take_over: bool) -> Terminal {
        let Claim::Yes(number) = self.claim(None, take_over) else {
            panic!("no place");
        };
        let (down, downs) = mpsc::channel();
        // As one that is connected.
        let mut door = self.ui.entrance.door();
        door.downs.insert(number, down.clone());
        drop(door);
        let inbox = self.ui.entrance.inbox.clone();
        Terminal {
            number,
            inbox,
            down,
            downs,
        }
    }

    fn terminal(&self) -> Terminal {
        let terminal = self.comes(false);
        terminal.here();
        terminal
    }

    fn next(&self) -> Request {
        self.asked.recv_timeout(SOON).unwrap()
    }

    /// The next one that is not about whether the session rests. It can say so, and take it back, before
    /// the first terminal takes its place.
    fn heard(&self) -> Request {
        loop {
            match self.next() {
                Request::Resting(_) => {}
                other => return other,
            }
        }
    }

    /// The next message about what the person did, if one was sent, as [`Self::heard`] has it.
    fn sent(&self) -> Option<Request> {
        let theirs = |request: &Request| !matches!(request, Request::Resting(_));
        self.asked.try_iter().find(theirs)
    }

    fn ask(&self) {
        self.ui.send(Event::TurnStarted);
        self.ui.send(Event::Ask(Ask {
            id: 1,
            title: "Run this command?".into(),
            subject: Subject::Command("make".into()),
            facts: vec![],
            lasting: None,
        }));
    }
}

impl Terminal {
    fn up(&self, up: Up) {
        let input = Input::Up(self.number, up, self.down.clone());
        self.inbox.send(input).unwrap();
    }

    fn here(&self) {
        self.here_as(true);
    }

    /// Says that it is ready, as a Skel that knows `/copy FILE` or one from before it.
    fn here_as(&self, files: bool) {
        self.up(Up::Here(Look {
            size: (80, 30),
            typed: String::new(),
            paint: Paint {
                depth: Depth::None,
                light: None,
                ground: None,
            },
            way: Way::Osc9,
            ascii: false,
            tmux: false,
            links: false,
            files,
            shift_enter: true,
            joins: false,
        }));
    }

    fn key(&self, c: char) {
        let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        self.up(Up::Key(key));
    }

    fn enter(&self, text: &str) {
        text.chars().for_each(|c| self.key(c));
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        self.up(Up::Key(enter));
    }

    /// The next message that `takes`, with every frame before it put on the screen.
    fn until(&self, mut takes: impl FnMut(&Down) -> bool) -> Down {
        let deadline = Instant::now() + SOON;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let down = self.downs.recv_timeout(left).unwrap();
            let found = takes(&down);
            if let Down::Frame { number, .. } = down {
                self.up(Up::Drawn(number));
            }
            if found {
                return down;
            }
        }
    }

    /// Waits for words of one row, in whatever colours.
    fn shows(&self, what: &str) {
        self.until(
            |down| matches!(down, Down::Frame { text, .. } if unstyled(text).contains(what)),
        );
    }
}

/// `text` without what gives it its colours.
fn unstyled(text: &str) -> String {
    let mut parts = text.split("\u{1b}[");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let end = part.find(|c: char| !c.is_ascii_digit() && c != ';');
        match end.map(|end| part.split_at(end)) {
            Some((_, rest)) if rest.starts_with('m') => out.push_str(&rest[1..]),
            _ => out.push_str(part),
        }
    }
    out
}

#[test]
fn a_slow_terminal_gets_the_next_frame_only_after_the_last() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    let first = terminal.downs.recv_timeout(SOON).unwrap();
    let Down::Frame { number, .. } = first else {
        panic!("{first:?}");
    };
    for text in ["one", "two", "three"] {
        hosted.ui.send(Event::Note(text.into()));
    }
    let deadline = Instant::now() + Duration::from_millis(300);
    while let Ok(down) = terminal
        .downs
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        assert!(!matches!(down, Down::Frame { .. }), "{down:?}");
    }
    terminal.up(Up::Drawn(number));
    // What came meanwhile is one frame.
    terminal.until(|down| {
        matches!(down, Down::Frame { text, .. }
            if ["one", "two", "three"].iter().all(|word| text.contains(word)))
    });
}

#[test]
fn only_what_comes_of_a_response_or_a_command_waits_for_the_next_frame() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let left = |millis| Some(Duration::from_millis(millis));
    let (down, _downs) = mpsc::channel();
    let piece = || Input::Event(Event::Preview(Piece::Text("so".into())));
    let mut beat = Beat::new();
    assert_eq!(beat.waits(at(0)), None);
    beat.beats(at(0), true);
    beat.takes(&piece());
    beat.takes(&Input::Event(prints("so")));
    beat.takes(&Input::Up(1, Up::Drawn(1), down.clone()));
    assert_eq!(beat.waits(at(3)), left(30));
    assert_eq!(beat.waits(at(33)), None);
    // Anything else is drawn at once, also with a piece after it.
    let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE);
    for other in [
        Input::Up(1, Up::Key(key), down),
        Input::Event(Event::Note("done".into())),
        Input::Event(ran("so")),
        Input::Git(None),
    ] {
        beat.beats(at(40), true);
        beat.takes(&other);
        beat.takes(&piece());
        assert_eq!(beat.waits(at(41)), None);
        // It still is once a slow terminal takes the next frame.
        beat.beats(at(41), false);
        assert_eq!(beat.waits(at(42)), None);
    }
}

#[test]
fn a_fast_model_does_not_make_as_many_frames() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ui.send(Event::TurnStarted);
    hosted.ui.send(Event::Preview(Piece::Sent));
    let (begun, mut frames, mut last) = (Instant::now(), 0, String::new());
    for n in 0..300 {
        let word = format!("word-{n} ");
        hosted.ui.send(Event::Preview(Piece::Text(word)));
        std::thread::sleep(Duration::from_millis(1));
        for down in terminal.downs.try_iter() {
            if let Down::Frame { number, text } = down {
                terminal.up(Up::Drawn(number));
                (frames, last) = (frames + 1, text);
            }
        }
    }
    let most = begun.elapsed().as_millis() / APART.as_millis() + 4;
    assert!((3..=most).contains(&frames), "{frames} of {most}: {last}");
    // The end of it comes too, though no other piece does.
    terminal.shows("word-299");
}

fn prints(text: &str) -> Event {
    Event::Output {
        id: "1".into(),
        text: text.into(),
    }
}

fn ran(output: &str) -> Event {
    Event::Finished {
        id: "1".into(),
        finish: Finish::Ran {
            code: 0,
            output: output.into(),
            millis: 40,
        },
    }
}

#[test]
fn a_loud_command_does_not_make_as_many_frames() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ui.send(Event::TurnStarted);
    hosted.ui.send(Event::Started {
        id: "1".into(),
        tool: Tool::Run {
            command: "make".into(),
        },
    });
    terminal.shows("make");
    let (begun, mut frames) = (Instant::now(), 0);
    for n in 0..300 {
        hosted.ui.send(prints(&format!("line-{n}\n")));
        std::thread::sleep(Duration::from_millis(1));
        for down in terminal.downs.try_iter() {
            if let Down::Frame { number, .. } = down {
                terminal.up(Up::Drawn(number));
                frames += 1;
            }
        }
    }
    let most = begun.elapsed().as_millis() / APART.as_millis() + 4;
    assert!((3..=most).contains(&frames), "{frames} of {most}");
    // What it says last is seen though nothing comes after it, as where it asks for something.
    hosted.ui.send(prints("Password:"));
    terminal.shows("Password:");
}

#[test]
fn a_card_takes_a_key_only_once_it_is_on_the_screen() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ask();
    // The frame with the card is on its way for longer than a card waits.
    let card = loop {
        let down = terminal.downs.recv_timeout(SOON).unwrap();
        if let Down::Frame { number, text } = down {
            if text.contains("Run this command?") {
                break number;
            }
            terminal.up(Up::Drawn(number));
        }
    };
    std::thread::sleep(Duration::from_millis(700));
    terminal.key('1');
    terminal.up(Up::Drawn(card));
    terminal.shows("enter choose");
    assert_eq!(hosted.sent(), None);
    terminal.key('1');
    assert!(matches!(
        hosted.heard(),
        Request::Answer { allow: true, .. }
    ));
}

#[test]
fn a_terminal_that_lost_its_place_is_not_heard() {
    let hosted = Hosted::new(true);
    let old = hosted.terminal();
    old.shows("/ commands ·");
    assert_eq!(hosted.claim(None, false), Claim::Busy);
    // One that is taken over before it is ready never shows the session.
    let hasty = hosted.comes(true);
    old.until(|down| *down == Down::Taken);
    let new = hosted.comes(true);
    hasty.here();
    hasty.until(|down| *down == Down::Taken);
    new.here();
    new.shows("/ commands ·");
    old.enter("from the old one");
    hasty.enter("from the hasty one");
    new.enter("from the new one");
    assert_eq!(hosted.heard(), Request::Say("from the new one".into()));
    // Its end is not the end of the one that has the place.
    old.up(Up::Gone);
    new.enter("and again");
    assert_eq!(hosted.heard(), Request::Say("and again".into()));
}

#[test]
fn a_terminal_that_lost_its_place_answers_no_card() {
    let hosted = Hosted::new(true);
    let old = hosted.terminal();
    hosted.ask();
    old.shows("enter choose");
    let new = hosted.comes(true);
    old.key('1');
    new.here();
    new.shows("enter choose");
    old.key('1');
    // The old one's keys are all taken by the time the new one's is.
    new.key('2');
    let answer = Request::Answer {
        id: 1,
        allow: false,
        lasting: false,
        why: None,
    };
    assert_eq!(hosted.heard(), answer);
}

#[test]
fn only_the_same_visitor_takes_a_place_without_asking() {
    let hosted = Hosted::new(true);
    let number = |claim| match claim {
        Claim::Yes(number) => number,
        other => panic!("{other:?}"),
    };
    let first = number(hosted.claim(Some(("a", 1)), false));
    assert_eq!(hosted.claim(Some(("b", 9)), false), Claim::Busy);
    assert_eq!(hosted.claim(None, false), Claim::Busy);
    let again = number(hosted.claim(Some(("a", 3)), false));
    // A connection from before that one, which took its time.
    assert_eq!(hosted.claim(Some(("a", 2)), true), Claim::Busy);
    hosted.ui.entrance.release(again);
    assert_eq!(hosted.claim(Some(("a", 2)), false), Claim::Busy);
    let back = number(hosted.claim(Some(("a", 4)), false));
    assert!(back > again);
    let other = number(hosted.claim(Some(("b", 1)), true));
    // Who lost it to someone does not take it back by a connection made again.
    assert_eq!(hosted.claim(Some(("a", 5)), true), Claim::Busy);
    assert!(first < again && again < other);
    // The first connection ends late, and takes nothing from the last.
    hosted.ui.entrance.release(first);
    assert!(hosted.ui.entrance.attached());
    assert!(!hosted.ui.entrance.close(false));
    hosted.ui.entrance.release(other);
    assert!(hosted.ui.entrance.close(false));
    assert_eq!(hosted.claim(Some(("b", 2)), true), Claim::Closed);
}

#[test]
fn a_session_without_a_terminal_rests_once_nothing_waits() {
    let hosted = Hosted::new(true);
    assert_eq!(hosted.next(), Request::Resting(true));
    let terminal = hosted.terminal();
    assert_eq!(hosted.next(), Request::Resting(false));
    terminal.shows("/ commands ·");
    terminal.enter("go");
    assert_eq!(hosted.next(), Request::Say("go".into()));
    hosted.ui.send(Event::TurnStarted);
    hosted.ui.send(Event::Heard("go".into()));
    terminal.up(Up::Gone);
    hosted.ui.entrance.release(terminal.number);
    hosted.ui.send(Event::Answer("the answer".into()));
    let unread = vec![];
    let end = End::Done;
    hosted.ui.send(Event::TurnEnded { end, unread });
    // Nobody looks, so the person is called first.
    assert_eq!(hosted.next(), Request::Alert(crate::Alert::Finished));
    assert_eq!(hosted.next(), Request::Resting(true));
    // Another terminal has the last turn on its screen again.
    let terminal = hosted.terminal();
    terminal.until(|down| {
        matches!(down, Down::Frame { text, .. } if text.contains("go") && text.contains("the answer"))
    });
}

#[test]
fn an_ordinary_session_goes_with_its_terminal() {
    let hosted = Hosted::new(false);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    let detach = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    terminal.up(Up::Key(detach));
    terminal.shows("only a session started with --detachable");
    terminal.up(Up::Gone);
    assert_eq!(hosted.next(), Request::Lost);
}

#[test]
fn what_was_said_last_is_heard_before_the_end() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    terminal.enter("wait");
    terminal.enter("/quit");
    assert_eq!(hosted.heard(), Request::Say("wait".into()));
    assert_eq!(hosted.heard(), Request::Quit);
    terminal.until(|down| matches!(down, Down::Leave { farewell: Some(_) }));
    hosted.ui.finish().over(3, Some("why".into()));
    let (code, error) = (3, Some("why".into()));
    terminal.until(|down| {
        *down
            == Down::Over {
                code,
                error: error.clone(),
            }
    });
}

/// The other end of a terminal's connection to `hosted`, which has its place.
#[cfg(unix)]
fn connected(hosted: &Hosted) -> std::os::unix::net::UnixStream {
    let Claim::Yes(number) = hosted.claim(None, true) else {
        panic!("no place");
    };
    let (mine, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    mine.set_read_timeout(Some(SOON)).unwrap();
    hosted.ui.entrance.attach(theirs, number, None).unwrap();
    mine
}

#[cfg(unix)]
fn hears(stream: &mut std::os::unix::net::UnixStream, last: impl Fn(&Down) -> bool) {
    while !last(&crate::wire::receive(stream).unwrap()) {}
}

#[cfg(unix)]
#[test]
fn a_terminal_let_in_as_the_session_ends_hears_how() {
    let hosted = Hosted::new(true);
    let over = |down: &Down| matches!(down, Down::Over { code: 3, .. });
    // One that has not said that it is ready, and one that has the place and no connection yet.
    let mut early = connected(&hosted);
    let Claim::Yes(number) = hosted.claim(None, true) else {
        panic!("no place");
    };
    let entrance = hosted.ui.entrance();
    hosted.ui.finish().over(3, None);
    hears(&mut early, over);
    drop(early);
    let (mut late, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    assert!(entrance.occupied());
    entrance.attach(theirs, number, None).unwrap();
    hears(&mut late, over);
    drop(late);
    let deadline = Instant::now() + SOON;
    while entrance.occupied() {
        assert!(
            Instant::now() < deadline,
            "it waits for terminals that left"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn a_terminal_that_leaves_slowly_is_waited_for() {
    let hosted = Hosted::new(true);
    let entrance = hosted.ui.entrance();
    let mut slow = connected(&hosted);
    let own = hosted.comes(true);
    own.here();
    own.shows("/ commands ·");
    // It lost its place, and has not read that yet: the session can end, but not its process.
    entrance.release(own.number);
    assert!(!entrance.attached() && entrance.occupied());
    entrance.over(Down::Over {
        code: 0,
        error: None,
    });
    hears(&mut slow, |down| matches!(down, Down::Over { .. }));
}

#[test]
fn two_visitors_prompts_are_kept_apart() {
    let hosted = Hosted::new(true);
    let first = hosted.comes(false);
    let second = hosted.comes(true);
    // The earlier one's is passed on later.
    for (of, text) in [(&second, "mine"), (&first, "late")] {
        let prompt = Input::Prompt(of.number, text.into());
        of.inbox.send(prompt).unwrap();
    }
    first.here();
    second.here();
    assert_eq!(hosted.heard(), Request::Say("mine".into()));
}

#[test]
fn a_session_whose_first_terminal_never_came_goes_on_for_another() {
    let hosted = Hosted::new(true);
    let first = hosted.comes(false);
    let _second = hosted.comes(true);
    assert!(!hosted.ui.entrance.give_up(first.number));
    assert!(!hosted.ui.entrance.closed());
    let hosted = Hosted::new(true);
    let first = hosted.comes(false);
    assert!(hosted.ui.entrance.give_up(first.number));
    assert_eq!(hosted.claim(None, false), Claim::Closed);
}

fn control(c: char) -> Up {
    Up::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

#[test]
fn what_comes_back_while_the_editor_is_open_is_kept() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    terminal.enter("first");
    assert_eq!(hosted.heard(), Request::Say("first".into()));
    hosted.ui.send(Event::TurnStarted);
    "kept".chars().for_each(|c| terminal.key(c));
    let tab = KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE);
    terminal.up(Up::Key(tab));
    "draft".chars().for_each(|c| terminal.key(c));
    terminal.up(control('g'));
    // Typed before the editor had the terminal: for the draft as it is after that.
    terminal.enter("!");
    terminal.until(|down| *down == Down::Editor("draft".into()));
    let (end, unread) = (End::Failed, vec!["unread".into()]);
    hosted.ui.send(Event::TurnEnded { end, unread });
    let (text, size) = ("edited\n".into(), (80, 30));
    terminal.up(Up::Edited { text, size });
    let said = "unread\nkept\nedited!";
    loop {
        match hosted.next() {
            Request::Say(text) => break assert_eq!(text, said),
            Request::Alert(_) | Request::Resting(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_draft_outlasts_the_terminal_whose_editor_has_it() {
    let hosted = Hosted::new(true);
    let old = hosted.terminal();
    old.shows("/ commands ·");
    "draft".chars().for_each(|c| old.key(c));
    old.up(control('g'));
    old.until(|down| matches!(down, Down::Editor(_)));
    let new = hosted.comes(true);
    new.here();
    new.shows("draft");
    let (text, size) = ("written in the old one".into(), (80, 30));
    old.up(Up::Edited { text, size });
    new.shows("written in the old one");
}

#[test]
fn a_draft_outlasts_every_terminal_that_comes_meanwhile() {
    let hosted = Hosted::new(true);
    let old = hosted.terminal();
    old.shows("/ commands ·");
    "draft".chars().for_each(|c| old.key(c));
    old.up(control('g'));
    old.until(|down| matches!(down, Down::Editor(_)));
    for _ in 0..2 {
        let next = hosted.comes(true);
        next.here();
        next.shows("draft");
    }
    let last = hosted.comes(true);
    last.here();
    last.shows("draft");
    let (text, size) = ("written in the old one".into(), (80, 30));
    old.up(Up::Edited { text, size });
    last.shows("written in the old one");
}

#[test]
fn what_two_editors_wrote_is_kept() {
    let hosted = Hosted::new(true);
    let first = hosted.terminal();
    first.shows("/ commands ·");
    "draft".chars().for_each(|c| first.key(c));
    first.up(control('g'));
    first.until(|down| matches!(down, Down::Editor(_)));
    let second = hosted.comes(true);
    second.here();
    second.shows("draft");
    second.up(control('g'));
    second.until(|down| matches!(down, Down::Editor(_)));
    let third = hosted.comes(true);
    third.here();
    third.shows("draft");
    for (terminal, text) in [(&first, "from the first"), (&second, "from the second")] {
        let (text, size) = (text.into(), (80, 30));
        terminal.up(Up::Edited { text, size });
    }
    third
        .until(|down| matches!(down, Down::Frame { text, .. } if text.contains("from the second")));
    third.enter("");
    let Request::Say(said) = hosted.heard() else {
        panic!("nothing was said");
    };
    assert!(
        said.contains("from the first") && said.contains("from the second"),
        "{said}"
    );
}

#[test]
fn a_visitor_sees_what_happened_before_their_prompt() {
    let hosted = Hosted::new(true);
    let first = hosted.terminal();
    first.shows("/ commands ·");
    first.enter("go");
    assert_eq!(hosted.heard(), Request::Say("go".into()));
    hosted.ui.send(Event::TurnStarted);
    first.up(Up::Gone);
    hosted.ui.entrance.release(first.number);
    hosted.ui.send(Event::Error {
        text: "no such luck".into(),
        cause: Default::default(),
    });
    let (end, unread) = (End::Failed, vec![]);
    hosted.ui.send(Event::TurnEnded { end, unread });
    let second = hosted.comes(false);
    let prompt = Input::Prompt(second.number, "again".into());
    second.inbox.send(prompt).unwrap();
    second.here();
    second.until(|down| {
        matches!(down, Down::Frame { text, .. }
            if text.contains("no such luck") && text.contains("again"))
    });
}

#[test]
fn whole_messages_are_shown_again() {
    let hosted = Hosted::new(true);
    let first = hosted.terminal();
    first.shows("/ commands ·");
    // Each answer is printed in many pieces.
    for turn in 1..=8 {
        hosted.ui.send(Event::TurnStarted);
        first.enter(&format!("question {turn}"));
        let answer: Vec<String> = (1..=30).map(|n| format!("part {turn}-{n}.")).collect();
        for part in &answer {
            hosted.ui.send(Event::Text(format!("{part}\n\n")));
        }
        hosted.ui.send(Event::Answer(answer.join("\n\n")));
        let end = End::Done;
        hosted.ui.send(Event::TurnEnded {
            end,
            unread: vec![],
        });
        first.shows(&format!("part {turn}-30."));
    }
    first.up(Up::Gone);
    hosted.ui.entrance.release(first.number);
    let second = hosted.terminal();
    let Down::Frame { text, .. } = second
        .until(|down| matches!(down, Down::Frame { text, .. } if text.contains("part 8-30.")))
    else {
        panic!("no frame");
    };
    // Twelve messages before the last turn.
    let whole = |turn: usize| {
        text.contains(&format!("part {turn}-1.")) && text.contains(&format!("part {turn}-30."))
    };
    assert!((3..=8).all(whole), "{text}");
}

#[test]
fn a_card_that_looks_like_the_last_one_takes_keys_too() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ask();
    // The frame that shows the first is on its way while another takes its place.
    let card = loop {
        let down = terminal.downs.recv_timeout(SOON).unwrap();
        if let Down::Frame { number, text } = down {
            if text.contains("Run this command?") {
                break number;
            }
            terminal.up(Up::Drawn(number));
        }
    };
    hosted.ui.send(Event::Withdrawn { id: 1 });
    hosted.ui.send(Event::Ask(Ask {
        id: 2,
        title: "Run this command?".into(),
        subject: Subject::Command("make".into()),
        facts: vec![],
        lasting: None,
    }));
    terminal.up(Up::Drawn(card));
    terminal.shows("enter choose");
    terminal.key('1');
    let answer = Request::Answer {
        id: 2,
        allow: true,
        lasting: false,
        why: None,
    };
    assert_eq!(hosted.heard(), answer);
}

#[test]
fn a_card_waits_to_be_seen_again_after_the_shell_had_the_terminal() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ask();
    terminal.shows("enter choose");
    let suspend = KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL);
    terminal.up(Up::Key(suspend));
    terminal.until(|down| *down == Down::Suspend);
    std::thread::sleep(Duration::from_millis(700));
    // Pressed for the shell, and read once the terminal is Skel's again.
    terminal.up(Up::Back { size: (80, 30) });
    terminal.key('1');
    terminal.shows("Run this command?");
    terminal.shows("enter choose");
    assert_eq!(hosted.sent(), None);
    terminal.key('1');
    assert!(matches!(
        hosted.heard(),
        Request::Answer { allow: true, .. }
    ));
}

#[test]
fn a_file_is_written_by_a_terminal_that_knows_how() {
    let hosted = Hosted::new(true);
    let terminal = hosted.terminal();
    terminal.shows("/ commands ·");
    hosted.ui.send(Event::Answer("**So.**".into()));
    terminal.enter("/copy notes/out.md");
    let write = terminal.until(|down| matches!(down, Down::Write { .. }));
    let (text, to) = ("**So.**".to_string(), "notes/out.md".to_string());
    assert_eq!(write, Down::Write { text, to });
    // What came of it is the terminal's to say, and is shown as text.
    terminal.up(Up::Copied(
        "wrote the last answer to ~/a\u{1b}]52;c;eA==\u{7}.md, 7 characters".into(),
    ));
    terminal.shows("✓ wrote the last answer to ~/a\\u{1b}]52;c;eA==\\u{7}.md, 7 characters");
    terminal.enter("/copy notes/out.md");
    terminal.until(|down| matches!(down, Down::Write { .. }));
    terminal.up(Up::Copied("not written: ~/out.md already exists".into()));
    terminal.shows("not written: ~/out.md already exists");
}

/// A Skel from before `/copy FILE` would end at the message, and its person would be told that
/// the session's process is gone.
#[test]
fn a_terminal_from_before_files_is_not_sent_one() {
    let hosted = Hosted::new(true);
    let terminal = hosted.comes(false);
    terminal.here_as(false);
    terminal.shows("/ commands ·");
    hosted.ui.send(Event::Answer("So.".into()));
    terminal.enter("/copy out.md");
    let mut sent = vec![];
    terminal.until(|down| {
        sent.push(matches!(down, Down::Write { .. }));
        matches!(down, Down::Frame { text, .. }
            if text.contains("not written: the Skel in this terminal is too old for /copy FILE"))
    });
    assert!(!sent.contains(&true));
    // What was typed is back to be changed, and Ctrl+U takes it away.
    terminal.up(Up::Key(KeyEvent::new(
        KeyCode::Char('u'),
        KeyModifiers::CONTROL,
    )));
    // It copies as before.
    terminal.enter("/copy");
    assert_eq!(
        terminal.until(|down| matches!(down, Down::Copy(_))),
        Down::Copy("So.".into())
    );
}
