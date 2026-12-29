//! The rows around the message box: what waits to be told, what Skel may do, and where the
//! session is at. Each fact has one place, as in the terminal.

use opencode_ui::palette::Pal;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::style;
use rune::Color;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_theme_opencode::icons;
use skel_events::Session;
use skel_events::one_row;
use skel_events::terms;

use super::folder;
use super::parts;
use crate::app::App;
use crate::app::Next;
use crate::app::Stage;
use crate::keys::shortcut;
use crate::talk::Talk;
use crate::words;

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
    let line = |own: &String, when: &str| {
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text("╱").font(style::UI).color(p.accent).a11y_hidden())
            .child(
                text(one_row(own))
                    .font(style::UI)
                    .color(p.text)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
            .child(text(when).font(style::UI_SMALL).color(p.muted))
    };
    let told = talk.told.iter().map(|own| line(own, "sent, not read yet"));
    let held = talk
        .held
        .iter()
        .map(|own| line(own, "waits for the answer · ↑ takes it back"));
    let all = col()
        .key("waiting")
        .role("status")
        .w_full()
        .px(4.0)
        .gap(4.0);
    Some(all.children(told).children(held))
}

/// What Skel may do, in the words of the terminal. What takes a guard away stands out.
pub fn may(session: &Session) -> Vec<(String, bool)> {
    // A guard that the person put on, and how it comes off.
    if session.read_only {
        let words = concat!("read-only · ", shortcut!("shift+r"), " turns it off");
        return vec![(words.into(), false)];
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

/// The row under the box: the folder, what runs in the background, the model and the context.
pub fn place(app: &App, p: &Pal, talk: &Talk) -> El {
    let small = |words: String, ink: Color| text(words).font(style::UI_SMALL).color(ink).truncate();
    let mut bar = row()
        .key("place")
        .w_full()
        .px(4.0)
        .gap(10.0)
        .center_y()
        .h(24.0);
    let cwd = &talk.session.cwd;
    let project = app.project(cwd);
    let place = match app.wide() {
        // The path of a worktree is long, and says less than whose it is.
        _ if project != words::name(cwd) => format!("worktree of {project}"),
        true => folder(app, cwd),
        false => project,
    };
    let mut at = row()
        .gap(4.0)
        .center_y()
        .shrink()
        .min_w(0.0)
        .child(small(place, p.info).key("cwd").help(folder(app, cwd)));
    if let Some(branch) = &app.branch {
        at = at.child(small(format!("on {branch}"), p.muted));
    }
    bar = bar.child(at);
    let behind = talk.feed.background();
    if !behind.is_empty() && app.stage == Stage::Live {
        bar = bar.child(running(app, p, behind.len()));
    }
    bar = bar.child(spacer()).child(model(app, p, talk));
    if let Some(share) = talk.context() {
        let cue = u64::from(talk.session.cue.unwrap_or(85));
        let ink = match share {
            95.. => p.danger,
            share if share >= cue => p.warning,
            _ => p.muted,
        };
        let limit = words::tokens(talk.session.limit.unwrap_or_default());
        let used = words::tokens(talk.usage.context);
        let help = format!("{used} of {limit} tokens. Older context is replaced at the limit.");
        bar = bar.child(
            small(format!("context {share}%"), ink)
                .key("context")
                .help(help),
        );
    }
    bar
}

fn running(app: &App, p: &Pal, count: usize) -> El {
    parts::quiet_button(p, "running-button", format!("○ {count} running"))
        .expanded(app.popup.open_at("running-button"))
        .menu_button("running-button", running_menu)
}

/// What runs in the background, to stop one of it.
pub fn running_menu(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let mut menu = Menu::new("Running in the background").above();
    menu = menu.group("Stop one");
    for own in talk.feed.background() {
        let stops = talk.stopping.contains(&own.id);
        let what = match stops {
            true => format!("{} · stopping", own.what),
            false => own.what,
        };
        menu = menu.item(Item::new(&own.id, what).enabled(!stops));
    }
    popup::open(app, menu, "running-button", tx, |app: &mut App, id, tx| {
        if let Some(id) = id {
            app.stop(id);
            tx.instant();
        }
    });
}

/// What the menu of the model has beside the efforts. No effort is called so.
const ANOTHER: &str = "another model";

/// The model, and how hard it thinks, which can be changed.
fn model(app: &App, p: &Pal, talk: &Talk) -> El {
    let name = one_row(&talk.session.model);
    let said = match &talk.effort {
        Some(effort) => format!("{name} · {}", one_row(effort)),
        None => name,
    };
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
            .item(Item::new("before", "Your previous message").enabled(said))
            .item(Item::new("after", "Your next message").enabled(said))
            .item(Item::new("compact", "Make room in the context").enabled(idle))
            .separator()
            .item(Item::new("answer", "Copy the last answer").enabled(answered))
            .item(Item::new("copy", "Copy the command that resumes it"))
            .item(Item::new("keys", "Keys"))
            .item(Item::new("leave", "Leave the session").enabled(live));
        popup::open(app, menu, "more-button", tx, |app: &mut App, id, tx| {
            match id {
                Some("changes") => app.toggle_changes(tx),
                Some("before") => app.go_before(tx),
                Some("after") => app.go_after(tx),
                Some("compact") => app.compact(tx),
                Some("answer") => app.copy_answer(tx),
                Some("keys") => app.ask_keys(tx),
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
                "edits this folder · asks before more",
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
                "FULL ACCESS · asks first",
            ),
            (
                of("read-only", "on-request", false),
                "reads only · asks before more",
            ),
        ] {
            assert_eq!(own, said);
        }
    }
}
