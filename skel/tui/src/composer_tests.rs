//! Unit tests for TUI message composer editing, newline shortcuts, paste markers, and clipboard handling (`composer.rs`).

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

/// `ệ` as macOS file names and some pages have it: the letter, then its two marks.
const LETTER: &str = "e\u{323}\u{302}";
const FAMILY: &str = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
const FLAG: &str = "\u{1f1fb}\u{1f1f3}";
/// Each is seen as one character: letters with marks, emoji of several parts, and as a control a wide
/// character that is only one.
const SEEN_AS_ONE: [&str; 9] = [
    LETTER,
    "u\u{31b}\u{301}",
    FAMILY,
    FLAG,
    "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
    "\u{1f44d}\u{1f3fd}",
    "\u{26a0}\u{fe0f}",
    "1\u{fe0f}\u{20e3}",
    "\u{65e5}",
];

#[test]
fn the_keys_go_over_a_character_as_it_is_seen() {
    let shift = |code| with(code, KeyModifiers::SHIFT);
    for one in SEEN_AS_ONE {
        let after = |keys: &[KeyEvent]| {
            let mut composer = Composer::default();
            composer.paste(&format!("a{one}b"));
            for key in keys {
                composer.key(*key);
            }
            composer.text()
        };
        let (left, right) = (key(KeyCode::Left), key(KeyCode::Right));
        let (home, x) = (key(KeyCode::Home), key(KeyCode::Char('X')));
        let delete = key(KeyCode::Delete);
        assert_eq!(after(&[left, left, x]), format!("aX{one}b"));
        assert_eq!(after(&[home, right, right, x]), format!("a{one}Xb"));
        assert_eq!(after(&[home, right, delete]), "ab", "{one}");
        assert_eq!(after(&[left, shift(KeyCode::Left), x]), "aXb", "{one}");
        assert_eq!(
            after(&[home, right, shift(KeyCode::Right), delete]),
            "ab",
            "{one}"
        );
    }
}

#[test]
fn backspace_takes_a_mark_off_a_letter_and_an_emoji_whole() {
    let rubbed = |text: &str| {
        let mut composer = Composer::default();
        composer.paste(&format!("a{text}"));
        composer.key(key(KeyCode::Backspace));
        composer.text()
    };
    assert_eq!(rubbed(LETTER), "ae\u{323}");
    assert_eq!(rubbed("e\u{323}"), "ae");
    // Letters that a joiner shapes, and Korean as macOS writes it, are spelled a part at a time.
    assert_eq!(
        rubbed("\u{915}\u{94d}\u{200d}\u{937}"),
        "a\u{915}\u{94d}\u{200d}"
    );
    assert_eq!(rubbed("\u{1112}\u{1161}\u{11ab}"), "a\u{1112}\u{1161}");
    for one in &SEEN_AS_ONE[2..] {
        assert_eq!(rubbed(one), "a", "{one}");
    }
    assert_eq!(rubbed(&format!("{FLAG}{FLAG}")), format!("a{FLAG}"));
}

#[test]
fn up_and_down_never_stop_inside_a_character() {
    // The family is six columns here, and the row above is left at the third: inside it.
    let family = (
        format!("X{FAMILY}b\nabc\n{FAMILY}"),
        format!("{FAMILY}b\nabc\nX{FAMILY}"),
    );
    let letter = (
        format!("{LETTER}Xb\nabc\n{LETTER}"),
        format!("{LETTER}b\nabc\n{LETTER}X"),
    );
    for (one, (up, down)) in [(FAMILY, family), (LETTER, letter)] {
        let mut composer = Composer::default();
        composer.drawn_at(40);
        composer.paste(&format!("{one}b\nabc\n{one}"));
        composer.key(key(KeyCode::Up));
        composer.key(key(KeyCode::Up));
        composer.key(key(KeyCode::Char('X')));
        assert_eq!(composer.text(), up);
        composer.key(key(KeyCode::Backspace));
        composer.key(key(KeyCode::Down));
        composer.key(key(KeyCode::Down));
        composer.key(key(KeyCode::Char('X')));
        assert_eq!(composer.text(), down);
    }
    // One that is wider than the window takes rows of its own, which have no place to stop.
    let mut composer = Composer::default();
    composer.drawn_at(5);
    composer.paste(&format!("ab\n{FAMILY}\nc"));
    for code in [KeyCode::Up, KeyCode::Up, KeyCode::Up, KeyCode::Down] {
        composer.key(key(code));
        let stops = composer.stops();
        assert!(stops.contains(&composer.at), "{} of {stops:?}", composer.at);
    }
}

#[test]
fn a_word_begins_with_the_space_that_has_a_mark_on_it() {
    let mut composer = Composer::default();
    composer.paste("one \u{301}two");
    composer.key(with(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), "one");
}

#[test]
fn a_character_does_not_reach_into_the_mark_of_a_paste() {
    let mut c = Composer::default();
    c.paste_marked("one\ntwo");
    c.key(key(KeyCode::Backspace));
    // A mark of a letter right behind it, alone there.
    c.paste("\u{301}x");
    let mark = "[Paste: 2 lines]";
    assert_eq!(c.text(), format!("{mark}\u{301}x"));
    c.key(key(KeyCode::Left));
    c.key(key(KeyCode::Left));
    assert_eq!(c.at, mark.len(), "between the two");
    c.key(key(KeyCode::Left));
    assert_eq!(c.at, 0, "over the paste");
    c.key(key(KeyCode::Right));
    assert_eq!(c.at, mark.len());
    c.key(key(KeyCode::Backspace));
    assert_eq!(c.text(), "\u{301}x", "the paste goes whole");
}

#[test]
fn recall_undo_and_files_keep_characters_whole() {
    let mut composer = Composer::default();
    composer.paste(&format!("vi{LETTER}t {FAMILY}"));
    let sent = composer.key(key(KeyCode::Enter)).expect("sent text");
    composer.key(key(KeyCode::Up));
    assert_eq!(composer.text(), sent);
    composer.key(key(KeyCode::Backspace));
    composer.key(with(KeyCode::Char('_'), KeyModifiers::CONTROL));
    assert_eq!(composer.text(), sent, "undone whole");
    // A file as macOS names it.
    composer.set(&format!("see @vi{LETTER}"));
    let (from, word) = composer.mention().expect("a file");
    assert_eq!(word, format!("vi{LETTER}"));
    composer.replace(from, &format!("@vi{LETTER}t.md"));
    composer.key(key(KeyCode::Left));
    composer.key(key(KeyCode::Left));
    composer.key(key(KeyCode::Left));
    composer.key(key(KeyCode::Left));
    composer.key(key(KeyCode::Delete));
    assert_eq!(composer.text(), format!("see @vi{LETTER}.md"));
}

#[test]
fn the_cursor_is_after_a_joined_emoji_as_the_terminal_draws_it() {
    let column = |text: &str, joins, width| {
        let mut composer = Composer {
            joins,
            ..Composer::default()
        };
        composer.paste(text);
        shown(&composer, width).1
    };
    for (text, apart, joined) in [
        (FAMILY, 8, 4),
        ("\u{1f44d}\u{1f3fd}", 6, 4),
        (FLAG, 4, 4),
        (LETTER, 3, 3),
        ("\u{65e5}\u{672c}", 6, 6),
    ] {
        assert_eq!(column(text, false, 20), (0, apart), "{text}");
        assert_eq!(column(text, true, 20), (0, joined), "{text}");
    }
    // Three of them are six columns in a row of eight, and four fill it.
    assert_eq!(column(&FAMILY.repeat(3), true, 10), (0, 8));
    assert_eq!(column(&FAMILY.repeat(4), true, 10), (1, 2));
}
