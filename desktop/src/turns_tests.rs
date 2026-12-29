//! Going from one message of the person to the next.

use skel_events::Piece;
use skel_events::Said;

use super::*;

/// The lines of the answers here, one after the other. Some fill the view and some do not.
const LINES_OF: [usize; 7] = [1, 30, 2, 40, 25, 1, 28];

fn answer(at: usize) -> String {
    let lines = (0..LINES_OF[at % 7]).map(|line| format!("Line {line} of answer {at}."));
    lines.collect::<Vec<_>>().join("\n\n")
}

/// The person says something, and it is answered.
fn turn(w: &Window, at: usize) {
    for event in [
        Event::TurnStarted,
        Event::Heard(format!("message {at}")),
        Event::Answer(answer(at)),
        done(),
    ] {
        w.says.send(Word::Says(Down::Event(event))).unwrap();
    }
}

fn turns(size: (f32, f32), count: usize) -> Window {
    let mut w = Window::opened(size, saved("a"));
    (0..count).for_each(|at| turn(&w, at));
    w.waits(0.5);
    w
}

/// The rows of the person's messages.
fn rows(w: &Window) -> Vec<String> {
    let feed = &w.rt.state.talk.as_ref().unwrap().feed;
    let own = feed
        .transcript()
        .messages
        .iter()
        .filter_map(|own| match own {
            opencode_kit::model::Message::User { id, .. } => Some(format!("u-{id}")),
            _ => None,
        });
    own.collect()
}

/// How far below the top of the view the message at this place is drawn, if it is in sight.
fn top(w: &Window, at: usize) -> Option<f32> {
    let app = &w.rt.state;
    let name = app.talk.as_ref().unwrap().feed.name();
    let marks = app.view.ends.recall.marks(name);
    let row = &rows(w)[at];
    let own = marks.row_drawn_rect(row);
    let own = own.filter(|_| marks.visible().contains(row))?;
    Some(own[1] - marks.view_drawn_rect().unwrap()[1])
}

/// It stands at the top of the view.
fn on_top(w: &Window, at: usize) -> bool {
    top(w, at).is_some_and(|own| own.abs() < 1.0)
}

/// The end of the session is in sight, and followed.
fn at_end(w: &Window) -> bool {
    let app = &w.rt.state;
    let feed = &app.talk.as_ref().unwrap().feed;
    let marks = app.view.ends.recall.marks(feed.name());
    let all = session_view::timeline::rows(app, feed.transcript());
    let last = all.iter().next_back().map(|row| row.key.clone());
    app.view.ends.at_end(feed.name()) && marks.visible().last() == last.as_ref()
}

/// The places of the messages that stand out now.
fn marked(w: &Window) -> Vec<usize> {
    let all = w.rt.elements();
    let filled = |row: &String| {
        let own = all.iter().find(|own| own.key.as_ref() == Some(row));
        own.is_some_and(|own| own.fill.a > 0.0)
    };
    let rows = rows(w).into_iter().enumerate();
    rows.filter(|(_, row)| filled(row))
        .map(|(at, _)| at)
        .collect()
}

/// Clicks it. What `click` does before that brings the session to its end.
fn hits(w: &mut Window, key: &str) {
    let (x, y) = w.rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    w.rt.pointer_move(x, y);
    w.rt.pointer_down(x, y);
    w.rt.pointer_up(x, y);
    w.waits(0.3);
}

fn before(w: &mut Window) {
    w.chord('[', false);
}

fn after(w: &mut Window) {
    w.chord(']', false);
}

fn announced(w: &mut Window) -> Vec<String> {
    let all = w.rt.take_announcements().into_iter();
    all.map(|(words, _)| words).collect()
}

#[test]
fn the_keys_go_from_message_to_message_and_then_to_the_end() {
    let mut w = turns(WIDE_ENOUGH, 7);
    assert!(at_end(&w) && w.rt.state.edit.focused);
    w.types("a draft");
    announced(&mut w);
    for at in (0..7).rev() {
        before(&mut w);
        assert!(on_top(&w, at), "{at}: {:?}", top(&w, at));
        assert_eq!(marked(&w), [at]);
        let said = format!("Message {} of 7: message {at}", at + 1);
        assert_eq!(announced(&mut w), [said]);
    }
    // There is none before the first.
    before(&mut w);
    assert!(on_top(&w, 0));
    assert_eq!(announced(&mut w), ["Message 1 of 7: message 0"]);
    // It stands out for a moment only.
    w.waits(2.0);
    assert!(marked(&w).is_empty() && on_top(&w, 0));
    for at in 1..7 {
        after(&mut w);
        assert!(on_top(&w, at), "{at}: {:?}", top(&w, at));
        assert_eq!(marked(&w), [at]);
    }
    announced(&mut w);
    after(&mut w);
    assert!(at_end(&w) && marked(&w).is_empty());
    assert_eq!(announced(&mut w), ["The end of the session"]);
    // The end is followed again.
    turn(&w, 7);
    turn(&w, 8);
    w.waits(0.5);
    assert!(at_end(&w));
    // The keys stayed where they were, and nothing was sent or written.
    w.types("!");
    assert_eq!((w.written(), w.told()), ("a draft!", vec![]));
}

#[test]
fn messages_that_the_view_shows_all_at_once_are_gone_through_one_by_one() {
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    // Five short ones. None of them can be put at the top.
    for at in [0, 7, 14, 21, 28] {
        turn(&w, at);
    }
    w.waits(0.5);
    for at in (0..5).rev() {
        before(&mut w);
        assert_eq!(marked(&w), [at]);
    }
    for at in 1..5 {
        after(&mut w);
        assert_eq!(marked(&w), [at]);
    }
    after(&mut w);
    assert!(marked(&w).is_empty() && at_end(&w));
    // The next one is counted from the end again.
    before(&mut w);
    assert_eq!(marked(&w), [4]);
    // And so it is after they said something, where the view did not move for that.
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    turn(&w, 0);
    turn(&w, 7);
    w.waits(0.5);
    before(&mut w);
    before(&mut w);
    let stands = top(&w, 0);
    assert_eq!(marked(&w), [0]);
    w.types("one more");
    w.key(Key::Enter);
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("one more".into()));
    w.waits(2.0);
    assert_eq!(top(&w, 0), stands);
    before(&mut w);
    assert_eq!(marked(&w), [2]);
}

#[test]
fn whoever_scrolled_goes_on_from_what_they_see() {
    let mut w = turns(WIDE_ENOUGH, 7);
    // Into the middle of the answer to the fourth.
    (0..4).for_each(|_| before(&mut w));
    assert!(on_top(&w, 3));
    let (x, y) = (900.0, 400.0);
    let scrolls = |w: &mut Window| {
        w.rt.wheel(x, y, -500.0);
        w.waits(0.5);
        assert_eq!(top(w, 3), None, "it is still in sight");
    };
    scrolls(&mut w);
    // The one before that place is the one that this answer is to.
    before(&mut w);
    assert!(on_top(&w, 3) && marked(&w) == [3]);
    scrolls(&mut w);
    after(&mut w);
    assert!(on_top(&w, 4) && marked(&w) == [4]);
    // A little is enough: its beginning is out of sight.
    w.rt.wheel(x, y, -20.0);
    w.waits(0.5);
    before(&mut w);
    assert!(on_top(&w, 4) && marked(&w) == [4]);
}

#[test]
fn a_long_session_is_gone_through_where_nothing_was_drawn_yet() {
    let mut w = turns(WIDE_ENOUGH, 396);
    let count = |w: &Window| w.rt.elements().len();
    let few = count(&w);
    for at in (376..396).rev() {
        before(&mut w);
        assert!(on_top(&w, at), "{at}: {:?}", top(&w, at));
        assert_eq!(marked(&w), [at]);
    }
    // The rest of it was never on the screen. From its beginning on none is left out either.
    let row = rows(&w)[0].clone();
    w.rt.update(move |_, tx| tx.scroll_key_to(row, 0.0));
    w.waits(0.3);
    for at in 1..20 {
        after(&mut w);
        assert!(on_top(&w, at), "{at}: {:?}", top(&w, at));
        assert_eq!(marked(&w), [at]);
    }
    assert!(count(&w) < few * 3, "all of it is built");
    announced(&mut w);
    before(&mut w);
    assert_eq!(announced(&mut w), ["Message 19 of 396: message 18"]);
}

#[test]
fn a_message_stays_where_it_is_while_the_answer_is_written() {
    // One that fills the view, and one that does not yet.
    for lines in [3, 60] {
        let mut w = turns(WIDE_ENOUGH, 5);
        w.happens(Event::TurnStarted);
        w.happens(Event::Heard("and now".into()));
        let writes = |w: &mut Window, from: usize, to: usize| {
            for line in from..to {
                let text = format!("Line {line} is written.\n\n");
                w.happens(Event::Preview(Piece::Text(text)));
            }
            w.waits(1.0);
        };
        writes(&mut w, 0, lines);
        before(&mut w);
        w.waits(0.2);
        let stands = top(&w, 5);
        assert!(stands.is_some() && marked(&w) == [5], "{lines}");
        writes(&mut w, lines, lines + 60);
        assert_eq!(top(&w, 5), stands, "{lines}");
        // It is still the one that they are at.
        before(&mut w);
        assert_eq!(marked(&w), [4], "{lines}");
        after(&mut w);
        after(&mut w);
        w.waits(0.5);
        assert!(at_end(&w));
        writes(&mut w, 200, 230);
        assert!(at_end(&w), "it does not follow");
    }
}

#[test]
fn a_question_is_not_answered_by_going_through_the_session() {
    let mut w = turns(WIDE_ENOUGH, 5);
    w.happens(Event::TurnStarted);
    w.is_asked(1, &[]);
    assert!(w.rt.state.card_has_keys);
    for at in [4, 3] {
        before(&mut w);
        assert!(on_top(&w, at) && marked(&w) == [at]);
    }
    // The other keys for it, which read on in a question without the first one.
    let mods = chord('x', false).mods;
    for (key, at) in [(Key::PageUp, 2), (Key::PageDown, 3)] {
        w.rt.key(KeyEvent { key, mods });
        w.waits(0.05);
        assert_eq!(marked(&w), [at]);
    }
    assert_eq!(w.told(), []);
    // It has the keys as before, and one of them is its answer.
    assert!(w.rt.state.card_has_keys);
    w.key(Key::Text("1".into()));
    assert_eq!(w.told(), answers(1, true));
}

#[test]
fn a_session_that_was_aside_is_gone_through_from_its_end() {
    let mut w = turns(WIDE_ENOUGH, 5);
    (0..3).for_each(|_| before(&mut w));
    assert_eq!(marked(&w), [2]);
    w.click("new-session");
    let (engine, _asked, says) = Engine::pretend();
    w.rt.update(move |app, _| app.engine = Some(engine));
    let other = Down::Opened {
        run: Run("two".into()),
        session: Box::new(saved("b")),
    };
    says.send(Word::Says(other)).unwrap();
    w.waits(0.2);
    // Nothing was said in this one, so there is nothing to go to.
    before(&mut w);
    after(&mut w);
    assert!(marked(&w).is_empty());
    says.send(Word::Says(Down::Event(Event::Heard("hello".into()))))
        .unwrap();
    w.waits(0.2);
    before(&mut w);
    assert_eq!(marked(&w), [0]);
    w.click("saved-a");
    w.waits(0.3);
    assert!(marked(&w).is_empty() && at_end(&w));
    before(&mut w);
    assert!(on_top(&w, 4) && marked(&w) == [4]);
}

#[test]
fn what_lies_over_a_narrow_window_makes_way() {
    for open in [App::toggle_changes, App::toggle_side] {
        let mut w = turns((480.0, 700.0), 5);
        before(&mut w);
        assert!(on_top(&w, 4) && marked(&w) == [4]);
        w.rt.update(open);
        w.waits(0.3);
        assert!(w.rt.state.covered());
        before(&mut w);
        w.waits(0.3);
        assert!(!w.rt.state.covered() && on_top(&w, 3));
        assert_eq!(marked(&w), [3]);
        w.types("on");
        assert_eq!(w.written(), "on");
    }
}

#[test]
fn a_resumed_session_says_that_it_shows_its_last_messages() {
    let said = |at: usize| {
        [
            Said::Person(format!("before {at}")),
            Said::Model(answer(at)),
        ]
    };
    let session = Session {
        before: 12,
        earlier: (0..4).flat_map(said).collect(),
        ..saved("a")
    };
    let mut w = Window::opened(WIDE_ENOUGH, session);
    turn(&w, 1);
    w.waits(0.5);
    announced(&mut w);
    for (at, words) in [(4, "message 1"), (3, "before 3"), (2, "before 2")] {
        before(&mut w);
        assert!(on_top(&w, at), "{at}: {:?}", top(&w, at));
        let said = format!("Message {} of the last 5: {words}", at + 1);
        assert_eq!(announced(&mut w), [said]);
    }
}

#[test]
fn the_menu_and_the_palette_go_there_too() {
    let mut w = turns(WIDE_ENOUGH, 5);
    let picks = |w: &mut Window, item: &str| {
        hits(w, "more-button");
        hits(w, &format!("popup-item-{item}"));
    };
    picks(&mut w, "before");
    picks(&mut w, "before");
    assert_eq!(marked(&w), [3]);
    picks(&mut w, "after");
    assert_eq!(marked(&w), [4]);
    for (words, at) in [("your previous message", 3), ("your next message", 4)] {
        w.chord('k', false);
        w.waits(0.2);
        w.types(words);
        w.key(Key::Enter);
        w.waits(0.3);
        assert_eq!(marked(&w), [at], "{words}");
    }
}

#[test]
fn it_works_from_every_part_of_the_window_and_leaves_the_keys_there() {
    let mut w = changed();
    for at in 0..5 {
        turn(&w, at);
    }
    w.waits(0.5);
    // In what is looked for.
    w.chord('f', false);
    w.waits(0.3);
    w.types("line");
    let there = w.focused();
    before(&mut w);
    let last = rows(&w).len() - 1;
    assert!(on_top(&w, last) && marked(&w) == [last]);
    assert_eq!(w.focused(), there);
    w.key(Key::Escape);
    w.waits(0.3);
    // On the lines of the changes, where the same keys without the first one go from file to file.
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.key(Key::Down);
    let line = w.rt.state.changes_shown.state.cursor();
    assert!(w.rt.state.lines_have_keys && line.is_some());
    before(&mut w);
    before(&mut w);
    assert!(
        marked(&w) == [last - 1] || marked(&w) == [last - 2],
        "{:?}",
        marked(&w)
    );
    assert_eq!(w.rt.state.changes_shown.state.cursor(), line);
    assert!(w.rt.state.lines_have_keys);
    let was = marked(&w);
    w.key(Key::Text("]".into()));
    assert_ne!(w.rt.state.changes_shown.state.cursor(), line);
    assert_eq!(marked(&w), was);
}
