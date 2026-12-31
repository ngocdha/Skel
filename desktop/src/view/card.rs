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
use skel_events::Subject;
use skel_events::one_row;
use skel_events::printable;
use skel_events::window::Run;

use super::answers;
use crate::app::App;
use crate::app::CARD;
use crate::app::WHY;
use crate::app::request_key;
use crate::card::Card;
use crate::card::Choice;
use crate::card::Line;
use crate::card::sandboxed;

/// The share of the window that a request takes before it scrolls.
const TALL: f32 = 0.36;
/// The points that the rest of a question takes, with four answers. A low window keeps them for it.
const REST: f32 = 288.0;

pub fn view(app: &App, p: &Pal, run: &Run, card: &Card, more: usize, cx: &Cx<App>) -> El {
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
    if let Some(long) = app.asked_for() {
        let long = text(format!("waiting {long}")).key("ask-waits");
        head = head.child(long.font(style::UI_SMALL).color(p.muted));
    }
    if more > 0 {
        let after = format!("{more} more after this");
        head = head
            .child(spacer())
            .child(text(after).font(style::UI_SMALL).color(p.muted));
    }
    let rows = card.lines.iter().enumerate();
    let rows = rows.map(|(at, own)| line(p, at + 1, own).key(format!("ask-{id}-{at}")));
    let down = cx.window_size().1;
    // A comment that is being written over the message box takes its room from the request.
    let most = (down * TALL).min(down - REST) - answers::beside_a_question(app);
    let of = run.clone();
    let port = col()
        .w_full()
        .max_h(most.max(96.0))
        .min_h(0.0)
        .radius(6.0)
        .fill(p.bg_base)
        .on_at_bottom(move |app: &mut App, whole: bool| {
            // What lies under something else is seen by nobody.
            let whole = whole && !app.covered();
            if !app.is_run(&of) {
                return;
            }
            let card = app.talk.as_mut().and_then(|talk| talk.cards.front_mut());
            if let Some(card) = card.filter(|card| card.ask.id == id) {
                card.scrolled(whole);
            }
        });
    let session = app.talk.as_ref().map(|talk| &talk.session);
    let place = session.and_then(|own| sandboxed(&card.ask, own));
    // It is a part of the request, so it is seen at once and takes no room from the answers.
    let place = place.map(|words| {
        let words = text(words).key("ask-sandbox").font(style::UI_SMALL);
        // Without any sandbox a yes takes a guard away, as one does that lets a command out of it.
        let bare = session.is_some_and(|own| own.sandbox == "danger-full-access");
        let ink = if bare { p.danger } else { p.muted };
        words.color(ink).wrap().w_full().pb(4.0)
    });
    let body = col().w_full().px(10.0).py(8.0).children(place);
    let body = body.children(rows);
    let request = scroller(request_key(run, id)).build::<App>(p, port, body);
    let answers = match card.saying {
        true => reason(app, p),
        false => choices(p, run, card, settling),
    };
    let head = head.child(copy(app, p, card));
    let answers = answers.child(hint(app, p, card, settling));
    // The number is in the key of what is around it, and the run that counts it, so that a press on
    // one question is over when the next one takes its place, or another session.
    let unsent = card.unsent.then(|| {
        let words = "Couldn't send your answer: this session's engine no longer responds. \
                     Nothing was approved.";
        let words = text(words).key("ask-unsent").role("alert").font(style::UI);
        words.color(p.danger).wrap().w_full()
    });
    let own = col()
        .key(CARD)
        .role("alertdialog")
        .label(title)
        .focusable(true)
        .focus_default(p)
        .on_focus_change(|app: &mut App, has: bool, tx: &mut Tx| {
            app.card_has_keys = has;
            tx.instant();
        })
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(style::COMPOSER_RADIUS)
        .fill(p.layer1)
        .border(1.0, p.v2.warning.border)
        .child(head)
        .child(request)
        .children(unsent)
        .child(answers);
    let own = match card.saying {
        true => own,
        // The card has the keys, and this is the answer that they mean.
        false => own.active_descendant(format!("answer-{}", card.at + 1)),
    };
    col().key(format!("ask-{}-{id}", run.0)).w_full().child(own)
}

/// What is asked, for somewhere else. Ctrl+C copies what is selected, as in every window.
fn copy(app: &App, p: &Pal, card: &Card) -> El {
    let whole = match &card.ask.subject {
        // As it would run, with every space.
        Subject::Command(own) | Subject::Call(own) => printable(own),
        _ => {
            let lines: Vec<String> = card.lines.iter().map(Line::to_string).collect();
            lines.join("\n")
        }
    };
    let word = match session_view::copied::is_copied(app, "ask-copy") {
        true => "Copied",
        false => "Copy",
    };
    super::parts::quiet_button(p, "ask-copy", word.into()).on_press(
        move |app: &mut App, tx: &mut Tx| {
            tx.copy(whole.clone());
            session_view::copied::mark_copied(app, "ask-copy", tx);
        },
    )
}

/// One line, with its sign or number in a column of its own. A row that only wrapped has none, so it
/// does not read as a line.
fn line(p: &Pal, number: usize, own: &Line) -> El {
    let code = |sign: String, words: &str, ink: Color| {
        // An empty line has its height all the same.
        let words = if words.is_empty() { " " } else { words };
        let sign = text(sign)
            .font(style::TOOL_CODE)
            .color(p.faint)
            .w(30.0)
            .a11y_hidden();
        let words = text(words.to_owned())
            .font(style::TOOL_CODE)
            .color(ink)
            .wrap_anywhere()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .selectable(true);
        row().w_full().child(sign).child(words)
    };
    let sign = |own: &str| own.to_owned();
    match own {
        Line::Command(words) => code(number.to_string(), words, p.text),
        Line::File(words) => code(sign(""), words, p.info).pt(4.0),
        Line::Place(words) => code(sign(""), words, p.faint),
        Line::Same(words) => code(sign(""), words, p.muted),
        Line::Added(words) => code(sign("+"), words, p.text).fill(p.diff.add_line),
        Line::Removed(words) => code(sign("−"), words, p.text).fill(p.diff.del_line),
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

fn choices(p: &Pal, run: &Run, card: &Card, settling: bool) -> El {
    let id = card.ask.id;
    let mut all = col().w_full().gap(2.0).role("listbox").label("Answers");
    for (at, choice) in card.offered().iter().enumerate() {
        let marked = at == card.at;
        let allows = matches!(choice, Choice::Yes | Choice::Lasting);
        let counts = !settling && (card.is_seen() || !allows);
        let ink = if counts { p.text } else { p.muted };
        let of = run.clone();
        let own = row()
            .key(format!("answer-{}", at + 1))
            .role("option")
            .a11y_selected(marked)
            .label(format!("{} {}", at + 1, card.words(*choice)))
            .w_full()
            .min_h(28.0)
            .px(8.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            // The card has the keys for all of them, so that the mark is the one place to look at.
            .focusable(false)
            .fill(if marked {
                p.pressed
            } else {
                Color::TRANSPARENT
            })
            .hover(p.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if app.is_run(&of) {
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
    all
}

/// What the keys do now. It has the height of its longest words, since the answers must not move
/// under a hand that is about to click.
fn hint(app: &App, p: &Pal, card: &Card, settling: bool) -> El {
    let words = match () {
        () if card.saying => "enter says no and sends this text · esc goes back",
        () if settling => "you can answer in a moment",
        // From the message box a page further on is one of the session.
        () if !card.is_seen() && !app.card_has_keys => {
            "to say yes, read to the end: scroll, or tab to this request"
        }
        () if !card.is_seen() => "to say yes, read to the end: page down, or scroll",
        // Escape is for what is written there, or stops the turn.
        () if app.comments()
            || app.filter.focused
            || !app.card_has_keys && !app.escape_says_no() =>
        {
            "click an answer, or tab to this request"
        }
        () if !app.card_has_keys => "esc says no · click an answer, or tab to this request",
        () if app.has_draft() && !card.moved => "press ↑ or ↓, then enter · esc says no",
        () if card.ask.takes_enter() => "↑ ↓ or a number, then enter · esc says no",
        () => "↑ ↓ and enter, or a number · esc says no",
    };
    let words = text(words)
        .key("ask-hint")
        .font(style::UI_SMALL)
        .color(p.muted);
    row()
        .w_full()
        .h(36.0)
        .px(8.0)
        .pt(4.0)
        .child(words.wrap().w_full())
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
        .placeholder("Tell Skel what to do instead", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.why)
        .on_escape(back)
        .on_submit(App::refuse);
    let send = button("Say no and send", ButtonVariant::Contrast)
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
