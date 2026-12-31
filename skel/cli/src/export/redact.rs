//! Takes keys and the names of places and people out of a session's record.
//!
//! What a key looks like is a guess, so what remains is for the person to read. The record is
//! rewritten value by value and never as text, so each line stays JSON.

use std::path::Path;
use std::sync::LazyLock;

use codex_secrets::redact_secrets;
use regex::Regex;
use serde_json::Value;

use crate::config;

const SECRET: &str = "[REDACTED_SECRET]";
/// A shorter value of a variable, such as the `none` that some local servers take for a key, is
/// left: it would be taken out of ordinary words too.
const LEAST: usize = 6;

/// What `redact_secrets` does not know: each pattern, with what takes its place.
static KEYS: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    let known = [
        (
            r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
            SECRET,
        ),
        // The keys and tokens that say what they are, and JSON web tokens.
        (
            r"\b(?:sk-|[sr]k_(?:live|test)_|github_pat_|gh[pousr]_|glpat-|xox[abeoprs]-|hf_|gsk_|npm_|xai-|pypi-|AIza|ya29\.)[A-Za-z0-9_.-]{16,}",
            SECRET,
        ),
        (
            r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]*)*",
            SECRET,
        ),
        // A password in an address.
        (r"(://[^\s/?#@:]*:)[^\s/?#@]+@", "${1}[REDACTED_SECRET]@"),
        (
            r#"(?i)(\b(?:proxy-)?authorization\\*["']?\s*[:=]\s*\\*["']?(?:basic|bearer|token)?\s*)[^\s"'\\]{8,}"#,
            "${1}[REDACTED_SECRET]",
        ),
        (
            r#"(?i)(\b(?:set-)?cookie\\*["']?\s*:\s*\\*["']?)[^\r\n"'\\]{8,}"#,
            "${1}[REDACTED_SECRET]",
        ),
        // `DEEPSEEK_API_KEY=…` and `"api_key": "…"`.
        (
            r#"(?i)([a-z0-9_-]*(?:api[_-]?key|access[_-]?key|secret[_-]?key|token|secret|password|passwd)\\*["']?\s*[:=]\s*\\*["']?)[^\s"',;}\\]{8,}"#,
            "${1}[REDACTED_SECRET]",
        ),
        // However short: `PASSWORD=x`, `"password": "x"`, `--db-password x` and `--token=x`.
        (
            r#"(?i)([a-z0-9_-]*(?:password|passwd|passphrase|mysql_pwd|secret|token)=["']?)[^\s"'&;,\\]+"#,
            "${1}[REDACTED_SECRET]",
        ),
        (
            r#"(?i)((?:password|passwd|passphrase)\\*["']?\s*[:=]\s*\\*["'])[^"'\\\r\n]+"#,
            "${1}[REDACTED_SECRET]",
        ),
        (
            r#"(?i)(\s--?[a-z0-9-]*(?:password|passwd|passphrase|token|secret|api-?key|access-key|secret-key)(?:=|\s+)["']?)[^\s"'\\-][^\s"'\\]*"#,
            "${1}[REDACTED_SECRET]",
        ),
        // What only the program says is a password: `curl -u me:x`, `mysql -px`, `sshpass -p x`.
        (
            r#"(?i)(\bcurl\b(?:"[^"]*"|'[^']*'|\\\n|[^\n|;"'])*?\s(?:-u|--user|-U|--proxy-user)[=\s]*["']?[^\s:/"']*:)[^\s/"'\\][^\s"'\\]*"#,
            "${1}[REDACTED_SECRET]",
        ),
        (
            r#"(\b(?:mysql|mysqldump|mysqladmin|mariadb|mariadb-dump)\b(?:"[^"]*"|'[^']*'|\\\n|[^\n|;"'])*?\s-p["']?)[^\s"'\\]+"#,
            "${1}[REDACTED_SECRET]",
        ),
        (
            r#"(\bsshpass\s+-p\s*["']?)[^\s"'\\]+"#,
            "${1}[REDACTED_SECRET]",
        ),
        // An address that is signed lets whoever has it in.
        (
            r#"(?i)([?&;](?:x-(?:amz|goog)-(?:signature|credential|security-token)|sig|signature|[a-z_-]*token|client_secret|password)=)[^&;\s"'\\<>)]+"#,
            "${1}[REDACTED_SECRET]",
        ),
        // AWS names the key of a login for a while in this way. The lasting kind is known already.
        (r"\b(?:ASIA|AKIA)[A-Z0-9]{16}\b", SECRET),
    ];
    let known = known.into_iter();
    known
        .filter_map(|(pattern, with)| Some((Regex::new(pattern).ok()?, with)))
        .collect()
});

pub struct Redactor {
    /// The values of variables that hold keys.
    secrets: Vec<String>,
    /// Folders, the longest first, each with what stands for it.
    places: Vec<(String, &'static str)>,
    /// The names of the user and of the machine.
    names: Vec<(String, &'static str)>,
}

impl Redactor {
    /// For a session of `folder`. The keys are those of the profiles in `home`.
    pub fn new(home: &Path, folder: &Path) -> Self {
        let keys = config::named_keys(home);
        let keys = config::CREDENTIALS
            .into_iter()
            .chain(keys.iter().map(String::as_str));
        let mut secrets: Vec<String> = keys.filter_map(|key| std::env::var(key).ok()).collect();
        // What else is kept from commands can still have come up, as in what the person typed.
        let asked = crate::extensions::Extensions::of(home).variables();
        let others = std::env::vars_os().filter_map(|(name, value)| {
            let name = name.to_str()?;
            let own = config::is_secret_name(name) || asked.contains(name);
            own.then(|| value.into_string().ok())?
        });
        secrets.extend(others);
        let person = dirs::home_dir();
        let users = ["USER", "LOGNAME"].map(|name| std::env::var(name).ok());
        let users = users.into_iter().flatten().collect();
        Self::of(secrets, person.as_deref(), folder, users, host())
    }

    fn of(
        mut secrets: Vec<String>,
        person: Option<&Path>,
        folder: &Path,
        mut users: Vec<String>,
        host: Option<String>,
    ) -> Self {
        secrets.retain(|secret| secret.len() >= LEAST);
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));

        let mut places = vec![];
        for (place, with) in [(Some(folder), "<project>"), (person, "~")] {
            let Some(place) = place else { continue };
            for place in [Some(place.to_path_buf()), place.canonicalize().ok()]
                .into_iter()
                .flatten()
            {
                // As it is, and as it is in an address.
                let address = url::Url::from_file_path(&place).ok();
                places.push((place.to_string_lossy().into_owned(), with));
                places.extend(address.map(|address| (address.path().to_string(), with)));
            }
        }
        // The root is in every path and says nothing.
        places.retain(|(place, _)| place.len() > 1);
        places.sort_by_key(|(place, _)| std::cmp::Reverse(place.len()));
        places.dedup();

        users.extend(person.and_then(|home| Some(home.file_name()?.to_str()?.to_string())));
        users.retain(|name| name != "root");
        let machine = host
            .iter()
            .flat_map(|host| [Some(host.as_str()), host.split('.').next()]);
        let machine = machine.flatten().filter(|name| *name != "localhost");
        let mut names: Vec<_> = users.into_iter().map(|name| (name, "<user>")).collect();
        names.extend(machine.map(|name| (name.to_string(), "<host>")));
        names.retain(|(name, _)| name.len() > 1);
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        names.dedup();
        Self {
            secrets,
            places,
            names,
        }
    }

    /// The record as one line of JSON, which says nothing that a terminal would take as an order.
    pub fn line(&self, mut record: Value) -> String {
        self.value(&mut record);
        let line = record.to_string();
        let mut out = String::with_capacity(line.len());
        for c in line.chars() {
            if skel_events::unprintable(c) {
                let mut units = [0; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    fn value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.text(text),
            Value::Array(values) => values.iter_mut().for_each(|value| self.value(value)),
            Value::Object(fields) => {
                for (name, mut value) in std::mem::take(fields) {
                    match (name.as_str(), &mut value) {
                        // They are words of the record's own, which can also be a user's name.
                        ("type" | "role", _) => {}
                        ("creator_user_id" | "creator_account_id", Value::String(id)) => {
                            *id = "<account>".into();
                        }
                        ("repository_url", Value::String(url)) => *url = "<repository>".into(),
                        // What a model gives a tool is JSON in a string.
                        ("arguments", Value::String(text)) => {
                            *text = match serde_json::from_str::<Value>(text) {
                                Ok(mut inner) if inner.is_object() => {
                                    self.value(&mut inner);
                                    inner.to_string()
                                }
                                _ => self.text(text),
                            };
                        }
                        (_, value) => self.value(value),
                    }
                    // The files of a patch are the names of its changes.
                    let name = match name.contains(['/', '\\']) {
                        true => self.text(&name),
                        false => name,
                    };
                    fields.insert(name, value);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    fn text(&self, text: &str) -> String {
        let mut text = text.to_string();
        for secret in &self.secrets {
            text = text.replace(secret, SECRET);
        }
        text = without_keys(text);
        for (place, with) in &self.places {
            text = swap(&text, place, with, |_, after| !goes_on(after));
        }
        for (name, with) in &self.names {
            text = swap(&text, name, with, |before, after| {
                !goes_on(before) && !goes_on(after)
            });
        }
        text
    }
}

/// `text` without what looks like a key by itself.
fn without_keys(text: String) -> String {
    let mut text = redact_secrets(text);
    for (key, with) in KEYS.iter() {
        text = key.replace_all(&text, *with).into_owned();
    }
    text
}

pub(super) fn holds_key(text: &str) -> bool {
    // An option is known by the space before it.
    let text = format!(" {text}");
    without_keys(text.clone()) != text
}

/// Whether a name goes on with this character.
fn goes_on(next: Option<char>) -> bool {
    next.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// `text` with `with` for each `what` in it, in any case, that `whole` says is not part of a longer
/// name, by the characters before and after it.
fn swap(
    text: &str,
    what: &str,
    with: &str,
    whole: impl Fn(Option<char>, Option<char>) -> bool,
) -> String {
    // Neither changes how long anything is.
    let (low, what) = (text.to_ascii_lowercase(), what.to_ascii_lowercase());
    let mut out = String::new();
    let mut done = 0;
    for (at, found) in low.match_indices(&what) {
        let end = at + found.len();
        if whole(text[..at].chars().next_back(), text[end..].chars().next()) {
            out.push_str(&text[done..at]);
            out.push_str(with);
            done = end;
        }
    }
    out.push_str(&text[done..]);
    out
}

#[cfg(unix)]
fn host() -> Option<String> {
    let mut name = [0_u8; 256];
    // SAFETY: it writes no more than the length it is given.
    let done = unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) };
    let end = name.iter().position(|b| *b == 0)?;
    (done == 0).then(|| String::from_utf8_lossy(&name[..end]).into_owned())
}

#[cfg(not(unix))]
fn host() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
