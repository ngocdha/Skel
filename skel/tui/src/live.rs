//! The live area under the transcript: what the model is writing, what runs, the composer (or
//! what waits for an answer) under its rule, and the footer.
//!
//! The rule says what the session is at, or what a card asks. The rows under it are the person's.
//! Then a row says what Skel may do and what the keys do now, and the footer which model answers.

use std::borrow::Cow;
use std::time::Duration;
use std::time::Instant;

use crate::Retry;
use crate::app::App;
use crate::approval::Room;
use crate::cells;
use crate::cells::Forms;
use crate::cells::Labels;
use crate::cells::clock;
use crate::footer;
use crate::footer::Place;
use crate::header;
use crate::help;
use crate::keys::Offer;
use crate::keys::Tone;
use crate::logo;
use crate::panel;
use crate::panel::List;
use crate::panel::Row;
use crate::printable::one_row;
use crate::saved;
use crate::screen::Cursor;
use crate::style;
use crate::terms;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;
use crate::tool;
use crate::wrap::cut;
use crate::wrap::width as columns;

/// How often it is drawn while something moves.
pub(crate) const FRAME: Duration = Duration::from_millis(80);
/// How long the axis stands before it turns on.
const TURN: Duration = Duration::from_millis(160);
/// Below this many rows a window has no room for what only helps.
const LOW: usize = 16;

const PLACEHOLDER: &str = "What should Skel do?";
const MEANWHILE: &str = "Send a message while Skel works";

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
    let width = app.width;
    let mut out = vec![];
    for note in &app.held {
        out.extend(cells::warning(note, width));
        out.push(Line::default());
    }
    let words = match (&app.preview, &app.answer) {
        (Some(preview), _) => Some(preview.rows(width, app.height, app.opened())),
        (None, answer) => answer.as_ref().map(|answer| answer.live(width)),
    };
    if let Some(rows) = words.filter(|rows| !rows.is_empty()) {
        out.extend(rows);
        out.push(Line::default());
    }
    let (under, cursor) = match app.approvals.front() {
        // While something is asked, the card says what the call would do.
        Some(approval) => {
            let room = Room {
                width,
                rows: app.card_room(),
                waiting: app.approvals.len() - 1,
            };
            let notice = notice(app);
            let draft = app.composer.text();
            let (mut rows, cursor) = approval.render(&app.session.cwd, room, notice, &draft, now);
            // The top is what a window too low would cut off, and the top says what is asked.
            if rows.len() + 1 < app.height {
                rows.push(foot(app));
            }
            (rows, cursor)
        }
        None => {
            let (mut rows, cursor) = composer(app, now);
            let mut above = waiting(app, now);
            // The last rows of a low window are the ones kept.
            above.truncate(app.height.saturating_sub(rows.len() + 1));
            // One blank row over the rule in every state, as under an answer that is coming.
            if !above.is_empty() && app.height >= LOW && above.len() + rows.len() + 2 < app.height {
                above.push(Line::default());
            }
            let cursor = cursor.map(|cursor| Cursor {
                row: above.len() + cursor.row,
                ..cursor
            });
            let left = app.height.saturating_sub(1 + above.len() + rows.len());
            out.extend(running(app, now, left));
            above.append(&mut rows);
            (above, cursor)
        }
    };
    let top = out.len();
    out.extend(under);
    let cursor = cursor.map(|cursor| Cursor {
        row: top + cursor.row,
        ..cursor
    });
    (out, cursor)
}

/// The calls that the model waits for, in at most `room` rows if their heads leave any: what they
/// print gives way before anything else.
fn running(app: &App, now: Instant, room: usize) -> Vec<Line> {
    let calls: Vec<&tool::Running> = app.calls.iter().filter(|call| !call.background).collect();
    let each = room.saturating_sub(1) / calls.len().max(1);
    let mut out = vec![];
    for call in &calls {
        let took = app.took(call.since, call.waited, now);
        let printed = each.saturating_sub(1).min(tool::LIVE);
        let rows = call.live(&app.session.cwd, app.width, took, printed);
        if rows.len() > 1 && !out.is_empty() {
            out.push(Line::default());
        }
        out.extend(rows);
    }
    if !out.is_empty() {
        out.push(Line::default());
    }
    out
}

/// How long until a request that failed is sent again, where that is known.
fn left(until: Option<Instant>, now: Instant) -> Option<Duration> {
    until.map(|until| until.saturating_duration_since(now))
}

/// Why a request is sent again and when, in at most `room` columns. The time is what changes, so
/// it is the reason that is cut.
fn retry(app: &App, retry: &Retry, left: Option<Duration>, room: usize) -> String {
    let what = retry.what(&app.session.route);
    let when = format!(" · {}", retry.when(left));
    // The rule under it says so as long as nothing is written there.
    let stop = match app.composer.is_empty() || app.typed_command().is_some() {
        true => "",
        false => " · esc stop",
    };
    let fits = |tail: &String| columns(&what) + columns(tail) <= room;
    let tail = Some(format!("{when}{stop}")).filter(fits).unwrap_or(when);
    match room.saturating_sub(columns(&tail)) {
        0..8 => cut(&format!("{what}{tail}"), room),
        room => format!("{}{tail}", cut(&what, room)),
    }
}

/// What comes in while the person can write, right over their rule: the thought being written, why
/// a request is sent again, and their own words that are not read yet.
fn waiting(app: &App, now: Instant) -> Vec<Line> {
    let width = app.width;
    let low = app.height < LOW;
    let mut out = vec![];
    let set_in = |text: &str, look: Style| {
        let text = cut(&one_row(text), width.saturating_sub(2));
        Line::styled(format!("  {text}"), look)
    };
    if let Some((again, until)) = &app.retrying {
        // It goes on by itself, so this needs nothing of the person.
        let line = retry(app, again, left(*until, now), width.saturating_sub(2));
        out.push(set_in(&line, style::dim()));
    } else if !low {
        out.extend(match (&app.preview, &app.thought) {
            (Some(preview), _) => preview.peek(width, app.height),
            (None, thought) => thought
                .as_ref()
                .map_or(vec![], |own| own.live(width, app.height)),
        });
    }
    let words = app.told.len() + app.answered.len() + app.later.len();
    if low && words > 1 {
        out.push(set_in(&format!("{words} messages queued"), style::dim()));
        return out;
    }
    // The words matter more than what becomes of them, which is said as long as they fit.
    let mut own = |text: &str, states: &[&str]| {
        let text = one_row(text.trim());
        let room = width.saturating_sub(2);
        let fits = |state: &&&str| columns(&text) + columns(state) + 3 <= room;
        let state = states.iter().find(fits).or(states.last());
        let state = state.map(|state| format!(" · {state}")).unwrap_or_default();
        let (text, state) = match room.saturating_sub(columns(&state)) {
            0..8 => (cut(&text, room), String::new()),
            room => (cut(&text, room), state),
        };
        out.push(Line::from(vec![
            // The person's, but nobody has read them yet.
            Span::styled(style::AXIS, style::dim()),
            Span::raw(text),
        ]));
        if let Some(own) = out.last_mut() {
            own.spans.extend(cells::keyed(&state));
        }
    };
    for text in &app.told {
        own(text, &["Skel reads this next", "next"]);
    }
    for (at, text) in app.answered.iter().enumerate() {
        // ↑ takes what is kept for after the turn first.
        let last = at + 1 == app.answered.len() && app.later.is_empty();
        own(
            text,
            match last && app.composer.is_empty() {
                true => &[
                    "Skel reads this after its answer · ↑ takes it back",
                    "after the answer · ↑ takes it back",
                    "after the answer",
                    "next",
                ],
                false => &[
                    "Skel reads this after its answer",
                    "after the answer",
                    "next",
                ],
            },
        );
    }
    for (at, text) in app.later.iter().enumerate() {
        let last = at + 1 == app.later.len();
        own(
            text,
            match last && app.composer.is_empty() {
                true => &[
                    "queued until this is done · ↑ takes it back",
                    "queued · ↑ takes it back",
                    "queued",
                ],
                false => &["queued until this is done", "queued"],
            },
        );
    }
    out
}

/// The spinner: the one thing that moves while the session works.
fn spin(took: Duration, moves: bool) -> &'static str {
    if !moves {
        // A frame of the spinner that stands still looks stuck.
        return style::GOING.trim_end();
    }
    let frame = took.as_millis() / TURN.as_millis();
    style::SPINNER[frame as usize % style::SPINNER.len()]
}

/// What the session is at while a turn runs, and for how long.
fn state(app: &App, now: Instant) -> Forms {
    let Some(turn) = &app.turn else {
        return vec![];
    };
    let took = app.took(turn.since, turn.waited, now);
    let doing: Cow<'static, str> = if turn.stopping {
        "Stopping".into()
    } else if app.compacting {
        "Compacting".into()
    } else if let Some((_, until)) = &app.retrying {
        Retry::doing(left(*until, now)).into()
    } else if let Some(preview) = &app.preview {
        preview.doing()
    } else if app.thought.is_some() {
        "Thinking".into()
    } else {
        "Working".into()
    };
    let spinner = Span::styled(
        format!("{} ", spin(took, app.session.motion)),
        style::brand().patch(style::bold()),
    );
    let time = Span::styled(clock(took.as_secs()), style::dim());
    let whole = vec![
        spinner.clone(),
        Span::raw(format!("{doing} ")),
        time.clone(),
    ];
    let mut forms = vec![whole.clone(), vec![spinner, time]];
    let waits = !turn.stopping && !app.compacting && app.retrying.is_none();
    let silent = app.preview.as_ref().filter(|_| waits);
    if let Some(quiet) = silent.and_then(|preview| preview.silent(now)) {
        let said = format!(" · no response for {}", clock(quiet.as_secs()));
        forms.insert(0, [whole, vec![Span::styled(said, style::dim())]].concat());
    }
    forms
}

/// The columns the composer has in a window `width` wide.
pub(crate) fn typing_width(width: usize) -> usize {
    width.max(3)
}

/// The composer under its rule, with what its text brings up under it, or the footer; and where
/// its cursor is.
fn composer(app: &App, now: Instant) -> (Vec<Line>, Option<Cursor>) {
    let width = app.width;
    let prompt = Span::styled(style::AXIS, style::brand().patch(style::bold()));
    let placeholder = if app.turn.is_some() {
        MEANWHILE
    } else {
        PLACEHOLDER
    };
    let placeholder = cut(placeholder, width.saturating_sub(3));
    let (mut rows, (mut row, column)) =
        app.composer
            .render(&prompt, &placeholder, typing_width(width));
    // A long text shows the part around its cursor.
    let most = (app.height / 2).max(3);
    if rows.len() > most {
        let start = (row + 1).saturating_sub(most).min(rows.len() - most);
        rows = rows.split_off(start);
        rows.truncate(most);
        row -= start;
    }
    // Quiet: it is the largest thing drawn here, and the brand's colour is for the sign that says
    // whose turn it is, not for a row of ink.
    let look = style::dim();
    // The rule says what the session is at, and nothing while it is the person's turn. Which model
    // answers is in the footer.
    let top = Labels {
        left: state(app, now),
        right: vec![],
        keep_left: true,
    };
    let list = open_list(app);
    let bottom = Labels {
        left: match &list {
            Some((name, _)) => vec![vec![Span::styled(*name, style::bold())]],
            None => terms::forms(&app.session),
        },
        right: notice(app).unwrap_or_else(|| {
            let hints = list.map_or_else(|| hints(app), |(_, hints)| hints);
            hints.iter().map(|text| cells::keyed(text)).collect()
        }),
        keep_left: false,
    };
    let mut out = match app.panels() {
        true => cells::boxed(rows, width, &top, &bottom),
        false => cells::ruled(rows, width, look, &top, &bottom),
    };
    // The screen keeps the last rows of a low window. The one typed in must be among them, so
    // what is offered has the rest, and the footer what that leaves.
    let room = app.height.saturating_sub(1 + out.len());
    let under = under_composer(app, now, room);
    // A list stands in the footer's place: under it the footer would read as more of its rows.
    if !under.is_empty() {
        out.extend(under);
    } else if room >= 1 {
        out.push(foot(app));
    }
    let cursor = Cursor {
        row: 1 + row,
        column,
    };
    // An open list has the keys until something is typed.
    (out, app.panel.is_none().then_some(cursor))
}

/// The model that answers, and how hard it thinks.
fn model(app: &App) -> Forms {
    let name = Span::styled(one_row(&app.session.model), style::bold());
    let quiet = |text: String| Span::styled(text, style::dim());
    let Some(effort) = app.effort.as_deref().map(one_row) else {
        return vec![vec![name]];
    };
    // A turn goes on with the effort it began with.
    let own = app.turn.as_ref().and_then(|turn| turn.effort.as_deref());
    let said = match own.map(one_row).filter(|own| *own != effort) {
        Some(own) => format!(" · {own}, then {effort}"),
        None => format!(" · {effort}"),
    };
    vec![vec![name.clone(), quiet(said)], vec![name]]
}

/// The list that is open under the composer: its name, and what the keys do in it.
fn open_list(app: &App) -> Option<(&'static str, &'static [&'static str])> {
    match app.panel.map(|open| open.list) {
        Some(List::Commands) => {
            return Some((
                "Background commands",
                &[
                    "enter show output · ctrl+x stop · esc close",
                    "enter show · ctrl+x stop · esc close",
                    "ctrl+x stop",
                ],
            ));
        }
        Some(List::Efforts) => {
            return Some(("Effort", &["enter choose · esc close", "esc close"]));
        }
        Some(List::Folds) => {
            return Some(("Folded", &["enter show in full · esc close", "esc close"]));
        }
        None => {}
    }
    if app.keys_shown() {
        return Some((
            "Keys",
            &["enter all keys · esc back to the message", "enter all keys"],
        ));
    }
    match app.offers().first() {
        Some(Offer::Command(..)) => Some((
            "Commands",
            &[
                "enter run · tab complete · esc close",
                "enter run · esc close",
            ],
        )),
        Some(Offer::File(_)) => Some((
            "Files",
            &[
                "add #2-4 for lines · enter insert · esc close",
                "enter insert · esc close",
                "enter insert",
            ],
        )),
        Some(Offer::Session(_)) => Some((
            "Sessions",
            &[
                "type to search · enter switch · esc close",
                "enter switch · esc close",
                "enter switch",
            ],
        )),
        None => None,
    }
}

/// What the keys do now, the longest way to say it first.
fn hints(app: &App) -> &'static [&'static str] {
    if let Some(name) = app.typed_command() {
        return match crate::keys::runs(&name) {
            true => &["enter run · esc clear"],
            false => &["esc clear"],
        };
    }
    if app.makes_room() && !app.composer.is_empty() {
        return &["enter queue until this is done", "enter queue"];
    }
    // Up brings a copy of what the turn has yet to read, and takes nothing back.
    if app.composer.walks() && app.told.iter().any(|told| *told == app.composer.text()) {
        return &[
            "Skel already has this · enter send again",
            "enter send again",
        ];
    }
    match (app.turn.is_some(), app.composer.is_empty()) {
        // An answer that is being written is not cut off for it.
        (true, false) if app.writing_answer() => &[
            "enter send after this answer · tab queue",
            "enter next · tab queue",
        ],
        (true, false) => &["enter send now · tab queue", "enter now · tab queue"],
        (true, true) => match app.turn.as_ref().is_some_and(|turn| turn.stopping) {
            true => &["ctrl+c twice leave"],
            false => &["esc stop"],
        },
        (false, false) if app.shift_enter() => &["enter send · shift+enter new line", "enter send"],
        (false, false) => &["enter send · ctrl+j new line", "enter send"],
        // Once somebody has sent a message, the one key that shows the others is enough.
        (false, true) if app.greeted => &["? keys"],
        (false, true) if app.composer.recalls() => &[
            "/ commands · @ files · ↑ earlier messages · ? keys",
            "/ commands · @ files · ? keys",
            "? keys",
        ],
        (false, true) => &["/ commands · @ files · ? keys", "? keys"],
    }
}

/// A word for the person that stands in the place of the hints for a while.
fn notice(app: &App) -> Option<Forms> {
    if app.quitting.is_some() {
        let forms = app.leaving().into_iter();
        return Some(
            forms
                .map(|text| vec![Span::styled(text, style::waiting())])
                .collect(),
        );
    }
    let (tone, text, _) = app.notice.as_ref()?;
    let text = one_row(text);
    let whole = match tone {
        Tone::Said => vec![Span::raw(text)],
        Tone::Done => vec![Span::styled(style::DONE, style::done()), Span::raw(text)],
        Tone::Refused => vec![Span::styled(text, style::waiting())],
    };
    // Cut in a narrow window: a key that seems to do nothing says less than half a sentence.
    let short = cells::shortened(whole.clone(), app.width.saturating_sub(5));
    Some(vec![whole, short])
}

/// What the text in the composer brings up under it, in at most `room` rows: an open list, the keys
/// for a `?`, what `/` or `@` offers, or why that is nothing.
fn under_composer(app: &App, now: Instant, room: usize) -> Vec<Line> {
    if let Some(open) = app.panel {
        let rows = app.panel_rows(open.list, now);
        return panel::drawn(&rows, open.at, app.width, room);
    }
    if app.keys_shown() {
        return help::short(app.shift_enter(), app.width, room);
    }
    // Once Enter was pressed, the rule says it.
    if let Some(why) = app.no_offers().filter(|_| app.notice.is_none()) {
        let why = cut(&format!("  {why}"), app.width);
        return vec![Line::styled(why, style::dim())];
    }
    let rows = app.offers().into_iter().map(|offer| match offer {
        Offer::Command(name, does) => Row {
            name: format!("/{name}"),
            note: does.into(),
            path: false,
        },
        Offer::File(path) => Row {
            name: one_row(&path),
            note: String::new(),
            path: true,
        },
        Offer::Session(own) => Row {
            name: match one_row(own.asked.trim()) {
                asked if asked.is_empty() => "no messages yet".into(),
                asked => asked,
            },
            note: match (own.blocked, own.runs) {
                (Some(why), _) => why,
                (None, true) => "running in the background".into(),
                (None, false) => {
                    let ago = saved::ago(Duration::from_secs(own.ago));
                    format!("{ago} · {}", one_row(&own.profile))
                }
            },
            path: false,
        },
    });
    let rows: Vec<Row> = rows.collect();
    panel::drawn(&rows, app.offered, app.width, room)
}

fn foot(app: &App) -> Line {
    let session = &app.session;
    let place = Place {
        host: session.via.as_deref(),
        cwd: &session.cwd,
        git: app.git.as_ref(),
        behind: app.behind(),
        context: app.usage.context,
        limit: session.limit,
        cue: session.cue,
        model: model(app),
    };
    footer::place(&place, app.width)
}
