//! The page of the settings that has the window's keys, each of which can be another one.

use opencode_ui::keycap;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;

use super::home::quiet;
use crate::app::App;
use crate::keys::ALL;
use crate::keys::Shortcut;

pub fn page(app: &App, p: &Pal) -> El {
    let what = "Press Change, and then the new keys. Esc leaves them as they are. Keys that something \
                else has are not taken.";
    let any = ALL.iter().any(Shortcut::is_chosen);
    let reset = any.then(|| {
        let own = button("Reset all", ButtonVariant::Neutral)
            .on_press(|app: &mut App, tx: &mut Tx| app.reset_keys(None, tx))
            .build(&kit(p))
            .key("keys-reset");
        row().w_full().child(spacer()).child(own)
    });
    let all = ALL.iter().enumerate();
    let all = all.map(|(at, own)| one(app, p, at, own));
    let page = col().w_full().gap(4.0).child(quiet(p, what).pb(6.0));
    page.children(reset).children(all)
}

fn one(app: &App, p: &Pal, at: usize, own: &Shortcut) -> El {
    let k = &kit(p);
    let asks = app.asks_key == Some(at);
    let words = if asks { "Press the keys" } else { "Change" };
    let how = match asks {
        true => ButtonVariant::Contrast,
        false => ButtonVariant::Neutral,
    };
    let change = button(words, how)
        .on_press(move |app: &mut App, tx: &mut Tx| app.ask_key(at, tx))
        .build(k)
        .key(format!("key-change-{at}"))
        .label(format!("{words}: {}, now {}", own.name, own.written()));
    let reset = own.is_chosen().then(|| {
        button("Reset", ButtonVariant::Ghost)
            .on_press(move |app: &mut App, tx: &mut Tx| app.reset_keys(Some(at), tx))
            .build(k)
            .key(format!("key-reset-{at}"))
            .label(format!("Reset: {}", own.name))
    });
    let caps = keycap::chord(p, own.caps(), keycap::Size::Sm, keycap::Tone::Quiet);
    let line = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text(own.name).font(BODY).color(p.text))
        .child(spacer())
        .child(caps)
        .children(reset)
        .child(change);
    let why = app.no_key.as_ref().filter(|(of, _)| *of == at);
    let why = why.map(|(_, why)| {
        let why = text(why.clone()).key("key-refused").role("status");
        why.font(BODY).color(p.danger).wrap()
    });
    let all = col().key(format!("key-{at}")).role("group").label(own.name);
    let all = all.w_full().px(12.0).py(6.0).gap(4.0).radius(8.0);
    all.fill(p.layer1).child(line).children(why)
}
