//! The question where a session goes back to, the file that a conversation is written to, and what the
//! saved sessions used.

use std::collections::BTreeMap;

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::button;
use opencode_ui::widgets::danger_surface;
use opencode_ui::widgets::dialog_card;
use opencode_ui::widgets::dialog_window;
use opencode_ui::widgets::sized_modal;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;
use skel_events::one_row;
use skel_events::past::Back;
use skel_events::past::Point;
use skel_events::past::Spending;
use skel_events::past::Spent;
use skel_events::printable;

use super::home::quiet;
use super::parts;
use crate::app::App;
use crate::app::DAYS;
use crate::app::EXPORT;
use crate::app::Known;
use crate::app::POINTS;
use crate::app::point_key;
use crate::words;

/// The most messages that are listed, the last ones.
const MOST: usize = 200;
/// The width under which the names of the models have no room beside their numbers.
const NARROW: f32 = 640.0;
/// The most lines that say what does not go back.
const SAID: usize = 12;

fn small(words: impl Into<String>, ink: Color) -> El {
    text(words.into()).font(style::UI_SMALL).color(ink)
}

fn count(own: usize, one: &str) -> String {
    match own {
        1 => format!("1 {one}"),
        own => format!("{own} {one}s"),
    }
}

/// Under a message of the person, while the pointer is on it: goes back to before it.
pub fn under(app: &App, p: &Pal, id: &str) -> Option<El> {
    if !app.can_rewind() {
        return None;
    }
    let id = id.to_owned();
    let own = parts::quiet_button(p, "rewind-here", "Rewind".into())
        .label("Rewind to before this message")
        .on_press(move |app: &mut App, tx: &mut Tx| app.rewind_to(&id, tx));
    Some(own)
}

pub fn rewind(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let Some(own) = &app.past.rewind else {
        return vec![];
    };
    let k = &kit(p);
    let title = match own.again {
        true => "Answer this message again?",
        false => "Rewind to before this message?",
    };
    let mut words = col().w_full().padding(16.0).gap(10.0).min_h(0.0).shrink();
    words = words.child(text(title).font(BODY_MED).color(p.text));
    let what = "The conversation continues from there in a new session, and this one stays as it \
                is. If you rewind only the files, no new session is started.";
    words = words.child(quiet(p, what).key("rewind-what").wrap().w_full());
    words = match &own.points {
        None => words.child(status_row(p, "rewind-loading", "Reading the session")),
        Some(all) if all.is_empty() => {
            words.child(quiet(p, "This session has no saved message yet."))
        }
        Some(all) => {
            let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
            words.child(points(app, p, all, own.chosen, now))
        }
    };
    if own.point().is_some() {
        words = words.child(match &own.back {
            None => status_row(p, "rewind-looks", "Checking which files can be restored"),
            Some(back) => files(p, back, cx),
        });
    }
    if let Some(why) = &own.why {
        let why = small(printable(why), p.danger)
            .key("rewind-why")
            .role("status");
        words = words.child(why.wrap_anywhere().w_full());
    }
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_rewind)
        .build(k)
        .key("rewind-cancel");
    let mut foot = row().w_full().padding(16.0).gap(8.0).center_y();
    foot = foot.child(spacer()).child(cancel);
    let works = own.restores.is_some();
    let any = own.back.as_ref().is_some_and(|own| !own.files.is_empty());
    let alone = match own.again {
        true => "Ask again",
        false => "Conversation",
    };
    let alone = button(
        alone,
        if any {
            ButtonVariant::Neutral
        } else {
            ButtonVariant::Contrast
        },
    )
    .disabled(own.point().is_none() || works)
    .on_press(|app: &mut App, tx: &mut Tx| app.go_back(false, true, tx))
    .build(k)
    .key("rewind-words");
    if any {
        // It takes no press yet.
        let shown = if app.back_counts() { 1.0 } else { 0.5 };
        let does = |words, key: &'static str, both: bool| {
            let own = button(words, ButtonVariant::Danger)
                .disabled(works)
                .on_press(move |app: &mut App, tx: &mut Tx| app.go_back(true, both, tx))
                .build(k)
                .key(key)
                .opacity(shown);
            danger_surface(p, own)
        };
        foot = foot.children((!own.again).then(|| does("Files", "rewind-files", false)));
        foot = foot.child(alone).child(does("Both", "rewind-both", true));
    } else {
        foot = foot.child(alone);
    }
    let card = dialog_card(p, DialogKind::Form)
        .key("rewind")
        .role("alertdialog")
        .label(title)
        .described_by("rewind-what")
        .modal_tx(true, App::leave_rewind)
        .child(words)
        .child(foot);
    let window = dialog_window(cx, 1.0);
    sized_modal("rewind", p, DialogSize::Normal, Fit::Content, window, card)
}

/// The messages, the last one first.
fn points(app: &App, p: &Pal, all: &[Point], chosen: usize, now: u64) -> El {
    let rows = all.iter().take(MOST).enumerate().map(|(at, own)| {
        let marked = at == chosen;
        let line = own.said.lines().find(|own| !own.trim().is_empty());
        let line = one_row(line.unwrap_or_default().trim());
        let ago = own.at.map(|at| words::ago(at, now)).unwrap_or_default();
        let mut did = vec![];
        did.extend((own.files > 0).then(|| count(own.files, "edit")));
        did.extend((own.commands > 0).then(|| count(own.commands, "command")));
        did.push(ago);
        let did = did.join(" · ");
        row()
            .key(point_key(at))
            .role("option")
            .a11y_selected(marked)
            .label(format!("{line}, {did}"))
            .w_full()
            .h(28.0)
            .px(8.0)
            .gap(10.0)
            .center_y()
            .radius(6.0)
            .focusable(false)
            .fill(if marked {
                p.pressed
            } else {
                Color::TRANSPARENT
            })
            .hover(p.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| app.choose_point(at, tx))
            .child(
                text(line)
                    .font(style::UI)
                    .color(p.text)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(small(did, p.muted).shrink_by(0.0))
    });
    let tall = (app.height.get() * 0.26).clamp(60.0, 196.0);
    let tall = tall.min(28.0 * all.len().min(MOST) as f32);
    let port = col().w_full().h(tall);
    let list = scroller("rewind-list").build::<App>(p, port, col().w_full().children(rows));
    let own = col()
        .key(POINTS)
        .role("listbox")
        .label("Your messages, newest first")
        .w_full()
        .radius(6.0)
        .focusable(true)
        .focus_inset(p)
        .on_key(App::points_key)
        .child(list);
    own.active_descendant(point_key(chosen))
}

/// What stays as it is, first, and then what goes back.
fn files(p: &Pal, back: &Back, cx: &Cx<App>) -> El {
    let mut own = col().key("rewind-back").w_full().gap(6.0);
    if let Some(why) = &back.fault {
        let words = format!("The files stay as they are: {}", printable(why));
        return own.child(small(words, p.muted).wrap_anywhere().w_full());
    }
    let mut stays: Vec<String> = back.stays.iter().map(|own| one_row(own)).collect();
    if !back.commands.is_empty() {
        let first = back.commands.iter().take(3).map(|own| one_row(own));
        let first: Vec<String> = first.collect();
        let more = match back.commands.len() {
            0..=3 => String::new(),
            all => format!(" and {} more", all - 3),
        };
        let words = format!(
            "anything changed by these commands and tools: {}{more}",
            first.join(", ")
        );
        stays.insert(0, words);
    }
    if !stays.is_empty() {
        own = own.child(small("This cannot be undone:", p.warning));
        let more = stays.len().saturating_sub(SAID);
        stays.truncate(SAID);
        stays.extend((more > 0).then(|| format!("and {more} more")));
        let lines = stays.into_iter().map(|own| {
            let own = small(format!("· {own}"), p.text);
            own.wrap_anywhere().w_full()
        });
        let most = (cx.window_size().1 * 0.2).max(48.0);
        let port = col().w_full().max_h(most).min_h(0.0);
        let lines = col().w_full().gap(2.0).children(lines);
        own = own.child(scroller("rewind-stays").build::<App>(p, port, lines));
    }
    let words = match back.files.len() {
        0 => "No file will be restored.".to_owned(),
        _ => {
            let names = back.files.iter().take(6);
            let names: Vec<String> = names.map(|own| one_row(&own.to_string_lossy())).collect();
            let more = match back.files.len() {
                0..=6 => String::new(),
                all => format!(" and {} more", all - 6),
            };
            format!("These files will be restored: {}{more}", names.join(", "))
        }
    };
    own.child(
        small(words, p.muted)
            .key("rewind-files-said")
            .wrap_anywhere()
            .w_full(),
    )
}

pub fn export(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let k = &kit(p);
    let title = "Export the conversation";
    let what = "The Markdown file contains your messages, the answers, the commands and the \
                names of edited files. Keys and names in the conversation are not removed.";
    let field = style::field(&app.past.export, style::UI)
        .key(EXPORT)
        .label("File path")
        .single_line()
        .w_full()
        .px(8.0)
        .py(7.0)
        .radius(6.0)
        .fill(p.bg_base)
        .border(1.0, p.border)
        .color(p.text)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.past.export)
        .on_submit(App::export);
    let mut words = col().w_full().padding(16.0).gap(10.0);
    words = words.child(text(title).font(BODY_MED).color(p.text));
    words = words.child(quiet(p, what).key("export-what").wrap().w_full());
    words = words.child(field);
    if let Some(why) = &app.past.not_written {
        let why = small(printable(why), p.danger)
            .key("export-why")
            .role("status");
        words = words.child(why.wrap_anywhere().w_full());
    }
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_export)
        .build(k)
        .key("export-cancel");
    let yes = button("Export", ButtonVariant::Contrast)
        .disabled(app.past.writes)
        .on_press(App::export)
        .build(k)
        .key("export-yes");
    let foot = row().w_full().padding(16.0).gap(8.0);
    let card = dialog_card(p, DialogKind::Form)
        .key("export")
        .role("dialog")
        .label(title)
        .described_by("export-what")
        .modal_tx(true, App::leave_export)
        .child(words)
        .child(foot.child(spacer()).child(cancel).child(yes));
    let window = dialog_window(cx, 1.0);
    sized_modal("export", p, DialogSize::Normal, Fit::Content, window, card)
}

/// The page of the settings with what the sessions used.
pub fn usage(app: &App, p: &Pal) -> El {
    let at = DAYS.iter().position(|own| own.0 == app.past.days);
    let names = DAYS.map(|own| own.1);
    let days = SegmentedControl::new(&names, at)
        .label("Time")
        .fit()
        .on_pick(|app: &mut App, at: usize, tx: &mut Tx| {
            app.look_spending(DAYS[at.min(DAYS.len() - 1)].0);
            tx.instant();
        })
        .build(&kit(p))
        .key("usage-days");
    let own = col().w_full().gap(12.0).child(row().child(days));
    let what = "From the sessions saved on this machine, without side chats and deleted \
                sessions. A cost is shown only for the model that a profile names, if the \
                profile sets a price.";
    let own = own.child(quiet(p, what).wrap().w_full());
    match &app.past.spending {
        None | Some(Known::Asked) => {
            own.child(status_row(p, "usage-loading", "Reading your sessions"))
        }
        Some(Known::Failed(why)) => {
            own.child(small(printable(why), p.danger).wrap_anywhere().w_full())
        }
        Some(Known::Is(all)) => own.children(spent(p, all, app.width.get() < NARROW)),
    }
}

/// Whether the engine told a price for all of `rows`, for some, or for none, and what it comes to.
fn cost(rows: &[&Spent]) -> Option<String> {
    let known: Vec<f64> = rows.iter().filter_map(|own| own.cost).collect();
    if known.is_empty() {
        return None;
    }
    let all: f64 = known.iter().sum();
    let all = match all {
        all if all > 0.0 && all < 0.01 => "under $0.01".into(),
        all => format!("${all:.2}"),
    };
    Some(match known.len() == rows.len() {
        true => all,
        false => format!("{all} and more"),
    })
}

fn sum(rows: &[&Spent], of: fn(&Spent) -> u64) -> u64 {
    rows.iter().map(|own| of(own)).sum()
}

fn spent(p: &Pal, all: &Spending, narrow: bool) -> Vec<El> {
    if all.rows.is_empty() {
        return vec![quiet(p, "No sessions were used in this period.").role("status")];
    }
    let mut out = vec![];
    let rows: Vec<&Spent> = all.rows.iter().collect();
    let mut models: BTreeMap<(&str, &str), Vec<&Spent>> = BTreeMap::new();
    let mut days: BTreeMap<&str, Vec<&Spent>> = BTreeMap::new();
    for own in &rows {
        let model = (own.model.as_str(), own.profile.as_str());
        models.entry(model).or_default().push(own);
        days.entry(&own.day).or_default().push(own);
    }
    let mut by_model: Vec<(String, Vec<&Spent>)> = models
        .into_iter()
        .map(|((model, profile), own)| {
            let name = match profile {
                "" => one_row(model),
                profile => format!("{} · {}", one_row(model), one_row(profile)),
            };
            (name, own)
        })
        .collect();
    let total = |own: &[&Spent]| sum(own, |own| own.input + own.output);
    by_model.sort_by_key(|(_, own)| std::cmp::Reverse(total(own)));
    let by_day = days.into_iter().rev();
    let by_day: Vec<(String, Vec<&Spent>)> = by_day.map(|(day, own)| (one_row(day), own)).collect();
    let whole = vec![("All".to_owned(), rows)];
    out.push(table(
        p,
        "usage-models",
        ("Model", narrow),
        &by_model,
        &whole,
    ));
    out.push(table(p, "usage-by-day", ("Day", narrow), &by_day, &[]));
    if all.cut {
        let words = "Some sessions couldn't be read in time, so the real numbers are higher.";
        out.push(small(words, p.warning).role("status").wrap().w_full());
    }
    out
}

/// A row for each of `rows`, with a bar for its share of the tokens.
fn table(
    p: &Pal,
    key: &'static str,
    (first, narrow): (&'static str, bool),
    rows: &[(String, Vec<&Spent>)],
    last: &[(String, Vec<&Spent>)],
) -> El {
    let cell = |words: String, ink: Color| {
        let own = row().w(56.0).shrink_by(0.0).justify_end();
        own.child(small(words, ink))
    };
    let heads = ["Requests", "Input", "Cached", "Output", "Cost"];
    let head = row()
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(6.0)
        .a11y_hidden()
        .child(small(first, p.muted).grow(1.0).shrink().min_w(0.0))
        .children(heads.map(|own| cell(own.into(), p.muted)));
    let most = |own: &[&Spent]| sum(own, |own| own.input + own.output);
    let most = rows.iter().map(|(_, own)| most(own)).max().unwrap_or(0);
    let line = |at: usize, name: &str, own: &[&Spent], bar: bool| {
        let [requests, input, cached, output] = [
            sum(own, |own| own.requests),
            sum(own, |own| own.input),
            sum(own, |own| own.cached),
            sum(own, |own| own.output),
        ];
        let cost = cost(own);
        let told = cost.clone().map(|own| format!(", {own}"));
        let label = format!(
            "{name}: {requests} requests, {} input tokens, {} of them cached, {} output tokens{}",
            words::tokens(input),
            words::tokens(cached),
            words::tokens(output),
            told.unwrap_or_default()
        );
        let share = (input + output) as f32 / most.max(1) as f32;
        let named = text(name.to_owned()).font(style::UI).color(p.text);
        let named = named.truncate();
        // In a narrow window the numbers have a line of their own.
        let (above, beside) = match narrow {
            true => (Some(row().w_full().child(named)), spacer()),
            false => (None, named.grow(1.0).shrink().min_w(0.0)),
        };
        let line = row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(beside)
            .child(cell(requests.to_string(), p.text))
            .child(cell(words::tokens(input), p.text))
            .child(cell(words::tokens(cached), p.muted))
            .child(cell(words::tokens(output), p.text))
            .child(cell(cost.unwrap_or_else(|| "–".into()), p.text));
        let track = bar.then(|| {
            let full = row().h(3.0).radius(1.5).fill(p.accent);
            let rest = (1.0 - share).max(0.0);
            let track = row().w_full().h(3.0).radius(1.5).fill(p.bg_base);
            track
                .child(full.flex_basis(0.0).grow(share.max(0.005)))
                .child(row().flex_basis(0.0).grow(rest))
        });
        col()
            .key(format!("{key}-{at}"))
            .role("row")
            .label(label)
            .w_full()
            .px(12.0)
            .py(6.0)
            .gap(5.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted)
            .children(above)
            .child(line)
            .children(track)
    };
    let all = rows.iter().enumerate();
    let all = all.map(|(at, (name, own))| line(at, name, own, true));
    let end = last
        .iter()
        .map(|(name, own)| line(rows.len(), name, own, false));
    col()
        .key(key)
        .role("table")
        .label(format!("By {}", first.to_lowercase()))
        .w_full()
        .radius(8.0)
        .fill(p.layer1)
        .child(head)
        .children(all)
        .children(end)
}
