//! What the person has to say before something is lost.

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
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
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;

use crate::app::App;
use crate::app::Dialog;
use crate::app::Next;

pub fn view(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let next = match &app.dialog {
        None => return vec![],
        Some(Dialog::Link(url)) => return link(p, url, cx),
        Some(Dialog::Undo(_, file)) => return undo(app, p, file, cx),
        Some(Dialog::Pasted(number)) => return super::pasted::dialog(app, p, *number, cx),
        Some(Dialog::KeepPrompt) => return super::prompts::keep(app, p, cx),
        Some(Dialog::Rename(id)) => return super::tidy::rename(app, p, id, cx),
        Some(Dialog::Size(_)) => return super::tidy::size(app, p, cx),
        Some(Dialog::Delete(saved, _)) => return super::tidy::delete(app, p, saved, cx),
        Some(Dialog::Rewind) => return super::past::rewind(app, p, cx),
        Some(Dialog::Export) => return super::past::export(app, p, cx),
        Some(Dialog::EndChat(number)) => return end_chat(p, *number, cx),
        Some(Dialog::Keys) => return super::keys::dialog(p, cx),
        Some(Dialog::BringBack) => return super::changes::bring_back(app, p, cx),
        Some(Dialog::Settings) => return super::settings::view(app, p, cx),
        Some(Dialog::Models) => return super::offers::models(app, p, cx),
        Some(Dialog::Folders) => return super::offers::folders(app, p, cx),
        Some(Dialog::Palette) => return super::offers::palette(app, p, cx),
        Some(Dialog::Leave(next)) => next,
    };
    let k = &kit(p);
    let runs = app.talk.as_ref().is_some_and(|talk| talk.running());
    // It can end while this asks. Leaving stays the person's to say.
    let works = app.stops(next);
    // The window takes every session along.
    let many = matches!(next, Next::Quit) && app.at_work() > usize::from(app.works());
    let title = match (runs, works, next) {
        _ if many => "Stop what Skel is doing?",
        (true, ..) => "Stop what Skel is doing?",
        (_, true, _) => "Stop what runs in the background?",
        (.., Next::Quit) => "Skel is done. Close the window?",
        _ => "Skel is done. Close this session?",
    };
    let what = match next {
        Next::Quit => "Closing the window stops",
        Next::Home | Next::Open(_) | Next::Bring(_) => "Closing this session stops",
    };
    let saved = "The conversation is saved, and you can resume it later.";
    let what = match works {
        true if many => {
            let count = app.at_work();
            let word = if count == 1 { "session" } else { "sessions" };
            format!("{what} {count} {word} and every command that they run. {saved}")
        }
        true => format!("{what} its turn and every command that it runs. {saved}"),
        false => saved.to_owned(),
    };
    let stay = |app: &mut App, tx: &mut Tx| {
        app.dialog = None;
        if !app.wide() {
            // The session that was chosen in the list is gone with the list.
            app.give_back_keys(tx);
        }
        tx.instant();
    };
    let next = next.clone();
    let leave = button(
        if works { "Stop and close" } else { "Close" },
        ButtonVariant::Danger,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| app.leave(next.clone(), tx))
    .build(k)
    .key("leave-stop");
    let stay_button = button("Cancel", ButtonVariant::Ghost)
        .on_press(stay)
        .build(k)
        .key("leave-stay")
        .autofocus();
    let card = dialog_card(p, DialogKind::Form)
        .key("leave")
        .role("alertdialog")
        .label(title)
        .described_by("leave-what")
        .modal_tx(false, stay)
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(6.0)
                .child(text(title).font(BODY_MED).color(p.text))
                .child(
                    text(what)
                        .key("leave-what")
                        .font(BODY)
                        .color(p.muted)
                        .wrap()
                        .w_full(),
                ),
        )
        .child(
            row()
                .w_full()
                .padding(16.0)
                .gap(8.0)
                .child(spacer())
                .child(stay_button)
                .child(danger_surface(p, leave)),
        );
    sized_modal(
        "leave",
        p,
        DialogSize::Normal,
        Fit::Content,
        dialog_window(cx, 1.0),
        card,
    )
}

/// Where a link of the model's leads, before anything opens it.
fn link(p: &Pal, url: &str, cx: &Cx<App>) -> Vec<El> {
    let own = url.to_owned();
    let open = button("Open in the browser", ButtonVariant::Contrast)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.dialog = None;
            app.give_back_keys(tx);
            let _ = tx.open_url(&own);
            tx.instant();
        })
        .build(&kit(p))
        .key("link-open");
    let what = text(url.to_owned())
        .font(opencode_ui::style::CODE)
        .color(p.info)
        .wrap_anywhere()
        .selectable(true);
    let what = what.key("link-address");
    question(p, "link", "Open this address?", what, open, cx)
}

/// Before the file is another one.
fn undo(app: &App, p: &Pal, file: &str, cx: &Cx<App>) -> Vec<El> {
    let Some(talk) = &app.talk else { return vec![] };
    let file = crate::words::below(file, &talk.session.cwd);
    let works = talk.running();
    let what = match works {
        true => format!(
            "Skel is working and may change {file} again. Wait until it is done, or stop it first."
        ),
        false => format!(
            "This restores {file} to how it was before this turn. If the turn's lines have \
             changed since, nothing happens."
        ),
    };
    let what = text(what).font(BODY).color(p.muted).wrap_anywhere();
    let what = what.key("undo-address");
    let yes = button("Undo", ButtonVariant::Danger)
        .disabled(works)
        .on_press(App::undo)
        .build(&kit(p))
        .key("undo-yes");
    let title = "Undo this turn's changes to the file?";
    question(p, "undo", title, what, danger_surface(p, yes), cx)
}

/// Before a side chat is gone.
fn end_chat(p: &Pal, number: u64, cx: &Cx<App>) -> Vec<El> {
    let what = "Nothing in it is saved. The session itself isn't affected.";
    let what = text(what).font(BODY).color(p.muted).wrap();
    let yes = button("Close side chat", ButtonVariant::Danger)
        .on_press(move |app: &mut App, tx: &mut Tx| app.shut_tab(number, tx))
        .build(&kit(p))
        .key("end-chat-yes");
    let what = what.key("end-chat-address");
    let title = "Close this side chat?";
    question(p, "end-chat", title, what, danger_surface(p, yes), cx)
}

/// A question with one way to go on, and one to leave it.
pub fn question(
    p: &Pal,
    key: &'static str,
    title: &'static str,
    what: El,
    yes: El,
    cx: &Cx<App>,
) -> Vec<El> {
    // What was pressed does not get the keys back.
    let close = App::leave_question;
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(close)
        .build(&kit(p))
        .key(format!("{key}-cancel"))
        .autofocus();
    let about = format!("{key}-address");
    let card = dialog_card(p, DialogKind::Form)
        .key(key)
        .role("alertdialog")
        .label(title)
        .described_by(about)
        .modal_tx(true, close)
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(6.0)
                .child(text(title).font(BODY_MED).color(p.text))
                .child(what.w_full()),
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
    sized_modal(key, p, DialogSize::Normal, Fit::Content, window, card)
}
