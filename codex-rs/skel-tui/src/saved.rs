//! The saved sessions, as `skel sessions` prints them.
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use crate::printable::one_row;
use crate::quoted;
use crate::style;
use crate::style::Paint;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::cut;
use crate::wrap::width as columns;
use crate::wrap::wrap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runs {
    /// Another terminal or an unattended run has it, and has to be left first.
    Open,
    /// Another terminal shows it, which can be told to let it go.
    Shown,
    /// It goes on without a terminal.
    Away,
    /// Its process is there and says nothing.
    Silent,
}

#[derive(Clone, Debug, Default)]
pub struct Saved {
    pub id: String,
    /// What was asked first.
    pub asked: String,
    pub profile: Option<String>,
    /// Where it is not the one the list was asked for in.
    pub folder: Option<PathBuf>,
    pub ago: Duration,
    pub runs: Option<Runs>,
    /// The name of the machine it is on, for one that reads this on another.
    pub via: Option<String>,
}

/// The list, under what it is a list of; then what its commands need more, and the hints that only
/// a person at a terminal gets.
pub fn sessions(title: &str, saved: &[Saved], needs: &[String], hints: &[String]) -> String {
    let there = std::io::stdout().is_terminal();
    let size = crossterm::terminal::size().ok().filter(|_| there);
    let width = size.map_or(100, |(width, _)| usize::from(width).max(1));
    let mut lines = vec![Line::styled(title, style::bold()), Line::default()];
    lines.extend(rows(saved, width));
    let hints = if there { hints } else { &[] };
    let said = [needs, hints].concat();
    if !said.is_empty() {
        let hints = Line::styled(said.join(" · "), style::dim());
        lines.extend(wrap(&hints, width, &Line::default(), &Line::default()));
    }
    let paint = there.then(|| Paint::detect(None, None));
    let mut out = String::new();
    for line in lines {
        match paint {
            Some(paint) => paint.put(&mut out, &line, false),
            None => out.push_str(&line.plain()),
        }
        out.push('\n');
    }
    out
}

/// Each session in two rows and a blank one: what was asked first, and the command that comes back
/// to it, whole, to be copied.
fn rows(saved: &[Saved], width: usize) -> Vec<Line> {
    // The sign, then the age.
    const LEAD: usize = 11;
    let mut out = vec![];
    for one in saved {
        let (sign, state) = match one.runs {
            Some(Runs::Open) => (style::GOING, " · open elsewhere: leave it there first"),
            Some(Runs::Shown) => (style::GOING, " · open in another terminal"),
            Some(Runs::Silent) => (style::GOING, " · runs, but does not answer"),
            Some(Runs::Away) => (style::GOING, " · running without a terminal"),
            None => ("  ", ""),
        };
        let asked = one_row(one.asked.trim());
        let (asked, look) = match asked.is_empty() {
            true => ("nothing said yet".to_string(), style::dim()),
            false => (asked, style::bold()),
        };
        let room = width.saturating_sub(LEAD + columns(state)).max(8);
        out.push(Line::from(vec![
            Span::styled(sign, style::brand().patch(style::bold())),
            Span::styled(format!("{:<9}", ago(one.ago)), style::dim()),
            Span::styled(cut(&asked, room), look),
            Span::styled(state, style::dim()),
        ]));
        let indent = if width < LEAD + 48 { 2 } else { LEAD };
        out.push(Line::from(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(
                one.command(),
                match one.runs {
                    // They would be refused now.
                    Some(Runs::Open | Runs::Silent) => style::dim(),
                    _ => style::code(),
                },
            ),
        ]));
        out.push(Line::default());
    }
    out
}

impl Saved {
    /// What comes back to it from where the list was asked for.
    fn command(&self) -> String {
        let profile = crate::named(self.profile.as_deref().unwrap_or("NAME"));
        let folder = self.folder.as_ref().and_then(|folder| folder.to_str());
        let folder = folder.map(|folder| format!(" --cd {}", quoted(folder)));
        let folder = folder.unwrap_or_default();
        let id = &self.id;
        let over = match self.runs {
            Some(Runs::Shown) => " --take-over",
            _ => "",
        };
        if let Some(host) = &self.via {
            // From another machine the session brings its folder itself.
            let host = quoted(host);
            return one_row(&format!("skel --ssh {host} {profile} resume{over} {id}"));
        }
        one_row(&format!("skel resume{over} {profile}{folder} {id}"))
    }
}

fn ago(past: Duration) -> String {
    match past.as_secs() / 60 {
        0 => "now".into(),
        minutes @ 1..60 => format!("{minutes}m ago"),
        minutes @ 60..1_440 => format!("{}h ago", minutes / 60),
        minutes @ 1_440..20_160 => format!("{}d ago", minutes / 1_440),
        minutes => format!("{}w ago", minutes / 10_080),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_age_is_said_in_its_largest_unit() {
        let said = |secs| ago(Duration::from_secs(secs));
        assert_eq!(said(59), "now");
        assert_eq!(said(60), "1m ago");
        assert_eq!(said(59 * 60), "59m ago");
        assert_eq!(said(23 * 3_600), "23h ago");
        assert_eq!(said(13 * 86_400), "13d ago");
        assert_eq!(said(14 * 86_400), "2w ago");
    }

    #[test]
    fn a_session_is_known_by_what_was_asked_and_its_whole_id() {
        let id = "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04";
        let saved = [
            Saved {
                id: id.into(),
                asked: "Fix the\nparser \u{1b}[2J and more ".repeat(9),
                profile: Some("deepseek".into()),
                runs: Some(Runs::Away),
                ..Saved::default()
            },
            Saved {
                id: id.into(),
                ..Saved::default()
            },
        ];
        for width in 48..120 {
            let rows = rows(&saved, width);
            let rows: Vec<String> = rows.iter().map(Line::plain).collect();
            let all = rows.join("\n");
            assert_eq!(all.matches(id).count(), 2, "{width}: {all}");
            assert!(all.starts_with("○ now      Fix"), "{all}");
            assert!(all.contains("nothing said yet") && !all.contains('\u{1b}'));
            // The commands are whole, however narrow the window.
            let asked = rows.iter().step_by(3);
            assert!(
                asked.clone().all(|row| columns(row) <= width),
                "{width}: {all}"
            );
        }
        assert!(
            rows(&saved, 100)[1]
                .plain()
                .ends_with(&format!("skel resume --profile deepseek {id}"))
        );
        let away = Saved {
            folder: Some("/a b".into()),
            ..saved[0].clone()
        };
        assert!(away.command().contains("--cd '/a b' "));
        let odd = Saved {
            folder: Some("/a\u{1b}[2J".into()),
            ..saved[0].clone()
        };
        assert!(!odd.command().contains('\u{1b}'));
        let shown = Saved {
            runs: Some(Runs::Shown),
            ..saved[0].clone()
        };
        assert!(
            shown
                .command()
                .starts_with("skel resume --take-over --profile deepseek ")
        );
        let there = Saved {
            via: Some("my box".into()),
            ..away
        };
        assert_eq!(
            there.command(),
            format!("skel --ssh 'my box' --profile deepseek resume {id}")
        );
    }
}
