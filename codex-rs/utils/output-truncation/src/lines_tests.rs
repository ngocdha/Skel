use super::collapse_carriage_returns;
use super::recut_lines_head_tail;
use super::truncate_lines_head_tail;
use pretty_assertions::assert_eq;

fn numbered_lines(count: usize) -> String {
    (1..=count)
        .map(|line| format!("line {line:03}\n"))
        .collect()
}

fn marker_range(text: &str) -> (usize, usize, usize) {
    let start = text.find("[… lines ").expect("marker") + "[… lines ".len();
    let rest = &text[start..];
    let (range, rest) = rest.split_once(" of ").expect("range");
    let (total, _) = rest.split_once(" omitted").expect("total");
    let (first, last) = range.split_once('-').expect("first-last");
    (
        first.parse().expect("first"),
        last.parse().expect("last"),
        total.parse().expect("total"),
    )
}

#[test]
fn collapse_keeps_text_after_last_carriage_return() {
    assert_eq!(
        collapse_carriage_returns("start\n 10%\r 50%\r100%\ndone\n"),
        "start\n100%\ndone\n"
    );
}

#[test]
fn collapse_treats_crlf_as_a_line_ending() {
    assert_eq!(
        collapse_carriage_returns("one\r\ntwo\r\nthree"),
        "one\ntwo\nthree"
    );
    assert_eq!(collapse_carriage_returns("a\rb\r\nc\r\n"), "b\nc\n");
}

#[test]
fn collapse_keeps_last_state_of_a_trailing_progress_line() {
    assert_eq!(collapse_carriage_returns("10%\r20%\r"), "20%");
    assert_eq!(collapse_carriage_returns("x\r\r\n"), "x\n");
}

#[test]
fn collapse_without_carriage_returns_borrows() {
    assert!(matches!(
        collapse_carriage_returns("plain\ntext\n"),
        std::borrow::Cow::Borrowed("plain\ntext\n")
    ));
}

#[test]
fn collapse_handles_multibyte_text() {
    assert_eq!(collapse_carriage_returns("é…\r✓ ok\n"), "✓ ok\n");
}

#[test]
fn text_within_budget_is_unchanged() {
    let text = numbered_lines(5);
    assert_eq!(truncate_lines_head_tail(&text, text.len(), None), text);
}

#[test]
fn cut_keeps_whole_lines_one_third_head_two_thirds_tail() {
    let text = numbered_lines(200);
    let budget = 600;
    let cut = truncate_lines_head_tail(&text, budget, None);

    assert!(cut.len() <= budget, "{} > {budget}", cut.len());
    let (first, last, total) = marker_range(&cut);
    assert_eq!(total, 200);

    let (head, rest) = cut.split_once("[… lines ").expect("marker");
    let tail = rest.split_once('\n').expect("marker line").1;
    let head_lines = head.lines().count();
    let tail_lines = tail.lines().count();
    assert_eq!(first, head_lines + 1);
    assert_eq!(last, 200 - tail_lines);
    // Every kept line is whole and in its original position.
    for (index, line) in head.lines().enumerate() {
        assert_eq!(line, format!("line {:03}", index + 1));
    }
    for (index, line) in tail.lines().enumerate() {
        assert_eq!(line, format!("line {:03}", last + 1 + index));
    }
    assert!(tail.ends_with("line 200\n"));
    // About twice as much from the tail as from the head.
    assert!(
        tail_lines >= 2 * head_lines - 1,
        "{head_lines} vs {tail_lines}"
    );
    assert!(
        tail_lines <= 2 * head_lines + 2,
        "{head_lines} vs {tail_lines}"
    );
}

#[test]
fn marker_is_its_own_line_with_exact_format() {
    let text = numbered_lines(30);
    let cut = truncate_lines_head_tail(&text, 120, None);
    let marker_line = cut
        .lines()
        .find(|line| line.starts_with("[…"))
        .expect("marker line");
    let (first, last, total) = marker_range(&cut);
    assert_eq!(
        marker_line,
        format!("[… lines {first}-{last} of {total} omitted …]")
    );
    assert_eq!(total, 30);
}

#[test]
fn marker_names_saved_output_when_given() {
    let text = numbered_lines(30);
    let cut = truncate_lines_head_tail(&text, 200, Some("/tmp/out.txt"));
    assert!(cut.len() <= 200);
    let (first, last, total) = marker_range(&cut);
    let count = last - first + 1;
    assert!(cut.contains(&format!(
        "[… lines {first}-{last} of {total} omitted; full output: /tmp/out.txt. \
         Read it with offset={first} limit={count} or search it with rg -n …]\n"
    )));
}

/// `read` with these arguments returns the omitted lines and stops before the
/// tail, which the model already has.
#[test]
fn the_marker_gives_the_range_of_the_omitted_lines() {
    let full: String = (1..=1000).map(|line| format!("{line:04}\n")).collect();
    // The widest marker and its newline, then 40 lines of five bytes.
    let marker = "[… lines 1000-1000 of 1000 omitted; full output: /tmp/out.txt. \
                  Read it with offset=1000 limit=1000 or search it with rg -n …]\n";
    let budget = marker.len() + 40 * 5;
    let cut = truncate_lines_head_tail(&full, budget, Some("/tmp/out.txt"));
    assert!(cut.len() <= budget, "{} > {budget}", cut.len());
    assert!(
        cut.contains(
            "\n0013\n[… lines 14-973 of 1000 omitted; full output: /tmp/out.txt. \
             Read it with offset=14 limit=960 or search it with rg -n …]\n0974\n"
        ),
        "{cut}"
    );
    let omitted: Vec<&str> = full.lines().skip(14 - 1).take(960).collect();
    assert_eq!(omitted.first(), Some(&"0014"));
    assert_eq!(omitted.last(), Some(&"0973"));
    assert!(
        omitted
            .iter()
            .all(|line| !cut.contains(&format!("{line}\n")))
    );

    // The widest marker fits the room kept for it, down to a range of one line.
    for (budget, lines) in [(marker.len() + 5, 100_000), (marker.len() + 2, 99_999)] {
        let full: String = (1..=lines).map(|line| format!("{line:05}\n")).collect();
        let cut = truncate_lines_head_tail(&full, budget, Some("/tmp/out.txt"));
        assert!(cut.len() <= budget, "{} > {budget}", cut.len());
    }
}

#[test]
fn a_second_cut_keeps_the_file_and_the_line_numbers_of_the_full_output() {
    for path in [Some("/tmp/out.txt"), None] {
        let full = numbered_lines(3000);
        let full_lines: Vec<&str> = full.lines().collect();
        let first_cut = truncate_lines_head_tail(&full, 4000, path);
        // The model sees the cut under a header that is not part of the output.
        let shown = format!("Process exited with code 0\nOutput:\n{first_cut}");
        let mut text = shown.clone();
        // A third pass cuts what the second left.
        for budget in [1500, 600] {
            text = recut_lines_head_tail(&text, budget);
            assert!(text.len() <= budget, "{} > {budget}", text.len());
            let (first, last, total) = marker_range(&text);
            assert_eq!(total, 3000);
            let marker = text
                .lines()
                .position(|line| line.starts_with("[… "))
                .unwrap();
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines[marker - 1], full_lines[first - 2]);
            assert_eq!(lines[marker + 1], full_lines[last]);
            assert_eq!(
                lines.iter().filter(|line| line.starts_with("[… ")).count(),
                1
            );
            let count = last - first + 1;
            assert_eq!(
                lines[marker].contains(&format!(
                    "full output: /tmp/out.txt. Read it with offset={first} limit={count} or "
                )),
                path.is_some()
            );
        }
        assert_eq!(recut_lines_head_tail(&shown, shown.len()), shown);
    }
    // Text with no earlier cut is cut as usual.
    let text = numbered_lines(30);
    assert_eq!(
        recut_lines_head_tail(&text, 200),
        truncate_lines_head_tail(&text, 200, None)
    );
}

/// Sessions saved before 27 December 2026 hold markers without `limit`.
#[test]
fn a_second_cut_reads_the_marker_of_an_older_session() {
    let full = numbered_lines(3000);
    let now = truncate_lines_head_tail(&full, 4000, Some("/tmp/out.txt"));
    let (first, last, _) = marker_range(&now);
    let count = last - first + 1;
    let hint = format!("Read it with offset={first} limit={count} or search");
    assert!(now.contains(&hint), "{now}");
    let before = now.replace(&hint, &format!("Read it from offset={first} or search"));
    assert_ne!(before, now);

    let header = "Process exited with code 0\nOutput:\n";
    let recut = |cut: &str| recut_lines_head_tail(&format!("{header}{cut}"), 1500);
    // Both give the same cut, with the file and the counts of the full output.
    assert_eq!(recut(&before), recut(&now));
    let text = recut(&before);
    assert!(text.len() <= 1500, "{}", text.len());
    let (first, last, total) = marker_range(&text);
    assert_eq!(total, 3000);
    let count = last - first + 1;
    assert!(
        text.contains(&format!(
            "[… lines {first}-{last} of 3000 omitted; full output: /tmp/out.txt. \
             Read it with offset={first} limit={count} or search it with rg -n …]\n"
        )),
        "{text}"
    );
    assert_eq!(text.matches("[… lines ").count(), 1);
    let lines: Vec<&str> = text.lines().collect();
    let marker = lines
        .iter()
        .position(|line| line.starts_with("[… "))
        .unwrap();
    let full_lines: Vec<&str> = full.lines().collect();
    assert_eq!(lines[marker - 1], full_lines[first - 2]);
    assert_eq!(lines[marker + 1], full_lines[last]);
}

#[test]
fn text_without_trailing_newline_counts_last_line() {
    let text = numbered_lines(50);
    let text = text.trim_end_matches('\n');
    let cut = truncate_lines_head_tail(text, 150, None);
    let (_, _, total) = marker_range(&cut);
    assert_eq!(total, 50);
    assert!(cut.ends_with("line 050"));
}

#[test]
fn long_middle_line_is_omitted_whole() {
    let text = format!(
        "{}{}\n{}",
        numbered_lines(10),
        "x".repeat(5_000),
        numbered_lines(20)
    );
    let cut = truncate_lines_head_tail(&text, 400, None);
    assert!(cut.len() <= 400);
    assert!(!cut.contains('x'));
    let (first, last, total) = marker_range(&cut);
    assert_eq!(total, 31);
    assert!(first <= 11 && last >= 11);
}

#[test]
fn single_long_line_falls_back_to_a_character_cut() {
    let text = format!("{}{}", "a".repeat(3_000), "z".repeat(3_000));
    let budget = 300;
    let cut = truncate_lines_head_tail(&text, budget, None);

    assert!(cut.len() <= budget, "{} > {budget}", cut.len());
    let (head, rest) = cut.split_once("\n[… ").expect("marker");
    let (marker, tail) = rest.split_once(" …]\n").expect("marker end");
    assert!(head.chars().all(|ch| ch == 'a'));
    assert!(tail.chars().all(|ch| ch == 'z'));
    let omitted = 6_000 - head.len() - tail.len();
    assert_eq!(marker, format!("{omitted} chars in lines 1-1 of 1 omitted"));
    // One third of the kept text from the head.
    assert!(tail.len() >= 2 * head.len() - 1 && tail.len() <= 2 * head.len() + 2);
}

#[test]
fn character_cut_reports_partial_line_range() {
    let text = format!("{}\nshort\n{}\n", "a".repeat(4_000), "b".repeat(4_000));
    let cut = truncate_lines_head_tail(&text, 300, None);
    assert!(cut.len() <= 300);
    assert!(
        cut.contains("chars in lines 1-3 of 3 omitted …]\n"),
        "{cut}"
    );
}

#[test]
fn character_cut_saved_output_marker_points_at_shell_not_read_offset() {
    let text = format!("{}{}", "a".repeat(3_000), "z".repeat(3_000));
    let cut = truncate_lines_head_tail(&text, 300, Some("/tmp/out.txt"));
    assert!(cut.len() <= 300, "{} > 300", cut.len());
    assert!(
        cut.contains(
            "chars in lines 1-1 of 1 omitted; full output: /tmp/out.txt. \
             Search it with rg -n or slice bytes from the shell …]\n"
        ),
        "{cut}"
    );
    assert!(!cut.contains("offset="), "{cut}");
}

#[test]
fn character_cut_keeps_multibyte_characters_whole() {
    let text = "é✓".repeat(2_000);
    for budget in [100, 101, 102, 103, 150, 257] {
        let cut = truncate_lines_head_tail(&text, budget, None);
        assert!(cut.len() <= budget, "{} > {budget}", cut.len());
        let omitted_chars: usize = cut
            .split_once("[… ")
            .and_then(|(_, rest)| rest.split_once(" chars"))
            .map(|(count, _)| count.parse().expect("count"))
            .expect("marker");
        let kept_chars = cut.replace('\n', "").chars().count()
            - cut
                .lines()
                .find(|line| line.starts_with("[…"))
                .expect("marker")
                .chars()
                .count();
        assert_eq!(kept_chars + omitted_chars, 4_000);
    }
}

#[test]
fn line_cut_keeps_multibyte_lines_whole() {
    let text: String = (1..=100).map(|line| format!("é✓ {line}\n")).collect();
    let cut = truncate_lines_head_tail(&text, 200, None);
    assert!(cut.len() <= 200);
    for line in cut.lines().filter(|line| !line.starts_with("[…")) {
        assert!(line.starts_with("é✓ "), "{line}");
    }
}

#[test]
fn tiny_budget_returns_marker_alone() {
    let text = numbered_lines(10);
    assert_eq!(
        truncate_lines_head_tail(&text, 5, None),
        "[… lines 1-10 of 10 omitted …]\n"
    );
    assert_eq!(
        truncate_lines_head_tail(&text, 0, None),
        "[… lines 1-10 of 10 omitted …]\n"
    );
}

#[test]
fn budget_just_above_marker_keeps_some_lines() {
    let text = numbered_lines(10);
    // The widest marker plus its newline is 36 bytes; each line is 9.
    let cut = truncate_lines_head_tail(&text, 36 + 27, None);
    assert!(cut.len() <= 63);
    assert_eq!(
        cut,
        "line 001\n[… lines 2-8 of 10 omitted …]\nline 009\nline 010\n"
    );
}

#[test]
fn unused_tail_budget_goes_to_the_head() {
    // A long last line cannot fit in the tail, so the head takes the budget.
    let text = format!("{}{}", numbered_lines(40), "y".repeat(1_000));
    let cut = truncate_lines_head_tail(&text, 300, None);
    assert!(cut.len() <= 300);
    let (first, last, total) = marker_range(&cut);
    assert_eq!((last, total), (41, 41));
    assert!(first > 20, "{cut}");
}

/// Checks `out` against the rules of a cut of `text`: it fits `max`, unless it is the marker
/// alone, and is a head and a tail of the text around one marker line whose numbers say what is
/// gone. Without `max`, only the head, the tail and the marker are checked.
fn check_cut(text: &str, max: Option<usize>, out: &str) -> Result<(), String> {
    if max.is_some_and(|max| text.len() <= max) {
        return match out == text {
            true => Ok(()),
            false => Err("text that fits was changed".to_string()),
        };
    }
    let total = text.split_inclusive('\n').count();
    let mut start = 0;
    let mut marker = None;
    for line in out.split_inclusive('\n') {
        let body = line.trim_end_matches('\n');
        if body.starts_with("[… ") && body.ends_with(" …]") {
            marker = Some(body);
            break;
        }
        start += line.len();
    }
    let marker = marker.ok_or("no marker")?;
    let tail = out[start + marker.len()..]
        .strip_prefix('\n')
        .ok_or("the marker does not end its line")?;
    let head = &out[..start];
    if !text.ends_with(tail) {
        return Err(format!("the tail {tail:?} is not the end of the text"));
    }
    if max.is_some_and(|max| out.len() > max) && !(head.is_empty() && tail.is_empty()) {
        return Err(format!("{} bytes for a budget of {max:?}", out.len()));
    }
    let gone_to = text.len() - tail.len();
    let number = |text: &str| {
        text.parse::<usize>()
            .map_err(|_| format!("{text:?} is no number"))
    };
    let lines_before = |offset: usize| {
        text.as_bytes()[..offset]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count()
    };
    let (chars, range) = match marker.strip_prefix("[… lines ") {
        Some(range) => (None, range),
        None => {
            let rest = marker.strip_prefix("[… ").ok_or("no marker")?;
            let (chars, range) = rest.split_once(" chars in lines ").ok_or("no count")?;
            (Some(number(chars)?), range)
        }
    };
    let (range, rest) = range.split_once(" of ").ok_or("no range")?;
    let (first, last) = range.split_once('-').ok_or("no range")?;
    let (of, _) = rest.split_once(" omitted").ok_or("no total")?;
    let said = (first, last, of);
    let said = (number(said.0)?, number(said.1)?, number(said.2)?);
    let Some(chars) = chars else {
        if !text.starts_with(head) || !(head.is_empty() || head.ends_with('\n')) {
            return Err(format!("the head {head:?} is not whole lines of the text"));
        }
        let whole = tail.is_empty() || gone_to == 0 || text[..gone_to].ends_with('\n');
        if head.len() > gone_to || !whole {
            return Err("the tail does not begin with a line".to_string());
        }
        let head_lines = head.split_inclusive('\n').count();
        let tail_lines = tail.split_inclusive('\n').count();
        let is = (head_lines + 1, total - tail_lines, total);
        return match said == is && said.0 <= said.1 {
            true => Ok(()),
            false => Err(format!(
                "the marker says {said:?}, and lines {is:?} are gone"
            )),
        };
    };
    // A head that ends with a line is counted as cut before that line's end, which the marker's
    // own line then stands for: one character more is said to be gone, from one line earlier.
    let shorter = head
        .strip_suffix('\n')
        .filter(|head| !head.is_empty() && !head.ends_with('\n'));
    let heads = [Some(head), shorter].into_iter().flatten();
    for head in heads.filter(|head| text.starts_with(head) && head.len() < gone_to) {
        let gone = text[head.len()..gone_to].chars().count();
        let lines = (
            lines_before(head.len()) + 1,
            lines_before(gone_to - 1) + 1,
            total,
        );
        if (chars, said) == (gone, lines) {
            return Ok(());
        }
    }
    Err(format!(
        "the marker says {chars} characters of {said:?}, which are not what is gone"
    ))
}

#[test]
fn every_budget_gives_a_head_and_a_tail_around_a_true_marker() {
    let mut texts: Vec<String> = [1, 2, 3, 9, 10, 11, 12, 30, 99, 100, 101]
        .map(numbered_lines)
        .to_vec();
    texts.extend([
        numbered_lines(12).trim_end().to_string(),
        format!("a\n{}\nb\nc\n", "x".repeat(60)),
        "y".repeat(90),
        "é\n日本語\n\n🙂🙂\nz\n".repeat(4),
        "\n".repeat(12),
        format!("{}\nlast", "w".repeat(40)),
    ]);
    for text in &texts {
        for max in 0..=text.len() + 1 {
            for path in [None, Some("/tmp/o.txt")] {
                let once = truncate_lines_head_tail(text, max, path);
                if let Err(why) = check_cut(text, Some(max), &once) {
                    panic!("{why}\n{text:?} cut to {max}: {once:?}");
                }
                if text.len() <= max || !once.contains("[… lines ") {
                    continue;
                }
                // A second cut is a cut of the same text, with the numbers of the first.
                for again in [max / 2, max.saturating_sub(1), max.saturating_sub(7)] {
                    let twice = recut_lines_head_tail(&once, again);
                    if once.len() <= again || twice.contains(" chars in lines ") {
                        continue;
                    }
                    let alone = twice.trim_end_matches('\n').lines().count() == 1;
                    assert!(twice.len() <= again || alone, "{again}: {twice:?}");
                    if let Err(why) = check_cut(text, None, &twice) {
                        panic!("{why}\n{text:?} cut to {max}, then {again}: {twice:?}");
                    }
                }
            }
        }
    }
}
