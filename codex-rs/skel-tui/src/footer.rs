//! The two rows under the composer: where the session works and how full its context is, then
//! what it may do and what it used. As the window narrows, what matters least goes first.
//!
//! ```text
//!  ~/skel  ⎇ main [+1 !2 ?1]  ✓ 12s                      ━━━━────────╱─ 31% · 65.2k/208k
//!  deepseek · workspace-write · on-request               ↑ 24.1k  ↓ 1.2k  87% cached
//! ```

use std::path::Path;
use std::time::Duration;

use crate::Usage;
use crate::cells::duration;
use crate::cells::tokens;
use crate::git::Git;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::tool::home;
use crate::wrap::cut;
use crate::wrap::line_width;

/// The cells of the context's meter.
const METER: usize = 14;

/// A part of a row: how it reads whole, how it reads short, and how much it matters.
struct Part {
    forms: Vec<Vec<Span>>,
    weight: u8,
}

impl Part {
    fn new(weight: u8, forms: Vec<Vec<Span>>) -> Self {
        Self { forms, weight }
    }
}

/// `left` and `right` on one row, one column free at each end. While they do not fit, the part
/// that matters least is said shorter, then not at all.
fn row(mut left: Vec<Part>, mut right: Vec<Part>, width: usize) -> Line {
    let room = width.saturating_sub(2);
    let wide = |parts: &[Part]| -> usize {
        let forms = parts.iter().filter_map(|part| part.forms.first());
        let each: Vec<usize> = forms.map(|form| line_width(&form.clone().into())).collect();
        each.iter().sum::<usize>() + 2 * each.len().saturating_sub(1)
    };
    loop {
        let gap = if left.is_empty() || right.is_empty() {
            0
        } else {
            2
        };
        if wide(&left) + gap + wide(&right) <= room {
            break;
        }
        let least = left.iter().chain(&right).map(|part| part.weight).min();
        let Some(least) = least else {
            break;
        };
        for side in [&mut left, &mut right] {
            for part in side.iter_mut().filter(|part| part.weight == least) {
                part.forms.remove(0);
                // Said shorter, it competes again with a little more to say for itself.
                part.weight += 10;
            }
            side.retain(|part| !part.forms.is_empty());
        }
    }
    let space = room.saturating_sub(wide(&left) + wide(&right));
    let mut spans = vec![Span::raw(" ")];
    let mut say = |parts: Vec<Part>| {
        for (at, mut part) in parts.into_iter().enumerate() {
            if at > 0 {
                spans.push(Span::raw("  "));
            }
            spans.append(&mut part.forms.remove(0));
        }
    };
    let ends = !right.is_empty();
    say(left);
    if ends {
        say(vec![Part::new(0, vec![vec![Span::raw(" ".repeat(space))]])]);
        say(right);
    }
    Line::from(spans)
}

/// Where the session works: the folder, git, what the last turn took and the context.
pub(crate) fn place(
    cwd: &Path,
    git: Option<&Git>,
    last: Option<(bool, Duration)>,
    context: u64,
    limit: Option<u64>,
    cue: Option<u8>,
    width: usize,
) -> Line {
    let folder = one_row(&home(cwd));
    let name = folder.rsplit('/').next().unwrap_or_default().to_string();
    let path = |text: String| vec![Span::styled(text, style::code())];
    let mut left = vec![Part::new(4, vec![path(folder), path(cut(&name, 24))])];
    if let Some(git) = git {
        left.push(branch(git));
    }
    if let Some((done, took)) = last {
        let (mark, look) = if done {
            ("✓ ", style::done())
        } else {
            ("✗ ", style::failed())
        };
        let took = Span::styled(duration(took), style::dim());
        left.push(Part::new(1, vec![vec![Span::styled(mark, look), took]]));
    }
    row(
        left,
        meter(context, limit, cue).into_iter().collect(),
        width,
    )
}

/// What the session may do and what it used.
pub(crate) fn terms(terms: &[&str], usage: &Usage, width: usize) -> Line {
    let quiet = |text: String| vec![Span::styled(text, style::dim())];
    let terms: Vec<String> = terms
        .iter()
        .filter(|term| !term.is_empty())
        .map(|term| one_row(term))
        .collect();
    let first = terms.first().cloned().unwrap_or_default();
    let left = vec![Part::new(3, vec![quiet(terms.join(" · ")), quiet(first)])];
    let mut right = vec![];
    if usage.input + usage.output > 0 {
        let count = |mark: &str, n: u64| {
            vec![
                Span::styled(format!("{mark} "), style::brand()),
                Span::raw(tokens(n)),
            ]
        };
        right.push(Part::new(2, vec![count("↑", usage.input)]));
        right.push(Part::new(2, vec![count("↓", usage.output)]));
        if usage.cached > 0 && usage.input > 0 {
            let share = (usage.cached.saturating_mul(100) / usage.input).min(100);
            right.push(Part::new(1, vec![quiet(format!("{share}% cached"))]));
        }
    }
    row(left, right, width)
}

fn branch(git: &Git) -> Part {
    let head = one_row(&git.head);
    let look = if git.detached {
        style::waiting()
    } else {
        Style::new()
    };
    let named = |head: String| vec![Span::styled("⎇ ", style::brand()), Span::styled(head, look)];
    let counts = [
        (git.conflicted, "=", style::failed()),
        (git.staged, "+", style::done()),
        (git.changed, "!", style::waiting()),
        (git.untracked, "?", style::dim()),
        (git.ahead, "↑", style::dim()),
        (git.behind, "↓", style::dim()),
    ];
    let mut state = vec![];
    for (count, mark, look) in counts.into_iter().filter(|(count, ..)| *count > 0) {
        let lead = if state.is_empty() { " [" } else { " " };
        state.push(Span::styled(lead, style::dim()));
        state.push(Span::styled(format!("{mark}{count}"), look));
    }
    if !state.is_empty() {
        state.push(Span::styled("]", style::dim()));
    }
    let whole = [named(head.clone()), state.clone()].concat();
    let short = [named(cut(&head, 16)), state].concat();
    Part::new(3, vec![whole, short, named(cut(&head, 16))])
}

/// How full the context is: a line filled to where it is, with the logo's axis where the model
/// is asked to checkpoint.
fn meter(context: u64, limit: Option<u64>, cue: Option<u8>) -> Option<Part> {
    let limit = limit.filter(|limit| *limit > 0)?;
    let share = context as f64 / limit as f64;
    let percent = (share * 100.0).round() as u64;
    let cue_share = cue.map_or(0.85, |cue| f64::from(cue) / 100.0);
    let look = if share >= 0.95 {
        style::failed()
    } else if share >= cue_share {
        style::waiting()
    } else {
        style::brand()
    };
    let filled = ((share * METER as f64).ceil() as usize).min(METER);
    let mark = cue.map(|_| ((cue_share * METER as f64) as usize).min(METER - 1));
    let mut spans: Vec<Span> = (0..METER)
        .map(|at| match (Some(at) == mark, at < filled) {
            (true, true) => Span::styled("╱", look),
            (true, false) => Span::raw("╱"),
            (false, true) => Span::styled("━", look),
            (false, false) => Span::styled("─", style::dim()),
        })
        .collect();
    let percent = Span::styled(format!("{percent}%"), look);
    spans.push(Span::raw(" "));
    spans.push(percent.clone());
    let of = format!(" · {}/{}", tokens(context), tokens(limit));
    let whole = [spans.clone(), vec![Span::styled(of, style::dim())]].concat();
    Some(Part::new(2, vec![whole, spans, vec![percent]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_matters_least_goes_first_and_no_row_is_too_wide() {
        let git = Git {
            head: "a-rather-long-branch-name".into(),
            staged: 1,
            changed: 2,
            ..Git::default()
        };
        let usage = Usage {
            input: 24_100,
            cached: 21_000,
            output: 1_200,
            context: 180_000,
        };
        let last = Some((true, Duration::from_secs(12)));
        let shown = |width| {
            let place = place(
                Path::new("/srv/project"),
                Some(&git),
                last,
                usage.context,
                Some(200_000),
                Some(85),
                width,
            );
            let terms = terms(&["studio", "read-only", "never"], &usage, width);
            for row in [&place, &terms] {
                assert!(line_width(row) <= width.max(1), "{width}: {}", row.plain());
            }
            (place.plain(), terms.plain())
        };
        let (place, terms) = shown(100);
        assert_eq!(
            place,
            " /srv/project  ⎇ a-rather-long-branch-name [+1 !2]  ✓ 12s        ━━━━━━━━━━━╱━─ 90% · 180.0k/200.0k"
        );
        assert!(
            terms.starts_with(" studio · read-only · never  "),
            "{terms}"
        );
        assert!(terms.ends_with("↑ 24.1k  ↓ 1.2k  87% cached"), "{terms}");
        let (place, _) = shown(40);
        assert!(
            place.contains("project") && !place.contains("/srv"),
            "{place}"
        );
        for width in 1..100 {
            shown(width);
        }
    }
}
