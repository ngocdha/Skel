//! A list that a command opens under the composer, in the footer's place: the commands in the
//! background, the efforts and what is folded. All of them work as what `/` and `@` offer does: the
//! arrows mark a row, Enter takes it and Esc closes the list. Whatever is typed closes it too, and
//! goes to the draft, which is as it was. What a list shows goes into the transcript.

use std::sync::Arc;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Request;
use crate::app::App;
use crate::cells;
use crate::printable::one_row;
use crate::screen::Block;
use crate::screen::Draw;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::tool;
use crate::tool::Told;
use crate::wrap::cut;
use crate::wrap::cut_start;
use crate::wrap::width as columns;

/// The list that is open, and the row marked in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Panel {
    pub(crate) list: List,
    pub(crate) at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum List {
    /// The commands that run in the background.
    Commands,
    /// How hard the model may think.
    Efforts,
    /// What the transcript shows only a part of, the newest first.
    Folds,
}

/// A row of any list under the composer: what it is, and what is said of it.
pub(crate) struct Row {
    pub(crate) name: String,
    pub(crate) note: String,
    /// The end of the name says more than its start.
    pub(crate) path: bool,
}

/// `rows`, the one at `at` behind the mark and on a band, in at most `room` rows around it. The names
/// have a column as wide as the widest, up to half the window or what the notes leave.
pub(crate) fn drawn(rows: &[Row], at: usize, width: usize, room: usize) -> Vec<Line> {
    let at = at.min(rows.len().saturating_sub(1));
    let inner = width.saturating_sub(2);
    let noted = rows.iter().any(|row| !row.note.is_empty());
    let widest = rows.iter().map(|row| columns(&row.name)).max().unwrap_or(0);
    let notes = rows.iter().map(|row| columns(&row.note)).max().unwrap_or(0);
    let most = (inner / 2).max(inner.saturating_sub(notes + 2));
    let column = if noted { widest.min(most) } else { inner };
    let start = (at + 1).saturating_sub(room);
    let shown = rows.iter().enumerate().skip(start).take(room);
    let drawn = shown.map(|(own, row)| {
        let (lead, look) = match own == at {
            true => (style::MARK, style::code().patch(style::bold())),
            false => ("  ", style::code()),
        };
        let name = match row.path {
            true => cut_start(&row.name, column),
            false => cut(&row.name, column),
        };
        let mut spans = vec![
            Span::styled(lead, style::brand().patch(style::bold())),
            Span::styled(name.clone(), look),
        ];
        if !row.note.is_empty() {
            let gap = column.saturating_sub(columns(&name)) + 2;
            let rest = inner.saturating_sub(column + 2);
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(Span::styled(cut(&row.note, rest), style::dim()));
        }
        let line = Line::from(spans);
        match own == at {
            true => line.under(style::panel()),
            false => line,
        }
    });
    drawn.collect()
}

/// A block that the transcript may show only a part of.
#[derive(Clone)]
pub(crate) struct Fold {
    pub(crate) name: String,
    pub(crate) note: String,
    /// The block whole.
    pub(crate) draw: Draw,
    /// Whether something of it is left out at a width.
    pub(crate) hides: Arc<dyn Fn(usize) -> bool + Send + Sync>,
    /// The width at which that was asked last, and the answer: a window can change after.
    pub(crate) hidden: (usize, bool),
    /// It is of the last turn, whose page can be drawn again.
    pub(crate) here: bool,
}

/// Whether the folded `rows` of a block say that they leave something out.
pub(crate) fn leaves_out(rows: &[Line]) -> bool {
    rows.iter().any(|row| row.folds)
}

/// The blocks remembered to be shown whole.
const FOLDS: usize = 100;

impl App {
    /// Opens `list`, or says why there is none.
    pub(crate) fn open_panel(&mut self, list: List, now: Instant) {
        self.refold();
        let (none, at) = match list {
            List::Commands => (self.behind() == 0, 0),
            List::Folds => (self.hiding().next().is_none(), 0),
            List::Efforts => {
                let own = |(effort, _): &(String, String)| Some(effort) == self.effort.as_ref();
                let at = self.session.efforts.iter().position(own);
                (self.session.efforts.is_empty(), at.unwrap_or(0))
            }
        };
        if none {
            let why = match list {
                List::Commands => "no background commands",
                List::Folds => "nothing folded yet",
                List::Efforts => "no known effort levels for this model",
            };
            self.refuse(why.into(), now);
            return;
        }
        self.panel = Some(Panel { list, at });
    }

    /// Takes `key` while a list is open. One that is not the list's closes it, and is the composer's.
    pub(crate) fn panel_key(&mut self, panel: Panel, key: KeyEvent, now: Instant) -> bool {
        let last = self.panel_rows(panel.list, now).len().saturating_sub(1);
        let at = panel.at.min(last);
        let to = |at| Some(Panel { at, ..panel });
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.panel = match (key.code, panel.list) {
            (KeyCode::Esc, _) => None,
            (KeyCode::Char('c'), _) if ctrl => None,
            (KeyCode::Up, _) => to(at.saturating_sub(1)),
            (KeyCode::Down, _) => to((at + 1).min(last)),
            (KeyCode::Enter, _) => {
                match panel.list {
                    List::Commands => self.show_background(at, now),
                    List::Folds => self.show_fold(at),
                    List::Efforts => {
                        let effort = self
                            .session
                            .efforts
                            .get(at)
                            .map(|(effort, _)| effort.clone());
                        self.choose_effort(effort.unwrap_or_default());
                    }
                }
                None
            }
            // Not a letter alone: a sentence typed here must not end a server.
            (KeyCode::Char('x'), List::Commands) if ctrl => {
                let mut calls = self.calls.iter_mut().filter(|call| call.background);
                // Asked again it is told again: the first word may not have got through.
                if let Some(call) = calls.nth(at) {
                    call.stopping = true;
                    self.outbox.push(Request::Stop(call.id.clone()));
                }
                to(at)
            }
            _ => {
                self.panel = None;
                return false;
            }
        };
        true
    }

    /// The effort that a turn sent now has, once Core has done what it was asked before.
    pub(crate) fn next_effort(&self) -> Option<&String> {
        self.asked_efforts.back().or(self.effort.as_ref())
    }

    /// Asks for `effort`, unless it is the one there is.
    pub(crate) fn choose_effort(&mut self, effort: String) {
        if !effort.is_empty() && self.next_effort() != Some(&effort) {
            self.asked_efforts.push_back(effort.clone());
            self.outbox.push(Request::Effort(effort));
        }
    }

    /// The command in the background at `at` has ended: the mark stays on the one it was on.
    pub(crate) fn unlisted(&mut self, at: usize) {
        if let Some(panel) = &mut self.panel
            && panel.list == List::Commands
        {
            match at.cmp(&panel.at) {
                std::cmp::Ordering::Less => panel.at -= 1,
                // What became of it is in the transcript.
                std::cmp::Ordering::Equal => self.panel = None,
                std::cmp::Ordering::Greater => {}
            }
        }
    }

    /// Remembers a block of which the transcript can show only a part: `whole` draws all of it, and
    /// `hides` says whether it leaves something out at a width. That is asked at the end of each call,
    /// and of every block when the window changed, so it must not take the drawing of the whole.
    pub(crate) fn remember_fold(
        &mut self,
        name: String,
        whole: Draw,
        note: String,
        hides: impl Fn(usize) -> bool + Send + Sync + 'static,
    ) {
        let hidden = (self.width, hides(self.width));
        self.folds.push_front(Fold {
            name,
            note,
            draw: whole,
            hides: Arc::new(hides),
            hidden,
            here: true,
        });
        self.folds.truncate(FOLDS);
        // The mark stays on the one it was on.
        let last = self.hiding().count().saturating_sub(1);
        if let Some(panel) = &mut self.panel
            && panel.list == List::Folds
            && hidden.1
        {
            panel.at = (panel.at + 1).min(last);
        }
    }

    /// Asks each block again whether it hides something, after the window changed.
    pub(crate) fn refold(&mut self) {
        let width = self.width;
        let open = self.panel.filter(|open| open.list == List::Folds);
        let marked = open.and_then(|open| {
            let folds = self.folds.iter().enumerate();
            let mut shown = folds.filter(|(_, fold)| fold.hidden.1);
            shown.nth(open.at).map(|(own, _)| own)
        });
        for fold in &mut self.folds {
            if fold.hidden.0 != width {
                fold.hidden = (width, (fold.hides)(width));
            }
        }
        // The mark stays on its block, or goes to the next one where that hides nothing any more.
        if let Some(marked) = marked {
            let before = self.folds.iter().take(marked);
            let at = before.filter(|fold| fold.hidden.1).count();
            let last = self.hiding().count().checked_sub(1);
            self.panel = last.map(|last| Panel {
                list: List::Folds,
                at: at.min(last),
            });
        }
    }

    /// The blocks that hide something, the newest first.
    pub(crate) fn hiding(&self) -> impl Iterator<Item = &Fold> {
        self.folds.iter().filter(|fold| fold.hidden.1)
    }

    fn show_fold(&mut self, at: usize) {
        let draw = self.hiding().nth(at).map(|fold| Arc::clone(&fold.draw));
        if let Some(draw) = draw {
            self.push(Block::new(move |width| draw(width)));
        }
    }

    /// What a command in the background printed last goes into the transcript.
    fn show_background(&mut self, at: usize, now: Instant) {
        let Some(call) = self.calls.iter().filter(|call| call.background).nth(at) else {
            return;
        };
        let (tool, output) = (call.tool.clone(), call.printed());
        let took = now.saturating_duration_since(call.since);
        let cwd = self.session.cwd.clone();
        self.push(Block::new(move |width| {
            tool::peek(&tool, &output, took, &cwd, width)
        }));
    }

    /// The rows of `list` as they are at `now`.
    pub(crate) fn panel_rows(&self, list: List, now: Instant) -> Vec<Row> {
        let row = |name: String, note: String| Row {
            name,
            note,
            path: false,
        };
        match list {
            List::Commands => {
                let calls = self.calls.iter().filter(|call| call.background);
                let calls = calls.map(|call| {
                    let took = now.saturating_duration_since(call.since);
                    let took = cells::clock(took.as_secs());
                    let said = match call.stopping {
                        true => Some("stopping".to_string()),
                        false => call.latest(),
                    };
                    let note = said.map_or(took.clone(), |said| format!("{took} · {said}"));
                    row(call.tool.told(), note)
                });
                calls.collect()
            }
            List::Efforts => {
                let efforts = self.session.efforts.iter().map(|(effort, about)| {
                    let now = Some(effort) == self.effort.as_ref();
                    let said = match (now, about.is_empty()) {
                        (true, true) => "now".to_string(),
                        (true, false) => format!("now · {}", one_row(about)),
                        (false, _) => one_row(about),
                    };
                    row(one_row(effort), said)
                });
                efforts.collect()
            }
            List::Folds => {
                let folds = self.hiding().map(|fold| {
                    let note = match fold.here {
                        true => fold.note.clone(),
                        false => format!("{} · before the last message", fold.note),
                    };
                    row(fold.name.clone(), note)
                });
                folds.collect()
            }
        }
    }
}
