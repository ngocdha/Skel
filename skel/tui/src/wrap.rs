//! Styled lines wrapped to a width by display columns, at word boundaries, with a prefix for the
//! first row and another for the rest (a hanging indent), so a long command or a paragraph never
//! breaks mid-word and its continuation sits under its own start. A word and the punctuation that
//! runs into it, and the words of a code span, keep to one row where a row holds them. A word wider
//! than the row is split; nothing is ever wider than `width`.

use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;
use unicode_width::UnicodeWidthStr;

/// A space a row is not broken at while a row holds what it joins: the spaces of code. Drawn as
/// a space, so what is copied from the screen is what was written.
pub(crate) const NO_BREAK: char = '\u{a0}';

/// What follows a word.
#[derive(Clone, Copy, PartialEq)]
enum After {
    /// A space, where a row may end.
    Space,
    /// A space that keeps its words on one row when a row holds them.
    Joint,
    /// The next word, with nothing between: "`code`," or "a**b**".
    Nothing,
}

/// The columns `c` takes, or more. The selector that turns a sign into an emoji (`⚠️`) makes it two
/// wide in some terminals and not in others. Counted as one, a row is never wider than it is
/// taken for, and at worst a column short.
pub(crate) fn cell(c: char) -> usize {
    match c {
        '\u{fe0f}' => 1,
        c => c.width().unwrap_or(0),
    }
}

/// The columns `text` takes.
pub(crate) fn width(text: &str) -> usize {
    text.chars().map(cell).sum()
}

pub(crate) fn line_width(line: &Line) -> usize {
    line.spans.iter().map(|span| width(&span.content)).sum()
}

/// The columns each character of `text` takes. A terminal that `joins` draws an emoji made of others as
/// one sign two columns wide, and the first character has both; any other may draw them side by side.
/// Never more than [`cell`] says, so what fits by that fits by this.
pub(crate) fn cells(text: &str, joins: bool) -> Vec<usize> {
    if !joins {
        return text.chars().map(cell).collect();
    }
    let mut cells = vec![];
    for cluster in text.graphemes(true) {
        let from = cells.len();
        cells.extend(cluster.chars().map(cell));
        let own = &mut cells[from..];
        if is_joined(cluster) && own.iter().sum::<usize>() > 2 && cluster.width() == 2 {
            own.fill(0);
            own[0] = 2;
        }
    }
    cells
}

/// Whether `cluster` is emoji joined into one, or one with a skin tone. Terminals that join agree on
/// how wide these are, and not on the clusters of every script.
fn is_joined(cluster: &str) -> bool {
    let toned = |c| ('\u{1f3fb}'..='\u{1f3ff}').contains(&c);
    cluster.contains(toned)
        || cluster.contains('\u{200d}') && !cluster.starts_with(char::is_alphabetic)
}

/// As [`line_width`], in a terminal that `joins`.
pub(crate) fn drawn_width(line: &Line, joins: bool) -> usize {
    if !joins {
        return line_width(line);
    }
    let spans = line.spans.iter();
    spans.flat_map(|span| cells(&span.content, joins)).sum()
}

/// `line` wrapped to `width` columns: rows start with `first`, then `rest`.
pub(crate) fn wrap(line: &Line, width: usize, first: &Line, rest: &Line) -> Vec<Line> {
    let mut rows: Vec<Line> = vec![];
    let mut row = first.clone();
    let mut used = line_width(first);
    let indent = line_width(rest);
    let room = width.max(indent + 1);
    let mut pending_space: Option<Style> = None;
    let mut fresh = true;
    let words = words(line);
    let runs = runs(&words);
    for ((mut word, style, after, space), run) in words.into_iter().zip(runs) {
        // A word and what runs into it ("`code`," or "(**b**)"), and the words of a code span,
        // go to the next row together when a row holds them: no row starts with the comma.
        let gap = usize::from(pending_space.is_some());
        if !fresh && used + gap + run > room && indent + run <= room {
            rows.push(std::mem::replace(&mut row, rest.clone()));
            used = indent;
            fresh = true;
        }
        loop {
            let gap = usize::from(pending_space.is_some() && !fresh);
            let w = self::width(&word);
            if used + gap + w <= room {
                if gap == 1 {
                    row.spans
                        .push(Span::styled(" ", pending_space.unwrap_or_default()));
                }
                row.spans.push(Span::styled(word, style));
                used += gap + w;
                fresh = false;
                break;
            }
            if !fresh {
                rows.push(std::mem::replace(&mut row, rest.clone()));
                used = indent;
                fresh = true;
                continue;
            }
            let tail = word.split_off(split(&word, room.saturating_sub(used).max(1)));
            row.spans
                .push(Span::styled(std::mem::replace(&mut word, tail), style));
            rows.push(std::mem::replace(&mut row, rest.clone()));
            used = indent;
            if word.is_empty() {
                break;
            }
        }
        pending_space = (after != After::Nothing).then_some(space);
    }
    if !fresh || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// A word, its style, what follows it, and the style of the space that does: the span's the
/// space is written in, so a link's underline ends with its last word.
type Word = (String, Style, After, Style);

/// The words of `line`, and what follows each.
fn words(line: &Line) -> Vec<Word> {
    let mut out: Vec<Word> = vec![];
    for span in &line.spans {
        let style = span.style;
        let mut word = String::new();
        for c in span.content.chars() {
            if c.is_whitespace() {
                let after = if c == NO_BREAK {
                    After::Joint
                } else {
                    After::Space
                };
                if !word.is_empty() {
                    out.push((std::mem::take(&mut word), style, after, style));
                } else if let Some(last) = out.last_mut() {
                    (last.2, last.3) = (after, style);
                }
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            out.push((word, style, After::Nothing, style));
        }
    }
    out
}

/// For each word, the columns kept on one row from it on: the words that run into it, and where
/// a code span starts, the span. A span no row holds is then broken at its spaces, as words are.
fn runs(words: &[Word]) -> Vec<usize> {
    let mut runs = vec![0; words.len()];
    let (mut glued, mut whole) = (0, 0);
    for (at, (word, _, after, _)) in words.iter().enumerate().rev() {
        let width = width(word);
        (glued, whole) = match after {
            After::Space => (width, width),
            After::Joint => (width, width + 1 + whole),
            After::Nothing => (width + glued, width + whole),
        };
        let before = at.checked_sub(1).and_then(|at| words.get(at));
        runs[at] = match before.map(|word| word.2) {
            None | Some(After::Space) => whole,
            Some(After::Joint) => glued,
            Some(After::Nothing) => 0,
        };
    }
    runs
}

/// A line of code or of output with each tab run out to the next fourth column: a terminal's own stops are
/// eight wide, and an escaped tab is not what was written.
pub(crate) fn untabbed(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut column = 0;
    for (at, piece) in line.split('\t').enumerate() {
        if at > 0 {
            let pad = 4 - column % 4;
            out.extend(std::iter::repeat_n(' ', pad));
            column += pad;
        }
        out.push_str(piece);
        column += width(piece);
    }
    out
}

/// The byte index where `word` is cut to fit `columns`: its length when it fits.
fn split(word: &str, columns: usize) -> usize {
    let mut used = 0;
    for (at, c) in word.char_indices() {
        let w = cell(c);
        if used + w > columns && at > 0 {
            return at;
        }
        used += w;
    }
    word.len()
}

/// `text` in rows of at most `columns`, broken anywhere and keeping its spaces: for code, whose
/// indentation and alignment mean something.
pub(crate) fn hard(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut rows = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = cell(c);
        if used + w > columns && rows.last().is_some_and(|row| !row.is_empty()) {
            rows.push(String::new());
            used = 0;
        }
        if let Some(row) = rows.last_mut() {
            row.push(c);
        }
        used += w;
    }
    rows
}

/// The same, broken after a space where there is one in the second half of a row, so that a flag or a
/// path stays whole. Every character is kept, spaces too: nothing shown differs from what it is.
pub(crate) fn soft(text: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut rows = vec![];
    let mut rest = text;
    while width(rest) > columns {
        let mut used = 0;
        let mut end = rest.len();
        let mut space = None;
        for (at, c) in rest.char_indices() {
            used += cell(c);
            if used > columns && at > 0 {
                end = at;
                break;
            }
            if c == ' ' && used * 2 > columns {
                space = Some(at + 1);
            }
        }
        // A space right after the row's end belongs to it no more than to the next one.
        let (row, after) = rest.split_at(space.unwrap_or(end));
        rows.push(row.to_string());
        rest = after;
    }
    if !rest.is_empty() || rows.is_empty() {
        rows.push(rest.to_string());
    }
    rows
}

/// `line` in rows of at most `columns`, broken anywhere with its styles kept: what the terminal
/// would do to a row too wide, done first so the rows drawn are the rows counted.
pub(crate) fn fit(line: Line, columns: usize) -> Vec<Line> {
    fit_drawn(line, columns, false)
}

/// As [`fit`], in a terminal that `joins`.
pub(crate) fn fit_drawn(line: Line, columns: usize, joins: bool) -> Vec<Line> {
    let columns = columns.max(1);
    if drawn_width(&line, joins) <= columns {
        return vec![line];
    }
    let mut rows = vec![Line::default()];
    let mut used = 0;
    for span in &line.spans {
        let style = span.style;
        let mut text = String::new();
        for (c, w) in span.content.chars().zip(cells(&span.content, joins)) {
            if used + w > columns {
                if let Some(row) = rows.last_mut() {
                    row.spans
                        .push(Span::styled(std::mem::take(&mut text), style));
                }
                rows.push(Line::default());
                used = 0;
            }
            text.push(c);
            used += w;
        }
        if let Some(row) = rows.last_mut() {
            row.spans.push(Span::styled(text, style));
        }
    }
    rows
}

/// `text` cut to `columns` at its start, where a path says least.
pub(crate) fn cut_start(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_string();
    }
    let mut kept = text.len();
    let mut used = 1;
    for (at, c) in text.char_indices().rev() {
        used += cell(c);
        if used > columns {
            break;
        }
        kept = at;
    }
    format!("…{}", &text[kept..])
}

/// `text` cut to `columns`, ending in `…` when cut.
pub(crate) fn cut(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = cell(c);
        if used + w + 1 > columns {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    out
}

#[cfg(test)]
#[path = "wrap_tests.rs"]
mod tests;
