//! Unit tests for display-width-aware word wrapping and ANSI style preservation (`wrap.rs`).

use crate::text::Line;
use crate::text::Span;

use super::*;

fn rows(text: &str, width: usize) -> Vec<String> {
    let line = Line::from(text.to_string());
    let first = Line::from("• ");
    let rest = Line::from("  ");
    wrap(&line, width, &first, &rest)
        .iter()
        .map(Line::plain)
        .collect()
}

#[test]
fn words_wrap_under_their_own_start_and_never_break_mid_word() {
    assert_eq!(rows("ls -la && find . -maxdepth 2 -not -path '*/node_modules*' -not -path '*/.git/*' | head -100", 40).join("\n"), "• ls -la && find . -maxdepth 2 -not\n  -path '*/node_modules*' -not -path\n  '*/.git/*' | head -100");
}

#[test]
fn a_word_wider_than_a_row_is_split_and_nothing_is_wider_than_the_width() {
    let lines = rows(&"x".repeat(25), 10);
    assert_eq!(lines, ["• xxxxxxxx", "  xxxxxxxx", "  xxxxxxxx", "  x"]);
    assert!(lines.iter().all(|line| width(line) <= 10));
}

#[test]
fn width_counts_columns_not_bytes() {
    assert_eq!(width("caf\u{e9}"), 4);
    assert_eq!(width("\u{65e5}\u{672c}"), 4);
    assert_eq!(
        rows("na\u{ef}ve r\u{e9}sum\u{e9} for a caf\u{e9}", 16),
        ["• na\u{ef}ve r\u{e9}sum\u{e9}", "  for a caf\u{e9}"]
    );
}

#[test]
fn styles_stay_with_their_words() {
    let line = Line::from(vec![
        Span::raw("run "),
        Span::styled("cargo test", crate::style::bold()),
    ]);
    let wrapped = wrap(&line, 9, &Line::from(""), &Line::from(""));
    assert_eq!(
        wrapped.iter().map(Line::plain).collect::<Vec<_>>(),
        ["run cargo", "test"]
    );
    assert_eq!(wrapped[1].spans[0].style, crate::style::bold());
}

#[test]
fn cut_ends_in_an_ellipsis() {
    assert_eq!(cut("abcdef", 4), "abc…");
    assert_eq!(cut("abc", 4), "abc");
}

#[test]
fn code_breaks_anywhere_and_keeps_its_indentation() {
    assert_eq!(hard("    let x = 1;", 8), ["    let ", "x = 1;"]);
    assert_eq!(hard("", 8), [""]);
}

#[test]
fn a_flag_stays_whole_and_nothing_is_lost() {
    let text = "npm run dev -- --host 0.0.0.0  --port 3000";
    assert_eq!(
        soft(text, 32),
        ["npm run dev -- --host 0.0.0.0  ", "--port 3000"]
    );
    for columns in 1..60 {
        for text in [text, "日本語 のテスト", "", &"x".repeat(90), "a      b"] {
            let rows = soft(text, columns);
            assert_eq!(rows.concat(), text, "{columns}");
            assert!(
                rows.iter().all(|row| width(row) <= columns.max(2)),
                "{columns}"
            );
        }
    }
}

#[test]
fn a_joined_emoji_is_two_columns_only_where_the_terminal_joins() {
    let columns = |text: &str| [false, true].map(|joins| cells(text, joins).iter().sum::<usize>());
    // A family, a skin tone, the rainbow flag and an eye in a bubble.
    assert_eq!(
        columns("\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}"),
        [6, 2]
    );
    assert_eq!(columns("\u{1f44d}\u{1f3fd}"), [4, 2]);
    assert_eq!(columns("\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}"), [4, 2]);
    assert_eq!(
        columns("\u{1f441}\u{fe0f}\u{200d}\u{1f5e8}\u{fe0f}"),
        [4, 2]
    );
    // The rest is as wide as it was: letters with marks, a flag, a sign made an emoji, a wide
    // character, a skin tone on what takes none, letters shaped by a joiner, and two emoji.
    for (text, wide) in [
        ("e\u{323}\u{302}", 1),
        ("\u{1f1fb}\u{1f1f3}", 2),
        ("\u{26a0}\u{fe0f}", 2),
        ("\u{65e5}", 2),
        ("\u{1f600}\u{1f3fd}", 4),
        ("\u{915}\u{94d}\u{200d}\u{937}", 2),
        ("\u{1f468}\u{1f469}", 4),
    ] {
        assert_eq!(columns(text), [wide, wide], "{}", text.escape_unicode());
    }
    assert_eq!(cells("a\u{1f44d}\u{1f3fd}b", true), [1, 2, 0, 1]);
}
