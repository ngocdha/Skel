use super::*;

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
