//! A one-shot loopback redirect keeps ID-token hints out of terminal output and argv.
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::Digest;
use sha2::Sha256;
use tiny_http::Header;
use tiny_http::Method;
use tiny_http::Response;
use tiny_http::Server;
use url::Url;
use url::form_urlencoded;

use super::Account;
use super::DYNAMIC;
use super::ISSUER;
use super::RESOURCE;

pub(super) struct Grant {
    pub client: String,
    pub code: String,
    pub verifier: String,
    pub nonce: String,
    pub redirect: String,
}

pub(super) struct Attempt {
    server: Server,
    host: String,
    start: String,
    url: Url,
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
    client: Option<String>,
}

/// How often it is looked whether somebody still waits.
const LOOKS: Duration = Duration::from_millis(200);

fn random() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub(super) fn issued(id: &str) -> bool {
    !id.is_empty()
        && id != DYNAMIC
        && id != codex_login::CLIENT_ID
        && id.len() <= 512
        && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

impl Attempt {
    pub fn new(host_id: &str, account: Option<&Account>, consent: bool) -> Result<Self> {
        let server = Server::http("127.0.0.1:0").map_err(|_| {
            anyhow::anyhow!("could not open a local port for the browser to return to")
        })?;
        let host = server
            .server_addr()
            .to_ip()
            .context("could not open a local port for the browser to return to")?
            .to_string();
        let redirect = format!("http://{host}/auth/callback");
        let state = random();
        let nonce = random();
        let verifier = random();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let client = account.map(|a| a.client_id.clone());
        let mut url = Url::parse(&format!("{ISSUER}/api/accounts/authorize"))?;
        {
            let mut query = url.query_pairs_mut();
            query
                .append_pair("client_id", client.as_deref().unwrap_or(DYNAMIC))
                .append_pair("ext_agent_host_id", host_id)
                .append_pair("redirect_uri", &redirect)
                .append_pair("response_type", "code")
                .append_pair(
                    "scope",
                    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
                )
                .append_pair("resource", RESOURCE)
                .append_pair("state", &state)
                .append_pair("nonce", &nonce)
                .append_pair("code_challenge", &challenge)
                .append_pair("code_challenge_method", "S256");
            if account.is_none() {
                query.append_pair("agent_name_hint", "Skel");
            } else if let Some(creds) = account.and_then(|a| a.credentials.as_ref()) {
                query.append_pair("id_token_hint", &creds.id_token);
            }
            if consent {
                query.append_pair("prompt", "consent");
            }
        }
        Ok(Self {
            server,
            host,
            start: format!("/start/{}", random()),
            url,
            state,
            nonce,
            verifier,
            redirect,
            client,
        })
    }

    pub fn wait(self) -> Result<Grant> {
        let launch = format!("http://{}{}", self.host, self.start);
        eprintln!(
            "Continue in your browser, and allow Skel to use your ChatGPT plan. Then check at https://chatgpt.com/settings/usage that Skel cannot spend credits."
        );
        if webbrowser::open(&launch).is_err() {
            eprintln!("Open this one-time link in a browser on this machine: {launch}");
        }
        self.receive(&AtomicBool::new(false))
    }

    /// As [`Self::wait`], for a person at a window, until `stop`. No terminal shows them a link.
    pub fn wait_until(self, stop: &AtomicBool) -> Result<Grant> {
        webbrowser::open(&format!("http://{}{}", self.host, self.start))
            .context("Could not open your browser. Run skel --profile chatgpt login in a terminal, which shows you a link")?;
        self.receive(stop)
    }

    pub(super) fn receive(self, stop: &AtomicBool) -> Result<Grant> {
        let deadline = Instant::now() + Duration::from_secs(600);
        let mut launched = false;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("ChatGPT sign-in took longer than ten minutes. Try again")?;
            ensure!(!stop.load(Ordering::SeqCst), "The sign-in was cancelled");
            let Some(req) = self.server.recv_timeout(remaining.min(LOOKS))? else {
                continue;
            };
            if req.method() != &Method::Get
                || !req
                    .headers()
                    .iter()
                    .any(|h| h.field.equiv("Host") && h.value.as_str() == self.host)
            {
                let _ = req.respond(Response::empty(400));
                continue;
            }
            let header = |key: &str, value: &str| {
                Header::from_bytes(key.as_bytes(), value.as_bytes())
                    .map_err(|_| anyhow::anyhow!("could not start the sign-in"))
            };
            let private = header("Cache-Control", "no-store")?;
            if !launched && req.url() == self.start {
                launched = true;
                let _ = req.respond(
                    Response::empty(303)
                        .with_header(private)
                        .with_header(header("Referrer-Policy", "no-referrer")?)
                        .with_header(header("Location", self.url.as_str())?),
                );
                continue;
            }
            let Some(params) = req.url().strip_prefix("/auth/callback?") else {
                let _ = req.respond(Response::empty(404));
                continue;
            };
            let Some(result) = callback(params, &self.state, self.client.as_deref()) else {
                let _ = req.respond(Response::empty(400));
                continue;
            };
            let message = if result.is_ok() {
                "Return to Skel to see whether the sign-in worked. You can close this tab."
            } else {
                "The sign-in did not work. Return to Skel to see why."
            };
            let _ = req.respond(
                Response::from_string(message)
                    .with_header(private)
                    .with_header(header("Referrer-Policy", "no-referrer")?),
            );
            let (client, code) = result?;
            return Ok(Grant {
                client,
                code,
                verifier: self.verifier,
                nonce: self.nonce,
                redirect: self.redirect,
            });
        }
    }
}

// Unrelated requests (including bad or repeated state) cannot end an attempt.
pub(super) fn callback(
    params: &str,
    state: &str,
    saved: Option<&str>,
) -> Option<Result<(String, String)>> {
    let pairs: Vec<_> = form_urlencoded::parse(params.as_bytes()).collect();
    let values = |key: &str| {
        pairs
            .iter()
            .filter_map(|(k, v)| (k == key).then_some(v.as_ref()))
            .collect::<Vec<_>>()
    };
    if values("state") != [state] {
        return None;
    }
    Some((|| {
        ensure!(
            values("error").is_empty(),
            "ChatGPT did not sign you in: the request was declined or cancelled. Try again"
        );
        let ids = values("client_id");
        let client = match (saved, ids.as_slice()) {
            (Some(id), []) => id,
            (Some(id), [returned]) if id == *returned => id,
            (None, [id]) if issued(id) => *id,
            _ => {
                bail!("ChatGPT's reply does not match the registration of this account. Try again")
            }
        };
        let codes = values("code");
        let [code] = codes.as_slice() else {
            bail!("ChatGPT's reply had no sign-in code. Try again")
        };
        ensure!(
            !code.is_empty(),
            "ChatGPT's reply had no sign-in code. Try again"
        );
        Ok((client.to_owned(), (*code).to_owned()))
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::Read;
    use std::io::Write;
    use std::net::TcpStream;

    fn get(host: &str, path: &str) -> Result<String> {
        let mut socket = TcpStream::connect(host)?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        write!(
            socket,
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )?;
        let mut response = String::new();
        socket.read_to_string(&mut response)?;
        Ok(response)
    }

    #[test]
    fn registration_uses_real_loopback_and_s256() -> Result<()> {
        let attempt = Attempt::new("host", None, false)?;
        let host = attempt.host.clone();
        let start = attempt.start.clone();
        let handle = std::thread::spawn(move || attempt.receive(&AtomicBool::new(false)));
        let launch = get(&host, &start)?;
        let url = launch
            .lines()
            .find_map(|line| line.strip_prefix("Location: "))
            .context("redirect")?;
        let url = Url::parse(url)?;
        assert_eq!(url.origin().ascii_serialization(), ISSUER);
        assert_eq!(url.path(), "/api/accounts/authorize");
        let q: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], DYNAMIC);
        assert_eq!(q["agent_name_hint"], "Skel");
        assert_eq!(q["ext_agent_host_id"], "host");
        assert_eq!(q["resource"], RESOURCE);
        assert_eq!(q["code_challenge_method"], "S256");
        assert_eq!(q["redirect_uri"], format!("http://{host}/auth/callback"));
        assert_eq!(
            q["scope"],
            "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
        );
        assert!(!q.contains_key("id_token_hint"));
        assert!(get(&host, "/auth/callback?state=wrong&code=unused")?.starts_with("HTTP/1.1 400"));
        let response = get(
            &host,
            &format!(
                "/auth/callback?state={}&code=secret&client_id=oaiapp_demo",
                q["state"]
            ),
        )?;
        assert!(!response.contains("secret"));
        let grant = handle.join().map_err(|_| anyhow::anyhow!("listener"))??;
        assert_eq!(grant.client, "oaiapp_demo");
        assert_eq!(grant.redirect, q["redirect_uri"]);
        assert_eq!(grant.nonce, q["nonce"]);
        assert_eq!(
            q["code_challenge"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(grant.verifier.as_bytes()))
        );
        Ok(())
    }

    #[test]
    fn nobody_waits_for_a_browser_once_it_is_given_up() -> Result<()> {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let attempt = Attempt::new("host", None, false)?;
        let seen = std::sync::Arc::clone(&stop);
        let handle = std::thread::spawn(move || attempt.receive(&seen));
        std::thread::sleep(Duration::from_millis(50));
        assert!(!handle.is_finished());
        stop.store(true, Ordering::SeqCst);
        let given_up = handle.join().map_err(|_| anyhow::anyhow!("listener"))?;
        let why = given_up.err().context("it went on")?;
        assert_eq!(why.to_string(), "The sign-in was cancelled");
        Ok(())
    }

    #[test]
    fn reauthorization_keeps_registration_and_rotates_challenges() -> Result<()> {
        let account = Account {
            client_id: "oaiapp_demo".into(),
            subject: Some("fixture".into()),
            credentials: None,
        };
        let first = Attempt::new("host", Some(&account), false)?;
        let second = Attempt::new("host", Some(&account), true)?;
        let q: HashMap<_, _> = first.url.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], account.client_id);
        assert!(
            !q.contains_key("agent_name_hint")
                && !q.contains_key("prompt")
                && !q.contains_key("id_token_hint")
        );
        assert_ne!(first.state, second.state);
        assert_ne!(first.nonce, second.nonce);
        assert_ne!(first.verifier, second.verifier);
        assert!(
            second
                .url
                .query_pairs()
                .any(|(k, v)| k == "prompt" && v == "consent")
        );
        let params = "state=s&code=test";
        assert!(
            callback(params, "s", Some("saved"))
                .context("missing")?
                .is_ok()
        );
        for (query, saved) in [
            ("state=s&code=1", None),
            ("state=s&code=1&client_id=dynamic_agent_client", None),
            ("state=s&error=access_denied&code=1", Some("saved")),
            ("state=s&code=1&client_id=other", Some("saved")),
            ("state=s&code=1&code=2", Some("saved")),
        ] {
            assert!(callback(query, "s", saved).context("missing")?.is_err());
        }
        assert!(callback("state=s&state=s&code=1", "s", Some("saved")).is_none());
        Ok(())
    }
}
