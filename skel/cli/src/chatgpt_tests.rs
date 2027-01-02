//! Unit tests for ChatGPT OAuth/SIWC login, token validation, account registration, and logout (`chatgpt.rs`).

use super::*;
use anyhow::anyhow;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair;
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::KeyPair as _;
use aws_lc_rs::signature::RSA_PKCS1_SHA256;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use codex_http_client::HttpClientFactory;
use codex_http_client::OutboundProxyPolicy;
use serde_json::Value;
use serde_json::json;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::header;
use wiremock::matchers::method;
use wiremock::matchers::path;

const CLIENT: &str = "oaiapp_test";

fn keys() -> Result<(KeyPair, Value)> {
    let pair = KeyPair::generate(KeySize::Rsa2048).map_err(|_| anyhow!("test key"))?;
    let public = pair.public_key();
    let jwks = json!({"keys":[{"kid":"test","alg":"RS256","kty":"RSA","use":"sig",
        "n":URL_SAFE_NO_PAD.encode(public.modulus().big_endian_without_leading_zero()),
        "e":URL_SAFE_NO_PAD.encode(public.exponent().big_endian_without_leading_zero())}]});
    Ok((pair, jwks))
}

fn claims() -> Value {
    json!({"iss":ISSUER,"aud":CLIENT,"nonce":"nonce","sub":"user","exp":Utc::now().timestamp()+600})
}

fn signed(pair: &KeyPair, claims: Value) -> Result<String> {
    let encoded = |v: Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let data = format!(
        "{}.{}",
        encoded(json!({"alg":"RS256","kid":"test"})),
        encoded(claims)
    );
    let mut sig = vec![0; pair.public_key().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &SystemRandom::new(),
        data.as_bytes(),
        &mut sig,
    )
    .map_err(|_| anyhow!("test signature"))?;
    Ok(format!("{data}.{}", URL_SAFE_NO_PAD.encode(sig)))
}

fn grant() -> browser::Grant {
    browser::Grant {
        client: CLIENT.into(),
        code: "one+time".into(),
        nonce: "nonce".into(),
        redirect: "http://127.0.0.1:8877/auth/callback".into(),
        verifier: "test-verifier".into(),
    }
}

fn fixture(server: &MockServer) -> Api {
    let mut api = Api::new(HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault));
    api.issuer = server.uri();
    api.resource = format!("{}/v1", server.uri());
    api
}

async fn token(server: &MockServer, status: u16, body: Value) {
    Mock::given(method("POST"))
        .and(path("/api/accounts/oauth/token"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .up_to_n_times(1)
        .expect(1)
        .mount(server)
        .await;
}

async fn mount(server: &MockServer) -> Result<KeyPair> {
    let (pair, jwks) = keys()?;
    Mock::given(method("GET"))
        .and(path("/.well-known/jwks.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(jwks))
        .mount(server)
        .await;
    Ok(pair)
}

/// The store, once nothing holds its lock. The tests share a process, and a program that another
/// one starts has a copy of every open file for a moment, locks and all.
fn opened(home: &Path) -> Result<Store> {
    Store::open_waiting(home, Duration::from_secs(5))
}

#[test]
fn validates_signature_issuer_audience_expiry_and_nonce() -> Result<()> {
    let (pair, jwks) = keys()?;
    let jwks = serde_json::from_value(jwks)?;
    let check = |id: &str| oauth::identity(&jwks, id, CLIENT, Some("nonce"));
    assert_eq!(check(&signed(&pair, claims())?)?, "user");
    assert!(check(&signed(&keys()?.0, claims())?).is_err());
    for (name, value) in [
        ("iss", json!("foreign")),
        ("aud", json!("other")),
        ("nonce", Value::Null),
        ("nonce", json!("wrong")),
        ("sub", json!("")),
        ("exp", json!(1)),
        ("azp", json!("other")),
    ] {
        let mut bad = claims();
        bad[name] = value;
        assert!(check(&signed(&pair, bad)?).is_err());
    }
    // A clock up to a minute off the issuer's still accepts a fresh token.
    let now = Utc::now().timestamp();
    for (name, value, ok) in [
        ("nbf", now + 30, true),
        ("exp", now - 30, true),
        ("nbf", now + 600, false),
        ("exp", now - 600, false),
    ] {
        let mut skewed = claims();
        skewed[name] = json!(value);
        assert_eq!(check(&signed(&pair, skewed)?).is_ok(), ok, "{name}");
    }
    Ok(())
}

#[tokio::test]
async fn exchange_refresh_catalog_and_revocation_use_only_registered_client() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    let mut store = opened(home.path())?;
    let host = store.data.ext_agent_host_id.clone();
    assert!(Store::open(home.path()).is_err());
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":1,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    drop(store);
    let mut store = opened(home.path())?;
    assert_eq!(store.data.ext_agent_host_id, host);
    assert_eq!(store.data.active.as_deref(), Some("work"));
    token(&server,200,json!({"access_token":"rotated","refresh_token":"second","expires_in":3600,"token_type":"Bearer"})).await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer rotated"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"models":[{"slug":"example","visibility":"list"}]})),
        )
        .expect(2)
        .mount(&server)
        .await;
    for _ in 0..2 {
        let error = api
            .verify(&mut store, "work")
            .await
            .err()
            .context("unverified spend")?;
        assert!(
            error
                .to_string()
                .contains("cannot check the spending controls"),
            "{error}"
        );
    }
    let creds = store.data.accounts["work"]
        .credentials
        .as_ref()
        .context("credentials")?;
    assert_eq!(creds.refresh_token.as_deref(), Some("second"));
    Mock::given(method("POST"))
        .and(path("/api/accounts/oauth/revoke"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    assert!(api.revoke(CLIENT, "second").await);
    let requests = server.received_requests().await.context("requests")?;
    assert_eq!(requests.len(), 7);
    let forms: Vec<BTreeMap<_, _>> = requests
        .iter()
        .filter(|r| r.method == "POST")
        .map(|r| url::form_urlencoded::parse(&r.body).into_owned().collect())
        .collect();
    assert_eq!(forms.len(), 3);
    for fields in &forms {
        assert_eq!(fields["client_id"], CLIENT);
        assert!(!fields.contains_key("client_secret"));
    }
    assert_eq!(forms[0]["code"], "one+time");
    assert_eq!(forms[0]["redirect_uri"], grant().redirect);
    assert_eq!(forms[0]["code_verifier"], grant().verifier);
    assert_eq!(forms[0]["resource"], RESOURCE);
    assert_eq!(forms[1]["resource"], RESOURCE);
    assert_eq!(forms[1]["refresh_token"], "first");
    assert!(!forms[1].contains_key("scope"));
    assert_eq!(forms[2]["token"], "second");
    Ok(())
}

#[test]
fn sign_out_names_the_settings_unless_chatgpt_confirmed_it() {
    assert_eq!(left_at_chatgpt(Some(true)), None);
    let unconfirmed = left_at_chatgpt(Some(false)).expect("unconfirmed");
    let not_attempted = left_at_chatgpt(None).expect("not attempted");
    assert_ne!(unconfirmed, not_attempted);
    for left in [unconfirmed, not_attempted] {
        assert!(
            left.contains("Disconnect Skel in ChatGPT under Settings"),
            "{left}"
        );
    }
}

#[tokio::test]
async fn failed_exchange_keeps_registration_and_does_not_replace_account() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(&server, 400, json!({"error":"invalid_grant"})).await;
    assert!(api.exchange(&mut store, "work", grant()).await.is_err());
    drop(store);
    let mut store = opened(home.path())?;
    assert_eq!(store.data.accounts["work"].client_id, CLIENT);
    assert!(store.data.active.is_none());
    for user in ["original", "other"] {
        let mut id = claims();
        id["sub"] = json!(user);
        token(
            &server,
            200,
            json!({"access_token":user,"token_type":"Bearer","expires_in":3600,
            "id_token":signed(&pair,id)?,"scope":"openid profile"}),
        )
        .await;
        assert_eq!(
            api.exchange(&mut store, "work", grant()).await.is_ok(),
            user == "original"
        );
    }
    assert_eq!(
        store.data.accounts["work"].subject.as_deref(),
        Some("original")
    );
    let error = api
        .verify(&mut store, "work")
        .await
        .err()
        .context("missing scope")?;
    assert!(error.to_string().contains("have not allowed Skel"));
    assert_eq!(
        server.received_requests().await.context("requests")?.len(),
        6
    );
    Ok(())
}

#[tokio::test]
async fn only_terminal_refresh_failure_clears_the_selected_tokens() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":1,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    store.register("other", "oaiapp_second")?;
    for status in [500, 400] {
        token(
            &server,
            status,
            json!({"error":"invalid_grant","detail":"never-print"}),
        )
        .await;
        let error = api
            .verify(&mut store, "work")
            .await
            .err()
            .context("failed refresh")?;
        assert!(!error.to_string().contains("never-print"));
        assert_eq!(
            store.data.accounts["work"].credentials.is_some(),
            status == 500
        );
        assert_eq!(store.data.accounts["other"].client_id, "oaiapp_second");
    }
    assert_eq!(store.data.accounts["work"].subject.as_deref(), Some("user"));
    Ok(())
}

#[tokio::test]
async fn catalog_rejects_redirects_denial_and_quota_without_retry_or_fallback() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":3600,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    let redirect = format!("{}/wrong", server.uri());
    for (status, expected) in [
        (307, "HTTP 307"),
        (401, "rejected"),
        (403, "does not let"),
        (429, "limiting your requests"),
        (200, "could not read"),
    ] {
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(status)
                    .insert_header("location", redirect.as_str())
                    .set_body_string("never-print"),
            )
            .expect(1)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let error = api
            .verify(&mut store, "work")
            .await
            .err()
            .context("unexpected verification")?
            .to_string();
        assert!(
            error.contains(expected) && !error.contains("never-print"),
            "{error}"
        );
    }
    assert_eq!(
        server.received_requests().await.context("requests")?.len(),
        7
    );
    Ok(())
}

#[tokio::test]
async fn refresh_that_loses_plan_permission_stops_before_catalog() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":1,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    token(
        &server,
        200,
        json!({"access_token":"new","refresh_token":"second",
        "expires_in":3600,"scope":"openid","token_type":"Bearer"}),
    )
    .await;
    let error = api
        .verify(&mut store, "work")
        .await
        .err()
        .context("permission lost")?;
    assert!(error.to_string().contains("--account work --consent"));
    assert_eq!(
        server.received_requests().await.context("requests")?.len(),
        4
    );
    assert!(
        !store.data.accounts["work"]
            .credentials
            .as_ref()
            .context("identity retained")?
            .direct()
    );
    Ok(())
}

#[tokio::test]
async fn refresh_that_fails_validation_keeps_only_the_rotated_refresh_token() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":1,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    // The issuer has spent "first", but the new identity token is not trusted.
    token(
        &server,
        200,
        json!({"access_token":"untrusted","refresh_token":"second","expires_in":3600,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&keys()?.0,claims())?}),
    )
    .await;
    let error = api
        .verify(&mut store, "work")
        .await
        .err()
        .context("untrusted identity")?;
    assert!(error.to_string().contains("identity token"), "{error}");
    drop(store);
    let mut store = opened(home.path())?;
    let creds = store.data.accounts["work"]
        .credentials
        .as_ref()
        .context("credentials")?;
    assert_eq!(creds.refresh_token.as_deref(), Some("second"));
    assert_eq!(creds.access_token, "opaque");
    token(
        &server,
        200,
        json!({"access_token":"rotated","refresh_token":"third","expires_in":3600,
        "token_type":"Bearer"}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer rotated"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"models":[{"slug":"example","visibility":"list"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(api.visible_models(&mut store, "work").await?, ["example"]);
    let forms: Vec<BTreeMap<_, _>> = server
        .received_requests()
        .await
        .context("requests")?
        .iter()
        .filter(|r| r.method == "POST")
        .map(|r| url::form_urlencoded::parse(&r.body).into_owned().collect())
        .collect();
    assert_eq!(forms[1]["refresh_token"], "first");
    assert_eq!(forms[2]["refresh_token"], "second");
    Ok(())
}

#[tokio::test]
async fn launch_refreshes_a_token_with_less_than_the_floor_left() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = opened(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(
        &server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":600,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    api.exchange(&mut store, "work", grant()).await?;
    token(
        &server,
        200,
        json!({"access_token":"rotated","refresh_token":"second","expires_in":3600,
        "token_type":"Bearer"}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer rotated"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"models":[{"slug":"example","visibility":"list"}]})),
        )
        .expect(1)
        .mount(&server)
        .await;
    assert_eq!(api.visible_models(&mut store, "work").await?, ["example"]);
    Ok(())
}

/// Sign in with a token that has `expires_in` seconds left, then release the lock.
async fn signed_in(server: &MockServer, home: &Path, expires_in: i64) -> Result<()> {
    let pair = mount(server).await?;
    let mut store = opened(home)?;
    token(
        server,
        200,
        json!({"access_token":"opaque","refresh_token":"first","expires_in":expires_in,
        "scope":DIRECT,"token_type":"Bearer","id_token":signed(&pair,claims())?}),
    )
    .await;
    fixture(server).exchange(&mut store, "work", grant()).await
}

#[tokio::test]
async fn signing_out_removes_the_login_and_says_what_is_left() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = MockServer::start().await;
    signed_in(&server, home.path(), 3600).await?;
    // Without one nobody is asked to end anything, so nothing leaves this test.
    let mut store = Store::open(home.path())?;
    let account = store.data.accounts.get_mut("work").context("account")?;
    account.credentials.as_mut().context("login")?.refresh_token = None;
    store.save()?;
    drop(store);
    let path = codex_core_api::AbsolutePathBuf::from_absolute_path(home.path())?;
    // The person was asked about another one, which is not touched and neither is this.
    for label in [None, Some("home")] {
        assert!(sign_out(&path, label).await.is_err());
    }
    let left = sign_out(&path, Some("work")).await?;
    let left = left.context("something is left")?;
    assert!(left.contains("Disconnect Skel in ChatGPT"), "{left}");
    let store = Store::open(home.path())?;
    let account = store.data.accounts.get("work").context("account")?;
    // The registration stays for the next sign-in, and no login with it.
    assert!(account.credentials.is_none() && account.client_id == CLIENT);
    drop(store);
    assert_eq!(sign_out(&path, Some("work")).await?, None);
    Ok(())
}

#[tokio::test]
async fn session_token_reuses_a_token_with_more_than_the_floor_left() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = MockServer::start().await;
    signed_in(&server, home.path(), 3600).await?;
    let before = server.received_requests().await.context("requests")?.len();
    let mut store = Store::open_waiting(home.path(), Duration::from_secs(1))?;
    assert_eq!(
        fixture(&server).session_token(&mut store, "work").await?,
        "opaque"
    );
    assert_eq!(
        server.received_requests().await.context("requests")?.len(),
        before
    );
    Ok(())
}

// Concurrent 401s, in one Skel process or several, each run the token
// command. The credential lock makes them spend the refresh token once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_session_token_requests_refresh_once() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = MockServer::start().await;
    signed_in(&server, home.path(), 600).await?;
    Mock::given(method("POST"))
        .and(path("/api/accounts/oauth/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"access_token":"rotated","refresh_token":"second",
                "expires_in":3600,"token_type":"Bearer"}))
                // Keep the lock held while the others queue for it.
                .set_delay(Duration::from_millis(200)),
        )
        .expect(1)
        .mount(&server)
        .await;
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let api = fixture(&server);
            let home = home.path().to_path_buf();
            tokio::spawn(async move {
                let mut store = tokio::task::spawn_blocking(move || {
                    Store::open_waiting(&home, Duration::from_secs(20))
                })
                .await??;
                api.session_token(&mut store, "work").await
            })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await??, "rotated");
    }
    let store = opened(home.path())?;
    let creds = store.data.accounts["work"]
        .credentials
        .as_ref()
        .context("credentials")?;
    assert_eq!(creds.refresh_token.as_deref(), Some("second"));
    let refreshes: Vec<BTreeMap<_, _>> = server
        .received_requests()
        .await
        .context("requests")?
        .iter()
        .filter(|r| r.method == "POST")
        .map(|r| url::form_urlencoded::parse(&r.body).into_owned().collect())
        .filter(|f: &BTreeMap<String, String>| f["grant_type"] == "refresh_token")
        .collect();
    assert_eq!(refreshes.len(), 1);
    assert_eq!(refreshes[0]["refresh_token"], "first");
    Ok(())
}

#[test]
fn waiting_open_gives_up_after_the_deadline_and_succeeds_once_released() -> Result<()> {
    let home = tempfile::tempdir()?;
    let held = Store::open(home.path())?;
    assert!(Store::open(home.path()).is_err());
    let error = Store::open_waiting(home.path(), Duration::from_millis(100))
        .err()
        .context("lock is held")?;
    assert!(error.to_string().contains("in progress"), "{error}");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
    });
    Store::open_waiting(home.path(), Duration::from_secs(10))?;
    release.join().map_err(|_| anyhow!("release thread"))?;
    Ok(())
}

#[test]
fn session_auth_reruns_this_executable_before_the_refresh_floor() -> Result<()> {
    use codex_model_provider_info::ModelProviderCapabilities;
    use codex_model_provider_info::ModelProviderInfo;
    use codex_model_provider_info::ValidatedRoute;

    let home = tempfile::tempdir()?;
    let home = codex_core_api::AbsolutePathBuf::from_absolute_path(home.path())?;
    assert!(session_auth(Path::new("skel"), &home, "work").is_err());
    let auth = session_auth(Path::new("/opt/skel/bin/skel"), &home, "work")?;
    assert_eq!(auth.command, "/opt/skel/bin/skel");
    let args: Vec<String> = auth.args.iter().map(|a| a.to_string()).collect();
    assert_eq!(
        args,
        ["--profile", "chatgpt", "session-token", "--account", "work"]
    );
    assert_eq!(auth.cwd, home);
    let recheck = auth.refresh_interval().context("proactive recheck")?;
    assert!(recheck.as_secs() < oauth::REFRESH_FLOOR as u64 / 2);
    assert!(auth.timeout() > LOCK_WAIT + Duration::from_secs(45));
    // The pinned route accepts command auth and stays stateless.
    let provider = ModelProviderInfo {
        name: "ChatGPT".into(),
        base_url: Some(RESOURCE.into()),
        capabilities: Some(ModelProviderCapabilities {
            validated_route: Some(ValidatedRoute::ChatGptSubscription),
            ..Default::default()
        }),
        auth: Some(auth),
        ..Default::default()
    };
    provider.validate().map_err(anyhow::Error::msg)?;
    assert!(provider.is_stateless());
    assert!(provider.experimental_bearer_token.is_none());
    Ok(())
}

/// Core's contract for command auth, which the session token relies on: the
/// output is cached, a 401 reruns the command once for one retry, and a second
/// 401 after that refresh gets no further retry.
#[cfg(unix)]
#[tokio::test]
async fn unauthorized_request_reruns_the_token_command_once() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir()?;
    let count = dir.path().join("count");
    let script = dir.path().join("skel");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$*\" >> '{0}'\nprintf 'token-%s' \"$(wc -l < '{0}' | tr -d ' ')\"\n",
            count.display()
        ),
    )?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    let home = codex_core_api::AbsolutePathBuf::from_absolute_path(dir.path())?;
    let manager =
        codex_login::AuthManager::external_bearer_only(session_auth(&script, &home, "work")?);
    let bearer =
        |auth: Option<codex_login::CodexAuth>| auth.and_then(|a| a.api_key().map(str::to_owned));
    assert_eq!(bearer(manager.auth().await).as_deref(), Some("token-1"));
    assert_eq!(bearer(manager.auth().await).as_deref(), Some("token-1"));
    let mut recovery = manager.unauthorized_recovery();
    assert!(recovery.has_next());
    recovery
        .next()
        .await
        .map_err(|e| anyhow!("refresh failed: {e}"))?;
    assert_eq!(bearer(manager.auth_cached()).as_deref(), Some("token-2"));
    // A second 401 on the retried request ends the turn instead of looping.
    assert!(!recovery.has_next());
    let calls = fs::read_to_string(&count)?;
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["--profile chatgpt session-token --account work"; 2]
    );
    Ok(())
}
