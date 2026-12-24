use super::*;

#[test]
fn a_burst_is_shown_over_a_few_frames_a_whole_word_at_a_time() {
    let text = "The quick brown fox jumps over the lazy dog and runs into the woods far away.";
    let mut pace = Pace::default();
    let mut shown = vec![];
    while pace.shown < text.len() {
        let end = pace.step(text);
        shown.push(text.get(..end).unwrap());
    }
    assert!(shown.len() >= 3, "{shown:?}");
    assert!(shown.len() <= 8, "{shown:?}");
    for part in &shown[..shown.len() - 1] {
        assert!(
            text.get(part.len()..).unwrap().starts_with(' '),
            "cut inside a word: {part:?}"
        );
    }
    assert_eq!(*shown.last().unwrap(), text);
}

#[test]
fn what_waits_is_never_more_than_a_few_frames_behind() {
    let mut text = String::new();
    let mut pace = Pace::default();
    for _ in 0..50 {
        text.push_str("one two three four five six seven eight nine ten ");
        pace.step(&text);
    }
    let behind = text.len() - pace.shown;
    assert!(behind <= 4 * 50, "{behind} characters behind");
}

#[test]
fn a_cut_never_falls_inside_a_character() {
    let text = "Γειά σου κόσμε, ένα μακρύμακρύμακρύμακρύμακρύ κείμενο 日本語の長い文章";
    let mut pace = Pace::default();
    while pace.shown < text.len() {
        let end = pace.step(text);
        assert!(text.is_char_boundary(end));
    }
}
