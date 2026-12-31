//! The comments on what the model said: the button beside what is selected in an answer, the one
//! under each answer, and over the message box the comments that are not sent yet.

use opencode_ui::compact_comment::preview_bar;
use opencode_ui::palette::Elevate as _;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::Align;
use rune::Cx;
use rune::El;
use rune::Side;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use session_view::timeline::MessageFooterInfo;
use session_view::timeline::settled_hover;
use skel_events::one_row;

use crate::answers::Marks;
use crate::answers::Passage;
use crate::answers::REMARK;
use crate::answers::answer_of;
use crate::answers::under as answered;
use crate::app::App;
use crate::app::Stage;
use crate::keys::ALL;
use crate::keys::COMMENT;

/// The most of the window that the list of comments takes, and that the words of the one that is being
/// written take. What is longer scrolls, so that the message box stays in the window.
const TALL: f32 = 0.24;
const WORDS: f32 = 0.15;
/// Two lines of such words, and six.
const TWO: f32 = 48.0;
const SIX: f32 = 112.0;
/// The most points that the box of a comment takes beside a question, with the gap under it: a line of
/// the quote, and two of the words.
const HIGH: f32 = 98.0;
/// How high the button under an answer is.
const FOOT: f32 = 24.0;
/// The button beside what is selected, and what it keeps clear of.
const BUTTON: [f32; 2] = [92.0, 28.0];
/// The one beside that, which asks about it in a side chat.
const ASK: f32 = 104.0;
const GAP: f32 = 6.0;

/// The points that a question leaves to the comment that is being written on an answer.
pub fn beside_a_question(app: &App) -> f32 {
    if app.has_remark() { HIGH } else { 0.0 }
}

/// The button that sends every comment, wherever it was made.
pub fn send(app: &App, p: &Pal, key: &'static str) -> El {
    let words = match app.notes.count() {
        0 | 1 => "Send the comment".to_owned(),
        count => format!("Send {count} comments"),
    };
    button(words, ButtonVariant::Contrast)
        .on_press(App::send_notes)
        .build(&kit(p))
        .key(key)
}

/// The comments that are not sent, and the one that is being written on an answer. Those on the
/// changes are beside their lines while those are shown.
pub fn over_the_box(app: &App, p: &Pal, cx: &Cx<App>) -> Option<El> {
    let told = app.notes.refused.map(|(why, _)| {
        let why = text(why).key("no-comment").role("status");
        why.font(style::UI).color(p.muted).wrap().w_full().px(4.0)
    });
    // A question comes first. They are there again when it has its answer.
    let asks = app.talk.as_ref().is_some_and(|talk| talk.front().is_some());
    let mut rows = vec![];
    if !asks {
        let own = app.notes.remarks().enumerate();
        rows.extend(own.map(|(at, own)| one(p, true, at, own)));
        let own = app.notes.on_lines().enumerate();
        let own = own.filter(|_| !app.shows_changes());
        rows.extend(own.map(|(at, own)| one(p, false, at, own)));
    }
    let writes = app.notes.on.as_ref().filter(|_| app.has_remark());
    let writes = writes.map(|on| {
        let most = (cx.window_size().1 * WORDS).clamp(TWO, SIX);
        let (quoted, most) = if asks { (1, TWO) } else { (2, most) };
        written(app, p, on, quoted, most)
    });
    if rows.is_empty() && writes.is_none() {
        return told;
    }
    let mut all = col().key("comments").w_full().padding(10.0).gap(8.0);
    all = all.role("region").label("Comments that are not sent");
    all = all.radius(style::COMPOSER_RADIUS).fill(p.layer1);
    if !rows.is_empty() {
        let most = cx.window_size().1 * TALL;
        // The one that is being written comes first.
        let most = if writes.is_some() { most / 2.0 } else { most };
        let port = col().w_full().max_h(most.max(40.0));
        let rows = col().w_full().gap(8.0).children(rows);
        all = all.child(scroller("comments-list").build::<App>(p, port.min_h(0.0), rows));
    }
    let waits = !asks && app.notes.kept() > 0 && app.stage == Stage::Live;
    let bar = waits.then(|| {
        let bar = row().key("comments-bar").w_full().child(spacer());
        bar.child(send(app, p, "comments-send"))
    });
    Some(all.children(writes).children(told).children(bar))
}

/// A comment that waits: what it is about, and what it says.
fn one(p: &Pal, on_answer: bool, at: usize, (about, said): (String, &str)) -> El {
    let kind = if on_answer { "answer" } else { "line" };
    let quoted = text(about).font(style::UI_SMALL).color(p.muted);
    let quoted = quoted.truncate().pl(8.0).grow(1.0).shrink().min_w(0.0);
    let words = text(said.to_owned()).font(style::UI).color(p.text);
    let remove = button("Remove", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| app.forget(on_answer, at, tx))
        .build(&kit(p))
        .key("comment-remove")
        .label(format!("Remove the comment: {}", one_row(said)));
    let both = col().grow(1.0).shrink().min_w(0.0).gap(2.0);
    let both = both
        .child(preview_bar(p, "comment-about", quoted))
        .child(words.wrap_anywhere().w_full().pl(10.0));
    let own = row().key(format!("comment-{kind}-{at}")).w_full().gap(8.0);
    own.role("group").items_start().child(both).child(remove)
}

/// The box of the comment that is being written on an answer: so many lines of what it is about, and
/// its words, which are so high at `most`.
fn written(app: &App, p: &Pal, on: &Passage, quoted: usize, most: f32) -> El {
    let k = &kit(p);
    let lines = on.quoted.iter().filter(|line| !line.is_empty());
    let lines: Vec<&str> = lines.map(|line| line.trim()).collect();
    let about = one_row(&lines.join(" "));
    let words = text(format!("{}{about}", on.whole())).font(style::UI_SMALL);
    let words = words.color(p.muted).wrap().max_lines(quoted);
    let quoted = words.pl(8.0).grow(1.0).shrink().min_w(0.0);
    let field = style::field(&app.notes.words, style::UI)
        .key(REMARK)
        .label(format!("Your comment on: {about}"))
        .w_full()
        .min_h(30.0)
        .px(8.0)
        .py(7.0)
        .wrap_anywhere()
        .color(p.text)
        .placeholder("your comment", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.notes.words)
        .on_escape(App::drop_remark)
        .on_submit(App::add_remark);
    let port = col().w_full().max_h(most).min_h(0.0).radius(6.0);
    let port = port.fill(p.bg_base).border(1.0, p.border);
    let field = scroller("remark-words").build::<App>(p, port, field);
    let field = col().grow(1.0).shrink().min_w(0.0).child(field);
    let leave = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::drop_remark)
        .build(k)
        .key("remark-cancel");
    // The loud one is the button that sends them.
    let add = button("Add", ButtonVariant::Neutral)
        .on_press(App::add_remark)
        .build(k)
        .key("remark-add")
        .label("Add the comment");
    let line = row().w_full().gap(8.0).items_end();
    let line = line.child(field).child(leave).child(add);
    let own = col().key("remark-box").w_full().gap(8.0);
    own.child(preview_bar(p, "remark-about", quoted))
        .child(line)
}

/// Under the answer that a turn came to. Of the turns before the last one it is there while the
/// pointer is on the answer, like the button that copies it.
pub fn under(app: &App, p: &Pal, info: &MessageFooterInfo<'_>) -> Vec<El> {
    let Some(talk) = app.talk.as_ref().filter(|_| info.completed) else {
        return vec![];
    };
    let of = info.message_id.to_owned();
    let live = app.stage == Stage::Live;
    let Some(at) = answered(&talk.feed, &of).filter(|_| live) else {
        return vec![];
    };
    // At the end of the line that has that button at its beginning. The line is so far below the top
    // of its row, and how much is under it differs from turn to turn.
    let down = if at.code { 22.0 } else { 8.0 };
    let flag = answer_of(&talk.feed, &of).and_then(|own| super::rail::button(app, p, &own));
    let comment = super::parts::quiet_button(p, "comment-answer", "Comment".into())
        .label("Comment on this answer")
        .on_press(move |app: &mut App, tx: &mut Tx| app.comment_answer(&of, tx));
    let own = row()
        .key("under-answer")
        .center_y()
        .children(flag)
        .child(comment)
        .anchored(at.row, Side::Top, Align::End, -(FOOT + down))
        .anchored_flip(false)
        .anchored_flip_align(false)
        .anchored_shift(false);
    // It takes no room of its own, nor what the view leaves over it.
    let line = row().h(0.0).mt(-4.0);
    vec![match at.hover {
        Some(id) => line
            .hover_group_shared(settled_hover(&id))
            .child(style::hover_reveal(own)),
        None => line.child(own),
    }]
}

/// Beside what is selected in an answer, at the end where the pointer is. Nothing is there while it
/// is out of sight. What a comment is being written on stays marked meanwhile.
pub fn beside_selection(app: &App, p: &Pal, cx: &mut Cx<App>) -> Option<El> {
    if let Some(on) = app.notes.on.as_ref().filter(|_| app.has_remark())
        && let Marks::Words(words) = &on.marks
    {
        cx.mark_texts(words.iter().cloned());
    }
    let selected = app.passage().filter(|_| !app.covered())?;
    let name = app.talk.as_ref()?.feed.name();
    let [left, top, width, height] = cx.window_layout(&format!("scroll-{name}"))?;
    let [comment, high] = BUTTON;
    let asks = app.can_ask_beside();
    let wide = if asks { comment + ASK + GAP } else { comment };
    let lines = cx.selection_rects();
    let seen = |own: &&[f32; 4]| own[1] + own[3] > top && own[1] < top + height;
    let lines: Vec<_> = lines.iter().filter(seen).collect();
    let (first, last) = (lines.first()?, lines.last()?);
    let (above, below) = (first[1] - high - GAP, last[1] + last[3] + GAP);
    let fits = |y: f32| y >= top + GAP && y + high + GAP <= top + height;
    let (one, other) = match selected.backward() {
        true => (above, below),
        false => (below, above),
    };
    let y = [one, other].into_iter().find(|y| fits(*y));
    let y = y.unwrap_or(top + height - high - GAP);
    let x = match selected.backward() {
        true => first[0],
        false => last[0] + last[2] - wide,
    };
    let x = x.min(left + width - wide - GAP).max(left + GAP);
    let own = button("Comment", ButtonVariant::Contrast)
        .on_press(App::comment_selection)
        .build(&kit(p))
        .key("comment-selection")
        .label("Comment on what is selected")
        .help_keys(ALL[COMMENT].caps())
        .size(comment, high)
        // The selection stays, and with it the place that the button is at.
        .keeps_text_selection()
        .elevate(p.floating);
    let ask = asks.then(|| {
        button("Ask beside", ButtonVariant::Neutral)
            .on_press(App::ask_beside)
            .build(&kit(p))
            .key("ask-selection")
            .label("Ask about what is selected in a side chat")
            .size(ASK, high)
            .keeps_text_selection()
            .elevate(p.floating)
    });
    let both = row().gap(GAP).child(own).children(ask);
    Some(both.absolute(x, y))
}
