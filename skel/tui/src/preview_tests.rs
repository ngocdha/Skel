//! Unit tests for live thinking/answer previews, silence notices, and diagram layout caching (`preview.rs`).

use super::*;
use crate::style::Depth;
use crate::style::Paint;

fn plain(rows: &[Line]) -> Vec<String> {
    rows.iter().map(Line::plain).collect()
}

fn text(preview: &mut Preview, text: &str, now: Instant) {
    preview.more(Piece::Text(text.into()), now);
}

/// Frames until all that came is shown.
fn settle(preview: &mut Preview) {
    for _ in 0..200 {
        preview.frame();
    }
}

#[test]
fn it_says_what_the_model_does_and_for_how_long_it_thought() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut preview = Preview::new(start);
    assert_eq!((preview.doing(), preview.took()), ("Working".into(), None));
    preview.more(Piece::Thinking("Look at the parser.".into()), at(2));
    assert_eq!((preview.doing(), preview.took()), ("Thinking".into(), None));
    // White space alone is nothing written yet, but the thought is over.
    text(&mut preview, "\n", at(14));
    assert_eq!(preview.doing(), "Thinking");
    text(&mut preview, "It stops.", at(15));
    assert_eq!(preview.doing(), "Writing");
    assert_eq!(preview.took(), Some(Duration::from_secs(12)));
    for (tool, doing) in [
        ("apply_patch", "Writing a change"),
        ("exec_command", "Writing a command"),
        ("read", "Working"),
    ] {
        preview.more(Piece::Call(tool.into()), at(16));
        assert_eq!(preview.doing(), doing);
    }
    preview.more(Piece::Call("exec_command".into()), at(17));
    preview.more(Piece::Over, at(18));
    assert_eq!(preview.doing(), "Working");
    assert_eq!(preview.took(), Some(Duration::from_secs(12)));
}

#[test]
fn a_long_silence_is_told_unless_a_call_is_written() {
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut preview = Preview::new(start);
    assert_eq!(preview.silent(at(14)), None);
    assert_eq!(preview.silent(at(20)), Some(Duration::from_secs(20)));
    text(&mut preview, "So", at(21));
    assert_eq!(preview.silent(at(30)), None);
    assert_eq!(preview.silent(at(41)), Some(Duration::from_secs(20)));
    preview.more(Piece::Call("apply_patch".into()), at(42));
    assert_eq!(preview.silent(at(90)), None);
    let mut preview = Preview::new(start);
    preview.more(Piece::Over, at(1));
    assert_eq!(preview.silent(at(90)), None);
}

#[test]
fn the_rows_are_those_of_the_answer_whole_or_its_end() {
    let now = Instant::now();
    let mut answer = String::from("## Rows\n\nFirst **words** here.\n\n");
    for n in 1..=30 {
        answer.push_str(&format!("Paragraph {n}.\n\n- one\n- two\n\n"));
    }
    answer.push_str("```rust\nfn main() {}\n\nlet x;\n```\n\nThe end.");
    let whole = plain(&markdown::render(&answer, 40));
    let mut preview = Preview::new(now);
    let chars: Vec<char> = answer.chars().collect();
    for piece in chars.chunks(7) {
        text(&mut preview, &piece.iter().collect::<String>(), now);
        preview.frame();
    }
    settle(&mut preview);
    assert_eq!(plain(&preview.rows(40, usize::MAX, false)), whole);
    let end = plain(&preview.rows(40, 12, false));
    assert!((12..40).contains(&end.len()), "{end:?}");
    assert!(whole.ends_with(&end), "{end:?}");
}

const DIAGRAM: &str = "```mermaid\nflowchart LR\n  A[Alpha] --> B[Beta]\n```\n\n";

/// Puts another row in the place of those that are kept of each block, and says how many blocks that were.
fn mark(preview: &Preview) -> usize {
    let mut marked = 0;
    for block in &preview.settled {
        if let Some((_, rows)) = block.drawn.lock().unwrap().as_mut() {
            *rows = vec![Line::from("kept")];
            marked += 1;
        }
    }
    marked
}

#[test]
fn a_finished_diagram_is_laid_out_once_for_a_width() {
    let now = Instant::now();
    let mut preview = Preview::new(now);
    text(&mut preview, &format!("{DIAGRAM}Between.\n\nAfter"), now);
    settle(&mut preview);
    let first = plain(&preview.rows(60, usize::MAX, false));
    assert!(first.iter().any(|row| row.contains("Alpha")), "{first:?}");
    assert!(!first.join("\n").contains("flowchart"), "{first:?}");
    assert_eq!(mark(&preview), 1);
    // If any of these frames laid it out, it would be back.
    for n in 0..200 {
        text(&mut preview, &format!(" word-{n}"), now);
        preview.frame();
        let rows = plain(&preview.rows(60, usize::MAX, n % 2 == 0));
        assert_eq!(rows[..2], ["kept", ""], "{n}: {rows:?}");
    }
    // Another width is another drawing.
    let narrow = plain(&preview.rows(12, usize::MAX, false));
    let own = plain(&markdown::render(DIAGRAM, 12));
    assert_eq!(narrow[..own.len()], own);
    let again = plain(&preview.rows(60, usize::MAX, false));
    assert_eq!(again[..first.len() - 1], first[..first.len() - 1]);
}

#[test]
fn another_theme_colours_the_rows_that_are_kept() {
    let now = Instant::now();
    let mut preview = Preview::new(now);
    text(&mut preview, &format!("{DIAGRAM}Between.\n\nAfter"), now);
    settle(&mut preview);
    let painted = |preview: &Preview, light| {
        let paint = Paint {
            depth: Depth::True,
            light: Some(light),
            ground: None,
        };
        let mut out = String::new();
        for row in preview.rows(60, 30, false) {
            paint.put(&mut out, &row, false);
        }
        out
    };
    let dark = painted(&preview, false);
    // The same rows as a preview has that never drew them in the other colours.
    let mut fresh = Preview::new(now);
    text(&mut fresh, &format!("{DIAGRAM}Between.\n\nAfter"), now);
    settle(&mut fresh);
    let light = painted(&preview, true);
    assert_ne!(dark, light);
    assert_eq!(light, painted(&fresh, true));
}

#[test]
fn only_the_blocks_in_the_window_are_kept_drawn() {
    let now = Instant::now();
    let mut preview = Preview::new(now);
    for n in 0..51 {
        text(&mut preview, &format!("Paragraph {n}.\n\n"), now);
        settle(&mut preview);
    }
    text(&mut preview, "The end", now);
    settle(&mut preview);
    assert_eq!(preview.settled.len(), 50);
    preview.rows(40, usize::MAX, false);
    assert_eq!(mark(&preview), 50);
    // Under them are the last paragraph, a blank row and the end.
    preview.rows(40, 10, false);
    assert_eq!(mark(&preview), 4);
    // The block that grows has all of the window.
    text(&mut preview, &" and on".repeat(200), now);
    settle(&mut preview);
    preview.rows(40, 10, false);
    assert_eq!(mark(&preview), 0);
}

#[test]
fn an_answer_cut_off_says_so_and_closes_what_it_opened() {
    let rows = plain(&cut_off("It stops at the **last", 60));
    let says = "□ cut off · Skel will not remember this answer";
    assert_eq!(rows, ["It stops at the last", "", says]);
}

#[test]
fn it_says_how_far_the_server_has_read_until_the_answer_begins() {
    let now = Instant::now();
    let mut preview = Preview::new(now);
    let reads = |read| {
        Piece::Reading(Reading {
            total: 100,
            cached: 0,
            read,
            millis: 10_000,
        })
    };
    preview.more(reads(25), now);
    assert_eq!(preview.doing(), "Reading 25% · about 30s left");
    preview.more(reads(100), now);
    assert_eq!(preview.doing(), "Working");
    assert_eq!(preview.took(), None);
    preview.more(reads(50), now);
    preview.more(Piece::Thinking("Hm.".into()), now);
    assert_eq!(preview.doing(), "Thinking");
}
