//! Motion in the live area: a light passing over a word or along a border while the model works.
//! Only the live area moves; what is printed into the scrollback is printed as it stays.

use std::time::Duration;

use crate::style;
use crate::text::Span;
use crate::text::Style;

/// How long the light takes to cross a word.
const SWEEP: Duration = Duration::from_millis(1600);
/// How long it takes along a border, whatever its width.
const LAP: Duration = Duration::from_millis(2600);
/// How far from the light a character is still lit.
const HALO: usize = 2;
/// The columns of the light on a border.
const COMET: usize = 14;

/// Spans that say `cells`, joined where their looks are the same.
fn joined(cells: impl Iterator<Item = (char, Style)>) -> Vec<Span> {
    let mut spans: Vec<Span> = vec![];
    for (c, look) in cells {
        match spans.last_mut() {
            Some(last) if last.style == look => last.content.push(c),
            _ => spans.push(Span::styled(c, look)),
        }
    }
    spans
}

/// Where a light is that crosses `across` cells once in every `period`.
fn light(across: usize, period: Duration, since: Duration) -> usize {
    let into = since.as_millis() % period.as_millis();
    (into * across as u128 / period.as_millis()) as usize
}

/// `text`, the characters under the light bold, those beside it plain and the rest dim.
pub(crate) fn shimmer(text: &str, since: Duration, moves: bool) -> Vec<Span> {
    if !moves {
        return vec![Span::styled(text, style::bold())];
    }
    let light = light(text.chars().count() + 2 * HALO, SWEEP, since);
    joined(text.chars().enumerate().map(|(at, c)| {
        let look = match (at + HALO).abs_diff(light) {
            0 => style::bold(),
            near if near <= HALO => Style::new(),
            _ => style::dim(),
        };
        (c, look)
    }))
}

/// `count` cells of a border with a light running along it, its tail behind it.
pub(crate) fn border(count: usize, since: Duration, moves: bool) -> Vec<Span> {
    if !moves || count == 0 {
        return vec![Span::styled("─".repeat(count), style::dim())];
    }
    let light = light(count + COMET, LAP, since);
    joined((0..count).map(|at| {
        let look = match light.checked_sub(at) {
            Some(behind) if behind < COMET / 2 => style::brand(),
            Some(behind) if behind < COMET => style::brand().patch(style::dim()),
            _ => style::dim(),
        };
        ('─', look)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Line;

    #[test]
    fn a_light_changes_looks_and_no_character() {
        for millis in (0..6_000).step_by(170) {
            let since = Duration::from_millis(millis);
            assert_eq!(
                Line::from(shimmer("Working", since, true)).plain(),
                "Working"
            );
            assert_eq!(Line::from(border(9, since, true)).plain(), "─".repeat(9));
        }
        assert_eq!(border(9, Duration::ZERO, false).len(), 1);
    }
}
