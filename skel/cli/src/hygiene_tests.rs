//! Unit tests for detecting stored API keys in config files and overly permissive file modes (`hygiene.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use super::*;

/// Not a key of anyone's.
const FAKE: &str = "sk-not-a-real-key-0000-wxyz";

fn home(files: &[(&str, &str)]) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    for (name, text) in files {
        std::fs::write(home.path().join(name), text).unwrap();
    }
    home
}

/// The settings that hold a key in a file with this `text`.
fn found(text: &str) -> Vec<String> {
    let home = home(&[("a.config.toml", text)]);
    let keys = keys_in(&home.path().join("a.config.toml"));
    keys.into_iter().map(|key| key.setting).collect()
}

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn a_key_is_found_by_the_name_of_its_setting_or_by_its_looks() {
    let text = format!(
        "notify = ['send', '--key={FAKE}']\n\
         [model_providers.a]\nexperimental_bearer_token = 'short'\n\
         http_headers = {{ Authorization = 'Basic abc', X-Api-Key = 'abc', Accept = 'json' }}\n\
         [model_providers.b]\nenv_key = '{FAKE}'\nbase_url = 'http://me:pass@127.0.0.1:1/v1'\n\
         [mcp_servers.c]\nenv = {{ GITHUB_TOKEN = 'abc' }}\n"
    );
    let mut found = found(&text);
    found.sort();
    let wanted = [
        "mcp_servers.c.env.GITHUB_TOKEN",
        "model_providers.a.experimental_bearer_token",
        "model_providers.a.http_headers.Authorization",
        "model_providers.a.http_headers.X-Api-Key",
        "model_providers.b.base_url",
        "model_providers.b.env_key",
        "notify",
    ];
    assert_eq!(found, wanted);
}

#[test]
fn a_setting_that_only_names_a_variable_or_a_size_is_no_key() {
    let text = "model = 'sk-model'\nmodel_auto_compact_token_limit = 5\n\
                cli_auth_credentials_store = 'keyring'\n\
                [model_providers.a]\nenv_key = 'DEEPSEEK_API_KEY'\nexperimental_bearer_token = ''\n\
                base_url = 'https://api.deepseek.com/v1'\n\
                env_http_headers = { Authorization = 'MY_VARIABLE' }\n\
                [mcp_servers.b]\nbearer_token_env_var = 'OTHER'\nenv_vars = ['GITHUB_TOKEN']\n";
    assert_eq!(found(text), Vec::<String>::new());
}

#[test]
fn a_file_that_is_not_toml_is_looked_through_all_the_same() {
    let text = format!("model = \napi_key = 'abc'\nother = \"{FAKE}\n# nothing here\n");
    assert_eq!(found(&text), ["line 2", "line 3"]);
}

#[cfg(unix)]
#[test]
fn a_warning_says_the_file_the_setting_and_who_can_read_it_but_not_the_key() {
    let home = home(&[("a.config.toml", &format!("api_key = '{FAKE}'\n"))]);
    let path = home.path().join("a.config.toml");
    chmod(&path, 0o644);
    let [open] = warnings(home.path()).try_into().unwrap();
    assert!(!open.contains(FAKE), "{open}");
    for part in [
        "a.config.toml has a key written into api_key (it ends in wxyz)",
        "permissions (644) let other users read it",
        &format!("chmod 600 {}", path.display()),
        "env_key",
    ] {
        assert!(open.contains(part), "{part}: {open}");
    }
    chmod(&path, 0o600);
    let [closed] = warnings(home.path()).try_into().unwrap();
    assert!(closed.contains("only you can read the file"), "{closed}");
    assert!(!closed.contains("chmod"), "{closed}");
}

#[test]
fn a_short_key_is_not_said_in_any_part() {
    let home = home(&[("a.config.toml", "password = 'hunter2'\n")]);
    let [warning] = warnings(home.path()).try_into().unwrap();
    assert!(!warning.contains("ter2"), "{warning}");
}

#[cfg(unix)]
#[test]
fn a_login_or_a_key_file_that_others_can_read_is_reported() {
    let home = home(&[
        (".env", "A=b"),
        ("auth.json", "{}"),
        ("open.config.toml", ""),
    ]);
    let logins = home.path().join("chatgpt-auth");
    std::fs::create_dir(&logins).unwrap();
    let paths = [".env", "auth.json", "chatgpt-auth"].map(|name| home.path().join(name));
    for path in &paths {
        chmod(path, 0o755);
    }
    let said = warnings(home.path());
    assert_eq!(said.len(), 3, "{said:?}");
    for (path, said) in paths.iter().zip(&said) {
        let mode = if path.is_dir() { "700" } else { "600" };
        let wanted = format!("chmod {mode} {}", path.display());
        assert!(said.contains(&wanted), "{said}");
    }
    for path in &paths {
        chmod(path, 0o700);
    }
    assert_eq!(warnings(home.path()), Vec::<String>::new());
}

#[test]
fn a_message_that_quotes_a_key_is_shown_without_it() {
    let home = home(&[("a.config.toml", "api_key = 'my own long secret'\n")]);
    let secrets = Secrets::of(home.path());
    let hidden = secrets.hide(&format!(
        "unknown variant `my own long secret`, or {FAKE}, in model"
    ));
    assert_eq!(
        hidden,
        "unknown variant `[key …cret]`, or [key …wxyz], in model"
    );
}
