//! What to tell a model whose patch does not match the file, so that it can send a right one.

use std::fmt;

use crate::ApplyPatchError;
use crate::seek_sequence::seek_sequence;

/// The least two texts must have in common, from 0 to 1, to be shown as close.
const CLOSE: f64 = 0.6;
/// The most lines compared to find the closest ones, so that a huge file costs little.
const MOST_COMPARED: usize = 2_000_000;
const MOST_SHOWN_LINES: usize = 20;
const MOST_SHOWN_BYTES: usize = 2_000;
/// The most bytes about all hunks that do not fit, and then to name those that are left.
const MOST_TOLD_BYTES: usize = 8_000;
const MOST_NAMED_BYTES: usize = 2_000;
/// The most hunks of a file that get a hint. To find the closest lines takes the longest.
const MOST_HINTS: usize = 10;

/// What does not fit of a patch, in its order, so that all of it can be mended at once.
#[derive(Debug, Default, PartialEq)]
pub struct Misses(Vec<Miss>);

#[derive(Debug, PartialEq)]
struct Miss {
    /// Which hunk it is, for where there is no room for more.
    name: String,
    what: String,
    /// The lines that the file does not have.
    wanted: Vec<String>,
    hint: String,
}

impl Misses {
    pub(crate) fn add(
        &mut self,
        name: String,
        what: String,
        wanted: &[String],
        hint: impl FnOnce() -> String,
    ) {
        let hint = match self.0.len() < MOST_HINTS {
            true => hint(),
            false => String::new(),
        };
        self.0.push(Miss {
            name,
            what,
            wanted: wanted.to_vec(),
            hint,
        });
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Makes one error of those of the files of a patch. That of a single file stays as it is.
    pub(crate) fn of_files(mut errors: Vec<(String, ApplyPatchError)>) -> Option<ApplyPatchError> {
        if errors.len() < 2 {
            return errors.pop().map(|(_, error)| error);
        }
        let mut all = Self::default();
        for (file, error) in errors {
            match error {
                ApplyPatchError::ComputeReplacements(own) => all.0.extend(own.0),
                other => all.add(file, other.to_string(), /*wanted*/ &[], String::new),
            }
        }
        Some(ApplyPatchError::ComputeReplacements(all))
    }
}

impl Miss {
    /// What is to say of it. `short` is for one of several.
    fn told(&self, short: bool) -> String {
        let wanted = match (self.wanted.is_empty(), short) {
            (true, _) => String::new(),
            (false, false) => format!("\n{}", self.wanted.join("\n")),
            (false, true) => {
                format!("\n{}", shown(&self.wanted, "[The rest is in your patch.]"))
            }
        };
        format!("{}{wanted}{}", self.what, self.hint)
    }
}

impl fmt::Display for Misses {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let [miss] = self.0.as_slice() {
            return f.write_str(&miss.told(/*short*/ false));
        }
        write!(f, "{} hunks do not fit.", self.0.len())?;
        let (mut room, mut left) = (MOST_TOLD_BYTES, Vec::new());
        for miss in &self.0 {
            let told = miss.told(/*short*/ true);
            match room.checked_sub(told.len()) {
                Some(rest) => {
                    room = rest;
                    write!(f, "\n\n{told}")?;
                }
                None => left.push(miss.name.as_str()),
            }
        }
        if left.is_empty() {
            return Ok(());
        }
        let mut room = MOST_NAMED_BYTES;
        let named = left
            .iter()
            .take_while(|name| match room.checked_sub(name.len()) {
                Some(rest) => {
                    room = rest;
                    true
                }
                None => false,
            })
            .count();
        write!(f, "\n\nThe others: {}", left[..named].join(", "))?;
        match left.len() - named {
            0 => f.write_str("."),
            more => write!(f, " and {more} more."),
        }
    }
}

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
            shown(found, "[The rest is not shown. Read the file.]")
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

/// The lines as they are, with `cut` in place of the rest where they are too long to repeat.
fn shown(lines: &[String], cut: &str) -> String {
    let mut shown = String::new();
    for (count, line) in lines.iter().enumerate() {
        if count == MOST_SHOWN_LINES || shown.len() + line.len() > MOST_SHOWN_BYTES {
            shown.push_str(cut);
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
