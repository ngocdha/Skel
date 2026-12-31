//! The right side of the window: what is shown beside the session, or over it. The changes come
//! first in its row of tabs, and then the files and the outputs that were opened.

use std::path::Path;

use opencode_code_view::CodeViewer;
use opencode_kit::model::ToolStatus;
use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::BODY as WORDS;
use rune::Cursor;
use rune::Drag;
use rune::El;
use rune::KeyEvent;
use rune::Tx;
use rune::col;
use rune::el;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::LogView;
use rune_kit::TabStrip;
use rune_kit::shell::TabItem;
use rune_kit::shell::TabOrientation;
use rune_kit::shell::TabOverflow;
use rune_theme_opencode::file_icons;
use rune_theme_opencode::icons;
use session_view::ChangedFile;
use session_view::tools::Call;
use session_view::tools::output;
use session_view::tools::output_len;
use skel_events::attention::short;
use skel_events::clock;
use skel_events::one_row;

use super::changes;
use super::overview;
use super::parts;
use super::side;
use crate::app::App;
use crate::app::BODY;
use crate::app::BesideTab;
use crate::app::DIVIDER;
use crate::app::Holds;
use crate::app::STRIP;
use crate::keys;
use crate::names::Lines;
use crate::words;

/// The tab of the changes. The others are called by their numbers.
const CHANGES: &str = "changes";
/// How wide a tab is, in points. That of the changes fits the least. Of more than fit so, the row
/// scrolls.
const NARROWEST: f32 = 96.0;
const WIDEST: f32 = 200.0;
/// How wide the divider is, how wide the pointer can take it, and how wide it is drawn then.
const BOX: f32 = 24.0;
const GRIP: f32 = 9.0;
const LINE: f32 = 2.0;

/// What parts the session from the right side. It takes no room itself.
pub fn divider(app: &App, p: &Pal) -> El {
    let (share, least, most) = app.right_share();
    let percent = |share: f32| f64::from(share * 100.0).round();
    let own = row()
        .key(DIVIDER)
        .role("separator")
        .orientation(rune::Orientation::Vertical)
        .label("Width of the right side")
        .help("Drag it, or press it twice for the normal width")
        .range_value(percent(share), percent(least), percent(most))
        .range_step(2.0)
        .w(GRIP)
        .h_full()
        .justify_center()
        .cursor(Cursor::ResizeEw)
        .focusable(true)
        .keyboard_focus_only()
        .no_focus_ring()
        .hover_group_focus()
        .on_drag(|app: &mut App, drag: &mut Drag, tx: &mut Tx| app.drag_divider(drag, tx))
        .on_double_press(|app: &mut App, tx: &mut Tx| app.normal_share(tx))
        .on_key(App::divider_key)
        .on_key_up(|app: &mut App, _: &KeyEvent, _: &mut Tx| {
            app.keep_share();
            false
        })
        .on_set_value(|app: &mut App, percent, tx: &mut Tx| app.say_share(percent as f32, tx))
        .child(el().w(LINE).h_full().group_fill(p.v2.border_focus));
    // What is around the grip belongs to its neighbours: the scroll bar of the session ends there.
    let around = row()
        .pin(Some(-BOX / 2.0), Some(0.0), None, Some(0.0))
        .w(BOX)
        .justify_center()
        .a11y_hit_box()
        .child(own);
    el().key("divides")
        .w(0.0)
        .h_full()
        .paint_order(1)
        .child(around)
}

pub fn view(app: &App, p: &Pal) -> El {
    let (tools, body) = match app.beside.front() {
        None => (changes::tools(app, p), changes::body(app, p)),
        Some(tab) => (about(p, tab), vec![body(app, p, tab)]),
    };
    let tools = row().key("beside-tools").w_full().children(tools);
    let line = if is_first(app) { 0.0 } else { 1.0 };
    col()
        .key("changes-panel")
        .role("region")
        .label("Beside the session")
        .h_full()
        .fill(p.bg_base)
        .border_sides([0.0, 0.0, 0.0, line], p.border_muted)
        .on_key(App::right_key)
        .child(top(app, p))
        .child(tools.h(44.0).px(12.0).py(8.0).gap(8.0).center_y())
        .children(body)
}

/// Whether it reaches to the left end of the window.
fn is_first(app: &App) -> bool {
    app.over() && !(app.wide() && app.side_open())
}

/// The tabs, and what is done with the whole side.
fn top(app: &App, p: &Pal) -> El {
    let over = app.over();
    let mut bar = parts::top_row(app, p, is_first(app)).key("beside-top");
    bar = bar.child(tabs(app, p));
    if over {
        // The header is under it, and so is a question.
        bar = bar.children(side::needed(app, p));
        let waits = app.talk.as_ref().is_some_and(|own| own.front().is_some());
        bar = bar.children(waits.then(|| {
            let long = app.asked_for();
            let long = long.map_or(String::new(), |own| format!(" · {own}"));
            let own = parts::quiet_button(p, "beside-asked", format!("▲ Skel needs you{long}"));
            own.fill(p.pressed).on_press(App::show_question)
        }));
    }
    if app.wide() {
        let (label, glyph) = match over {
            true => ("Beside the session", &icons::LAYOUT_RIGHT),
            false => ("Whole width", &icons::OUTLINE_MAXIMIZE),
        };
        let own = parts::icon_button(p, "beside-whole", label, glyph, App::grow);
        bar = bar.child(own.help_keys(keys::ALL[keys::WHOLE].caps()));
    }
    bar.child(parts::close_button(
        p,
        "changes-close",
        "Close the right side",
        App::close_beside,
    ))
}

fn tabs(app: &App, p: &Pal) -> El {
    let front = app.beside.front().map(|own| own.number.to_string());
    let all = app.beside.tabs();
    let changes = TabItem::new(CHANGES, "Changes")
        .icon(&icons::REVIEW)
        .closable(false)
        .controls("changes-panel");
    let others = all.iter().map(|tab| {
        let name = tab.name();
        // Several files can be called the same.
        let same = |own: &&BesideTab| own.name() == name;
        let (glyph, title, help) = match &tab.holds {
            Holds::File(own) => {
                let path = one_row(&own.path.to_string_lossy());
                let above = own.path.parent().and_then(|own| own.file_name());
                let title = match above {
                    Some(above) if all.iter().filter(same).count() > 1 => {
                        format!("{}/{name}", one_row(&above.to_string_lossy()))
                    }
                    _ => name.clone(),
                };
                (file_icons::file(&name), title, path)
            }
            Holds::Output(own) => (&icons::CONSOLE, name.clone(), own.what.clone()),
            Holds::Tree(_) => (&icons::FILETREE, name.clone(), super::tree::ABOUT.into()),
            Holds::Overview(_) => (&icons::BULLET_LIST, name.clone(), name.clone()),
            Holds::Chat(_) => (&icons::COMMENT, name.clone(), "Side chat".into()),
        };
        TabItem::new(tab.number.to_string(), title)
            .icon(glyph)
            .help(help)
            .close_label(format!("Close {name}"))
            .controls("changes-panel")
    });
    let chosen = |app: &mut App, id: &str, tx: &mut Tx| app.choose_tab(id.parse().ok(), tx);
    let closed = |app: &mut App, id: &str, tx: &mut Tx| {
        if let Ok(number) = id.parse() {
            app.shut_tab(number, tx);
        }
    };
    TabStrip::new(STRIP, TabOrientation::Horizontal)
        .label("Tabs")
        .tabs(std::iter::once(changes).chain(others))
        .active(Some(front.as_deref().unwrap_or(CHANGES)))
        .overflow(TabOverflow::ShrinkThenScroll {
            min_width: NARROWEST,
            max_width: WIDEST,
            pinned_width: NARROWEST,
            fade_width: 24.0,
        })
        .intrinsic_widths(true)
        .viewport_width(rune::memo::layout_size(STRIP).map(|own| own[0]))
        .fill(p.bg_base)
        .on_select(chosen)
        .on_close(closed)
        .build(&kit(p))
}

/// What the tab in front holds, in the row under the tabs.
fn about(p: &Pal, tab: &BesideTab) -> Vec<El> {
    let small = |words: String| text(words).font(style::UI_SMALL).color(p.muted);
    // Where there is little room, what it is gives way to the rest.
    let named = |words: String| small(words).key("beside-what").truncate();
    let named = |words: String| named(words).shrink().min_w(0.0);
    match &tab.holds {
        Holds::File(own) => {
            let words = match own.text.wrap() {
                true => "Do not wrap",
                false => "Wrap lines",
            };
            let wrap = parts::quiet_button(p, "beside-wrap", words.into());
            let shown = own.fault.is_none() && own.text.line_count() > 0;
            let wrap = shown.then(|| wrap.shrink_by(0.0).on_press(App::toggle_wrap));
            let path = named(one_row(&own.path.to_string_lossy()));
            let outside = shown.then(|| {
                let own = parts::quiet_button(p, "beside-outside", "Open in your editor".into());
                own.shrink_by(0.0).on_press(App::open_outside)
            });
            let mut all = vec![path, spacer()];
            all.extend(outside);
            all.extend(wrap);
            all
        }
        Holds::Tree(_) => vec![named(super::tree::ABOUT.into())],
        Holds::Output(own) => {
            let (how, ink) = match own.how.as_deref() {
                None => ("running", p.info),
                Some(how @ ("" | "exit 0")) => (how, p.muted),
                Some(how) => (how, p.danger),
            };
            let copy = parts::quiet_button(p, "beside-copy", "Copy".into());
            vec![
                named(own.what.clone()),
                small(how.into()).color(ink).key("beside-how"),
                spacer(),
                copy.shrink_by(0.0).on_press(App::copy_output),
            ]
        }
        Holds::Overview(_) => {
            let copy = parts::quiet_button(p, "beside-diagnostics", "Copy diagnostics".into());
            let copy = copy
                .help("Versions, settings and counts, to report a fault. Nothing that was said");
            vec![
                named("The session at a glance".into()),
                spacer(),
                copy.shrink_by(0.0).on_press(App::copy_diagnostics),
            ]
        }
        Holds::Chat(own) => super::side_chat::about(p, own),
    }
}

fn body(app: &App, p: &Pal, tab: &BesideTab) -> El {
    if let Holds::Chat(own) = &tab.holds {
        return super::side_chat::view(app, p, own, format!("{}-lines", tab.key()));
    }
    let number = tab.number;
    let own = col()
        .key(BODY)
        .role("document")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .focusable(true)
        .keyboard_focus_only()
        .focus_inset(p)
        .on_key(App::body_key);
    match &tab.holds {
        Holds::File(sheet) => {
            let own = own.label(one_row(&sheet.path.to_string_lossy()));
            let said = match &sheet.fault {
                Some(why) => Some(why.as_str()),
                None if sheet.text.content().is_text() && sheet.text.line_count() == 0 => {
                    Some("It is empty.")
                }
                None => None,
            };
            if let Some(said) = said {
                let words = text(said.to_owned()).font(WORDS).color(p.muted).wrap();
                return own.center().px(24.0).child(words.key("beside-fault"));
            }
            // What its lines leave free has their colour.
            let ground = Pal {
                bg_base: p.code_bg,
                ..*p
            };
            // They are stops of their own.
            own.tab_index(-1).child(
                CodeViewer::new(
                    tab.key(),
                    move |app: &App| app.sheet(number),
                    move |app: &mut App| app.sheet_mut(number),
                )
                .build(app, &ground),
            )
        }
        Holds::Tree(_) => super::tree::body(app, p, own),
        Holds::Output(print) => {
            let log = LogView::new(move |app: &App| app.print(number))
                .style(session_view::style::TOOL_CODE)
                .stick_bottom(true)
                .wrap_anywhere(true)
                // No colours: a program can choose some that nobody can read, or that hide a part
                // of it.
                .span_budget(0)
                .plain()
                .scroll_bar_styled(opencode_ui::palette::scroll_bar(p))
                .label(format!("Output of {}", print.what))
                .build(app, &kit(p))
                .key(tab.key());
            own.label(format!("Output of {}", print.what))
                .fill(p.code_bg)
                .child(log)
        }
        Holds::Overview(_) => {
            let own = own.label("Overview");
            own.child(overview::body(app, p, tab.scrolls()))
        }
        Holds::Chat(_) => own,
    }
}

/// A small button in a row of the transcript, which opens beside the session what the row is about.
fn opens(p: &Pal, key: String, label: String, does: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    parts::small_icon(p, key, label, &icons::LAYOUT_RIGHT, does).help("Open beside the session")
}

/// The same for a file. There is none for one outside of the session's folder, which is not opened.
fn opens_file(app: &App, p: &Pal, key: &str, path: &str, lines: Option<Lines>) -> Option<El> {
    let folder = &app.talk.as_ref()?.session.cwd;
    let own = Path::new(path);
    if own.is_absolute() && !own.starts_with(folder) {
        return None;
    }
    let label = format!("Open {} beside the session", words::name(own));
    let path = path.to_owned();
    let does = move |app: &mut App, tx: &mut Tx| app.open_shown(&path, lines, tx);
    Some(opens(p, format!("opens-{key}"), label, does))
}

/// The button in the row of a call: for a file that was read, and for what a command prints. It is
/// seen with the pointer on the row, as the others there.
fn opens_call(app: &App, p: &Pal, call: &Call) -> Option<El> {
    let own = call.summary();
    let button = if call.name == "read" {
        // Of one that failed there is nothing to see, and an image is no text.
        let image = output(call).starts_with("image");
        if *call.status != ToolStatus::Completed || image {
            return None;
        }
        let number = |own: Option<i64>| own.and_then(|own| u32::try_from(own).ok());
        let lines = number(own.input.offset()).map(|from| {
            let count = number(own.input.limit()).unwrap_or(1).max(1);
            (from.max(1), from.max(1).saturating_add(count - 1))
        });
        opens_file(app, p, call.id, own.input.raw_file_or_path()?, lines)?
    } else {
        let what = short(one_row(own.command()?), 60);
        if *call.status != ToolStatus::Running && output_len(call) == 0 {
            return None;
        }
        let label = format!("Open the output of {what} beside the session");
        let id = call.id.to_owned();
        let does = move |app: &mut App, tx: &mut Tx| app.open_output(&id, tx);
        opens(p, format!("opens-{}", call.id), label, does)
    };
    Some(button.group_opacity(0.0, 1.0))
}

/// What is at the end of the row of a call: how long it took, from a second on, and its button. How it
/// failed and what it changed is there already.
pub fn of_call(app: &App, p: &Pal, call: &Call) -> Option<El> {
    let opens = opens_call(app, p, call);
    let took = app.talk.as_ref()?.feed.took(call.id);
    let Some(took) = took else { return opens };
    let words = text(clock(took))
        .key(format!("took-{}", call.id))
        .font(style::UI_SMALL)
        .color(p.muted);
    Some(row().gap(6.0).center_y().children(opens).child(words))
}

/// The buttons in the row of a file that was changed. What a turn did to it can be undone where the
/// engine can tell how it stands, which is what it compares.
pub fn of_changed(app: &App, p: &Pal, file: ChangedFile, row: &str) -> Option<El> {
    let (path, whole) = match file {
        ChangedFile::Edit { path, .. } => (path, false),
        ChangedFile::Turn(path) => (path, true),
    };
    let opens = opens_file(app, p, row, &path, None)?;
    let talk = app.talk.as_ref()?;
    let compared = talk.compared.as_ref();
    if !whole || compared.is_none_or(|own| own.fault.is_some()) {
        return Some(opens);
    }
    let name = words::name(Path::new(&path));
    let own = row.to_owned();
    let undo = parts::small_icon(
        p,
        format!("undo-{row}"),
        format!("Undo what this turn did to {name}"),
        &icons::OUTLINE_UNDO,
        move |app: &mut App, tx: &mut Tx| app.ask_undo(&own, &path, tx),
    );
    // There is room for one, so this one lies over the end of a long name.
    let undo = undo.help("Undo").fill(p.bg_base);
    Some(rune::row().gap(6.0).center_y().child(undo).child(opens))
}
