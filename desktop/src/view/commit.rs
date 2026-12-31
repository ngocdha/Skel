//! The commit under the changes: a row with the branch, and the form that it opens to.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::button;
use rune::Color;
use rune::El;
use rune::TextEdit;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use skel_events::commit::Committed;
use skel_events::commit::Loose;
use skel_events::commit::Uncommitted;
use skel_events::one_row;
use skel_events::printable;

use super::parts;
use crate::app::App;
use crate::app::BRANCH;
use crate::app::MESSAGE;
use crate::app::Stage;
use crate::app::committed_words;
use crate::app::file_key;
use crate::changes::near_name;
use crate::talk::Talk;

/// The height of a file in the list, and the most of the window that the list takes.
const FILE: f32 = 26.0;
const SHARE: f32 = 0.2;
/// The most files that are listed. All of them are committed all the same, and it says how many.
const MOST: usize = 500;

fn small(words: impl Into<String>, ink: Color) -> El {
    text(words.into()).font(style::UI_SMALL).color(ink)
}

pub fn view(app: &App, p: &Pal, talk: &Talk) -> Option<El> {
    let own = talk.uncommitted().filter(|_| app.stage == Stage::Live)?;
    let commit = &talk.review.commit;
    let nothing = own.files.is_empty() && own.branches.is_empty();
    if nothing && commit.said.is_none() {
        return None;
    }
    let mut all = col()
        .key("commit-bar")
        .role("group")
        .label("Commit")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(6.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    if let Some(said) = &commit.said {
        all = all.child(became(p, said));
    }
    if commit.open {
        return Some(form(app, p, talk, own, all));
    }
    if let Some(why) = own.blocked.as_deref().filter(|_| !own.files.is_empty()) {
        let why = small(printable(why), p.muted).key("commit-blocked");
        all = all.child(why.wrap().w_full());
    }
    let count = talk.to_commit().len();
    let words = match count {
        _ if commit.works => "Git is working".into(),
        0 => "Commit".into(),
        1 => "Commit 1 file".into(),
        count => format!("Commit {count} files"),
    };
    let open = button(words, ButtonVariant::Neutral)
        .disabled(commit.works || !app.can_commit())
        .on_press(App::toggle_commit)
        .build(&kit(p))
        .key("commit-open");
    let line = row().w_full().gap(8.0).center_y();
    let line = line.child(place(p, own)).child(spacer());
    let any = !own.files.is_empty();
    Some(all.child(line.children(any.then_some(open))))
}

/// The branch, which opens to the others.
fn place(p: &Pal, own: &Uncommitted) -> El {
    let on = match &own.branch {
        Some(branch) => one_row(branch),
        None => "No branch".into(),
    };
    parts::short_choice(p, "commit-place", "Branch", on)
        .shrink()
        .min_w(48.0)
        .menu_button("commit-place", branches)
}

fn branches(app: &mut App, tx: &mut Tx) {
    let Some(talk) = &app.talk else { return };
    let Some(own) = talk.uncommitted() else {
        return;
    };
    let can = own.blocked.is_none() && !talk.running() && !talk.review.commit.works;
    let anew = talk.review.commit.fresh.is_some();
    let mut menu = Menu::new("Branch").above();
    if let Some(branch) = &own.branch {
        let here = Item::new("here", one_row(branch)).radio(!anew);
        menu = menu.item(here);
    }
    let fresh = Item::new("anew", "Commit on a new branch");
    menu = menu.item(fresh.radio(anew).enabled(can && !own.files.is_empty()));
    if !own.branches.is_empty() {
        menu = menu.group("Switch to another branch");
    }
    let all = own.branches.clone();
    for (at, branch) in all.iter().enumerate() {
        menu = menu.item(Item::new(format!("to-{at}"), one_row(branch)).enabled(can));
    }
    popup::open(
        app,
        menu,
        "commit-place",
        tx,
        move |app: &mut App, id, tx| {
            let to = id.and_then(|id| id.strip_prefix("to-")?.parse::<usize>().ok());
            let open = |app: &App| {
                let talk = app.talk.as_ref();
                talk.is_some_and(|own| own.review.commit.open)
            };
            match (id, to.and_then(|at| all.get(at))) {
                (_, Some(branch)) => app.switch_branch(branch, tx),
                (Some("here"), _) => app.commit_anew(false, tx),
                (Some("anew"), _) => {
                    if !open(app) {
                        app.toggle_commit(tx);
                    }
                    app.commit_anew(true, tx);
                }
                _ => {}
            }
            tx.instant();
        },
    );
}

/// What became of the last one, and how to push it.
fn became(p: &Pal, said: &Committed) -> El {
    let ink = match said {
        Committed::Refused { .. } => p.danger,
        _ => p.success,
    };
    let words = small(committed_words(said), ink).key("commit-said");
    let own = col().w_full().gap(4.0);
    let own = own.child(words.role("status").wrap_anywhere().w_full());
    let Committed::Done { push, .. } = said else {
        return own;
    };
    let push = one_row(push);
    let copied = push.clone();
    let shown = text(push).font(style::CODE).color(p.text).truncate();
    let copy = parts::quiet_button(p, "commit-push", "Copy".into())
        .label("Copy the command that pushes it")
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(copied.clone());
            app.mention("Copied", tx);
        });
    let line = row().w_full().gap(8.0).center_y();
    own.child(
        line.child(small("To push it:", p.muted).shrink_by(0.0))
            .child(shown.shrink().min_w(0.0))
            .child(copy.shrink_by(0.0)),
    )
}

fn form(app: &App, p: &Pal, talk: &Talk, own: &Uncommitted, all: El) -> El {
    let commit = &talk.review.commit;
    let k = &kit(p);
    let written = |edit: &TextEdit, key: &'static str, label: &'static str| {
        style::field(edit, style::UI)
            .key(key)
            .label(label)
            .w_full()
            .px(8.0)
            .py(6.0)
            .radius(6.0)
            .fill(p.bg_base)
            .border(1.0, p.border)
            .color(p.text)
            .caret(p.text, p.selection)
            .selection_style(p.field_selection)
            .on_escape(App::toggle_commit)
    };
    let message = written(&app.past.message, MESSAGE, "Commit message")
        .min_h(52.0)
        .wrap_anywhere()
        .placeholder("What this commit is about", p.faint)
        .on_edit(|app: &mut App| &mut app.past.message)
        .on_input_change(App::write_message)
        .on_submit(App::commit);
    let port = col().w_full().max_h(120.0).min_h(0.0);
    let message = scroller("commit-words").build::<App>(p, port, message);

    let count = own.files.len().min(MOST);
    let tall = (app.height.get() * SHARE).max(FILE * 2.0);
    let tall = tall.min(FILE * count as f32);
    let rows = own.files.iter().take(MOST);
    let rows = rows.map(|own| file(p, talk, own));
    let rows = col().w_full().children(rows);
    let list = col().w_full().h(tall);
    let list = scroller("commit-files").build::<App>(p, list, rows);

    let mut all = all.child(list).child(message);
    if commit.fresh.is_some() {
        let name = written(&app.past.branch, BRANCH, "Name of the new branch")
            .single_line()
            .placeholder("Name of the new branch", p.faint)
            .on_edit(|app: &mut App| &mut app.past.branch)
            .on_input_change(App::write_branch)
            .on_submit(App::commit);
        all = all.child(name);
    }
    if !commit.news.is_empty() {
        let names = commit.news.join(", ");
        let words =
            format!("These files changed while you were writing. Look at them again: {names}");
        let words = small(words, p.warning).key("commit-news").role("status");
        all = all.child(words.wrap_anywhere().max_lines(3).w_full());
    }
    let who = match &own.author {
        Some(author) => format!("By {}", one_row(author)),
        None => "Git doesn't know who you are: set user.name and user.email".into(),
    };
    let hides = "Changes that are only white space are hidden here, but committed too";
    let hides = talk.review.narrow.no_space.then(|| hides.to_owned());
    let notes = own.notes.iter().map(|own| printable(own)).chain(hides);
    let notes: Vec<String> = std::iter::once(who).chain(notes).collect();
    let notes = small(notes.join(". ") + ".", p.muted).key("commit-notes");
    all = all.child(notes.wrap_anywhere().w_full());
    let count = talk.to_commit().len();
    let words = match count {
        _ if commit.works => "Git is working".into(),
        1 => "Commit 1 file".into(),
        count => format!("Commit {count} files"),
    };
    let no = app.no_commit();
    let yes = button(words, ButtonVariant::Contrast)
        .disabled(no.is_some())
        .on_press(App::commit)
        .build(k)
        .key("commit-yes");
    let yes = match no {
        Some(why) => yes.description(why).help(why),
        None => yes,
    };
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::toggle_commit)
        .build(k)
        .key("commit-cancel");
    let line = row().w_full().gap(8.0).center_y();
    all.child(
        line.child(place(p, own))
            .child(spacer())
            .child(cancel)
            .child(yes),
    )
}

/// A file with a box for whether it goes into the commit.
fn file(p: &Pal, talk: &Talk, own: &Loose) -> El {
    let on = talk.commits(own);
    let name = near_name(&own.path, &talk.session.cwd);
    let path = own.path.clone();
    let mark = text(if on { "✓" } else { " " }).font(style::UI_SMALL);
    let square = row()
        .size(15.0, 15.0)
        .center()
        .radius(4.0)
        .fill(if on { p.accent } else { p.bg_base })
        .border(1.0, if on { p.accent } else { p.muted })
        .a11y_hidden()
        .child(mark.color(p.on_fill));
    let gone = own.digest == "gone";
    let ink = if on { p.text } else { p.muted };
    let named = text(name.clone()).font(style::UI).color(ink).truncate();
    row()
        .key(format!("commit-{}", file_key(&name)))
        .role("checkbox")
        .checked(on)
        .label(if gone {
            format!("{name}, deleted")
        } else {
            name
        })
        .w_full()
        .h(FILE)
        .px(4.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .focusable(true)
        .focus_inset(p)
        .hover(p.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.tick_loose(&path, tx))
        .child(square)
        .child(named.shrink().min_w(0.0))
        .children(gone.then(|| small("deleted", p.danger)))
}
