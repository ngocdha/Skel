//! Unit tests for `skel doctor` profile, server, context-window, and key-hygiene checks (`doctor.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;
use serde_json::json;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::method;
use wiremock::matchers::path;

struct Home {
    _root: tempfile::TempDir,
    at: AbsolutePathBuf,
}

fn home(files: &[(&str, &str)]) -> Home {
    let root = tempfile::tempdir().unwrap();
    let at = root.path().canonicalize().unwrap();
    for (name, text) in files {
        std::fs::write(at.join(name), text).unwrap();
    }
    let at = AbsolutePathBuf::from_absolute_path(at).unwrap();
    Home { _root: root, at }
}

fn profile(base: &str, more: &str) -> String {
    format!(
        "model = 'fixture'\nmodel_provider = 'own'\nmodel_context_window = 16384\n\
         [model_providers.own]\nname = 'Own'\nbase_url = '{base}'\nwire_api = 'responses'\n{more}"
    )
}

/// What the checks of the settings say, and of the servers of the profiles that pass.
async fn checked(home: &Home) -> Vec<Line> {
    let (mut lines, profiles) = settings(&home.at).await;
    let client = servers::client().unwrap();
    for (name, own) in profiles {
        lines.extend(server(&client, &name, &own).await);
    }
    lines
}

/// The one line about `name`'s server, after the one about its file.
async fn about_server(base: &str, more: &str) -> Line {
    let home = home(&[("a.config.toml", &profile(base, more))]);
    let [file, server] = checked(&home).await.try_into().unwrap();
    assert_eq!(file, ok("a.config.toml"));
    server
}

async fn serving(status: u16, body: serde_json::Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn a_profile_that_fits_its_server_passes() {
    let has = json!({"data": [{"id": "fixture", "meta": {"n_ctx": 16384}}]});
    let server = serving(200, has).await;
    let base = format!("{}/v1", server.uri());
    let Line(mark, text) = about_server(&base, "").await;
    assert_eq!(mark, Mark::Ok, "{text}");
    assert!(text.contains("context window of 16384 tokens"), "{text}");
}

#[tokio::test]
async fn a_server_that_differs_from_the_profile_is_a_warning() {
    for (has, wanted) in [
        (
            json!([{"id": "fixture", "meta": {"n_ctx": 8192}}]),
            "model_context_window = 8192",
        ),
        (json!([{"id": "other"}]), "does not list fixture"),
        (json!([]), "has no model"),
    ] {
        let server = serving(200, json!({ "data": has })).await;
        let base = format!("{}/v1", server.uri());
        let Line(mark, text) = about_server(&base, "").await;
        assert_eq!(mark, Mark::Warning, "{text}");
        assert!(text.contains(wanted), "{text}");
    }
}

#[tokio::test]
async fn a_server_that_wants_a_key_answers_and_is_not_sent_one() {
    let server = serving(401, json!({})).await;
    let base = format!("{}/v1", server.uri());
    // PATH stands for a variable that is set.
    let Line(mark, text) = about_server(&base, "env_key = 'PATH'\n").await;
    assert_eq!(mark, Mark::Ok, "{text}");
    let Line(mark, text) = about_server(&base, "").await;
    assert_eq!(mark, Mark::Warning, "{text}");
    for asked in server.received_requests().await.unwrap() {
        assert!(!asked.headers.contains_key("authorization"));
    }
}

#[tokio::test]
async fn a_server_that_does_not_answer_fails() {
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1", gone.local_addr().unwrap());
    drop(gone);
    let Line(mark, text) = about_server(&base, "").await;
    assert_eq!(mark, Mark::Failed, "{text}");
    assert!(text.contains("Start the server"), "{text}");
}

#[tokio::test]
async fn a_hosted_service_is_judged_by_its_key_alone() {
    // The name cannot resolve, so a request would make this fail another way.
    let base = "https://api.fixture.invalid/v1";
    let Line(mark, text) = about_server(base, "env_key = 'PATH'\n").await;
    assert_eq!(mark, Mark::Ok, "{text}");
    assert!(text.contains("doctor does not contact"), "{text}");
    let unset = "env_key = 'SKEL_DOCTOR_TEST_UNSET'\n";
    let Line(mark, text) = about_server(base, unset).await;
    assert_eq!(mark, Mark::Failed, "{text}");
    assert!(text.contains("SKEL_DOCTOR_TEST_UNSET is not set"), "{text}");
}

#[tokio::test]
async fn a_file_that_is_not_toml_is_named_with_the_line() {
    let key = "sk-not-a-real-key-0000-wxyz";
    let broken = format!("model = 'a'\napi_key = '{key}\n");
    let home = home(&[
        ("other.toml", "a = 1\n"),
        ("broken.config.toml", &broken),
        ("good.config.toml", &profile("http://127.0.0.1:9/v1", "")),
    ]);
    let (lines, profiles) = settings(&home.at).await;
    let [Line(mark, text), good] = lines.try_into().unwrap();
    assert_eq!(mark, Mark::Failed);
    assert!(text.starts_with("broken.config.toml: line 2: "), "{text}");
    assert!(!text.contains(key), "{text}");
    assert_eq!(good, ok("good.config.toml"));
    assert_eq!(profiles.len(), 1);
}

#[tokio::test]
async fn a_setting_that_skel_does_not_have_fails() {
    let text = format!("modle = 'b'\n{}", profile("http://127.0.0.1:9/v1", ""));
    let home = home(&[("a.config.toml", &text)]);
    let [Line(mark, text)] = settings(&home.at).await.0.try_into().unwrap();
    assert_eq!(mark, Mark::Failed);
    assert!(text.starts_with("a.config.toml:1:1: "), "{text}");
    assert!(text.contains("modle"), "{text}");
}

/// What a session refuses under `[skel]` and `[responses]`, as far as the files alone tell.
#[tokio::test]
async fn a_value_that_a_session_refuses_fails() {
    for (more, why) in [
        (
            "[skel.sampling]\ntemperature = 3.0",
            "skel.sampling.temperature takes a number from 0 to 2",
        ),
        ("[responses]\ntemperature = 3.0", "responses.temperature"),
        (
            "[responses]\ntemperature = 0.5\n[skel.sampling]\ntemperature = 0.5",
            "in both [skel.sampling] and [responses]",
        ),
        (
            "[skel.openrouter]\nonly = ['modal']",
            "works only with a base_url at openrouter.ai",
        ),
        ("[skel]\nmax_spend = 2.0", "needs the model's price"),
        ("[skel]\nmax_requests = 0", "a limit of 0"),
        ("[skel]\nsites = ['*']", "would allow every site"),
        (
            "[skel]\nsites = ['https://example.com']",
            "is not a host name",
        ),
        ("[skel]\ncommands_may_see = ['~/.aws/config']", "in ~/.aws"),
        (
            "[skel]\ncommands_may_see = ['OPENAI_API_KEY']",
            "holds a provider's API key",
        ),
    ] {
        let home = home(&[("a.config.toml", &profile("http://127.0.0.1:9/v1", more))]);
        let [Line(mark, text)] = settings(&home.at).await.0.try_into().unwrap();
        assert_eq!(mark, Mark::Failed, "{more}: {text}");
        assert!(
            text.starts_with("a.config.toml: ") && text.contains(why),
            "{more}: {text}"
        );
    }
    let good = "[skel]\nmax_spend = 2.0\nsites = ['*.example.com']\n\
                commands_may_see = ['GH_TOKEN', '~/.aws']\n\
                [skel.price]\ninput = 1.0\noutput = 2.0\n[skel.sampling]\ntemperature = 0.5";
    let home = home(&[("a.config.toml", &profile("http://127.0.0.1:9/v1", good))]);
    assert_eq!(settings(&home.at).await.0, [ok("a.config.toml")]);
}

#[tokio::test]
async fn a_key_that_another_profile_sends_elsewhere_fails() {
    let own = profile("http://127.0.0.1:9/v1", "env_key = 'SHARED_KEY'\n");
    let other = profile("https://api.fixture.invalid/v1", "env_key = 'SHARED_KEY'\n");
    let home = home(&[("a.config.toml", &own), ("b.config.toml", &other)]);
    let (lines, profiles) = settings(&home.at).await;
    let Line(mark, text) = &lines[0];
    assert_eq!(*mark, Mark::Failed);
    assert!(text.contains("SHARED_KEY, which b.config.toml"), "{text}");
    // The hosted one can start, and is told.
    assert_eq!(lines[1].0, Mark::Warning);
    assert_eq!(profiles.len(), 1);
}

#[tokio::test]
async fn the_shared_file_is_checked_for_every_profile() {
    let good = profile("http://127.0.0.1:9/v1", "");
    let broken = home(&[("a.config.toml", &good), ("config.toml", "[skel\n")]);
    let (lines, profiles) = settings(&broken.at).await;
    let marks: Vec<Mark> = lines.iter().map(|Line(mark, _)| *mark).collect();
    assert_eq!(marks, [Mark::Failed, Mark::Warning], "{lines:?}");
    assert!(profiles.is_empty());

    let shared = "[skel]\ndefault_profile = 'gone'\n";
    let gone = home(&[("a.config.toml", &good), ("config.toml", shared)]);
    let (lines, _) = settings(&gone.at).await;
    assert_eq!(lines[0].0, Mark::Failed);
    assert!(lines[0].1.contains("names gone"), "{lines:?}");
}

#[tokio::test]
async fn a_home_without_a_profile_is_told_of_init() {
    let (lines, _) = settings(&home(&[]).at).await;
    let [Line(mark, text)] = lines.try_into().unwrap();
    assert_eq!(mark, Mark::Failed);
    assert!(text.contains("skel init"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_home_that_others_can_write_to_fails() {
    use std::os::unix::fs::PermissionsExt;
    let home = home(&[]);
    let chmod = |mode| {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&home.at, mode).unwrap();
    };
    chmod(0o755);
    assert_eq!(at_home(&home.at).0, Mark::Ok);
    for mode in [0o775, 0o757] {
        chmod(mode);
        let Line(mark, text) = at_home(&home.at);
        assert_eq!(mark, Mark::Failed);
        assert!(text.contains("chmod go-w"), "{text}");
    }
    chmod(0o700);
    assert_eq!(at_home(&home.at.join("gone")).0, Mark::Failed);
}

#[test]
fn a_check_is_one_line_and_the_last_one_counts_them() {
    let secrets = Secrets::of(Path::new("/nowhere"));
    let lines = [ok("a"), warning("b\nc \u{1b}[2J"), failed("d")];
    let text = shown(&lines, &secrets);
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(rows.len(), 5, "{text}");
    assert_eq!(rows[0], "ok       a");
    assert!(rows[1].starts_with("warning  b c "), "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");
    assert_eq!(rows[4], "Failed: 1. Warnings: 1.");
}

#[test]
fn it_names_the_variables_that_commands_do_not_get_and_no_value() {
    let of = |names: &[&str]| {
        let there = names.iter().map(|name| (name.into(), "planted".into()));
        let own = |name: &str| [name.to_string()].into();
        variables(there, &own("MY_API_KEY"), &own("DOCS_KEY"))
    };
    assert_eq!(of(&["PATH", "HOME", "MY_API_KEY", "OPENAI_API_KEY"]), None);
    let Some(Line(Mark::Ok, text)) = of(&["PATH", "NPM_TOKEN", "GH_TOKEN", "DOCS_KEY"]) else {
        panic!("a line");
    };
    assert!(
        text.contains("hides DOCS_KEY, GH_TOKEN, NPM_TOKEN from commands"),
        "{text}"
    );
    assert!(
        !text.contains("planted") && !text.contains("PATH"),
        "{text}"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_broken_sandbox_is_repaired_by_a_command_for_this_very_system() {
    let on = |about: &str| System {
        about: about.into(),
        has_bwrap: true,
        ..System::default()
    };
    let without = |about: &str| System {
        has_bwrap: false,
        ..on(about)
    };
    let mint = "NAME=x\nID=linuxmint\nID_LIKE=\"ubuntu debian\"\n";
    assert_eq!(without(mint).repair(), Some("sudo apt install bubblewrap"));
    assert_eq!(
        without("ID=cachyos\nID_LIKE=arch\n").repair(),
        Some("sudo pacman -S bubblewrap")
    );
    // Nothing is guessed at.
    assert_eq!(without("ID=nixos\n").repair(), None);
    assert_eq!(on("ID=arch\n").repair(), None);
    let held = System {
        apparmor: true,
        ..on(mint)
    };
    assert!(held.repair().unwrap().contains("bwrap-userns-restrict"));
    let held = System {
        switched_off: true,
        ..on("ID=debian\n")
    };
    assert!(
        held.repair()
            .unwrap()
            .contains("unprivileged_userns_clone=1")
    );
}
