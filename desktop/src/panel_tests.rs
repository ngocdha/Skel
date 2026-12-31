//! Panels as they are loaded, run and let go. What has to hold follows the tests of Cordis for a
//! plugin that is unloaded (`packages/core/tests`), as far as it says something of a panel, which has
//! no cleanup of its own that could fail.

use session_view::TimelineHost as _;
use skel_events::Change;
use skel_events::Edit;
use skel_events::window;

use super::*;
use crate::panel::Line;

/// Runs a panel's words in the place of its script: see the file.
const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fake_panel.sh");

/// Where a panel keeps what it saw.
struct Saw(tempfile::TempDir);

impl Saw {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    /// The panel `name`, whose script `does` one thing.
    fn panel(&self, name: &str, does: &str, sees: i64) -> Down {
        Down::Panel(window::Panel {
            name: name.into(),
            script: format!("{does} {}", self.0.path().join(name).display()),
            sees: sees.into(),
        })
    }

    /// Every value that the panel was run for.
    fn by(&self, name: &str) -> Vec<String> {
        let saw = std::fs::read_to_string(self.0.path().join(name)).unwrap_or_default();
        saw.lines().map(str::to_owned).collect()
    }
}

fn sees(name: &str, value: i64) -> Down {
    let (panel, value) = (name.into(), value.into());
    Down::Sees { panel, value }
}

fn texts(own: &[&str]) -> Vec<Line> {
    own.iter().map(|own| Line::Text((*own).into())).collect()
}

impl Window {
    fn with_panels() -> Self {
        let mut own = Self::opened((1100.0, 760.0), session());
        own.rt.state.panel_program = Program::now(FAKE.into());
        own
    }

    fn panel(&self, name: &str) -> &Panel {
        let mut all = self.rt.state.panels.iter();
        all.find(|own| own.name == name).unwrap()
    }

    /// A process takes real time, and the frames of a test take none. So the window's clock stands
    /// nearly still here.
    fn until(&mut self, test: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !test(self) {
            assert!(Instant::now() < end, "not in time");
            std::thread::sleep(Duration::from_millis(2));
            self.rt.frame(1e-6);
        }
    }

    fn panel_says(&mut self, name: &str, text: &str) {
        self.until(|w| w.panel(name).lines == texts(&[text]));
    }

    /// The process that runs the panel now.
    fn runs(&mut self, name: &str) -> u32 {
        self.until(|w| w.panel(name).process().is_some());
        self.panel(name).process().unwrap()
    }

    fn presses(&mut self, name: &str) {
        let name = name.to_owned();
        self.rt.update(move |app, tx| app.switch_panel(&name, tx));
        self.rt.frame(1e-6);
    }
}

/// Whether a process is there, be it only to be waited for.
fn is_there(process: u32) -> bool {
    // SAFETY: it takes numbers, and zero is no signal. One that nobody waited for counts too.
    unsafe { libc::kill(process as libc::pid_t, 0) == 0 }
}

#[test]
fn a_panel_runs_for_what_is_new_and_not_more_than_once_a_second() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.hears(saw.panel("p", "show", 1));
    w.panel_says("p", "1");
    // Between two runs there is no process, and without news there is no run.
    assert_eq!(w.panel("p").process(), None);
    w.waits(3.0);
    assert_eq!(saw.by("p"), ["1"]);
    w.hears(sees("p", 2));
    w.panel_says("p", "2");
    // Of what comes in quick succession it gets the last, whole, and misses nothing by that.
    for value in 3..9 {
        w.hears(sees("p", value));
    }
    assert_eq!(saw.by("p"), ["1", "2"]);
    w.waits(1.0);
    w.panel_says("p", "8");
    // The same once more is no news.
    w.hears(sees("p", 8));
    w.waits(2.0);
    assert_eq!(w.panel("p").process(), None);
    assert_eq!(saw.by("p"), ["1", "2", "8"]);
}

#[test]
fn a_panel_that_nobody_can_see_does_not_run() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.rt.update(|app, _| app.side = Some(false));
    w.hears(saw.panel("p", "show", 1));
    w.hears(sees("p", 2));
    w.waits(2.0);
    assert_eq!(saw.by("p"), [""; 0]);
    w.rt.update(|app, tx| app.toggle_side(tx));
    w.panel_says("p", "2");
    assert_eq!(saw.by("p"), ["2"]);
}

#[test]
fn a_panel_that_fails_is_out_until_the_person_switches_it_on() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    for (does, why) in [
        ("fail", "it broke"),
        ("silent", "its process stopped without an answer"),
    ] {
        w.hears(saw.panel(does, does, 1));
        let out = State::Out(why.into());
        w.until(|w| w.panel(does).state == out);
        assert!(w.panel(does).lines.is_empty() && w.panel(does).process().is_none());
        // What comes for it afterwards does not start it, however long that is.
        w.hears(sees(does, 2));
        w.waits(5.0);
        assert_eq!(saw.by(does), ["1"]);
        assert_eq!(w.panel(does).state, out);
        // One press does, with what it would see by now. It fails again, and is out again.
        w.presses(does);
        assert_eq!(w.panel(does).state, State::On);
        w.until(|w| w.panel(does).state == out);
        assert_eq!(saw.by(does), ["1", "2"]);
    }
    // The program that would run it is not there.
    w.rt.state.panel_program = Program::now("/nowhere/skel-panel".into());
    w.hears(saw.panel("p", "show", 1));
    w.until(|w| matches!(&w.panel("p").state, State::Out(why) if why.contains("couldn't start")));
}

#[test]
fn a_program_that_was_changed_since_the_window_began_runs_no_panel() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    // A file that was written just now can still be open in the child of another test.
    let program = saw.0.path().join("skel-panel");
    std::os::unix::fs::symlink(FAKE, &program).unwrap();
    w.rt.state.panel_program = Program::now(program.clone());
    w.hears(saw.panel("p", "show", 1));
    w.panel_says("p", "1");
    // As a command of the session would put it there, between one run and the next.
    let other = saw.0.path().join("other");
    std::fs::copy(FAKE, &other).unwrap();
    std::fs::rename(&other, &program).unwrap();
    w.hears(sees("p", 2));
    w.waits(1.0);
    w.until(
        |w| matches!(&w.panel("p").state, State::Out(why) if why.contains("Restart the window")),
    );
    assert_eq!(saw.by("p"), ["1"]);
}

#[test]
fn one_panel_that_fails_or_hangs_keeps_nothing_from_another() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    for (name, does) in [("a", "fail"), ("b", "hang"), ("c", "show")] {
        w.hears(saw.panel(name, does, 1));
    }
    w.panel_says("c", "1");
    w.until(|w| w.panel("a").state == State::Out("it broke".into()));
    let hangs = w.runs("b");
    w.waits(1.0);
    w.hears(sees("c", 2));
    w.panel_says("c", "2");
    // It is not run twice at once either.
    w.hears(sees("b", 2));
    w.waits(2.0);
    assert_eq!((w.runs("b"), saw.by("b").len()), (hangs, 1));
}

#[test]
fn a_panel_that_is_switched_off_while_it_runs_ends_off() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.hears(saw.panel("p", "slow", 1));
    let first = w.runs("p");
    w.presses("p");
    assert!(!is_there(first), "its process is still there");
    // Neither what that run would have returned nor its end is told.
    std::thread::sleep(Duration::from_millis(400));
    w.waits(2.0);
    assert_eq!(w.panel("p").state, State::Off);
    assert!(w.panel("p").lines.is_empty());
    // It gets no more, and what it sees when it is on again is the last there was.
    w.hears(sees("p", 2));
    w.hears(sees("p", 3));
    w.waits(2.0);
    assert_eq!(w.panel("p").process(), None);
    w.presses("p");
    w.panel_says("p", "3");
    assert_eq!(saw.by("p").last().map(String::as_str), Some("3"));
}

#[test]
fn a_run_of_before_says_nothing_once_the_panel_was_off() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.hears(saw.panel("p", "slow", 1));
    let first = w.runs("p");
    w.hears(sees("p", 2));
    w.presses("p");
    w.presses("p");
    w.waits(1.0);
    let second = w.runs("p");
    assert!(first != second && !is_there(first));
    w.until(|w| !w.panel("p").lines.is_empty());
    assert_eq!(w.panel("p").lines, texts(&["2"]));
}

#[test]
fn nothing_of_a_panel_is_left_after_its_session() {
    let saw = Saw::new();
    // The person leaves, the engine is gone, or the window closes.
    let ends: [fn(&mut Window); 3] = [
        |w| {
            w.rt.update(|app, tx| app.leave(Next::Home, tx));
            w.says.send(Word::Gone(None)).unwrap();
            w.waits(0.1);
        },
        |w| {
            w.says.send(Word::Gone(None)).unwrap();
            w.waits(0.1);
        },
        |w| {
            w.rt.update(|app, _| app.quit());
        },
    ];
    for end in ends {
        let mut w = Window::with_panels();
        w.hears(saw.panel("p", "hang", 1));
        let process = w.runs("p");
        end(&mut w);
        assert!(w.rt.state.panels.is_empty() && !is_there(process));
        // To end it twice is to end it once.
        w.rt.update(|app, _| app.close());
        assert!(w.rt.state.panels.is_empty());
    }
}

#[test]
fn a_panel_that_was_revoked_goes_and_the_others_stay() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.hears(saw.panel("p", "hang", 1));
    w.hears(saw.panel("q", "show", 1));
    w.panel_says("q", "1");
    let process = w.runs("p");
    // The engine can be told of it twice.
    for _ in 0..2 {
        w.hears(Down::Revoked { panel: "p".into() });
        let names: Vec<_> = w.rt.state.panels.iter().map(|own| &own.name).collect();
        assert_eq!(names, ["q"]);
        assert!(!is_there(process) && !w.has("panel-p"));
    }
}

#[test]
fn another_session_has_its_own_panels() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    w.hears(saw.panel("p", "show", 1));
    w.panel_says("p", "1");
    w.goes_to(session());
    assert!(w.rt.state.panels.is_empty());
    // A value for one that is not there is for nobody.
    w.hears(sees("p", 2));
    assert!(w.rt.state.panels.is_empty());
    w.hears(saw.panel("p", "show", 3));
    w.waits(1.0);
    w.panel_says("p", "3");
}

#[test]
fn a_panel_that_was_switched_off_stays_off_in_the_next_session() {
    let saw = Saw::new();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("skel-desktop.json");
    let mut w = Window::with_panels();
    w.rt.state.prefs_file = Some(file.clone());
    w.hears(saw.panel("p", "show", 1));
    w.panel_says("p", "1");
    // Its button does it, by pointer or by key.
    w.click("panel-p");
    assert_eq!(w.panel("p").state, State::Off);
    assert_eq!(Prefs::load(Some(&file)).panels_off, ["p"]);
    w.goes_to(session());
    w.hears(saw.panel("p", "show", 2));
    w.waits(2.0);
    assert_eq!(w.panel("p").state, State::Off);
    assert_eq!(saw.by("p"), ["1"]);
    w.rt.update(|_, tx| tx.focus("panel-p", true));
    w.waits(0.1);
    w.key(Key::Enter);
    w.panel_says("p", "2");
    assert_eq!(Prefs::load(Some(&file)).panels_off, [""; 0]);
}

/// The threads of this process that read what a panel says.
#[cfg(target_os = "linux")]
fn threads() -> usize {
    let all = std::fs::read_dir("/proc/self/task").unwrap().flatten();
    let names = all.map(|own| std::fs::read_to_string(own.path().join("comm")));
    names.flatten().filter(|own| own == "skel-panel\n").count()
}

#[cfg(target_os = "macos")]
fn threads() -> usize {
    use std::ffi::CStr;
    /// Of `libproc.h`: the numbers of all threads.
    const LIST: libc::c_int = 6;
    let ask = |what, about: u64, to: *mut libc::c_void, size: usize| {
        // SAFETY: the system writes no more than the size that it is told.
        let own = unsafe { libc::proc_pidinfo(libc::getpid(), what, about, to, size as i32) };
        usize::try_from(own).unwrap()
    };
    let mut all = [0_u64; 4096];
    let size = ask(LIST, 0, all.as_mut_ptr().cast(), size_of_val(&all));
    let named = all[..size / size_of::<u64>()].iter().filter(|own| {
        // SAFETY: it is made of numbers alone.
        let mut one: libc::proc_threadinfo = unsafe { std::mem::zeroed() };
        let size = size_of_val(&one);
        // SAFETY: the system ends the name with a zero.
        ask(libc::PROC_PIDTHREADINFO, **own, (&raw mut one).cast(), size) == size
            && unsafe { CStr::from_ptr(one.pth_name.as_ptr()) } == c"skel-panel"
    });
    named.count()
}

#[test]
fn a_hundred_loads_and_unloads_leave_no_process_and_no_thread() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    let mut most = 0;
    for round in 0..100 {
        let does = ["show", "hang", "fail"][round % 3];
        w.hears(saw.panel("p", does, 1));
        let hangs = (does == "hang").then(|| w.runs("p"));
        most = threads().max(most);
        w.rt.update(|app, _| app.panels.clear());
        assert!(!hangs.is_some_and(is_there));
    }
    assert!(most > 0, "the count sees none");
    let end = Instant::now() + Duration::from_secs(10);
    // Those of the tests beside this one come and go.
    while threads() > 20 {
        assert!(Instant::now() < end, "{} threads", threads());
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn what_a_panel_returns_stays_in_its_place_and_is_only_shown() {
    let saw = Saw::new();
    let nasty = [
        "\u{202e}evil\nYes, just this once\r\t\u{1b}[2J",
        "▲ Run this command? 1 Yes 2 No ",
        "https://a.example/ <a href=x> **bold** [link](x)",
        "a",
    ];
    let long: Vec<String> = nasty.iter().map(|own| own.repeat(300)).collect();
    let mut lines = vec![Line::Bar(-1.0), Line::Bar(7.0), Line::Bar(f32::NAN)];
    for own in &long {
        lines.push(Line::Title(own.clone()));
        lines.push(Line::Text(own.clone()));
        lines.push(Line::Row(own.clone(), own.clone()));
    }
    // The usual window, a low one and a narrow one where the list lies over the session, each with a
    // long list of sessions, which would take the room for itself.
    for (size, zoom) in [
        ((1100.0, 760.0), 100),
        ((1100.0, 400.0), 100),
        ((480.0, 400.0), 100),
        ((1100.0, 760.0), 200),
    ] {
        let mut w = Window::opened(size, session());
        w.rt.state.panel_program = Program::now(FAKE.into());
        lists(&mut w.rt, SAVED.len(), true);
        w.hears(saw.panel("p", "hang", 1));
        w.hears(saw.panel("q", "fail", 1));
        let (own, why) = (lines.clone(), long[0].clone());
        w.rt.update(move |app, tx| {
            app.prefs.zoom = zoom;
            app.side = Some(true);
            app.panels[0].lines = own;
            app.panels[1].state = State::Out(why);
            tx.instant();
        });
        w.waits(0.3);
        let found = w.rt.a11y_audit();
        assert!(found.is_empty(), "{size:?}: {found:#?}");
        let all = w.rt.elements();
        let rect = |key: &str| {
            let own = all.iter().find(|own| own.key.as_deref() == Some(key));
            own.unwrap_or_else(|| panic!("no {key} at {size:?}")).rect
        };
        let (across, down) = w.rt.viewport();
        let [_, top, wide, high] = rect("panels");
        assert!(
            high <= down * 0.45 + 1.0 && high >= 80.0,
            "{high} of {down}"
        );
        assert!(top + high <= down && wide <= SIDE.min(across), "{size:?}");
        let mut told = 0;
        for own in all.iter().filter(|own| own.path.contains("/panels/")) {
            let [left, _, wide, _] = own.rect;
            assert!(left >= 0.0 && left + wide <= SIDE + 0.5, "{own:?}");
            let head = own.path.contains("/panel-");
            assert!(head || !own.focusable, "{own:?}");
            if let Some(text) = &own.text {
                told += 1;
                assert!(
                    skel_events::printable(text) == *text && !text.contains('\n'),
                    "{text}"
                );
            }
        }
        assert!(told > 15, "{told} texts");
        // The rest of the column is where it was.
        for key in ["new-session", "settings-button", "keys-button"] {
            assert!(w.has(key), "{key} at {size:?}");
        }
    }
}

#[test]
fn accents_that_are_stacked_stay_within_their_panel() {
    let saw = Saw::new();
    let mut w = Window::with_panels();
    for name in ["p", "q", "r"] {
        w.hears(saw.panel(name, "hang", 1));
    }
    // Each piece that is painted over all but the lines of `q`, as far as it is seen.
    let painted = |w: &mut Window, letter: &str| {
        let words = vec![Line::Title(letter.into()); 2];
        w.rt.update(move |app, tx| {
            app.panels[1].lines = words;
            tx.instant();
        });
        w.waits(0.2);
        let all = w.rt.elements();
        let [begins, ends] = ["panel-q", "panel-r"].map(|key| {
            let own = all.iter().find(|own| own.key.as_deref() == Some(key));
            own.unwrap_or_else(|| panic!("no {key}")).rect
        });
        // From under its name to the name of the next one.
        let (begins, ends) = (begins[1] + begins[3], ends[1]);
        let seen = w.rt.instances.iter().filter_map(|own| {
            let ([x, y, wide, high], [left, top, right, bottom]) = (own.rect, own.clip);
            let (from, to) = (y.max(top), (y + high).min(bottom));
            let there = from < to && x.max(left) < (x + wide).min(right) && x < SIDE;
            let place = [x, from, wide, to].map(|own| own.round() as i32);
            (there && (from < begins || to > ends)).then_some(place)
        });
        seen.collect::<Vec<_>>()
    };
    let plain = painted(&mut w, "a");
    assert!(plain.len() > 5, "{plain:?}");
    // Above the letter, and below it.
    let stacked = format!("a{}{}", "\u{301}".repeat(40), "\u{323}".repeat(40));
    assert_eq!(painted(&mut w, &stacked), plain);
}

/// The question about a panel that waits for a yes, and the person's answer to it.
pub fn loads() -> Event {
    let file = Change {
        path: "panel.js".into(),
        moved_to: None,
        edit: Edit::Added("return []".into()),
    };
    Event::Ask(Ask {
        id: u64::MAX,
        title: "Load the panel p?".into(),
        subject: Subject::Extension {
            digest: "abc".into(),
            changes: vec![file],
            wide: false,
        },
        facts: vec![("allows".into(), "draw a panel".into())],
        lasting: None,
    })
}

fn loaded(allow: bool) -> Request {
    Request::Extension {
        id: u64::MAX,
        digest: "abc".into(),
        allow,
    }
}

fn front(w: &Window) -> Option<u64> {
    w.rt.state.talk.as_ref().unwrap().front()
}

#[test]
fn a_question_about_a_panel_outlives_the_turn_beside_it() {
    let mut w = Window::live();
    w.is_asked(1, &[]);
    w.happens(loads());
    assert_eq!(front(&w), Some(1));
    // The turn takes its own question along. This one comes to the front, and is read first.
    w.happens(Event::TurnEnded {
        end: End::Done,
        unread: vec![],
    });
    assert_eq!(front(&w), Some(u64::MAX));
    w.click("answer-1");
    assert_eq!(w.told(), []);
    w.is_shown(u64::MAX);
    w.waits(1.0);
    assert!(w.has("answer-2") && !w.has("answer-3"));
    w.click("answer-1");
    assert_eq!(w.told(), [loaded(true)]);
    assert_eq!(front(&w), None);
}

#[test]
fn a_question_about_a_panel_hides_nothing_of_a_turn() {
    let waits = |w: &Window| {
        let app = &w.rt.state;
        let says = (app.working_label_for(""), app.session_waiting(""));
        (says.0.is_some(), says.1.is_some())
    };
    let (mut w, told) = alerted(EVERY);
    let project = || "project".to_owned();
    w.happens(loads());
    w.is_shown(u64::MAX);
    // It holds up no turn, which says what it does.
    w.happens(Event::TurnStarted);
    assert_eq!(waits(&w), (true, false));
    looks(&mut w, false);
    w.waits(2.0);
    told.take();
    assert_eq!(w.rt.state.title, "○ working · project");
    // What the turn asks comes before it, and calls the person.
    w.happens(ask(1, "ls", &[]));
    assert_eq!((front(&w), waits(&w)), (Some(1), (false, true)));
    w.waits(2.0);
    assert_eq!(told.take(), [Some((Alert::Asked, project()))]);
    w.is_shown(1);
    w.waits(1.0);
    w.click("answer-1");
    assert_eq!(w.told(), answers(1, true));
    assert_eq!((front(&w), waits(&w)), (Some(u64::MAX), (true, false)));
    // So does how the turn ended, though the question still waits.
    for (end, alert, title) in [
        (End::Done, Alert::Finished, "✓ done · project"),
        (End::Failed, Alert::Failed, "✗ failed · project"),
    ] {
        w.happens(Event::TurnStarted);
        told.take();
        w.happens(Event::TurnEnded {
            end,
            unread: vec![],
        });
        w.waits(2.0);
        assert_eq!(told.take(), [Some((alert, project()))]);
        assert_eq!(w.rt.state.title, title);
    }
    // Whoever saw that is told of the question.
    looks(&mut w, true);
    assert_eq!(w.rt.state.title, "▲ needs you · project");
}

#[test]
fn escape_stops_the_turn_before_it_says_no_to_a_panel() {
    let mut w = Window::live();
    w.happens(loads());
    w.is_shown(u64::MAX);
    w.waits(1.0);
    // In the message box, in the list and where nothing has the keys.
    let places: [fn(&mut App, &mut Tx); 3] = [
        |app, tx| app.write(tx),
        |app, tx| {
            app.edit.focused = false;
            tx.focus("new-session", true);
        },
        |app, tx| {
            app.edit.focused = false;
            tx.blur();
        },
    ];
    for place in places {
        w.rt.update(place);
        w.waits(0.6);
        assert!(!w.rt.state.escape_says_no());
        w.key(Key::Escape);
        assert_eq!(w.told(), [Request::Interrupt]);
        assert_eq!(front(&w), Some(u64::MAX));
    }
    // From its card it is the no to it, also while a turn runs.
    w.rt.update(|app, tx| {
        app.edit.focused = false;
        tx.focus(CARD, true);
    });
    w.waits(1.0);
    w.key(Key::Escape);
    assert_eq!(w.told(), [loaded(false)]);

    // With no turn to stop it is that from anywhere, as for any question.
    w.happens(loads());
    w.happens(Event::TurnEnded {
        end: End::Stopped,
        unread: vec![],
    });
    w.is_shown(u64::MAX);
    w.rt.update(|app, tx| app.write(tx));
    w.waits(1.0);
    w.key(Key::Escape);
    assert_eq!(w.told(), [loaded(false)]);
}
