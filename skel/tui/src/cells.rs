//! The blocks of the transcript other than calls (`tool.rs`): what the person said, a note, an
//! error, a checkpoint and what a turn came to; and the rules around what the person writes.
//!
//! Every block keeps to three edges. The first two columns hold one sign or nothing: `╱` is the
//! person's, `✓` done, `✗` failed, `□` stopped or refused, `○` still going and `▲` waits for the
//! person. What Skel says begins at the third column, and what a call printed after a rule of its
//! own there. Only what the model writes begins at the first one, so that it can be copied.

use std::time::Duration;

use crate::Compacted;
use crate::End;
use crate::printable::printable;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::wrap::cut;
use crate::wrap::line_width;
use crate::wrap::untabbed;
use crate::wrap::width as columns;
use crate::wrap::wrap;

/// What the person said, behind the axis and on a band, which marks where a turn begins. Where the
/// terminal cannot draw one, the words are bold.
pub(crate) fn person(text: &str, width: usize, panel: bool) -> Vec<Line> {
    let first = Line::styled(style::AXIS, style::brand().patch(style::bold()));
    let rest = Line::from("  ");
    let mut rows: Vec<Line> = vec![];
    for line in text.trim().lines() {
        let line = Line::from(printable(&line.replace('\t', " ")));
        let first = if rows.is_empty() { &first } else { &rest };
        rows.extend(wrap(&line, width.max(4), first, &rest));
    }
    if panel {
        // The terminal fills it to the edge, so that no spaces are copied with the words.
        return rows
            .into_iter()
            .map(|row| row.under(style::panel()))
            .collect();
    }
    for span in rows.iter_mut().flat_map(|row| &mut row.spans) {
        span.style = span.style.patch(style::bold());
    }
    rows
}

/// A command the person gave to Skel itself, over what it says. It has no band: the model reads
/// nothing of it.
pub(crate) fn command(name: &str) -> Line {
    Line::from(vec![
        Span::styled(style::AXIS, style::brand().patch(style::bold())),
        Span::styled(format!("/{name}"), style::bold()),
    ])
}

/// `line` with spaces to `width`.
pub(crate) fn filled(mut line: Line, width: usize) -> Line {
    let pad = width.saturating_sub(line_width(&line));
    line.spans.push(Span::raw(" ".repeat(pad)));
    line
}

/// `spans` cut to `columns`, ending in `…` when cut.
pub(crate) fn shortened(spans: Vec<Span>, columns: usize) -> Vec<Span> {
    let mut left = columns;
    let mut wide: usize = spans.iter().map(|span| self::columns(&span.content)).sum();
    let mut out = vec![];
    for mut span in spans {
        if wide <= left {
            out.push(span);
            continue;
        }
        let own = self::columns(&span.content);
        if own < left {
            left -= own;
            wide -= own;
            out.push(span);
            continue;
        }
        // The rest does not fit, so this one ends it, whether or not it is cut itself.
        span.content = cut(&format!("{}…", span.content), left);
        out.push(span);
        break;
    }
    out
}

/// What the keys do, with the keys in the terminal's own colour and the rest quiet, so that an eye
/// that looks for a key finds it. Only for words of Skel's own.
pub(crate) fn keyed(hint: &str) -> Vec<Span> {
    let key = |word: &str| {
        let word = word.trim_end_matches(',');
        matches!(
            word,
            "enter" | "esc" | "tab" | "↑" | "↓" | "?" | "/" | "@" | "#2-4"
        ) || ["ctrl+", "shift+", "/ps", "/open"]
            .iter()
            .any(|own| word.starts_with(own))
    };
    let mut out: Vec<Span> = vec![];
    for word in hint.split_inclusive(' ') {
        let look = match key(word.trim_end()) {
            true => Style::new(),
            false => style::dim(),
        };
        match out.last_mut().filter(|last| last.style == look) {
            Some(last) => last.content.push_str(word),
            None => out.push(Span::styled(word, look)),
        }
    }
    out
}

/// The ways to say a label, the longest first.
pub(crate) type Forms = Vec<Vec<Span>>;

/// The labels of a rule: one near each end, and which of them is said shorter last.
#[derive(Default)]
pub(crate) struct Labels {
    pub(crate) left: Forms,
    pub(crate) right: Forms,
    pub(crate) keep_left: bool,
}

/// The longest forms of both labels that `fits` holds, and of two such pairs the one that keeps
/// what matters more. Neither, where even the shortest do not fit.
fn fitting(labels: &Labels, fits: impl Fn(&[Span], &[Span]) -> bool) -> (Vec<Span>, Vec<Span>) {
    let none = vec![];
    let form = |forms: &'_ Forms, at: usize| forms.get(at).cloned().unwrap_or_else(|| none.clone());
    let (lefts, rights) = (labels.left.len(), labels.right.len());
    // The pair that is shortened the least, and of two such the one that keeps what matters more.
    let mut pairs: Vec<(usize, usize)> = (0..=lefts)
        .flat_map(|left| (0..=rights).map(move |right| (left, right)))
        .collect();
    pairs.sort_by_key(|(left, right)| {
        let gone = usize::from(*left == lefts) + usize::from(*right == rights);
        let (kept, all) = match labels.keep_left {
            true => (*left, lefts),
            false => (*right, rights),
        };
        (gone, kept == all, left + right, kept)
    });
    let mut fitting = pairs
        .into_iter()
        .map(|(l, r)| (form(&labels.left, l), form(&labels.right, r)));
    fitting
        .find(|(left, right)| fits(left, right))
        .unwrap_or_default()
}

/// A rule as wide as the window, its labels set in as long as they fit: `─ left ─── right ─`. A
/// full rule is over the place where the person speaks: the composer, and a card.
pub(crate) fn rule(width: usize, look: Style, labels: &Labels) -> Line {
    let wide = |spans: &[Span]| -> usize {
        let own: usize = spans.iter().map(|span| columns(&span.content)).sum();
        if spans.is_empty() { 0 } else { own + 2 }
    };
    let (left, right) = fitting(labels, |left, right| wide(left) + wide(right) + 3 <= width);
    let middle = width.saturating_sub(wide(&left) + wide(&right) + 2);
    let mut spans = vec![];
    let mut line = "─".to_string();
    for (label, after) in [(left, middle), (right, 1)] {
        if !label.is_empty() {
            line.push(' ');
            spans.push(Span::styled(std::mem::take(&mut line), look));
            spans.extend(label);
            line.push(' ');
        }
        line.push_str(&"─".repeat(after));
    }
    let line = cut_plain(
        &line,
        width.saturating_sub(spans.iter().map(|s| columns(&s.content)).sum()),
    );
    spans.push(Span::styled(line, look));
    Line::from(spans)
}

/// The first `room` characters of a piece of a rule.
fn cut_plain(text: &str, room: usize) -> String {
    text.chars().take(room).collect()
}

/// A quiet row under the place where the person speaks: `left` from the third column, as every
/// aside, and `right` up to the window's edge, where the footer under it ends too. No line joins
/// them: two labels on a rule read as a row of words with dashes between.
pub(crate) fn beside(width: usize, labels: &Labels) -> Line {
    let own = |spans: &[Span]| -> usize { spans.iter().map(|span| columns(&span.content)).sum() };
    let needs = |left: &[Span], right: &[Span]| {
        let gap = if left.is_empty() || right.is_empty() {
            0
        } else {
            2
        };
        2 + own(left) + gap + own(right)
    };
    let (left, right) = fitting(labels, |left, right| needs(left, right) <= width);
    let space = width.saturating_sub(2 + own(&left) + own(&right));
    let mut spans = vec![Span::raw(" ".repeat(width.min(2)))];
    spans.extend(left);
    if !right.is_empty() {
        spans.push(Span::raw(" ".repeat(space)));
        spans.extend(right);
    }
    Line::from(spans)
}

/// `rows` under a rule, and over a quiet row that says what the keys do.
pub(crate) fn ruled(
    rows: Vec<Line>,
    width: usize,
    look: Style,
    top: &Labels,
    bottom: &Labels,
) -> Vec<Line> {
    let mut out = vec![rule(width, look, top)];
    out.extend(rows);
    out.push(beside(width, bottom));
    out
}

/// The same on a panel, which says by itself where the person writes: no rule is needed then, and
/// the label of the rule stands in the panel's first row.
pub(crate) fn boxed(rows: Vec<Line>, width: usize, top: &Labels, bottom: &Labels) -> Vec<Line> {
    let mut out = vec![beside(width, top)];
    out.extend(rows);
    let mut out: Vec<Line> = out
        .into_iter()
        .map(|row| row.under(style::panel()))
        .collect();
    out.push(beside(width, bottom));
    out
}

/// An aside of Skel's own, set in beside the gutter.
pub(crate) fn note(text: &str, width: usize) -> Vec<Line> {
    let quiet = style::dim();
    let set_in = Line::from("  ");
    let mut out = vec![];
    for row in text.trim_matches('\n').lines() {
        let line = Line::styled(printable(&untabbed(row.trim_end())), quiet);
        out.extend(wrap(&line, width, &set_in, &set_in));
    }
    out
}

/// Something the person should know of, though nothing failed.
pub(crate) fn warning(text: &str, width: usize) -> Vec<Line> {
    let set_in = Line::from("  ");
    let mut rows = vec![];
    for line in text.trim().lines() {
        let mut said = Line::from(printable(&untabbed(line)));
        if rows.is_empty() {
            said.spans.splice(
                0..0,
                [
                    Span::styled("warning", style::waiting()),
                    Span::styled(" · ", style::dim()),
                ],
            );
        }
        rows.extend(wrap(&said, width, &set_in, &set_in));
    }
    rows
}

/// Something that went wrong outside a call, and what the person can do now.
pub(crate) fn error(text: &str, next: Option<&str>, width: usize) -> Vec<Line> {
    let set_in = Line::from("  ");
    let mut rows = vec![];
    for line in text.trim().lines() {
        let first = match rows.is_empty() {
            true => Line::styled("✗ ", style::failed()),
            false => set_in.clone(),
        };
        rows.extend(wrap(&Line::from(printable(line)), width, &first, &set_in));
    }
    if let Some(next) = next {
        let next = Line::styled(printable(next), style::dim());
        rows.extend(wrap(&next, width, &set_in, &set_in));
    }
    rows
}

/// Older context was replaced, by `summary` where the model wrote one, which shows when it is open.
pub(crate) fn compacted(
    how: Compacted,
    summary: Option<&str>,
    width: usize,
    open: bool,
) -> Vec<Line> {
    let what = match how {
        Compacted::Checkpoint => "the model's own summary replaced the older conversation",
        Compacted::Summary => "a summary replaced the older conversation",
        Compacted::Masked => "older command output was removed",
        Compacted::Shortened => "the newest command output was shortened",
    };
    let more = match summary {
        Some(_) if !open => " · ctrl+o",
        _ => "",
    };
    let line = Line::from(vec![
        Span::raw("Compacted"),
        Span::styled(format!(" · {what}{more}"), style::dim()),
    ]);
    let set_in = Line::from("  ");
    let mut rows = wrap(&line, width, &set_in, &set_in);
    if let Some(summary) = summary.filter(|_| open) {
        rows.extend(crate::thought::said_in(summary, width));
    }
    rows
}

/// What a turn came to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tally {
    pub(crate) end: End,
    pub(crate) took: Duration,
    /// The files that patches changed.
    pub(crate) files: usize,
    pub(crate) calls: usize,
    /// Those of them that failed.
    pub(crate) failed: usize,
    /// How often a request broke and was sent again.
    pub(crate) retries: usize,
}

/// What a turn came to: how it ended, how long it took and what it did. What it used is in
/// `/status`, and the footer says how full the context is.
pub(crate) fn tally(tally: &Tally, width: usize) -> Vec<Line> {
    let (mark, look, verb) = match tally.end {
        End::Done => (style::DONE, style::done(), ""),
        // The sign says how it ended, and the words after it how long it took.
        End::Stopped => (style::STOPPED, style::waiting(), ""),
        End::Failed => (style::FAILED, style::failed(), ""),
    };
    let quiet = |text: String| vec![Span::styled(text, style::dim())];
    let mut parts = vec![quiet(format!("{verb}{}", duration(tally.took)))];
    if tally.files > 0 {
        parts.push(quiet(format!("{} edited", count(tally.files, "file"))));
    }
    if tally.calls > 0 {
        let mut part = quiet(count(tally.calls, "action"));
        if tally.failed > 0 {
            part.push(Span::styled(", ", style::dim()));
            // Quiet under a turn that went well: its own sign says how it ended.
            part.push(Span::styled(
                format!("{} failed", tally.failed),
                style::dim(),
            ));
        }
        parts.push(part);
    }
    match tally.retries {
        0 => {}
        1 => parts.push(quiet("1 retry".into())),
        more => parts.push(quiet(format!("{more} retries"))),
    }
    // Parts go from the end until the row holds the rest.
    let mut row = vec![Span::styled(mark, look)];
    for (at, part) in parts.into_iter().enumerate() {
        let used: usize = row.iter().map(|span| columns(&span.content)).sum();
        let own: usize = part.iter().map(|span| columns(&span.content)).sum();
        if at > 0 {
            if used + 3 + own > width {
                break;
            }
            row.push(Span::styled(" · ", style::dim()));
        }
        row.extend(part);
    }
    vec![Line::from(shortened(row, width))]
}

/// `950`, `54.1k`, `100k`, `1.2M`.
pub(crate) fn tokens(count: u64) -> String {
    let (of, unit) = match count {
        0..1_000 => return count.to_string(),
        1_000..999_950 => (count as f64 / 1_000.0, "k"),
        _ => (count as f64 / 1_000_000.0, "M"),
    };
    let said = format!("{of:.1}");
    format!("{}{unit}", said.strip_suffix(".0").unwrap_or(&said))
}

/// `1 call`, `3 calls`.
pub(crate) fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// `340ms`, `4.2s`, `1m 05s`.
pub(crate) fn duration(took: Duration) -> String {
    match took.as_millis() {
        millis @ 0..1_000 => format!("{millis}ms"),
        millis @ 1_000..9_950 => format!("{:.1}s", millis as f64 / 1_000.0),
        millis => clock(millis.max(10_000) as u64 / 1_000),
    }
}

/// Whole `seconds` as they count up: `12s`, `3m 08s`, `1h 02m`.
pub(crate) use skel_events::clock;

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn a_band_is_under_every_row_and_adds_no_spaces() {
        let rows = person("fix the\n\tparser please", 14, true);
        let banded = |row: &Line| row.spans.iter().all(|span| span.style.bg.is_some());
        assert!(rows.iter().all(banded), "{rows:?}");
        assert_eq!(plain(&rows), ["╱ fix the", "  parser", "  please"]);
        let bare = person("hi", 5, false);
        assert_eq!(plain(&bare), ["╱ hi"]);
        assert!(
            bare[0]
                .spans
                .iter()
                .all(|span| span.style.marks & crate::text::BOLD != 0)
        );
    }

    #[test]
    fn a_rule_says_its_labels_shorter_before_it_drops_one() {
        let forms =
            |forms: &[&str]| -> Forms { forms.iter().map(|text| vec![Span::raw(*text)]).collect() };
        let labels = Labels {
            left: forms(&["Working 12s"]),
            right: forms(&["model · high", "model"]),
            keep_left: true,
        };
        let shown = |width| rule(width, Style::new(), &labels).plain();
        assert_eq!(shown(34), "─ Working 12s ───── model · high ─");
        assert_eq!(shown(29), "─ Working 12s ─────── model ─");
        assert_eq!(shown(20), "─ Working 12s ──────");
        assert_eq!(shown(6), "──────");
        for width in 0..60 {
            assert_eq!(columns(&shown(width)), width, "{width}");
        }
    }

    #[test]
    fn a_turn_is_tallied_on_one_row() {
        let done = Tally {
            end: End::Done,
            took: Duration::from_millis(12_300),
            files: 2,
            calls: 5,
            failed: 1,
            retries: 2,
        };
        let row = &plain(&tally(&done, 100))[0];
        assert_eq!(
            row,
            "✓ 12s · 2 files edited · 5 actions, 1 failed · 2 retries"
        );
        for width in 8..100 {
            assert!(line_width(&tally(&done, width)[0]) <= width, "{width}");
        }
    }
}
