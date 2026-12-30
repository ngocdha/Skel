//! A side chat in its tab: what it is about, what was said, and a line to ask in.

use opencode_ui::compact_comment::preview_bar;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use opencode_ui::widgets::status_row;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use skel_events::one_row;
use skel_events::printable;

use super::parts;
use super::providers;
use crate::app::ASK;
use crate::app::App;
use crate::app::Chat;
use crate::app::Line;

/// What is told of it in the row under the tabs.
pub fn about(p: &Pal, chat: &Chat) -> Vec<El> {
    let words = "Read-only. Nothing of it gets into the session, and it is gone with its tab.";
    let words = text(words).font(style::UI_SMALL).color(p.muted).truncate();
    let any = chat.lines.iter().any(|own| matches!(own, Line::Skel(_)));
    let copy = any.then(|| {
        parts::quiet_button(p, "side-copy", "Copy".into())
            .label("Copy the last answer")
            .shrink_by(0.0)
            .on_press(App::copy_ask)
    });
    let mut all = vec![words.shrink().min_w(0.0), spacer()];
    all.extend(copy);
    all
}

pub fn view(app: &App, p: &Pal, chat: &Chat, key: String) -> El {
    let width = (app.right_width() - 32.0).max(200.0);
    let mut lines = col().w_full().padding(16.0).gap(12.0);
    if !chat.about.is_empty() {
        let quoted = one_row(&chat.about.join(" "));
        let quoted = text(quoted).font(style::UI).color(p.muted);
        let quoted = quoted.wrap().max_lines(6).pl(8.0).grow(1.0);
        let quoted = quoted.shrink().min_w(0.0);
        lines = lines.child(preview_bar(p, "side-about", quoted));
    }
    for (at, own) in chat.lines.iter().enumerate() {
        let key = format!("side-{at}");
        lines = lines.child(line(p, own, width).key(key));
    }
    if !chat.writes.trim().is_empty() {
        let own = answer(p, &chat.writes, width, true);
        lines = lines.child(own.key("side-writes"));
    } else if chat.works {
        lines = lines.child(status_row(p, "side-works", "Working"));
    }
    if let Some(why) = &chat.over {
        let words = format!("The side chat ended. {}", printable(why));
        let words = text(words).font(style::UI).color(p.danger);
        lines = lines.child(words.role("status").wrap_anywhere().w_full());
    }
    let port = col()
        .key("side-lines")
        .role("log")
        .label("Side chat")
        .w_full()
        .grow(1.0)
        .min_h(0.0);
    let list = scroller(key).stick_bottom().build::<App>(p, port, lines);
    col()
        .key("side-chat")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(list)
        .child(foot(app, p, chat))
}

fn answer(p: &Pal, words: &str, width: f32, streams: bool) -> El {
    session_view::style::markdown_tinted::<App>(p, &printable(words), 0.0, streams, p.text, width)
}

fn line(p: &Pal, own: &Line, width: f32) -> El {
    let small = |words: &str, ink| {
        let words = text(printable(words)).font(style::UI_SMALL).color(ink);
        words.wrap_anywhere().w_full()
    };
    match own {
        Line::You(words) => {
            let words = text(printable(words)).font(BODY).color(p.text);
            let words = words.selectable(true).wrap_anywhere();
            let own = col().max_w(width * 0.85).px(12.0).py(8.0).radius(10.0);
            let own = own.fill(p.layer1).child(words);
            row().w_full().child(spacer()).child(own.shrink())
        }
        Line::Skel(words) => col().w_full().child(answer(p, words, width, false)),
        Line::Did(words) => small(words, p.muted).truncate(),
        Line::Failed(words) => small(words, p.danger),
    }
}

/// Where the next question is written, and before the first one the account is confirmed.
fn foot(app: &App, p: &Pal, chat: &Chat) -> El {
    let k = &kit(p);
    let own = col()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    let own = own.children(
        app.chat_confirms()
            .and_then(|own| providers::account(app, p, own)),
    );
    if chat.over.is_some() {
        return own;
    }
    let field = style::field(&app.past.ask, style::UI)
        .key(ASK)
        .label("Ask in the side chat")
        .w_full()
        .min_h(34.0)
        .px(10.0)
        .py(8.0)
        .wrap_anywhere()
        .color(p.text)
        .placeholder("Ask about it", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.past.ask)
        .on_escape(|app: &mut App, tx: &mut Tx| app.write(tx))
        .on_submit(App::send_ask);
    let port = col().w_full().max_h(140.0).min_h(0.0).radius(8.0);
    let port = port.fill(p.bg_base).border(1.0, p.border);
    let field = scroller("side-words").build::<App>(p, port, field);
    let field = col().grow(1.0).shrink().min_w(0.0).child(field);
    let does = match chat.works {
        true => button("Stop", ButtonVariant::Neutral).on_press(App::stop_ask),
        false => button("Ask", ButtonVariant::Contrast).on_press(App::send_ask),
    };
    let does = does.build(k).key("side-send");
    let line = row().w_full().gap(8.0).items_end();
    own.child(line.child(field).child(does))
}
