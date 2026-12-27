//! Whether a key lies in the open in the home: written into a settings file, or in a file that
//! others on this machine can read. `skel init` and `skel doctor` both say so. A key itself is never
//! said, only its last characters, and [`Secrets`] keeps it out of what else those two print.

use std::path::Path;

use codex_config::TomlValue;

/// Settings that hold a key and not the name of one, with `-` written as `_`.
const NAMES: [&str; 8] = [
    "api_key",
    "apikey",
    "authorization",
    "password",
    "proxy_authorization",
    "secret",
    "secret_key",
    "token",
];
/// The same, for a setting that says more before it, such as `experimental_bearer_token`.
const ENDINGS: [&str; 6] = [
    "_access_key",
    "_api_key",
    "_password",
    "_secret",
    "_secret_key",
    "_token",
];
/// A table whose values are names of variables, whatever a value is called.
const VARIABLES: &str = "env_http_headers";
/// How the keys of the usual services begin.
const STARTS: [&str; 14] = [
    "sk-",
    "sk_",
    "ghp_",
    "gho_",
    "github_pat_",
    "glpat-",
    "gsk_",
    "hf_",
    "nvapi-",
    "xai-",
    "xoxb-",
    "xoxp-",
    "AIza",
    "AKIA",
];

/// A key in a settings file, and which setting holds it.
struct Key {
    setting: String,
    value: String,
}

/// The keys that the settings files of a home hold, to keep them out of messages.
pub struct Secrets(Vec<String>);

impl Secrets {
    pub fn of(home: &Path) -> Self {
        let keys = settings_files(home)
            .into_iter()
            .flat_map(|file| keys_in(&home.join(file)));
        // The longest first, since one can be part of another. A very short one would be found in
        // the middle of ordinary words.
        let values = keys.map(|key| key.value);
        let mut values: Vec<String> = values.filter(|value| value.len() >= 6).collect();
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Self(values)
    }

    /// `text` without these keys and without any word that looks like one. A parser quotes the
    /// value it stumbled over.
    pub fn hide(&self, text: &str) -> String {
        let mut hidden = text.to_string();
        for value in &self.0 {
            hidden = hidden.replace(value, &masked(value));
        }
        let looks: Vec<String> = words(&hidden).map(str::to_string).collect();
        for word in looks {
            hidden = hidden.replace(&word, &masked(&word));
        }
        hidden
    }
}

/// What is wrong with how `home` keeps its keys, and what to do about each.
pub fn warnings(home: &Path) -> Vec<String> {
    let mut found = vec![];
    for file in settings_files(home) {
        let path = home.join(&file);
        for key in keys_in(&path) {
            found.push(in_the_clear(&path, &key));
        }
    }
    // These are where keys and logins belong, so only who else can read them matters.
    let others = std::fs::read_dir(home).into_iter().flatten().flatten();
    let mut others: Vec<String> = others
        .filter_map(|file| file.file_name().into_string().ok())
        .filter(|name| {
            name.starts_with(".env")
                || ["auth.json", ".credentials.json", "chatgpt-auth"].contains(&name.as_str())
        })
        .collect();
    others.sort();
    for name in others {
        let path = home.join(&name);
        let Some(mode) = mode(&path).filter(|mode| mode & 0o077 != 0) else {
            continue;
        };
        let wanted = if path.is_dir() { "700" } else { "600" };
        found.push(format!(
            "{name} is for keys or a login, and its mode {mode:o} opens it to others on this \
             machine. Run: chmod {wanted} {}",
            quoted(&path)
        ));
    }
    found
}

/// What to say of `key` in the file at `path`.
fn in_the_clear(path: &Path, key: &Key) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let end = match end(&key.value) {
        Some(end) => format!(" (it ends in {end})"),
        None => String::new(),
    };
    let away =
        "move the key into an environment variable, which a provider names as env_key".to_string();
    let (readable, first) = match mode(path) {
        Some(mode) if mode & 0o044 != 0 => (
            format!(", and its mode {mode:o} lets others on this machine read it"),
            format!("Run: chmod 600 {}. Better, {away}", quoted(path)),
        ),
        Some(_) => (
            ", which only you can read".to_string(),
            format!("Better, {away}"),
        ),
        None => (String::new(), format!("Better, {away}")),
    };
    format!(
        "{name} holds a key in the clear in {}{end}{readable}. {first}",
        key.setting
    )
}

/// The names of the `*.toml` files in `home`.
pub fn settings_files(home: &Path) -> Vec<String> {
    let files = std::fs::read_dir(home).into_iter().flatten().flatten();
    let mut names: Vec<String> = files
        .filter(|file| !file.path().is_dir())
        .filter_map(|file| file.file_name().into_string().ok())
        .filter(|name| name.ends_with(".toml"))
        .collect();
    names.sort();
    names
}

/// The keys in the settings file at `path`. One that is not TOML can hold a key all the same.
fn keys_in(path: &Path) -> Vec<Key> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    let mut found = vec![];
    match text.parse() {
        Ok(settings) => walk("", &TomlValue::Table(settings), &mut found),
        Err(_) => {
            for (nth, line) in text.lines().enumerate() {
                let (name, value) = line.split_once('=').unwrap_or(("", line));
                let name = name.trim().trim_matches(['"', '\'']);
                let value = value.trim();
                let bare = value.trim_matches(['"', '\'']);
                let said = match holds_key(name) && !bare.is_empty() {
                    true => Some(bare),
                    false => key_of(value),
                };
                found.extend(said.map(|value| Key {
                    setting: format!("line {}", nth + 1),
                    value: value.to_string(),
                }));
            }
        }
    }
    found
}

/// Adds the keys under `value`, which is the setting `at`.
fn walk(at: &str, value: &TomlValue, found: &mut Vec<Key>) {
    let mut one = |setting: String, name: &str, value: &TomlValue| {
        let Some(text) = value.as_str() else {
            return walk(&setting, value, found);
        };
        let name = if at.ends_with(VARIABLES) { "" } else { name };
        let key = match holds_key(name) && !text.trim().is_empty() {
            true => Some(text.trim()),
            false => key_of(text),
        };
        found.extend(key.map(|key| Key {
            setting,
            value: key.to_string(),
        }));
    };
    match value {
        TomlValue::Table(table) => {
            for (name, value) in table {
                let setting = match at {
                    "" => name.clone(),
                    at => format!("{at}.{name}"),
                };
                one(setting, name, value);
            }
        }
        TomlValue::Array(values) => {
            for value in values {
                one(at.to_string(), "", value);
            }
        }
        _ => {}
    }
}

/// Whether the value of a setting called `name` is a key.
fn holds_key(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    NAMES.contains(&name.as_str()) || ENDINGS.iter().any(|ending| name.ends_with(ending))
}

/// The key in `text`, by its looks: a word that begins as one, or the password of an address.
fn key_of(text: &str) -> Option<&str> {
    if let Some(word) = words(text).next() {
        return Some(word);
    }
    let (_, rest) = text.split_once("://")?;
    let (user, _) = rest.split(['/', '?', '#']).next()?.rsplit_once('@')?;
    let (_, password) = user.split_once(':')?;
    (!password.is_empty()).then_some(password)
}

/// The words of `text` that look like a key.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .filter(|word| word.len() >= 20 && STARTS.iter().any(|start| word.starts_with(start)))
}

/// The last characters of a key that is long enough to keep the rest to itself.
fn end(value: &str) -> Option<String> {
    let count = value.chars().count();
    (count >= 16).then(|| value.chars().skip(count - 4).collect())
}

fn masked(value: &str) -> String {
    format!("[key …{}]", end(value).unwrap_or_default())
}

fn quoted(path: &Path) -> String {
    skel_tui::quoted(&path.display().to_string())
}

/// The permission bits of the file at `path`, where there are any.
#[cfg(unix)]
pub fn mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    let own = std::fs::metadata(path).ok()?;
    Some(own.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
pub fn mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(test)]
#[path = "hygiene_tests.rs"]
mod tests;
