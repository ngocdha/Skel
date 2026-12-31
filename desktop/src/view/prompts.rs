//! The messages that are kept under a name: the dialog that asks for the name, and their page in the
//! settings.

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::button;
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

use super::home::quiet;
use crate::app::App;
use crate::prompts::PROMPT_NAME;
use crate::rail::preview;

pub fn keep(app: &App, p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let k = &kit(p);
    let title = "Keep this message under a name";
    let what = "Write / and the name in a later message to have it again. It is kept in a file for \
                you alone.";
    let field = style::field(&app.prompt_name, style::UI)
        .key(PROMPT_NAME)
        .label("Name")
        .single_line()
        .w_full()
        .min_h(32.0)
        .px(8.0)
        .py(8.0)
        .radius(6.0)
        .fill(p.bg_base)
        .border(1.0, p.border)
        .color(p.text)
        .placeholder("review-changes", p.faint)
        .caret(p.text, p.selection)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.prompt_name)
        .on_input_change(|app: &mut App, _: &mut Tx| app.no_prompt = None)
        .on_submit(App::keep_prompt);
    let why = app.no_prompt.as_ref().map(|why| {
        let why = text(why.clone()).key("prompt-refused").role("status");
        why.font(style::UI).color(p.danger).wrap().w_full()
    });
    let there = app.prompts.get(&app.new_name()).is_some();
    let words = if there {
        "Replace the one there"
    } else {
        "Keep"
    };
    let save = button(words, ButtonVariant::Contrast)
        .on_press(App::keep_prompt)
        .build(k)
        .key("prompt-keep");
    let leave = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_prompt)
        .build(k)
        .key("prompt-cancel");
    let body = col().w_full().padding(16.0).gap(10.0);
    let body = body
        .child(text(title).role("heading").font(BODY_MED).color(p.text))
        .child(text(what).font(BODY).color(p.muted).wrap().w_full())
        .child(field)
        .children(why);
    let foot = row().w_full().px(16.0).pb(16.0).gap(8.0);
    let foot = foot.child(spacer()).child(leave).child(save);
    let card = dialog_card(p, DialogKind::Form)
        .key("keep-prompt")
        .label(title)
        .modal_tx(true, App::leave_prompt)
        .child(body)
        .child(foot);
    let window = dialog_window(cx, 1.0);
    sized_modal(
        "keep-prompt",
        p,
        DialogSize::Normal,
        Fit::Content,
        window,
        card,
    )
}

/// The page of the settings that lists them.
pub fn page(app: &App, p: &Pal) -> El {
    let what = "Messages that you kept. Write / and the name to have one again. To keep one, write it \
                and choose \u{201c}Keep the message in the box under a name\u{201d} in the list of commands.";
    let why = app.no_prompt.as_ref().map(|why| {
        let why = text(why.clone()).key("prompt-refused").role("status");
        why.font(BODY).color(p.danger).wrap().w_full()
    });
    let all = app.prompts.all().iter();
    let all = all.map(|(name, words)| one(app, p, name, words));
    let none = app.prompts.all().is_empty();
    let none = none.then(|| quiet(p, "There is none yet."));
    let page = col().w_full().gap(8.0).child(quiet(p, what));
    page.children(why).children(none).children(all)
}

fn one(app: &App, p: &Pal, name: &str, words: &str) -> El {
    let sure = app.drops_prompt.as_deref() == Some(name);
    let (said, how) = match sure {
        true => ("Remove for good", ButtonVariant::Danger),
        false => ("Remove", ButtonVariant::Neutral),
    };
    let of = name.to_owned();
    let remove = button(said, how)
        .on_press(move |app: &mut App, tx: &mut Tx| app.drop_prompt(&of, tx))
        .build(&kit(p))
        .key(format!("prompt-drop-{name}"))
        .label(format!("{said}: {name}"));
    let both = col().grow(1.0).shrink().min_w(0.0).gap(2.0);
    let both = both
        .child(text(format!("/{name}")).font(BODY_MED).color(p.text))
        .child(text(preview(words)).font(BODY).color(p.muted).truncate());
    let own = row().key(format!("prompt-{name}")).role("group").w_full();
    let own = own.label(name.to_owned()).px(12.0).py(10.0).gap(16.0);
    own.center_y()
        .radius(8.0)
        .fill(p.layer1)
        .child(both)
        .child(remove)
}
