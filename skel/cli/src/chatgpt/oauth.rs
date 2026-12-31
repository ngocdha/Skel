//! Public OAuth and catalog endpoints only. Never send a grant to a configured provider.
use std::time::Duration;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use chrono::Utc;
use codex_http_client::ClientRouteClass;
use codex_http_client::HttpClientFactory;
use codex_http_client::RouteAwareClientPool;
use jsonwebtoken::Algorithm;
use jsonwebtoken::DecodingKey;
use jsonwebtoken::Validation;
use jsonwebtoken::jwk::JwkSet;
use serde::Deserialize;
use url::form_urlencoded;

use super::Credentials;
use super::ISSUER;
use super::RESOURCE;
use super::Store;
use super::browser::Grant;
use super::login_command;
use super::sign_in_as;
use super::signed_out;

/// Seconds of access token lifetime below which a launch or a session
/// token request refreshes first.
pub(super) const REFRESH_FLOOR: i64 = 15 * 60;

pub(super) struct Api {
    auth: RouteAwareClientPool,
    catalog: RouteAwareClientPool,
    pub(super) issuer: String,
    pub(super) resource: String,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    token_type: String,
    id_token: Option<String>,
    scope: Option<String>,
    expires_in: i64,
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    nonce: Option<String>,
    azp: Option<String>,
}

#[derive(Deserialize)]
struct Catalog {
    models: Vec<Model>,
}

#[derive(Deserialize)]
struct Model {
    slug: String,
    visibility: Option<String>,
}

fn form(fields: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish()
}

pub(super) fn identity(
    keys: &JwkSet,
    token: &str,
    client: &str,
    nonce: Option<&str>,
) -> Result<String> {
    let invalid = "ChatGPT sent an identity token that is not valid. Check that this machine's clock is right, then sign in again";
    let header = jsonwebtoken::decode_header(token).ok().context(invalid)?;
    ensure!(header.alg == Algorithm::RS256, "{invalid}");
    let jwk = keys
        .find(header.kid.as_deref().context(invalid)?)
        .context(invalid)?;
    let key = DecodingKey::from_jwk(jwk).ok().context(invalid)?;
    let mut checks = Validation::new(Algorithm::RS256);
    checks.set_issuer(&[ISSUER]);
    checks.set_audience(&[client]);
    checks.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
    checks.validate_nbf = true;
    // Tolerate a local clock slightly behind or ahead of the issuer.
    checks.leeway = 60;
    let claims = jsonwebtoken::decode::<Identity>(token, &key, &checks)
        .ok()
        .context(invalid)?
        .claims;
    ensure!(
        !claims.sub.trim().is_empty()
            && claims.azp.as_deref().is_none_or(|id| id == client)
            && nonce.is_none_or(|n| claims.nonce.as_deref() == Some(n)),
        "{invalid}"
    );
    Ok(claims.sub)
}

impl Api {
    pub fn new(factory: HttpClientFactory) -> Self {
        Self {
            auth: RouteAwareClientPool::new_without_redirects_or_request_logging(
                factory.clone(),
                ClientRouteClass::Auth,
            ),
            catalog: RouteAwareClientPool::new_without_redirects_or_request_logging(
                factory,
                ClientRouteClass::Api,
            ),
            issuer: ISSUER.into(),
            resource: RESOURCE.into(),
        }
    }

    async fn keys(&self) -> Result<JwkSet> {
        let err = "OpenAI's signing keys did not load. Check the network, then try again";
        let response = self
            .auth
            .get(format!("{}/.well-known/jwks.json", self.issuer))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .ok()
            .context(err)?;
        ensure!(response.status().as_u16() == 200, "{err}");
        response.json().await.ok().context(err)
    }

    async fn grant(&self, store: &mut Store, label: &str, login: Option<Grant>) -> Result<()> {
        let account = store
            .data
            .accounts
            .get_mut(label)
            .with_context(|| signed_out(label))?;
        let client = &account.client_id;
        let old = account.credentials.as_ref();
        let mut fields = vec![("client_id", client.as_str()), ("resource", RESOURCE)];
        if let Some(grant) = &login {
            fields.extend([
                ("grant_type", "authorization_code"),
                ("code", grant.code.as_str()),
                ("code_verifier", grant.verifier.as_str()),
                ("redirect_uri", grant.redirect.as_str()),
            ]);
        } else {
            let refresh = old
                .and_then(|c| c.refresh_token.as_deref())
                .with_context(|| {
                    format!(
                        "the ChatGPT login {label} has run out and cannot be renewed. {}",
                        sign_in_as(label)
                    )
                })?;
            fields.extend([("grant_type", "refresh_token"), ("refresh_token", refresh)]);
        }
        // Fetch keys first so a JWKS outage cannot strand a rotated token.
        let keys = self.keys().await?;
        let response = self
            .auth
            .post(format!("{}/api/accounts/oauth/token", self.issuer))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form(&fields))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .ok()
            .context(
                "ChatGPT's sign-in service did not answer. Check the network, then try again",
            )?;
        let status = response.status().as_u16();
        if status != 200 {
            let error = response
                .json::<serde_json::Value>()
                .await
                .unwrap_or_default();
            let code = error
                .pointer("/error/code")
                .or_else(|| error.get("error"))
                .and_then(|v| v.as_str());
            if login.is_none()
                && matches!(status, 400 | 401 | 403)
                && matches!(
                    code,
                    Some(
                        "invalid_grant"
                            | "invalid_refresh_token"
                            | "token_expired"
                            | "refresh_token_expired"
                            | "refresh_token_invalidated"
                            | "refresh_token_reused"
                    )
                )
            {
                account.credentials = None;
                store.save()?;
            }
            bail!(
                "ChatGPT's sign-in service refused or failed (HTTP {status}). Try again, or sign in again with {}",
                login_command(label)
            );
        }
        let tokens: Tokens =
            response.json().await.ok().context(
                "ChatGPT's sign-in service sent an answer that Skel cannot read. Try again",
            )?;
        let refresh_token = tokens.refresh_token.filter(|s| !s.trim().is_empty());
        // The refresh grant is already spent. Keep its replacement even if the
        // rest of the response fails the checks below, but use nothing else.
        if login.is_none()
            && let (Some(new), Some(creds)) = (&refresh_token, account.credentials.as_mut())
        {
            creds.refresh_token = Some(new.clone());
            store.save()?;
        }
        let account = store
            .data
            .accounts
            .get_mut(label)
            .with_context(|| signed_out(label))?;
        let client = &account.client_id;
        let old = account.credentials.as_ref();
        ensure!(
            tokens.token_type.eq_ignore_ascii_case("bearer")
                && !tokens.access_token.trim().is_empty()
                && tokens.expires_in > 0,
            "ChatGPT sent a login that Skel cannot use. {}",
            sign_in_as(label)
        );
        let id_token = tokens.id_token.filter(|v| !v.is_empty());
        let (id_token, subject) = if let Some(id_token) = id_token {
            let sub = identity(
                &keys,
                &id_token,
                client,
                login.as_ref().map(|a| a.nonce.as_str()),
            )?;
            ensure!(
                account.subject.as_ref().is_none_or(|prior| prior == &sub),
                "ChatGPT signed you in to another account than the one saved as {label}. Choose that one in the browser, or use --account with a new label"
            );
            (id_token, sub)
        } else {
            ensure!(
                login.is_none(),
                "ChatGPT sent no identity token. {}",
                sign_in_as(label)
            );
            (
                old.with_context(|| signed_out(label))?.id_token.clone(),
                account.subject.clone().with_context(|| signed_out(label))?,
            )
        };
        let scopes = match tokens.scope {
            Some(scope) => scope.split_ascii_whitespace().map(String::from).collect(),
            None if login.is_none() => old.with_context(|| signed_out(label))?.scopes.clone(),
            None => Vec::new(),
        };
        ensure!(
            login.is_some() || refresh_token.is_some(),
            "ChatGPT renewed the login without a new refresh token. {}",
            sign_in_as(label)
        );
        let expires_at = Utc::now()
            .timestamp()
            .checked_add(tokens.expires_in)
            .context("ChatGPT sent a login with an expiry that Skel cannot read")?;
        account.subject = Some(subject);
        account.credentials = Some(Credentials {
            id_token,
            access_token: tokens.access_token,
            refresh_token,
            expires_at,
            scopes,
        });
        if login.is_some() {
            store.data.active = Some(label.to_owned());
        }
        store.save()
    }

    pub async fn exchange(&self, store: &mut Store, label: &str, grant: Grant) -> Result<()> {
        store.register(label, &grant.client)?;
        self.grant(store, label, Some(grant)).await
    }

    pub async fn verify(&self, store: &mut Store, label: &str) -> Result<()> {
        let models = self.visible_models(store, label).await?;
        let count = models.len();
        let names = models.join(", ");
        bail!(
            "the ChatGPT account {label} may use its plan, with {count} models: {names}. No prompt was sent. This command always exits with 1, because Skel cannot check the spending controls. Check them at https://chatgpt.com/settings/usage"
        )
    }

    /// Return the selected account's access token, refreshing it first when
    /// less than the floor is left. The caller holds the store lock, so
    /// concurrent callers refresh once and the rest reuse the saved result.
    pub async fn session_token(&self, store: &mut Store, label: &str) -> Result<String> {
        let creds = store
            .data
            .accounts
            .get(label)
            .and_then(|a| a.credentials.as_ref())
            .with_context(|| signed_out(label))?;
        let disabled = format!(
            "you have not allowed Skel to use the plan of the ChatGPT account {label}. To allow it, run {} --consent",
            login_command(label)
        );
        ensure!(creds.direct(), "{disabled}");
        // Start every request with enough left for a long turn.
        if creds.expires_at <= Utc::now().timestamp() + REFRESH_FLOOR {
            self.grant(store, label, None).await?;
        }
        let creds = store.data.accounts[label]
            .credentials
            .as_ref()
            .with_context(|| signed_out(label))?;
        ensure!(creds.direct(), "{disabled}");
        ensure!(
            creds.expires_at > Utc::now().timestamp()
                && !creds.access_token.trim().is_empty()
                && !creds.access_token.trim_start().starts_with("sk-"),
            "the ChatGPT login {label} has expired, or is not one that Skel can use. {}",
            sign_in_as(label)
        );
        Ok(creds.access_token.clone())
    }

    pub async fn visible_models(&self, store: &mut Store, label: &str) -> Result<Vec<String>> {
        let access_token = self.session_token(store, label).await?;
        let response = self
            .catalog
            .get(format!("{}/models", self.resource))
            .bearer_auth(&access_token)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .ok()
            .context(
                "could not reach OpenAI for the list of models. Check the network, then try again",
            )?;
        match response.status().as_u16() {
            200 => {}
            401 => bail!(
                "OpenAI rejected the ChatGPT login {label}. {}",
                sign_in_as(label)
            ),
            403 => bail!(
                "OpenAI does not let the ChatGPT account {label} use its plan here. Check the permissions of the account and its workspace"
            ),
            429 => bail!("OpenAI is limiting your requests. Wait a little, then try again"),
            status => {
                bail!("OpenAI did not send the list of models (HTTP {status}). Try again later")
            }
        }
        let catalog: Catalog = response
            .json()
            .await
            .ok()
            .context("could not read OpenAI's list of models. Try again later")?;
        let models: Vec<_> = catalog
            .models
            .into_iter()
            .filter(|m| {
                m.visibility.as_deref() == Some("list")
                    && !m.slug.is_empty()
                    && m.slug.len() <= 128
                    && m.slug
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            })
            .map(|m| m.slug)
            .collect();
        ensure!(
            !models.is_empty(),
            "OpenAI lists no models for the ChatGPT account {label}"
        );
        Ok(models)
    }

    pub async fn revoke(&self, client: &str, refresh: &str) -> bool {
        // Published revocation_endpoint in OpenAI's OIDC discovery document.
        for attempt in 0..2 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let result = self
                .auth
                .post(format!("{}/api/accounts/oauth/revoke", self.issuer))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form(&[
                    ("token", refresh),
                    ("token_type_hint", "refresh_token"),
                    ("client_id", client),
                ]))
                .timeout(Duration::from_secs(10))
                .send()
                .await;
            if let Ok(response) = result
                && !response.status().is_server_error()
            {
                return response.status().as_u16() == 200;
            }
        }
        false
    }
}
