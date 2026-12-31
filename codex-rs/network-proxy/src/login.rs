//! Lends commands a login that they never see. A command gets a token that is worth nothing, and this
//! proxy puts the real one in its place on the way to the service that it is for.
//!
//! This is no part of the credential broker beside it. That one finds secrets in the environment of a
//! command, and gives them back to a command that it cannot serve. Here the real token is in no
//! environment at any time: the proxy alone adds the false one, so a command that does not go through
//! the proxy has none, and nothing can give it the real one by mistake.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use anyhow::ensure;
use rama_http::HeaderMap;
use rama_http::header::AUTHORIZATION;
use url::Url;

use crate::credential_broker::github_dummy;
use crate::credential_broker::translate_standard_request_header;

/// The variable that `gh` takes its token from before it looks anywhere else.
pub const GITHUB_TOKEN_ENV_KEY: &str = "GH_TOKEN";
const GITHUB_HOSTS: [&str; 3] = ["api.github.com", "github.com", "uploads.github.com"];
/// What the lent token begins with after the few letters that say its kind. The broker's own say `_masked`
/// there, and are no business of this module's.
const LENT_MARK: &str = "_onloan";

/// The lent token and the helper of Git once more, under names that no startup file has. [`SET_AGAIN`] takes
/// them from there, and so neither is a word of a command line, which others on this machine can read.
const TOKEN_CARRIER: &str = "SKEL_LENT_GITHUB";
const GIT_CARRIER: &str = "SKEL_LENT_GIT_HELPER";
/// Has a shell set what a command was lent once more, after its own startup files ran: these can hold the
/// real token, or a number of Git's settings that leaves out the helper.
pub const SET_AGAIN: &str = r#"export GH_TOKEN="$SKEL_LENT_GITHUB"; case "$(eval "printf %s \"\${GIT_CONFIG_VALUE_$((${GIT_CONFIG_COUNT:-0}-1))-}\"" 2>/dev/null)" in "$SKEL_LENT_GIT_HELPER") ;; *) skel_n=$((${GIT_CONFIG_COUNT:-0}+0)); export "GIT_CONFIG_KEY_$skel_n=credential.https://github.com.helper" "GIT_CONFIG_VALUE_$skel_n=" "GIT_CONFIG_KEY_$((skel_n+1))=credential.https://github.com.helper" "GIT_CONFIG_VALUE_$((skel_n+1))=$SKEL_LENT_GIT_HELPER" "GIT_CONFIG_COUNT=$((skel_n+2))"; unset skel_n;; esac"#;

const GIT_HELPER_KEY: &str = "credential.https://github.com.helper";
/// Answers Git with the token of the command's own environment. Git asks once the server wants a login,
/// so what is public is still read without one.
const GIT_HELPER: &str = r#"!f() { test "$1" = get && printf 'username=x-access-token\npassword=%s\n' "$GH_TOKEN"; }; f"#;

/// The person's login at a service. Nothing prints, compares or saves the real token.
#[derive(Clone)]
pub struct Login(Arc<Held>);

struct Held {
    real: String,
    lent: String,
    hosts: Vec<(String, u16)>,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login(<redacted>)")
    }
}

impl PartialEq for Login {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Login {}

impl Login {
    /// The login at github.com that `token` gives.
    pub fn github(token: &str) -> Result<Self> {
        Self::at(
            token,
            GITHUB_HOSTS.map(|host| (host.to_owned(), 443)).into(),
        )
    }

    pub(crate) fn at(token: &str, hosts: Vec<(String, u16)>) -> Result<Self> {
        // An error says nothing of the token.
        ensure!(
            (16..=4096).contains(&token.len()) && token.bytes().all(|own| own.is_ascii_graphic()),
            "this is no token"
        );
        Ok(Self(Arc::new(Held {
            real: token.to_owned(),
            lent: github_dummy(token).replacen("_masked", LENT_MARK, 1),
            hosts,
        })))
    }

    /// The hosts that it is for.
    pub fn hosts(&self) -> impl Iterator<Item = String> + '_ {
        self.0.hosts.iter().map(|(host, _)| host.clone())
    }

    /// Whether the token is for this very host and port.
    pub(crate) fn is_for(&self, host: &str, port: u16) -> bool {
        let mut hosts = self.0.hosts.iter();
        hosts.any(|(own, at)| own == host && *at == port)
    }

    /// Puts the real token in the place of the lent one, if a request over TLS to `destination` has it as
    /// its authorization. `destination` is where the proxy sends the request, and not what this says.
    pub(crate) fn redeem(&self, destination: &str, headers: &mut HeaderMap) {
        let Ok(url) = Url::parse(destination) else {
            return;
        };
        let host = url.host_str().map(crate::policy::normalize_host);
        let is_its = host
            .zip(url.port_or_known_default())
            .is_some_and(|(host, port)| self.is_for(&host, port));
        if url.scheme() != "https" || !is_its {
            return;
        }
        if let Some(mut value) =
            translate_standard_request_header(headers, &self.0.lent, &self.0.real)
        {
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
    }

    /// Gives a command that goes through this proxy the lent token, for `gh` and for Git over HTTPS.
    pub(crate) fn lend(&self, env: &mut HashMap<String, String>) {
        take_back(env);
        env.insert(GITHUB_TOKEN_ENV_KEY.to_owned(), self.0.lent.clone());
        let count = git_settings(env);
        // An empty one makes Git forget the helpers before it, which find no login in the sandbox.
        for (at, value) in [(count, ""), (count + 1, GIT_HELPER)] {
            env.insert(format!("GIT_CONFIG_KEY_{at}"), GIT_HELPER_KEY.to_owned());
            env.insert(format!("GIT_CONFIG_VALUE_{at}"), value.to_owned());
        }
        env.insert("GIT_CONFIG_COUNT".to_owned(), (count + 2).to_string());
        env.insert(TOKEN_CARRIER.to_owned(), self.0.lent.clone());
        env.insert(GIT_CARRIER.to_owned(), GIT_HELPER.to_owned());
    }
}

/// Whether `value` of the variable `key` is a token that [`Login::lend`] gave.
pub(crate) fn is_lent(key: &str, value: &str) -> bool {
    let kind = value.split_once(LENT_MARK).map(|(kind, _)| kind);
    key == GITHUB_TOKEN_ENV_KEY
        && kind.is_some_and(|kind| kind.starts_with("gh") || kind == "github_pat")
}

/// The lent token in the environment of a command. Its shell then has to [set it again](SET_AGAIN).
pub fn lent_token(env: &HashMap<String, String>) -> Option<&str> {
    let own = env.get(GITHUB_TOKEN_ENV_KEY)?;
    is_lent(GITHUB_TOKEN_ENV_KEY, own).then_some(own)
}

fn git_settings(env: &HashMap<String, String>) -> usize {
    let count = env.get("GIT_CONFIG_COUNT");
    count.and_then(|own| own.parse().ok()).unwrap_or(0)
}

/// Removes what [`Login::lend`] gave, for a command that leaves the proxy. The lent token is worth
/// nothing there, and `gh` would take it before the person's own login.
pub fn take_back(env: &mut HashMap<String, String>) {
    env.remove(TOKEN_CARRIER);
    env.remove(GIT_CARRIER);
    if lent_token(env).is_some() {
        env.remove(GITHUB_TOKEN_ENV_KEY);
    }
    let count = git_settings(env);
    let last = count.checked_sub(1);
    let last = last.and_then(|at| env.get(&format!("GIT_CONFIG_VALUE_{at}")));
    if count < 2 || last.map(String::as_str) != Some(GIT_HELPER) {
        return;
    }
    for at in [count - 2, count - 1] {
        env.remove(&format!("GIT_CONFIG_KEY_{at}"));
        env.remove(&format!("GIT_CONFIG_VALUE_{at}"));
    }
    match count - 2 {
        0 => env.remove("GIT_CONFIG_COUNT"),
        left => env.insert("GIT_CONFIG_COUNT".to_owned(), left.to_string()),
    };
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
