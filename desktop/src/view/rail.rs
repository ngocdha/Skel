//! The rail: a small line for each message of the person's, along the right edge of the session.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use rune::El;
use rune::Tx;
use rune::col;
use rune::el;
use rune::icon;
use rune_theme_opencode::icons;

use super::parts;
use crate::app::App;
use crate::rail::Stop;

/// How high the place of a line is, and how wide the rail.
const HIGH: f32 = 12.0;
const WIDE: f32 = 20.0;
/// What it keeps clear at the top and the bottom of the session, and of its scroll bar.
const CLEAR: f32 = 24.0;
const BAR: f32 = 10.0;
/// What the session and the rail are in.
pub const PLACE: &str = "session-place";
/// The narrowest session that has a rail beside its words.
const ROOM: f32 = 560.0;

/// Over the session. With one message there is nowhere to go.
pub fn over(app: &App, p: &Pal) -> Option<El> {
    if super::middle(app) < ROOM {
        return None;
    }
    let stops = app.railed();
    // What it was in the frame before. In the first one most of the window is the session's.
    let high = rune::memo::layout_size(PLACE).map_or(app.height.get() * 0.6, |own| own[1]);
    let most = ((high - 2.0 * CLEAR) / HIGH).floor();
    if stops.len() < 2 || most < 2.0 {
        return None;
    }
    let count = stops.len();
    // Of more than there is room for, the newest. Ctrl+K finds every one.
    let from = count.saturating_sub(most as usize);
    let all = stops.iter().enumerate().skip(from);
    let all = all.map(|(at, own)| line(p, at, count, own));
    let top = (high - (count - from) as f32 * HIGH) / 2.0;
    let own = col().key("rail").role("group").label("Your messages");
    let own = own.w(WIDE).items_end().children(all);
    Some(own.pin(None, Some(top), Some(BAR), None).paint_order(1))
}

fn line(p: &Pal, at: usize, count: usize, own: &Stop) -> El {
    let (row, words) = (own.row.clone(), own.words.clone());
    let kind = match (own.own, own.marked) {
        (true, false) => "Message",
        (true, true) => "Bookmarked message",
        (false, _) => "Bookmarked answer",
    };
    let label = format!("{kind} {} of {count}: {words}", at + 1);
    let (wide, high, ink) = match own.marked {
        true => (14.0, 3.0, p.accent),
        false => (10.0, 2.0, p.faint),
    };
    let mark = el().w(wide).h(high).radius(1.0).fill(ink);
    col()
        .key(format!("rail-{at}"))
        .role("button")
        .label(label)
        .help(words.clone())
        .w(WIDE)
        .h(HIGH)
        .items_end()
        .justify_center()
        .radius(3.0)
        // By key it is Ctrl+[ and Ctrl+], and the list of commands.
        .focusable(false)
        .preserve_focus_on_press(true)
        .hover(p.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.jump(row.clone(), &words, tx))
        .child(mark)
}

/// The button that bookmarks a message, or takes that back.
pub fn button(app: &App, p: &Pal, message: &str) -> Option<El> {
    let on = app.talk.as_ref()?.bookmarks.has(message);
    let of = message.to_owned();
    let label = if on {
        "Remove the bookmark"
    } else {
        "Bookmark"
    };
    let own = parts::small_icon(
        p,
        format!("bookmark-{message}"),
        label.into(),
        &icons::CHECK,
        move |app: &mut App, tx: &mut Tx| app.bookmark(&of, tx),
    );
    let mut own = own.help(label);
    own.children = vec![icon(&FLAG, 16.0).color(if on { p.accent } else { p.icon_muted })];
    Some(own.checked(on).focus_default(p))
}

/// A bookmark, drawn for this window.
static FLAG: rune::Icon = rune::Icon {
    name: "skel-bookmark",
    view: 16.0,
    body: r#"<path d="M4.5 2.5H11.5V13.5L8 10.5L4.5 13.5Z" fill="none" stroke="currentColor" stroke-linejoin="round"/>"#,
};
