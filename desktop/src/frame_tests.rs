//! What a frame costs on the processor in the sessions that once took too long, and that the cards of
//! a large change are folded. The times are not looked at beside other tests, but by themselves:
//!
//!     cargo test --locked frame_times -- --ignored --nocapture
//!
//! Machines differ, so each time is held against the one of a short session on the same machine. The
//! limits lie between what it takes now, up to 14 times that, and what it took before the cards were
//! folded and each change was read once, from 29 times on.

use skel_events::Change;
use skel_events::Edit;
use skel_events::Finish;
use skel_events::Tool;
use skel_events::window::Compared;

use super::*;

/// The lines of each file here: more than the 64 up to which the view builds all of them.
const LINES_EACH: usize = 100;

fn change(at: usize) -> Change {
    let lines = (0..LINES_EACH).map(|line| format!("let value_{line} = {at};\n"));
    Change {
        path: format!("/src/file_{at}.rs").into(),
        moved_to: None,
        edit: Edit::Added(lines.collect()),
    }
}

/// A patch of these files, from its beginning to its end.
fn patch(files: std::ops::Range<usize>) -> [Event; 2] {
    let id = format!("patch-{}", files.start);
    let tool = Tool::Patch {
        changes: files.map(change).collect(),
    };
    [
        Event::Started {
            id: id.clone(),
            tool,
        },
        Event::Finished {
            id,
            finish: Finish::Patched,
        },
    ]
}

impl Window {
    /// One with a turn that runs, and every step shown.
    fn unfolded() -> Self {
        let mut own = Self::live();
        own.rt.update(|app, _| app.unfolded = true);
        own
    }

    /// All of these within one frame.
    fn says(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            self.says.send(Word::Says(Down::Event(event))).unwrap();
        }
    }

    /// The milliseconds of this thread that a frame takes.
    fn frame(&mut self) -> f64 {
        let before = on_the_processor();
        self.rt.frame(1.0 / 60.0);
        on_the_processor() - before
    }

    /// The middle one of the frames in which something comes.
    fn frames(&mut self, coming: impl Iterator<Item = Vec<Event>>) -> f64 {
        let coming = coming.map(|own| own.into_iter().map(Down::Event).collect());
        self.frames_of(coming)
    }

    fn frames_of(&mut self, coming: impl Iterator<Item = Vec<Down>>) -> f64 {
        let mut times = vec![];
        for downs in coming {
            for own in downs {
                self.says.send(Word::Says(own)).unwrap();
            }
            times.push(self.frame());
            // It draws on for a while, which is not what is measured.
            self.waits(0.05);
        }
        times.sort_by(f64::total_cmp);
        times[times.len() / 2]
    }

    /// The same with what differs, each time all of it.
    fn compares_often(&mut self, coming: impl Iterator<Item = Vec<Change>>) -> f64 {
        self.waits(0.5);
        self.frames_of(coming.map(|changes| vec![compared(changes)]))
    }

    /// The same while the model writes.
    fn writes(&mut self) -> f64 {
        self.waits(1.0);
        self.frames((0..60).map(|at| vec![Event::Thinking(format!("word {at} "))]))
    }

    /// Whether any line of the files above is drawn.
    fn has_lines(&self) -> bool {
        self.rt.accessibility_json().to_string().contains("value_")
    }
}

fn compared(changes: Vec<Change>) -> Down {
    Down::Compared(Compared {
        changes,
        ..Compared::default()
    })
}

/// The time that this thread had a processor, in milliseconds. What else runs there does not count.
fn on_the_processor() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: it writes the time into what it is given.
    let failed = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(failed, 0);
    time.tv_sec as f64 * 1e3 + time.tv_nsec as f64 / 1e6
}

#[test]
fn the_cards_of_a_large_change_come_folded_and_open() {
    let mut few = Window::unfolded();
    few.says(patch(0..2));
    few.waits(1.0);
    assert!(few.has_lines());
    let mut many = Window::unfolded();
    many.says(patch(0..30));
    many.waits(1.0);
    assert!(!many.has_lines());
    // The last of them is in sight, and a click opens it.
    many.click("head/file-patch-0-29");
    many.waits(1.0);
    assert!(many.has_lines());
}

#[test]
fn a_large_change_of_a_session_aside_is_folded_when_it_comes_back() {
    let mut own = Window::unfolded();
    own.happens(Event::Heard("change all".into()));
    own.click("new-session");
    own.says(patch(0..30));
    own.waits(0.1);
    own.click("saved-t");
    own.waits(1.0);
    assert!(own.has("head/file-patch-0-29") && !own.has_lines());
    // It stays so, and so does one that the person opened.
    own.click("head/file-patch-0-29");
    own.waits(1.0);
    assert!(own.has_lines());
    own.click("new-session");
    own.click("saved-t");
    own.waits(1.0);
    assert!(own.has_lines());
    // The button that goes to what is new lies over the middle of the first head.
    own.rt
        .update(|app, tx| app.talk.as_mut().unwrap().news.clear(tx));
    own.waits(0.1);
    own.click("head/file-patch-0-29");
    own.waits(1.0);
    assert!(!own.has_lines());
}

#[test]
#[ignore = "it measures time, which takes a machine that does little else"]
fn frame_times() {
    let mut short = Window::unfolded();
    short.says(patch(0..1));
    let base = short.writes();

    let mut one_patch = Window::unfolded();
    one_patch.says(patch(0..300));

    let mut many_patches = Window::unfolded();
    many_patches.says((0..300).flat_map(|at| patch(at..at + 1)));

    let mut folded = Window::live();
    folded.says(patch(0..300));

    let mut long = Window::unfolded();
    for at in 0..300 {
        long.says(patch(at..at + 1));
        long.says([Event::Text(format!("That was file {at}."))]);
        long.waits(0.02);
    }

    let mut listed = Window::unfolded();
    listed.says(patch(0..1));
    let saved = |at: usize| Listed {
        id: at.to_string(),
        asked: format!("What was asked first in session {at}"),
        profile: Some("p".into()),
        folder: format!("/work/project-{}", at % 20).into(),
        ..Listed::default()
    };
    let sessions = (0..LISTED).map(saved).collect();
    listed.rt.update(move |app, _| {
        app.known = Known::Is(Home {
            sessions,
            ..Home::default()
        });
    });

    let mut panel = Window::unfolded();
    panel.says(patch(0..100));
    panel.waits(0.1);
    panel.rt.update(|app, tx| app.toggle_changes(tx));
    panel.waits(1.0);
    let coming = (100..130).map(|at| patch(at..at + 1).into());
    let panel = panel.frames(coming);

    // What differs in 300 files, for the first time and then with one file more, which comes first.
    let all: Vec<Change> = (0..300).map(change).collect();
    let mut files = Window::unfolded();
    files.rt.update(|app, tx| app.toggle_changes(tx));
    files.waits(0.5);
    files.says.send(Word::Says(compared(all.clone()))).unwrap();
    let first = files.frame();
    files.waits(0.5);
    files.rt.update(|_, tx| {
        tx.scroll_to_instant("changes-view/scroll-scroll-area/scroll", 0.0, 90_000.0);
    });
    let more = (0..20).scan(all.clone(), |all, at| {
        all.insert(0, change(1000 - at));
        Some(all.clone())
    });
    let more = files.compares_often(more);
    let beside = files.writes();
    // The person has seen all of them, and one is another one each time.
    let mut seen = Window::unfolded();
    seen.rt.update(|app, tx| app.toggle_changes(tx));
    seen.says.send(Word::Says(compared(all.clone()))).unwrap();
    seen.waits(0.5);
    seen.rt.update(|app, tx| {
        for at in 0..300 {
            app.see(&format!("src/file_{at}.rs"), tx);
        }
    });
    let other = (0..20).scan(all, |all, at| {
        all[at * 9].edit = change(1000 + at).edit;
        Some(all.clone())
    });
    let other = seen.compares_often(other);

    println!("a short session: {base:.2} ms");
    let mut slow = vec![];
    for (what, time, most) in [
        ("one patch of 300 files", one_patch.writes(), 20.0),
        ("the same with the steps folded", folded.writes(), 20.0),
        ("300 patches in a row", many_patches.writes(), 20.0),
        ("300 patches with words between", long.writes(), 10.0),
        ("100 sessions of 20 projects", listed.writes(), 5.0),
        ("one more change beside 100", panel, 20.0),
        ("what differs in 300 files, at first", first, 40.0),
        ("one more file before 300 others", more, 20.0),
        ("the model writes beside them", beside, 10.0),
        ("another one of 300 seen files", other, 20.0),
    ] {
        let times = time / base;
        println!("{what}: {time:.2} ms, {times:.1} times that, of {most} at most");
        if times > most {
            slow.push(what);
        }
    }
    assert!(slow.is_empty(), "too slow: {slow:?}");
}
