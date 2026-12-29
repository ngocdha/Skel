//! The formulas in a text of Markdown, which knows none. They are found before it is parsed, since a
//! `_` or a `\[` in one means something else there, and each gives its place to a mark that is drawn
//! as the formula.
//!
//! `$…$` and `\(…\)` stand in a line, `$$…$$` and `\[…\]` on lines of their own too. A dollar is mostly a
//! price or a variable, so what is no formula for certain stays as it was written, and so does one that
//! cannot be drawn.

use std::ops::Range;

use pulldown_cmark::Event;
use pulldown_cmark::Parser;
use pulldown_cmark::Tag;

use super::drawing;
use crate::printable::printable;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;

/// Around the number of a formula. In a text that has one of these already, no formula is drawn.
const OPEN: char = '\u{e0f0}';
const CLOSE: char = '\u{e0f1}';
/// What begins a formula, or keeps a dollar from doing so.
const SIGNS: [char; 2] = ['$', '\\'];

pub(super) struct Formula {
    pub(super) tex: String,
    /// As it was written, with the signs around it.
    pub(super) typed: String,
}

/// The formulas of a text, by the numbers in their marks.
#[derive(Default)]
pub(super) struct Formulas(Vec<Formula>);

/// `text` with a mark for each formula. `None` where it has none.
pub(super) fn found(text: &str) -> Option<(String, Formulas)> {
    if !text.contains(SIGNS) || text.contains([OPEN, CLOSE]) {
        return None;
    }
    let taken = taken(text);
    let mut formulas = vec![];
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(at) = text[from..].find(SIGNS).map(|next| from + next) {
        let mark = format!("{OPEN}{}{CLOSE}", formulas.len());
        let on_lines = on_lines(text, at).filter(|own| own.closed && free(&taken, at..own.end));
        let (end, tex, mark) = if let Some(own) = on_lines {
            // A fence has rows of its own wherever it stands, and nothing in it is Markdown.
            let indent = &text[line_start(text, at)..at];
            (own.end, own.tex, format!("```{mark}\n{indent}```"))
        } else if let Some((end, tex)) = in_line(text, at)
            && free(&taken, at..end)
            && drawing::inline(tex, Style::new()).is_some()
        {
            (end, tex, mark)
        } else {
            // Past the character that a backslash is said of, or past every dollar of a run.
            let rest = &text[at + 1..];
            from = at + 1;
            from += match text[at..].starts_with('\\') {
                true => rest.chars().next().map_or(0, char::len_utf8),
                false => rest.len() - rest.trim_start_matches('$').len(),
            };
            continue;
        };
        formulas.push(Formula {
            tex: tex.to_string(),
            typed: text[at..end].to_string(),
        });
        out.push_str(&text[copied..at]);
        out.push_str(&mark);
        (copied, from) = (end, end);
    }
    out.push_str(&text[copied..]);
    (!formulas.is_empty()).then_some((out, Formulas(formulas)))
}

/// What Markdown takes as it is, or as an address: there a dollar is one.
fn taken(text: &str) -> Vec<Range<usize>> {
    let mut taken: Vec<Range<usize>> = vec![];
    for (event, range) in Parser::new_ext(text, super::options()).into_offset_iter() {
        let own = matches!(
            event,
            Event::Code(_)
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. })
        );
        // Those inside one that is taken add nothing.
        if own && taken.last().is_none_or(|last| last.end <= range.start) {
            taken.push(range);
        }
    }
    taken
}

/// Whether nothing of `own` is among what is `taken`.
fn free(taken: &[Range<usize>], own: Range<usize>) -> bool {
    let next = taken.partition_point(|taken| taken.end <= own.start);
    taken.get(next).is_none_or(|taken| taken.start >= own.end)
}

/// Where the lines of a formula start that has them to itself, when `at` is inside of it, or may be once more
/// of it is written.
pub(super) fn around(text: &str, at: usize) -> Option<usize> {
    if !text[..at].contains(SIGNS) {
        return None;
    }
    let taken = taken(text);
    let mut from = 0;
    while let Some(next) = text[from..at].find(SIGNS).map(|next| from + next) {
        // Its sign is not in code: what follows can still look like some to Markdown.
        let own = on_lines(text, next).filter(|_| free(&taken, next..next + 1));
        from = match own {
            Some(own) if own.end > at => return Some(line_start(text, next)),
            Some(own) => own.end,
            None => next + 1,
        };
    }
    None
}

/// A formula that has its lines to itself.
struct OnLines<'a> {
    tex: &'a str,
    end: usize,
    /// What closes it has come. Without that it is one only as far as is known.
    closed: bool,
}

/// The one that begins at `at`: `$$` or `\[` is the first on its line, what closes it is the last on its own, and no
/// line between them is blank, which would end the paragraph.
fn on_lines(text: &str, at: usize) -> Option<OnLines<'_>> {
    let closes = match text.get(at..at + 2)? {
        "$$" => "$$",
        "\\[" => "\\]",
        _ => return None,
    };
    if !text[line_start(text, at)..at].trim().is_empty() {
        return None;
    }
    let inner = &text[at + 2..];
    let close = inner.find(closes);
    let tex = &inner[..close.unwrap_or(inner.len())];
    let mut between = tex.split('\n').skip(1).peekable();
    while let Some(line) = between.next() {
        if line.trim().is_empty() && between.peek().is_some() {
            return None;
        }
    }
    let tex = tex.trim();
    let Some(close) = close else {
        return Some(OnLines {
            tex,
            end: text.len(),
            closed: false,
        });
    };
    let after = &inner[close + 2..];
    let last = after
        .lines()
        .next()
        .is_none_or(|rest| rest.trim().is_empty());
    (last && is_math(tex)).then_some(OnLines {
        tex,
        end: at + 2 + close + 2,
        closed: true,
    })
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |end| end + 1)
}

/// The formula that begins at `at` and ends in the same line: its end, and its TeX.
fn in_line(text: &str, at: usize) -> Option<(usize, &str)> {
    let line = text[at..].lines().next()?;
    let (opens, closes) = [("$$", "$$"), ("$", "$"), ("\\(", "\\)")]
        .into_iter()
        .find(|(opens, _)| line.starts_with(opens))?;
    let inner = &line[opens.len()..];
    let tex = &inner[..closing(inner, closes)?];
    let end = at + opens.len() + tex.len() + closes.len();
    // Two cells of a table.
    if tex.contains(" | ") && text[line_start(text, at)..].trim_start().starts_with('|') {
        return None;
    }
    let loose = tex != tex.trim();
    let tex = tex.trim();
    // `US$5`, `a/$b`, `$5 and $10`, `${A}/${B}`, `($) and ($)`: no formula begins in the middle of a word or a
    // path or with what closes a bracket, and none ends before what goes on. A single dollar touches it, and
    // two that do not are more often a process's number.
    let begins = |c: char| c.is_whitespace() || "([{\"'*_~|:;,.-–—“‘".contains(c);
    let goes_on = |c: char| c.is_alphanumeric() || "${(".contains(c);
    let apart = text[..at].chars().next_back().is_none_or(begins)
        && !text[end..].starts_with(goes_on)
        && !tex.starts_with([')', ']', '}'])
        && !(loose && (opens == "$" || !has_sign(tex)));
    ((apart || opens == "\\(") && is_math(tex)).then_some((end, tex))
}

/// Where `closes` comes first in `text`. What a backslash is said of closes nothing, and another kind of dollar ends
/// the search.
fn closing(text: &str, closes: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        at += text[at..].find(SIGNS)?;
        let rest = &text[at..];
        if rest.starts_with(closes) {
            return Some(at);
        }
        let said_of = rest.strip_prefix('\\')?.chars().next()?;
        at += 1 + said_of.len_utf8();
    }
}

/// Whether `tex` is a formula, and not words between two signs that mean something else.
fn is_math(tex: &str) -> bool {
    let name = (1..=3).contains(&tex.chars().count()) && tex.chars().all(char::is_alphabetic);
    name || has_sign(tex)
}

fn has_sign(tex: &str) -> bool {
    tex.contains(|c: char| c.is_ascii_digit() || "\\^_=+<>/|!()".contains(c))
}

impl Formulas {
    /// The formula whose mark is all of `text`.
    pub(super) fn marked(&self, text: &str) -> Option<&Formula> {
        let number = text.strip_prefix(OPEN)?.strip_suffix(CLOSE)?;
        self.0.get(number.parse::<usize>().ok()?)
    }

    /// `text` in `look`, its formulas drawn.
    pub(super) fn drawn(&self, text: &str, look: Style) -> Line {
        let mut line = Line::default();
        for piece in pieces(text) {
            let formula = self.marked(piece);
            match formula.and_then(|own| drawing::inline(&own.tex, look)) {
                Some(formula) => line.spans.extend(formula.spans),
                None => line.spans.push(Span::styled(printable(piece), look)),
            }
        }
        line
    }

    /// `text` as it was written, where nothing is drawn.
    pub(super) fn typed(&self, text: &str) -> String {
        let typed = |piece| self.marked(piece).map_or(piece, |own| &own.typed);
        pieces(text).map(typed).collect()
    }
}

/// The marks in `text`, and the words between them.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(CLOSE).flat_map(|part| {
        let (words, mark) = part.split_at(part.find(OPEN).unwrap_or(part.len()));
        [words, mark].into_iter().filter(|piece| !piece.is_empty())
    })
}

#[cfg(test)]
#[path = "math_tests.rs"]
mod tests;
