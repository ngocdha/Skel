//! What a session opens with: the logo, and beside it what is fixed for as long as it runs. The
//! model, the folder and the keys are where they are used, around the composer.

use std::time::Duration;

use crate::Session;
use crate::cells::filled;
use crate::cells::shortened;
use crate::logo;
use crate::printable::one_row;
use crate::style;
use crate::terms;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;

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
    let network = match (session.network, session.sandbox.as_str()) {
        (_, "danger-full-access" | "") => String::new(),
        (true, _) => "on".into(),
        (false, _) => "off".into(),
    };
    let (may, writes) = terms::writes(&session.sandbox, &session.approvals);
    let (when, asks) = terms::asks(&session.approvals, &session.sandbox);
    let mut words = vec![Line::from(name), Line::from(LINE), Line::default()];
    let facts = [
        ("profile", one_row(&session.profile)),
        ("sends to", one_row(&session.route)),
        ("may edit", writes),
        ("asks", asks),
        ("network", network),
    ];
    if width >= NAMED {
        let facts = facts.into_iter().filter(|(_, value)| !value.is_empty());
        words.extend(facts.map(|(name, value)| {
            let loud = name == "may edit" && session.sandbox == "danger-full-access";
            let look = if loud { style::waiting() } else { Style::new() };
            Line::from(vec![
                Span::styled(format!("{name:<10}"), style::dim()),
                Span::styled(value, look),
            ])
        }));
    } else {
        let [(_, profile), (_, route), .., (_, network)] = facts;
        let network = match network.is_empty() {
            true => network,
            false => format!("network {network}"),
        };
        let full = session.sandbox == "danger-full-access";
        let look = if full { style::waiting() } else { Style::new() };
        let plain = Style::new();
        let facts = [
            (profile, plain),
            (route, plain),
            (may, look),
            (when, plain),
            (network, plain),
        ];
        let facts = facts.into_iter().filter(|(fact, _)| !fact.is_empty());
        words.extend(facts.map(|(fact, look)| Line::styled(fact, look)));
    }
    let rows = logo::rows(after).into_iter().enumerate().map(|(at, row)| {
        let mut row = row;
        row.spans.insert(0, Span::raw("  "));
        let mut row = filled(row, BESIDE);
        let said = words.get(at).cloned().unwrap_or_default();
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
    fn it_says_what_the_session_may_do() {
        let session = Session {
            sandbox: "workspace-write".into(),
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
        for row in [
            "may edit  this folder, without asking",
            "asks      before it does more than that",
            "network   on",
        ] {
            assert!(wide.contains(row), "{wide}");
        }
        let asks = Session {
            approvals: "untrusted".into(),
            ..session
        };
        assert!(!said(&asks, 100).contains("without asking"));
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
