//! The saved sessions, and how the window looks.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Tx;
use rune::col;
use rune::el;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::TextInput;
use skel_events::attention::Attention;
use skel_events::one_row;
use skel_events::window::Listed;

use super::folder;
use super::panel;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::app::LISTED;
use crate::app::Opened;
use crate::app::SIDE;
use crate::app::saved_key;
use crate::keys;
use crate::prefs::Look;
use crate::words;

/// The list over the session, in a window that has no room beside it.
pub fn over(app: &App, p: &Pal) -> El {
    let behind = el()
        .key("side-behind")
        .label("Close the sessions")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .on_press(App::toggle_side);
    el().key("side-over")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .paint_order(3)
        .on_escape(App::toggle_side)
        .child(behind)
        .child(
            list(app, p)
                .w(SIDE)
                .pin(Some(0.0), Some(0.0), None, Some(0.0)),
        )
}

pub fn list(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let head = parts::top_row(app, true)
        .key("side-head")
        .child(parts::logo(p, 20.0))
        .child(text("skel").font(style::H3).color(p.text))
        .child(spacer())
        .child(parts::side_button(p));
    let new = button("New session", ButtonVariant::Neutral)
        .on_press(App::fresh)
        .build(k)
        .key("new-session")
        .w_full()
        .help("New session")
        .help_keys(keys::ALL[keys::NEW].caps());
    let foot = row()
        .key("side-foot")
        .w_full()
        .px(12.0)
        .py(8.0)
        .child(look_button(app, p))
        .child(spacer())
        .child(parts::quiet_button(p, "keys-button", "? keys".into()).on_press(App::ask_keys));
    col()
        .key("side")
        .role("navigation")
        .label("Sessions")
        .h_full()
        .fill(p.bg_deep)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border_muted)
        .child(head)
        .child(row().key("side-new").w_full().px(12.0).pb(8.0).child(new))
        .children(filter(app, p))
        .children(open(app, p))
        .child(body(app, p))
        .children(panel::all(app, p))
        .child(foot)
}

/// Where the words are written that narrow the list, once it is long.
fn filter(app: &App, p: &Pal) -> Option<El> {
    if !app.has_filter() {
        return None;
    }
    let written = !app.filter.text.is_empty();
    let mut field = TextInput::new(&app.filter)
        .label("Filter sessions")
        .placeholder("Filter sessions")
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.filter)
        .on_key_preview(|app: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            ev.key == Key::Escape && app.leave_filter(tx)
        });
    if written {
        field = field
            .clear_button()
            .clear_button_label("Show all sessions")
            .on_action(App::clear_filter);
    }
    let field = field.build(&kit(p)).key("filter").w_full();
    let own = row().key("side-filter").w_full();
    Some(own.px(12.0).pb(8.0).child(field))
}

/// What a saved session is called in the list.
pub fn asked(saved: &Listed) -> String {
    let asked = one_row(saved.asked.trim());
    match asked.is_empty() {
        true => "Untitled".to_owned(),
        false => asked,
    }
}

/// Whether the filter asks for `saved`: by what was asked first, its folder as it is shown, or its
/// profile.
fn wanted(app: &App, saved: &Listed) -> bool {
    let profile = saved.profile.as_deref().map(one_row).unwrap_or_default();
    let texts = [asked(saved), folder(app, &saved.folder), profile];
    words::found(&app.filter.text, &texts.each_ref().map(String::as_str))
}

fn body(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let said = |words: String| {
        col()
            .px(16.0)
            .py(8.0)
            .gap(8.0)
            .w_full()
            .child(text(words).font(BODY).color(p.muted).wrap().w_full())
    };
    let fill = |own: El| own.key("side-body").grow(1.0).min_h(0.0);
    let home = match &app.known {
        Known::Asked => {
            let own = status_row(p, "sessions-loading", "Looking for sessions");
            return fill(col().px(16.0).py(8.0).w_full().child(own));
        }
        Known::Failed(why) => {
            let again = button("Try again", ButtonVariant::Neutral)
                .on_press(|app: &mut App, tx: &mut Tx| {
                    app.look();
                    tx.instant();
                })
                .build(k)
                .key("sessions-again");
            let own = said(format!(
                "The sessions could not be listed. {}",
                one_row(why)
            ));
            return fill(own.child(row().child(again)));
        }
        Known::Is(home) => home,
    };
    if home.sessions.is_empty() {
        return fill(said(
            "No saved sessions yet. What you start here is listed here.".into(),
        ));
    }
    let open = app
        .talk
        .as_ref()
        .map(|talk| talk.session.thread_id.as_str());
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    // One stop for Tab, and the arrows go through them.
    let mut rows = col().w_full().px(8.0).gap(2.0).role("list").focus_group();
    let mut none = true;
    // Those that are open have a list of their own above this one.
    let grouped = grouped(app);
    let front = app.open_sessions().into_iter().find(|own| own.front);
    let own = |saved: &&Listed| {
        let above = grouped && (open == Some(saved.id.as_str()) || app.is_aside(&saved.id));
        !above && wanted(app, saved)
    };
    for saved in home.sessions.iter().filter(own) {
        // The one in front says what it is at.
        let front = front.as_ref().filter(|own| own.id == saved.id);
        rows = rows.child(match front {
            Some(own) => opened(app, p, own),
            None => entry(app, p, saved, now),
        });
        none = false;
    }
    if none && app.filter.text.trim().is_empty() {
        rows = rows.child(said("No others yet.".into()).key("saved-none"));
    } else if none {
        let words = format!(
            "No session matches. The filter looks at what was asked first, the folder and the \
             profile, in the {LISTED} newest sessions."
        );
        rows = rows.child(said(words).key("filter-none").role("status"));
    }
    if home.more {
        rows = rows.child(said("Older ones are listed by skel sessions --all.".into()));
    }
    let port = col().w_full().grow(1.0).min_h(0.0);
    scroller("sessions").build::<App>(p, port, rows)
}

/// Whether the open sessions have a list of their own: once there is more than the one in front.
fn grouped(app: &App) -> bool {
    app.open_sessions().iter().any(|own| !own.front)
}

/// What a session is at, in the signs and words of the window's title.
pub fn sign(p: &Pal, own: &Opened) -> (&'static str, &'static str, Color) {
    match own.at {
        _ if own.leaving => ("○", "saving", p.muted),
        Some(Attention::Asked) => ("▲", "needs you", p.warning),
        Some(Attention::Working) => ("○", "working", p.info),
        Some(Attention::Done) => ("✓", "done", p.success),
        Some(Attention::Failed) => ("✗", "failed", p.danger),
        Some(Attention::Idle) => ("╱", "open", p.muted),
        None => ("✗", "ended", p.danger),
    }
}

/// The sessions that are open here, those that wait for an answer first.
fn open(app: &App, p: &Pal) -> Option<El> {
    if !grouped(app) {
        return None;
    }
    let mut rows = col().w_full().px(8.0).gap(2.0).role("list").focus_group();
    for own in app.open_sessions() {
        rows = rows.child(opened(app, p, &own));
    }
    let head = |words: &'static str| {
        let own = text(words).font(style::UI_SMALL).color(p.faint);
        own.px(16.0).pt(4.0).pb(4.0)
    };
    // The saved ones keep room for a few.
    let port = col().w_full().max_h(app.height.get() * 0.4).min_h(0.0);
    let list = scroller("open-sessions").build::<App>(p, port, rows);
    let own = col().key("open").w_full().child(head("Open")).child(list);
    Some(own.child(head("Saved").pt(12.0)))
}

fn opened(app: &App, p: &Pal, own: &Opened) -> El {
    let (mark, word, ink) = sign(p, own);
    let name = one_row(&own.name);
    let place = words::name(&own.folder);
    let can = !own.front && !own.leaving;
    let id = own.id.clone();
    let profile = one_row(&own.profile);
    let under = match &own.branch {
        Some(branch) => format!("on {} · {profile}", one_row(branch)),
        None => profile,
    };
    let state = format!("{mark} {word}");
    let label = format!("{name}, {word}, {place}, {under}");
    let words = lines(p, [place, name, under], (state, ink), true);
    session_row(app, p, &own.id, &own.folder, (own.front, can), label)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if can {
                if !app.wide() {
                    app.side = Some(false);
                }
                app.bring(&id, tx);
            }
        })
        .child(words)
}

/// What is told of a session: its folder and what it is at, its name, and what else there is.
fn lines(
    p: &Pal,
    [place, name, under]: [String; 3],
    (state, ink): (String, Color),
    on: bool,
) -> El {
    let small = |words: String| {
        let own = text(words).font(style::UI_SMALL).color(p.muted);
        own.truncate().shrink().min_w(0.0)
    };
    let top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(small(place))
        .child(spacer())
        .child(text(state).font(style::UI_SMALL).color(ink));
    let name = text(name)
        .font(style::UI)
        .color(if on { p.text } else { p.muted })
        .truncate();
    col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(top)
        .child(name)
        .children((!under.is_empty()).then(|| small(under)))
}

fn session_row(
    app: &App,
    p: &Pal,
    id: &str,
    place: &std::path::Path,
    (active, can): (bool, bool),
    label: String,
) -> El {
    row()
        .key(saved_key(id))
        .role("button")
        .label(label)
        .help(folder(app, place))
        .w_full()
        .px(8.0)
        .py(6.0)
        .center_y()
        .radius(6.0)
        .focusable(can)
        .disabled(!can)
        .focus_inset(p)
        .fill(if active {
            p.pressed
        } else {
            Color::TRANSPARENT
        })
        .hover(if can { p.hover } else { Color::TRANSPARENT })
}

/// That another session waits for an answer, where the list does not show it.
pub fn needed(app: &App, p: &Pal) -> Option<El> {
    if app.side_open() && app.wide() {
        return None;
    }
    let all = app.needed();
    let words = match all.as_slice() {
        [] => return None,
        [own] => format!("▲ {} needs you", one_row(&own.name)),
        all => format!("▲ {} sessions need you", all.len()),
    };
    let own = parts::quiet_button(p, "needed-button", words)
        .on_press(App::go_needed)
        .help_keys(keys::ALL[keys::NEEDED].caps());
    Some(own.fill(p.pressed))
}

fn entry(app: &App, p: &Pal, saved: &Listed, now: u64) -> El {
    let asked = asked(saved);
    let can = app.opens(saved);
    let under = match (&saved.profile, saved.busy) {
        (_, true) => "open elsewhere".to_owned(),
        (None, _) => "opens with skel resume".to_owned(),
        (Some(profile), _) => one_row(profile),
    };
    let place = words::name(&saved.folder);
    let ago = words::ago(saved.used, now);
    let label = format!("{asked}, {place}, {ago}, {under}");
    let own = saved.clone();
    let words = lines(p, [place, asked, under], (ago, p.muted), can);
    session_row(app, p, &saved.id, &saved.folder, (false, can), label)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if !can {
                return;
            }
            if !app.wide() {
                app.side = Some(false);
            }
            app.resume(own.clone(), tx);
        })
        .child(words)
}

fn look_button(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let look = app.prefs.look;
    button(format!("Theme: {}", look.name()), ButtonVariant::GhostMuted)
        .build(k)
        .key("look-button")
        .expanded(app.popup.open_at("look-button"))
        .menu_button("look-button", |app: &mut App, tx: &mut Tx| {
            let mut menu = Menu::new("Theme").above();
            for own in Look::ALL {
                menu = menu.item(Item::new(own.name(), own.name()).radio(app.prefs.look == own));
            }
            popup::open(app, menu, "look-button", tx, |app: &mut App, id, tx| {
                let own = Look::ALL.into_iter().find(|own| Some(own.name()) == id);
                if let Some(own) = own {
                    app.set_look(own, tx);
                }
            });
        })
}
