//! The chips over the words in the message box, for what was pasted, and the dialog that opens one.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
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
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::icon;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_theme_opencode::icons;

use super::parts;
use crate::app::App;
use crate::pasted::CHIP;
use crate::pasted::Chip;
use crate::pasted::Holds;

/// The widest that a chip is, in points.
const WIDEST: f32 = 260.0;

/// The chips, over what is written.
pub fn chips(app: &App, p: &Pal) -> Option<El> {
    let all = app.pasted.chips();
    if all.is_empty() {
        return None;
    }
    let own = row().key("chips").role("list").label("Pasted").w_full();
    let own = own.px(12.0).pt(10.0).gap(6.0).flex_wrap();
    Some(own.children(all.iter().map(|chip| one(p, chip))))
}

fn one(p: &Pal, chip: &Chip) -> El {
    let number = chip.number;
    let (name, about) = (chip.name(), chip.about());
    let glyph = match chip.holds {
        Holds::Text(_) => &icons::FILE_DOCUMENT,
        Holds::Picture(..) => &icons::OUTLINE_PHOTO,
    };
    let opens = row()
        .key(format!("chip-{number}"))
        .role("button")
        .label(format!("{name}: {about}. Open"))
        .help(about)
        .h(26.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .shrink()
        .min_w(0.0)
        .focusable(true)
        .focus_default(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(move |app: &mut App, tx: &mut Tx| app.open_chip(number, tx))
        .child(icon(glyph, 14.0).color(p.icon_muted).a11y_hidden())
        .child(
            text(name.clone())
                .font(style::UI_SMALL)
                .color(p.text)
                .truncate(),
        );
    let gone = parts::small_icon(
        p,
        format!("chip-drop-{number}"),
        format!("Remove: {name}"),
        &icons::XMARK_SMALL,
        move |app: &mut App, tx: &mut Tx| app.drop_chip(number, tx),
    );
    row()
        .key(format!("chip-row-{number}"))
        .role("listitem")
        .max_w(WIDEST)
        .center_y()
        .radius(6.0)
        .fill(p.layer3)
        .child(opens)
        .child(gone.help("Remove"))
}

/// Why what was pasted last is not there.
pub fn refused(app: &App, p: &Pal) -> Option<El> {
    let why = text(app.pasted.refused.clone()?).key("paste-refused");
    let why = why.role("status").font(style::UI).color(p.danger);
    Some(why.wrap().w_full().px(4.0))
}

/// A chip that is open: its text to change, or what is known of a picture.
pub fn dialog(app: &App, p: &Pal, number: u64, cx: &Cx<App>) -> Vec<El> {
    let Some(chip) = app.pasted.chip(number) else {
        return vec![];
    };
    let k = &kit(p);
    let press = |key: &'static str, words: &str, how, does: fn(&mut App, u64, &mut Tx)| {
        button(words.to_owned(), how)
            .on_press(move |app: &mut App, tx: &mut Tx| does(app, number, tx))
            .build(k)
            .key(key)
    };
    let leave = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::close_chip)
        .build(k)
        .key("chip-cancel");
    let remove = press(
        "chip-remove",
        "Remove",
        ButtonVariant::Ghost,
        App::drop_chip,
    );
    let mut foot = row().w_full().padding(16.0).gap(8.0).child(remove);
    foot = foot.child(spacer());
    let body = match &chip.holds {
        Holds::Text(_) => {
            let insert = press(
                "chip-insert",
                "Put into the message",
                ButtonVariant::Neutral,
                App::insert_chip,
            );
            let save = press("chip-save", "Save", ButtonVariant::Contrast, App::save_chip);
            foot = foot.child(leave).child(insert).child(save);
            let field = style::field(&app.pasted.edit, style::CODE)
                .key(CHIP)
                .label("Pasted text")
                .w_full()
                .min_h(160.0)
                .px(10.0)
                .py(8.0)
                .wrap_anywhere()
                .color(p.text)
                .caret(p.text, p.selection)
                .selection_style(p.field_selection)
                .on_edit(|app: &mut App| &mut app.pasted.edit);
            let most = (cx.window_size().1 * 0.5).max(160.0);
            let port = col().w_full().max_h(most).min_h(0.0).radius(6.0);
            let port = port.fill(p.bg_base).border(1.0, p.border);
            scroller("chip-text").build::<App>(p, port, field)
        }
        Holds::Picture(file, _) => {
            foot = foot.child(leave.autofocus());
            let what = format!(
                "The model gets the path of this file and opens it. The file is deleted when the \
                 session ends.\n{}",
                skel_events::printable(&file.to_string_lossy())
            );
            let what = text(what).font(BODY).color(p.muted).wrap_anywhere();
            what.w_full().selectable(true)
        }
    };
    let title = chip.name();
    let head = text(title.clone()).role("heading");
    let card = dialog_card(p, DialogKind::Form)
        .key("chip")
        .label(title)
        .modal_tx(true, App::close_chip)
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(16.0)
                .gap(10.0)
                .child(head.font(BODY_MED).color(p.text))
                .child(body),
        )
        .child(foot);
    let window = dialog_window(cx, 1.0);
    sized_modal("chip", p, DialogSize::Large, Fit::Content, window, card)
}
