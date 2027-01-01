//! Small things that are drawn in more than one place.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::style;
use rune::El;
use rune::Icon;
use rune::Tx;
use rune::col;
use rune::el;
use rune::icon;
use rune::row;
use rune::text;
use rune_theme_opencode::icons;

use crate::app::App;
use crate::keys;

/// How high the row at the top of the window is.
pub const TOP: f32 = 36.0;

/// Rows one under the other, with a thin line between two of them. They take the place of `gap` and of
/// a colour behind each, so that a page of them reads as one list.
pub fn rows(p: &Pal, all: impl IntoIterator<Item = El>) -> El {
    let all = all.into_iter().enumerate().map(|(at, own)| match at {
        0 => own,
        _ => own.border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted),
    });
    col().w_full().children(all)
}

/// A row at the top of the window, which moves it. Those beside each other make one bar with a line
/// under it. One that is the `first` from the left keeps clear of the buttons that a Mac draws there.
pub fn top_row(app: &App, p: &Pal, first: bool) -> El {
    let clear = match app.inset.get() {
        inset if first && inset > 0.0 => inset + 12.0,
        _ => 12.0,
    };
    row()
        .w_full()
        .h(TOP)
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .pl(clear)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .window_drag()
}

/// Skel's logo, by the numbers of its own drawing: a ring cut in two by an axis, its halves slid
/// apart along it.
static HALVES: Icon = Icon {
    name: "skel-halves",
    view: 128.0,
    body: r#"<path d="M91.53 44.08A40 40 0 0 1 66.72 110.22M36.47 83.92A40 40 0 0 1 61.28 17.78" fill="none" stroke="currentColor" stroke-width="12" stroke-linecap="round"/>"#,
};
static AXIS: Icon = Icon {
    name: "skel-axis",
    view: 128.0,
    body: r#"<path d="M82 16L46 112" fill="none" stroke="currentColor" stroke-width="12" stroke-linecap="round"/>"#,
};
/// The same for small sizes, as in `skel-desktop-small.svg`: a thicker pen and wider gaps.
static SMALL_HALVES: Icon = Icon {
    name: "skel-small-halves",
    view: 108.0,
    body: r#"<path d="M83.78 38.29A40 40 0 0 1 60.49 100.39M24.22 69.71A40 40 0 0 1 47.51 7.61" fill="none" stroke="currentColor" stroke-width="14" stroke-linecap="round"/>"#,
};
static SMALL_AXIS: Icon = Icon {
    name: "skel-small-axis",
    view: 108.0,
    body: r#"<path d="M70.15 10.93L37.85 97.07" fill="none" stroke="currentColor" stroke-width="14" stroke-linecap="round"/>"#,
};

pub fn logo(p: &Pal, size: f32) -> El {
    let (halves, axis) = if size <= 32.0 {
        (&SMALL_HALVES, &SMALL_AXIS)
    } else {
        (&HALVES, &AXIS)
    };
    let over = icon(axis, size).color(p.accent);
    el().size(size, size)
        .a11y_hidden()
        .child(icon(halves, size).color(p.text))
        .child(over.pin(Some(0.0), Some(0.0), None, None))
}

pub fn icon_button(
    p: &Pal,
    key: &'static str,
    label: &'static str,
    glyph: &'static Icon,
    does: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .size(28.0, 28.0)
        .radius(6.0)
        .center()
        .focusable(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(does)
        .child(icon(glyph, 16.0).color(p.icon_muted))
}

/// The same in a row of text. A click on it takes the keys from nobody who writes.
pub fn small_icon(
    p: &Pal,
    key: String,
    label: String,
    glyph: &'static Icon,
    does: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .focusable(true)
        .keyboard_focus_only()
        .preserve_focus_on_press(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(does)
        .child(icon(glyph, 16.0).color(p.icon_muted))
}

/// A button in a quiet row, as small as the words beside it.
pub fn quiet_button(p: &Pal, key: &'static str, words: String) -> El {
    row()
        .key(key)
        .role("button")
        .label(words.clone())
        .h(24.0)
        .px(6.0)
        .radius(6.0)
        .center_y()
        .shrink()
        .min_w(24.0)
        .focusable(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .child(text(words).font(style::UI_SMALL).color(p.muted).truncate())
}

/// A button that says what is chosen, and opens what there is to choose from. Where there is little
/// room its words are cut.
pub fn choice_button(p: &Pal, key: &'static str, what: &str, chosen: String) -> El {
    short_choice(p, key, what, chosen).shrink().min_w(48.0)
}

/// The same for a word or two, which are always shown whole.
pub fn short_choice(p: &Pal, key: &'static str, what: &str, chosen: String) -> El {
    let words = text(chosen.clone()).font(style::UI_SMALL).color(p.muted);
    row()
        .key(key)
        .role("button")
        .label(format!("{what}: {chosen}"))
        .h(28.0)
        .px(6.0)
        .gap(4.0)
        .radius(6.0)
        .center_y()
        .focusable(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .child(words.truncate().shrink().min_w(0.0))
        .child(
            icon(&icons::CHEVRON_DOWN, 12.0)
                .color(p.icon_faint)
                .a11y_hidden(),
        )
}

pub fn side_button(p: &Pal) -> El {
    icon_button(
        p,
        "side-button",
        "Sessions",
        &icons::SIDEBAR,
        App::toggle_side,
    )
    .help_keys(keys::ALL[keys::SIDE].caps())
}

/// What opens the palette, which finds a command or a session.
pub fn search_button(p: &Pal) -> El {
    icon_button(
        p,
        "search-button",
        "Find a command, a message or a session",
        &icons::MAGNIFYING_GLASS,
        App::open_palette,
    )
    .help_keys(keys::ALL[keys::PALETTE].caps())
}

pub fn close_button(
    p: &Pal,
    key: &'static str,
    label: &'static str,
    does: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    icon_button(p, key, label, &icons::XMARK_SMALL, does)
}
