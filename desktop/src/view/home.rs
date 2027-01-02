//! What there is before a session and after it: which profile and folder to open, how the
//! account stands, a session that starts, and one that ended.

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::popup;
use opencode_ui::popup::Item;
use opencode_ui::popup::Menu;
use opencode_ui::popup::MenuButton as _;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::button;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::Cx;
use rune::El;
use rune::TextStyle;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use skel_events::one_row;
use skel_events::window::Profile;

use super::folder;
use super::parts;
use super::providers;
use super::providers::account;
use super::providers::notice;
use super::providers::trouble;
use crate::app::App;
use crate::app::Dialog;
use crate::app::Known;
use crate::app::Next;
use crate::talk::Talk;
use crate::words;

const LINE: &str = "Down to the bone.";
pub const TITLE: TextStyle = TextStyle::new(20.0, 600.0).lh(28.0);
const COLUMN: f32 = 480.0;
/// The room over and under the column of a page.
const ROOM: f32 = 32.0;

/// A page with one column in its middle, which scrolls where the window is low.
fn page(app: &App, p: &Pal, key: &'static str, column: El) -> El {
    let first = !app.side_open() || !app.wide();
    let mut bar = parts::top_row(app, p, first);
    if first {
        bar = bar.child(parts::side_button(p));
    }
    bar = bar.child(spacer()).children(super::side::needed(app, p));
    let port = col().w_full().grow(1.0).min_h(0.0);
    let body = row()
        .w_full()
        .justify_center()
        .px(16.0)
        .py(ROOM)
        .child(column.w_full().max_w(COLUMN).shrink().min_w(0.0));
    col()
        .key(key)
        .child(bar)
        .child(scroller(key).build::<App>(p, port, body))
}

pub fn label(p: &Pal, words: &str) -> El {
    text(words.to_owned()).font(BODY_MED).color(p.text)
}

pub fn quiet(p: &Pal, words: impl Into<String>) -> El {
    text(words.into()).font(BODY).color(p.muted).wrap().w_full()
}

pub fn form(app: &App, p: &Pal, cx: &Cx<App>) -> El {
    let resumes = app.form.resume.as_ref();
    let mut column = col().gap(20.0).child(
        row()
            .gap(12.0)
            .center_y()
            .child(parts::logo(p, 40.0))
            .child(
                col()
                    .shrink()
                    .min_w(0.0)
                    .child(text("Skel").role("heading").font(TITLE).color(p.text))
                    .child(text(LINE).font(BODY).color(p.muted)),
            ),
    );
    match &app.known {
        Known::Asked => {
            let own = status_row(p, "home-loading", "Loading your sessions and profiles");
            return page(app, p, "home", column.child(own));
        }
        Known::Failed(why) => {
            return page(
                app,
                p,
                "home",
                column.child(trouble(
                    p,
                    "Couldn't load your sessions and profiles",
                    why,
                    "home-again",
                )),
            );
        }
        Known::Is(home) if home.profiles.is_empty() => {
            return page(app, p, "home", providers::first(app, p));
        }
        Known::Is(_) => {}
    }
    if let Some(saved) = resumes {
        let asked = one_row(saved.asked.trim());
        let own = col()
            .gap(4.0)
            .child(label(p, if asked.is_empty() { "Untitled" } else { &asked }).wrap())
            .child(quiet(p, folder(app, &saved.folder)))
            .child(quiet(
                p,
                format!(
                    "profile {}",
                    one_row(saved.profile.as_deref().unwrap_or("?"))
                ),
            ));
        column = column.child(own);
    } else {
        return fresh(app, p, cx);
    }
    // Over it the settings say the same of it, with the same buttons.
    let settings = app.dialog == Some(Dialog::Settings);
    if let Some(profile) = app.chosen().filter(|_| !settings) {
        column = column.children(account(app, p, profile));
    }
    page(app, p, "home", column.child(begin(app, p, "Resume")))
}

/// The button that opens what the form says, and what is in the way.
fn begin(app: &App, p: &Pal, word: &'static str) -> El {
    let wanted = app.wanted();
    // In a new session the message box has the button that stands out.
    let variant = match app.form.resume {
        Some(_) => ButtonVariant::Contrast,
        None => ButtonVariant::GhostMuted,
    };
    let start = button(word, variant)
        .disabled(wanted.is_err())
        .on_press(App::open_form)
        .build(&kit(p))
        .key("start");
    let last = row().key("form-last").w_full().gap(12.0).center_y();
    // With a message, the button of its box begins with that.
    let bare = app.form.resume.is_some() || app.edit.text.trim().is_empty();
    let last = last.children(bare.then_some(start));
    last.children(wanted.err().map(|why| {
        let why = text(why).key("start-why").role("status");
        why.font(BODY).color(p.muted).wrap().shrink().min_w(0.0)
    }))
}

/// A new session: what it is to do. The folder and the model are in the message box, as they were
/// the last time.
fn fresh(app: &App, p: &Pal, cx: &Cx<App>) -> El {
    // Where it works is named before anything is sent, since the last folder is taken again.
    let title = match app.form_folder() {
        Some(path) => {
            let name = words::name(&path);
            format!(
                "What should Skel do in {}?",
                skel_events::attention::short(name, 28)
            )
        }
        None => "What should Skel do?".into(),
    };
    let head = col()
        .w_full()
        .items_center()
        .gap(12.0)
        .child(parts::logo(p, 40.0))
        .child(text(title).role("heading").font(TITLE).color(p.text));
    let first = super::light::composer(app, p);
    let first = col().key("form-first").w_full().gap(6.0).child(first);
    let first = first.children(super::offers::over_the_box(app, p, cx));
    let mut column = col()
        // In the upper middle, where what comes under it moves nothing.
        .pt(((app.height.get() * 0.16).min(140.0) - ROOM).max(0.0))
        .gap(16.0)
        .child(head)
        .child(first)
        .children(shared(app, p))
        .children(added(app, p));
    // Over it the settings say the same of it, with the same buttons.
    let settings = app.dialog == Some(Dialog::Settings);
    if let Some(profile) = app.chosen().filter(|_| !settings) {
        column = column.children(account(app, p, profile));
    }
    page(
        app,
        p,
        "home",
        column.child(begin(app, p, "Start without a message")),
    )
}

/// In the message box of a new session: its folder and its model, each to choose from.
pub fn chosen(app: &App, p: &Pal) -> Vec<El> {
    if app.form.resume.is_some() {
        return vec![];
    }
    // The box has room for its name, and the whole path is told to whoever asks.
    let (place, whole) = match app.form_folder() {
        Some(path) => (words::name(&path), one_row(&folder(app, &path))),
        None => ("Choose a folder".into(), "none".into()),
    };
    let model = match app.chosen_model() {
        Some(own) => one_row(&own.name),
        None => match &app.form.profile {
            Some(own) => one_row(own),
            None => "Choose a model".into(),
        },
    };
    let at = parts::choice_button(p, "folder-button", "Folder", place)
        .label(format!("Folder: {whole}"))
        .on_press(App::open_folders)
        .help(whole);
    let of = app.form.profile.as_deref().map(one_row).unwrap_or_default();
    let with = parts::choice_button(p, "model-button", "Model", model)
        .on_press(App::open_models)
        .help(format!("Model, from profile {of}"));
    let mut all = vec![at, with];
    if let (Some(own), Some(effort)) = (app.chosen_model(), app.chosen_effort())
        && !own.efforts.is_empty()
    {
        let own = parts::short_choice(p, "effort-choice", "Effort", one_row(&effort))
            .expanded(app.popup.open_at("effort-choice"))
            .menu_button("effort-choice", efforts);
        all.push(own);
    }
    if app.has_repository() {
        let place = if app.form.apart {
            "New worktree"
        } else {
            "This folder"
        };
        let own = parts::short_choice(p, "place-button", "Work in", place.into())
            .expanded(app.popup.open_at("place-button"))
            .menu_button("place-button", places);
        all.insert(1, own);
    }
    all
}

/// Where in the repository the session works.
fn places(app: &mut App, tx: &mut Tx) {
    let own = Item::new("folder", "This folder").radio(!app.form.apart);
    let apart = Item::new("apart", "New worktree").radio(app.form.apart);
    let menu = Menu::new("Work in")
        .item(own.note("including uncommitted changes"))
        .item(apart.note("on its own branch, from the last commit"));
    popup::open(app, menu, "place-button", tx, |app: &mut App, id, tx| {
        if let Some(id) = id {
            app.form.apart = id == "apart";
            app.write(tx);
        }
        tx.instant();
    });
}

/// How hard the chosen model can think.
fn efforts(app: &mut App, tx: &mut Tx) {
    let Some(model) = app.chosen_model() else {
        return;
    };
    let chosen = app.chosen_effort();
    let mut menu = Menu::new("Effort");
    for (effort, what) in &model.efforts {
        let mut own = Item::new(effort, one_row(effort)).radio(chosen.as_ref() == Some(effort));
        if !what.is_empty() {
            own = own.note(one_row(what));
        }
        menu = menu.item(own);
    }
    popup::open(app, menu, "effort-choice", tx, |app: &mut App, id, tx| {
        if let Some(id) = id {
            app.choose_effort(id, tx);
            // Whoever chose it goes on with the message.
            app.write(tx);
        }
    });
}

/// What a profile runs, in a few words.
pub fn under(profile: &Profile) -> String {
    let under = match (&profile.fault, &profile.model, &profile.provider) {
        (Some(_), ..) => "its file has an error".to_owned(),
        (None, Some(model), Some(provider)) => format!("{model} · {provider}"),
        (None, Some(own), None) | (None, None, Some(own)) => own.clone(),
        (None, None, None) => String::new(),
    };
    one_row(&under)
}

/// What to know of where the session works. Two in one folder change the same files.
fn shared(app: &App, p: &Pal) -> Option<El> {
    let folder = app.form_folder()?;
    let said = |words: &'static str, ink: Color| {
        let words = text(words).key("shared").role("status").font(BODY);
        words.color(ink).wrap().w_full()
    };
    if app.is_apart() {
        return Some(said(
            "Skel will work in a folder of its own, on a new branch from the last commit. \
             Uncommitted changes aren't included.",
            p.muted,
        ));
    }
    let shared = app.shares(&folder).then(|| {
        said(
            "Another session is open in this folder. Both would change the same files.",
            p.warning,
        )
    })?;
    let apart = app.has_repository().then(|| {
        let own = button("Use a new worktree", ButtonVariant::Neutral)
            .on_press(|app: &mut App, tx: &mut Tx| {
                app.form.apart = true;
                app.write(tx);
                tx.instant();
            })
            .build(&kit(p))
            .key("use-worktree");
        row().child(own)
    });
    Some(col().w_full().gap(8.0).child(shared).children(apart))
}

/// What to know of the profile that was just added, while it is the chosen one.
fn added(app: &App, p: &Pal) -> Option<El> {
    let (name, notes) = app.added.as_ref()?;
    let shown = app.form.profile.as_ref() == Some(name) && !notes.is_empty();
    shown.then(|| {
        let notes = notes
            .iter()
            .map(|own| quiet(p, skel_events::printable(own)));
        col().key("added").role("status").gap(4.0).children(notes)
    })
}

pub fn opening(app: &App, p: &Pal) -> El {
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(|app: &mut App, tx: &mut Tx| app.leave(Next::Home, tx))
        .build(&kit(p))
        .key("cancel-open");
    let middle = col()
        .grow(1.0)
        .w_full()
        .center()
        .gap(16.0)
        .child(parts::logo(p, 64.0))
        .child(status_row(p, "opening-status", "Starting the session"))
        .child(cancel);
    // The window is moved by its top row here too.
    let bar = parts::top_row(app, p, false);
    col().key("opening").child(bar).child(middle)
}

/// A session that never came to be.
pub fn failed(app: &App, p: &Pal, why: &str) -> El {
    let k = &kit(p);
    let back = button("Back", ButtonVariant::Neutral)
        .on_press(App::fresh)
        .build(k)
        .key("failed-back");
    let why = words::not_started(why);
    let own = notice(
        p,
        p.danger,
        "Couldn't start the session",
        &skel_events::printable(&why),
    );
    page(
        app,
        p,
        "failed",
        col().pt(24.0).child(own.child(row().child(back))),
    )
}

/// What stands where nothing was said yet.
pub fn welcome(app: &App, p: &Pal, talk: &Talk) -> El {
    let fact = |name: &str, value: String| {
        row()
            .gap(8.0)
            .child(text(name.to_owned()).font(BODY).color(p.muted).w(72.0))
            .child(
                text(value)
                    .font(BODY)
                    .color(p.text)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            )
    };
    let session = &talk.session;
    col()
        .key("welcome")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .center()
        .px(16.0)
        .gap(16.0)
        .child(parts::logo(p, 72.0))
        .child(text(LINE).font(BODY).color(p.muted))
        .child(
            col()
                .gap(4.0)
                .child(fact("profile", one_row(&session.profile)))
                .child(fact("sends to", one_row(&session.route)))
                .child(fact("folder", folder(app, &session.cwd))),
        )
        .children(talk.notes.iter().map(|note| {
            let note = quiet(p, skel_events::printable(note));
            note.max_w(COLUMN)
        }))
}

/// In the message box's place once the session is over.
pub fn over(app: &App, p: &Pal, why: Option<&str>) -> El {
    let k = &kit(p);
    let resume = button("Resume", ButtonVariant::Contrast)
        .on_press(App::again)
        .build(k)
        .key("over-resume");
    let new = button("New session", ButtonVariant::Ghost)
        .on_press(App::fresh)
        .build(k)
        .key("over-new");
    let head = match why {
        Some(_) => "The session ended",
        None => "You closed this session",
    };
    let said = match why {
        Some(why) => format!(
            "{}\nEverything said so far is saved. Running commands were stopped, and nothing \
             that was waiting for your approval was run.",
            skel_events::printable(why)
        ),
        None => "It is saved, and you can resume it.".into(),
    };
    let mut own = col()
        .key("over")
        .role("status")
        .w_full()
        .padding(14.0)
        .gap(10.0)
        .radius(style::COMPOSER_RADIUS)
        .fill(p.layer1)
        .border(
            1.0,
            if why.is_some() {
                p.v2.danger.border
            } else {
                p.border
            },
        )
        .child(label(p, head))
        .child(quiet(p, said).selectable(true));
    if !app.edit.text.trim().is_empty() {
        own = own.child(quiet(p, "Your unsent message is kept for when you resume."));
    }
    own.child(row().gap(8.0).child(resume).child(new))
}
