//! A question of the engine's, over the message box.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use skel_events::one_row;

use crate::app::App;
use crate::app::CARD;
use crate::app::WHY;
use crate::card::Card;
use crate::card::Choice;
use crate::card::Line;

/// The share of the window that a request takes before it scrolls.
const TALL: f32 = 0.36;

pub fn view(app: &App, p: &Pal, card: &Card, more: usize, cx: &Cx<App>) -> El {
    let id = card.ask.id;
    let settling = card.settling(app.clock);
    let title = one_row(&card.ask.title);
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(text("▲").font(style::UI).color(p.warning).a11y_hidden())
        .child(
            text(title.clone())
                .role("heading")
                .font(style::H3)
                .color(p.text),
        );
    if more > 0 {
        let after = format!("{more} more after this");
        head = head
            .child(spacer())
            .child(text(after).font(style::UI_SMALL).color(p.muted));
    }
    let rows = card.lines.iter().enumerate();
    let rows = rows.map(|(at, own)| line(p, own).key(format!("ask-{id}-{at}")));
    let port = col()
        .w_full()
        .max_h((cx.window_size().1 * TALL).max(96.0))
        .min_h(0.0)
        .radius(6.0)
        .fill(p.bg_base)
        .on_at_bottom(move |app: &mut App, whole: bool| {
            let card = app.talk.as_mut().and_then(|talk| talk.cards.front_mut());
            if let Some(card) = card.filter(|card| card.ask.id == id) {
                card.scrolled(whole);
            }
        });
    let body = col().w_full().px(10.0).py(8.0).children(rows);
    let request = scroller(format!("ask-request-{id}")).build::<App>(p, port, body);
    let answers = match card.saying {
        true => reason(app, p),
        false => choices(p, card, settling),
    };
    col()
        .key(CARD)
        .role("alertdialog")
        .label(title)
        .focusable(true)
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(style::COMPOSER_RADIUS)
        .fill(p.layer1)
        .border(1.0, p.v2.warning.border)
        .child(head)
        .child(request)
        .child(answers)
}

fn line(p: &Pal, own: &Line) -> El {
    let code = |words: &str, ink: Color| {
        // An empty line has its height all the same.
        let words = if words.is_empty() { " " } else { words };
        text(words.to_owned())
            .font(style::TOOL_CODE)
            .color(ink)
            .wrap_anywhere()
            .w_full()
            .selectable(true)
    };
    match own {
        Line::Command(words) => code(words, p.text),
        Line::File(words) => code(words, p.info).pt(4.0),
        Line::Place(words) => code(words, p.faint),
        Line::Same(words) => code(&format!("  {words}"), p.muted),
        Line::Added(words) => code(&format!("+ {words}"), p.text).fill(p.diff.add_line),
        Line::Removed(words) => code(&format!("− {words}"), p.text).fill(p.diff.del_line),
        Line::Fact { name, value, loud } => {
            let ink = if *loud { p.danger } else { p.text };
            row()
                .w_full()
                .pt(6.0)
                .gap(10.0)
                .child(
                    text(name.clone())
                        .font(style::UI)
                        .color(p.muted)
                        .min_w(72.0),
                )
                .child(
                    text(value.clone())
                        .font(if *loud { style::UI_MED } else { style::UI })
                        .color(ink)
                        .wrap_anywhere()
                        .shrink()
                        .min_w(0.0)
                        .selectable(true),
                )
        }
    }
}

fn choices(p: &Pal, card: &Card, settling: bool) -> El {
    let id = card.ask.id;
    let mut all = col().w_full().gap(2.0).role("group").label("Answers");
    for (at, choice) in card.offered().iter().enumerate() {
        let marked = at == card.at;
        let allows = matches!(choice, Choice::Yes | Choice::Lasting);
        let counts = !settling && (card.is_seen() || !allows);
        let ink = if counts { p.text } else { p.muted };
        let own = row()
            .key(format!("answer-{}", at + 1))
            .role("button")
            .label(format!("{} {}", at + 1, card.words(*choice)))
            .w_full()
            .min_h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .focusable(true)
            .focus_inset(p)
            .fill(if marked {
                p.pressed
            } else {
                Color::TRANSPARENT
            })
            .hover(p.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                // Enter and Space on a button come as keys, which the card takes itself.
                if tx.press_point().is_some() || !tx.key_repeat() {
                    app.answer(id, at, tx);
                }
            })
            .child(
                text(if marked { "›" } else { " " })
                    .font(style::UI_MED)
                    .color(p.warning)
                    .w(8.0)
                    .a11y_hidden(),
            )
            .child(
                text(format!("{}", at + 1))
                    .font(style::UI)
                    .color(p.muted)
                    .w(10.0),
            )
            .child(
                text(card.words(*choice))
                    .font(style::UI)
                    .color(ink)
                    .wrap()
                    .shrink()
                    .min_w(0.0),
            );
        all = all.child(own);
    }
    let hint = match (settling, card.is_seen()) {
        (true, _) => "answers count in a moment",
        (false, false) => "scroll to the end of the request to allow it",
        (false, true) => "↑ ↓ and enter, or a number · esc says no · ctrl+c says no and stops",
    };
    all.child(
        text(hint)
            .key("ask-hint")
            .font(style::UI_SMALL)
            .color(p.muted)
            .pt(4.0)
            .px(8.0)
            .wrap(),
    )
}

fn reason(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let field = style::field(&app.why, style::UI)
        .key(WHY)
        .label("What should Skel do instead?")
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .py(8.0)
        .radius(6.0)
        .fill(p.bg_base)
        .border(1.0, p.border)
        .wrap_anywhere()
        .color(p.text)
        .placeholder("what to do instead", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.why)
        .on_escape(back)
        .on_submit(App::refuse);
    let send = button("Say no and send this", ButtonVariant::Contrast)
        .on_press(App::refuse)
        .build(k)
        .key("why-send");
    let back = button("Back", ButtonVariant::Ghost)
        .on_press(back)
        .build(k)
        .key("why-back");
    col()
        .w_full()
        .gap(8.0)
        .child(
            text("No. What should Skel do instead?")
                .font(style::UI)
                .color(p.text),
        )
        .child(field)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(spacer())
                .child(back)
                .child(send),
        )
}

/// To the answers again. What was written stays.
fn back(app: &mut App, tx: &mut Tx) {
    if let Some(card) = app.talk.as_mut().and_then(|talk| talk.cards.front_mut()) {
        card.saying = false;
    }
    tx.focus_when_shown(CARD, false);
    tx.instant();
}
