//! The blocks of the transcript other than calls (`tool.rs`): what the person said, a note, an
//! error, a checkpoint, and the rule that ends a turn.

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

/// What the person said, behind the axis: on a panel of its own where the terminal can draw one.
pub(crate) fn person(text: &str, width: usize, panel: bool) -> Vec<Line> {
    let first = Line::styled(style::AXIS, style::brand().patch(style::bold()));
    let rest = Line::from("  ");
    let inner = width.saturating_sub(2 * usize::from(panel)).max(4);
    let mut rows: Vec<Line> = vec![];
    for line in text.trim().lines() {
        let line = Line::from(printable(&line.replace('\t', " ")));
        let first = if rows.is_empty() { &first } else { &rest };
        rows.extend(wrap(&line, inner, first, &rest));
    }
    if !panel {
        for span in rows.iter_mut().flat_map(|row| &mut row.spans) {
            span.style = span.style.patch(style::bold());
        }
        return rows;
    }
    let blank = Line::styled(" ".repeat(width), style::panel());
    let mut out = vec![blank.clone()];
    out.extend(rows.into_iter().map(|mut row| {
        row.spans.insert(0, Span::raw(" "));
        filled(row, width).under(style::panel())
    }));
    out.push(blank);
    out
}

/// `line` with spaces to `width`.
pub(crate) fn filled(mut line: Line, width: usize) -> Line {
    let pad = width.saturating_sub(line_width(&line));
    line.spans.push(Span::raw(" ".repeat(pad)));
    line
}

/// `rows` in a rounded frame `width` wide, labels set into its top and bottom borders.
pub(crate) fn framed(
    rows: Vec<Line>,
    width: usize,
    look: Style,
    top: (Vec<Span>, Vec<Span>),
    bottom: (Vec<Span>, Vec<Span>),
) -> Vec<Line> {
    let mut out = vec![edge('╭', '╮', width, look, top, None)];
    let inner = width.saturating_sub(4);
    for row in rows {
        let mut row = filled(row, inner);
        row.spans.insert(0, Span::styled("│ ", look));
        row.spans.push(Span::styled(" │", look));
        out.push(row);
    }
    out.push(edge('╰', '╯', width, look, bottom, None));
    out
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

/// One border: its corners, a label near each end and between them `run`, or a plain rule. The
/// left label goes when both do not fit, and the one that is left is cut to fit.
pub(crate) fn edge(
    left: char,
    right: char,
    width: usize,
    look: Style,
    (mut before, mut after): (Vec<Span>, Vec<Span>),
    run: Option<&dyn Fn(usize) -> Vec<Span>>,
) -> Line {
    let wide = |spans: &Vec<Span>| -> usize {
        let label: usize = spans.iter().map(|span| columns(&span.content)).sum();
        if spans.is_empty() { 0 } else { label + 3 }
    };
    let inner = width.saturating_sub(2);
    if !after.is_empty() && wide(&before) + wide(&after) > inner {
        before.clear();
    }
    for label in [&mut before, &mut after] {
        if wide(label) > inner {
            // Of less than this nothing can be read.
            let room = inner.saturating_sub(3);
            *label = if room < 4 {
                vec![]
            } else {
                shortened(std::mem::take(label), room)
            };
        }
    }
    let middle = inner.saturating_sub(wide(&before) + wide(&after));
    let mut spans = vec![Span::styled(left, look)];
    if !before.is_empty() {
        spans.push(Span::styled("─ ", look));
        spans.append(&mut before);
        spans.push(Span::raw(" "));
    }
    match run {
        Some(run) => spans.extend(run(middle)),
        None => spans.push(Span::styled("─".repeat(middle), look)),
    }
    if !after.is_empty() {
        spans.push(Span::raw(" "));
        spans.append(&mut after);
        spans.push(Span::styled(" ─", look));
    }
    spans.push(Span::styled(right, look));
    Line::from(spans)
}

/// A quiet line of Skel's own. Its rows are kept as they are, and only one too wide wraps.
pub(crate) fn note(text: &str, width: usize) -> Vec<Line> {
    let quiet = style::dim();
    let mut out = vec![];
    for row in text.trim_matches('\n').lines() {
        let row = printable(&untabbed(row.trim_end()));
        if columns(&row) <= width {
            out.push(Line::styled(row, quiet));
        } else {
            let line = Line::styled(row, quiet);
            out.extend(wrap(&line, width, &Line::default(), &Line::default()));
        }
    }
    out
}

/// Something that went wrong outside a call.
pub(crate) fn error(text: &str, width: usize) -> Vec<Line> {
    let mut rows = vec![];
    for line in text.trim().lines() {
        let line = Line::styled(printable(line), style::failed());
        let first = if rows.is_empty() { "✗ " } else { "  " };
        let first = Line::styled(first, style::failed());
        rows.extend(wrap(&line, width, &first, &Line::from("  ")));
    }
    rows
}

/// Older context was replaced.
pub(crate) fn compacted(how: Compacted, width: usize) -> Vec<Line> {
    let (name, what) = match how {
        Compacted::Checkpoint => (
            "Checkpoint",
            "the model replaced older context with its summary",
        ),
        Compacted::Summary => ("Compacted", "a summary replaced older context"),
        Compacted::Masked => ("Compacted", "older tool results were left out"),
    };
    let line = Line::from(vec![
        Span::styled(name, style::brand().patch(style::bold())),
        Span::styled(format!(" · {what}"), style::dim()),
    ]);
    let first = Line::styled("◎ ", style::brand());
    wrap(&line, width, &first, &Line::from("  "))
}

/// What a turn came to.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tally {
    pub(crate) end: End,
    pub(crate) took: Duration,
    /// The part of it the model was writing or thinking, no call running.
    pub(crate) wrote: Duration,
    pub(crate) calls: usize,
    pub(crate) input: u64,
    pub(crate) cached: u64,
    pub(crate) output: u64,
}

/// The rule under a turn, with how long it took and what it used.
pub(crate) fn tally(tally: &Tally, width: usize) -> Vec<Line> {
    let (mark, look, verb) = match tally.end {
        End::Done => ("✓", style::done(), ""),
        End::Stopped => ("■", style::waiting(), "stopped after "),
        End::Failed => ("✗", style::failed(), "failed after "),
    };
    let mut parts = vec![format!("{verb}{}", duration(tally.took))];
    if tally.calls > 0 {
        parts.push(count(tally.calls, "call"));
    }
    if tally.input + tally.output > 0 {
        let mut used = format!("↑ {}", tokens(tally.input));
        if tally.cached > 0 {
            used.push_str(&format!(" ({} cached)", tokens(tally.cached)));
        }
        parts.push(format!("{used} ↓ {}", tokens(tally.output)));
        // A rate over less than this says more about the clock than the model.
        if tally.wrote >= Duration::from_millis(500) && tally.output >= 20 {
            let rate = tally.output as f64 / tally.wrote.as_secs_f64();
            parts.push(format!("{rate:.0} tok/s"));
        }
    }
    // Parts go from the end until the row holds the rest.
    let fits = |parts: &[String]| columns(&parts.join(" · ")) + 5 <= width;
    while parts.len() > 1 && !fits(&parts) {
        parts.pop();
    }
    let said = format!(" {} ", cut(&parts.join(" · "), width.saturating_sub(5)));
    let rest = width.saturating_sub(columns(&said) + 3);
    vec![Line::from(vec![
        Span::styled("─ ", style::dim()),
        Span::styled(mark, look),
        Span::styled(format!("{said}{}", "─".repeat(rest)), style::dim()),
    ])]
}

/// `950`, `54.1k`, `1.2M`.
pub(crate) fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..999_950 => format!("{:.1}k", count as f64 / 1_000.0),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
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
pub(crate) fn clock(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn a_panel_is_filled_to_the_edge() {
        let rows = person("fix the\n\tparser please", 14, true);
        assert!(rows.iter().all(|row| line_width(row) == 14), "{rows:?}");
        assert_eq!(rows.len(), 5);
        assert_eq!(plain(&person("hi", 14, false)), ["╱ hi"]);
    }

    #[test]
    fn a_border_drops_labels_that_do_not_fit() {
        let label = |text: &str| vec![Span::raw(text)];
        let shown = |width| {
            let labels = (label("left"), label("right"));
            edge('╭', '╮', width, Style::new(), labels, None).plain()
        };
        assert_eq!(shown(24), "╭─ left ─────── right ─╮");
        assert_eq!(shown(14), "╭──── right ─╮");
        assert_eq!(shown(6), "╭────╮");
        let shown = |width| {
            let label = vec![Span::raw("one"), Span::raw(" and two")];
            edge('╭', '╮', width, Style::new(), (label, vec![]), None).plain()
        };
        assert_eq!(shown(16), "╭─ one and two ╮");
        assert_eq!(shown(15), "╭─ one and t… ╮");
        assert_eq!(shown(9), "╭─ one… ╮");
    }

    #[test]
    fn a_turn_is_tallied_on_one_row() {
        let done = Tally {
            end: End::Done,
            took: Duration::from_millis(12_300),
            wrote: Duration::from_secs(10),
            calls: 1,
            input: 12_100,
            cached: 9_000,
            output: 420,
        };
        let row = &plain(&tally(&done, 100))[0];
        assert!(
            row.starts_with("─ ✓ 12s · 1 call · ↑ 12.1k (9.0k cached) ↓ 420 · 42 tok/s ─"),
            "{row}"
        );
        for width in 8..100 {
            assert!(line_width(&tally(&done, width)[0]) <= width, "{width}");
        }
    }
}
