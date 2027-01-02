//! Unit tests for scrollback emission and in-place live-area redrawing (`screen.rs`).

use std::io;
use std::io::Write;

use super::*;
use crate::style::Depth;

const ROWS: u16 = 8;
const COLUMNS: u16 = 30;
const PLAIN: Paint = Paint {
    depth: Depth::None,
    light: None,
    ground: None,
};

/// A terminal that keeps what scrolled off the top, drawn on by a screen.
struct Term {
    screen: Screen<vt100::Parser>,
}

impl Term {
    fn new() -> Self {
        let parser = vt100::Parser::new(ROWS, COLUMNS, 200);
        Self {
            screen: Screen::new(parser, PLAIN),
        }
    }

    fn frame(&mut self, finished: &[Block], live: &[&str], cursor: Option<(usize, usize)>) {
        let live: Vec<Line> = live.iter().map(|row| Line::from(*row)).collect();
        let cursor = cursor.map(|(row, column)| Cursor { row, column });
        let size = (usize::from(COLUMNS), usize::from(ROWS));
        self.screen
            .frame(finished, &live, cursor, size.0, size.1)
            .unwrap();
    }

    fn cursor(&mut self) -> (u16, u16) {
        self.screen.output().screen().cursor_position()
    }

    /// Every row the terminal holds, scrollback first, without trailing blank rows.
    fn everything(&mut self) -> String {
        let parser = self.screen.output();
        parser.screen_mut().set_scrollback(usize::MAX);
        let back = parser.screen().scrollback();
        let mut rows = vec![];
        for offset in (1..=back).rev() {
            parser.screen_mut().set_scrollback(offset);
            rows.extend(parser.screen().rows(0, COLUMNS).next());
        }
        parser.screen_mut().set_scrollback(0);
        rows.extend(parser.screen().rows(0, COLUMNS));
        rows.join("\n").trim_end().to_string()
    }
}

fn block(rows: &[&str]) -> Block {
    let rows: Vec<Line> = rows.iter().map(|row| Line::from(*row)).collect();
    Block::new(move |_| rows.clone())
}

#[test]
fn history_goes_above_and_the_live_area_is_redrawn_in_place() {
    let mut term = Term::new();
    term.frame(&[], &["running", "", "> "], Some((2, 2)));
    term.frame(&[block(&["asked"])], &["running", "", "> "], Some((2, 2)));
    term.frame(&[block(&["ran", "  ok"])], &["> next"], Some((0, 6)));
    assert_eq!(term.everything(), "asked\n\nran\n  ok\n\n> next");
    assert_eq!(term.cursor(), (5, 6));
}

#[test]
fn history_longer_than_the_screen_scrolls_into_the_scrollback() {
    let mut term = Term::new();
    let many: Vec<String> = (1..=12).map(|n| format!("row {n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    term.frame(&[], &["> "], Some((0, 2)));
    term.frame(&[block(&many)], &["working", "> "], None);
    let all = term.everything();
    assert!(all.starts_with("row 1\nrow 2\n"), "{all}");
    assert!(all.ends_with("row 12\n\nworking\n>"), "{all}");
    assert_eq!(all.matches('>').count(), 1, "{all}");
}

#[test]
fn tight_blocks_have_no_row_between_them_even_across_frames() {
    let mut term = Term::new();
    term.frame(&[block(&["one"]).call()], &["> "], Some((0, 2)));
    assert_eq!(term.everything(), "one\n\n>");
    assert_eq!(term.cursor(), (2, 2));
    term.frame(&[block(&["two"]).call()], &["> "], Some((0, 2)));
    term.frame(&[block(&["three"])], &["> "], Some((0, 2)));
    assert_eq!(term.everything(), "one\ntwo\n\nthree\n\n>");
}

#[test]
fn a_live_area_taller_than_the_screen_keeps_its_last_rows() {
    let mut term = Term::new();
    let tall: Vec<String> = (1..=20).map(|n| format!("live {n}")).collect();
    let tall: Vec<&str> = tall.iter().map(String::as_str).collect();
    term.frame(&[], &tall, Some((19, 0)));
    assert!(term.everything().ends_with("live 20"));
    term.frame(&[], &["> "], Some((0, 2)));
    assert_eq!(term.everything(), ">");
}

#[test]
fn a_row_split_above_the_cursor_moves_it_down() {
    let mut term = Term::new();
    let (above, below) = ("a".repeat(70), "b".repeat(40));
    term.frame(&[], &[&above, "> hi", &below], Some((1, 4)));
    assert_eq!(term.cursor(), (3, 4));
}

#[test]
fn a_page_turned_keeps_what_was_shown_in_the_scrollback() {
    let mut term = Term::new();
    term.frame(&[block(&["folded"])], &["> "], Some((0, 2)));
    term.screen.turn_page(usize::from(ROWS)).unwrap();
    term.frame(&[block(&["opened"])], &["> "], Some((0, 2)));
    let all = term.everything();
    assert!(
        all.starts_with("folded\n") && all.ends_with("opened\n\n>"),
        "{all}"
    );
    assert_eq!(all.matches('>').count(), 1, "{all}");
}

#[test]
fn after_a_narrower_window_the_live_area_is_found_again() {
    // As a terminal would leave it: each row wider than the window takes two.
    let mut term = Term::new();
    let wide = "-".repeat(20);
    term.frame(&[], &[&wide, "> hi", &wide], Some((1, 4)));
    assert_eq!(term.screen.depth(), 1);
    term.screen.resized(10);
    assert_eq!(term.screen.depth(), 2);
    // Several changes before the next frame come to the last one.
    term.screen.resized(5);
    assert_eq!(term.screen.depth(), 4);
    term.screen.resized(30);
    assert_eq!(term.screen.depth(), 1);
    // The cursor's own row wrapped too.
    let mut term = Term::new();
    term.frame(&[], &[&wide], Some((0, 15)));
    term.screen.resized(10);
    assert_eq!(term.screen.depth(), 1);
}

#[test]
fn a_window_of_another_height_is_drawn_whole() {
    let mut term = Term::new();
    term.frame(&[], &["> a", "one", "two"], Some((0, 3)));
    term.screen.output().screen_mut().set_size(2, COLUMNS);
    term.screen.output().screen_mut().set_size(ROWS, COLUMNS);
    term.screen.resized(usize::from(COLUMNS));
    term.frame(&[], &["> a", "one", "two"], Some((0, 3)));
    assert_eq!(term.everything(), "> a\none\ntwo");
}

#[test]
fn clearing_leaves_the_history_and_a_shown_cursor() {
    let mut term = Term::new();
    term.frame(&[block(&["done"])], &["", "> "], None);
    term.screen.clear().unwrap();
    assert_eq!(term.everything(), "done");
    assert_eq!(term.cursor(), (2, 0));
    assert!(!term.screen.output().screen().hide_cursor());
}

#[test]
fn a_whole_line_is_the_terminals_to_wrap_so_that_it_is_copied_as_one() {
    let mut term = Term::new();
    let long = Block::new(|_| vec![Line::from("x".repeat(70)).whole()]);
    term.frame(&[long], &["> "], Some((0, 2)));
    assert!(term.screen.output().screen().row_wrapped(0));
    assert!(term.everything().ends_with("\n\n>"));
}

/// A terminal that shows each byte as it comes, as one does that knows no synchronized update.
/// What it showed on the way is kept.
struct Slow {
    parser: vt100::Parser,
    seen: Vec<Vec<String>>,
}

impl Write for Slow {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for byte in bytes {
            self.parser.process(&[*byte]);
            let rows = self.parser.screen().rows(0, COLUMNS).collect();
            if self.seen.last() != Some(&rows) {
                self.seen.push(rows);
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn no_row_is_blank_on_the_way_to_the_next_frame() {
    let slow = Slow {
        parser: vt100::Parser::new(ROWS, COLUMNS, 200),
        seen: vec![],
    };
    let mut screen = Screen::new(slow, PLAIN);
    let mut frame = |finished: &[Block], live: &[&str]| {
        let live: Vec<Line> = live.iter().map(|row| Line::from(*row)).collect();
        screen.output().seen.clear();
        let cursor = Some(Cursor { row: 0, column: 1 });
        let size = (usize::from(COLUMNS), usize::from(ROWS));
        screen
            .frame(finished, &live, cursor, size.0, size.1)
            .unwrap();
        std::mem::take(&mut screen.output().seen)
    };
    frame(&[], &["one", "rule", "> ", "rule", "foot"]);
    // A row more, a row less, and other words in as many.
    for live in [
        &["one", "two", "rule", "> ", "rule", "foot"][..],
        &["one", "rule", "> ", "rule", "foot"][..],
        &["one and more", "rule", "> hi", "rule", "foot"][..],
    ] {
        for rows in frame(&[], live) {
            let blank = rows.iter().take(live.len() - 1).position(String::is_empty);
            assert_eq!(blank, None, "{rows:?}");
        }
    }
    // Something finished: what was live stays until something is written there.
    for rows in frame(&[block(&["done"])], &["rule", "> hi", "rule", "foot"]) {
        assert!(!rows[0].is_empty() && !rows[2].is_empty(), "{rows:?}");
    }
}

#[test]
fn any_frames_after_each_other_leave_what_the_last_one_drew() {
    // Rows with and without a ground, full and not, over each other in every order.
    let mut seed = 7u32;
    let mut next = |most: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % most
    };
    let paint = Paint {
        depth: Depth::True,
        light: Some(false),
        ground: None,
    };
    let size = (usize::from(COLUMNS), usize::from(ROWS));
    for _ in 0..60 {
        let parser = vt100::Parser::new(ROWS, COLUMNS, 500);
        let mut term = Term {
            screen: Screen::new(parser, paint),
        };
        let mut printed: Vec<String> = vec![];
        let mut line = |whole: bool| {
            let most = if whole { 75 } else { 31 };
            let long = match next(4) {
                0 => 0,
                1 => 30,
                _ => next(most),
            };
            let letter = char::from(b'a' + u8::try_from(next(26)).unwrap());
            let text = String::from(letter).repeat(long as usize);
            let look = match next(3) {
                0 if !text.is_empty() => crate::style::panel(),
                _ => crate::text::Style::new(),
            };
            (Line::styled(text.clone(), look), text)
        };
        for turn in 0..12 {
            let rows = 1 + turn * 5 % 9;
            let live: Vec<_> = (0..rows).map(|_| line(false)).collect();
            let mut finished = vec![];
            if turn % 3 == 1 {
                let rows: Vec<_> = (0..=turn % 4).map(|_| line(true)).collect();
                printed.extend(rows.iter().map(|(_, text)| text.clone()));
                printed.push(String::new());
                let rows: Vec<Line> = rows.into_iter().map(|(row, _)| row.whole()).collect();
                finished.push(Block::new(move |_| rows.clone()));
            }
            let drawn: Vec<Line> = live.iter().map(|(row, _)| row.clone()).collect();
            let cursor = Some(Cursor {
                row: rows - 1,
                column: 0,
            });
            term.screen
                .frame(&finished, &drawn, cursor, size.0, size.1)
                .unwrap();
            // The terminal wraps a long line, and shows it in as many rows as it takes.
            let wrapped = printed.iter();
            let wrapped = wrapped.flat_map(|text| crate::wrap::hard(text, size.0));
            let kept = live.len().saturating_sub(size.1 - 1);
            let shown = live.iter().skip(kept).map(|(_, text)| text.clone());
            let expected: Vec<String> = wrapped.chain(shown).collect();
            assert_eq!(term.everything(), expected.join("\n").trim_end());
        }
    }
}

#[test]
fn a_row_of_joined_emoji_is_not_broken_where_the_terminal_joins_them() {
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let row = Line::from(family.repeat(8));
    let rows = |joins| {
        let mut screen = Screen::new(vec![], PLAIN).joining(joins);
        let cursor = Some(Cursor { row: 1, column: 1 });
        let live = [row.clone(), Line::from("> ")];
        let (width, height) = (usize::from(COLUMNS), usize::from(ROWS));
        screen.frame(&[], &live, cursor, width, height).unwrap();
        (screen.drawn.len(), screen.cursor)
    };
    // 48 columns side by side, and 16 joined.
    assert_eq!(rows(false), (3, 2));
    assert_eq!(rows(true), (2, 1));
}

#[test]
fn what_a_terminal_drew_of_a_question_is_gone_with_the_first_frame() {
    let mut term = Term::new();
    term.screen.output().write_all(b"$ skel\r\np").unwrap();
    term.frame(&[], &["> "], Some((0, 2)));
    assert_eq!(term.everything(), "$ skel\n>");
}
