//! The live area under the transcript: what the model is writing, what runs, the composer (or
//! what waits for an answer) and the footer.

use std::time::Duration;
use std::time::Instant;

use crate::app::App;
use crate::cells;
use crate::cells::clock;
use crate::footer;
use crate::header;
use crate::help;
use crate::keys::Offer;
use crate::logo;
use crate::motion;
use crate::printable::one_row;
use crate::screen::Cursor;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::wrap::cut;
use crate::wrap::cut_start;
use crate::wrap::fitting;
use crate::wrap::width as columns;

/// How often it is drawn while something moves.
pub(crate) const FRAME: Duration = Duration::from_millis(80);

const PLACEHOLDER: &str = "Ask, or / for commands";

/// The live rows at `now`, and where the cursor goes among them.
pub(crate) fn render(app: &App, now: Instant) -> (Vec<Line>, Option<Cursor>) {
    let (width, moves) = (app.width, app.session.motion);
    let mut out = vec![];
    let (rows, cursor) = under_header(app, now);
    if !app.greeted {
        let after = if moves {
            now.saturating_duration_since(app.began)
        } else {
            logo::DRAWN_IN
        };
        let mut header = header::rows(&app.session, width, after, app.tall());
        // Whole or on one row: a window too short would cut its top off.
        if header.len() + 1 + rows.len() >= app.height {
            header = header::rows(&app.session, width, after, false);
        }
        out.extend(header);
        out.push(Line::default());
    }
    let above = out.len();
    out.extend(rows);
    let cursor = cursor.map(|cursor| Cursor {
        row: above + cursor.row,
        ..cursor
    });
    (out, cursor)
}

fn under_header(app: &App, now: Instant) -> (Vec<Line>, Option<Cursor>) {
    let (width, moves) = (app.width, app.session.motion);
    let mut out = vec![];
    for note in &app.held {
        out.extend(cells::note(note, width));
        out.push(Line::default());
    }
    if let Some(thought) = &app.thought {
        out.extend(thought.live(width, now, moves));
        out.push(Line::default());
    }
    if let Some(answer) = &app.answer {
        let rows = answer.live(width);
        if !rows.is_empty() {
            out.extend(rows);
            out.push(Line::default());
        }
    }
    // While something is asked, the card says what the call would do.
    if app.approvals.is_empty() {
        for call in app.calls.iter().filter(|call| !call.background) {
            let took = now.saturating_duration_since(call.since);
            out.extend(call.live(&app.session.cwd, width, took, spin(took, moves)));
        }
        if app.calls.iter().any(|call| !call.background) {
            out.push(Line::default());
        }
        out.extend(working(app, now));
    }
    if let Some(approval) = app.approvals.front() {
        let top = out.len();
        let waiting = app.approvals.len() - 1;
        let room = app.card_room();
        let (rows, cursor) = approval.render(&app.session.cwd, width, room, waiting, now);
        out.extend(rows);
        // The top is what a window too low would cut off, and the top says what is asked.
        if out.len() + 3 < app.height {
            out.extend(foot(app));
        }
        let cursor = cursor.map(|cursor| Cursor {
            row: top + cursor.row,
            ..cursor
        });
        return (out, cursor);
    }
    let top = out.len();
    let cursor = composer(app, now, &mut out);
    // The screen keeps the last rows of a low window. The one typed in must be among them, so
    // what is offered has the rest, and the footer what that leaves.
    let room = app.height.saturating_sub(1 + out.len() - top);
    let under = under_composer(app, room);
    let left = room - under.len();
    out.extend(under);
    if left >= 2 {
        out.extend(foot(app));
    }
    (out, Some(cursor))
}

fn spin(took: Duration, moves: bool) -> &'static str {
    if !moves {
        // A frame of the spinner that stands still looks stuck.
        return style::BULLET.trim_end();
    }
    let frame = took.as_millis() / FRAME.as_millis();
    style::SPINNER[frame as usize % style::SPINNER.len()]
}

/// How long the turn has run, what holds it up, and what waits for it.
fn working(app: &App, now: Instant) -> Vec<Line> {
    let mut out = vec![];
    let width = app.width;
    if let Some(turn) = &app.turn {
        let took = now.saturating_duration_since(turn.since);
        let moves = app.session.motion;
        let doing = if turn.stopping {
            "Stopping"
        } else if app.compacting {
            "Compacting"
        } else if app.retrying.is_some() {
            "Retrying"
        } else {
            "Working"
        };
        let mut row = vec![Span::styled(
            format!("{} ", spin(took, moves)),
            style::brand(),
        )];
        row.extend(motion::shimmer(doing, took, moves));
        let hint = if turn.stopping { "" } else { " · esc to stop" };
        let said = format!(" {}{hint}", clock(took.as_secs()));
        row.push(Span::styled(said, style::dim()));
        out.push(Line::from(row));
        if let Some(why) = &app.retrying {
            let why = cut(&one_row(why), width.saturating_sub(4));
            out.push(Line::styled(format!("  └ {why}"), style::waiting()));
        }
    }
    let waiting = |mark: &str, text: &str| {
        let text = cut(&one_row(text.trim()), width.saturating_sub(columns(mark)));
        Line::from(vec![
            Span::styled(mark, style::brand()),
            Span::styled(text, style::dim()),
        ])
    };
    out.extend(app.told.iter().map(|text| waiting("  ↳ ", text)));
    out.extend(app.later.iter().map(|text| waiting("  ⏎ ", text)));
    if !app.later.is_empty() && app.composer.is_empty() {
        let said = "    sent after the turn · ↑ takes the last back";
        out.push(Line::styled(cut(said, width), style::dim()));
    }
    let behind = app.calls.iter().filter(|call| call.background).count();
    if behind > 0 {
        let said = format!("  {} in the background", cells::count(behind, "command"));
        out.push(Line::styled(cut(&said, width), style::dim()));
    }
    if !out.is_empty() {
        out.push(Line::default());
    }
    out
}

/// Below this a window is too narrow for a frame.
const FRAMED: usize = 16;

/// The columns the composer has in a window `width` wide.
pub(crate) fn typing_width(width: usize) -> usize {
    if width < FRAMED { width } else { width - 4 }
}

/// The composer in its frame, the model set into the border; where its cursor is.
fn composer(app: &App, now: Instant, out: &mut Vec<Line>) -> Cursor {
    let width = app.width;
    let prompt = Span::styled(style::AXIS, style::brand().patch(style::bold()));
    let room = typing_width(width);
    // Too narrow for a frame: the text alone.
    if width < FRAMED {
        let (rows, (row, column)) = app.composer.render(&prompt, "", room);
        let top = out.len();
        out.extend(rows);
        return Cursor {
            row: top + row,
            column,
        };
    }
    let (mut rows, (mut row, column)) = app.composer.render(&prompt, PLACEHOLDER, room);
    // A long text shows the part around its cursor.
    let most = (app.height / 2).max(3);
    if rows.len() > most {
        let start = (row + 1).saturating_sub(most).min(rows.len() - most);
        rows = rows.split_off(start);
        rows.truncate(most);
        row -= start;
    }
    let busy = app.turn.as_ref();
    let look = if busy.is_some() {
        style::dim()
    } else {
        style::brand()
    };
    let mut model = vec![Span::styled(one_row(&app.session.model), style::bold())];
    if let Some(effort) = &app.session.effort {
        model.push(Span::styled(
            format!(" · {}", one_row(effort)),
            style::dim(),
        ));
    }
    let mut frame = cells::framed(
        rows,
        width,
        look,
        (vec![], model.clone()),
        (vec![], hint(app)),
    );
    if let Some(turn) = busy {
        let took = now.saturating_duration_since(turn.since);
        let run = |count| motion::border(count, took, app.session.motion);
        frame[0] = cells::edge('╭', '╮', width, look, (vec![], model), Some(&run));
    }
    let top = out.len();
    out.extend(frame);
    Cursor {
        row: top + 1 + row,
        column: column + 2,
    }
}

/// What the keys do now, in the composer's lower border.
fn hint(app: &App) -> Vec<Span> {
    let room = app.width.saturating_sub(5);
    let quiet = |texts: &[&str]| vec![Span::styled(fitting(texts, room), style::dim())];
    if app.quitting.is_some() {
        return vec![Span::styled("ctrl+c again to leave", style::waiting())];
    }
    if let Some((notice, _)) = &app.notice {
        return vec![Span::styled(one_row(notice), style::waiting())];
    }
    if app.keys_shown() {
        return quiet(&["enter tells more · esc close", "esc close"]);
    }
    match (app.turn.is_some(), app.composer.is_empty()) {
        (true, false) => quiet(&[
            "enter tell it now · tab keep for after",
            "enter now · tab after",
        ]),
        (false, false) => quiet(&["enter send · shift+enter new line", "enter send"]),
        (false, true) => quiet(&["? for keys"]),
        (true, true) => vec![],
    }
}

/// What the text in the composer brings up under it, in at most `room` rows: the keys for a `?`,
/// what `/` or `@` offers, or why that is nothing.
fn under_composer(app: &App, room: usize) -> Vec<Line> {
    if app.keys_shown() {
        return help::short(app.width, room);
    }
    let mut rows = offers(app);
    if let Some(why) = app.no_files() {
        rows.push(Line::styled(
            cut(&format!("   {why}"), app.width),
            style::dim(),
        ));
    }
    // The part around the one marked.
    let start = (app.offered + 1).min(rows.len()).saturating_sub(room);
    rows.drain(..start);
    rows.truncate(room);
    rows
}

/// What `/` or `@` offers, the one marked behind the pointer.
fn offers(app: &App) -> Vec<Line> {
    let offers = app.offers();
    let marked = app.offered.min(offers.len().saturating_sub(1));
    let rows = offers.iter().enumerate().map(|(at, offer)| {
        let (lead, look) = if at == marked {
            (
                format!(" {}", style::POINTER),
                style::brand().patch(style::bold()),
            )
        } else {
            ("   ".to_string(), style::dim())
        };
        let room = app.width.saturating_sub(3);
        let mut row = vec![Span::styled(lead, look)];
        match offer {
            Offer::Command(name, does) => {
                let name = format!("/{name:<10}");
                let rest = room.saturating_sub(columns(&name));
                row.push(Span::styled(cut(&name, room), look));
                row.push(Span::styled(cut(does, rest), style::dim()));
            }
            Offer::File(path) => {
                row.push(Span::styled(cut_start(&one_row(path), room), look));
            }
        }
        Line::from(row)
    });
    rows.collect()
}

fn foot(app: &App) -> [Line; 2] {
    let session = &app.session;
    [
        footer::place(
            &session.cwd,
            app.git.as_ref(),
            app.last,
            app.usage.context,
            session.limit,
            session.cue,
            app.width,
        ),
        footer::terms(
            &[&session.profile, &session.sandbox, &session.approvals],
            &app.usage,
            app.width,
        ),
    ]
}
