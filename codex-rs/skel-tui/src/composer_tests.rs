use crate::text::Line;
use crate::text::Span;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use super::*;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn with(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn typed(composer: &mut Composer, text: &str) {
    for c in text.chars() {
        composer.key(key(KeyCode::Char(c)));
    }
}

fn shown(composer: &Composer, width: usize) -> (String, (usize, usize)) {
    let (lines, cursor) = composer.render(&Span::raw("❯ "), "Type a task", width);
    let text = lines.iter().map(Line::plain).collect::<Vec<_>>().join("\n");
    (text, cursor)
}

#[test]
fn enter_sends_and_remembers() {
    let mut composer = Composer::default();
    typed(&mut composer, "fix the tests");
    assert_eq!(
        composer.key(key(KeyCode::Enter)),
        Some("fix the tests".into())
    );
    assert!(composer.is_empty());
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), "fix the tests");
    composer.key(key(KeyCode::Down));
    assert_eq!(composer.text(), "");
}

#[test]
fn new_lines_come_from_shift_enter_ctrl_j_a_backslash_and_a_paste() {
    let mut composer = Composer::default();
    typed(&mut composer, "one");
    composer.key(with(KeyCode::Enter, KeyModifiers::SHIFT));
    typed(&mut composer, "two");
    composer.key(with(KeyCode::Char('j'), KeyModifiers::CONTROL));
    typed(&mut composer, "three\\");
    composer.key(key(KeyCode::Enter));
    composer.paste("four\r\nfive");
    assert_eq!(
        composer.key(key(KeyCode::Enter)),
        Some("one\ntwo\nthree\nfour\nfive".into())
    );
}

#[test]
fn clipboard_text_uses_marks_and_restores_only_marks_still_present() {
    let mut composer = Composer::default();
    composer.paste_marked("\u{0000}");
    assert!(composer.is_empty(), "empty clipboard text adds no mark");
    typed(&mut composer, "fix");
    composer.paste_marked("one\r\ntwo");
    composer.paste_marked("three\nfour");
    assert_eq!(composer.text(), "fix [Paste: 2 lines] [Paste #2: 2 lines] ");
    // The space after the mark, then the mark whole: a part of one would be sent as it reads.
    composer.key(key(KeyCode::Backspace));
    composer.key(key(KeyCode::Backspace));
    assert_eq!(composer.text(), "fix [Paste: 2 lines] ");
    let sent = composer.key(key(KeyCode::Enter)).expect("sent text");
    assert_eq!(composer.take_pasted(&sent), "fix one\ntwo ");
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), "fix one\ntwo ");
}

#[test]
fn pasted_mark_text_is_not_expanded_again() {
    let mut composer = Composer::default();
    composer.paste_marked("literal [Paste #2: 5 characters]");
    composer.paste_marked("other");
    let sent = composer.key(key(KeyCode::Enter)).expect("sent text");
    assert_eq!(
        composer.take_pasted(&sent),
        "literal [Paste #2: 5 characters] other "
    );
}

#[test]
fn a_mark_is_passed_and_deleted_whole() {
    let mut c = Composer::default();
    typed(&mut c, "see");
    c.paste_marked("one\ntwo");
    typed(&mut c, "now");
    let mark = "[Paste: 2 lines]";
    c.key(with(KeyCode::Left, KeyModifiers::ALT));
    c.key(key(KeyCode::Left));
    c.key(key(KeyCode::Left));
    typed(&mut c, "it ");
    assert_eq!(c.text(), format!("see it {mark} now"), "left goes over it");
    c.key(key(KeyCode::Right));
    typed(&mut c, ",");
    assert_eq!(
        c.text(),
        format!("see it {mark}, now"),
        "right goes over it"
    );
    c.key(key(KeyCode::Backspace));
    c.key(with(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(c.text(), "see it  now", "the word before it stays");
    c.paste_marked("three\nfour");
    c.key(key(KeyCode::Backspace));
    c.key(key(KeyCode::Left));
    c.key(key(KeyCode::Delete));
    assert_eq!(c.text(), "see it  now");
}

#[test]
fn an_edit_is_undone_a_word_or_a_deletion_at_a_time() {
    let mut c = Composer::default();
    let undo = || with(KeyCode::Char('7'), KeyModifiers::CONTROL);
    typed(&mut c, "run the tests");
    c.key(with(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(c.text(), "");
    c.key(undo());
    assert_eq!(c.text(), "run the tests", "what Ctrl-U cleared comes back");
    typed(&mut c, "!");
    assert_eq!(c.text(), "run the tests!", "with the cursor where it was");
    c.key(undo());
    c.key(undo());
    assert_eq!(c.text(), "run the", "then what was typed, by word");
    c.paste_marked("one\ntwo");
    c.key(key(KeyCode::Backspace));
    c.key(key(KeyCode::Backspace));
    c.key(undo());
    let sent = c.key(key(KeyCode::Enter)).expect("sent text");
    assert_eq!(c.take_pasted(&sent), "run the one\ntwo");
    // What was sent is not brought back: ↑ does that.
    c.key(undo());
    assert_eq!(c.text(), "");
}

#[test]
fn the_cursor_moves_by_character_word_and_line() {
    let mut composer = Composer::default();
    typed(&mut composer, "run cargo test");
    composer.key(with(KeyCode::Left, KeyModifiers::ALT));
    typed(&mut composer, "the ");
    assert_eq!(composer.text(), "run cargo the test");
    composer.key(with(KeyCode::Char('a'), KeyModifiers::CONTROL));
    composer.key(with(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), "");
    typed(&mut composer, "a b c");
    composer.key(with(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), "a b ");
    composer.key(key(KeyCode::Backspace));
    assert_eq!(composer.text(), "a b");
}

#[test]
fn up_and_down_move_between_lines_before_walking_the_history() {
    let mut composer = Composer::default();
    typed(&mut composer, "earlier");
    composer.key(key(KeyCode::Enter));
    composer.paste("first line\nsecond");
    composer.key(key(KeyCode::Up));
    typed(&mut composer, "!");
    assert_eq!(composer.text(), "first !line\nsecond");
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), "earlier");
    composer.key(key(KeyCode::Down));
    assert_eq!(
        composer.text(),
        "first !line\nsecond",
        "what was typed comes back"
    );
}

#[test]
fn it_renders_with_a_placeholder_then_wraps_with_the_cursor_where_it_types() {
    let mut composer = Composer::default();
    assert_eq!(shown(&composer, 20), ("❯ Type a task".into(), (0, 2)));
    typed(&mut composer, "abcdefghijklmnopqrstuvwxyz");
    assert_eq!(
        shown(&composer, 12).0,
        "❯ abcdefghij\n  klmnopqrst\n  uvwxyz"
    );
    assert_eq!(shown(&composer, 12).1, (2, 8));
    for _ in 0..16 {
        composer.key(key(KeyCode::Left));
    }
    assert_eq!(
        shown(&composer, 12).1,
        (1, 2),
        "the first character of a row"
    );
    composer.clear();
    typed(&mut composer, "abcdefghij");
    assert_eq!(
        shown(&composer, 12).1,
        (1, 2),
        "a full row puts the cursor on the next"
    );
}

#[test]
fn wide_characters_keep_their_columns() {
    let mut composer = Composer::default();
    typed(&mut composer, "\u{65e5}\u{672c}\u{8a9e}");
    assert_eq!(shown(&composer, 20).1, (0, 8));
}

#[test]
fn ctrl_r_finds_earlier_entries_with_the_words_typed() {
    let mut composer = Composer::default();
    for entry in [
        "run the tests",
        "fix the parser",
        "run the linter",
        "write docs",
    ] {
        composer.set(entry);
        composer.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    }
    composer.set("run");
    let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
    composer.key(ctrl_r);
    assert_eq!(composer.text(), "run the linter");
    composer.key(ctrl_r);
    assert_eq!(composer.text(), "run the tests");
    composer.key(ctrl_r);
    assert_eq!(composer.text(), "run the tests", "no earlier one: it stays");
}

#[test]
fn ctrl_u_clears_the_line_before_the_cursor_and_no_other() {
    let mut composer = Composer::default();
    typed(&mut composer, "one");
    composer.key(with(KeyCode::Char('j'), KeyModifiers::CONTROL));
    typed(&mut composer, "two words");
    composer.key(with(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), "one\n");
    typed(&mut composer, "ab");
    composer.key(key(KeyCode::Left));
    composer.key(with(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), "one\nb", "the text after the cursor stays");
}

#[test]
fn selection_moves_by_character_word_and_line_and_replaces() {
    let mut c = Composer::default();
    c.set("one 日本 two");
    c.key(with(KeyCode::Left, KeyModifiers::SHIFT | KeyModifiers::ALT));
    assert_eq!(c.selection(), Some(7..10));
    c.key(with(
        KeyCode::Left,
        KeyModifiers::SHIFT | KeyModifiers::CONTROL,
    ));
    assert_eq!(c.selection(), Some(4..10));
    c.key(with(
        KeyCode::Right,
        KeyModifiers::SHIFT | KeyModifiers::CONTROL,
    ));
    assert_eq!(c.selection(), Some(6..10));
    c.paste("X\r\nY");
    assert_eq!(c.text(), "one 日本X\nY");
    c.key(with(KeyCode::Home, KeyModifiers::SHIFT));
    typed(&mut c, "z");
    assert_eq!(c.text(), "one 日本X\nz");
    c.key(with(KeyCode::Home, KeyModifiers::SHIFT));
    c.key(key(KeyCode::Backspace));
    assert_eq!(c.text(), "one 日本X\n");
}

#[test]
fn words_wrap_whole_and_the_cursor_follows_them() {
    let mut composer = Composer::default();
    typed(&mut composer, "fix the parser tests now");
    assert_eq!(shown(&composer, 14).0, "❯ fix the \n  parser tests\n  now");
    assert_eq!(shown(&composer, 14).1, (2, 5), "after the last word");
    for _ in 0..14 {
        composer.key(key(KeyCode::Left));
    }
    assert_eq!(
        shown(&composer, 14).1,
        (1, 4),
        "inside a word that moved down"
    );
}

#[test]
fn selection_deletion_reset_and_rendering() {
    let mut c = Composer::default();
    c.set("abc日本d");
    c.key(with(KeyCode::Home, KeyModifiers::SHIFT));
    let (lines, _) = c.render(&Span::raw("> "), "", 5);
    let selected: String = lines
        .iter()
        .flat_map(|line| &line.spans)
        .filter(|span| span.style.marks & crate::text::REVERSED != 0)
        .map(|span| span.content.as_str())
        .collect();
    assert_eq!(selected, "abc日本d");
    c.key(key(KeyCode::Delete));
    assert_eq!(c.text(), "");
    c.set("hello");
    c.key(with(KeyCode::Left, KeyModifiers::SHIFT));
    c.key(key(KeyCode::Left));
    assert_eq!(c.selection(), None);
    c.key(with(KeyCode::End, KeyModifiers::SHIFT));
    c.set("new");
    typed(&mut c, "!");
    assert_eq!(c.text(), "new!");
    c.key(with(KeyCode::Char('a'), KeyModifiers::CONTROL));
    typed(&mut c, "> ");
    assert_eq!(c.text(), "> new!");
}

#[test]
fn a_paste_mark_replaces_the_selection_with_one_space_around_it() {
    let mut c = Composer::default();
    c.set("foobar baz");
    c.key(key(KeyCode::Home));
    for _ in 0..3 {
        c.key(key(KeyCode::Right));
    }
    for _ in 0..4 {
        c.key(with(KeyCode::Right, KeyModifiers::SHIFT));
    }
    c.paste_marked("long text");
    assert_eq!(c.text(), "foo [Paste: 9 characters] baz");
}

#[test]
fn up_and_down_never_stop_inside_a_mark() {
    let mut c = Composer::default();
    c.paste_marked(&"line\n".repeat(20));
    c.key(with(KeyCode::Enter, KeyModifiers::SHIFT));
    typed(&mut c, "fix this");
    c.key(key(KeyCode::Up));
    typed(&mut c, "x ");
    let sent = c.key(key(KeyCode::Enter)).expect("sent text");
    let sent = c.take_pasted(&sent);
    assert!(sent.starts_with("x line\nline"), "{sent}");
}

#[test]
fn what_could_drive_the_terminal_is_drawn_as_a_stand_in() {
    let mut c = Composer::default();
    c.replace(0, "a\u{1b}]52;c;x\u{7}\u{202e}b");
    let (text, cursor) = shown(&c, 40);
    assert_eq!(text, "❯ a\u{fffd}]52;c;x\u{fffd}\u{fffd}b");
    assert_eq!(cursor, (0, 14));
    assert_eq!(c.text(), "a\u{1b}]52;c;x\u{7}\u{202e}b");
}

#[test]
fn what_is_given_back_is_not_replaced_by_an_earlier_entry() {
    let mut c = Composer::default();
    typed(&mut c, "old");
    c.key(key(KeyCode::Enter));
    c.key(key(KeyCode::Up));
    c.restore("given back");
    c.key(key(KeyCode::Down));
    assert_eq!(c.text(), "given back");
}

#[test]
fn up_and_down_go_by_the_rows_drawn() {
    let mut composer = Composer::default();
    typed(&mut composer, "earlier");
    composer.key(key(KeyCode::Enter));
    typed(&mut composer, "one two three four");
    // The prompt takes two columns: `one two`, `three`, `four`.
    composer.drawn_at(10);
    assert_eq!(shown(&composer, 10).0.lines().count(), 3);
    composer.key(key(KeyCode::Up));
    composer.key(key(KeyCode::Up));
    typed(&mut composer, "!");
    assert_eq!(composer.text(), "one !two three four");
    composer.key(key(KeyCode::Down));
    composer.key(key(KeyCode::Down));
    composer.key(key(KeyCode::Down));
    assert_eq!(composer.text(), "one !two three four");
    for _ in 0..4 {
        composer.key(key(KeyCode::Up));
    }
    assert_eq!(composer.text(), "earlier");
    // Sent in its place, it does not take the draft with it.
    composer.key(key(KeyCode::Enter));
    composer.key(key(KeyCode::Up));
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), "one !two three four");
}

#[test]
fn the_keys_of_a_shell_edit() {
    let ctrl = |c| with(KeyCode::Char(c), KeyModifiers::CONTROL);
    let alt = |c| with(KeyCode::Char(c), KeyModifiers::ALT);
    let mut composer = Composer::default();
    typed(&mut composer, "one two three");
    for key in [ctrl('w'), ctrl('a'), ctrl('y')] {
        composer.key(key);
    }
    assert_eq!(composer.text(), "threeone two ");
    composer.key(ctrl('b'));
    composer.key(ctrl('d'));
    assert_eq!(composer.text(), "threone two ");
    composer.key(ctrl('h'));
    composer.key(ctrl('f'));
    composer.key(alt('d'));
    assert_eq!(composer.text(), "thro two ");
    composer.key(ctrl('n'));
    composer.key(ctrl('p'));
    // What means nothing here types nothing, and AltGr does.
    composer.key(alt('x'));
    composer.key(ctrl('x'));
    assert_eq!(composer.text(), "thro two ");
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    composer.key(with(KeyCode::Char('@'), both));
    assert_eq!(composer.text(), "thro@ two ");
}

#[test]
fn what_is_cut_with_a_paste_in_it_outlives_the_prompt() {
    let ctrl = |c| with(KeyCode::Char(c), KeyModifiers::CONTROL);
    let long = "a line\n".repeat(20);
    let mut composer = Composer::default();
    composer.paste_text(&long);
    composer.key(ctrl('u'));
    typed(&mut composer, "first");
    let sent = composer.key(key(KeyCode::Enter)).unwrap();
    assert_eq!(composer.take_pasted(&sent), "first");
    composer.key(ctrl('y'));
    let sent = composer.key(key(KeyCode::Enter)).unwrap();
    assert!(composer.take_pasted(&sent).starts_with(&long));
}

#[test]
fn a_mark_that_wraps_is_stepped_over() {
    let mut composer = Composer::default();
    composer.drawn_at(22);
    typed(&mut composer, "some words ");
    composer.paste_text(&"a line\n".repeat(20));
    typed(&mut composer, "end");
    // `some words [Paste: 20` and `lines] end`.
    composer.key(key(KeyCode::Up));
    composer.key(key(KeyCode::Home));
    composer.key(key(KeyCode::Down));
    typed(&mut composer, "!");
    assert_eq!(composer.text(), "some words [Paste: 20 lines]! end");
}

#[test]
fn words_searched_for_are_no_earlier_entry() {
    let ctrl_r = with(KeyCode::Char('r'), KeyModifiers::CONTROL);
    let mut composer = Composer::default();
    for text in ["fix the page", "fix the bug"] {
        typed(&mut composer, text);
        composer.key(key(KeyCode::Enter));
    }
    typed(&mut composer, "the");
    composer.key(ctrl_r);
    composer.key(key(KeyCode::Enter));
    composer.key(key(KeyCode::Up));
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), "fix the page");
}
