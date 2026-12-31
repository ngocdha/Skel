//! What to tell a model whose patch does not match the file, so that it can send a right one.

use crate::seek_sequence::seek_sequence;

/// The least two texts must have in common, from 0 to 1, to be shown as close.
const CLOSE: f64 = 0.6;
/// The most lines compared to find the closest ones, so that a huge file costs little.
const MOST_COMPARED: usize = 2_000_000;
const MOST_SHOWN_LINES: usize = 20;
const MOST_SHOWN_BYTES: usize = 2_000;

/// A hint about `wanted`, which was not found in `lines` from `start` on. Empty when there is none.
pub(crate) fn hint(lines: &[String], wanted: &[String], start: usize, eof: bool) -> String {
    let numbered = without_line_numbers(wanted);
    let wanted = numbered.as_deref().unwrap_or(wanted);
    let mut hint = String::new();
    if numbered.is_some() {
        hint.push_str(
            "\nThe patch has the line numbers that a read shows. Leave out each number and the tab after it.",
        );
        if seek_sequence(lines, wanted, start, eof).is_some() {
            return hint;
        }
    }
    if let Some(at) = seek_sequence(lines, wanted, /*start*/ 0, eof) {
        hint.push_str(&format!(
            "\nThe file has them at {}, before the place that the patch had reached. \
             Give the changes in the order of the file, without overlap.",
            place(at, wanted.len())
        ));
        return hint;
    }
    if eof && let Some(at) = seek_sequence(lines, wanted, /*start*/ 0, /*eof*/ false) {
        hint.push_str(&format!(
            "\nThe file has them at {}, which is not its end.",
            place(at, wanted.len())
        ));
        return hint;
    }
    if let Some(at) = closest(lines, wanted) {
        let found = &lines[at..at + wanted.len()];
        hint.push_str(&format!(
            "\nThe closest text in the file is at {}:\n{}",
            place(at, wanted.len()),
            shown(found)
        ));
    }
    hint
}

pub(crate) fn place(at: usize, len: usize) -> String {
    match len {
        1 => format!("line {}", at + 1),
        _ => format!("lines {}-{}", at + 1, at + len),
    }
}

/// `lines` without the numbers a read puts before them, if each that is not blank has one and
/// the numbers go up. A file can have such text of its own, but then the lines are found as they are.
fn without_line_numbers(lines: &[String]) -> Option<Vec<String>> {
    let mut last = 0;
    let mut bare = Vec::with_capacity(lines.len());
    for line in lines {
        if line.trim().is_empty() {
            bare.push(line.clone());
            continue;
        }
        let text = line.trim_start();
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        let number: usize = text[..digits].parse().ok()?;
        let rest = &text[digits..];
        let rest = rest
            .strip_prefix('\t')
            .or_else(|| rest.strip_prefix(": "))?;
        if number <= last {
            return None;
        }
        last = number;
        bare.push(rest.to_string());
    }
    (last > 0).then_some(bare)
}

/// Where the lines most like `wanted` begin, if they are close enough to be of use.
fn closest(lines: &[String], wanted: &[String]) -> Option<usize> {
    let places = (lines.len() + 1).checked_sub(wanted.len())?;
    let letters: usize = wanted.iter().map(|line| line.trim().len()).sum();
    if letters == 0 || places.saturating_mul(wanted.len()) > MOST_COMPARED {
        return None;
    }
    let mut best = (CLOSE, None);
    for at in 0..places {
        // A long line says more about the place than a brace does.
        let alike: f64 = wanted
            .iter()
            .zip(&lines[at..])
            .map(|(wanted, line)| likeness(wanted.trim(), line.trim()) * wanted.trim().len() as f64)
            .sum();
        let alike = alike / letters as f64;
        if alike > best.0 {
            best = (alike, Some(at));
        }
    }
    best.1
}

/// How much of two lines is the same at their start and at their end, from 0 to 1.
fn likeness(one: &str, other: &str) -> f64 {
    let (one, other) = (one.as_bytes(), other.as_bytes());
    let longest = one.len().max(other.len());
    if longest == 0 {
        return 1.0;
    }
    let start = one.iter().zip(other).take_while(|(a, b)| a == b).count();
    let end = one[start..]
        .iter()
        .rev()
        .zip(other[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (start + end) as f64 / longest as f64
}

/// The lines as the file has them, cut where they are too long to repeat.
fn shown(lines: &[String]) -> String {
    let mut shown = String::new();
    for (count, line) in lines.iter().enumerate() {
        if count == MOST_SHOWN_LINES || shown.len() + line.len() > MOST_SHOWN_BYTES {
            shown.push_str("[The rest is not shown. Read the file.]\n");
            break;
        }
        shown.push_str(line);
        shown.push('\n');
    }
    shown.trim_end_matches('\n').to_string()
}

#[cfg(test)]
#[path = "mismatch_tests.rs"]
mod tests;
