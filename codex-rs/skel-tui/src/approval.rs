//! Something the person has to allow, as a card in the composer's place: what is asked, whole,
//! then yes, no, or no with what to do instead.
//!
//! What a person allows must be all on the screen. A request too tall for the card is printed
//! whole into the transcript first, and the card says so.

use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Ask;
use crate::Subject;
use crate::cells::framed;
use crate::composer::Composer;
use crate::markdown::highlight;
use crate::printable::printable;
use crate::screen::Cursor;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::tool;
use crate::wrap::cut;
use crate::wrap::fit;
use crate::wrap::fitting;
use crate::wrap::hard;
use crate::wrap::untabbed;
use crate::wrap::width as columns;

/// How long the keyboard must be quiet before a card takes a key: what is typed for the composer
/// as it opens must not answer it.
const QUIET: Duration = Duration::from_millis(500);

const CHOICES: [&str; 3] = ["Yes, this once", "No", "No, and say what to do instead"];
/// The first of them where what is asked holds until the turn ends.
const WHOLE_TURN: &str = "Yes, for this turn";

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Approval {
    pub(crate) ask: Ask,
    at: usize,
    why: Option<Composer>,
    /// Until when keys are let go; `None` until the card is on the screen.
    quiet: Option<Instant>,
    /// It is whole in the transcript.
    pub(crate) printed: bool,
}

/// What a key came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    Yes,
    No(Option<String>),
    /// No, and the turn stops.
    Stop,
}

/// The rows of `ask` at `width`: its subject, then its facts.
pub(crate) fn body(ask: &Ask, cwd: &Path, width: usize) -> Vec<Line> {
    let mut rows = match &ask.subject {
        Subject::Command(command) => command
            .lines()
            .flat_map(|line| continued(line, width, |row| highlight::line(row, "sh")))
            .collect(),
        Subject::Changes(changes) => changes
            .iter()
            .flat_map(|change| tool::changed(change, cwd, width, style::waiting(), true))
            .collect(),
        Subject::Facts => vec![],
    };
    if !rows.is_empty() && !ask.facts.is_empty() {
        rows.push(Line::default());
    }
    for (name, value) in &ask.facts {
        let name = format!("{} ", printable(name));
        let room = width.saturating_sub(columns(&name)).max(8);
        let value = value
            .lines()
            .flat_map(|l| continued(l, room, |row| Line::from(row)));
        for (at, row) in value.enumerate() {
            let lead = if at == 0 {
                name.clone()
            } else {
                " ".repeat(columns(&name))
            };
            let mut spans = vec![Span::styled(lead, style::dim())];
            spans.extend(row.spans);
            rows.push(Line::from(spans));
        }
    }
    rows
}

/// `line` in rows of at most `width`, each after the first behind a mark: a row that only
/// wrapped must not read as a line of its own.
fn continued(line: &str, width: usize, draw: impl Fn(&str) -> Line) -> Vec<Line> {
    let line = printable(&untabbed(line));
    if columns(&line) <= width {
        return vec![draw(&line)];
    }
    let rows = hard(&line, width.saturating_sub(2).max(1)).into_iter();
    rows.enumerate()
        .map(|(at, row)| {
            let mut row = draw(&row);
            let mark = if at == 0 { "  " } else { "↪ " };
            row.spans.insert(0, Span::styled(mark, style::waiting()));
            row
        })
        .collect()
}

/// The choices, the one at `at` marked. `once` says that a yes is for this one call.
fn choices(at: usize, once: bool, width: usize) -> Vec<Line> {
    let look = style::waiting().patch(style::bold());
    let rows = CHOICES.into_iter().enumerate().flat_map(|(own, choice)| {
        let choice = if own == 0 && !once {
            WHOLE_TURN
        } else {
            choice
        };
        let (mark, weight) = if own == at {
            (style::POINTER, style::bold())
        } else {
            ("  ", Default::default())
        };
        let row = Line::from(vec![
            Span::styled(mark, look),
            Span::styled(format!("{} ", own + 1), style::dim()),
            Span::styled(choice, weight),
        ]);
        fit(row, width)
    });
    rows.collect()
}

/// The rows a card of `room` rows has for the request: less its borders, the blank row and the
/// choices.
fn body_room(room: usize, width: usize) -> usize {
    room.saturating_sub(3 + choices(0, true, width).len())
}

impl Approval {
    pub(crate) fn new(ask: Ask) -> Self {
        Self {
            ask,
            at: 0,
            why: None,
            quiet: None,
            printed: false,
        }
    }

    /// It is on the screen. A slow terminal takes a while to show it, and until it has, no key
    /// can be meant for it.
    pub(crate) fn drawn(&mut self, now: Instant) {
        self.quiet.get_or_insert(now + QUIET);
    }

    /// The terminal that showed it is gone. The next one has yet to.
    pub(crate) fn unseen(&mut self) {
        self.quiet = None;
    }

    pub(crate) fn settling(&self, now: Instant) -> bool {
        self.quiet.is_none_or(|until| now < until)
    }

    pub(crate) fn key(&mut self, key: KeyEvent, now: Instant) -> Option<Picked> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Some(Picked::Stop);
        }
        if self.settling(now) {
            self.quiet = self.quiet.map(|_| now + QUIET);
            return None;
        }
        if let Some(why) = &mut self.why {
            if key.code == KeyCode::Esc {
                self.why = None;
                return None;
            }
            let said = why.key(key)?;
            let said = why.take_pasted(&said);
            let said = said.trim();
            return Some(Picked::No((!said.is_empty()).then(|| said.to_string())));
        }
        let chosen = match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.at = self.at.saturating_sub(1);
                return None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.at = (self.at + 1).min(CHOICES.len() - 1);
                return None;
            }
            KeyCode::Esc => 1,
            KeyCode::Enter => self.at,
            KeyCode::Char(c @ '1'..='3') if !ctrl => c as usize - '1' as usize,
            _ => return None,
        };
        self.at = chosen;
        match chosen {
            0 => Some(Picked::Yes),
            1 => Some(Picked::No(None)),
            _ => {
                self.why = Some(Composer::default());
                None
            }
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(why) = &mut self.why {
            why.paste_text(text);
        }
    }

    /// Whether the card at this size has no room for all of the request.
    pub(crate) fn overflows(&self, cwd: &Path, width: usize, room: usize) -> bool {
        let inner = width.saturating_sub(4).max(1);
        body(&self.ask, cwd, inner).len() > body_room(room, inner)
    }

    /// The card in at most `room` rows, and the cursor's place in it while typing.
    pub(crate) fn render(
        &self,
        cwd: &Path,
        width: usize,
        room: usize,
        waiting: usize,
        now: Instant,
    ) -> (Vec<Line>, Option<Cursor>) {
        let look = style::waiting();
        let inner = width.saturating_sub(4).max(1);
        let mut rows = body(&self.ask, cwd, inner);
        let most = body_room(room, inner);
        if rows.len() > most {
            let over = rows.len() - most + 1;
            rows.truncate(most.saturating_sub(1));
            let more = format!("… {over} more rows, printed whole above");
            rows.push(Line::styled(cut(&more, inner), look));
        }
        // In a window with no room to spare, what is asked and the choices come first.
        if most > 0 {
            rows.push(Line::default());
        }
        let mut cursor = None;
        if let Some(why) = &self.why {
            let prompt = Span::styled(style::POINTER, look.patch(style::bold()));
            let (typed, (row, column)) = why.render(&prompt, "What should it do instead?", inner);
            cursor = Some(Cursor {
                row: rows.len() + 1 + row,
                column: column + 2,
            });
            rows.extend(typed);
        } else {
            // Only a request for permissions says all in its facts, and it asks for the turn.
            let once = self.ask.subject != Subject::Facts;
            rows.extend(choices(self.at, once, inner));
        }
        let title = printable(&self.ask.title);
        // What is asked matters more than how much waits: that is said shorter, then not at all.
        let more = match waiting {
            0 => vec![],
            more => [format!("{more} more after this"), format!("+{more}")]
                .into_iter()
                .find(|more| columns(&title) + columns(more) + 8 <= width)
                .map(|more| vec![Span::styled(more, style::dim())])
                .unwrap_or_default(),
        };
        let title = vec![Span::styled(title, look.patch(style::bold()))];
        let hint = if self.why.is_some() {
            "enter send · esc back"
        } else if self.settling(now) {
            "waiting for the keyboard to rest"
        } else {
            fitting(
                &[
                    "enter choose · esc no · ctrl+c no, and stop",
                    "enter choose · esc no · ctrl+c stop",
                    "enter choose · esc no",
                ],
                width.saturating_sub(5),
            )
        };
        let hint = vec![Span::styled(hint, style::dim())];
        (
            framed(rows, width, look, (title, more), (vec![], hint)),
            cursor,
        )
    }
}
