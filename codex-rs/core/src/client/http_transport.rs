//! Scope the routing token to one owner and turn, and the HTTP pool to one owner. Rebuild and sign
//! every request.

use super::CurrentClientSetup;
use codex_api::ReqwestTransport;
use codex_http_client::ClientRouteClass;
use codex_http_client::HttpClient;
use codex_http_client::HttpClientFactory;
use codex_http_client::HttpClientReuseKey;
use codex_login::AuthOwner;
use codex_login::default_client::ClientRedirectPolicy;
use codex_login::default_client::create_client_for_route_with_settings;
use codex_login::default_client::default_headers;
use codex_model_provider::ResponsesConnectionKey;
use codex_protocol::error::Result;
use http::HeaderMap;
use std::sync::Arc;
use std::sync::OnceLock;
use tokio::sync::oneshot;

pub(crate) struct ResponsesTurnState {
    pub(super) owner: Option<AuthOwner>,
    pub(super) token: Arc<OnceLock<String>>,
    pub(super) http: ResponsesTransportCache,
}

impl ResponsesTurnState {
    pub(crate) fn new(owner: Option<AuthOwner>, token: Option<String>) -> Self {
        Self {
            owner,
            token: Arc::new(token.map(OnceLock::from).unwrap_or_default()),
            http: ResponsesTransportCache::default(),
        }
    }
}

/// Whether transport preparation could have yielded to another turn.
#[derive(PartialEq, Eq)]
pub(super) enum TransportPreparation {
    Immediate,
    Blocking,
}

/// Keep the unused cache small on turns that use WebSockets exclusively.
#[derive(Default)]
pub(super) struct ResponsesTransportCache(Option<Box<CachedTransport>>);

struct CachedTransport {
    key: TransportKey,
    client: CachedClient,
    completed: Option<oneshot::Receiver<()>>,
}

impl CachedTransport {
    /// Whether the last request sent, if any, was answered in full.
    fn is_settled(&mut self) -> bool {
        self.completed
            .as_mut()
            .is_none_or(|rx| rx.try_recv().is_ok())
    }
}

enum CachedClient {
    /// Skel's own client for a server that the user runs, and the headers it adds.
    Device(ReqwestTransport, HeaderMap),
    Shared(HttpClient, Arc<HttpClientReuseKey>),
}

#[derive(PartialEq, Eq)]
struct TransportKey {
    connection: ResponsesConnectionKey,
    runtime_id: Option<String>,
    redirects: ClientRedirectPolicy,
    factory: HttpClientFactory,
}

impl ResponsesTransportCache {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    /// A failed open, early EOF or cancellation leaves the receiver unsignalled.
    pub(super) fn start_request(&mut self) -> Option<oneshot::Sender<()>> {
        let cached = self.0.as_mut()?;
        let (tx, rx) = oneshot::channel();
        cached.completed = Some(rx);
        Some(tx)
    }

    /// A client for `endpoint`: the one before it, if everything about it is the same and its last
    /// request was answered in full.
    pub(super) async fn for_request(
        &mut self,
        setup: &CurrentClientSetup,
        endpoint: &str,
    ) -> Result<(ReqwestTransport, TransportPreparation)> {
        let key = TransportKey {
            connection: ResponsesConnectionKey::new(&setup.api_provider, setup.auth_revision),
            runtime_id: setup.runtime_id.clone(),
            redirects: setup.http_redirect_policy(),
            factory: setup.http_client_factory.clone(),
        };
        let mut previous = self.0.take();
        if setup.device {
            // Keep the user's own server apart: no proxy, no redirects, no pool shared with
            // another route. Reading the system's certificates for a new client took most of
            // a step's own time, so the session keeps this one.
            let headers = default_headers();
            if let Some(cached) = &mut previous
                && cached.is_settled()
                && cached.key == key
                && let CachedClient::Device(transport, sent) = &cached.client
                && *sent == headers
            {
                let transport = transport.clone();
                self.0 = previous;
                return Ok((transport, TransportPreparation::Immediate));
            }
            let transport = setup.http_transport(endpoint)?;
            self.0 = Some(Box::new(CachedTransport {
                key,
                client: CachedClient::Device(transport.clone(), headers),
                completed: None,
            }));
            return Ok((transport, TransportPreparation::Immediate));
        }
        let settings = key.factory.reuse_key().await;
        if let Some(cached) = &mut previous
            && cached.is_settled()
            && cached.key == key
            && let CachedClient::Shared(client, built_with) = &cached.client
            && settings.as_ref() == Some(built_with.as_ref())
            && client.has_default_headers(&default_headers())
        {
            let client = client.clone();
            self.0 = previous;
            // On macOS even a cache hit waits for the proxy and trust checks.
            let preparation = if cfg!(target_os = "macos") {
                TransportPreparation::Blocking
            } else {
                TransportPreparation::Immediate
            };
            return Ok((ReqwestTransport::from_http_client(client), preparation));
        }

        drop(previous);
        // Proxy discovery may outlive cancellation. Keep it off the runtime
        // without holding the shared client-build permit across unrelated turns.
        let factory = key.factory.clone();
        let url = setup.api_provider.url_for_path(endpoint);
        let settings = settings.map(Arc::new);
        let build_settings = settings.clone();
        let connect_timeout = setup.connect_timeout;
        let client = tokio::task::spawn_blocking(move || {
            create_client_for_route_with_settings(
                &factory,
                &url,
                ClientRouteClass::Api,
                key.redirects,
                connect_timeout,
                build_settings,
            )
        })
        .await?
        .map_err(std::io::Error::from)?;
        if let Some(settings) = settings {
            self.0 = Some(Box::new(CachedTransport {
                key,
                client: CachedClient::Shared(client.clone(), settings),
                completed: None,
            }));
        }
        Ok((
            ReqwestTransport::from_http_client(client),
            TransportPreparation::Blocking,
        ))
    }
}
