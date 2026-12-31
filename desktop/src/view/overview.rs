//! The session at a glance: what runs with a button that stops it, the files that changed, and what is
//! said of the rest. What that is, is in `overview.rs`.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::Color;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use skel_events::attention::short;
use skel_events::one_row;

use super::folder;
use crate::app::App;
use crate::app::Part;
use crate::app::parts;
use crate::app::stands;
use crate::feed::Running;
use crate::talk::Talk;

/// How wide the names of the facts are.
const NAMES: f32 = 116.0;
/// The most files that are named. The changes have all of them.
const FILES: usize = 12;
/// The most of a command and of its last line, in bytes.
const COMMAND: usize = 400;

pub fn body(app: &App, p: &Pal, scrolls: String) -> El {
    let mut all = col().w_full().px(16.0).pt(12.0).pb(24.0).gap(20.0);
    if let Some(talk) = &app.talk {
        all = all
            .child(running(app, p, talk))
            .child(changed(app, p, talk));
        all = all.children(parts(app, talk).iter().map(|own| part(p, own)));
    }
    let port = col().w_full().grow(1.0).min_h(0.0);
    scroller(scrolls).build::<App>(p, port, all)
}

fn section(p: &Pal, name: &'static str) -> El {
    let head = text(name).role("heading").font(style::UI_MED).color(p.text);
    let own = col().key(format!("overview-{}", name.replace(' ', "-")));
    own.role("group").label(name).w_full().gap(6.0).child(head)
}

fn small(words: String, ink: Color) -> El {
    text(words).font(style::UI_SMALL).color(ink)
}

fn part(p: &Pal, own: &Part) -> El {
    let facts = own.facts.iter().map(|own| {
        let ink = if own.loud { p.warning } else { p.text };
        let name = small(own.name.into(), p.muted).w(NAMES).shrink_by(0.0);
        let words = small(own.words.clone(), ink)
            .selectable(true)
            .wrap_anywhere();
        let line = row().w_full().gap(8.0).items_start();
        line.child(name).child(words.grow(1.0).shrink().min_w(0.0))
    });
    section(p, own.name).children(facts)
}

/// The commands that run, those that the turn waits for first, and those that ended in the background.
fn running(app: &App, p: &Pal, talk: &Talk) -> El {
    let own = section(p, "Commands");
    let (awaited, behind) = (talk.feed.awaited(), talk.feed.background());
    let past: Vec<&Running> = talk.feed.past().collect();
    if awaited.is_empty() && behind.is_empty() && past.is_empty() {
        return own.child(small("Nothing is running.".into(), p.muted).key("overview-idle"));
    }
    own.children(awaited.iter().map(|own| command(app, p, talk, own, false)))
        .children(behind.iter().map(|own| command(app, p, talk, own, true)))
        .children(past.into_iter().map(|own| command(app, p, talk, own, true)))
}

fn command(app: &App, p: &Pal, talk: &Talk, own: &Running, aside: bool) -> El {
    let k = &kit(p);
    let stopping = talk.stopping.contains(&own.id);
    let what = short(own.what.clone(), COMMAND);
    let mut how = stands(own, stopping, app.now_ms);
    if !aside {
        how.push_str(" · Skel is waiting for it");
    }
    let failed = own
        .ended
        .as_ref()
        .is_some_and(|(how, _)| how.contains("exit"));
    let ink = match own.ended {
        _ if failed => p.danger,
        None => p.info,
        Some(_) => p.muted,
    };
    let name = short(one_row(&own.what), 60);
    let id = own.id.clone();
    let output = button("Output", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| app.open_output(&id, tx))
        .build(k)
        .key("output")
        .label(format!("Output of {name}"));
    let id = own.id.clone();
    // One that the turn waits for is stopped with the turn.
    let stops = aside && own.ended.is_none();
    let stop = stops.then(|| {
        button("Stop", ButtonVariant::Ghost)
            .disabled(stopping)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                app.stop(&id);
                tx.instant();
            })
            .build(k)
            .key("stop")
            .label(format!("Stop {name}"))
    });
    let last = (!own.last.is_empty()).then(|| {
        let last = text(short(own.last.clone(), COMMAND)).font(style::CODE);
        last.color(p.muted).truncate().w_full()
    });
    let what = text(what).font(style::CODE).color(p.text);
    let head = row().w_full().gap(4.0).center_y();
    let head = head
        // The seconds would be read out again and again.
        .child(small(how, ink).truncate().shrink().min_w(0.0))
        .child(spacer())
        .child(output)
        .children(stop);
    let which = if own.ended.is_some() { "past" } else { "runs" };
    col()
        .key(format!("{which}-{}", own.id))
        .role("group")
        .label(name)
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(4.0)
        .radius(8.0)
        .fill(p.layer1)
        .child(what.wrap_anywhere().max_lines(3).w_full())
        .children(last)
        .child(head)
}

fn changed(app: &App, p: &Pal, talk: &Talk) -> El {
    let own = section(p, "Changed files");
    let files = talk.changed_files();
    if files.is_empty() {
        return own.child(small("None that Skel knows of.".into(), p.muted));
    }
    let count = files.len();
    let cwd = &talk.session.cwd;
    let rows = files.into_iter().take(FILES).enumerate().map(|(at, path)| {
        let inside = path.strip_prefix(cwd).ok();
        let shown = match inside {
            Some(own) => one_row(&own.to_string_lossy()),
            None => folder(app, path),
        };
        let words = small(shown.clone(), p.text).truncate_middle();
        let line = row()
            .key(format!("changed-{at}"))
            .w_full()
            .min_h(24.0)
            .center_y();
        let line = line.child(words.shrink().min_w(0.0));
        let path = path.to_owned();
        // One outside of the session's folder is not opened.
        match inside {
            None => line,
            Some(_) => line
                .role("button")
                .label(format!("Open {shown}"))
                .px(6.0)
                .radius(6.0)
                .focusable(true)
                .focus_default(p)
                .hover(p.hover)
                .press(p.pressed)
                .on_press(move |app: &mut App, tx: &mut Tx| app.open_file(&path, None, tx)),
        }
    });
    let words = match count {
        0..=FILES => "Show the changes".to_owned(),
        _ => format!("Show the changes in all {count} files"),
    };
    let all = button(words, ButtonVariant::Ghost)
        .on_press(|app: &mut App, tx: &mut Tx| app.choose_tab(None, tx))
        .build(&kit(p))
        .key("overview-changes");
    own.child(col().w_full().children(rows))
        .child(row().w_full().child(all))
}
