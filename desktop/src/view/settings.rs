//! The settings: a few choices with a line on each, and the services. The layout is that of T3 Code's
//! settings, with what this window has.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::button;
use opencode_ui::widgets::dialog_card;
use opencode_ui::widgets::dialog_window;
use opencode_ui::widgets::sized_modal;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;

use super::home::quiet;
use super::parts;
use super::prompts;
use super::providers;
use super::shortcuts;
use crate::app::App;
use crate::app::Tab;
use crate::keys::shortcut;
use crate::prefs::Look;
use crate::prefs::WIDTHS;

/// The width from which the names of the pages stand beside them.
const BESIDE: f32 = 640.0;
/// How round the corners of a `dialog_card` are.
const ROUND: f32 = 12.0;

pub fn view(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let window = dialog_window(cx, 1.0);
    let beside = window[0] >= BESIDE;
    let names = Tab::ALL.iter().map(|own| name(app, p, *own, beside));
    let names = match beside {
        true => col()
            .w(150.0)
            .h_full()
            .padding(8.0)
            .gap(2.0)
            .fill(p.bg_deep)
            // The card clips to a rectangle, so this has to have its corners.
            .corners([ROUND, 0.0, 0.0, ROUND])
            .children(names),
        false => row().w_full().px(8.0).pt(8.0).gap(2.0).children(names),
    };
    let names = names
        .key("settings-names")
        .role("tablist")
        .label("Settings");
    let head = row()
        .w_full()
        .h(style::HEADER_H)
        .px(16.0)
        .center_y()
        .child(
            text(app.tab.name())
                .key("settings-title")
                .role("heading")
                .font(BODY_MED)
                .color(p.text),
        )
        .child(spacer())
        .child(parts::close_button(
            p,
            "settings-close",
            "Close the settings",
            App::close_settings,
        ));
    let page = match app.tab {
        Tab::General => general(app, p),
        Tab::Keys => shortcuts::page(app, p),
        Tab::Prompts => prompts::page(app, p),
        Tab::Providers => providers::page(app, p),
        Tab::Archived => super::tidy::archived(app, p),
        Tab::Usage => super::past::usage(app, p),
        Tab::About => about(app, p),
    };
    let port = col().w_full().grow(1.0).min_h(0.0);
    let page = col().w_full().px(16.0).pb(20.0).child(page);
    let page = scroller(app.tab.name()).build::<App>(p, port, page);
    let page = col()
        .key("settings-page")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .child(head)
        .child(page);
    let all = match beside {
        true => row().w_full().h_full().min_h(0.0),
        false => col().w_full().h_full().min_h(0.0),
    };
    let card = dialog_card(p, DialogKind::List)
        .key("settings")
        .label("Settings")
        .clip_soft(0.0)
        .modal_tx(true, App::close_settings)
        .child(all.child(names).child(page));
    sized_modal("settings", p, DialogSize::Large, Fit::Fixed, window, card)
}

fn name(app: &App, p: &Pal, own: Tab, beside: bool) -> El {
    let here = app.tab == own;
    let tab = row()
        .key(format!("settings-{}", own.name()))
        .role("tab")
        .a11y_selected(here)
        .label(own.name())
        .px(10.0)
        .h(30.0)
        .center_y()
        .radius(6.0)
        .focusable(true)
        .focus_inset(p)
        .fill(if here { p.pressed } else { Color::TRANSPARENT })
        .hover(p.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.open_settings(own, tx))
        .child(text(own.name()).font(style::UI).color(p.text));
    if beside { tab.w_full() } else { tab }
}

/// One choice: what it is called, what it does, and where it is made. In a narrow window that is below.
pub fn choice(app: &App, p: &Pal, name: &'static str, what: &str, own: El) -> El {
    let words = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(name).font(BODY_MED).color(p.text))
        .child(quiet(p, what));
    let all = match app.width.get() >= BESIDE {
        true => row().gap(16.0).center_y(),
        false => col().gap(8.0),
    };
    all.key(format!("choice-{name}"))
        .role("group")
        .label(name)
        .w_full()
        .px(12.0)
        .py(10.0)
        .radius(8.0)
        .fill(p.layer1)
        .child(words)
        .child(own)
}

fn pick(
    p: &Pal,
    key: &'static str,
    words: &[&str],
    at: usize,
    does: impl Fn(&mut App, usize, &mut Tx) + Clone + 'static,
) -> El {
    let own = SegmentedControl::new(words, Some(at)).on_pick(does);
    row().child(own.build(&kit(p)).key(key))
}

fn general(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let looks = Look::ALL.map(Look::name);
    let look = Look::ALL.iter().position(|own| *own == app.prefs.look);
    let look = pick(p, "set-look", &looks, look.unwrap_or(0), |app, at, tx| {
        app.set_look(Look::ALL[at.min(2)], tx);
    });
    let minimal = pick(
        p,
        "set-minimal",
        &["Default", "Minimal"],
        usize::from(app.prefs.minimal),
        |app, at, tx| app.set_minimal(at == 1, tx),
    );
    let step =
        |key: &'static str, words: &'static str, name: &'static str, larger: Option<bool>| {
            button(words, ButtonVariant::Neutral)
                .on_press(move |app: &mut App, tx: &mut Tx| app.zoom(larger, tx))
                .build(k)
                .key(key)
                .label(name)
        };
    let size = row()
        .gap(6.0)
        .center_y()
        .child(step("set-smaller", "−", "Smaller", Some(false)))
        .child(
            text(format!("{}%", app.prefs.zoom))
                .key("set-size")
                .font(BODY)
                .color(p.text),
        )
        .child(step("set-larger", "+", "Larger", Some(true)))
        .child(step("set-normal", "Normal", "Normal size", None));
    let steps = pick(
        p,
        "set-steps",
        &["Folded", "Shown"],
        usize::from(app.prefs.steps),
        |app, at, tx| app.set_steps(at == 1, tx),
    );
    let apart = pick(
        p,
        "set-apart",
        &["This folder", "New worktree"],
        usize::from(app.prefs.apart),
        |app, at, tx| app.set_apart(at == 1, tx),
    );
    let wrap = pick(
        p,
        "set-wrap",
        &["Scroll", "Wrap"],
        usize::from(app.prefs.wrap),
        |app, at, tx| app.set_wrap(at == 1, tx),
    );
    let spelling = pick(
        p,
        "set-spelling",
        &["Off", "On"],
        usize::from(app.prefs.spelling),
        |app, at, tx| app.set_spelling(at == 1, tx),
    );
    let follow = pick(
        p,
        "set-follow-up",
        &["Queue", "Send now"],
        usize::from(app.prefs.cuts),
        |app, at, tx| app.set_cuts(at == 1, tx),
    );
    let widths = WIDTHS.map(|(_, name)| name);
    let width = WIDTHS.iter().position(|(own, _)| *own == app.prefs.width);
    let width = pick(
        p,
        "set-width",
        &widths,
        width.unwrap_or(1),
        |app, at, tx| {
            app.set_width(WIDTHS[at.min(2)].0, tx);
        },
    );
    let font = app.prefs.font.clone();
    let font = font.unwrap_or_else(|| "Default".into());
    let font = parts::choice_button(p, "set-font", "Code font", font)
        .expanded(app.popup.open_at("set-font"))
        .menu_button("set-font", App::pick_font);
    let keys = button("Show", ButtonVariant::Neutral)
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.close_settings(tx);
            app.ask_keys(tx);
        })
        .build(k)
        .key("set-keys");
    let prune = "skel sessions prune";
    let copied = match session_view::copied::is_copied(app, "set-prune") {
        true => "Copied",
        false => "Copy the command",
    };
    let prune = button(copied, ButtonVariant::Neutral)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(prune);
            session_view::copied::mark_copied(app, "set-prune", tx);
        })
        .build(k)
        .key("set-prune");
    let all = [
        choice(
            app,
            p,
            "Theme",
            "Light, dark, or the same as your system.",
            look,
        ),
        choice(
            app,
            p,
            "Style",
            "Minimal uses colour only for what is done, waiting or failed, and has no moving \
             light while Skel works.",
            minimal,
        ),
        choice(app, p, "Size", "Scales the whole window.", size),
        choice(
            app,
            p,
            "Text width",
            "The maximum width of a session's text.",
            width,
        ),
        choice(
            app,
            p,
            "Code font",
            "Any monospaced font installed on this system.",
            font,
        ),
        choice(
            app,
            p,
            "Messages sent while Skel answers",
            &format!(
                "Queue them until the answer is finished, or send them now, which may cut it \
                 off. {} does the opposite.",
                shortcut!("enter")
            ),
            follow,
        ),
        choice(
            app,
            p,
            "Steps",
            "Show each step of a turn, or fold them into one row.",
            steps,
        ),
        choice(
            app,
            p,
            "Long lines of code",
            "How answers show long lines. A button on each block switches it.",
            wrap,
        ),
        choice(
            app,
            p,
            "Check spelling",
            "Marks words in the message box that aren't in your system's dictionary.",
            spelling,
        ),
        choice(
            app,
            p,
            "New sessions use",
            "A new worktree is a separate folder and branch, starting from the last commit, so \
             that several sessions can work on one project.",
            apart,
        ),
        choice(
            app,
            p,
            "Old worktrees",
            "Worktrees stay until you remove them. skel sessions prune lists those that nothing \
             needs, and deletes them only with --apply.",
            prune,
        ),
        choice(app, p, "Keys", "Show the keyboard shortcuts.", keys),
    ];
    col().w_full().gap(8.0).children(all)
}

fn about(app: &App, p: &Pal) -> El {
    let fact = |name: &'static str, words: String| {
        let words = text(words).font(BODY).color(p.text).wrap_anywhere();
        row()
            .w_full()
            .gap(12.0)
            .child(text(name).font(BODY).color(p.muted).w(72.0))
            .child(words.selectable(true).shrink().min_w(0.0))
    };
    let engine = match &app.program {
        Ok(own) => own.path().display().to_string(),
        Err(why) => why.clone(),
    };
    col()
        .w_full()
        .gap(10.0)
        .child(fact("Version", env!("CARGO_PKG_VERSION").into()))
        .child(fact("Engine", skel_events::printable(&engine)))
        .child(quiet(
            p,
            "Permissions, limits and notifications are set in the files of the Skel home, which \
             is ~/.skel unless SKEL_HOME names another folder.",
        ))
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
