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
use skel_events::window::Model;

use super::folder;
use super::side::mark;
use super::side::sign;
use crate::app::App;
use crate::app::FOLDERS;
use crate::app::Found;
use crate::app::Known;
use crate::app::MODELS;
use crate::app::Offer;
use crate::app::PALETTE;
use crate::app::Pick;
use crate::app::Tab;
use crate::app::asked;
use crate::app::found_key;
use crate::app::offer_key;
use crate::keys::ALL;
use crate::keys::PALETTE as PALETTE_KEY;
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
            Offer::Prompt(name, words) => (format!("/{name}"), words.clone(), vec![]),
            Offer::Skill(name, says) => (
                format!("/{name}"),
                format!("Skill: {}", one_row(says)),
                vec![],
            ),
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

/// Where the model of a new session is chosen.
pub fn models(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let groups = app.picks();
    let count: usize = groups.iter().map(|own| own.picks.len()).sum();
    let marked = app.palette_at.min(count.saturating_sub(1));
    let field = style::field(&app.palette, style::UI)
        .key(MODELS)
        .label("Find a model")
        .role("combobox")
        .single_line()
        .w_full()
        .min_h(44.0)
        .py(12.0)
        .px(14.0)
        .color(p.text)
        .placeholder("Find a model by its name or provider", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.palette)
        .on_input_change(|app: &mut App, _: &mut Tx| app.palette_at = 0)
        .on_input_key(App::models_key)
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if !tx.key_repeat() {
                app.take_pick(app.palette_at, tx);
            }
        });
    let field = match count {
        0 => field,
        _ => field.active_descendant(found_key(marked)),
    };
    let mut rows = col().w_full().padding(6.0).gap(2.0);
    if count == 0 {
        let none = text("No model has these words").role("status");
        let none = none.font(style::UI).color(p.muted);
        rows = rows.child(row().px(8.0).min_h(28.0).center_y().child(none));
    }
    let now = app.chosen_model();
    let mut at = 0;
    for (nth, group) in groups.iter().enumerate() {
        let head = text(one_row(&group.name)).font(style::UI_SMALL);
        let head = head.key(format!("group-{nth}")).color(p.faint);
        rows = rows.child(head.px(8.0).pt(if nth == 0 { 2.0 } else { 8.0 }).pb(2.0));
        for own in &group.picks {
            rows = rows.child(pick(app, p, own, at, at == marked, now.as_ref()));
            at += 1;
        }
        if group.more > 0 {
            let more = format!("{} more. Write a part of the name to find one.", group.more);
            let more = text(more).font(style::UI_SMALL).color(p.muted);
            rows = rows.child(more.key(format!("more-{nth}")).px(8.0).py(4.0));
        }
    }
    let port = col()
        .role("listbox")
        .label("Models")
        .w_full()
        .min_h(0.0)
        .shrink();
    let list = scroller("models-list").build::<App>(p, port, rows);
    let settings = super::parts::quiet_button(p, "models-providers", "Providers".into())
        .on_press(|app: &mut App, tx: &mut Tx| app.open_settings(Tab::Providers, tx));
    let foot = row()
        .w_full()
        .px(8.0)
        .py(6.0)
        .center_y()
        .child(settings)
        .child(rune::spacer())
        .child(
            text("A session keeps its model.")
                .font(style::UI_SMALL)
                .color(p.muted),
        );
    let card = dialog_card(p, DialogKind::List)
        .key("models")
        .label("Choose a model")
        .modal_tx(true, App::close_models)
        .child(field)
        .child(rune::hairline(p.border_muted).w_full())
        .child(list)
        .child(rune::hairline(p.border_muted).w_full())
        .child(foot);
    let window = dialog_window(cx, 1.0);
    sized_modal("models", p, DialogSize::Normal, Fit::Anchored, window, card)
}

fn pick(app: &App, p: &Pal, own: &Pick, at: usize, marked: bool, now: Option<&Model>) -> El {
    let (profile, name, under, id) = match own {
        Pick::Model { profile, model } => {
            let mut under = match model.name == model.id {
                true => profile.clone(),
                false => model.id.clone(),
            };
            if let Some(context) = model.context.and_then(|own| u64::try_from(own).ok()) {
                under.push_str(&format!(" · {}", words::tokens(context)));
            }
            (
                profile,
                one_row(&model.name),
                one_row(&under),
                Some(&model.id),
            )
        }
        Pick::Setup { profile, why } => {
            let whose = format!("to use {}", one_row(profile));
            (profile, (*why).to_owned(), whose, None)
        }
        Pick::Named { profile, id } => {
            let name = format!("Use {}", one_row(id));
            (profile, name, format!("with {}", one_row(profile)), None)
        }
    };
    let chosen =
        app.form.profile.as_ref() == Some(profile) && id.is_some() && now.map(|own| &own.id) == id;
    let label = format!("{name} {under}{}", if chosen { ", chosen" } else { "" });
    let mark = chosen.then(|| text("✓").font(style::UI).color(p.accent).a11y_hidden());
    let own = line(p, found_key(at), label, marked)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .on_press(move |app: &mut App, tx: &mut Tx| app.take_pick(at, tx))
        .child(said(name, p.text))
        .child(said(under, p.muted).grow(1.0))
        .children(mark);
    let star = id.map(|id| {
        let on = app.is_starred(profile, id);
        let (of, model) = (profile.clone(), id.clone());
        let word = if on { "Remove the star" } else { "Star" };
        row()
            .key(format!("star-{profile}-{id}"))
            .role("button")
            .label(format!("{word}, {id}"))
            .help(word)
            .size(28.0, 28.0)
            .center()
            .radius(6.0)
            .focusable(false)
            .hover(p.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| app.star(&of, &model, tx))
            .child(
                text(if on { "★" } else { "☆" })
                    .font(style::UI)
                    .color(if on { p.warning } else { p.faint })
                    .a11y_hidden(),
            )
    });
    let all = row().key(format!("pick-{at}")).w_full().gap(2.0).center_y();
    all.child(own).children(star)
}

/// Where the folder of a new session is chosen.
pub fn folders(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let last = app.places.len();
    let marked = app.palette_at.min(last);
    let words = "Find a folder, or write a path from ~ or /";
    let field = style::field(&app.palette, style::UI)
        .key(FOLDERS)
        .label("Folder")
        .role("combobox")
        .single_line()
        .w_full()
        .min_h(44.0)
        .py(12.0)
        .px(14.0)
        .color(p.text)
        .placeholder(words, p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .active_descendant(found_key(marked))
        .on_edit(|app: &mut App| &mut app.palette)
        .on_input_change(|app: &mut App, _: &mut Tx| app.find_places())
        .on_input_key(App::folders_key)
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if !tx.key_repeat() {
                app.take_place(app.palette_at.min(app.places.len()), tx);
            }
        });
    let mut rows = col().w_full().padding(6.0).gap(2.0);
    let head = match app.places.first() {
        Some(own) if own.used => Some("Used before"),
        Some(_) => Some("Folders"),
        None if app.palette.text.trim().is_empty() => None,
        None => Some("No folder fits"),
    };
    rows = rows.children(head.map(|words| {
        let head = text(words).key("folders-head").font(style::UI_SMALL);
        head.color(p.faint).px(8.0).pt(2.0).pb(2.0)
    }));
    for (at, own) in app.places.iter().enumerate() {
        let name = one_row(&words::name(&own.path));
        let whole = one_row(&folder(app, &own.path));
        let own = line(p, found_key(at), format!("{name} {whole}"), at == marked)
            .on_press(move |app: &mut App, tx: &mut Tx| app.take_place(at, tx))
            .child(text(name).font(style::UI_MED).color(p.text).truncate())
            .child(said(whole, p.muted).grow(1.0));
        rows = rows.child(own);
    }
    let browse = "Browse…";
    let own = line(p, found_key(last), browse.into(), marked == last)
        .on_press(App::browse)
        .child(said(browse.into(), p.text));
    rows = rows.child(own);
    rows = rows.children(app.no_browse.as_ref().map(|why| {
        let why = text(format!(
            "The system's dialog did not come: {}",
            one_row(why)
        ));
        let why = why.key("no-browse").role("status").font(style::UI_SMALL);
        why.color(p.danger).wrap().px(8.0)
    }));
    let port = col()
        .role("listbox")
        .label("Folders")
        .w_full()
        .min_h(0.0)
        .shrink();
    let list = scroller("folders-list").build::<App>(p, port, rows);
    let hint = text("tab goes into a folder · enter takes it")
        .font(style::UI_SMALL)
        .color(p.muted);
    let card = dialog_card(p, DialogKind::List)
        .key("folders")
        .label("Choose a folder")
        .modal_tx(true, App::close_folders)
        .child(field)
        .child(rune::hairline(p.border_muted).w_full())
        .child(list)
        .child(rune::hairline(p.border_muted).w_full())
        .child(row().w_full().px(14.0).py(8.0).child(hint));
    let window = dialog_window(cx, 1.0);
    sized_modal(
        "folders",
        p,
        DialogSize::Normal,
        Fit::Anchored,
        window,
        card,
    )
}

pub fn palette(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let marked = app.palette_marked();
    let all = app.found();
    let field = style::field(&app.palette, style::UI)
        .key(PALETTE)
        .label("Find a command, a message or a session")
        .role("combobox")
        .single_line()
        .w_full()
        .min_h(44.0)
        .py(12.0)
        .px(14.0)
        .color(p.text)
        .placeholder("Find a command, a message or a session", p.faint)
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
    if all.is_empty() && app.said_in().is_none() {
        let none = text("Nothing has these words").role("status");
        let none = none.font(style::UI).color(p.muted);
        rows = rows.child(row().px(8.0).min_h(28.0).center_y().child(none));
    }
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    let mut before = "";
    for (at, own) in all.iter().enumerate() {
        let (group, name, under, said_last, end) = match own {
            Found::Session(own) => {
                let (_, word, _) = sign(p, own);
                let place = folder(app, &own.folder);
                (
                    "Open sessions",
                    one_row(&own.name),
                    place,
                    word.to_owned(),
                    mark(p, own),
                )
            }
            Found::Message(own) => {
                let what = match (own.own, own.marked) {
                    (true, true) => "Bookmarked",
                    (true, false) => "",
                    (false, _) => "Bookmarked answer",
                };
                let end = text(what).font(style::UI_SMALL).color(p.muted);
                let none = String::new();
                let group = "Messages in this session";
                (group, own.words.clone(), none, what.to_owned(), Some(end))
            }
            Found::Deed(own) => {
                let caps = own.caps();
                let end = (!caps.is_empty()).then(|| chord(p, caps));
                let none = String::new;
                ("Commands", own.words.to_owned(), none(), none(), end)
            }
            Found::Saved(own) => {
                let name = asked(own);
                let ago = words::ago(own.used, now);
                let end = text(ago.clone()).font(style::UI_SMALL).color(p.muted);
                let place = folder(app, &own.folder);
                ("Saved sessions", name, place, ago, Some(end))
            }
            Found::Search(words) => {
                let name = format!("Search what was said for “{}”", one_row(words));
                let none = String::new;
                ("In every session", name, none(), none(), None)
            }
            Found::Said(own, around) => {
                let ago = words::ago(own.used, now);
                let end = text(ago.clone()).font(style::UI_SMALL).color(p.muted);
                (
                    "They say it",
                    one_row(around.trim()),
                    asked(own),
                    ago,
                    Some(end),
                )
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
    let said_so = match app.said_in() {
        Some(Known::Asked) => Some("Looking through the sessions".to_owned()),
        Some(Known::Failed(why)) => Some(skel_events::printable(why)),
        Some(Known::Is(own)) if own.sessions.is_empty() && own.cut => {
            Some("The search took too long. More words can find fewer.".into())
        }
        Some(Known::Is(own)) if own.sessions.is_empty() => {
            Some("No saved session says that".into())
        }
        Some(Known::Is(own)) if own.cut => Some("There can be more than these".into()),
        _ => None,
    };
    rows = rows.children(said_so.map(|own| {
        let own = text(own).key("said-in").role("status").font(style::UI);
        row()
            .px(8.0)
            .min_h(28.0)
            .center_y()
            .child(own.color(p.muted))
    }));
    let port = col()
        .role("listbox")
        .label("Commands and sessions")
        .w_full()
        .min_h(0.0)
        .shrink();
    let list = scroller("palette-list").build::<App>(p, port, rows);
    // The keys that work now, and no others.
    let closes = ALL[PALETTE_KEY].written();
    let hint = match (all.is_empty(), app.palette.text.is_empty()) {
        (true, _) => format!("esc or {closes} closes"),
        (_, true) => {
            format!("write to find more · ↑ ↓ mark · enter does it · esc or {closes} closes")
        }
        _ => format!("↑ ↓ mark · enter does it · esc or {closes} closes"),
    };
    let hint = text(hint).key("palette-hint").font(style::UI_SMALL);
    let hint = hint.color(p.muted).truncate();
    let card = dialog_card(p, DialogKind::List)
        .key("palette")
        .label("Commands and sessions")
        .modal_tx(true, App::close_palette)
        .child(field)
        .child(rune::hairline(p.border_muted).w_full())
        .child(list)
        .child(rune::hairline(p.border_muted).w_full())
        .child(row().w_full().px(14.0).py(8.0).child(hint));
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
