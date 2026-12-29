//! How the window is drawn: the sessions at the left, one session in the middle, and its changes
//! at the right when they are asked for. In a narrow window the sides lie over the middle.

pub mod card;
mod dialog;
pub mod footer;
mod home;
mod keys;
mod offers;
mod panel;
pub mod parts;
mod providers;
mod settings;
mod side;

use std::rc::Rc;

use opencode_code_view::diff::DiffViewer;
use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::palette::pal;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;
use rune_kit::diff::DiffMode;

use crate::app::App;
use crate::app::LINES;
use crate::app::SIDE;
use crate::app::Stage;
use crate::keys::ALL;
use crate::keys::CHANGES as CHANGES_KEY;
use crate::notes::Beside;
use crate::theme;
use crate::words;

/// The share of a wide window that the changes take.
const CHANGES: f32 = 0.46;

/// The width that is left for the session.
pub fn middle(app: &App) -> f32 {
    let width = app.width.get();
    if !app.wide() {
        return width;
    }
    let side = if app.side_open() { SIDE } else { 0.0 };
    let changes = if app.changes {
        (width - side) * CHANGES
    } else {
        0.0
    };
    width - side - changes
}

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    // The window's size is in the points that are left at the size it is drawn at, here and below.
    let scale = cx.env().scale;
    let system = cx.system_text_scale();
    let zoom = app.fit.at(app.prefs.zoom, system, cx.window_size(), scale);
    cx.zoom(zoom);
    // The system's buttons stay in the middle of the top row at every size.
    cx.titlebar_height(style::HEADER_H * zoom);
    app.inset.set(cx.chrome_insets().leading);
    // Enter presses the button that has the focus, and nothing else.
    cx.press_on_return();
    opencode_ui::scroller::set_device_scale(scale);
    opencode_ui::keycap::set_scale(scale);
    opencode_ui::themes::set_active(theme::SKEL);
    // What the person wrote is shown as they wrote it.
    opencode_ui::readability::set_user_markdown(false);
    app.width.set(cx.window_size().0);
    app.height.set(cx.window_size().1);
    style::set_narrow(!app.wide());
    let p = &pal(app.dark(cx.system_dark()));
    let main = match &app.stage {
        Stage::Home => home::form(app, p, cx),
        Stage::Opening => home::opening(app, p),
        Stage::Live | Stage::Over { .. } => session(app, p, cx),
    };
    let mut across = row().key("window").w_full().h_full().min_h(0.0);
    let over = !app.wide();
    if app.side_open() && !over {
        across = across.child(side::list(app, p).w(SIDE));
    }
    across = across.child(main.grow(1.0).shrink().min_w(0.0).h_full());
    if app.changes && !over {
        let width = app.width.get() - if app.side_open() { SIDE } else { 0.0 };
        across = across.child(changes(app, p).w(width * CHANGES));
    }
    if over && (app.changes || app.side_open()) {
        // No key goes to what is covered.
        across = across.inert();
    }
    let mut all = col()
        .key("zoom")
        .w_full()
        .h_full()
        .fill(p.bg_base)
        .on_layout_tx(|app: &mut App, _, tx| app.laid_out(tx))
        .child(across);
    if over && app.changes {
        let mut whole = changes(app, p).pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
        if app.side_open() {
            whole = whole.inert();
        }
        all = all.child(whole.paint_order(2).on_escape(App::toggle_changes));
    }
    if over && app.side_open() {
        all = all.child(side::over(app, p));
    }
    all.children(session_view::overlays(app, p, cx))
        .children(dialog::view(app, p, cx))
        .children(opencode_ui::popup::view(app, p))
}

/// The session: its name, what was said and done, then the message box or a question.
fn session(app: &App, p: &Pal, cx: &mut Cx<App>) -> El {
    let Some(talk) = &app.talk else {
        // It ended before it was there.
        let why = match &app.stage {
            Stage::Over { why } => why.as_deref(),
            _ => None,
        };
        return home::failed(app, p, why.unwrap_or("The session did not start"));
    };
    let id = talk.feed.name().to_owned();
    let timeline = match talk.feed.is_empty() && !talk.running() {
        true => home::welcome(app, p, talk),
        false => {
            session_view::diagram::prepare(app);
            let t = Some(talk.feed.transcript());
            session_view::timeline_area(app, p, &id, t, vec![], None)
        }
    };
    let width = session_view::style::dock_w();
    let mut foot = col().key("foot").w_full().max_w(width).px(12.0).gap(6.0);
    foot = foot.children(footer::retrying(app, p, talk));
    foot = foot.children(footer::runs(app, p));
    foot = foot.children(footer::waiting(app, p, talk));
    if app.shows_keys() && app.stage == Stage::Live {
        foot = foot.child(keys::over_the_box(p, width, cx));
    }
    if app.stage == Stage::Live {
        foot = foot.children(offers::over_the_box(app, p, cx));
    }
    foot = match (&app.stage, talk.cards.front()) {
        (Stage::Live, _) if app.is_leaving() => {
            let words = "Saving the session and stopping what it runs";
            foot.child(opencode_ui::widgets::status_row(p, "leaving", words))
        }
        (Stage::Over { why }, _) => foot.child(home::over(app, p, why.as_deref())),
        (_, Some(question)) => {
            let more = talk.cards.len() - 1;
            let own = card::view(app, p, &talk.run, question, more, cx);
            foot.child(own)
                .child(session_view::composer::composer(app, p))
        }
        _ => foot.child(session_view::composer::composer(app, p)),
    };
    foot = foot.child(footer::place(app, p, talk));
    col()
        .key("session")
        .child(header(app, p, talk))
        .child(timeline)
        .child(row().w_full().justify_center().pb(10.0).child(foot))
}

fn header(app: &App, p: &Pal, talk: &crate::talk::Talk) -> El {
    let k = &kit(p);
    let count = talk.changes.len();
    let first = !app.side_open() || !app.wide();
    let mut bar = parts::top_row(app, first).key("header");
    if first {
        bar = bar.child(parts::side_button(p));
    }
    let place = text(format!("{} /", app.project(&talk.session.cwd)))
        .key("header-folder")
        .help(folder(app, &talk.session.cwd))
        .font(style::UI)
        .color(p.muted)
        .truncate()
        .max_w(160.0);
    bar = bar.child(place).child(
        text(app.called())
            .key("title")
            .role("heading")
            .font(style::UI_MED)
            .color(p.text)
            .truncate()
            .shrink()
            .min_w(0.0),
    );
    bar = bar.child(spacer());
    bar = bar.children(side::needed(app, p));
    bar = bar.children(opencode_feature_find::bar(app, p));
    if count > 0 {
        let word = if count == 1 { "change" } else { "changes" };
        let own = button(format!("{count} {word}"), ButtonVariant::Ghost)
            .on_press(App::toggle_changes)
            .build(k)
            .key("changes-button")
            .help("Changes")
            .help_keys(ALL[CHANGES_KEY].caps());
        bar = bar.child(own);
    }
    bar.child(footer::more(p))
}

/// What was changed since the session was opened here.
fn changes(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let split = app.changes_shown.state.mode() == DiffMode::Split;
    let modes = SegmentedControl::new(&["Unified", "Split"], Some(usize::from(split)))
        .on_pick(|app: &mut App, at: usize, tx: &mut Tx| {
            let mode = if at == 1 {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            app.changes_shown.set_mode(mode);
            tx.instant();
        })
        .build(k)
        .key("changes-mode");
    // In a narrow window it lies over all of it.
    let bar = parts::top_row(app, !app.wide())
        .child(
            text("Changes")
                .role("heading")
                .font(style::UI_MED)
                .color(p.text),
        )
        .child(spacer())
        .child(modes)
        .child(parts::close_button(
            p,
            "changes-close",
            "Close the changes",
            App::toggle_changes,
        ));
    let empty = app.talk.as_ref().is_none_or(|talk| talk.changes.is_empty());
    let body = match empty {
        true => col().grow(1.0).w_full().center().px(24.0).child(
            text("Nothing was changed since this session was opened here.")
                .font(BODY)
                .color(p.muted)
                .wrap(),
        ),
        false => lines(app, p).child(
            DiffViewer::new(
                "changes-view",
                |app: &App| &app.changes_shown,
                |app: &mut App| &mut app.changes_shown,
            )
            .overview(false)
            .notes(Rc::new(Beside))
            .build(app, p),
        ),
    };
    col()
        .key("changes-panel")
        .role("region")
        .label("Changes")
        .h_full()
        .fill(p.bg_base)
        .border_sides([0.0, 0.0, 0.0, 1.0], p.border_muted)
        .child(bar)
        .child(body)
        .children((app.lines_have_keys && !empty).then(|| hint(p)))
        .children(comments(app, p))
}

/// Around the lines of the changes: the place that the keys are in, for all of them.
fn lines(app: &App, p: &Pal) -> El {
    let own = col()
        .key(LINES)
        .role("document")
        .label("Changed lines")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .focusable(true)
        .keyboard_focus_only()
        .focus_inset(p)
        .on_key(App::changes_key)
        .on_focus_within_change(App::lines_have);
    match app.changes_shown.state.cursor_key() {
        Some(line) => own.active_descendant(line),
        None => own,
    }
}

/// What the keys do in the changes.
fn hint(p: &Pal) -> El {
    let words = "↑ ↓ line · [ ] file · shift+↑ ↓ several · enter comments";
    let words = text(words).font(style::UI_SMALL).color(p.muted).truncate();
    row()
        .key("changes-hint")
        .w_full()
        .px(12.0)
        .py(6.0)
        .child(words)
}

/// What becomes of the comments on the changes, while there are any.
fn comments(app: &App, p: &Pal) -> Option<El> {
    let count = app.notes.len() + usize::from(app.notes.writes.is_some());
    if count == 0 || app.stage != Stage::Live {
        return None;
    }
    let words = match count {
        1 => "Send the comment".to_owned(),
        count => format!("Send {count} comments"),
    };
    let send = button(words, ButtonVariant::Contrast)
        .on_press(App::send_notes)
        .build(&kit(p))
        .key("notes-send");
    let bar = row().key("notes-bar").w_full().px(12.0).py(8.0).center_y();
    let bar = bar.border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    Some(bar.child(spacer()).child(send))
}

/// The folder where the session works, as it is said everywhere.
pub fn folder(app: &App, path: &std::path::Path) -> String {
    words::folder(path, app.home_folder.as_deref())
}
