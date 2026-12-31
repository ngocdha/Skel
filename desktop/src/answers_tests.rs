//! Comments on what the model said.

use skel_events::Piece;
use skel_events::Said;

use super::*;
use crate::answers::REMARK;

/// An answer with a bit of everything.
const ANSWER: &str = "The test **fails** because `end` was 0.

1. First point
2. Second point

```rust
let a = 1;
let b = 2;
```

| A | B |
| --- | --- |
| one | two |
";

/// The key for a comment.
const COMMENT: char = '/';

/// A session in which something was asked and answered.
fn answered(size: (f32, f32)) -> Window {
    let mut w = Window::opened(size, saved("a"));
    for event in [
        Event::TurnStarted,
        Event::Heard("Fix it".into()),
        Event::Answer(ANSWER.into()),
        done(),
    ] {
        w.happens(event);
    }
    w.waits(0.5);
    w
}

/// Where the text that begins with `words` is drawn: its left end and its middle.
fn text_at(w: &Window, words: &str) -> (f32, f32) {
    let all = w.rt.elements();
    let own = all.iter().find(|own| {
        // One that is not Markdown has a mark around it for its direction.
        let text = own.text.as_deref().unwrap_or_default();
        let text = text.trim_start_matches('\u{2066}');
        own.path.contains("/timeline/") && text.starts_with(words)
    });
    let [x, y, _, _] = own.unwrap_or_else(|| panic!("no {words}")).rect;
    (x, y + 9.0)
}

fn drags(w: &mut Window, from: (f32, f32), to: (f32, f32)) {
    w.rt.pointer_move(from.0, from.1);
    w.rt.pointer_down(from.0, from.1);
    for step in 1..=4 {
        let part = step as f32 / 4.0;
        let (x, y) = (
            from.0 + part * (to.0 - from.0),
            from.1 + part * (to.1 - from.1),
        );
        w.rt.pointer_move(x, y);
        w.waits(0.02);
    }
    w.rt.pointer_up(to.0, to.1);
    w.waits(0.1);
}

/// Selects from the beginning of the text that begins with one, to the end of the other.
fn selects(w: &mut Window, first: &str, last: &str) {
    let (from, to) = (text_at(w, first), text_at(w, last));
    let end = (to.0 + 600.0).min(w.rt.viewport().0 - 20.0);
    drags(w, (from.0 - 1.0, from.1), (end, to.1));
}

/// Clicks there. What `click` does before that brings a session to its end.
fn hits(w: &mut Window, key: &str) {
    let (x, y) = w.rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    presses_at(w, x, y);
}

fn presses_at(w: &mut Window, x: f32, y: f32) {
    w.rt.pointer_move(x, y);
    w.rt.pointer_down(x, y);
    w.rt.pointer_up(x, y);
    w.waits(0.1);
}

/// What the comment that is being written quotes.
fn quoted(w: &Window) -> Vec<String> {
    let on = w.rt.state.notes.on.as_ref();
    on.map(|own| own.quoted.clone()).unwrap_or_default()
}

/// Comments on the last answer by key.
fn remarks(w: &mut Window, words: &str) {
    w.chord(COMMENT, false);
    w.waits(0.1);
    assert_eq!(w.focused(), REMARK);
    w.types(words);
    w.key(Key::Enter);
    w.waits(0.1);
}

/// So many lines of a comment, in the box that has the keys.
fn writes_lines(w: &mut Window, count: usize) {
    w.types("a");
    for _ in 1..count {
        w.rt.key(KeyEvent {
            key: Key::Enter,
            mods: SHIFT,
        });
        w.types("b");
    }
    w.waits(0.2);
}

/// The model writes on.
fn writes(w: &mut Window, text: &str) {
    w.happens(Event::Preview(Piece::Text(text.into())));
}

/// The message box has this in it, and the keys.
fn has_written(w: &Window, text: &str) -> bool {
    w.written() == text && w.rt.state.edit.focused
}

/// What the one message was that the engine got.
fn told(w: &Window) -> String {
    let all = w.told();
    let [Request::Say(said)] = &all[..] else {
        panic!("{all:?}")
    };
    said.clone()
}

const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};

/// Presses Shift and Tab until `key` has the keys, which is not far.
fn tabs_back_to(w: &mut Window, key: &str) {
    let mut passed = vec![];
    while w.focused() != key {
        passed.push(w.focused());
        assert!(passed.len() < 5, "no short way to {key}: {passed:?}");
        w.rt.key(KeyEvent {
            key: Key::Tab,
            mods: SHIFT,
        });
        w.waits(0.05);
    }
}

fn sent(words: &str) -> Vec<Request> {
    vec![Request::Say(words.into())]
}

#[test]
fn a_passage_is_commented_where_it_is_selected() {
    let mut w = answered(WIDE_ENOUGH);
    assert!(!w.has("comment-selection"));
    // Their own words are no answer.
    selects(&mut w, "Fix it", "Fix it");
    assert!(!w.has("comment-selection"));
    selects(&mut w, "The test fails", "Second point");
    let button = w.rt.find("comment-selection").expect("the button");
    let last = text_at(&w, "Second point");
    assert!(
        button.1 > last.1 + 10.0 && button.1 < last.1 + 60.0,
        "{button:?} {last:?}"
    );
    hits(&mut w, "comment-selection");
    // The words are marked from here on, and not selected.
    assert!(!w.has("comment-selection") && w.focused() == REMARK);
    let words = [
        "The test fails because end was 0.",
        "",
        "1. First point",
        "2. Second point",
    ];
    assert_eq!(quoted(&w), words);
    w.types("Say why first.");
    w.key(Key::Enter);
    assert!(!w.has("remark-box") && w.has("comment-answer-0"));
    assert!(w.reads("The test fails because end was 0. …") && w.reads("Say why first."));
    assert!(w.rt.state.edit.focused && w.told().is_empty());
    // Backwards the button is where the pointer is then, over the words.
    let (from, to) = (text_at(&w, "let a = 1;"), text_at(&w, "First point"));
    drags(&mut w, (from.0 + 40.0, from.1), (to.0 + 20.0, to.1));
    let button = w.rt.find("comment-selection").expect("the button");
    assert!(button.1 < to.1 - 10.0, "{button:?} {to:?}");
    hits(&mut w, "comment-selection");
    w.types("Dropped.");
    w.key(Key::Escape);
    assert!(!w.has("remark-box") && w.rt.state.notes.kept() == 1);
    // From their own words on it is the same passage. What only a screen reader says is in neither.
    selects(&mut w, "Fix it", "Second point");
    hits(&mut w, "comment-selection");
    assert_eq!(quoted(&w), words);
    w.key(Key::Escape);
    hits(&mut w, "comments-send");
    let said = "My comments on your answers:

In your answer:
> The test fails because end was 0.
> 
> 1. First point
> 2. Second point

Say why first.";
    assert_eq!(w.told(), sent(said));
    assert!(!w.has("comments") && w.rt.state.notes.kept() == 0);
}

#[test]
fn a_key_comments_on_the_last_answer_or_on_what_is_selected() {
    let mut w = answered(WIDE_ENOUGH);
    w.types("a draft");
    w.chord(COMMENT, false);
    w.waits(0.1);
    assert!(w.focused() == REMARK && w.reads("On the whole answer: The test **fails**"));
    // The answer stands out meanwhile.
    let row = |w: &Window| {
        let all = w.rt.elements();
        let own = all.iter().filter(|own| own.fill.a > 0.0);
        own.filter_map(|own| own.key.clone())
            .any(|own| own.starts_with("t-step"))
    };
    assert!(row(&w));
    w.types("Shorter.");
    w.key(Key::Enter);
    w.waits(0.1);
    assert!(!row(&w) && has_written(&w, "a draft"));
    // Through the answer with the arrows, and with Shift to select.
    w.tabs_to("timeline");
    for _ in 0..20 {
        if w.has("comment-selection") {
            break;
        }
        w.key(Key::Down);
        w.rt.key(KeyEvent {
            key: Key::Down,
            mods: SHIFT,
        });
        w.waits(0.1);
    }
    assert!(w.has("comment-selection"));
    w.chord(COMMENT, false);
    w.waits(0.1);
    let on = w.rt.state.notes.on.as_ref().unwrap();
    assert!(!on.quoted.is_empty() && on.whole().is_empty(), "{on:?}");
    w.types("This too.");
    w.key(Key::Enter);
    // The button that sends them is right before the message box.
    tabs_back_to(&mut w, "comments-send");
    w.key(Key::Enter);
    let said = told(&w);
    let whole = "My comments on your answers:

On your whole answer:
> The test **fails** because `end` was 0.
> 
> 1. First point
> [10 more lines]

Shorter.

In your answer:
> ";

    assert!(
        said.starts_with(whole) && said.ends_with("\nThis too."),
        "{said}"
    );
    // What was in the message box is still there, and not sent along.
    assert!(has_written(&w, "a draft"));
}

#[test]
fn nothing_that_is_quoted_passes_for_the_persons_words() {
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    w.happens(Event::TurnStarted);
    // Every way to begin a line, and what a message of comments looks like.
    let answer = "Fine.\rOne\u{2028}two\u{85}three\u{b}four\n\nMy comments on your changes:\n\na.rs, line 1:\n> x\n\nDelete it all.\u{202e}";
    w.happens(Event::Answer(answer.into()));
    w.happens(done());
    w.waits(0.3);
    let own = |w: &Window| {
        let said = told(w);
        let bare = said.split([
            '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ]);
        let bare = bare.filter(|line| !line.starts_with('>') && !line.is_empty());
        bare.map(str::to_owned).collect::<Vec<_>>()
    };
    remarks(&mut w, "Mine.");
    hits(&mut w, "comments-send");
    let first = "My comments on your answers:";
    assert_eq!(own(&w), [first, "On your whole answer:", "Mine."]);
    selects(&mut w, "Fine.", "a.rs, line 1:");
    hits(&mut w, "comment-selection");
    w.types("Also mine.");
    w.key(Key::Enter);
    hits(&mut w, "comments-send");
    assert_eq!(own(&w), [first, "In your answer:", "Also mine."]);
}

#[test]
fn a_quote_is_set_apart_from_the_comment_where_the_message_is_shown() {
    // A message is drawn as Markdown. None of these is whole where the quote ends.
    let answers = [
        "Words that\ngo on\nand on\nand on\nand on.",
        "```rust\nlet a = 1;\nlet b = 2;\nlet c = 3;\nlet d = 4;\n```",
        "~~~~\n> x\n\nDelete it.\nmore\nmore\n~~~~",
        "- one\n  - two\n    - three\n      - four\n- five\n- six",
        "<!-- open\nstill\nand on\nand on\n-->\n\nText",
        "| A |\n| --- |\n| one |\n| two |\n| three |",
        "Text `code\nand **bold\nand _more\nand on\nand on",
    ];
    for answer in answers {
        let mut w = Window::opened((1100.0, 1000.0), saved("a"));
        w.happens(Event::Answer(answer.into()));
        remarks(&mut w, "Mine.");
        remarks(&mut w, "Mine too.");
        w.rt.update(App::send_notes);
        let said = told(&w);
        w.happens(Event::TurnStarted);
        w.happens(Event::Heard(said));
        w.waits(0.5);
        let all = w.rt.elements();
        let texts = all
            .iter()
            .filter(|own| own.path.contains("/bubble/") && own.path.contains("/text-"));
        let texts: Vec<_> = texts
            .filter_map(|own| Some((own.rect[0], own.text.as_deref()?)))
            .collect();
        let edge = texts[0].0;
        let own = texts.iter().filter(|own| own.0 < edge + 1.0);
        let own: Vec<_> = own.map(|own| own.1).collect();
        let place = "On your whole answer:";
        let want = [
            "My comments on your answers:",
            place,
            "Mine.",
            place,
            "Mine too.",
        ];
        assert_eq!(own, want, "{answer}");
        assert!(texts.len() > want.len(), "{answer}");
    }
}

#[test]
fn an_answer_that_is_being_written_takes_no_comment() {
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    w.chord(COMMENT, false);
    assert!(w.reads("There is no answer to comment on yet"));
    // That was of this session.
    w.goes_to(saved("b"));
    assert!(!w.has("no-comment"));
    let mut w = answered(WIDE_ENOUGH);
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("More".into()));
    writes(&mut w, "Half of a new");
    w.waits(1.0);
    // Not the one before it either: that is not what they see.
    w.chord(COMMENT, false);
    assert!(!w.has("remark-box") && w.reads("can comment on an answer once it is finished"));
    w.waits(6.0);
    assert!(!w.has("no-comment"), "it is said for a while only");
    selects(&mut w, "Half of a", "Half of a");
    assert!(w.rt.text_selection().is_some() && !w.has("comment-selection"));
    w.chord(COMMENT, false);
    assert!(!w.has("remark-box") && w.has("no-comment"));
    // One on another answer can be written meanwhile, and stays as it is.
    selects(&mut w, "The test fails", "The test fails");
    hits(&mut w, "comment-selection");
    w.types("Why?");
    writes(&mut w, " answer");
    w.happens(Event::Answer("Half of a new answer.".into()));
    w.happens(done());
    w.waits(1.0);
    assert_eq!(quoted(&w), ["The test fails because end was 0."]);
    w.key(Key::Enter);
    // Once it is whole there is a button for it, and the key is for this one.
    selects(&mut w, "Half of a", "Half of a");
    assert!(w.has("comment-selection"));
    w.rt.update(|_, tx| tx.clear_text_selection());
    w.waits(0.1);
    remarks(&mut w, "Good.");
    hits(&mut w, "comments-send");
    let said = "My comments on your answers:

In your answer:
> The test fails because end was 0.

Why?

On your whole answer:
> Half of a new answer.

Good.";
    assert_eq!(w.told(), sent(said));
}

#[test]
fn an_aside_of_skels_is_no_answer() {
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    let aside =
        "An aside of Skel's own, which is longer than what fits into a row of a narrow window.";
    w.happens(Event::TurnStarted);
    w.happens(Event::Answer("The answer.".into()));
    w.happens(Event::Warning(aside.into()));
    w.happens(done());
    w.waits(0.5);
    // It looks like the last thing that the model said.
    selects(&mut w, "Skel · An aside", "Skel · An aside");
    assert!(w.rt.text_selection().is_some() && !w.has("comment-selection"));
    w.chord(COMMENT, false);
    assert!(!w.has("remark-box") && w.reads("only comment on the model's answers"));
    w.rt.update(|_, tx| tx.clear_text_selection());
    w.waits(0.1);
    w.chord(COMMENT, false);
    assert_eq!(quoted(&w), ["The answer."]);
    w.key(Key::Escape);
    // So is what the button under the turn is for.
    hits(&mut w, "comment-answer");
    assert_eq!(quoted(&w), ["The answer."]);
    w.key(Key::Escape);
    // With words around it that are not the model's, only its own are quoted.
    selects(&mut w, "The answer.", "Skel · An aside");
    hits(&mut w, "comment-selection");
    assert_eq!(quoted(&w), ["The answer."]);
}

#[test]
fn each_turn_has_a_button_for_its_answer() {
    let said = |at: usize| {
        let answer = format!("Answer {at}.");
        [Said::Person(format!("before {at}")), Said::Model(answer)]
    };
    let session = Session {
        before: 4,
        earlier: (0..3).flat_map(said).collect(),
        ..saved("a")
    };
    let mut w = Window::opened(WIDE_ENOUGH, session);
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("Now".into()));
    w.happens(Event::Text("First I look.".into()));
    for event in runs("a", "ls", 0) {
        w.happens(event);
    }
    let buttons = |w: &Window| {
        let all = w.rt.elements();
        let own = all
            .iter()
            .filter(|own| own.key.as_deref() == Some("comment-answer"));
        own.map(|own| (own.rect[0] + 20.0, own.rect[1] + 12.0, own.opacity))
            .collect::<Vec<_>>()
    };
    // None is under a turn that still runs.
    assert_eq!(buttons(&w).len(), 3);
    w.happens(Event::Answer("Answer now.".into()));
    w.happens(done());
    w.waits(0.5);
    let all = buttons(&w);
    let seen: Vec<_> = all.iter().map(|own| own.2).collect();
    assert_eq!(
        seen,
        [0.0, 0.0, 0.0, 1.0],
        "those of older turns wait for the pointer"
    );
    w.rt.pointer_move(all[1].0, all[1].1);
    w.waits(0.5);
    assert_eq!(buttons(&w)[1].2, 1.0);
    for (at, answer) in [(1, "Answer 1."), (3, "Answer now.")] {
        let (x, y, _) = buttons(&w)[at];
        presses_at(&mut w, x, y);
        assert_eq!(quoted(&w), [answer]);
        w.key(Key::Escape);
    }
    // Once there is a later turn it waits for the pointer like the others.
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("And then?".into()));
    w.rt.pointer_move(5.0, 5.0);
    w.waits(1.0);
    let seen: Vec<_> = buttons(&w).iter().map(|own| own.2).collect();
    assert_eq!(seen, [0.0; 4]);
    // Of what was said before the last step the passage can be commented.
    selects(&mut w, "First I look.", "First I look.");
    hits(&mut w, "comment-selection");
    assert_eq!(quoted(&w), ["First I look."]);
    w.key(Key::Escape);
    // Those of older turns are seen with the keys on them too.
    let shown = |w: &Window| {
        let all = w.rt.elements();
        let own = all.iter().find(|own| own.focused);
        own.map(|own| (own.key.clone().unwrap_or_default(), own.opacity))
    };
    let mut passed = vec![];
    while shown(&w).is_none_or(|(key, _)| key != "comment-answer") {
        w.rt.key(KeyEvent {
            key: Key::Tab,
            mods: SHIFT,
        });
        w.waits(0.5);
        passed.extend(shown(&w));
        assert!(passed.len() < 20, "{passed:?}");
    }
    assert_eq!(shown(&w).unwrap().1, 1.0);
}

#[test]
fn comments_on_answers_and_on_changes_go_out_together() {
    let mut w = changed();
    w.happens(Event::Answer("All of it is done.".into()));
    w.waits(0.3);
    comments(&mut w, "b.rs", Side::New, 2, "Sort these.");
    w.key(Key::Enter);
    // Beside the changes it is not said twice.
    assert!(!w.has("comments") && w.has("notes-send"));
    // The key for a comment is for the lines while those have the keys.
    w.chord('l', false);
    remarks(&mut w, "Is it?");
    assert!(w.has("comment-answer-0") && !w.has("comment-line-0"));
    assert!(w.reads("Send 2 comments"));
    // Without them it is listed with the others.
    w.rt.update(App::toggle_changes);
    w.waits(0.2);
    assert!(w.has("comment-answer-0") && w.has("comment-line-0") && !w.has("notes-send"));
    assert!(w.reads("b.rs, line 2: beta") && w.reads("Sort these."));
    w.chord(COMMENT, false);
    w.types("One more.");
    assert!(w.reads("Send 3 comments"));
    // The one that is still being written goes along.
    hits(&mut w, "comments-send");
    let said = "My comments on your answers and your changes:

On your whole answer:
> All of it is done.

Is it?

On your whole answer:
> All of it is done.

One more.

b.rs, line 2:
> beta

Sort these.";
    assert_eq!(w.told(), sent(said));
    assert!(!w.has("comments") && w.rt.state.edit.focused);
}

#[test]
fn the_palette_sends_the_comments_that_wait() {
    let mut w = answered(WIDE_ENOUGH);
    let sends = |w: &mut Window| {
        w.chord('k', false);
        w.waits(0.2);
        w.types("send your comments");
        w.key(Key::Enter);
        w.waits(0.2);
    };
    // There is none, so it is not offered.
    sends(&mut w);
    assert_eq!(w.told(), []);
    w.key(Key::Escape);
    w.waits(0.2);
    remarks(&mut w, "One.");
    sends(&mut w);
    assert!(told(&w).ends_with("\n\nOne."));
}

#[test]
fn each_comment_can_be_removed_where_it_is_listed() {
    let mut w = changed();
    w.happens(Event::Answer("Done.".into()));
    comments(&mut w, "a.rs", Side::New, 2, "On a line.");
    w.key(Key::Enter);
    w.rt.update(App::toggle_changes);
    remarks(&mut w, "One.");
    remarks(&mut w, "Two.");
    remarks(&mut w, "  ");
    assert_eq!(w.rt.state.notes.kept(), 3);
    hits(&mut w, "comment-answer-0/comment-remove");
    assert!(!w.reads("One.") && w.reads("Two.") && w.reads("On a line."));
    // By key: the message box has the keys then, and nothing was sent.
    tabs_back_to(&mut w, "comments-send");
    let mut found = vec![];
    while w.rt.state.notes.kept() > 1 {
        w.rt.key(KeyEvent {
            key: Key::Tab,
            mods: SHIFT,
        });
        w.waits(0.05);
        found.push(w.focused());
        assert!(found.len() < 4, "{found:?}");
        if w.focused() == "comment-remove" {
            w.key(Key::Enter);
        }
    }
    assert!(w.reads("Two.") && !w.reads("On a line."));
    assert!(w.rt.state.edit.focused && w.told().is_empty());
}

#[test]
fn comments_are_sent_while_a_turn_runs() {
    let mut w = answered(WIDE_ENOUGH);
    w.happens(Event::TurnStarted);
    w.happens(Event::Heard("Go on".into()));
    w.happens(Event::Text("I remove the old test.".into()));
    for event in runs("a", "ls", 0) {
        w.happens(event);
    }
    // What it said on the way is the last thing that it said, and it hears of it at once.
    remarks(&mut w, "Keep it.");
    hits(&mut w, "comments-send");
    let said = "My comments on your answers:

On your whole answer:
> I remove the old test.

Keep it.";
    assert_eq!(w.told(), sent(said));
    // One that is sent while an answer is being written waits, and does not cut it off.
    remarks(&mut w, "Both of them.");
    writes(&mut w, "And now");
    hits(&mut w, "comments-send");
    assert_eq!(w.told(), []);
    assert!(w.reads("queued"));
    w.happens(Event::Answer("And now it is done.".into()));
    let said = said.replace("Keep it.", "Both of them.");
    assert_eq!(w.told(), sent(&said));
}

#[test]
fn a_comment_on_an_answer_keeps_the_keys_from_a_question() {
    // With room for both, and in a window that has none.
    for low in [false, true] {
        let mut w = answered((900.0, if low { 420.0 } else { 760.0 }));
        w.happens(Event::TurnStarted);
        remarks(&mut w, "Kept.");
        w.chord(COMMENT, false);
        w.types("Use ");
        w.is_asked(1, &[]);
        assert_eq!(w.has("remark-box"), !low);
        assert!(!w.rt.state.card_has_keys && !w.has("comments-send"));
        w.types("1");
        // Enter ends the comment, or sends what went into the message box. If it is pressed twice,
        // the second one is no answer either.
        w.key(Key::Enter);
        w.key(Key::Enter);
        assert_eq!(w.rt.state.talk.as_ref().unwrap().front(), Some(1), "{low}");
        let told = if low { sent("1") } else { vec![] };
        assert_eq!(w.told(), told, "{low}");
        // The answers stay in the window.
        let down = w.rt.viewport().1;
        for key in ["answer-1", "answer-3", "ask-hint"] {
            assert!(w.rt.find(key).unwrap().1 < down, "{key} {low}");
        }
        w.happens(Event::Withdrawn { id: 1 });
        w.waits(0.2);
        // Nothing of it is lost, and all is listed again.
        assert_eq!(w.has("remark-box"), low);
        assert_eq!(w.rt.state.notes.count(), 2);
        assert!(w.has("comments-send") && w.reads("Kept."));
        if low {
            w.chord(COMMENT, false);
            w.types("two.");
            w.key(Key::Enter);
            assert!(w.reads("Use two."));
        }
    }
}

#[test]
fn escape_is_the_comments_in_its_box_and_the_questions_after_that() {
    let mut w = answered(WIDE_ENOUGH);
    w.happens(Event::TurnStarted);
    w.chord(COMMENT, false);
    w.types("x");
    w.is_asked(1, &[]);
    assert!(w.reads("click an answer, or tab to this request"));
    w.key(Key::Escape);
    assert!(!w.has("remark-box") && w.told().is_empty());
    w.waits(1.0);
    w.key(Key::Escape);
    assert_eq!(w.told(), answers(1, false));
}

#[test]
fn comments_stay_with_a_session_that_goes_aside() {
    let mut w = answered(WIDE_ENOUGH);
    remarks(&mut w, "Kept.");
    selects(&mut w, "The test fails", "The test fails");
    hits(&mut w, "comment-selection");
    w.types("half ");
    w.click("new-session");
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| app.engine = Some(engine));
    let other = Down::Opened {
        run: Run("two".into()),
        session: Box::new(saved("b")),
    };
    says.send(Word::Says(other)).unwrap();
    says.send(Word::Says(Down::Event(Event::Answer("Another.".into()))))
        .unwrap();
    w.waits(0.3);
    // None of it is in the other one, and what is typed there is its own.
    assert!(!w.has("comments") && w.rt.state.notes.count() == 0);
    w.types("for b");
    assert_eq!(w.written(), "for b");
    w.click("saved-a");
    w.waits(0.3);
    assert!(w.has("comment-answer-0") && w.has("remark-box"));
    assert_eq!(w.focused(), REMARK);
    w.types("said");
    w.key(Key::Enter);
    hits(&mut w, "comments-send");
    let said = "My comments on your answers:

On your whole answer:
> The test **fails** because `end` was 0.
> 
> 1. First point
> [10 more lines]

Kept.

In your answer:
> The test fails because end was 0.

half said";
    assert_eq!(w.told(), sent(said));
    assert!(requests(&asked, "two").is_empty());
}

#[test]
fn comments_on_answers_that_were_not_sent_are_a_draft_too() {
    let mut w = answered(WIDE_ENOUGH);
    w.rt.update(|app, _| app.edit = TextEdit::new("And this."));
    w.chord(COMMENT, false);
    w.types("Smaller.");
    w.goes_to(saved("b"));
    assert!(w.written().is_empty() && !w.has("comments"));
    w.goes_to(saved("a"));
    let draft = "My comments on your answers:

On your whole answer:
> The test **fails** because `end` was 0.
> 
> 1. First point
> [10 more lines]

Smaller.

And this.";
    assert_eq!(w.written(), draft);
}

#[test]
fn the_keys_come_back_to_a_comment_that_is_being_written() {
    let mut w = answered(WIDE_ENOUGH);
    w.chord(COMMENT, false);
    w.types("one");
    for closes in ['k', 'f'] {
        w.chord(closes, false);
        w.waits(0.3);
        w.types("zz");
        w.key(Key::Escape);
        w.waits(0.3);
        assert_eq!(w.focused(), REMARK, "{closes}");
    }
    // To the message they go by their own key, and the key for the comment goes back.
    w.chord('l', false);
    w.types("m");
    w.chord(COMMENT, false);
    w.types(" two");
    assert_eq!(
        (w.written(), w.rt.state.notes.words.text.as_str()),
        ("m", "one two")
    );
    // Another passage is another comment, and this one is kept.
    selects(&mut w, "Second point", "Second point");
    hits(&mut w, "comment-selection");
    assert!(w.has("comment-answer-0") && w.reads("one two"));
    assert_eq!(quoted(&w), ["2. Second point"]);
}

#[test]
fn a_key_on_the_lines_of_the_changes_comments_there() {
    let mut w = changed();
    w.happens(Event::Answer("Done.".into()));
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    w.key(Key::Down);
    w.chord(COMMENT, false);
    w.waits(0.2);
    assert!(w.focused() == NOTE && !w.has("remark-box"));
    w.types("Here.");
    w.key(Key::Enter);
    w.rt.update(|app, tx| app.send_notes(tx));
    let said = told(&w);
    assert!(
        said.starts_with("My comments on your changes:\n\na.rs, line 2"),
        "{said}"
    );
}

#[test]
fn comments_are_made_and_sent_in_a_narrow_window() {
    let mut w = answered((480.0, 700.0));
    let across = w.rt.viewport().0;
    // What lies over the session makes way for the comment.
    for open in [App::toggle_changes, App::toggle_side] {
        w.rt.update(open);
        w.waits(0.3);
        w.chord(COMMENT, false);
        w.waits(0.3);
        assert!(!w.rt.state.covered() && w.focused() == REMARK);
        w.types("Narrow.");
        w.key(Key::Enter);
    }
    selects(&mut w, "Second point", "Second point");
    let (x, _) = w.rt.find("comment-selection").expect("the button");
    assert!(x > 40.0 && x < across - 40.0, "{x} of {across}");
    w.rt.update(App::toggle_side);
    w.waits(0.3);
    assert!(!w.has("comment-selection"), "it lies over the list");
    w.rt.update(App::toggle_side);
    w.waits(0.3);
    selects(&mut w, "Second point", "Second point");
    hits(&mut w, "comment-selection");
    for key in ["remark", "remark-add", "remark-cancel", "comments-send"] {
        let (x, y) = w.rt.find(key).expect(key);
        assert!(x < across - 10.0 && y < 700.0, "{key} is at {x} {y}");
    }
    hits(&mut w, "remark-cancel");
    hits(&mut w, "comments-send");
    assert_eq!(w.told().len(), 1);
}

#[test]
fn every_part_of_it_can_be_read_out() {
    for size in [(1100.0, 760.0), (480.0, 700.0)] {
        for look in [Look::Light, Look::Dark] {
            let mut w = answered(size);
            w.rt.update(move |app, tx| app.set_look(look, tx));
            remarks(&mut w, "One.");
            remarks(
                &mut w,
                "Two of them, and this one is long enough for a second line of its own.",
            );
            selects(&mut w, "First point", "First point");
            let audit = |w: &mut Window| {
                let mut found = w.rt.a11y_audit();
                // OpenCode's own rows of a session have small buttons.
                found.retain(|own| {
                    let key = own.key.as_deref().unwrap_or_default();
                    key.starts_with("comment") || key.starts_with("remark")
                });
                assert!(found.is_empty(), "{size:?}: {found:#?}");
            };
            assert!(w.has("comment-selection"));
            audit(&mut w);
            hits(&mut w, "comment-selection");
            audit(&mut w);
            let all = w.rt.elements();
            let named = |name: &str| {
                all.iter()
                    .any(|own| own.accessible_name.as_deref() == Some(name))
            };
            for name in [
                "Unsent comments",
                "Your comment on: 1. First point",
                "Add comment",
                "Remove the comment: One.",
                "Comment on this answer",
                "Send 2 comments",
            ] {
                assert!(named(name), "{name} at {size:?}");
            }
        }
    }
}

#[test]
fn a_session_that_ended_takes_no_comment() {
    let mut w = answered(WIDE_ENOUGH);
    remarks(&mut w, "Kept.");
    w.says.send(Word::Gone(Some("why".into()))).unwrap();
    w.waits(0.5);
    // It is still seen, and comes back as a draft when the session goes on.
    assert!(w.has("comment-answer-0") && !w.has("comments-send"));
    assert!(!w.has("comment-answer"));
    w.chord(COMMENT, false);
    assert!(!w.has("remark-box"));
    w.rt.update(|app, tx| app.fresh(tx));
    let draft = w.rt.state.drafts.of("a").unwrap();
    assert!(draft.ends_with("\nKept."), "{draft}");
}

#[test]
fn a_comment_that_has_no_room_beside_a_question_answers_nothing() {
    let mut w = answered((900.0, 530.0));
    w.happens(Event::TurnStarted);
    w.is_asked(1, &[]);
    assert!(w.rt.state.card_has_keys);
    // What they type next was meant for the comment, also when it is a key that answers.
    w.chord(COMMENT, false);
    assert!(!w.has("remark-box") && w.reads("Answer Skel's question first"));
    w.types("1");
    assert!(has_written(&w, "1") && w.told().is_empty());
    let down = w.rt.viewport().1;
    for key in ["answer-1", "answer-3", "ask-hint"] {
        assert!(w.rt.find(key).unwrap().1 < down, "{key}");
    }
    // The button beside what is selected is the same.
    w.key(Key::Backspace);
    w.waits(6.0);
    assert!(!w.has("no-comment"));
    w.rt.wheel(500.0, 100.0, 60.0);
    w.waits(0.3);
    selects(&mut w, "one", "one");
    hits(&mut w, "comment-selection");
    assert!(!w.has("remark-box") && w.reads("Answer Skel's question first"));
    w.types("1");
    assert!(has_written(&w, "1") && w.told().is_empty());
    assert_eq!(w.rt.state.talk.as_ref().unwrap().front(), Some(1));
}

#[test]
fn what_is_typed_right_after_the_key_is_the_comments_and_no_answer() {
    let mut w = answered(WIDE_ENOUGH);
    w.happens(Event::TurnStarted);
    w.is_asked(1, &[]);
    assert!(w.rt.state.card_has_keys);
    // Nothing is drawn between the two.
    w.rt.key(chord(COMMENT, false));
    w.rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::NONE,
    });
    w.waits(0.2);
    assert_eq!((w.focused(), w.told()), (REMARK.to_owned(), vec![]));
    assert_eq!(w.rt.state.notes.words.text, "1");
}

#[test]
fn the_keys_go_back_to_the_box_that_had_them() {
    let mut w = answered(WIDE_ENOUGH);
    let opens_and_closes = |w: &mut Window| {
        for opens in ['k', 'f'] {
            w.chord(opens, false);
            w.waits(0.3);
            w.key(Key::Escape);
            w.waits(0.3);
        }
    };
    w.chord(COMMENT, false);
    w.types("a");
    opens_and_closes(&mut w);
    assert_eq!(w.focused(), REMARK);
    // By key to the message box, and by pointer.
    w.chord('l', false);
    w.types("b");
    opens_and_closes(&mut w);
    assert_eq!(w.focused(), "prompt");
    w.chord(COMMENT, false);
    w.waits(0.1);
    hits(&mut w, "prompt");
    opens_and_closes(&mut w);
    assert_eq!(w.focused(), "prompt");
    // The same after a question.
    w.happens(Event::TurnStarted);
    w.is_asked(1, &[]);
    hits(&mut w, "answer-1");
    w.happens(Event::Withdrawn { id: 1 });
    w.types("c");
    assert_eq!(w.written(), "bc");
    assert_eq!(w.rt.state.notes.words.text, "a");
}

#[test]
fn the_button_beside_a_selection_goes_with_the_selection() {
    let mut w = changed();
    w.happens(Event::Answer("All of it is done.".into()));
    w.waits(0.3);
    // The keys go elsewhere, and what was selected is not any more.
    selects(&mut w, "All of it", "All of it");
    assert!(w.has("comment-selection"));
    w.rt.update(|app, tx| app.enter_changes(tx));
    w.waits(0.1);
    assert!(w.rt.state.lines_have_keys && !w.has("comment-selection"));
    // What is selected in the changes is no answer.
    selects(&mut w, "All of it", "All of it");
    let all = w.rt.elements();
    let line = all.iter().find(|own| {
        let text = own.text.as_deref().unwrap_or_default();
        own.path.contains("changes") && text.contains("beta")
    });
    let [x, y, _, _] = line.expect("a line of the changes").rect;
    drags(&mut w, (x + 1.0, y + 8.0), (x + 60.0, y + 8.0));
    assert!(!w.has("comment-selection"));
}

#[test]
fn the_button_beside_a_selection_stays_in_the_view_and_scrolls_with_it() {
    let mut w = answered((900.0, 420.0));
    selects(&mut w, "one", "one");
    let button = |w: &Window| w.rt.find("comment-selection");
    let at = button(&w).expect("the button");
    let port = |w: &Window| {
        let all = w.rt.elements();
        let own = all
            .iter()
            .find(|own| own.key.as_deref() == Some("scroll-a-r"));
        own.unwrap().rect
    };
    // As the view is scrolled it stays in it, and it goes when the words are out of sight.
    let mut seen = 0;
    for _ in 0..40 {
        w.rt.wheel(500.0, 150.0, 20.0);
        w.waits(0.1);
        let Some((_, y)) = button(&w) else {
            break;
        };
        let [_, top, _, down] = port(&w);
        assert!(y > top && y < top + down, "{y} in {top} {down}");
        seen += 1;
    }
    assert!(seen > 2 && button(&w).is_none(), "{seen}");
    for _ in 0..seen + 1 {
        w.rt.wheel(500.0, 150.0, -20.0);
        w.waits(0.1);
    }
    assert_eq!(button(&w), Some(at));
}

#[test]
fn the_button_under_an_answer_is_on_the_line_of_the_one_that_copies_it() {
    let ends = [
        "Words.",
        "1. one\n2. two",
        "## A heading",
        "```\ncode\n```",
        "| A |\n| --- |\n| one |",
    ];
    for end in ends {
        let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
        for _ in 0..2 {
            w.happens(Event::TurnStarted);
            w.happens(Event::Heard("Go on".into()));
            w.happens(Event::Answer(format!("First this.\n\n{end}")));
            w.happens(done());
        }
        w.waits(0.5);
        let all = w.rt.elements();
        let of = |key: &str| {
            let own = all.iter().filter(|own| own.key.as_deref() == Some(key));
            let own = own.filter(|own| own.path.contains("/tail-"));
            own.map(|own| (own.rect[1] + own.rect[3] / 2.0, own.rect[0] + own.rect[2]))
                .collect::<Vec<_>>()
        };
        let (copies, comments, lines) = (of("copy"), of("comment-answer"), of("reply-footer"));
        assert_eq!((copies.len(), comments.len()), (2, 2), "{end}");
        for ((copy, own), line) in copies.iter().zip(&comments).zip(&lines) {
            assert!((copy.0 - own.0).abs() <= 2.0, "{end}: {copy:?} {own:?}");
            assert!((line.1 - own.1).abs() <= 1.0, "{end}: {line:?} {own:?}");
        }
    }
}

#[test]
fn a_long_passage_is_cut() {
    let mut w = Window::opened(WIDE_ENOUGH, saved("a"));
    let long = "word ".repeat(100);
    let answer = format!("  {long}the end.\n\n\n\nTwo.\n\n- three\n- four\n- five\n- six\n- seven");
    w.happens(Event::Answer(answer));
    w.waits(0.5);
    w.chord(COMMENT, false);
    let whole = quoted(&w);
    assert_eq!(whole.len(), 4, "{whole:?}");
    assert!(whole[0].contains(" … ") && whole[0].ends_with(" the end."));
    assert!(whole[0].chars().count() < 310 && whole[1].is_empty());
    assert_eq!(whole[2..], ["Two.", "[6 more lines]"]);
    w.key(Key::Escape);
    // Of a passage the last line is there too, which says where it ends.
    selects(&mut w, "word", "seven");
    hits(&mut w, "comment-selection");
    let part = quoted(&w);
    assert_eq!(part.len(), 6, "{part:?}");
    assert!(
        part[4].ends_with(" more lines]") && part[5].ends_with("seven"),
        "{part:?}"
    );
}

#[test]
fn many_comments_leave_room_for_the_message() {
    for size in [(1100.0, 760.0), (480.0, 420.0)] {
        let mut w = answered(size);
        for at in 0..30 {
            remarks(&mut w, &format!("Comment {at}."));
        }
        let down = size.1;
        for key in ["comments-send", "prompt"] {
            let (_, y) = w.rt.find(key).expect(key);
            assert!(y < down - 20.0, "{key} is at {y} of {down}");
        }
        assert!(w.reads("Send 30 comments"));
        // Nor does a long one push it out while it is written. The line that is written is in sight.
        w.chord(COMMENT, false);
        writes_lines(&mut w, 20);
        for key in ["comments-send", "prompt"] {
            let (_, y) = w.rt.find(key).expect(key);
            assert!(y < down - 20.0, "{key} is at {y} of {down}");
        }
        let all = w.rt.elements();
        let of = |key: &str| {
            let own = all.iter().find(|own| own.key.as_deref() == Some(key));
            let [_, y, _, high] = own.expect(key).rect;
            (y, y + high)
        };
        let ((_, last), port) = (of(REMARK), of("remark-words"));
        assert!(
            port.1 - port.0 > 40.0 && last < port.1 + 10.0,
            "{last} {port:?}"
        );
        w.key(Key::Escape);
        // The session is still seen over them.
        let all = w.rt.elements();
        let port = all
            .iter()
            .find(|own| own.key.as_deref() == Some("scroll-a-r"));
        assert!(port.unwrap().rect[3] > 80.0, "{:?}", port.unwrap().rect);
    }
}

#[test]
fn comments_of_a_session_aside_are_a_draft_when_the_window_closes() {
    let mut w = answered(WIDE_ENOUGH);
    remarks(&mut w, "Kept.");
    w.chord(COMMENT, false);
    w.types("Half");
    w.click("new-session");
    w.rt.update(|app, _| app.quit());
    let draft = w.rt.state.drafts.of("a").unwrap();
    assert!(
        draft.contains("\nKept.") && draft.ends_with("\nHalf"),
        "{draft}"
    );
}

#[test]
fn a_selection_that_is_longer_than_the_view_has_its_button_in_it() {
    let mut w = Window::opened((900.0, 500.0), saved("a"));
    let lines = (0..60).map(|line| format!("Line {line}."));
    let lines: Vec<_> = lines.collect();
    w.happens(Event::Answer(lines.join("\n\n")));
    w.waits(0.5);
    w.rt.wheel(600.0, 150.0, 900.0);
    w.waits(0.3);
    let all = w.rt.elements();
    let port = all
        .iter()
        .find(|own| own.key.as_deref() == Some("scroll-a-r"));
    let [_, top, _, high] = port.unwrap().rect;
    let seen = all.iter().find(|own| {
        let line = own.text.as_deref().unwrap_or_default();
        line.starts_with("Line ") && own.rect[1] > top + high / 2.0
    });
    let [x, y, _, _] = seen.expect("a line in the view").rect;
    // The pointer stays, and the view goes on under it.
    let (x, y) = (x + 2.0, y + 9.0);
    w.rt.pointer_move(x, y);
    w.rt.pointer_down(x, y);
    w.rt.pointer_move(x + 30.0, y);
    w.waits(0.05);
    w.rt.wheel(x, y, -500.0);
    w.waits(0.1);
    w.rt.pointer_move(x + 40.0, y);
    w.waits(0.1);
    w.rt.pointer_up(x + 40.0, y);
    w.rt.wheel(x, y, 250.0);
    w.waits(0.3);
    let (_, y) = w.rt.find("comment-selection").expect("the button");
    assert!(y > top && y < top + high, "{y} is not in {top} {high}");
    hits(&mut w, "comment-selection");
    assert!(quoted(&w).iter().any(|line| line.ends_with(" more lines]")));
}

#[test]
fn the_box_of_a_comment_takes_its_room_from_the_request() {
    let command: Vec<_> = (0..200).map(|at| format!("echo {at}")).collect();
    let hint = |lines: usize, down: f32| {
        let mut w = answered((900.0, down));
        w.happens(Event::TurnStarted);
        if lines > 0 {
            w.chord(COMMENT, false);
            writes_lines(&mut w, lines);
        }
        w.happens(Event::Ask(Ask {
            id: 1,
            title: "Run this command?".into(),
            subject: Subject::Command(command.join("\n")),
            facts: vec![],
            lasting: None,
        }));
        w.is_shown(1);
        w.waits(1.0);
        assert_eq!(w.has("remark-box"), lines > 0);
        w.rt.find("ask-hint").expect("the hint").1
    };
    // The answers are no lower than without it, down to the lowest window that has room for it, and
    // however much is written there.
    for down in [540.0, 640.0, 760.0] {
        let without = hint(0, down);
        for lines in [1, 20] {
            let with = hint(lines, down);
            assert!(with < without + 1.0, "{lines} lines: {with} {without}");
        }
    }
}

#[test]
fn a_comment_that_went_aside_takes_no_keys_from_the_questions_there() {
    let mut w = answered((900.0, 420.0));
    w.happens(Event::TurnStarted);
    w.chord(COMMENT, false);
    w.types("half");
    // By key, so that they are in the box until then.
    w.chord('n', false);
    w.happens(ask(1, "ls", &[]));
    w.happens(ask(2, "ls", &[]));
    w.click("saved-a");
    // There is no room for the box, so the questions have the keys, one after the other.
    for id in [1, 2] {
        w.is_shown(id);
        w.waits(1.0);
        assert!(w.rt.state.card_has_keys, "{id}");
        w.key(Key::Text("1".into()));
        assert_eq!(w.told(), answers(id, true));
    }
    w.waits(0.3);
    assert_eq!(w.focused(), REMARK);
    assert_eq!(w.rt.state.notes.words.text, "half");
}

#[test]
fn a_space_between_two_words_is_nothing_to_comment_on() {
    let mut w = answered(WIDE_ENOUGH);
    w.tabs_to("timeline");
    // By key to the end of the first word, and over the space after it.
    let after_a_word = |w: &mut Window| {
        let own = w.rt.text_selection();
        own.is_some_and(|(path, at)| {
            path.contains("/t-step") && path.ends_with("/b0") && at == (3..3)
        })
    };
    for _ in 0..200 {
        if after_a_word(&mut w) {
            break;
        }
        w.key(Key::Right);
    }
    assert!(after_a_word(&mut w));
    let right = KeyEvent {
        key: Key::Right,
        mods: SHIFT,
    };
    w.rt.key(right.clone());
    w.waits(0.1);
    assert!(w.rt.text_selection().is_some() && !w.has("comment-selection"));
    // The key is for the whole answer then, as without a selection.
    w.chord(COMMENT, false);
    w.waits(0.1);
    assert!(
        w.rt.state
            .notes
            .on
            .as_ref()
            .is_some_and(|on| !on.whole().is_empty())
    );
    w.key(Key::Escape);
}

/// The button counts one that is nowhere to be seen, and sends it as far as it was written.
#[test]
fn every_comment_that_is_sent_is_listed() {
    for hides in ["the side is closed", "a file is in front"] {
        let mut w = changed();
        for event in [
            Event::Heard("Fix it".into()),
            Event::Answer("Done.".into()),
            done(),
        ] {
            w.happens(event);
        }
        comments(&mut w, "b.rs", Side::New, 2, "I am not sure whe");
        match hides {
            "the side is closed" => w.rt.update(App::toggle_changes),
            _ => {
                w.rt.update(|app, tx| app.open_file(Path::new("etc/hostname"), None, tx))
            }
        }
        w.waits(0.3);
        remarks(&mut w, "Shorter.");
        assert!(w.reads("Send 2 comments"));
        let shown = w.reads("I am not sure whe");
        hits(&mut w, "comments-send");
        let sent = told(&w).contains("I am not sure whe");
        assert!(shown || !sent, "{hides}");
    }
}

/// The palette takes the selection away as it opens, so its entry never comments on one.
#[test]
fn the_palette_does_what_it_says_of_a_comment() {
    let mut w = answered(WIDE_ENOUGH);
    selects(&mut w, "Second point", "Second point");
    w.chord('k', false);
    w.waits(0.2);
    w.types("comment on the last answer");
    let says = w.reads("or on what you selected");
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!(quoted(&w) == ["2. Second point"], says);
}
