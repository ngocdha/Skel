use super::session::EndpointSession;
use crate::ApiError;
use crate::ChatCall;
use crate::ChatMessage;
use crate::ChatRequest;
use crate::Provider;
use crate::ResponseStream;
use crate::SharedAuthProvider;
use crate::sse::Silence;
use crate::sse::chat::spawn_stream;
use codex_client::EncodedJsonBody;
use codex_client::HttpTransport;
use codex_client::RequestTelemetry;
use codex_protocol::models::ResponseItem;
use http::HeaderMap;
use http::HeaderValue;
use http::Method;
use std::sync::Arc;
use std::time::Duration;

pub const CHAT_PATH: &str = "/chat/completions";
/// Of everything but the pictures.
const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;
/// Of the pictures in one request. The oldest go first.
const MAX_PICTURE_BYTES: usize = 16 * 1024 * 1024;
/// What a picture counts for in the context, in bytes of text: what Core's history counts for one.
const PICTURE_IN_CONTEXT: usize = 7373;

pub struct ChatClient<T: HttpTransport> {
    session: EndpointSession<T>,
    first_answer: Option<Duration>,
}

impl<T: HttpTransport> ChatClient<T> {
    pub fn new(
        transport: T,
        mut provider: Provider,
        auth: SharedAuthProvider,
        telemetry: Arc<dyn RequestTelemetry>,
    ) -> Self {
        // Core owns retries before the stream opens. Never multiply its budget.
        provider.retry.max_attempts = 0;
        Self {
            session: EndpointSession::new(transport, provider, auth)
                .with_request_telemetry(Some(telemetry)),
            first_answer: None,
        }
    }

    /// How long an answer may take to begin, where that is not the provider's idle limit.
    pub fn with_first_answer(self, first_answer: Option<Duration>) -> Self {
        Self {
            first_answer,
            ..self
        }
    }

    pub async fn stream_request(
        &self,
        mut request: ChatRequest,
        context_bytes: Option<usize>,
        on_encoded: impl FnOnce(&bytes::Bytes),
        validate_batch: impl FnOnce(Vec<ChatCall>, &str) -> Result<Vec<ResponseItem>, ApiError>
        + Send
        + 'static,
    ) -> Result<ResponseStream, ApiError> {
        request.keep_pictures_within(MAX_PICTURE_BYTES);
        let (pictures, picture_bytes) = request.pictures();
        let body = EncodedJsonBody::encode(&request).map_err(|e| ApiError::InvalidRequest {
            message: format!("cannot encode Chat request: {e}"),
        })?;
        let text = body.as_bytes().len().saturating_sub(picture_bytes);
        if text > MAX_REQUEST_BYTES {
            return Err(ApiError::InvalidRequest {
                message: "Chat request exceeds the byte limit".into(),
            });
        }
        // A model does not read the encoding of a picture.
        let read = text + pictures * PICTURE_IN_CONTEXT;
        if context_bytes.is_some_and(|limit| read > limit) {
            // A fresh prompt or the tool-free compactor itself has no
            // smaller recovery request. Keep the local diagnostic explicit.
            if request.tools.is_empty()
                || !request
                    .messages
                    .iter()
                    .any(|m| matches!(m, ChatMessage::Assistant { .. }))
            {
                return Err(ApiError::InvalidRequest {
                    message: "Chat request exceeds the configured context estimate".into(),
                });
            }
            return Err(ApiError::ContextWindowExceeded);
        }
        on_encoded(body.shared_bytes());
        let idle = self.session.provider().stream_idle_timeout;
        let silence = Silence::new(idle, self.first_answer);
        let opening = self.session.stream_encoded_json_with(
            Method::POST,
            CHAT_PATH,
            HeaderMap::new(),
            Some(body),
            |req| {
                req.headers.insert(
                    http::header::ACCEPT,
                    HeaderValue::from_static("text/event-stream"),
                );
            },
        );
        // The stream reader's idle timer only starts once headers arrive.
        let stream = silence.opens(opening).await?;
        let is_sse = stream
            .headers
            .get(http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"));
        if !is_sse {
            return Err(ApiError::InvalidRequest {
                message: "Chat Completions requires a text/event-stream response".into(),
            });
        }
        Ok(spawn_stream(stream, silence, validate_batch))
    }
}
