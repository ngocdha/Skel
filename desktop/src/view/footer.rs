//! The rows around the message box: what waits to be told, what Skel may do, and where the
//! session is at. Each fact has one place, as in the terminal.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::style;
use rune::Color;
use rune::Cursor;
use rune::Drag;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_theme_opencode::icons;
use skel_events::Session;
use skel_events::Usage;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::terms;
use skel_events::window::GitState;

use super::folder;
use super::parts;
use crate::app::App;
use crate::app::Next;
use crate::app::Stage;
use crate::app::held_key;
use crate::keys::ALL;
use crate::keys::CHANGES;
use crate::keys::READ_ONLY;
use crate::talk::Talk;
use crate::words;
use rune_kit::ProgressCircle;

/// Why a request is sent again and when, in the words of the terminal.
pub fn retrying(app: &App, p: &Pal, talk: &Talk) -> Option<El> {
    let (retry, left) = talk.retry(app.now_ms)?;
    // Only the reason is read out: the seconds would be read again and again.
    let what = text(retry.what(&talk.session.route))
        .key("retry-why")
        .role("status")
        .font(style::UI)
        .color(p.text)
        .truncate()
        .shrink()
        .min_w(0.0);
    let when = text(format!("· {} · esc stops it", retry.when(left)))
        .key("retry-when")
        .font(style::UI)
        .color(p.muted);
    let line = row().key("retrying").w_full().px(4.0).gap(4.0).center_y();
    Some(line.child(what).child(when))
}

/// How far a server of the person's own is with reading what it was sent.
pub fn reading(p: &Pal, talk: &Talk) -> Option<El> {
    let said = talk.reading()?;
    // Not read out: it changes several times a second.
    let said = text(said).key("reading-said").font(style::UI_SMALL);
    let line = row().key("reading").w_full().px(4.0).center_y();
    Some(line.child(said.color(p.muted)))
}

/// The command that the turn waits for, and the last line that it printed.
pub fn runs(app: &App, p: &Pal) -> Option<El> {
    let (what, last) = app.waited()?;
    let small = |words: &str, ink: Color| {
        let words = text(words.to_owned()).font(style::UI_SMALL).color(ink);
        words.truncate().shrink().min_w(0.0)
    };
    let own = row().key("runs").w_full().px(4.0).gap(8.0).center_y();
    // Read out, each new line would talk over the one before.
    let own = own.child(small(what, p.text).key("runs-what"));
    let last = (!last.is_empty()).then(|| small(last, p.muted).key("runs-last"));
    Some(own.children(last))
}

/// What was said and is not read yet, and what cannot be said.
pub fn waiting(app: &App, p: &Pal, talk: &Talk) -> Option<El> {
    if app.too_long {
        let why = "This message is longer than 16 MB, which is more than Skel takes at once. Put it \
                   in a file and name that.";
        let why = text(why)
            .key("too-long")
            .role("status")
            .font(style::UI)
            .color(p.danger);
        return Some(why.wrap().w_full().px(4.0));
    }
    let refused = app.no_command.as_ref();
    if let Some((_, why)) = refused.filter(|(own, _)| app.edit.text.trim().starts_with(own)) {
        let why = text(why.clone())
            .key("no-command")
            .role("status")
            .font(style::UI)
            .color(p.danger);
        return Some(why.wrap().w_full().px(4.0));
    }
    if talk.told.is_empty() && talk.held.is_empty() {
        return None;
    }
    let line = |key: String, own: &String, when: &str| {
        row()
            .key(key)
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text("╱").font(style::UI).color(p.accent).a11y_hidden())
            .child(
                text(one_row(own))
                    .role("status")
                    .font(style::UI)
                    .color(p.text)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(text(when).font(style::UI_SMALL).color(p.muted))
    };
    let told = talk.told.iter().enumerate();
    let told = told.map(|(at, own)| line(format!("told-{at}"), own, "sent, not read yet"));
    let held = talk.held.iter().enumerate().map(|(at, own)| {
        let name = short(one_row(own), 40);
        let small = |what: &str, glyph, does: fn(&mut App, usize, &str, &mut Tx)| {
            let (key, own) = (format!("held-{}-{at}", what.to_lowercase()), own.clone());
            let does = move |app: &mut App, tx: &mut Tx| does(app, at, &own, tx);
            parts::small_icon(p, key, format!("{what}: {name}"), glyph, does)
        };
        let edit = small("Edit", &icons::EDIT, App::edit_held).help("Edit");
        let gone = small("Remove", &icons::XMARK_SMALL, App::drop_held).help("Remove");
        let send = small("Send", &icons::ARROW_UP, App::send_held);
        let send = send.help("Send now, which cuts the answer off");
        let grip = (talk.held.len() > 1).then(|| grip(p, at, own, &name));
        let own = line(format!("held-{at}"), own, "waits for the answer");
        // While room is made nothing is read.
        let own = own.child(spacer()).children(grip).child(edit).child(gone);
        own.children(talk.reads().then_some(send))
    });
    let all = col().key("waiting").w_full().px(4.0).gap(4.0);
    Some(all.children(told).children(held))
}

/// What a message that waits is moved by: the arrows, or the pointer.
fn grip(p: &Pal, at: usize, own: &str, name: &str) -> El {
    let (key, text) = (held_key(at), own.to_owned());
    let glyph = &icons::CHEVRON_GRABBER_VERTICAL;
    let label = format!("Move: {name}. Up and down arrows");
    parts::small_icon(p, key, label, glyph, |_, _| {})
        .help("Drag it, or press ↑ ↓")
        .cursor(Cursor::Grab)
        .on_drag(move |app: &mut App, drag: &mut Drag, tx: &mut Tx| app.drag_held(at, drag, tx))
        .on_key(move |app: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            let down = ev.key == Key::Down;
            let moves = ev.mods == rune::Mods::NONE && (down || ev.key == Key::Up);
            if moves {
                app.move_held(at, &text, down, tx);
            }
            moves
        })
}

/// What Skel may do, in the words of the terminal. What takes a guard away stands out.
pub fn may(session: &Session) -> Vec<(String, bool)> {
    // A guard that the person put on, and how it comes off.
    if session.read_only {
        let keys = ALL[READ_ONLY].written();
        return vec![(format!("read-only · {keys} turns it off"), false)];
    }
    let bare = session.sandbox == "danger-full-access";
    let mut said = vec![(terms::writes(&session.sandbox, &session.approvals).0, bare)];
    if session.network && !bare {
        said.push(("network on".into(), true));
    }
    let asks = terms::asks(&session.approvals, &session.sandbox).0;
    said.push((asks, bare && session.approvals == "never"));
    said.retain(|(words, _)| !words.is_empty());
    said
}

/// The row under what is typed, inside the box.
pub fn toolbar(app: &App, p: &Pal) -> Vec<El> {
    // It holds the button that sends at the end of the row.
    let room = || spacer().key("room").h(28.0).min_w(0.0);
    let Some(talk) = &app.talk else {
        let mut all = super::home::chosen(app, p);
        all.push(room());
        return all;
    };
    let mut row = row()
        .key("may")
        .gap(6.0)
        .center_y()
        .min_w(0.0)
        .shrink()
        .px(6.0);
    for (at, (words, loud)) in may(&talk.session).into_iter().enumerate() {
        if at > 0 {
            row = row.child(text("·").font(style::UI_SMALL).color(p.faint).a11y_hidden());
        }
        let ink = if loud { p.warning } else { p.muted };
        row = row.child(text(words).font(style::UI_SMALL).color(ink).truncate());
    }
    vec![row, room()]
}

/// The points between the parts of the row, between the folder and its branch, and beside the words of a
/// button.
const GAP: f32 = 10.0;
const NEAR: f32 = 4.0;
const BESIDE: f32 = 6.0;
/// How large the ring is that shows how full the context is.
const RING: f32 = 12.0;

/// The row under the box: the folder, what runs in the background, the model and the context. Where there
/// is little room, what matters least is said shorter first.
pub fn place(app: &App, p: &Pal, talk: &Talk) -> El {
    let small = |words: String, ink: Color| text(words).font(style::UI_SMALL).color(ink).truncate();
    let cwd = &talk.session.cwd;
    let project = app.project(cwd);
    let places = match app.wide() {
        // The path of a worktree is long, and says less than whose it is.
        _ if project != words::name(cwd) => vec![format!("worktree of {project}")],
        true => vec![folder(app, cwd), project],
        false => vec![project],
    };
    let git = talk.compared.as_ref().and_then(|own| own.git.as_ref());
    let bare = app.branch.as_ref().map(|head| GitState {
        head: head.clone(),
        ..GitState::default()
    });
    let git = git.or(bare.as_ref());
    let branches = git.map(standing).unwrap_or_default();
    let behind = match app.stage {
        Stage::Live => talk.feed.background().len(),
        _ => 0,
    };
    let runs = format!("○ {behind} running");
    let name = one_row(&talk.session.model);
    let models = match &talk.effort {
        Some(effort) => vec![format!("{name} · {}", one_row(effort)), name],
        None => vec![name],
    };
    let share = talk.context();
    let shares = share.map(|share| [format!("context {share}%"), format!("{share}%")]);
    let shares = shares.into_iter().flatten().collect::<Vec<_>>();

    let said = |all: &[String], weights: [u8; 2], more: f32| -> Vec<(u8, f32)> {
        let all = all.iter().map(|own| wide(own) + more);
        weights.into_iter().zip(all).collect()
    };
    let branch = branches.iter().map(|own| {
        let around = if own.head.is_empty() { 0.0 } else { NEAR };
        let counts = wide(&own.loud) + wide(&own.quiet);
        let near = if counts > 0.0 { NEAR } else { 0.0 };
        (own.weight, wide(&own.head) + counts + around + near)
    });
    let running = (behind > 0).then(|| (15, wide(&runs) + GAP + 2.0 * BESIDE));
    // What the terminal says first shorter goes first here too.
    let parts = [
        said(&places, [4, 30], 0.0),
        branch.collect(),
        running.into_iter().collect(),
        said(&models, [6, 12], GAP + 2.0 * BESIDE),
        said(&shares, [7, 20], GAP + RING + BESIDE),
    ];
    // Between both sides there is one more gap, and the row keeps clear of the ends of the box.
    let row_wide = super::middle(app).min(session_view::style::dock_w()) - 24.0;
    let ways = fit(&parts, row_wide - 2.0 * NEAR - GAP);
    let way = |all: &[String], part: usize| all.get(ways[part]).cloned().unwrap_or_default();

    let mut at = row().gap(NEAR).center_y().shrink().min_w(0.0);
    let whole = folder(app, cwd);
    at = at.child(small(way(&places, 0), p.info).key("cwd").help(whole));
    if let Some(own) = branches.get(ways[1]).filter(|own| !own.head.is_empty()) {
        let ink = match git {
            Some(git) if git.detached => p.warning,
            _ => p.muted,
        };
        // The arrows alone say little to someone who never saw them, and a name can be cut.
        let whole = &branches[0];
        let whole = format!("{} {}{}", whole.head, whole.loud, whole.quiet);
        let whole = whole.trim_end().to_owned();
        let head = small(own.head.clone(), ink).key("branch");
        let both = row()
            .key("branch-button")
            .role("button")
            .label(format!("{whole}. Show the changes"))
            .help(whole.clone())
            .help_keys(ALL[CHANGES].caps())
            .gap(NEAR)
            .center_y()
            .h(24.0)
            .radius(4.0)
            .shrink()
            .min_w(0.0)
            .focusable(true)
            .focus_default(p)
            .hover(p.hover)
            .press(p.pressed)
            .on_press(App::toggle_changes);
        at = at.child(both.child(head).children(counts(p, own, whole)));
    }
    let mut bar = row()
        .key("place")
        .w_full()
        .px(NEAR)
        .gap(GAP)
        .center_y()
        .h(24.0)
        .child(at);
    if behind > 0 {
        bar = bar.child(running_button(p, runs));
    }
    bar = bar.child(spacer()).child(model(app, p, way(&models, 3)));
    if let Some(share) = share {
        let cue = u64::from(talk.session.cue.unwrap_or(85));
        let ink = match share {
            95.. => p.danger,
            share if share >= cue => p.warning,
            _ => p.muted,
        };
        let limit = words::tokens(talk.session.limit.unwrap_or_default());
        let used = words::tokens(talk.usage.context);
        let help = format!("{used} of {limit} tokens");
        let ring = ProgressCircle::new(share as f32 / 100.0)
            .size(RING)
            .thickness(1.5)
            .color(ink)
            // An empty one has to be seen too.
            .track_color(p.border)
            .build(&kit(p))
            .a11y_hidden();
        let own = row()
            .key("context")
            .role("button")
            .label(format!("context {share}%"))
            .help(help)
            .gap(BESIDE)
            .center_y()
            .h(24.0)
            .radius(4.0)
            .focusable(true)
            .focus_default(p)
            .hover(p.hover)
            .press(p.pressed)
            .expanded(app.popup.open_at("context"))
            .menu_button("context", context_menu)
            .child(ring)
            .child(small(way(&shares, 4), ink));
        bar = bar.child(own);
    }
    bar
}

/// Tokens as they are read: what went in, how much of that the server had already, and what came out.
fn used(own: &Usage) -> String {
    let [input, cached, output] = [own.input, own.cached, own.output].map(words::tokens);
    match own.cached {
        0 => format!("{input} in, {output} out"),
        _ => format!("{input} in ({cached} cached), {output} out"),
    }
}

/// How much there is left before older context is replaced. That was counted, and is no estimate.
pub fn left(talk: &Talk) -> String {
    let limit = talk.session.limit.unwrap_or_default();
    match limit.saturating_sub(talk.usage.context) {
        0 => "nothing: older context is replaced with the next step".into(),
        left => format!("{} before older context is replaced", words::tokens(left)),
    }
}

/// What the context and the session came to, and the way to make room.
pub fn context_menu(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let mut menu = Menu::new("Context").above();
    if let (Some(share), Some(limit)) = (talk.context(), talk.session.limit) {
        let [now, limit] = [talk.usage.context, limit].map(words::tokens);
        menu = menu.group(format!("{share}% used: {now} of {limit} tokens"));
        menu = menu.group(format!("Left: {}", left(talk)));
    }
    if let Some(parts) = talk.parts {
        menu = menu.separator().group("What is in it, by an estimate");
        for (name, tokens) in parts.named().into_iter().filter(|(_, own)| *own > 0) {
            menu = menu.group(format!("{name}: about {}", words::tokens(tokens)));
        }
        menu = menu.separator();
    }
    if let Some(last) = talk.last_turn().filter(|own| own.input + own.output > 0) {
        let what = if talk.running() {
            "This turn"
        } else {
            "Last turn"
        };
        menu = menu.group(format!("{what}: {}", used(&last)));
    }
    if talk.usage.input + talk.usage.output > 0 {
        menu = menu.group(format!("Session: {}", used(&talk.usage)));
    }
    if let Some(speed) = talk.speed {
        menu = menu.group(format!("Last answer: {speed} tokens a second"));
    }
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    for own in talk.limits.iter().flat_map(|own| &own.0) {
        let left = own.left(now).map(|left| format!(", new in {left}"));
        let (name, left) = (own.name(), left.unwrap_or_default());
        menu = menu.group(format!("Plan, {name}: {}% used{left}", own.used));
    }
    let idle = app.stage == Stage::Live && !talk.running();
    let room = Item::new("compact", "Make room now").enabled(idle);
    let menu = menu.item(room);
    popup::open(app, menu, "context", tx, |app: &mut App, id, tx| {
        if id.is_some() {
            app.compact(tx);
        }
        tx.instant();
    });
}

/// The width of these words as they are drawn.
fn wide(words: &str) -> f32 {
    rune::text::measure(words, &[], style::UI_SMALL, None)
        .0
        .ceil()
}

/// Which way each part of a row is said, so that all of them have room. A part has the width of each way,
/// the longest first, and how much it matters that it is not said shorter.
fn fit(parts: &[Vec<(u8, f32)>], room: f32) -> Vec<usize> {
    let mut ways = vec![0; parts.len()];
    loop {
        let each = parts.iter().zip(&ways);
        let all: f32 = each
            .clone()
            .filter_map(|(own, way)| Some(own.get(*way)?.1))
            .sum();
        if all <= room {
            return ways;
        }
        let shorter = each
            .enumerate()
            .filter(|(_, (own, way))| **way + 1 < own.len());
        let least = shorter.min_by_key(|(_, (own, way))| own[**way].0);
        let Some((part, _)) = least else {
            return ways;
        };
        ways[part] += 1;
    }
}

/// One way to say how a branch stands.
#[derive(Clone, Debug, Default, PartialEq)]
struct Standing {
    /// How much it matters that it is not said shorter.
    weight: u8,
    head: String,
    /// What is in conflict, which stands out.
    loud: String,
    quiet: String,
}

/// The branch, what is not committed, and the commits that it is ahead and behind: as the terminal says it
/// and the longest way first. The last one says nothing.
fn standing(git: &GitState) -> Vec<Standing> {
    let said = |lead: &str, all: &[(usize, &str)]| {
        let all = all.iter().filter(|(count, _)| *count > 0);
        let all: Vec<String> = all.map(|(count, what)| format!("{count} {what}")).collect();
        match all.is_empty() {
            true => String::new(),
            false => format!("{lead}{}", all.join(", ")),
        }
    };
    let loud = said("· ", &[(git.conflicted, "in conflict")]);
    let counts = said(
        if loud.is_empty() { "· " } else { ", " },
        &[
            (git.staged, "staged"),
            (git.changed, "changed"),
            (git.untracked, "new"),
        ],
    );
    let all = git.conflicted + git.staged + git.changed + git.untracked;
    let total = said("· ", &[(all, "changed")]);
    let words = said(" · ", &[(git.ahead, "ahead"), (git.behind, "behind")]);
    let mut arrows = String::new();
    for (count, mark) in [(git.ahead, "↑"), (git.behind, "↓")] {
        if count > 0 {
            arrows.push_str(&format!(" {mark}{count}"));
        }
    }
    let head = one_row(&git.head);
    let short = match head.char_indices().nth(16) {
        Some(_) => format!("{}…", head.chars().take(15).collect::<String>()),
        None => head.clone(),
    };
    let way = |weight, head: &str, loud: &str, quiet: String| Standing {
        weight,
        head: format!("on {head}"),
        loud: loud.into(),
        // Without a count before them there is no gap to keep.
        quiet: match loud.is_empty() {
            true => quiet.trim_start().into(),
            false => quiet,
        },
    };
    vec![
        way(0, &head, &loud, format!("{counts}{words}")),
        way(1, &head, &loud, format!("{counts}{arrows}")),
        way(2, &head, "", format!("{total}{arrows}")),
        way(6, &short, "", total),
        way(8, &short, "", String::new()),
        Standing::default(),
    ]
}

/// The counts of a branch, if it has any. `whole` is all of them in words.
fn counts(p: &Pal, own: &Standing, whole: String) -> Option<El> {
    let small = |words: &str, ink: Color| {
        let own = text(words.to_owned()).font(style::UI_SMALL).color(ink);
        (!words.is_empty()).then_some(own)
    };
    let said = [small(&own.loud, p.danger), small(&own.quiet, p.muted)];
    let said: Vec<El> = said.into_iter().flatten().collect();
    let git = row().key("git").label(whole.clone()).help(whole);
    (!said.is_empty()).then(|| git.children(said))
}

/// What runs in the background, which the overview has with its output and a button that stops it.
fn running_button(p: &Pal, words: String) -> El {
    parts::quiet_button(p, "running-button", words)
        .help("What runs in the background")
        .on_press(App::open_overview)
}

/// What the menu of the model has beside the efforts. No effort is called so.
const ANOTHER: &str = "another model";

/// The model, and how hard it thinks, which can be changed.
fn model(app: &App, p: &Pal, said: String) -> El {
    if app.stage != Stage::Live {
        return text(said)
            .key("model")
            .font(style::UI_SMALL)
            .color(p.muted)
            .truncate();
    }
    parts::quiet_button(p, "effort-button", said)
        .help("The model, and how hard it thinks")
        .expanded(app.popup.open_at("effort-button"))
        .menu_button("effort-button", effort_menu)
}

/// How hard the model can think, to choose from.
pub fn effort_menu(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let mut menu = Menu::new("Model").above();
    if !talk.session.efforts.is_empty() {
        menu = menu.group("Effort, from the next turn on");
    }
    for (effort, what) in &talk.session.efforts {
        let chosen = talk.effort.as_ref() == Some(effort);
        let mut own = Item::new(effort, one_row(effort)).radio(chosen);
        if !what.is_empty() {
            own = own.note(one_row(what));
        }
        menu = menu.item(own);
    }
    let another = Item::new(ANOTHER, "Another model");
    let menu = menu.separator();
    let menu = menu.item(another.note("in a new session"));
    popup::open(app, menu, "effort-button", tx, |app: &mut App, id, tx| {
        match id {
            Some(ANOTHER) => app.pick_model(tx),
            Some(id) => app.set_effort(id),
            None => {}
        }
        tx.instant();
    });
}

/// What can be done with the whole session.
pub fn more(p: &Pal) -> El {
    parts::icon_button(
        p,
        "more-button",
        "Session menu",
        &icons::OUTLINE_DOTS,
        |_, _| {},
    )
    .menu_button("more-button", |app: &mut App, tx: &mut Tx| {
        let live = app.stage == Stage::Live;
        let idle = live && app.talk.as_ref().is_some_and(|talk| !talk.running());
        let answered = app.talk.as_ref().is_some_and(|talk| talk.answer.is_some());
        let said = app.has_own_messages();
        let menu = Menu::new("Session")
            .item(Item::new("changes", "Changes"))
            .item(Item::new("files", "Files of the folder"))
            .item(Item::new("overview", "Overview"))
            .item(Item::new("before", "Your previous message").enabled(said))
            .item(Item::new("after", "Your next message").enabled(said))
            .item(Item::new("follow", "Follow new output").checked(!app.stays))
            .item(Item::new("compact", "Make room in the context").enabled(idle))
            .separator()
            .item(Item::new("answer", "Copy the last answer").enabled(answered))
            .item(Item::new("copy", "Copy the command that resumes it"))
            .item(Item::new("rename", "Rename").enabled(app.is_listed()))
            .item(Item::new("keys", "Keys"))
            .item(Item::new("leave", "Leave the session").enabled(live));
        popup::open(app, menu, "more-button", tx, |app: &mut App, id, tx| {
            match id {
                Some("changes") => app.toggle_changes(tx),
                Some("files") => app.open_tree(tx),
                Some("follow") => app.toggle_follow(tx),
                Some("overview") => app.open_overview(tx),
                Some("before") => app.go_before(tx),
                Some("after") => app.go_after(tx),
                Some("compact") => app.compact(tx),
                Some("answer") => app.copy_answer(tx),
                Some("keys") => app.ask_keys(tx),
                Some("rename") => app.ask_own_name(tx),
                Some("copy") => {
                    if let Some(talk) = &app.talk {
                        tx.copy(talk.session.resume());
                    }
                }
                Some("leave") => app.go(Next::Home, tx),
                _ => {}
            }
            tx.instant();
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_branch_has_is_said_as_in_the_terminal() {
        let of = |git: &GitState| {
            let all = standing(git).into_iter();
            all.map(|own| {
                format!("{} {}{}", own.head, own.loud, own.quiet)
                    .trim()
                    .to_owned()
            })
            .collect::<Vec<_>>()
        };
        let git = GitState {
            head: "skel/fix-the-parser".into(),
            ahead: 1,
            behind: 2,
            staged: 3,
            changed: 4,
            untracked: 5,
            conflicted: 6,
            ..GitState::default()
        };
        assert_eq!(
            of(&git),
            [
                "on skel/fix-the-parser · 6 in conflict, 3 staged, 4 changed, 5 new · 1 ahead, 2 behind",
                "on skel/fix-the-parser · 6 in conflict, 3 staged, 4 changed, 5 new ↑1 ↓2",
                "on skel/fix-the-parser · 18 changed ↑1 ↓2",
                "on skel/fix-the-pa… · 18 changed",
                "on skel/fix-the-pa…",
                "",
            ]
        );
        assert_eq!(standing(&git)[0].loud, "· 6 in conflict");
        let git = GitState {
            head: "main".into(),
            conflicted: 1,
            behind: 1,
            ..GitState::default()
        };
        assert_eq!(
            of(&git)[..2],
            [
                "on main · 1 in conflict · 1 behind",
                "on main · 1 in conflict ↓1"
            ]
        );
        let git = GitState {
            conflicted: 0,
            ..git
        };
        assert_eq!(
            of(&git)[..3],
            ["on main · 1 behind", "on main ↓1", "on main ↓1"]
        );
        // Of a clean branch there is nothing more to say.
        let git = GitState { behind: 0, ..git };
        assert!(of(&git)[..5].iter().all(|own| own == "on main"));
    }

    #[test]
    fn what_matters_least_is_said_shorter_first() {
        let parts = [
            vec![(4, 100.0), (30, 40.0)],
            vec![(0, 90.0), (2, 50.0), (8, 0.0)],
            vec![],
            vec![(6, 60.0)],
        ];
        for (room, ways) in [
            (250.0, [0, 0, 0, 0]),
            (249.0, [0, 1, 0, 0]),
            (209.0, [0, 2, 0, 0]),
            (159.0, [1, 2, 0, 0]),
            // Nothing is left to be said shorter.
            (10.0, [1, 2, 0, 0]),
        ] {
            assert_eq!(fit(&parts, room), ways, "{room}");
        }
    }

    #[test]
    fn what_takes_a_guard_away_stands_out() {
        let of = |sandbox: &str, approvals: &str, network| {
            let session = Session {
                sandbox: sandbox.into(),
                approvals: approvals.into(),
                network,
                ..Session::default()
            };
            let said = may(&session).into_iter();
            said.map(|(words, loud)| if loud { words.to_uppercase() } else { words })
                .collect::<Vec<_>>()
                .join(" · ")
        };
        for (own, said) in [
            (
                of("workspace-write", "on-request", false),
                "edits this folder · asks for other approvals",
            ),
            (
                of("workspace-write", "never", true),
                "edits this folder · NETWORK ON · never asks",
            ),
            (
                of("danger-full-access", "never", true),
                "FULL ACCESS · NEVER ASKS",
            ),
            (
                of("danger-full-access", "untrusted", true),
                "FULL ACCESS · asks before edits",
            ),
            (
                of("read-only", "on-request", false),
                "reads only · asks for other approvals",
            ),
        ] {
            assert_eq!(own, said);
        }
    }
}
