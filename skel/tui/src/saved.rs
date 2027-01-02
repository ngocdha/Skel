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
use crate::wrap::cut_start;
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
    /// Where it says what was looked for.
    pub found: Option<Mention>,
}

/// A place in a session that says what was looked for.
#[derive(Clone, Debug, Default)]
pub struct Mention {
    /// What was looked for.
    pub words: String,
    /// What the session says there, with some of what is around it.
    pub around: String,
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
/// to it, whole, to be copied. One that was looked for by its words has a row between them for where
/// it says them.
fn rows(saved: &[Saved], width: usize) -> Vec<Line> {
    // The sign, then the age.
    const LEAD: usize = 11;
    let mut out = vec![];
    for one in saved {
        let (sign, state) = match one.runs {
            Some(Runs::Open) => (style::GOING, " · open elsewhere: close it there first"),
            Some(Runs::Shown) => (style::GOING, " · open in another terminal"),
            Some(Runs::Silent) => (style::GOING, " · running, but not responding"),
            Some(Runs::Away) => (style::GOING, " · running in the background"),
            None => ("  ", ""),
        };
        let asked = one_row(one.asked.trim());
        let (asked, look) = match asked.is_empty() {
            true => ("no messages yet".to_string(), style::dim()),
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
        if let Some(found) = &one.found {
            out.push(found.row(indent, width));
        }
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

impl Mention {
    /// One row of it, as far as it fits. A model may have written it, so it is cleaned as what
    /// was asked is. The words stay in sight and stand out from the rest.
    fn row(&self, indent: usize, width: usize) -> Line {
        let room = width.saturating_sub(indent).max(8);
        let mut text = one_row(self.around.trim());
        let mut found = position(&text, &self.words);
        if let Some((start, end)) = found
            && columns(&text) > room
            && columns(&text[..end]) >= room
        {
            // The cut would take the words: what is before them goes, but for a third of the room.
            let before = room.saturating_sub(columns(&text[start..end]) + 1) / 3;
            let head = cut_start(&text[..start], before.max(1));
            found = Some((head.len(), head.len() + end - start));
            text = head + &text[start..];
        }
        let shown = cut(&text, room);
        // Without the sign that says it was cut.
        let whole = match columns(&text) <= room {
            true => shown.len(),
            false => shown.len() - '…'.len_utf8(),
        };
        let (start, end) = found.map_or((whole, whole), |(start, end)| {
            (start.min(whole), end.min(whole))
        });
        Line::from(vec![
            Span::raw(" ".repeat(indent)),
            Span::styled(shown[..start].to_string(), style::dim()),
            Span::raw(shown[start..end].to_string()),
            Span::styled(shown[end..].to_string(), style::dim()),
        ])
    }
}

/// Where `text` has `words`, whatever the case of either. What is between two words is one space
/// in `text`.
pub(crate) fn position(text: &str, words: &str) -> Option<(usize, usize)> {
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let words: Vec<char> = words.chars().flat_map(char::to_lowercase).collect();
    if words.is_empty() {
        return None;
    }
    text.char_indices().find_map(|(start, _)| {
        let mut left = words.as_slice();
        for (at, c) in text[start..].char_indices() {
            for low in c.to_lowercase() {
                left = left.strip_prefix(&[low])?;
            }
            if left.is_empty() {
                return Some((start, start + at + c.len_utf8()));
            }
        }
        None
    })
}

pub(crate) fn ago(past: Duration) -> String {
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
            assert!(all.contains("no messages yet") && !all.contains('\u{1b}'));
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

    /// The row of a session that was looked for by `words`, as it is drawn, and what stands out
    /// in it.
    fn found_row(words: &str, around: &str, width: usize) -> (String, String) {
        let saved = [Saved {
            asked: "asked".into(),
            found: Some(Mention {
                words: words.into(),
                around: around.into(),
            }),
            ..Saved::default()
        }];
        let rows = rows(&saved, width);
        assert_eq!(
            rows.len(),
            4,
            "the row is between what was asked and the command"
        );
        let marked = rows[1].spans[1..].iter();
        let marked = marked.filter(|span| span.style == crate::text::Style::new());
        let marked: String = marked.map(|span| span.content.as_str()).collect();
        (rows[1].plain(), marked)
    }

    #[test]
    fn the_words_that_were_looked_for_stay_in_sight_and_stand_out() {
        let around = "... first there is a long run of what else was said, and then the Ledger \
                      balances at 42 after the quarterly close, with more of it after ...";
        for width in 16..200 {
            let (row, marked) = found_row("THE  ledger", around, width);
            assert!(columns(&row) <= width, "{width}: {row}");
            assert_eq!(marked, "the Ledger", "{width}: {row}");
            assert!(row.contains("the Ledger"), "{width}: {row}");
        }
        let (row, _) = found_row("the ledger", around, 100);
        assert_eq!(row, format!("{}{}…", " ".repeat(11), &around[..88]));
        let (row, _) = found_row("the ledger", around, 50);
        assert_eq!(row, "  …, and then the Ledger balances at 42 after the…");
        // Other letters, and wider ones.
        let (row, marked) = found_row("ÉCOLE 帳簿", &format!("{around} une école 帳簿 x"), 40);
        assert_eq!(marked, "école 帳簿", "{row}");
        assert!(columns(&row) <= 40, "{row}");
        // Where they are not, the row is as it begins.
        let (row, marked) = found_row("zebra", around, 40);
        assert_eq!(
            (row.as_str(), marked.as_str()),
            ("  ... first there is a long run of what…", "")
        );
        // Nothing to draw for words that are too long for the row, but no more than the row.
        let (row, _) = found_row(&around[4..], around, 30);
        assert_eq!(columns(&row), 30, "{row}");
    }

    #[test]
    fn what_a_session_says_is_cleaned_before_it_is_drawn() {
        let around = "\u{1b}]52;c;eA==\u{7}one\ttwo\r\n\u{1b}[2Jthe ledger\u{202e} \u{9b}31m ";
        for width in 16..200 {
            let (row, marked) = found_row("ledger", around, width);
            let reaches = ['\u{1b}', '\u{7}', '\u{202e}', '\u{9b}', '\r', '\n', '\t'];
            assert!(!row.contains(reaches), "{width}: {row:?}");
            assert!(columns(&row) <= width, "{width}: {row:?}");
            assert_eq!(marked, "ledger", "{width}: {row:?}");
        }
        let (row, _) = found_row("ledger", around, 200);
        assert!(row.contains("\\u{1b}]52;c;eA==\\u{7}one two"), "{row:?}");
    }

    /// A letter that is cut off can take as many bytes as the sign that says so.
    #[test]
    fn words_that_do_not_fit_their_row_are_cut_between_letters() {
        for (words, around, shown) in [
            ("abcdefgh résumé", "abcdefgh résumés", "abcdefgh résu…"),
            ("帳簿帳簿帳簿é", "帳簿帳簿帳簿éa", "帳簿帳簿帳簿…"),
        ] {
            let mut cut_there = false;
            for width in 10..40 {
                let (row, _) = found_row(words, around, width);
                assert!(columns(&row) <= width, "{width}: {row}");
                cut_there |= row.trim_start() == shown;
            }
            assert!(cut_there, "{around}");
        }
    }
}
