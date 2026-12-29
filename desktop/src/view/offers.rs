//! The list of what `/` and `@` offer, beside the message box, and the palette.

use opencode_ui::keycap;
use opencode_ui::palette::Pal;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::dialog_card;
use opencode_ui::widgets::dialog_window;
use opencode_ui::widgets::sized_modal;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::text;
use skel_events::one_row;

use super::folder;
use super::side::sign;
use crate::app::App;
use crate::app::Found;
use crate::app::Offer;
use crate::app::PALETTE;
use crate::app::found_key;
use crate::app::offer_key;
use crate::words;

/// The most of the window that the list takes.
const TALL: f32 = 0.36;

fn line(p: &Pal, key: String, label: String, marked: bool) -> El {
    row()
        .key(key)
        .role("option")
        .a11y_selected(marked)
        .label(label)
        .w_full()
        .min_h(28.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        // What is written keeps the keys, and names the marked one.
        .focusable(false)
        .fill(if marked {
            p.pressed
        } else {
            Color::TRANSPARENT
        })
        .hover(p.hover)
}

fn said(words: String, ink: Color) -> El {
    let own = text(words).font(style::UI).color(ink);
    own.truncate().shrink().min_w(0.0)
}

pub fn over_the_box(app: &App, p: &Pal, cx: &Cx<App>) -> Option<El> {
    let key = app.offers_list()?;
    let marked = app.marked();
    let mut rows = col().w_full().padding(6.0).gap(2.0);
    let all = app.offers();
    if all.is_empty() {
        let why = text(app.no_offers()).role("status").font(style::UI);
        rows = rows.child(
            row()
                .px(8.0)
                .min_h(28.0)
                .center_y()
                .child(why.color(p.muted)),
        );
    }
    for (at, own) in all.into_iter().enumerate() {
        let (first, second, caps) = match &own {
            Offer::Deed(own) => (format!("/{}", own.name), own.words.to_owned(), own.caps()),
            Offer::File(path) => {
                let path = one_row(path);
                let whole = path.strip_suffix('/').unwrap_or(&path);
                let cut = whole.rfind('/').map_or(0, |at| at + 1);
                (path[cut..].to_owned(), path[..cut].to_owned(), vec![])
            }
        };
        let label = format!("{first} {second}");
        let own = line(p, offer_key(at), label, at == marked)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                app.take_offer(at, true, tx);
                if app.dialog.is_none() && !app.popup.is_open() && app.talk.is_some() {
                    app.go_write(tx);
                }
            })
            .child(text(first).font(style::UI_MED).color(p.text).truncate())
            .child(said(second, p.muted).grow(1.0))
            .children((!caps.is_empty()).then(|| chord(p, caps)));
        rows = rows.child(own);
    }
    let port = col()
        .role("listbox")
        .label(if key == "mentions" {
            "Files"
        } else {
            "Commands"
        })
        .w_full()
        .max_h((cx.window_size().1 * TALL).max(96.0))
        .min_h(0.0);
    let list = scroller(key).build::<App>(p, port, rows);
    let own = col().key("offers").w_full().radius(style::COMPOSER_RADIUS);
    Some(own.fill(p.layer1).border(1.0, p.border_muted).child(list))
}

fn chord(p: &Pal, caps: Vec<String>) -> El {
    keycap::chord(p, caps, keycap::Size::Sm, keycap::Tone::Quiet).a11y_hidden()
}

pub fn palette(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let marked = app.palette_marked();
    let all = app.found();
    let field = style::field(&app.palette, style::UI)
        .key(PALETTE)
        .label("Find a command or a session")
        .role("combobox")
        .single_line()
        .w_full()
        .min_h(44.0)
        .py(12.0)
        .px(14.0)
        .color(p.text)
        .placeholder("Find a command or a session", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.palette)
        .on_input_change(|app: &mut App, _: &mut Tx| app.palette_at = 0)
        .on_input_key(App::palette_key)
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if !tx.key_repeat() {
                app.take_found(app.palette_marked(), tx);
            }
        });
    let field = match all.is_empty() {
        true => field,
        false => field.active_descendant(found_key(marked)),
    };
    let mut rows = col().w_full().padding(6.0).gap(2.0);
    if all.is_empty() {
        let none = text("Nothing has these words").role("status");
        let none = none.font(style::UI).color(p.muted);
        rows = rows.child(row().px(8.0).min_h(28.0).center_y().child(none));
    }
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    let mut before = "";
    for (at, own) in all.iter().enumerate() {
        let (group, name, under, said_last, end) = match own {
            Found::Session(own) => {
                let (mark, word, ink) = sign(p, own);
                let end = text(format!("{mark} {word}")).font(style::UI_SMALL);
                let end = Some(end.color(ink));
                let place = folder(app, &own.folder);
                (
                    "Open sessions",
                    one_row(&own.name),
                    place,
                    format!("{mark} {word}"),
                    end,
                )
            }
            Found::Deed(own) => {
                let caps = own.caps();
                let end = (!caps.is_empty()).then(|| chord(p, caps));
                let none = String::new;
                ("Commands", own.words.to_owned(), none(), none(), end)
            }
            Found::Saved(own) => {
                let name = super::side::asked(own);
                let ago = words::ago(own.used, now);
                let end = text(ago.clone()).font(style::UI_SMALL).color(p.muted);
                let place = folder(app, &own.folder);
                ("Saved sessions", name, place, ago, Some(end))
            }
        };
        if group != before {
            let head = text(group).font(style::UI_SMALL).color(p.faint);
            rows = rows.child(head.px(8.0).pt(if at == 0 { 2.0 } else { 8.0 }).pb(2.0));
            before = group;
        }
        let own = line(
            p,
            found_key(at),
            format!("{name} {under} {said_last}"),
            at == marked,
        )
        .on_press(move |app: &mut App, tx: &mut Tx| app.take_found(at, tx))
        .child(said(name, p.text))
        .child(said(under, p.muted).grow(1.0))
        .children(end);
        rows = rows.child(own);
    }
    let port = col()
        .role("listbox")
        .label("Commands and sessions")
        .w_full()
        .min_h(0.0)
        .shrink();
    let list = scroller("palette-list").build::<App>(p, port, rows);
    let card = dialog_card(p, DialogKind::List)
        .key("palette")
        .label("Commands and sessions")
        .modal_tx(true, App::close_palette)
        .child(field)
        .child(rune::hairline(p.border_muted).w_full())
        .child(list);
    let window = dialog_window(cx, 1.0);
    sized_modal(
        "palette",
        p,
        DialogSize::Normal,
        Fit::Anchored,
        window,
        card,
    )
}
