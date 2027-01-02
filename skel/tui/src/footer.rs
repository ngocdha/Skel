//! The row under the composer: where the session works, what runs in the background and how full
//! the context is. As the window narrows, what matters least goes first. What the session may do
//! is on the row over this one (`terms.rs`), and what a turn took and did under that turn.
//!
//! ```text
//!   ~/skel on main · 2 changed, 1 new ↑2  ○ 2 running · /ps   context ━━━━────────┼─ 31%
//! ```

use std::path::Path;

use skel_events::window::GitState;

use crate::cells::Forms;
use crate::cells::keyed;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::tool::home;
use crate::wrap::cut;
use crate::wrap::cut_start;
use crate::wrap::line_width;

/// Where on the meter the model is asked to checkpoint: a tick, and not the axis, which is the
/// person's sign.
const CUE: &str = "┼";

/// The share of the context from which the meter is drawn beside the number.
const SHOWN: f64 = 0.5;

/// The cells of the context's meter.
const METER: usize = 14;

/// A part of a row: the ways to say it, the longest first, each with how much it matters that it is
/// not said shorter, or at the last not at all.
struct Part {
    forms: Vec<(u8, Vec<Span>)>,
    /// It goes on from the part before it.
    close: bool,
}

impl Part {
    fn new(forms: Vec<(u8, Vec<Span>)>) -> Self {
        let close = false;
        Self { forms, close }
    }

    fn gap(&self) -> usize {
        if self.close { 1 } else { 2 }
    }
}

/// `left` and `right` on one row, two columns free before them as beside every sign. While they do
/// not fit, what matters least is said shorter.
fn row(mut left: Vec<Part>, mut right: Vec<Part>, width: usize) -> Line {
    let room = width.saturating_sub(2);
    let wide = |parts: &[Part]| -> usize {
        let each = parts.iter().enumerate().map(|(at, part)| {
            let own = part.forms.first().map(|(_, form)| form.clone());
            line_width(&own.unwrap_or_default().into()) + if at > 0 { part.gap() } else { 0 }
        });
        each.sum()
    };
    loop {
        // Wider than the gap between two parts of one side, so that the sides read as two.
        let gap = if left.is_empty() || right.is_empty() {
            0
        } else {
            4
        };
        if wide(&left) + gap + wide(&right) <= room {
            break;
        }
        let parts = left.iter_mut().chain(&mut right);
        let least = parts.min_by_key(|part| part.forms.first().map(|(weight, _)| *weight));
        let Some(least) = least else {
            break;
        };
        least.forms.remove(0);
        for side in [&mut left, &mut right] {
            side.retain(|part| !part.forms.is_empty());
        }
    }
    let space = room.saturating_sub(wide(&left) + wide(&right));
    let mut spans = vec![Span::raw(" ".repeat(width.min(2)))];
    let mut say = |parts: Vec<Part>| {
        for (at, mut part) in parts.into_iter().enumerate() {
            if at > 0 {
                spans.push(Span::raw(" ".repeat(part.gap())));
            }
            spans.append(&mut part.forms.remove(0).1);
        }
    };
    let ends = !right.is_empty();
    say(left);
    if ends {
        say(vec![Part::new(vec![(
            0,
            vec![Span::raw(" ".repeat(space))],
        )])]);
        say(right);
    }
    Line::from(spans)
}

/// Where the session works, on `host` when that is another machine.
pub(crate) struct Place<'a> {
    pub(crate) host: Option<&'a str>,
    pub(crate) cwd: &'a Path,
    pub(crate) git: Option<&'a GitState>,
    /// The commands in the background.
    pub(crate) behind: usize,
    pub(crate) context: u64,
    pub(crate) limit: Option<u64>,
    pub(crate) cue: Option<u8>,
    /// The model that answers, the longest way to say it first.
    pub(crate) model: Forms,
}

pub(crate) fn place(place: &Place, width: usize) -> Line {
    let folder = one_row(&home(place.cwd));
    let name = folder.rsplit('/').next().unwrap_or_default().to_string();
    let path = |text: String| {
        let mut spans = vec![Span::styled(text, style::code())];
        if let Some(host) = place.host {
            // Which machine it is matters more than anything done on it.
            let host = Span::styled(cut(&one_row(host), 24), style::code().patch(style::bold()));
            spans.splice(0..0, [host, Span::styled(":", style::dim())]);
        }
        spans
    };
    // The end of a long path says which project it is.
    let end = cut_start(&folder, 32);
    let mut left = vec![Part::new(vec![
        (4, path(folder)),
        (5, path(end)),
        (30, path(cut(&name, 24))),
    ])];
    if let Some(git) = place.git {
        left.push(branch(git));
    }
    if place.behind > 0 {
        let mark = Span::styled(style::GOING, style::brand());
        let count = Span::raw(format!("{} running", place.behind));
        let short = vec![mark, count];
        left.push(Part::new(vec![
            (3, [short.clone(), keyed(" · /ps")].concat()),
            (15, short),
        ]));
    }
    // Which model answers matters more than the counts of a branch, and less than the folder.
    let weights = [6, 12];
    let model = place.model.iter().cloned().zip(weights);
    let model: Vec<_> = model.map(|(form, weight)| (weight, form)).collect();
    let mut right = vec![];
    if !model.is_empty() {
        right.push(Part::new(model));
    }
    right.extend(meter(place.context, place.limit, place.cue));
    row(left, right, width)
}

/// The branch, then what is not committed in words, then the commits it is ahead and behind.
fn branch(git: &GitState) -> Part {
    let head = one_row(&git.head);
    let look = match git.detached {
        true => style::waiting(),
        false => Style::new(),
    };
    let quiet = |text: String| Span::styled(text, style::dim());
    let named = |head: String| vec![quiet("on ".into()), Span::styled(head, look)];
    let mut counts = vec![];
    for (count, what, look) in [
        (git.conflicted, "in conflict", style::failed()),
        (git.staged, "staged", style::dim()),
        (git.changed, "changed", style::dim()),
        (git.untracked, "new", style::dim()),
    ] {
        if count > 0 {
            let lead = if counts.is_empty() { " · " } else { ", " };
            counts.push(quiet(lead.into()));
            counts.push(Span::styled(format!("{count} {what}"), look));
        }
    }
    let all = git.conflicted + git.staged + git.changed + git.untracked;
    let total = match all {
        0 => vec![],
        all => vec![quiet(format!(" · {all} changed"))],
    };
    let mut apart = String::new();
    for (count, mark) in [(git.ahead, "↑"), (git.behind, "↓")] {
        if count > 0 {
            apart.push_str(&format!(" {mark}{count}"));
        }
    }
    let apart = match apart.is_empty() {
        true => vec![],
        false => vec![quiet(apart)],
    };
    // In words while there is room: the arrows alone say little to someone who never saw them.
    let mut words = vec![];
    for (count, what) in [(git.ahead, "ahead"), (git.behind, "behind")] {
        if count > 0 {
            words.push(format!("{count} {what}"));
        }
    }
    let worded = match words.is_empty() {
        true => vec![],
        false => vec![quiet(format!(" · {}", words.join(", ")))],
    };
    let short = cut(&head, 16);
    let forms = vec![
        (0, [named(head.clone()), counts.clone(), worded].concat()),
        (1, [named(head.clone()), counts, apart.clone()].concat()),
        (2, [named(head), total.clone(), apart].concat()),
        (6, [named(short.clone()), total].concat()),
        (8, named(short)),
    ];
    Part {
        close: true,
        ..Part::new(forms)
    }
}

/// How full the context is: a line filled to where it is, with a tick where the model is asked
/// to checkpoint.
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
        style::dim()
    };
    let filled = ((share * METER as f64).ceil() as usize).min(METER);
    let mark = cue.map(|_| ((cue_share * METER as f64) as usize).min(METER - 1));
    let mut spans: Vec<Span> = (0..METER)
        .map(|at| match (Some(at) == mark, at < filled) {
            (true, true) => Span::styled(CUE, look),
            (true, false) => Span::styled(CUE, style::brand()),
            (false, true) => Span::styled(
                "━",
                if share >= cue_share {
                    look
                } else {
                    Style::new()
                },
            ),
            (false, false) => Span::styled("─", style::dim()),
        })
        .collect();
    let percent = match share >= cue_share {
        true => Span::styled(format!("{percent}%"), look),
        false => Span::raw(format!("{percent}%")),
    };
    let name = Span::styled("context ", style::dim());
    spans.insert(0, name.clone());
    spans.push(Span::raw(" "));
    spans.push(percent.clone());
    let mut forms = vec![(7, vec![name, percent.clone()]), (20, vec![percent])];
    // The number says it while there is room to spare. The line is for when it runs out.
    if share >= SHOWN {
        // Near the limit it matters more than how hard the model thinks or what the branch has.
        let weight = if share >= cue_share { 9 } else { 5 };
        forms.insert(0, (weight, spans));
    }
    Some(Part::new(forms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_matters_least_goes_first_and_no_row_is_too_wide() {
        let git = GitState {
            head: "a-rather-long-branch-name".into(),
            staged: 1,
            changed: 2,
            ..GitState::default()
        };
        let shown = |width, host| {
            let place = Place {
                host,
                cwd: Path::new("/srv/project"),
                git: Some(&git),
                behind: 2,
                context: 180_000,
                limit: Some(200_000),
                cue: Some(85),
                model: vec![],
            };
            let row = super::place(&place, width);
            assert!(line_width(&row) <= width.max(1), "{width}: {}", row.plain());
            row.plain()
        };
        assert_eq!(
            shown(114, None),
            "  /srv/project on a-rather-long-branch-name · 1 staged, 2 changed  ○ 2 running · /ps    context ━━━━━━━━━━━┼━─ 90%"
        );
        let narrow = shown(40, None);
        assert!(
            narrow.contains("project") && !narrow.contains("/srv"),
            "{narrow}"
        );
        assert!(narrow.contains("2 running"), "{narrow}");
        assert!(shown(60, Some("box")).starts_with("  box:"));
        for width in 1..100 {
            shown(width, Some("box"));
        }
    }
}
