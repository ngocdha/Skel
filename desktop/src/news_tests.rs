//! Unit tests for unread-activity markers and jump-to-new buttons (`news.rs`).

use skel_events::End;
use skel_events::Event;

use super::*;
use crate::app::on_focus;
use crate::app::tests::*;

const SIZE: (f32, f32) = (1100.0, 760.0);

fn turn(w: &mut Window, at: usize, lines: usize) {
    let lines: Vec<_> = (0..lines)
        .map(|line| format!("Line {line} of {at}."))
        .collect();
    for event in [
        Event::TurnStarted,
        Event::Heard(format!("message {at}")),
        Event::Answer(lines.join("\n\n")),
        Event::TurnEnded {
            end: End::Done,
            unread: vec![],
        },
    ] {
        w.happens(event);
    }
    w.waits(0.5);
}

fn looks(w: &mut Window, looks: bool) {
    w.rt.update(move |app, tx| on_focus(app, looks, tx));
    w.waits(0.2);
}

/// The first words of the message that the mark is over.
fn marked(w: &Window) -> Option<String> {
    let app = &w.rt.state;
    let id = app.new_from()?.strip_prefix("u-")?.to_owned();
    let transcript = app.talk.as_ref()?.feed.transcript();
    let own = transcript.messages.get(transcript.hot_index_of(&id)?)?;
    let opencode_kit::model::Message::User { text, .. } = own else {
        return None;
    };
    Some(text.with_str(str::to_owned))
}

#[test]
fn what_came_meanwhile_is_marked_until_it_was_seen() {
    let mut w = Window::opened(SIZE, session());
    turn(&mut w, 1, 2);
    looks(&mut w, false);
    looks(&mut w, true);
    assert_eq!(w.rt.state.new_from(), None, "nothing came");
    looks(&mut w, false);
    turn(&mut w, 2, 2);
    assert!(!w.has("news"), "nobody looks");
    looks(&mut w, true);
    assert_eq!(marked(&w).as_deref(), Some("message 2"));
    assert_eq!(w.rt.state.news_mark(), Some(Mark::InSight));
    assert!(w.has("news") && !w.has("news-button"));
    // It is no longer there a while after, and does not come back.
    w.waits(STAYS + 1.0);
    assert!(!w.has("news") && w.rt.state.new_from().is_none());
    looks(&mut w, false);
    looks(&mut w, true);
    assert_eq!(w.rt.state.new_from(), None);
}

#[test]
fn a_mark_that_is_out_of_sight_waits_and_has_a_button() {
    let mut w = Window::opened(SIZE, session());
    turn(&mut w, 1, 2);
    looks(&mut w, false);
    turn(&mut w, 2, 60);
    turn(&mut w, 3, 60);
    looks(&mut w, true);
    assert_eq!(w.rt.state.news_mark(), Some(Mark::Above));
    w.waits(STAYS + 2.0);
    assert!(w.has("news-button") && !w.has("news"));
    // Whoever leaves again without having seen it finds the same place.
    looks(&mut w, false);
    turn(&mut w, 4, 2);
    looks(&mut w, true);
    assert_eq!(marked(&w).as_deref(), Some("message 2"));
    w.click("news-button");
    w.waits(1.0);
    assert_eq!(w.rt.state.news_mark(), Some(Mark::InSight));
    assert!(w.has("news") && !w.has("news-button"));
    w.waits(STAYS);
    assert_eq!(w.rt.state.new_from(), None);
}

#[test]
fn whoever_says_something_needs_no_mark() {
    let mut w = Window::opened(SIZE, session());
    turn(&mut w, 1, 2);
    looks(&mut w, false);
    turn(&mut w, 2, 60);
    looks(&mut w, true);
    assert!(w.rt.state.new_from().is_some());
    w.types("go on");
    w.key(rune::Key::Enter);
    assert_eq!(w.rt.state.new_from(), None);
}

#[test]
fn the_rest_of_an_answer_is_new_but_a_first_look_is_not() {
    let mut w = Window::opened(SIZE, session());
    looks(&mut w, false);
    turn(&mut w, 1, 2);
    looks(&mut w, true);
    assert_eq!(w.rt.state.new_from(), None, "all of it is new");
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("message 2".into()));
    w.happens(Event::Text("It be".into()));
    w.happens(Event::Preview(skel_events::Piece::Text("gins".into())));
    looks(&mut w, false);
    w.happens(Event::Answer("It begins and ends.".into()));
    looks(&mut w, true);
    assert!(w.rt.state.new_from().is_some());
}

#[test]
fn a_session_that_was_aside_has_its_own_mark() {
    let mut w = Window::opened(SIZE, session());
    turn(&mut w, 1, 2);
    w.rt.update(|app, tx| app.fresh(tx));
    w.waits(0.2);
    turn(&mut w, 2, 2);
    w.rt.update(|app, tx| app.bring("t", tx));
    w.waits(0.3);
    assert_eq!(marked(&w).as_deref(), Some("message 2"));
}
