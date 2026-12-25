//! What a session opens with: the logo, and beside it what is fixed for as long as it runs. The
//! model, the folder and the keys are where they are used, around the composer.

use std::time::Duration;

use crate::Session;
use crate::cells::filled;
use crate::cells::shortened;
use crate::logo;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;

/// Where the words beside the logo begin, and the least they take.
const BESIDE: usize = logo::COLUMNS + 4;
const WORDS: usize = 16;
/// The window from which each fact stands beside its name.
const NAMED: usize = 64;

const LINE: &str = "Down to the bone.";

/// The header at `width`, its logo `after` it began to draw itself. `tall` says whether the
/// window has room for the logo.
pub(crate) fn rows(session: &Session, width: usize, after: Duration, tall: bool) -> Vec<Line> {
    let version = one_row(&session.version);
    let name = vec![
        Span::styled("skel", style::bold()),
        Span::styled(format!(" {version}"), style::dim()),
    ];
    if width < BESIDE + WORDS || !tall {
        // The axis would make it the person's words. What it may edit is on the composer's rule.
        let mut row = vec![Span::raw("  ")];
        row.extend(name);
        return vec![Line::from(shortened(row, width))];
    }
    // What the session may do is on the composer's lower rule, where it stays in view: said here
    // too, it would be said twice on the first screen.
    let mut words = vec![Line::from(name), Line::from(LINE), Line::default()];
    let facts = [
        ("profile", one_row(&session.profile)),
        ("sends to", one_row(&session.route)),
    ];
    if width >= NAMED {
        let facts = facts.into_iter().filter(|(_, value)| !value.is_empty());
        words.extend(facts.map(|(name, value)| {
            Line::from(vec![
                Span::styled(format!("{name:<10}"), style::dim()),
                Span::raw(value),
            ])
        }));
    } else {
        let facts = facts.into_iter().filter(|(_, fact)| !fact.is_empty());
        words.extend(facts.map(|(_, fact)| Line::from(fact)));
    }
    // The words stand at the logo's middle: from its top they left its lower half bare.
    let above = logo::ROWS.saturating_sub(words.len()) / 2;
    let rows = logo::rows(after).into_iter().enumerate().map(|(at, row)| {
        let mut row = row;
        row.spans.insert(0, Span::raw("  "));
        let mut row = filled(row, BESIDE);
        let said = at.checked_sub(above).and_then(|at| words.get(at));
        let said = said.cloned().unwrap_or_default();
        row.spans.extend(shortened(said.spans, width - BESIDE));
        row
    });
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::line_width;

    #[test]
    fn it_says_where_the_session_sends_and_leaves_what_it_may_do_to_the_rule() {
        let session = Session {
            profile: "studio".into(),
            route: "127.0.0.1:8001".into(),
            sandbox: "danger-full-access".into(),
            approvals: "on-request".into(),
            network: true,
            ..Session::default()
        };
        let said = |session: &Session, width| {
            let rows = rows(session, width, logo::DRAWN_IN, true);
            let rows: Vec<String> = rows.iter().map(Line::plain).collect();
            rows.join("\n")
        };
        let wide = said(&session, 100);
        for row in ["profile   studio", "sends to  127.0.0.1:8001"] {
            assert!(wide.contains(row), "{wide}");
        }
        // The composer's lower rule has these, and one place is enough.
        for word in ["may edit", "asks", "network", "anything you can"] {
            assert!(!wide.contains(word), "{wide}");
        }
        assert!(said(&session, 50).contains("127.0.0.1:8001"));
    }

    #[test]
    fn it_fits_every_width() {
        let session = Session {
            version: "0.1.0".into(),
            model: "a-model-with-a-very-long-name-that-goes-on-and-on".into(),
            effort: Some("high".into()),
            route: "127.0.0.1:8001 · this device, and more".into(),
            cwd: "/srv/some/where/deep/in/the/tree/of/folders".into(),
            ..Session::default()
        };
        for width in 8..120 {
            for tall in [false, true] {
                let rows = rows(&session, width, logo::DRAWN_IN, tall);
                assert_eq!(rows.len() > 1, tall && width >= BESIDE + WORDS);
                for row in rows {
                    assert!(line_width(&row) <= width, "{width}");
                }
            }
        }
    }
}
