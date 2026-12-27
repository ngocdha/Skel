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
use skel_events::one_row;
use skel_events::window::Listed;

use super::folder;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::app::LISTED;
use crate::app::SIDE;
use crate::keys;
use crate::prefs::Look;
use crate::words;

/// A list of more sessions than this has a filter.
const FEW: usize = 8;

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
    let head = row()
        .w_full()
        .h(style::HEADER_H)
        .px(12.0)
        .gap(8.0)
        .center_y()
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
        .w_full()
        .px(12.0)
        .py(8.0)
        .child(look_button(app, p))
        .child(spacer());
    col()
        .key("side")
        .role("navigation")
        .label("Sessions")
        .h_full()
        .fill(p.bg_deep)
        .border_sides([0.0, 1.0, 0.0, 0.0], p.border_muted)
        .child(head)
        .child(row().w_full().px(12.0).pb(8.0).child(new))
        .children(filter(app, p))
        .child(body(app, p))
        .child(foot)
}

/// Where the words are written that narrow the list, once it is long.
fn filter(app: &App, p: &Pal) -> Option<El> {
    let Known::Is(home) = &app.known else {
        return None;
    };
    let written = !app.filter.text.is_empty();
    if home.sessions.len() <= FEW && !written {
        return None;
    }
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
    Some(row().w_full().px(12.0).pb(8.0).child(field))
}

/// What a saved session is called in the list.
fn asked(saved: &Listed) -> String {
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
    let fill = |own: El| own.grow(1.0).min_h(0.0);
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
    let mut rows = col().w_full().px(8.0).gap(2.0).role("list");
    let mut none = true;
    for saved in home.sessions.iter().filter(|own| wanted(app, own)) {
        rows = rows.child(entry(app, p, saved, open == Some(saved.id.as_str()), now));
        none = false;
    }
    if none {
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

fn entry(app: &App, p: &Pal, saved: &Listed, active: bool, now: u64) -> El {
    let asked = asked(saved);
    // What was started without a profile's name is for the command line, which asks for consent.
    let can = saved.profile.is_some() && !saved.busy && !active;
    let state = match (&saved.profile, saved.busy && !active) {
        (_, true) => "open elsewhere".to_owned(),
        (None, _) => "opens with skel resume".to_owned(),
        (Some(profile), _) => one_row(profile),
    };
    let under = format!(
        "{} · {} · {state}",
        words::name(&saved.folder),
        words::ago(saved.used, now)
    );
    let own = saved.clone();
    let label = format!("{asked}, {under}");
    let words = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(asked)
                .font(style::UI)
                .color(if can || active { p.text } else { p.muted })
                .truncate(),
        )
        .child(text(under).font(style::UI_SMALL).color(p.muted).truncate());
    row()
        .key(format!("saved-{}", saved.id))
        .role("button")
        .label(label)
        .help(folder(app, &saved.folder))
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
