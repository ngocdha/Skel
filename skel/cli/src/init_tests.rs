//! Unit tests for `skel init` server discovery, loaded-model priority, and profile generation (`init.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use skel_events::window::NewProfile;
use skel_events::window::Service;

use super::*;

const BASE: &str = "http://127.0.0.1:8080/v1";

fn model(id: &str, loaded: Option<bool>, context: Option<i64>) -> Model {
    Model {
        id: id.into(),
        loaded,
        context,
        ..Model::default()
    }
}

fn choice(id: &str, context: Option<i64>) -> Choice {
    Choice {
        base: BASE.into(),
        model: model(id, None, context),
        key: false,
    }
}

fn has(base: &str, models: &[Model]) -> (String, Said) {
    (base.into(), Said::Models(models.to_vec()))
}

fn ids(found: &[(String, Said)], wanted: Option<&str>) -> Vec<String> {
    let choices = choices(found, wanted).unwrap();
    choices.into_iter().map(|own| own.model.id).collect()
}

fn refused(found: &[(String, Said)], wanted: Option<&str>) -> String {
    choices(found, wanted).unwrap_err().to_string()
}

struct Home {
    _root: tempfile::TempDir,
    at: AbsolutePathBuf,
}

fn home() -> Home {
    let root = tempfile::tempdir().unwrap();
    let at = AbsolutePathBuf::from_absolute_path(root.path().canonicalize().unwrap()).unwrap();
    Home { _root: root, at }
}

impl Home {
    async fn write(&self, text: &str) -> anyhow::Result<Option<PathBuf>> {
        let path = self.at.join("local.config.toml");
        write(&self.at, &"local".parse().unwrap(), &path, text, true).await
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.at.join(name)).ok()
    }
}

#[test]
fn a_loaded_model_comes_before_the_installed_ones() {
    let some = [
        model("a", Some(false), None),
        model("b", Some(true), Some(4096)),
        model("c:cloud", Some(true), None),
    ];
    assert_eq!(ids(&[has(BASE, &some)], None), ["b"]);
    assert_eq!(ids(&[has(BASE, &some)], Some("a")), ["a"]);
    // With none loaded there is only the person to ask.
    let none = [model("a", Some(false), None), model("b", Some(false), None)];
    assert_eq!(ids(&[has(BASE, &none)], None), ["a", "b"]);
}

#[test]
fn what_cannot_be_chosen_says_what_to_do() {
    let locked = ("http://127.0.0.1:8888/v1".to_string(), Said::WantsKey);
    let silent = (BASE.to_string(), Said::Silent("refused".into()));
    for (found, wanted, part) in [
        (vec![silent.clone()], None, "11434 (Ollama)"),
        (vec![silent.clone()], Some("a"), "--url"),
        (
            vec![silent, locked.clone()],
            None,
            "--url http://127.0.0.1:8888/v1 --model ID. For Unsloth Studio",
        ),
        (vec![has(BASE, &[])], None, "has no model"),
        (
            vec![has(BASE, &[model("a:cloud", None, None)])],
            None,
            "hosted service",
        ),
        (vec![locked.clone()], Some("a-cloud"), "hosted service"),
        // A name that one server does not know is not blamed on the other.
        (
            vec![has(BASE, &[model("a", None, None)]), locked],
            Some("b"),
            "could not find b on any server",
        ),
    ] {
        let error = refused(&found, wanted);
        assert!(error.contains(part), "{part}: {error}");
    }
}

#[test]
fn a_server_that_wants_a_key_takes_a_model_the_person_names() {
    let found = [("http://127.0.0.1:8888/v1".to_string(), Said::WantsKey)];
    let [own] = choices(&found, Some("a")).unwrap().try_into().unwrap();
    assert!(own.key);
    let profile: ProfileV2Name = "my-own".parse().unwrap();
    assert_eq!(variable(&profile, &own.base), config::STUDIO_TOKEN);
    assert_eq!(variable(&profile, BASE), "SKEL_MY_OWN_KEY");
}

#[test]
fn several_models_are_listed_with_the_options_that_pick_each() {
    let other = "http://127.0.0.1:1234/v1";
    let found = [
        has(BASE, &[model("a", None, None)]),
        has(other, &[model("b c", None, None)]),
    ];
    let text = several(&choices(&found, None).unwrap());
    assert!(
        text.contains(&format!("--url {BASE} --model a\n")),
        "{text}"
    );
    assert!(
        text.ends_with(&format!("--url {other} --model 'b c'")),
        "{text}"
    );
}

#[test]
fn a_number_picks_a_model_and_nothing_else_does() {
    let choices = || vec![choice("a", Some(4096)), choice("b", None)];
    let mut screen = vec![];
    let own = pick(choices(), &mut "\n3\nb\n2\n".as_bytes(), &mut screen).unwrap();
    assert_eq!(own.model.id, "b");
    let screen = String::from_utf8(screen).unwrap();
    assert!(screen.contains("1. a at http://127.0.0.1:8080/v1, 4096 tokens"));
    assert_eq!(screen.matches("from 1 to 2").count(), 3, "{screen}");
    assert!(pick(choices(), &mut "".as_bytes(), &mut vec![]).is_err());
}

#[tokio::test]
async fn an_address_that_is_not_the_persons_own_is_refused_before_any_request() {
    let client = servers::client().unwrap();
    for url in [
        "https://api.fixture.invalid/v1",
        "http://fixture.invalid:8080/v1",
        "http://8.8.8.8:8080/v1",
        "http://127.0.0.1/v1",
        "http://127.0.0.1:80/v1",
        "http://me:secret@127.0.0.1:8080/v1",
        "http://127.0.0.1:8080/v1/responses",
        "http://127.0.0.1:8080/v1?a=b",
        "127.0.0.1:8080",
    ] {
        let error = named(&client, url).await.unwrap_err().to_string();
        assert!(error.starts_with("--url takes"), "{url}: {error}");
        assert!(!error.contains("secret"), "{error}");
    }
}

#[tokio::test]
async fn an_address_without_a_path_is_tried_with_v1() {
    use wiremock::matchers::path;
    let server = wiremock::MockServer::start().await;
    let list = serde_json::json!({"data": [{"id": "a"}]});
    wiremock::Mock::given(path("/v1/models"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(list))
        .mount(&server)
        .await;
    let client = servers::client().unwrap();
    let (base, _) = named(&client, &server.uri()).await.unwrap();
    assert_eq!(base, format!("{}/v1", server.uri()));
}

#[tokio::test]
async fn a_written_profile_is_one_that_skel_loads() {
    // A name that would end the string or the line, if it were not written as TOML.
    let id = "odd \"name\"\n# '''";
    for (wire, api) in [
        (Wire::Responses, "responses"),
        (Wire::Unknown, "responses"),
        (Wire::Chat, "chat"),
    ] {
        for (context, key) in [(Some(4096), None), (None, Some("SKEL_LOCAL_KEY"))] {
            let home = home();
            let text = profile_text(&choice(id, context), wire, key);
            assert_eq!(home.write(&text).await.unwrap(), None);
            let own = config::check(&home.at, &"local".parse().unwrap()).await;
            let own = own.unwrap().settings;
            assert_eq!(own.model.as_deref(), Some(id));
            assert_eq!(own.model_context_window, context);
            let provider = &own.model_providers["local"];
            assert_eq!(provider.base_url.as_deref(), Some(BASE));
            assert_eq!(provider.wire_api.to_string(), api);
            assert_eq!(provider.env_key.as_deref(), key);
            #[cfg(unix)]
            assert_eq!(
                hygiene::mode(&home.at.join("local.config.toml")),
                Some(0o600)
            );
        }
    }
}

#[tokio::test]
async fn a_profile_that_skel_refuses_is_not_left_there() {
    let home = home();
    let error = home.write("model = 'a'\n").await.unwrap_err().to_string();
    assert!(error.contains("nothing was written"), "{error}");
    assert_eq!(home.read("local.config.toml"), None);

    // One that was there comes back.
    std::fs::write(home.at.join("local.config.toml"), "mine").unwrap();
    assert!(home.write("model = 'a'\n").await.is_err());
    assert_eq!(home.read("local.config.toml").as_deref(), Some("mine"));
    assert_eq!(home.read("local.config.toml.old"), None);
}

#[tokio::test]
async fn a_replaced_profile_is_kept_beside_the_new_one() {
    let home = home();
    std::fs::write(home.at.join("local.config.toml"), "mine").unwrap();
    let text = profile_text(&choice("a", None), Wire::Responses, None);
    let old = home.write(&text).await.unwrap();
    assert_eq!(
        old,
        Some(home.at.join("local.config.toml.old").to_path_buf())
    );
    assert_eq!(home.read("local.config.toml.old").as_deref(), Some("mine"));
    assert_eq!(home.read("local.config.toml").as_ref(), Some(&text));

    // Another run keeps what it replaces too, and leaves the person's own alone.
    let next = profile_text(&choice("b", None), Wire::Responses, None);
    let old = home.write(&next).await.unwrap();
    assert_eq!(
        old,
        Some(home.at.join("local.config.toml.old2").to_path_buf())
    );
    // So does one that fails, which puts back what was there.
    assert!(home.write("model = 'a'\n").await.is_err());
    assert_eq!(home.read("local.config.toml.old").as_deref(), Some("mine"));
    assert_eq!(home.read("local.config.toml.old2"), Some(text));
    assert_eq!(home.read("local.config.toml.old3"), None);
    assert_eq!(home.read("local.config.toml"), Some(next));
}

#[tokio::test]
async fn a_profile_that_is_there_stops_init_without_force() {
    let home = home();
    std::fs::write(home.at.join("local.config.toml"), "mine").unwrap();
    let wanted = Wanted {
        profile: None,
        url: None,
        model: None,
        force: false,
    };
    let error = run(&home.at, wanted).await.unwrap_err().to_string();
    assert!(error.contains("--force"), "{error}");
    assert_eq!(home.read("local.config.toml").as_deref(), Some("mine"));
}

#[test]
fn a_server_with_chat_alone_is_not_passed_off_as_the_usual_kind() {
    let notes = |wire| notes(&choice("a", Some(1)), wire, None, None).join(" ");
    assert!(notes(Wire::Chat).contains("experimental"));
    assert!(notes(Wire::Unknown).contains("does not say"));
    assert!(!notes(Wire::Responses).contains("Chat"));
}

#[test]
fn the_window_is_offered_what_runs_here() {
    let some = [
        model("a", Some(false), None),
        model("b", Some(true), Some(4096)),
    ];
    let studio = "http://127.0.0.1:8888/v1";
    let offered = offers(vec![
        has(BASE, &some),
        has("http://127.0.0.1:11434/v1", &[model("c:cloud", None, None)]),
        (
            "http://127.0.0.1:1234/v1".into(),
            Said::Silent("refused".into()),
        ),
        (
            "http://127.0.0.1:8000/v1".into(),
            Said::Strange("HTTP 500".into()),
        ),
        (studio.into(), Said::WantsKey),
    ]);
    let names: Vec<_> = offered.iter().map(|own| own.name.as_str()).collect();
    assert_eq!(names, ["llama.cpp", "Ollama", "Unsloth Studio"]);
    let b = Offer {
        id: "b".into(),
        loaded: Some(true),
        context: Some(4096),
    };
    assert_eq!(offered[0].models, [b]);
    // A model that runs elsewhere is no model of this device.
    assert_eq!(offered[1].models, []);
    assert!(offered[2].wants_key && offered[2].base == studio);
}

#[tokio::test]
async fn a_profile_from_the_window_takes_no_other_ones_place() {
    let home = home();
    for name in ["deepseek", "deepseek-2"] {
        let added = add(&home.at, &Add::Service(NewProfile::of(Service::Deepseek))).await;
        let notes = vec![];
        let name = name.to_owned();
        assert_eq!(added, Added::Profile { name, notes });
    }
    let first = home.read("deepseek.config.toml").unwrap();
    assert_eq!(home.read("deepseek-2.config.toml"), Some(first));
}

#[tokio::test]
async fn the_window_adds_no_server_that_is_elsewhere_or_gone() {
    let home = home();
    for base in ["https://example.com/v1", "http://127.0.0.1:1/v1"] {
        let wanted = Add::Local {
            base: base.into(),
            model: "a".into(),
        };
        let added = add(&home.at, &wanted).await;
        assert!(matches!(added, Added::Refused { .. }), "{added:?}");
    }
    assert_eq!(home.read("local.config.toml"), None);
}
