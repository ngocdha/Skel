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
