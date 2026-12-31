//! The sessions, at the left of the window. What the list has and does is in `projects.rs`.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::Current;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::PointerPress;
use rune::Tx;
use rune::col;
use rune::el;
use rune::icon;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::TextInput;
use rune_theme_opencode::icons;
use skel_events::attention::Attention;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::window::Listed;

use super::folder;
use super::panel;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::app::LISTED;
use crate::app::Listing;
use crate::app::Opened;
use crate::app::Row;
use crate::app::SIDE;
use crate::app::Shelf;
use crate::app::Tab;
use crate::app::asked;
use crate::app::fold_key;
use crate::app::new_key;
use crate::app::saved_key;
use crate::app::whole_key;
use crate::keys;
use crate::words;

/// Where the names in the list begin: the arrow of a heading is before that.
const INDENT: f32 = 26.0;
/// How far from the edge the rest stands. The rows themselves reach from edge to edge.
const EDGE: f32 = 12.0;
/// How high a row of one line is.
const ROW: f32 = 28.0;
/// The most of what was asked first that a tooltip has, in bytes.
const HELPED: usize = 240;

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
            list(app, p, false)
                .w(SIDE)
                .pin(Some(0.0), Some(0.0), None, Some(0.0)),
        )
}

/// How much of the list's own ground lies over the glass, so that its words can be read over anything.
pub fn coat(dark: bool) -> f32 {
    if dark { 0.85 } else { 0.75 }
}

/// How far its quiet words go towards the plain ones there.
pub const FIRMER: f32 = 0.6;

/// The list, over what is behind the window if there is `glass`.
pub fn list(app: &App, p: &Pal, glass: bool) -> El {
    let firm = |ink: Color| ink.mix(p.text, FIRMER);
    let over_glass = Pal {
        muted: firm(p.muted),
        icon_muted: firm(p.icon_muted),
        icon_faint: firm(p.icon_faint),
        ..*p
    };
    let p = if glass { &over_glass } else { p };
    let line = [0.0, 0.0, 1.0, 0.0];
    let head = parts::top_row(app, p, true)
        .key("side-head")
        .gap(2.0)
        .child(spacer())
        .child(parts::side_button(p))
        .child(parts::search_button(p));
    let brand = row()
        .key("side-brand")
        .w_full()
        .h(ROW)
        .px(EDGE)
        .gap(8.0)
        .center_y()
        .window_drag()
        .child(parts::logo(p, 16.0))
        .child(
            text("skel")
                .key("side-name")
                .font(style::UI_MED)
                .color(p.text),
        );
    let new = row()
        .key("new-session")
        .role("button")
        .label("New session")
        .help("New session")
        .help_keys(keys::ALL[keys::NEW].caps())
        .w_full()
        .h(ROW)
        .px(EDGE)
        .gap(8.0)
        .center_y()
        .focusable(true)
        .focus_inset(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(App::fresh)
        .child(
            icon(&icons::NEW_SESSION, 16.0)
                .color(p.icon_muted)
                .a11y_hidden(),
        )
        .child(text("New session").font(style::UI).color(p.text));
    let above = col()
        .key("side-new")
        .w_full()
        .py(4.0)
        .border_sides(line, p.border_muted)
        .child(brand)
        .child(new);
    let foot = row()
        .key("side-foot")
        .w_full()
        .px(4.0)
        .py(4.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted)
        .child(settings_button(p))
        .child(spacer())
        .child(parts::quiet_button(p, "keys-button", "? keys".into()).on_press(App::ask_keys));
    let ground = p.bg_deep.alpha(coat(p.dark));
    // The one that a Mac has for its lists. It does not go flat while another window has the keys.
    let glassy = |own: El| {
        let kind = rune::MacVisualEffectMaterial::Sidebar;
        let kind = rune::MaterialParams::new().macos_material(kind);
        own.system_material_with(rune::SystemMaterial::Popover, kind)
    };
    let own = col()
        .key("side")
        .role("navigation")
        .label("Sessions")
        .h_full();
    let own = match glass {
        false => own.fill(p.bg_deep),
        // There the glass takes the place of the fill, which is for when it cannot be drawn.
        true if cfg!(target_os = "macos") => glassy(own.fill(p.bg_deep)).child(
            el().key("side-coat")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(ground)
                .a11y_hidden(),
        ),
        true => glassy(own.fill(ground)),
    };
    own.border_sides([0.0, 1.0, 0.0, 0.0], p.border_muted)
        .child(head)
        .child(above)
        .children(filter(app, p))
        .children(sessions(app, p))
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
    Some(own.px(8.0).pt(8.0).child(field))
}

/// The open sessions, and under them the saved ones by their projects. All of it is one stop for Tab,
/// and the arrows go through it.
fn sessions(app: &App, p: &Pal) -> Vec<El> {
    let list = app.listing();
    // Whoever goes from a heading to its button comes back to that heading.
    let headed = app.headed().map(fold_key);
    let first = headed.or_else(|| app.first_listed(&list));
    let own = col()
        .key("sessions-list")
        .role("list")
        .w_full()
        .min_h(0.0)
        .focus_group()
        .focus_group_active(first.unwrap_or_default())
        .children(open(app, p, &list.open));
    let Some(said) = unlisted(app, p) else {
        return vec![own.grow(1.0).child(saved(app, p, &list))];
    };
    let said = col().key("side-body").w_full().child(said);
    let own = (!list.open.is_empty()).then_some(own);
    own.into_iter().chain([said.grow(1.0).min_h(0.0)]).collect()
}

/// Words in the place of sessions, or under them.
fn said(p: &Pal, words: String) -> El {
    let words = text(words).font(BODY).color(p.muted).wrap().w_full();
    let own = col().px(EDGE).py(8.0).gap(8.0).w_full();
    own.child(words)
}

/// What there is to say where the engine has listed no session.
fn unlisted(app: &App, p: &Pal) -> Option<El> {
    match &app.known {
        Known::Asked => {
            let own = status_row(p, "sessions-loading", "Loading sessions");
            Some(col().px(EDGE).py(8.0).w_full().child(own))
        }
        Known::Failed(why) => {
            let again = button("Try again", ButtonVariant::Neutral)
                .on_press(|app: &mut App, tx: &mut Tx| {
                    app.look();
                    tx.instant();
                })
                .build(&kit(p))
                .key("sessions-again");
            let why = format!("Couldn't list your sessions. {}", one_row(why));
            Some(said(p, why).child(row().child(again)))
        }
        Known::Is(home) => home.sessions.is_empty().then(|| {
            let none = match home.archived {
                true => "No sessions here. New sessions appear in this list.",
                false => "No saved sessions yet. New sessions appear in this list.",
            };
            said(p, none.into()).children(archived(app, p).map(|own| own.px(0.0)))
        }),
    }
}

/// The way to the archived sessions, where there are any.
fn archived(app: &App, p: &Pal) -> Option<El> {
    let words = "Archived sessions";
    let own = small_button(p, words.into())
        .key("archived-button")
        .on_press(|app: &mut App, tx: &mut Tx| app.open_settings(Tab::Archived, tx))
        .w_full()
        .px(EDGE)
        .child(small(words.into(), p.muted));
    matches!(&app.known, Known::Is(home) if home.archived).then_some(own)
}

/// The saved sessions under their projects.
fn saved(app: &App, p: &Pal, list: &Listing) -> El {
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    let mut rows = col().w_full().py(8.0).gap(10.0);
    if !list.pinned.is_empty() {
        let own = list.pinned.iter();
        let own = own.map(|(saved, project)| entry(app, p, project, Some(project), saved, now));
        let head = text("Pinned").font(style::UI_MED).color(p.muted);
        let head = row().h(ROW).center_y().pl(EDGE).role("heading").child(head);
        let group = col().key("pinned").role("group").label("Pinned").w_full();
        rows = rows.child(group.child(head).children(own));
    }
    for own in &list.shelves {
        rows = rows.child(shelf(app, p, own, list.searched, now));
    }
    if !list.pinned.is_empty() && list.shelves.is_empty() {
        // Those are all there are.
    } else if list.shelves.is_empty() && !list.searched {
        rows = rows.child(said(p, "No other sessions yet.".into()).key("saved-none"));
    } else if list.shelves.is_empty() {
        // One that has the words can be open, and stands above.
        let other = if list.open_has { "other " } else { "" };
        let words = format!(
            "No {other}session matches. The filter searches the name, first message, project, \
             folder and profile of the {LISTED} newest sessions."
        );
        rows = rows.child(said(p, words).key("filter-none").role("status"));
    }
    if matches!(&app.known, Known::Is(home) if home.more) {
        let older = "To list older ones, run skel sessions --all --most 500 in a terminal.";
        rows = rows.child(said(p, older.into()));
    }
    let rows = rows.children(archived(app, p).filter(|_| !list.searched));
    let port = col().w_full().grow(1.0).min_h(0.0);
    scroller("sessions").build::<App>(p, port, rows)
}

/// A project: its heading, and the sessions of it that are shown.
fn shelf(app: &App, p: &Pal, own: &Shelf, searched: bool, now: u64) -> El {
    let number = own.project.number;
    let rows = own.shown.iter().map(|saved| {
        let other = own.other(saved).map(one_row);
        entry(app, p, &own.name, other.as_ref(), saved, now)
    });
    let whole = own.long.then(|| {
        let words = match own.shown.len() == own.count {
            true => "Show fewer".to_owned(),
            false => format!("Show all {}", own.count),
        };
        let label = format!("{words} sessions of {}", own.name);
        small_button(p, label)
            .key(whole_key(number))
            .on_press(move |app: &mut App, tx: &mut Tx| app.show_whole(number, tx))
            .pl(INDENT)
            .child(small(words, p.muted))
    });
    col()
        .key(format!("project-{number}"))
        .role("group")
        .label(own.name.clone())
        .w_full()
        .on_key(move |app: &mut App, ev: &KeyEvent, tx: &mut Tx| app.project_key(number, ev, tx))
        .child(heading(app, p, own, searched))
        .children(rows)
        .children(whole)
}

/// A button for the list itself. A click on it takes the keys from nobody who writes.
fn small_button(p: &Pal, label: String) -> El {
    row()
        .role("button")
        .label(label)
        .h(ROW)
        .center_y()
        .focusable(true)
        .keyboard_focus_only()
        .preserve_focus_on_press(true)
        .focus_inset(p)
        .hover(p.hover)
        .press(p.pressed)
}

/// The name of a project, which folds it, and the button that begins a session there.
fn heading(app: &App, p: &Pal, own: &Shelf, searched: bool) -> El {
    let number = own.project.number;
    let name = text(own.name.clone()).font(style::UI_MED).color(p.muted);
    let name = name.truncate_middle().shrink().min_w(0.0);
    let fold = match searched {
        true => row().h(ROW).center_y().pl(EDGE).role("heading").child(name),
        false => {
            let count = match own.count {
                1 => "1 session".to_owned(),
                count => format!("{count} sessions"),
            };
            let folded = own
                .folded
                .then(|| small(own.count.to_string(), p.muted).pl(4.0));
            small_button(p, format!("{}, {count}", own.name))
                .expanded(!own.folded)
                .on_press(move |app: &mut App, tx: &mut Tx| app.fold_project(number, tx))
                .px(8.0)
                .gap(2.0)
                .child(
                    style::arrow(p, !own.folded)
                        .color(p.icon_muted)
                        .a11y_hidden(),
                )
                .child(name)
                .children(folded)
        }
    };
    let fold = fold
        .key(fold_key(number))
        .help(folder(app, &own.project.path));
    let new = format!("New session in {}", own.name);
    let place = own.project.folder.clone();
    let new = el()
        .key(new_key(number))
        .role("button")
        .label(new.clone())
        .help(new)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .focusable(true)
        .focus_group_item(searched)
        .tab_index(if app.headed() == Some(number) { 0 } else { -1 })
        .focus_inset(p)
        .hover(p.hover)
        .press(p.pressed)
        .on_press(move |app: &mut App, tx: &mut Tx| app.fresh_in(&place, tx))
        .child(icon(&icons::PLUS, 14.0).color(p.icon_muted));
    row()
        .key("heading")
        .w_full()
        .pr(8.0)
        .center_y()
        .on_focus_within_change(move |app: &mut App, has: bool, tx: &mut Tx| {
            app.heading_has(number, has, tx);
        })
        .child(fold.grow(1.0).shrink().min_w(0.0))
        .child(new)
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

/// The same as it is drawn beside a name: a mark says it, and words only where something is wanted or
/// went wrong. The label of the row has the word in any case.
pub fn mark(p: &Pal, own: &Opened) -> Option<El> {
    let (_, word, ink) = sign(p, own);
    let dot = |dot| style::status_dot(p, dot, style::DOT);
    let said = |own: Option<El>| {
        let word = small(word.to_owned(), ink);
        row().gap(6.0).center_y().children(own).child(word)
    };
    Some(match own.at {
        _ if own.leaving => said(None),
        Some(Attention::Asked) => said(Some(dot(style::Dot::Attention))),
        Some(Attention::Working) => style::tab_busy_glyph(&kit(p), 14.0).a11y_hidden(),
        Some(Attention::Done) => dot(style::Dot::Unread),
        Some(Attention::Failed) | None => said(Some(dot(style::Dot::Failed))),
        Some(Attention::Idle) => return None,
    })
}

/// The sessions that are open here, those that wait for an answer first.
fn open(app: &App, p: &Pal, all: &[Row]) -> Option<El> {
    if all.is_empty() {
        return None;
    }
    let rows = all.iter().map(|own| opened(app, p, own));
    let rows = col().w_full().children(rows);
    let head = text("Open").font(style::UI_MED).color(p.muted);
    let head = row().h(ROW).center_y().pl(EDGE).child(head);
    // The saved ones keep room for a few.
    let port = col().w_full().max_h(app.height.get() * 0.4).min_h(0.0);
    let list = scroller("open-sessions").build::<App>(p, port, rows);
    let own = col().key("open").role("group").label("Open").w_full();
    Some(own.pt(8.0).child(head).child(list))
}

fn opened(app: &App, p: &Pal, row: &Row) -> El {
    let own = &row.own;
    let (_, word, _) = sign(p, own);
    let can = !own.front && !own.leaving;
    let branch = own
        .branch
        .as_ref()
        .map(|own| format!("on {}", one_row(own)));
    let profile = one_row(&own.profile);
    let mut under = vec![row.project.clone()];
    under.extend(row.other.then(|| profile.clone()));
    under.extend(branch.clone());
    let mut more = vec![format!("profile {profile}")];
    more.extend(branch);
    let facts = Facts {
        name: one_row(&own.name),
        at: word.to_owned(),
        project: row.project.clone(),
        folder: folder(app, &own.folder),
        more,
    };
    let id = own.id.clone();
    // The quiet ink is too quiet on the ground of one that waits for the person.
    let (ground, quiet) = match () {
        () if own.front => (p.pressed, p.muted),
        () if own.needs_you() => (p.v2.warning.bg, p.text),
        () => (Color::TRANSPARENT, p.muted),
    };
    let name = text(facts.name.clone()).font(style::UI).color(p.text);
    let at = mark(p, own);
    let under = small(under.join(" · "), quiet);
    let line = session_row(p, &own.id, can, &facts)
        .pl(EDGE)
        .fill(ground)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if can {
                app.close_list();
                app.bring(&id, tx);
            }
        })
        .child(lines(name, at, Some(under)));
    // For whoever does not see its ground.
    let line = match own.front {
        true => line.current(Current::True),
        false => line,
    };
    with_menu(&own.id, line)
}

/// All that is known of a session, for whoever hears the list or points at a row.
struct Facts {
    name: String,
    /// What it is at, or when it was used.
    at: String,
    project: String,
    folder: String,
    more: Vec<String>,
}

fn small(words: String, ink: Color) -> El {
    text(words).font(style::UI_SMALL).color(ink)
}

/// A name that is too long fades out at its end.
fn faded(name: El) -> El {
    name.truncate_fade_width(16.0 / style::UI.size)
}

/// What a session is called and what it is at, in one line. What else is worth a look is under it.
fn lines(name: El, at: Option<El>, under: Option<El>) -> El {
    let first = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(faded(name).grow(1.0).shrink().min_w(0.0))
        .children(at);
    let own = col().grow(1.0).shrink().min_w(0.0).gap(2.0);
    own.child(first)
        .children(under.map(|own| own.truncate().w_full()))
}

/// The row of a session with its menu, which a row that opens nothing has too. The Menu key and Shift+F10
/// open it like the pointer.
fn with_menu(id: &str, own: El) -> El {
    let id = id.to_owned();
    let menu = move |app: &mut App, at: PointerPress, tx: &mut Tx| app.session_menu(&id, at, tx);
    el().w_full().on_secondary_press(menu).child(own)
}

fn session_row(p: &Pal, id: &str, can: bool, facts: &Facts) -> El {
    let Facts {
        name,
        at,
        project,
        folder,
        more,
    } = facts;
    let more = more.join(", ");
    let keys = id.to_owned();
    row()
        .key(saved_key(id))
        .on_key(move |app: &mut App, ev: &KeyEvent, tx: &mut Tx| app.session_key(&keys, ev, tx))
        .role("button")
        .label(format!("{name}, {at}, {project}, {more}, {folder}"))
        .help(short(name.clone(), HELPED))
        .help_row(folder.clone())
        .help_row(format!("{at}, {more}"))
        // The label says it all.
        .description("")
        .w_full()
        .pr(EDGE)
        .py(5.0)
        .min_h(ROW)
        .center_y()
        .focusable(can)
        .disabled(!can)
        .focus_inset(p)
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

/// A saved session, with what is said under its name where it can be opened.
fn entry(
    app: &App,
    p: &Pal,
    project: &str,
    under: Option<&String>,
    saved: &Listed,
    now: u64,
) -> El {
    let can = app.opens(saved);
    let profile = saved.profile.as_deref().map(one_row);
    let elsewhere = "open elsewhere".to_owned();
    let resumes = "opens with skel resume".to_owned();
    // One that cannot be opened here says why. The profile is told where it is not the usual one.
    let under = match (saved.busy, &profile) {
        (true, _) => Some(elsewhere.clone()),
        (false, None) => Some(resumes.clone()),
        (false, Some(_)) => under.cloned(),
    };
    let mut more = vec![profile.map_or(resumes, |own| format!("profile {own}"))];
    more.extend(saved.busy.then_some(elsewhere));
    let facts = Facts {
        name: asked(saved),
        at: words::ago(saved.used, now),
        project: project.into(),
        folder: folder(app, &saved.folder),
        more,
    };
    let ink = if can { p.text } else { p.muted };
    let name = text(facts.name.clone()).font(style::UI).color(ink);
    let at = Some(small(facts.at.clone(), p.muted));
    let under = under.map(|own| small(own, p.muted));
    let own = saved.clone();
    let line = session_row(p, &saved.id, can, &facts)
        .pl(INDENT)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if can {
                app.close_list();
                app.resume(own.clone(), tx);
            }
        })
        .child(lines(name, at, under));
    with_menu(&saved.id, line)
}

fn settings_button(p: &Pal) -> El {
    button("Settings", ButtonVariant::GhostMuted)
        .on_press(|app: &mut App, tx: &mut Tx| app.open_settings(Tab::General, tx))
        .build(&kit(p))
        .key("settings-button")
        .help("Settings")
        .help_keys(keys::ALL[keys::SETTINGS].caps())
}
