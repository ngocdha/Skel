//! The questions about a saved session, and the page of the archived ones in the settings.

use std::path::Path;

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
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
use rune::Cx;
use rune::El;
use rune::Key;
use rune::KeyEvent;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::TextInput;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::window::Listed;
use skel_events::window::Tidy;

use super::dialog::question;
use super::folder;
use super::home::quiet;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::app::asked;
use crate::words;
use rune_theme_opencode::icons;

/// How much of a name a question repeats, in bytes.
const REPEATED: usize = 120;

pub fn rename(app: &App, p: &Pal, id: &str, cx: &Cx<App>) -> Vec<El> {
    let first = app.listed(id).map(|own| one_row(own.asked.trim()));
    let first = first.filter(|own| !own.is_empty()).unwrap_or_default();
    let asks = Asks {
        keys: ["rename", "rename-field", "rename-cancel", "rename-yes"],
        title: "Rename session",
        label: "Session name",
        instead: short(first, REPEATED),
        under: "Leave it empty to use your first message.",
        yes: "Rename",
        can: true,
        does: App::rename,
    };
    written(app, p, asks, cx)
}

/// The size of the context that the server gives the model.
pub fn size(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let asks = Asks {
        keys: ["size", "size-field", "size-cancel", "size-yes"],
        title: "Set the context size",
        label: "Tokens",
        instead: "32768".into(),
        under: "How many tokens your server gives this model. You can write 32k or 1M. It is saved \
                in the profile and used by new sessions.",
        yes: "Save",
        can: words::many(&app.tidies.name.text).is_some(),
        does: App::save_size,
    };
    written(app, p, asks, cx)
}

/// A dialog with one short thing to write.
struct Asks {
    /// Of the dialog, its field and its buttons.
    keys: [&'static str; 4],
    title: &'static str,
    label: &'static str,
    /// What stands in the field until something is written.
    instead: String,
    under: &'static str,
    yes: &'static str,
    /// Whether what was written can be taken.
    can: bool,
    does: fn(&mut App, &mut Tx),
}

fn written(app: &App, p: &Pal, asks: Asks, cx: &Cx<App>) -> Vec<El> {
    let k = &kit(p);
    let [own, field, no, yes] = asks.keys;
    let does = asks.does;
    let field = TextInput::new(&app.tidies.name)
        .label(asks.label)
        .placeholder(asks.instead)
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.tidies.name)
        .on_key_preview(move |app: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            let enter = ev.key == Key::Enter && !app.tidies.name.is_composing();
            if enter && !tx.key_repeat() {
                does(app, tx);
            }
            enter
        })
        .build(k)
        .key(field)
        .w_full();
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_question)
        .build(k)
        .key(no);
    let yes = button(asks.yes, ButtonVariant::Contrast)
        .disabled(!asks.can)
        .on_press(does)
        .build(k)
        .key(yes);
    let card = dialog_card(p, DialogKind::Form)
        .key(own)
        .label(asks.title)
        .modal_tx(true, App::leave_question)
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(10.0)
                .child(
                    text(asks.title)
                        .role("heading")
                        .font(BODY_MED)
                        .color(p.text),
                )
                .child(field)
                .child(quiet(p, asks.under)),
        )
        .child(
            row()
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .child(spacer())
                .child(cancel)
                .child(yes),
        );
    let window = dialog_window(cx, 1.0);
    sized_modal(own, p, DialogSize::Normal, Fit::Content, window, card)
}

/// Over the message box while the size of the context is a guess: a long session would fail if the guess
/// is too high.
pub fn guessed(app: &App, p: &Pal) -> Option<El> {
    let (window, can) = app.guessed()?;
    let window = words::tokens(window);
    let said = format!("Skel doesn't know this model's context size and assumes {window} tokens.");
    let said = text(said).font(style::UI).color(p.muted).wrap();
    let set = can.then(|| {
        button("Set size", ButtonVariant::Neutral)
            .on_press(App::ask_size)
            .build(&kit(p))
            .key("size-set")
    });
    let close = parts::small_icon(
        p,
        "size-close".into(),
        "Close this hint".into(),
        &icons::XMARK_SMALL,
        App::leave_size,
    );
    let own = row().key("guessed").role("status").w_full().px(4.0);
    let own = own.gap(8.0).center_y();
    Some(
        own.child(said.grow(1.0).shrink().min_w(0.0))
            .children(set)
            .child(close),
    )
}

/// Before a session is gone.
pub fn delete(app: &App, p: &Pal, saved: &Listed, cx: &Cx<App>) -> Vec<El> {
    let name = short(asked(saved), REPEATED);
    let mut what = format!(
        "This permanently deletes \u{201c}{name}\u{201d}, with its conversation and the command \
         output that Skel saved. Your messages can still come up with \u{2191} in this folder. \
         Your files are not changed."
    );
    if app.project(&saved.folder) != words::name(&saved.folder) {
        what.push_str(" Its worktree stays until skel sessions prune --apply removes it.");
    }
    let what = text(what).font(BODY).color(p.muted).wrap_anywhere();
    let yes = button("Delete", ButtonVariant::Danger)
        .on_press(App::delete)
        .build(&kit(p))
        .key("delete-yes");
    let (title, what) = ("Delete this session?", what.key("delete-address"));
    question(p, "delete", title, what, danger_surface(p, yes), cx)
}

/// The archived sessions, to bring one back or delete it.
pub fn archived(app: &App, p: &Pal) -> El {
    let page = col().key("archived").w_full().gap(8.0);
    let (sessions, more) = match &app.tidies.archived {
        None | Some(Known::Asked) => {
            return page.child(status_row(
                p,
                "archived-loading",
                "Loading archived sessions",
            ));
        }
        Some(Known::Failed(why)) => {
            return page.child(quiet(p, format!("Couldn't list them. {}", one_row(why))));
        }
        Some(Known::Is((sessions, more))) => (sessions, *more),
    };
    if sessions.is_empty() {
        let none = "No archived sessions. To archive one, right-click it in the list. It leaves \
                    the list, and nothing is deleted.";
        return page.child(quiet(p, none).key("archived-none"));
    }
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    let rows = sessions.iter().map(|own| one(app, p, own, now));
    let rows = parts::rows(p, rows).key("archived-list").role("list");
    let older = more.then(|| quiet(p, "There are older ones that aren't shown."));
    page.child(rows).children(older)
}

fn one(app: &App, p: &Pal, saved: &Listed, now: u64) -> El {
    let k = &kit(p);
    let name = asked(saved);
    let small = |words: String| text(words).font(style::UI_SMALL).color(p.muted).truncate();
    let place = folder(app, Path::new(&saved.folder));
    let ago = words::ago(saved.used, now);
    let id = saved.id.clone();
    let back = button("Unarchive", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| app.tidy(&id, Tidy::Restore, tx))
        .build(k)
        .key("restore")
        .label(format!("Unarchive: {name}"));
    let own = saved.clone();
    let delete = button("Delete", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| app.ask_delete(own.clone(), true, tx))
        .build(k)
        .key("delete")
        .label(format!("Delete: {name}"));
    let said = col().grow(1.0).shrink().min_w(0.0).gap(2.0);
    let said = said
        .child(
            text(short(name, 400))
                .font(style::UI)
                .color(p.text)
                .truncate(),
        )
        .child(small(format!("{ago} · {place}")));
    row()
        .key(format!("archived-{}", saved.id))
        .role("listitem")
        .w_full()
        .py(6.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.border_muted)
        .child(said)
        .child(back)
        .child(delete)
}
