//! Unit tests for the session navigation rail, message bookmarks, and auto-follow behavior (`rail.rs`).

use skel_events::End;
use skel_events::Event;
use skel_events::Piece;

use crate::app::tests::Window;
use crate::app::tests::session;

fn turn(own: &mut Window, asked: &str, answer: &str) {
    own.happens(Event::TurnStarted);
    own.happens(Event::Heard(asked.into()));
    own.happens(Event::Preview(Piece::Text(answer.into())));
    own.happens(Event::Answer(answer.into()));
    own.happens(Event::TurnEnded {
        end: End::Done,
        unread: vec![],
    });
}

fn words(own: &Window) -> Vec<(String, bool)> {
    let all = own.rt.state.railed();
    all.iter()
        .map(|own| (own.words.clone(), own.marked))
        .collect()
}

#[test]
fn the_rail_has_the_persons_messages_and_what_they_bookmarked() {
    let mut own = Window::opened((1100.0, 760.0), session());
    turn(&mut own, "\n  one\nmore", "first answer");
    assert!(!own.has("rail"), "there is nowhere to go");
    turn(&mut own, "two", "second answer");
    let plain =
        |all: &[&str]| -> Vec<_> { all.iter().map(|own| (own.to_string(), false)).collect() };
    assert_eq!(words(&own), plain(&["one", "two"]));
    assert!(own.has("rail"));
    // The last answer, unless they went elsewhere.
    own.rt.update(|app, tx| app.bookmark_here(tx));
    own.waits(0.1);
    assert_eq!(
        words(&own).last(),
        Some(&("second answer".to_owned(), true))
    );
    own.click("rail-0");
    assert_eq!(
        own.rt.state.went_to(),
        Some(own.rt.state.railed()[0].message.clone())
    );
    own.rt.update(|app, tx| app.bookmark_here(tx));
    assert_eq!(words(&own)[0], ("one".to_owned(), true));
    own.rt.update(|app, tx| app.bookmark_here(tx));
    assert!(!words(&own)[0].1);
}

#[test]
fn a_bookmark_comes_back_with_its_message() {
    let mut own = Window::opened((1100.0, 760.0), session());
    for answer in ["first", "second"] {
        turn(&mut own, "same", answer);
    }
    let of = own.rt.state.railed()[1].message.clone();
    own.rt.update(move |app, tx| app.bookmark(&of, tx));
    // As another window finds it, whose messages have other ids.
    let talk = own.rt.state.talk.as_mut().unwrap();
    talk.bookmarks.ids.clear();
    talk.bookmarks.rev += 1;
    own.rt.update(|app, _| app.begin_bookmarks());
    let marked: Vec<bool> = words(&own).into_iter().map(|(_, own)| own).collect();
    assert_eq!(
        marked,
        [false, true],
        "of two that say the same it is that one"
    );
}

#[test]
fn the_view_follows_new_output_or_stays_where_it_is() {
    let mut own = Window::opened((1100.0, 500.0), session());
    let long = |from: usize| -> String {
        (from..from + 40)
            .map(|at| format!("Line {at}.\n\n"))
            .collect()
    };
    turn(&mut own, "one", &long(0));
    own.waits(1.0);
    let name = own.rt.state.talk.as_ref().unwrap().feed.name().to_owned();
    let at_end = |own: &Window| own.rt.state.view.ends.at_end(&name);
    turn(&mut own, "two", &long(40));
    own.waits(1.0);
    assert!(at_end(&own));
    own.rt.update(|app, tx| app.set_follow(false, tx));
    turn(&mut own, "three", &long(80));
    own.waits(1.0);
    assert!(!at_end(&own));
    own.rt.update(|app, tx| app.set_follow(true, tx));
    own.waits(1.0);
    assert!(at_end(&own));
    turn(&mut own, "four", &long(120));
    own.waits(1.0);
    assert!(at_end(&own));
}
