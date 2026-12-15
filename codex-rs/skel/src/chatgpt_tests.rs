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
    Ok(())
}

#[tokio::test]
async fn exchange_refresh_catalog_and_revocation_use_only_registered_client() -> Result<()> {
    let home = tempfile::tempdir()?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    let mut store = Store::open(home.path())?;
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
    let mut store = Store::open(home.path())?;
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
            error.to_string().contains("billing remains unverified"),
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

#[tokio::test]
async fn failed_exchange_keeps_registration_and_does_not_replace_account() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
    let server = MockServer::start().await;
    let api = fixture(&server);
    let pair = mount(&server).await?;
    token(&server, 400, json!({"error":"invalid_grant"})).await;
    assert!(api.exchange(&mut store, "work", grant()).await.is_err());
    drop(store);
    let mut store = Store::open(home.path())?;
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
    assert!(error.to_string().contains("permission disabled"));
    assert_eq!(
        server.received_requests().await.context("requests")?.len(),
        6
    );
    Ok(())
}

#[tokio::test]
async fn only_terminal_refresh_failure_clears_the_selected_tokens() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut store = Store::open(home.path())?;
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
    let mut store = Store::open(home.path())?;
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
        (307, "unavailable"),
        (401, "rejected"),
        (403, "restricted"),
        (429, "rate limited"),
        (200, "Invalid"),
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
    let mut store = Store::open(home.path())?;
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
