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
use crate::app::App;
use crate::app::Known;
use crate::app::asked;
use crate::words;

/// How much of a name a question repeats, in bytes.
const REPEATED: usize = 120;

pub fn rename(app: &App, p: &Pal, id: &str, cx: &Cx<App>) -> Vec<El> {
    let k = &kit(p);
    let first = app.listed(id).map(|own| one_row(own.asked.trim()));
    let first = first.filter(|own| !own.is_empty()).unwrap_or_default();
    let field = TextInput::new(&app.tidies.name)
        .label("Name of the session")
        .placeholder(short(first, REPEATED))
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.tidies.name)
        .on_key_preview(|app: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            let enter = ev.key == Key::Enter && !app.tidies.name.is_composing();
            if enter && !tx.key_repeat() {
                app.rename(tx);
            }
            enter
        })
        .build(k)
        .key("rename-field")
        .w_full();
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_question)
        .build(k)
        .key("rename-cancel");
    let yes = button("Rename", ButtonVariant::Contrast)
        .on_press(App::rename)
        .build(k)
        .key("rename-yes");
    let title = "Rename the session";
    let card = dialog_card(p, DialogKind::Form)
        .key("rename")
        .label(title)
        .modal_tx(true, App::leave_question)
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(10.0)
                .child(text(title).role("heading").font(BODY_MED).color(p.text))
                .child(field)
                .child(quiet(
                    p,
                    "Without a name it is called by your first message.",
                )),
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
    sized_modal("rename", p, DialogSize::Normal, Fit::Content, window, card)
}

/// Before a session is gone.
pub fn delete(app: &App, p: &Pal, saved: &Listed, cx: &Cx<App>) -> Vec<El> {
    let name = short(asked(saved), REPEATED);
    let mut what = format!(
        "\u{201c}{name}\u{201d} goes for good, with all that was said in it and the output that Skel \
         saved. Your messages can still come up with \u{2191} in this folder. Your files stay as they \
         are."
    );
    if app.project(&saved.folder) != words::name(&saved.folder) {
        what.push_str(
            " So does its worktree, until skel sessions prune finds that nothing needs it.",
        );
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
            return page.child(status_row(p, "archived-loading", "Looking for them"));
        }
        Some(Known::Failed(why)) => {
            return page.child(quiet(
                p,
                &format!("They could not be listed. {}", one_row(why)),
            ));
        }
        Some(Known::Is((sessions, more))) => (sessions, *more),
    };
    if sessions.is_empty() {
        let none = "None. The menu of a session in the list archives it: it is out of the way then, \
                    and nothing of it is lost.";
        return page.child(quiet(p, none).key("archived-none"));
    }
    let now = u64::try_from(app.now_ms / 1000).unwrap_or_default();
    let rows = sessions.iter().map(|own| one(app, p, own, now));
    let rows = col()
        .key("archived-list")
        .role("list")
        .w_full()
        .children(rows);
    let older = more.then(|| quiet(p, "There are older ones than these."));
    page.child(rows).children(older)
}

fn one(app: &App, p: &Pal, saved: &Listed, now: u64) -> El {
    let k = &kit(p);
    let name = asked(saved);
    let small = |words: String| text(words).font(style::UI_SMALL).color(p.muted).truncate();
    let place = folder(app, Path::new(&saved.folder));
    let ago = words::ago(saved.used, now);
    let id = saved.id.clone();
    let back = button("Bring back", ButtonVariant::Ghost)
        .on_press(move |app: &mut App, tx: &mut Tx| app.tidy(&id, Tidy::Restore, tx))
        .build(k)
        .key("restore")
        .label(format!("Bring back: {name}"));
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
