//! What there is before a session and after it: which profile and folder to open, how the
//! account stands, a session that starts, and one that ended.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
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
use rune_kit::TextInput;
use skel_events::one_row;
use skel_events::window::Add;
use skel_events::window::Confirms;
use skel_events::window::Profile;
use skel_events::window::Server;
use skel_events::window::Standing;

use super::folder;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::app::Next;
use crate::talk::Talk;
use crate::words;

const LINE: &str = "Down to the bone.";
const TITLE: TextStyle = TextStyle::new(20.0, 600.0).lh(28.0);
const COLUMN: f32 = 480.0;

/// A page with one column in its middle, which scrolls where the window is low.
fn page(app: &App, p: &Pal, key: &'static str, column: El) -> El {
    let mut bar = row().w_full().h(style::HEADER_H).px(12.0).center_y();
    if !app.side_open() || !app.wide() {
        bar = bar.child(parts::side_button(p));
    }
    bar = bar.child(spacer()).children(super::side::needed(app, p));
    let port = col().w_full().grow(1.0).min_h(0.0);
    let body = row()
        .w_full()
        .justify_center()
        .px(16.0)
        .pb(32.0)
        .child(column.w_full().max_w(COLUMN).shrink().min_w(0.0));
    col()
        .key(key)
        .child(bar)
        .child(scroller(key).build::<App>(p, port, body))
}

fn label(p: &Pal, words: &str) -> El {
    text(words.to_owned()).font(BODY_MED).color(p.text)
}

fn quiet(p: &Pal, words: impl Into<String>) -> El {
    text(words.into()).font(BODY).color(p.muted).wrap().w_full()
}

pub fn form(app: &App, p: &Pal, cx: &Cx<App>) -> El {
    let k = &kit(p);
    let resumes = app.form.resume.as_ref();
    let title = if resumes.is_some() {
        "Go on with a session"
    } else {
        "New session"
    };
    let mut column = col().gap(20.0).child(
        row()
            .gap(12.0)
            .center_y()
            .child(parts::logo(p, 40.0))
            .child(
                col()
                    .shrink()
                    .min_w(0.0)
                    .child(text(title).role("heading").font(TITLE).color(p.text))
                    .child(text(LINE).font(BODY).color(p.muted)),
            ),
    );
    match &app.known {
        Known::Asked => {
            let own = status_row(p, "home-loading", "Looking what there is to open");
            return page(app, p, "home", column.child(own));
        }
        Known::Failed(why) => {
            return page(
                app,
                p,
                "home",
                column.child(trouble(p, "Skel does not answer", why, "home-again")),
            );
        }
        Known::Is(home) if home.profiles.is_empty() => {
            return page(app, p, "home", adds(app, p));
        }
        Known::Is(_) if app.adds => return page(app, p, "home", adds(app, p)),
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
        let first = session_view::composer::composer(app, p);
        let first = col().key("form-first").w_full().gap(6.0).child(first);
        column = column.child(first.children(super::offers::over_the_box(app, p, cx)));
        let field = TextInput::new(&app.form.folder)
            .label("Folder")
            .placeholder("~/project")
            .width(None)
            .selection_style(p.field_selection)
            .on_edit(|app: &mut App| &mut app.form.folder)
            .on_submit(App::open_form)
            .build(k)
            .key("folder")
            .w_full();
        let own = col()
            .key("form-folder")
            .gap(6.0)
            .child(label(p, "Folder"))
            .child(field)
            .child(quiet(
                p,
                "Skel works in this folder. What it may do there is in the profile.",
            ))
            .children(shared(app, p));
        column = column.child(own);
        let mut all = col().w_full().gap(4.0).role("radiogroup").label("Model");
        for profile in app.profiles() {
            all = all.child(choice(app, p, profile));
        }
        let more = button("Add a model", ButtonVariant::GhostMuted)
            .on_press(|app: &mut App, tx: &mut Tx| app.show_adds(true, tx))
            .build(k)
            .key("add-model");
        let own = col()
            .key("form-model")
            .gap(6.0)
            .child(label(p, "Model"))
            .child(all);
        column = column.child(own.children(added(app, p)).child(row().child(more)));
    }
    if let Some(profile) = app.chosen() {
        column = column.children(account(app, p, profile));
    }
    let wanted = app.wanted();
    let word = if resumes.is_some() { "Go on" } else { "Start" };
    let start = button(word, ButtonVariant::Contrast)
        .disabled(wanted.is_err())
        .on_press(App::open_form)
        .build(k)
        .key("start");
    let mut last = row()
        .key("form-last")
        .w_full()
        .gap(12.0)
        .center_y()
        .child(start);
    if let Err(why) = wanted {
        let why = text(why)
            .key("start-why")
            .role("status")
            .font(BODY)
            .color(p.muted);
        last = last.child(why.wrap().shrink().min_w(0.0));
    }
    page(app, p, "home", column.child(last))
}

/// Two sessions in one folder change the same files.
fn shared(app: &App, p: &Pal) -> Option<El> {
    let folder = words::typed(&app.form.folder.text, app.home_folder.as_deref())?;
    app.shares(&folder).then(|| {
        text("Another session is open in this folder. Both would change the same files.")
            .key("shared")
            .role("status")
            .font(BODY)
            .color(p.warning)
            .wrap()
            .w_full()
    })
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

/// The page that adds a model: what runs on this device, and the hosted one that Skel is made for.
/// Nothing is sent anywhere before the person chose it.
fn adds(app: &App, p: &Pal) -> El {
    let k = &kit(p);
    let first = app.profiles().is_empty();
    let title = if first {
        "Choose a model to start"
    } else {
        "Add a model"
    };
    let head = row()
        .gap(12.0)
        .center_y()
        .child(parts::logo(p, 40.0))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .child(text(title).role("heading").font(TITLE).color(p.text))
                .child(quiet(p, "Models on this device keep your code here.")),
        );
    let mut column = col().gap(20.0).child(head);
    let mut here = col().key("servers").w_full().gap(8.0);
    here = here.child(label(p, "On this device"));
    here = match &app.servers {
        None | Some(Known::Asked) => here.child(status_row(
            p,
            "servers-loading",
            "Looking for model servers on this device",
        )),
        Some(Known::Failed(why)) => here.child(notice(
            p,
            p.danger,
            "The search did not work",
            &skel_events::printable(why),
        )),
        Some(Known::Is(servers)) if servers.is_empty() => here.child(quiet(
            p,
            "No model server runs here. Start llama.cpp, Ollama, LM Studio, vLLM or Unsloth Studio \
             with a model, then look again.",
        )),
        Some(Known::Is(servers)) => here.children(servers.iter().map(|own| server(app, p, own))),
    };
    let again = button("Look again", ButtonVariant::Neutral)
        .disabled(matches!(app.servers, Some(Known::Asked)))
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.search();
            tx.instant();
        })
        .build(k)
        .key("servers-again");
    column = column.child(here.child(row().child(again)));
    let hosted = col()
        .key("hosted")
        .w_full()
        .gap(8.0)
        .child(label(p, "Hosted"))
        .child(offer(
            app,
            p,
            Add::Deepseek,
            "DeepSeek",
            "Sends your prompts and code to DeepSeek, and costs money. It needs a key of yours.",
        ));
    column = column.child(hosted);
    if let Some(why) = &app.not_added {
        let why = skel_events::printable(why);
        column =
            column.child(notice(p, p.danger, "The model was not added", &why).key("not-added"));
    }
    let back = button("Back", ButtonVariant::Ghost)
        .on_press(|app: &mut App, tx: &mut Tx| app.show_adds(false, tx))
        .build(k)
        .key("adds-back");
    column
        .child(quiet(
            p,
            "For any other server put NAME.config.toml in Skel's home, which is ~/.skel unless \
             SKEL_HOME says otherwise. docs/skel in Skel's source has examples.",
        ))
        .children((!first).then(|| row().child(back)))
}

/// A server on this device, with the models it has.
fn server(app: &App, p: &Pal, own: &Server) -> El {
    let name = one_row(&own.name);
    if own.wants_key {
        let how = format!("skel init --url {} --model ID", one_row(&own.base));
        return notice(
            p,
            p.warning,
            &format!("{name} wants a key"),
            "Nothing was sent to it. Name its model yourself, in a terminal:",
        )
        .child(command(app, p, &how, "init-copy"));
    }
    if own.models.is_empty() {
        let why = "It has no model that runs on this device. Load one there, then look again.";
        return notice(p, p.warning, &format!("{name} runs"), why);
    }
    let models = own.models.iter().map(|model| {
        let mut under = name.clone();
        match model.loaded {
            Some(true) => under.push_str(" · loaded"),
            Some(false) => under.push_str(" · not loaded yet"),
            None => {}
        }
        if let Some(context) = model.context.and_then(|own| u64::try_from(own).ok()) {
            under.push_str(&format!(" · {} tokens", words::tokens(context)));
        }
        let wanted = Add::Local {
            base: own.base.clone(),
            model: model.id.clone(),
        };
        offer(app, p, wanted, &one_row(&model.id), &under)
    });
    col().w_full().gap(8.0).children(models)
}

/// A model that can be added, and the button that does it.
fn offer(app: &App, p: &Pal, wanted: Add, name: &str, under: &str) -> El {
    let key = match &wanted {
        Add::Local { base, model } => format!("add-{base}-{model}"),
        Add::Deepseek => "add-deepseek".to_owned(),
    };
    let word = match app.adding.as_ref() == Some(&wanted) {
        true => "Adding",
        false => "Use this",
    };
    let use_it = button(word, ButtonVariant::Neutral)
        .disabled(app.adding.is_some())
        .on_press(move |app: &mut App, tx: &mut Tx| app.add(wanted.clone(), tx))
        .build(&kit(p))
        .key(key)
        .label(format!("Use {name}"));
    row()
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .fill(p.layer1)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(name.to_owned())
                        .font(BODY_MED)
                        .color(p.text)
                        .wrap()
                        .w_full(),
                )
                .child(quiet(p, under)),
        )
        .child(use_it)
}

fn choice(app: &App, p: &Pal, profile: &Profile) -> El {
    let chosen = app.form.profile.as_deref() == Some(profile.name.as_str());
    let name = profile.name.clone();
    let under = match (&profile.fault, &profile.model, &profile.provider) {
        (Some(_), ..) => "its file has a mistake".to_owned(),
        (None, Some(model), Some(provider)) => format!("{model} · {provider}"),
        (None, Some(own), None) | (None, None, Some(own)) => own.clone(),
        (None, None, None) => String::new(),
    };
    let under = one_row(&under);
    row()
        .key(format!("profile-{name}"))
        .role("radio")
        .checked(chosen)
        .label(format!("{name}, {under}"))
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .focusable(true)
        .focus_inset(p)
        .fill(if chosen { p.pressed } else { p.layer1 })
        .border(1.0, if chosen { p.accent } else { Color::TRANSPARENT })
        .hover(p.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.choose(&name);
            tx.instant();
        })
        .child(
            text(one_row(&profile.name))
                .font(style::UI_MED)
                .color(p.text),
        )
        .child(spacer())
        .child(
            text(under)
                .font(style::UI_SMALL)
                .color(p.muted)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
}

/// How the account of the chosen profile stands, and what the person has to do or say.
fn account(app: &App, p: &Pal, profile: &Profile) -> Option<El> {
    if let Some(fault) = &profile.fault {
        let own = notice(
            p,
            p.danger,
            "This profile cannot be read",
            &skel_events::printable(fault),
        );
        return Some(own.child(row().child(again_button(p, "profile-again"))));
    }
    let standing = match app.standings.get(&profile.name)? {
        Known::Asked => return Some(status_row(p, "account-loading", "Checking the account")),
        Known::Failed(why) => {
            let own = notice(
                p,
                p.danger,
                "The account could not be checked",
                &one_row(why),
            );
            return Some(own.child(row().child(check_again(p, profile))));
        }
        Known::Is(standing) => standing,
    };
    Some(match standing {
        Standing::None { missing: None } => return None,
        Standing::None { missing: Some(key) } => {
            let key = one_row(key);
            let why = format!(
                "This profile reads its key from {key}, which is not set. A program that is \
                 started from the desktop does not see what your shell sets. Put {key}=... into \
                 .env in Skel's home."
            );
            notice(p, p.warning, "The key is missing", &why)
                .child(row().child(check_again(p, profile)))
        }
        Standing::Ready { labels } => ready(app, p, profile, labels),
        Standing::SignedOut { login } => {
            let own = notice(
                p,
                p.warning,
                "You are signed out",
                "Run this in a terminal, then check again:",
            );
            own.child(command(app, p, login, "login-copy"))
                .child(row().child(check_again(p, profile)))
        }
        Standing::WrongAccount { why, login } => {
            let own = notice(p, p.warning, "This account does not fit", &one_row(why));
            own.child(quiet(
                p,
                "To sign in with another one, run this in a terminal:",
            ))
            .child(command(app, p, login, "login-copy"))
            .child(row().child(check_again(p, profile)))
        }
        Standing::CreditsOn { why } => {
            let own = notice(p, p.danger, "Usage credits are on", &one_row(why));
            own.child(row().child(check_again(p, profile)))
        }
        Standing::Unknown { why } => {
            let own = notice(
                p,
                p.danger,
                "The account could not be checked",
                &one_row(why),
            );
            own.child(row().child(check_again(p, profile)))
        }
    })
}

/// The account fits, as far as it was asked. What only the person knows, they have to say.
fn ready(app: &App, p: &Pal, profile: &Profile, labels: &[String]) -> El {
    let (title, box_says, more) = match profile.confirms {
        Confirms::ChatgptAccount => (
            format!(
                "Signed in as {}",
                one_row(labels.first().map_or("", String::as_str))
            ),
            "This login pays with the plan alone",
            "I checked its spending controls at chatgpt.com/settings/usage.",
        ),
        _ => (
            "Signed in to a Claude plan".to_owned(),
            "Usage credits are off for this account",
            "I checked that paid usage is off. Skel also asks Claude Code before each message, \
             and sends nothing while credits are on.",
        ),
    };
    let account = app.account(profile);
    let on = account.is_some() && app.form.confirmed == account;
    let tick = tick(p, "confirm", on, box_says, more, |app, tx| {
        app.toggle_confirmed();
        tx.instant();
    });
    let head = row()
        .gap(8.0)
        .center_y()
        .child(text("✓").font(BODY_MED).color(p.success).a11y_hidden())
        .child(label(p, &title));
    let once = quiet(p, "You are asked for each session.").font(style::UI_SMALL);
    let again = row().child(check_again(p, profile));
    framed(p).child(head).child(tick).child(once).child(again)
}

/// A box to tick, with what it says. It stands out more than most: a person who misses it
/// cannot go on, and one who ticks it has to have read it.
fn tick(
    p: &Pal,
    key: &'static str,
    on: bool,
    says: &str,
    more: &str,
    toggle: impl Fn(&mut App, &mut Tx) + 'static,
) -> El {
    let mark = text(if on { "✓" } else { " " }).font(BODY_MED);
    let square = row()
        .size(18.0, 18.0)
        .center()
        .radius(4.0)
        .fill(if on { p.accent } else { p.bg_base })
        .border(1.5, if on { p.accent } else { p.muted })
        .a11y_hidden()
        .child(mark.color(p.on_fill));
    row()
        .key(key)
        .role("checkbox")
        .checked(on)
        .label(says.to_owned())
        .description(more.to_owned())
        .w_full()
        .gap(10.0)
        .py(4.0)
        .radius(6.0)
        .focusable(true)
        .focus_default(p)
        .on_press(toggle)
        .child(square)
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(label(p, says))
                .child(quiet(p, more)),
        )
}

fn framed(p: &Pal) -> El {
    col()
        .key("account")
        .role("group")
        .label("Account")
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .radius(8.0)
        .fill(p.layer1)
}

fn notice(p: &Pal, ink: Color, title: &str, why: &str) -> El {
    let head = row()
        .gap(8.0)
        .center_y()
        .child(text("▲").font(BODY_MED).color(ink).a11y_hidden())
        .child(label(p, title));
    framed(p)
        .role("status")
        .child(head)
        .child(quiet(p, why).selectable(true))
}

/// A command that only the person runs, with a button that copies it.
fn command(app: &App, p: &Pal, words: &str, key: &'static str) -> El {
    let own = words.to_owned();
    let word = match session_view::copied::is_copied(app, key) {
        true => "Copied",
        false => "Copy",
    };
    let copy = button(word, ButtonVariant::Neutral)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(own.clone());
            session_view::copied::mark_copied(app, key, tx);
        })
        .build(&kit(p))
        .key(key);
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(words.to_owned())
                .key("login-command")
                .font(style::CODE)
                .color(p.text)
                .wrap_anywhere()
                .selectable(true)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .px(10.0)
                .py(6.0)
                .radius(6.0)
                .fill(p.bg_base),
        )
        .child(copy)
}

fn check_again(p: &Pal, profile: &Profile) -> El {
    let name = profile.name.clone();
    button("Check again", ButtonVariant::Neutral)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.check(&name);
            tx.instant();
        })
        .build(&kit(p))
        .key("check-again")
}

fn again_button(p: &Pal, key: &'static str) -> El {
    button("Look again", ButtonVariant::Neutral)
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.look();
            tx.instant();
        })
        .build(&kit(p))
        .key(key)
}

fn trouble(p: &Pal, title: &str, why: &str, key: &'static str) -> El {
    notice(p, p.danger, title, &skel_events::printable(why))
        .child(row().child(again_button(p, key)))
}

pub fn opening(p: &Pal) -> El {
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(|app: &mut App, tx: &mut Tx| app.leave(Next::Home, tx))
        .build(&kit(p))
        .key("cancel-open");
    col()
        .key("opening")
        .center()
        .gap(16.0)
        .child(parts::logo(p, 64.0))
        .child(status_row(p, "opening-status", "Starting the session"))
        .child(cancel)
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
        "The session did not start",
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
                .child(fact("works in", folder(app, &session.cwd))),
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
        None => "You left this session",
    };
    let said = match why {
        Some(why) => format!(
            "{}\nWhat was said is saved. Whatever still ran was stopped, and nothing that waited was \
             allowed.",
            skel_events::printable(why)
        ),
        None => "It is saved, and you can go on from here.".into(),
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
        own = own.child(quiet(p, "What you wrote last is kept for when you resume."));
    }
    own.child(row().gap(8.0).child(resume).child(new))
}
