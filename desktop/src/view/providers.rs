//! The services that answer: the profiles there are, how each stands and the one thing it needs next,
//! and what else can be added. T3 Code's settings of its providers gave the idea of a dot, a word and
//! one button for each.
//!
//! No credential is read or kept here. A sign-in is the engine's, in the person's browser, and a key
//! goes to the engine as it was written.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::button;
use opencode_ui::widgets::status_row;
use rune::Color;
use rune::El;
use rune::TextEdit;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;
use rune_kit::TextInput;
use skel_events::one_row;
use skel_events::window::Add;
use skel_events::window::Confirms;
use skel_events::window::NewProfile;
use skel_events::window::Profile;
use skel_events::window::Server;
use skel_events::window::Service;
use skel_events::window::Standing;

use super::home::label;
use super::home::quiet;
use super::home::under;
use super::parts;
use crate::app::App;
use crate::app::Known;
use crate::errand::What;
use crate::errand::Writes;
use crate::words;

/// The page of the settings: every profile, and what can be added.
pub fn page(app: &App, p: &Pal) -> El {
    let mut all = col().key("providers").w_full().gap(20.0);
    let list = match &app.known {
        Known::Asked => status_row(p, "providers-loading", "Loading your profiles"),
        Known::Failed(why) => trouble(p, "Couldn't load your profiles", why, "providers-again"),
        Known::Is(home) if home.profiles.is_empty() => {
            quiet(p, "No profiles yet. Add a provider below.")
        }
        Known::Is(home) => {
            let rows = home.profiles.iter().map(|own| provider(app, p, own));
            parts::rows(p, rows)
        }
    };
    let again = button("Check all", ButtonVariant::Ghost)
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.check_all(/*again*/ true);
            tx.instant();
        })
        .build(&kit(p))
        .key("check-all");
    let head = row()
        .w_full()
        .center_y()
        .child(label(p, "Your providers"))
        .child(spacer())
        .child(again);
    all = all.child(col().w_full().gap(8.0).child(head).child(list));
    all.children(more(app, p))
}

/// What a person without any profile sees first.
pub fn first(app: &App, p: &Pal) -> El {
    let head = row()
        .gap(12.0)
        .center_y()
        .child(parts::logo(p, 40.0))
        .child(
            col()
                .shrink()
                .min_w(0.0)
                .child(
                    text("Choose a model to start")
                        .role("heading")
                        .font(super::home::TITLE)
                        .color(p.text),
                )
                .child(quiet(
                    p,
                    "With a model on this machine, Skel sends your code only to that model's \
                     server.",
                )),
        );
    col().gap(20.0).child(head).children(more(app, p))
}

/// What can be added: the models that run on this device, and the services there is no profile for.
fn more(app: &App, p: &Pal) -> Vec<El> {
    let k = &kit(p);
    let mut here = col().key("servers").w_full().gap(8.0);
    here = match &app.servers {
        None | Some(Known::Asked) => here.child(status_row(
            p,
            "servers-loading",
            "Looking for model servers on this machine",
        )),
        Some(Known::Failed(why)) => here.child(notice(
            p,
            p.danger,
            "Couldn't search for model servers",
            &skel_events::printable(why),
        )),
        Some(Known::Is(servers)) if servers.is_empty() => here.child(quiet(
            p,
            "No model server found. Start llama.cpp, Ollama, LM Studio, vLLM or Unsloth Studio \
             with a model, then look again.",
        )),
        Some(Known::Is(servers)) => here.children(servers.iter().map(|own| server(app, p, own))),
    };
    let again = button("Look again", ButtonVariant::Ghost)
        .disabled(matches!(app.servers, Some(Known::Asked)))
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.search();
            tx.instant();
        })
        .build(k)
        .key("servers-again");
    let head = row()
        .w_full()
        .center_y()
        .child(label(p, "Add a local model"))
        .child(spacer())
        .child(again);
    let here = col().w_full().gap(8.0).child(head).child(here);
    let offers = match &app.known {
        Known::Is(home) => &home.offers[..],
        _ => &[],
    };
    let mut hosted = col().key("hosted").w_full().gap(8.0);
    hosted = hosted.child(label(p, "Add a service").key("hosted-head"));
    let offers = offers.iter().map(|service| {
        let (key, called, takes) = about(*service);
        let wanted = Add::Service(NewProfile::of(*service));
        let writes = app.writes.as_ref();
        let writes = writes.filter(|own| own.service == *service);
        let form = writes.map(|writes| adding(app, p, writes).mb(12.0));
        let own = col().key(format!("service-{key}")).w_full();
        own.child(offer(app, p, wanted, called, takes))
            .children(form)
    });
    hosted = hosted.child(parts::rows(p, offers).key("offers"));
    let hosted =
        hosted.child(quiet(p, "A service receives your prompts and code.").key("hosted-note"));
    let refused = app.not_added.as_ref().map(|why| {
        let why = skel_events::printable(why);
        notice(p, p.danger, "Couldn't add the profile", &why).key("not-added")
    });
    let mut all = vec![here, hosted];
    all.extend(refused);
    all
}

/// What a service is called here, and what it takes.
fn about(service: Service) -> (&'static str, &'static str, &'static str) {
    match service {
        Service::ClaudeCode => (
            "claude",
            "Claude",
            "Uses your Claude plan through Claude Code. You sign in with your browser.",
        ),
        Service::Chatgpt => (
            "chatgpt",
            "ChatGPT",
            "Uses your ChatGPT plan. You sign in with your browser.",
        ),
        Service::Antigravity => (
            "antigravity",
            "Antigravity",
            "Uses your Google AI plan through Antigravity's own program, agy. You sign in there.",
        ),
        Service::Deepseek => ("deepseek", "DeepSeek", "Costs money. Needs an API key."),
        Service::Openrouter => (
            "openrouter",
            "OpenRouter",
            "Many models with one API key. Most cost money.",
        ),
        Service::Other => (
            "other",
            "Other service",
            "Any service with Chat Completions or the Responses API, or a server of your own.",
        ),
    }
}

/// How a profile stands, in a color and a few words.
fn state(app: &App, p: &Pal, profile: &Profile) -> (Color, String) {
    if profile.fault.is_some() {
        return (p.danger, "Its file has an error".into());
    }
    let (ink, words) = match app.standings.get(&profile.name) {
        None => (p.muted, "Not checked"),
        Some(Known::Asked) => (p.muted, "Checking"),
        Some(Known::Failed(_)) => (p.danger, "Couldn't check it"),
        Some(Known::Is(own)) => match own {
            Standing::None {
                missing: Some(_), ..
            } => (p.warning, "API key missing"),
            Standing::None { saved: true, .. } => (p.success, "API key set"),
            Standing::None { .. } if profile.key.is_some() => {
                (p.success, "API key set in your environment")
            }
            Standing::None { .. } => (p.success, "No API key needed"),
            Standing::Ready { labels } => {
                let who = labels
                    .first()
                    .map(|own| format!("Signed in as {}", one_row(own)));
                return (p.success, who.unwrap_or_else(|| "Signed in".into()));
            }
            Standing::SignedOut { .. } => (p.warning, "Signed out"),
            Standing::NotInstalled { .. } => (p.warning, "The program it needs isn't ready"),
            Standing::WrongAccount { .. } => (p.warning, "This account can't be used as it is"),
            Standing::CreditsOn { .. } => (p.danger, "Usage credits are on"),
            Standing::Unknown { .. } => (p.danger, "Couldn't check it"),
        },
    };
    (ink, words.into())
}

/// One profile: how it stands, the one thing to do about it, and the way out of it.
fn provider(app: &App, p: &Pal, profile: &Profile) -> El {
    let k = &kit(p);
    let name = profile.name.clone();
    let (ink, words) = state(app, p, profile);
    let standing = match app.standings.get(&name) {
        Some(Known::Is(own)) => Some(own),
        _ => None,
    };
    let writes = app.key_for.as_ref() == Some(&name);
    let signs = app.is_at(What::SignIn, &name);
    let asks = app.leaves.as_ref() == Some(&name);
    let goes = [What::SignOut, What::Forget]
        .into_iter()
        .find(|what| app.is_at(*what, &name));
    let busy = writes || signs || asks || goes.is_some();
    let next = match standing {
        _ if profile.fault.is_some() || busy => None,
        Some(Standing::SignedOut { .. } | Standing::WrongAccount { .. }) => {
            Some(sign_in_button(p, profile, "Sign in"))
        }
        Some(Standing::None { missing, .. }) if profile.key.is_some() => {
            let (word, variant) = match missing {
                Some(_) => ("Add key", ButtonVariant::Contrast),
                None => ("Change key", ButtonVariant::Neutral),
            };
            let of = name.clone();
            let own = button(word, variant)
                .on_press(move |app: &mut App, tx: &mut Tx| app.write_key(&of, tx))
                .build(k)
                .key(format!("key-for-{name}"));
            Some(own.label(format!("{word}, {name}")))
        }
        // There is nothing about it that could be another way, or the button is beside the command.
        Some(Standing::None { .. } | Standing::NotInstalled { .. }) => None,
        // "Check all" is above for an account that is as it should be.
        Some(Standing::Ready { .. }) => None,
        _ => Some(check_again(p, profile)),
    };
    let leave = match standing {
        _ if profile.fault.is_some() || busy => None,
        // Antigravity has nothing to confirm. Its login is for its own program to end.
        Some(Standing::Ready { .. }) if profile.confirms == Confirms::Nothing => None,
        Some(Standing::Ready { .. } | Standing::CreditsOn { .. }) => Some("Sign out"),
        Some(Standing::None { saved: true, .. }) => Some("Remove key"),
        _ => None,
    };
    let leave = leave.map(|word| {
        let of = name.clone();
        let own = button(word, ButtonVariant::Ghost)
            .on_press(move |app: &mut App, tx: &mut Tx| app.ask_to_let_go(&of, tx))
            .build(k)
            .key(format!("leave-{name}"));
        own.label(format!("{word}, {name}"))
    });
    let detail = match standing {
        _ if writes => Some(key(app, p, profile)),
        _ if signs => Some(sign_in(app, p, profile, framed(p))),
        _ if asks => Some(ask_to_let_go(app, p, profile)),
        _ if goes == Some(What::SignOut) => {
            Some(framed(p).child(status_row(p, "leaving-account", "Signing out")))
        }
        _ if goes.is_some() => {
            Some(framed(p).child(status_row(p, "leaving-account", "Removing the key")))
        }
        Some(
            Standing::CreditsOn { why }
            | Standing::Unknown { why }
            | Standing::WrongAccount { why, .. },
        ) => Some(quiet(p, one_row(why)).wrap_anywhere()),
        Some(Standing::NotInstalled { why, command }) => {
            // The row has said already what is wrong.
            let own = col().w_full().gap(10.0).child(quiet(p, one_row(why)));
            Some(install(app, p, profile, own, command))
        }
        _ => {
            let failed = match app.standings.get(&name) {
                Some(Known::Failed(why)) => Some(why),
                _ => profile.fault.as_ref(),
            };
            failed.map(|why| quiet(p, skel_events::printable(why)).wrap_anywhere())
        }
    };
    // Below it says that its file has a mistake.
    let what = match profile.fault {
        Some(_) => String::new(),
        None => under(profile),
    };
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .child(text(one_row(&name)).font(BODY_MED).color(p.text).truncate())
                .children(
                    (!what.is_empty())
                        .then(|| text(what).font(style::UI_SMALL).color(p.muted).truncate()),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(row().size(6.0, 6.0).radius(3.0).fill(ink).a11y_hidden())
                        .child(text(words).font(style::UI_SMALL).color(p.text).truncate()),
                ),
        )
        .children(leave)
        .children(next);
    let after = app.after_leaving.as_ref();
    let after = after.filter(|(of, _)| *of == name);
    let after = after.map(|(_, note)| {
        let own = quiet(p, one_row(note)).key("after-leaving").role("status");
        own.wrap_anywhere().selectable(true)
    });
    let refused = (!writes && !signs)
        .then(|| refused(app, p, &name))
        .flatten();
    col()
        .key(format!("provider-{name}"))
        .role("group")
        .label(one_row(&name))
        .w_full()
        .py(12.0)
        .gap(10.0)
        .child(head)
        .children(detail)
        .children(after)
        .children(refused)
}

/// Before a login or a key is gone: what goes with it.
fn ask_to_let_go(app: &App, p: &Pal, profile: &Profile) -> El {
    let k = &kit(p);
    let whose = app.label(&profile.name).map(one_row);
    let title = match (profile.confirms, whose) {
        (Confirms::TeamCredits, _) => "Sign out of Claude?".to_owned(),
        (Confirms::ChatgptAccount, Some(whose)) => format!("Sign out of ChatGPT as {whose}?"),
        (Confirms::ChatgptAccount, None) => "Sign out of ChatGPT?".to_owned(),
        (Confirms::Nothing, _) => "Remove the API key?".to_owned(),
    };
    let (what, word) = match profile.confirms {
        Confirms::TeamCredits => (
            "This signs Claude Code out of every account on this machine, in your terminal too. It \
             also deletes the MCP server logins and plugin secrets that Claude Code saved, and can \
             end those logins on your other computers. Open Claude sessions stop working.",
            "Sign out",
        ),
        Confirms::ChatgptAccount => (
            "Skel deletes the login from this machine and asks OpenAI to end it. Open ChatGPT \
             sessions may stop working until you sign in again.",
            "Sign out",
        ),
        Confirms::Nothing => (
            "Skel deletes its copy of the key. Open sessions keep it until you close them. The key \
             itself works until you end it on the provider's website.",
            "Remove key",
        ),
    };
    let shares = |own: &&Profile| {
        own.name != profile.name
            && own.confirms == profile.confirms
            && (own.confirms != Confirms::Nothing || own.key == profile.key)
    };
    let others = app.profiles().iter().filter(shares);
    let others: Vec<String> = others
        .map(|own| format!("\u{201c}{}\u{201d}", one_row(&own.name)))
        .collect();
    let others = match &others[..] {
        [] => String::new(),
        [one] => format!(" The profile {one} uses it too."),
        all => format!(" These profiles use it too: {}.", all.join(", ")),
    };
    let yes = button(word, ButtonVariant::Danger)
        .on_press(App::let_go)
        .build(k)
        .key("leave-yes");
    let no = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::keep_account)
        .build(k)
        .key("leave-cancel");
    framed(p)
        .role("alertdialog")
        .label(title.clone())
        .described_by("leave-what")
        .child(label(p, &title))
        .child(quiet(p, format!("{what}{others}")).key("leave-what"))
        .child(row().gap(8.0).child(yes).child(no))
}

fn not_installed(app: &App, p: &Pal, profile: &Profile, why: &str, words: &str) -> El {
    let own = notice(
        p,
        p.warning,
        "The program it needs isn't ready",
        &one_row(why),
    );
    install(app, p, profile, own, words)
}

/// The command that the person runs to have it, under what `own` says.
fn install(app: &App, p: &Pal, profile: &Profile, own: El, words: &str) -> El {
    own.child(quiet(p, "Run this in a terminal, then check again:"))
        .child(command(app, p, words, "login-copy"))
        .child(row().child(check_again(p, profile)))
}

/// Why the last thing that was tried for `profile` did not work.
fn refused(app: &App, p: &Pal, profile: &str) -> Option<El> {
    let why = skel_events::printable(app.refusal(profile)?);
    let own = text(why).key("refused").role("alert").font(BODY);
    Some(
        own.color(p.danger)
            .wrap_anywhere()
            .w_full()
            .selectable(true),
    )
}

fn sign_in_button(p: &Pal, profile: &Profile, word: &str) -> El {
    let name = profile.name.clone();
    button(word, ButtonVariant::Contrast)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.sign_in(&name);
            tx.instant();
        })
        .build(&kit(p))
        .key(format!("sign-in-{}", profile.name))
        .label(format!("{word}, {}", profile.name))
}

/// The buttons under an account that is not signed in: the browser does it, and nothing is typed.
fn sign_in(app: &App, p: &Pal, profile: &Profile, own: El) -> El {
    if app.is_at(What::SignIn, &profile.name) {
        let cancel = button("Cancel", ButtonVariant::Neutral)
            .on_press(|app: &mut App, tx: &mut Tx| {
                app.give_up();
                tx.instant();
            })
            .build(&kit(p))
            .key("sign-in-cancel");
        return own
            .child(status_row(p, "signing-in", "Continue in your browser"))
            .child(row().child(cancel));
    }
    let word = match profile.confirms {
        Confirms::ChatgptAccount => "Sign in with ChatGPT",
        _ => "Sign in with Claude",
    };
    let go = sign_in_button(p, profile, word);
    let buttons = row().gap(8.0).child(go).child(check_again(p, profile));
    own.children(refused(app, p, &profile.name)).child(buttons)
}

/// Where the person gives the key of `profile`.
fn key(app: &App, p: &Pal, profile: &Profile) -> El {
    let k = &kit(p);
    if app.is_at(What::Key, &profile.name) {
        return framed(p).child(status_row(p, "saving-key", "Saving the key"));
    }
    let whose = one_row(profile.provider.as_deref().unwrap_or(&profile.name));
    let name = profile.name.clone();
    let save = move |app: &mut App, tx: &mut Tx| app.save_key(&name, tx);
    let field = TextInput::new(&app.key)
        .label("API key")
        .placeholder("Paste your key")
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(|app: &mut App| &mut app.key)
        .on_submit(save.clone())
        .build(k)
        .key("key")
        .w_full();
    let save = button("Save key", ButtonVariant::Contrast)
        .disabled(app.key.text.trim().is_empty())
        .on_press(save)
        .build(k)
        .key("key-save");
    let cancel = app.key_for.is_some().then(|| {
        button("Cancel", ButtonVariant::Ghost)
            .on_press(App::leave_key)
            .build(k)
            .key("key-cancel")
    });
    framed(p)
        .child(label(p, &format!("API key for {whose}")))
        .child(field)
        .child(quiet(
            p,
            "Skel saves the key in .env in the Skel home, where only you can read it and \
             sandboxed commands cannot. This window keeps no copy.",
        ))
        .children(refused(app, p, &profile.name))
        .child(row().gap(8.0).child(save).children(cancel))
}

/// A server on this device, with the models it has.
fn server(app: &App, p: &Pal, own: &Server) -> El {
    let name = one_row(&own.name);
    if own.wants_key {
        let how = format!("skel init --url {} --model ID", one_row(&own.base));
        return notice(
            p,
            p.warning,
            &format!("{name} requires an API key"),
            "Skel sent it nothing. To write a profile, run this in a terminal with your model's \
             ID:",
        )
        .child(command(app, p, &how, "init-copy"));
    }
    if own.models.is_empty() {
        let why = "It has no model that runs on this machine. Load one there, then look again.";
        return notice(p, p.warning, &format!("{name} is running"), why);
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
    parts::rows(p, models)
}

/// A model that can be added, and the button that does it.
fn offer(app: &App, p: &Pal, wanted: Add, name: &str, under: &str) -> El {
    let key = match &wanted {
        Add::Local { base, model } => format!("add-{base}-{model}"),
        Add::Service(own) => format!("add-{}", about(own.service).0),
    };
    let word = match &wanted {
        own if app.adding.as_ref() == Some(own) => "Adding",
        Add::Local { .. } => "Use this",
        Add::Service(_) => "Set up",
    };
    let row_key = format!("row-{key}");
    let use_it = button(word, ButtonVariant::Neutral)
        .disabled(app.adding.is_some())
        .on_press(move |app: &mut App, tx: &mut Tx| app.pick(wanted.clone(), tx))
        .build(&kit(p))
        .key(key)
        .label(format!("{word}, {name}"));
    row()
        .key(row_key)
        .w_full()
        .py(12.0)
        .gap(12.0)
        .center_y()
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

/// What the person has to write of a service before it is there.
fn adding(app: &App, p: &Pal, writes: &Writes) -> El {
    let k = &kit(p);
    let mut own = framed(p).key("adding").label("New profile");
    if app.adding.is_some() {
        return own.child(status_row(p, "adding-now", "Adding the profile"));
    }
    if writes.service == Service::Other {
        own = own
            .child(field(app, p, "add-name", "Name", "my-server", |own| {
                &mut own.name
            }))
            .child(field(
                app,
                p,
                "add-url",
                "Address",
                "https://api.example.com/v1",
                |own| &mut own.url,
            ));
    }
    if matches!(writes.service, Service::Other | Service::Openrouter) {
        own = own.child(field(
            app,
            p,
            "add-model",
            "Model",
            "The model's ID there",
            |own| &mut own.model,
        ));
    }
    if writes.service == Service::Openrouter {
        own = own.child(quiet(
            p,
            "Any model from openrouter.ai/models that can use tools.",
        ));
    }
    if writes.service == Service::Other {
        let wires = SegmentedControl::new(&["Chat", "Responses"], Some(usize::from(!writes.chat)))
            .on_pick(|app: &mut App, at: usize, tx: &mut Tx| {
                if let Some(writes) = &mut app.writes {
                    writes.chat = at == 0;
                }
                tx.instant();
            })
            .build(k)
            .key("add-wire");
        own = own
            .child(
                col()
                    .gap(6.0)
                    .child(label(p, "API"))
                    .child(row().child(wires)),
            )
            .child(quiet(
                p,
                "Chat means Chat Completions, which most services have. A service on the \
                 internet needs https:// and an API key, which you enter next. A server on this \
                 machine has an address like http://127.0.0.1:8080/v1.",
            ))
            .child(tick(
                p,
                "add-key",
                writes.key,
                "My own server requires a key",
                "Not needed for a service on the internet, which always requires one.",
                |app, tx| {
                    if let Some(writes) = &mut app.writes {
                        writes.key = !writes.key;
                    }
                    tx.instant();
                },
            ));
    }
    let add = button("Add", ButtonVariant::Contrast)
        .on_press(App::add_written)
        .build(k)
        .key("add-now");
    let cancel = button("Cancel", ButtonVariant::Ghost)
        .on_press(App::leave_writes)
        .build(k)
        .key("add-cancel");
    own.child(row().gap(8.0).child(add).child(cancel))
}

/// A line of the form for a new profile.
fn field(
    app: &App,
    p: &Pal,
    key: &'static str,
    name: &'static str,
    like: &'static str,
    of: fn(&mut Writes) -> &mut TextEdit,
) -> El {
    let Some(writes) = &app.writes else {
        return col();
    };
    let edit = match key {
        "add-name" => &writes.name,
        "add-url" => &writes.url,
        _ => &writes.model,
    };
    let own = TextInput::new(edit)
        .label(name)
        .placeholder(like)
        .width(None)
        .selection_style(p.field_selection)
        .on_edit(move |app: &mut App| match &mut app.writes {
            Some(writes) => of(writes),
            // A key that comes after the form is gone is written nowhere that is read.
            None => &mut app.lost,
        })
        .on_submit(App::add_written)
        .build(&kit(p))
        .key(key)
        .w_full();
    col().w_full().gap(6.0).child(label(p, name)).child(own)
}

/// How the account of the chosen profile stands, and what the person has to do or say.
pub fn account(app: &App, p: &Pal, profile: &Profile) -> Option<El> {
    if let Some(fault) = &profile.fault {
        let own = notice(
            p,
            p.danger,
            "Couldn't read this profile",
            &skel_events::printable(fault),
        );
        return Some(own.child(row().child(again_button(p, "profile-again"))));
    }
    let standing = match app.standings.get(&profile.name)? {
        Known::Asked => return Some(status_row(p, "account-loading", "Checking the account")),
        Known::Failed(why) => {
            let own = notice(p, p.danger, "Couldn't check the account", &one_row(why));
            return Some(own.child(row().child(check_again(p, profile))));
        }
        Known::Is(standing) => standing,
    };
    Some(match standing {
        Standing::None { missing: None, .. } => return None,
        Standing::None {
            missing: Some(_), ..
        } => key(app, p, profile),
        Standing::NotInstalled { why, command } => not_installed(app, p, profile, why, command),
        Standing::Ready { labels } => ready(app, p, profile, labels),
        Standing::SignedOut { .. } => {
            let own = notice(
                p,
                p.warning,
                "You are signed out",
                "You sign in on the service's own page in your browser. This window never sees \
                 your password or login.",
            );
            sign_in(app, p, profile, own)
        }
        Standing::WrongAccount { why, .. } => {
            let own = notice(
                p,
                p.warning,
                "This account can't be used as it is",
                &one_row(why),
            );
            sign_in(app, p, profile, own)
        }
        Standing::CreditsOn { why } => {
            let own = notice(p, p.danger, "Usage credits are on", &one_row(why));
            own.child(row().child(check_again(p, profile)))
        }
        Standing::Unknown { why } => {
            let own = notice(p, p.danger, "Couldn't check the account", &one_row(why));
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
            "I checked that paid usage is off. Skel also asks Claude Code before each turn, \
             and sends nothing if credits are reported as on. That report can be out of date or \
             missing.",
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
    let once = quiet(p, "Skel asks this for every session.").font(style::UI_SMALL);
    let again = row().child(check_again(p, profile));
    framed(p).child(head).child(tick).child(once).child(again)
}

/// A box to tick, with what it says. It stands out more than most: a person who misses it
/// cannot go on, and one who ticks it has to have read it.
pub fn tick(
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

pub fn framed(p: &Pal) -> El {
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

pub fn notice(p: &Pal, ink: Color, title: &str, why: &str) -> El {
    let head = row()
        .gap(8.0)
        .center_y()
        .child(text("▲").font(BODY_MED).color(ink).a11y_hidden())
        .child(label(p, title));
    framed(p)
        .role("status")
        .child(head)
        .child(quiet(p, why).wrap_anywhere().selectable(true))
}

/// A command that only the person runs, with a button that copies it.
pub fn command(app: &App, p: &Pal, words: &str, key: &'static str) -> El {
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

pub fn check_again(p: &Pal, profile: &Profile) -> El {
    let name = profile.name.clone();
    button("Check again", ButtonVariant::Neutral)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.check(&name);
            tx.instant();
        })
        .build(&kit(p))
        .key("check-again")
}

pub fn again_button(p: &Pal, key: &'static str) -> El {
    button("Look again", ButtonVariant::Neutral)
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.look();
            tx.instant();
        })
        .build(&kit(p))
        .key(key)
}

pub fn trouble(p: &Pal, title: &str, why: &str, key: &'static str) -> El {
    notice(p, p.danger, title, &skel_events::printable(why))
        .child(row().child(again_button(p, key)))
}
