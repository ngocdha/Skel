//! The frame a session opens with: the logo, the model and where it works on the left, what the
//! session may do and the keys on the right.

use std::time::Duration;

use crate::Session;
use crate::cells::filled;
use crate::cells::framed;
use crate::logo;
use crate::printable::one_row;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::tool::home;
use crate::wrap::cut;
use crate::wrap::fit;
use crate::wrap::line_width;

/// The width of the right column, and of the window from which it is drawn.
const FACTS: usize = 34;
const TWO_COLUMNS: usize = 76;
const FRAMED: usize = 34;

const LINE: &str = "Down to the bone.";
const KEYS: [(&str, &str); 5] = [
    ("?", "the keys"),
    ("/", "commands"),
    ("@", "name a file"),
    ("ctrl+o", "open what is folded"),
    ("esc", "stop the turn"),
];

/// The header at `width`, its logo `after` it began to draw itself. `tall` says whether the
/// window has room for the frame.
pub(crate) fn rows(session: &Session, width: usize, after: Duration, tall: bool) -> Vec<Line> {
    let version = one_row(&session.version);
    let model = one_row(&match &session.effort {
        Some(effort) => format!("{} · {effort}", session.model),
        None => session.model.clone(),
    });
    let folder = one_row(&home(&session.cwd));
    if width < FRAMED || !tall {
        let mut row = vec![
            Span::styled(style::AXIS, style::brand().patch(style::bold())),
            Span::styled("skel ", style::bold()),
        ];
        let room = width.saturating_sub(7);
        let facts = cut(&format!("{version} · {model} · {folder}"), room);
        row.push(Span::styled(facts, style::dim()));
        return fit(Line::from(row), width).into_iter().take(1).collect();
    }
    let two = width >= TWO_COLUMNS;
    let inner = width - 4;
    let left = if two { inner - FACTS - 3 } else { inner };

    let mut main = vec![Line::default()];
    main.extend(logo::rows(after));
    main.push(Line::default());
    main.push(Line::styled(LINE, style::bold()));
    main.push(Line::styled(cut(&model, left), style::code()));
    main.push(Line::styled(cut(&folder, left), style::dim()));
    main.push(Line::default());

    let mut side = vec![Line::default(), Line::styled("Session", heading())];
    let facts = [
        ("profile", &session.profile),
        ("route", &session.route),
        ("writes", &session.sandbox),
        ("asks", &session.approvals),
    ];
    for (name, value) in facts {
        side.push(pair(name, &one_row(value), 9));
    }
    side.push(Line::styled("─".repeat(FACTS), style::dim()));
    side.push(Line::styled("Keys", heading()));
    side.extend(KEYS.map(|(key, does)| pair(key, does, 9)));

    let rows = main.into_iter().enumerate().map(|(at, row)| {
        let mut row = filled(centered(row, left), left);
        if two {
            row.spans.push(Span::styled(" │ ", style::dim()));
            row.spans
                .extend(side.get(at).cloned().unwrap_or_default().spans);
        }
        row
    });
    let label = vec![
        Span::styled("skel", heading()),
        Span::styled(format!(" {version}"), style::dim()),
    ];
    framed(
        rows.collect(),
        width,
        style::brand(),
        (label, vec![]),
        (vec![], vec![]),
    )
}

fn heading() -> crate::text::Style {
    style::brand().patch(style::bold())
}

fn pair(name: &str, value: &str, column: usize) -> Line {
    Line::from(vec![
        Span::styled(format!("{name:<column$}"), style::dim()),
        Span::raw(cut(value, FACTS - column)),
    ])
}

fn centered(mut line: Line, width: usize) -> Line {
    let pad = width.saturating_sub(line_width(&line)) / 2;
    line.spans.insert(0, Span::raw(" ".repeat(pad)));
    line
}

#[cfg(test)]
mod tests {
    use super::*;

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
                let framed = rows.len() > 1;
                assert_eq!(framed, tall && width >= FRAMED);
                for row in rows {
                    let wide = line_width(&row);
                    assert!(wide <= width && (!framed || wide == width), "{width}");
                }
            }
        }
    }
}
