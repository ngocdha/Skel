//! The panels, under the list of sessions. This is the only place they have, and these are the only
//! ways in which what they return is drawn: nothing of it can look like a question, lie over
//! something or be pressed.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::Progress;
use skel_events::one_row;

use crate::app::App;
use crate::app::Stage;
use crate::panel::Line;
use crate::panel::Panel;
use crate::panel::State;

/// The share of the window's height that all of them have before they scroll.
const TALL: f32 = 0.45;
/// The scrolling part around them.
const ALL: &str = "panels";

pub fn all(app: &App, p: &Pal) -> Option<El> {
    if app.panels.is_empty() || app.stage != Stage::Live {
        return None;
    }
    let port = col()
        .w_full()
        .max_h(app.height.get() * TALL)
        .min_h(0.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    let own = app.panels.iter().map(|own| view(p, own));
    let own = col().w_full().py(4.0).children(own);
    Some(scroller(ALL).build::<App>(p, port, own))
}

fn view(p: &Pal, panel: &Panel) -> El {
    let name = panel.name.clone();
    let on = panel.state == State::On;
    let head = row()
        .key(format!("panel-{name}"))
        .role("button")
        .label(format!("Panel {name}"))
        .help(if on { "Switch it off" } else { "Switch it on" })
        .expanded(on)
        .w_full()
        .h(28.0)
        .px(12.0)
        .gap(4.0)
        .center_y()
        .focusable(true)
        .focus_inset(p)
        .hover(p.hover)
        .press(p.pressed)
        .child(style::arrow(p, on))
        .child(
            text(name.clone())
                .font(style::UI_MED)
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(spacer())
        .child(text("panel").font(style::UI_SMALL).color(p.muted))
        .on_key(|_: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            let page = match ev.key {
                Key::PageDown => 1,
                Key::PageUp => -1,
                _ => return false,
            };
            tx.scroll_page(ALL, page);
            true
        })
        .on_press(move |app: &mut App, tx: &mut Tx| app.switch_panel(&name, tx));
    // Accents that are stacked on a letter would else be drawn over whatever is above it.
    let mut own = col().w_full().px(16.0).gap(4.0).clip_rounded(0.0);
    if let State::Out(why) = &panel.state {
        let why = text(one_row(&format!("Switched off: {why}")))
            .key("out")
            .font(style::UI_SMALL)
            .color(p.danger)
            .wrap_anywhere()
            .max_lines(4);
        own = own.child(why.w_full()).pb(8.0);
    }
    if !panel.lines.is_empty() {
        own = own
            .children(panel.lines.iter().map(|own| line(p, own)))
            .pb(8.0);
    }
    col().w_full().child(head).child(own)
}

fn line(p: &Pal, own: &Line) -> El {
    let small = |words: &str| text(one_row(words)).font(style::UI_SMALL);
    match own {
        Line::Title(words) => small(words).color(p.text).truncate().pt(4.0),
        Line::Text(words) => small(words).color(p.muted).max_lines(4).w_full(),
        Line::Row(name, value) => row()
            .w_full()
            .gap(8.0)
            .child(small(name).color(p.muted).truncate())
            .child(spacer())
            .child(small(value).color(p.text).truncate()),
        Line::Bar(share) => {
            // As the share of the context has it, under the message box.
            let ink = match share {
                0.95.. => p.danger,
                0.85.. => p.warning,
                _ => p.accent,
            };
            let bar = Progress::new(Some(*share)).height(4.0).color(ink);
            bar.track_color(p.layer3).build(&kit(p))
        }
    }
}
