//! How the window is drawn: the sessions at the left, one session in the middle, and at the right
//! its changes and what else is asked for. In a narrow window the sides lie over the middle.

pub mod answers;
pub mod card;
mod changes;
mod commit;
mod dialog;
pub mod footer;
mod home;
mod keys;
mod light;
mod news;
mod offers;
mod overview;
mod panel;
pub mod parts;
mod past;
mod pasted;
mod prompts;
mod providers;
pub mod rail;
pub mod right;
mod settings;
mod shortcuts;
mod side;
mod tidy;
mod tree;

pub use pasted::chips;
mod side_chat;

pub use past::under as rewind_under;
#[cfg(test)]
pub use side::FIRMER;
#[cfg(test)]
pub use side::coat;

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::palette::pal;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;

use crate::app::App;
use crate::app::SIDE;
use crate::app::Stage;
use crate::keys::ALL;
use crate::keys::CHANGES as CHANGES_KEY;
use crate::theme;
use crate::words;

/// The width that is left for the session.
pub fn middle(app: &App) -> f32 {
    let width = app.width.get();
    if !app.wide() {
        return width;
    }
    let side = if app.side_open() { SIDE } else { 0.0 };
    let room = width - side;
    // Under the right side it stays as wide as it is beside it, and so does what is read there.
    match app.changes {
        true => room * (1.0 - app.right_share().0),
        false => room,
    }
}

pub fn root(app: &App, cx: &mut Cx<App>) -> El {
    // The window's size is in the points that are left at the size it is drawn at, here and below.
    let scale = cx.env().scale;
    let system = cx.system_text_scale();
    let zoom = app.fit.at(app.prefs.zoom, system, cx.window_size(), scale);
    cx.zoom(zoom);
    if !cx.is_maximized() && !cx.is_full_screen() {
        app.sized.set(app.fit.window());
    }
    // The system's buttons stay in the middle of the top row at every size.
    cx.titlebar_height(parts::TOP * zoom);
    app.inset.set(cx.chrome_insets().leading);
    // Enter presses the button that has the focus, and nothing else.
    cx.press_on_return();
    opencode_ui::scroller::set_device_scale(scale);
    opencode_ui::keycap::set_scale(scale);
    let more = cx.system_increased_contrast();
    opencode_ui::themes::set_raised_contrast(more);
    opencode_ui::themes::set_active(theme::named(app.prefs.minimal, more));
    // What the person wrote is shown as they wrote it.
    opencode_ui::readability::set_user_markdown(false);
    app.width.set(cx.window_size().0);
    app.height.set(cx.window_size().1);
    style::set_narrow(!app.wide());
    style::set_content_w(app.prefs.width.content());
    let p = &pal(app.dark(cx.system_dark()));
    let main = match &app.stage {
        Stage::Home => home::form(app, p, cx),
        Stage::Opening => home::opening(app, p),
        Stage::Live | Stage::Over { .. } => session(app, p, cx),
    };
    let mut across = row().key("window").w_full().h_full().min_h(0.0);
    let narrow = !app.wide();
    let list = app.side_open();
    let glass = list && !narrow && app.has_glass(cx);
    if list && !narrow {
        across = across.child(side::list(app, p, glass).w(SIDE));
    }
    let mut main = main.w(middle(app)).h_full();
    if glass {
        // Nothing lies under all of it then.
        main = main.fill(p.bg_base);
    }
    // No key goes to what is covered.
    if app.over() || narrow && list {
        main = main.inert();
    }
    across = across.child(main);
    if app.changes {
        across = across.children((!app.over()).then(|| right::divider(app, p)));
        // It is the same element wherever it lies, so that it keeps its keys and its place.
        let mut right = right::view(app, p).w(app.right_width());
        if app.over() {
            let left = app.width.get() - app.right_width();
            right = right.pin(Some(left), Some(0.0), None, Some(0.0));
            right = right.paint_order(2).on_escape(App::step_back);
        }
        if narrow && list {
            right = right.inert();
        }
        across = across.child(right);
    }
    let mut all = col()
        .key("zoom")
        .w_full()
        .h_full()
        .fill(if glass { Color::TRANSPARENT } else { p.bg_base })
        .on_layout_tx(|app: &mut App, _, tx| app.laid_out(tx))
        .child(across);
    if narrow && list {
        all = all.child(side::over(app, p));
    }
    all.children(news::view(app, p, cx))
        .children(answers::beside_selection(app, p, cx))
        .children(session_view::overlays(app, p, cx))
        .children(dialog::view(app, p, cx))
        .children(crate::toast::view(app, p))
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
        return home::failed(app, p, why.unwrap_or("The engine gave no reason."));
    };
    let id = talk.feed.name().to_owned();
    let timeline = match talk.feed.is_empty() && !talk.running() {
        true => home::welcome(app, p, talk),
        false => {
            session_view::diagram::prepare(app);
            let t = Some(talk.feed.transcript());
            let own = session_view::timeline_area(app, p, &id, t, vec![], None);
            let place = col().key(rail::PLACE).w_full().grow(1.0).min_h(0.0);
            place.child(own).children(rail::over(app, p))
        }
    };
    let width = session_view::style::dock_w();
    let mut foot = col().key("foot").w_full().max_w(width).px(12.0).gap(6.0);
    foot = foot.children(footer::retrying(app, p, talk));
    foot = foot.children(footer::reading(p, talk));
    foot = foot.children(footer::runs(app, p));
    foot = foot.children(footer::waiting(app, p, talk));
    if app.stage == Stage::Live && talk.front().is_none() {
        foot = foot.children(tidy::guessed(app, p));
    }
    foot = foot.children(pasted::refused(app, p));
    foot = foot.children(answers::over_the_box(app, p, cx));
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
            foot.child(own).child(light::composer(app, p))
        }
        _ => foot.child(light::composer(app, p)),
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
    let count = talk.changed();
    let first = !app.side_open() || !app.wide();
    let mut bar = parts::top_row(app, p, first).key("header");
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
        // A new name comes in over the old one.
        row()
            .key("title")
            .role("heading")
            .shrink()
            .min_w(0.0)
            .child(
                session_view::title::title(&app.knobs, "name", app.called(), style::UI_MED, p.text)
                    .shrink()
                    .min_w(0.0),
            ),
    );
    bar = bar.child(spacer());
    bar = bar.children(side::needed(app, p));
    bar = bar.children(opencode_feature_find::bar(app, p));
    if count > 0 {
        let word = if count == 1 { "file" } else { "files" };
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

/// The folder where the session works, as it is said everywhere.
pub fn folder(app: &App, path: &std::path::Path) -> String {
    words::folder(path, app.home_folder.as_deref())
}
