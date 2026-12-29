use super::super::tests::*;
use super::*;
use skel_events::window::Profile;

fn model(id: &str, efforts: &[&str], effort: Option<&str>) -> Model {
    let efforts = efforts.iter().map(|own| ((*own).into(), String::new()));
    Model {
        id: id.into(),
        name: id.to_uppercase(),
        context: Some(200_000),
        efforts: efforts.collect(),
        effort: effort.map(Into::into),
    }
}

/// The form with three providers, one of which is signed out.
fn window() -> Window {
    let mut w = Window::over(form());
    w.rt.update(|app, tx| {
        let profile = |name: &str, model: &str| Profile {
            name: name.into(),
            model: Some(model.into()),
            ..Profile::default()
        };
        app.known = Known::Is(Home {
            profiles: vec![
                profile("claude", "haiku"),
                profile("plan", "luna"),
                profile("router", "a/b"),
            ],
            ..Home::default()
        });
        for name in ["claude", "router"] {
            let ready = Standing::None { missing: None };
            app.standings.insert(name.into(), Known::Is(ready));
        }
        let login = "l".to_owned();
        app.standings
            .insert("plan".into(), Known::Is(Standing::SignedOut { login }));
        let claude = vec![
            model("haiku", &["low", "high"], Some("low")),
            model("opus", &["low", "high"], Some("low")),
        ];
        app.models.insert("claude".into(), Known::Is(claude));
        app.models.insert("plan".into(), Known::Is(vec![]));
        let router = (0..20).map(|at| model(&format!("maker/m{at}"), &[], None));
        app.models
            .insert("router".into(), Known::Is(router.collect()));
        app.choose("claude");
        tx.instant();
    });
    w.waits(0.2);
    w
}

fn ids(w: &Window) -> Vec<String> {
    let all = w.rt.state.picks().into_iter().flat_map(|own| own.picks);
    all.map(|own| match own {
        Pick::Model { model, .. } => model.id,
        Pick::Setup { profile, .. } => format!("set up {profile}"),
        Pick::Named { id, .. } => format!("named {id}"),
    })
    .collect()
}

#[test]
fn a_model_of_any_provider_is_found_by_its_name() {
    let mut w = window();
    assert!(w.reads("HAIKU") && w.has("effort-choice"));
    w.click("model-button");
    w.waits(0.3);
    let found = w.rt.a11y_audit();
    assert!(found.is_empty(), "{found:#?}");
    // Those of the chosen one come first, and of a long list only some.
    let all = ids(&w);
    assert_eq!(all[..3], ["haiku", "opus", "set up plan"]);
    assert_eq!(all.len(), 3 + FIRST);
    assert!(w.reads("14 more"));
    w.types("M17");
    assert_eq!(ids(&w), ["maker/m17", "named M17"]);
    w.key(Key::Enter);
    w.waits(0.3);
    let app = &w.rt.state;
    assert_eq!(app.form.profile.as_deref(), Some("router"));
    assert_eq!(app.wanted().unwrap().model.as_deref(), Some("maker/m17"));
    // That one takes no effort.
    assert!(!w.has("effort-choice") && w.rt.state.edit.focused);
    // One that nobody listed goes by its name.
    w.click("model-button");
    w.waits(0.3);
    w.types("new/one");
    assert_eq!(ids(&w), ["named new/one"]);
    w.key(Key::Enter);
    w.waits(0.3);
    let open = w.rt.state.wanted().unwrap();
    assert_eq!(open.model.as_deref(), Some("new/one"));
    // Each provider has the last choice again.
    w.rt.update(|app, _| app.choose("claude"));
    assert_eq!(w.rt.state.wanted().unwrap().model, None);
    w.rt.update(|app, _| app.choose("router"));
    let open = w.rt.state.wanted().unwrap();
    assert_eq!(open.model.as_deref(), Some("new/one"));
}

#[test]
fn a_star_puts_a_model_first_and_picks_nothing() {
    let mut w = window();
    w.click("model-button");
    w.waits(0.3);
    w.click("star-claude-opus");
    assert_eq!(ids(&w)[..2], ["opus", "haiku"]);
    assert!(w.has("models") && w.rt.state.form.model.is_none());
    w.click("star-claude-opus");
    assert_eq!(ids(&w)[..2], ["haiku", "opus"]);
}

#[test]
fn a_provider_that_is_not_ready_leads_to_its_settings() {
    let mut w = window();
    w.click("model-button");
    w.waits(0.3);
    w.types("plan");
    assert_eq!(ids(&w)[0], "set up plan");
    w.key(Key::Enter);
    w.waits(0.3);
    assert_eq!(w.rt.state.dialog, Some(Dialog::Settings));
    assert_eq!(w.rt.state.tab, Tab::Providers);
}

#[test]
fn a_session_begins_with_the_effort_that_was_chosen() {
    let mut w = window();
    w.rt.update(|app, tx| {
        app.choose_effort("high", tx);
        assert_eq!(app.chosen_effort().as_deref(), Some("high"));
    });
    let (engine, asked, says) = Engine::pretend();
    w.rt.update(move |app, _| {
        app.edit = TextEdit::new("go");
        app.begins = true;
        app.first_effort = app.chosen_effort();
        app.engine = Some(engine);
    });
    let efforts = ["low", "high"].map(|own| (own.to_owned(), String::new()));
    let opened = Down::Opened {
        run: Run("r".into()),
        session: Box::new(skel_events::Session {
            effort: Some("low".into()),
            efforts: efforts.to_vec(),
            ..session()
        }),
    };
    says.send(Word::Says(opened)).unwrap();
    w.waits(0.2);
    let told: Vec<_> = asked.try_iter().collect();
    let told = told.into_iter().map(|up| match up {
        Up::Do { request, .. } => request,
        other => panic!("{other:?}"),
    });
    // It counts from the next turn on, so it is said before the message.
    let wanted = [Request::Effort("high".into()), Request::Say("go".into())];
    assert_eq!(told.collect::<Vec<_>>(), wanted);
}
