//! Request-scoped interception of model response streams.
use crate::ExtensionFuture;
pub use codex_api::ApiError as ModelResponseError;
pub use codex_api::GuardianAssessment;
pub use codex_api::ResponseEvent;
use futures::stream::BoxStream;
use std::collections::HashMap;

/// Model response events owned by an interceptor or its downstream consumer.
pub type ModelResponseStream = BoxStream<'static, Result<ResponseEvent, ModelResponseError>>;

/// Whether a request generates output or only prepares a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelRequestKind {
    /// Generate model output.
    Generation,
    /// Prepare the session without generating output.
    Warmup,
}

/// Request identity and additional metadata supplied before sending to the provider.
pub struct ModelRequestInput<'a> {
    /// Whether this request generates output or warms up the session.
    pub kind: ModelRequestKind,
    /// Thread making the request.
    pub thread_id: &'a str,
    /// Additional provider metadata for request tracking; existing and reserved keys cannot be replaced.
    pub client_metadata: &'a mut Option<HashMap<String, String>>,
    /// Requested model identifier.
    pub model: &'a str,
}

/// One model step from a host-owned subprocess, before schema validation.
pub struct ModelProposal {
    pub text: String,
    pub calls: Vec<ModelProposalCall>,
    pub usage: Option<codex_protocol::protocol::TokenUsage>,
    /// How much of the account's plan is used, where the subprocess said so.
    pub rate_limits: Option<codex_protocol::protocol::RateLimitSnapshot>,
}

pub struct ModelProposalCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

pub enum ModelProposalEvent {
    /// A piece of what the model thinks, to show while the step runs. It is kept
    /// for the person and never sent to a model.
    Thought(String),
    /// A piece of `ModelProposal::text`, to show while the step runs.
    Text(String),
    /// The whole step. Nothing may act before it, and nothing follows it.
    Done(ModelProposal),
}

/// Why a step gave nothing.
#[derive(Debug, PartialEq)]
pub enum ModelProposalError {
    /// The conversation no longer fits the model. Core may shorten it and ask again.
    TooLong,
    /// Anything else, in words for the person.
    Failed(String),
}

/// Dropping the stream must stop the step.
pub type ModelProposalStream =
    BoxStream<'static, Result<ModelProposalEvent, ModelProposalError>>;

/// Checks model requests and creates request-scoped response interceptors.
pub trait ModelRequestContributor: Send + Sync + std::fmt::Debug {
    /// Core awaits this check before submitting generation to the transport.
    /// Return true to fail with `SessionBudgetExceeded`. Requests already handed to the
    /// transport can still complete or retry. WebSocket warmup skips this check.
    fn budget_exhausted<'a>(&'a self, _thread_id: &'a str) -> ExtensionFuture<'a, bool> {
        Box::pin(async { false })
    }

    /// Available only on an explicitly validated subprocess route. A missing
    /// transport must terminate the request without contacting an HTTP provider.
    fn proposal(&self, _input: &[u8]) -> Option<ModelProposalStream> {
        None
    }

    /// Return None for requests this contributor does not intercept.
    fn request(&self, input: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>>;
}

/// Owns request state until consumed by the response stream or dropped on failure.
/// Interceptors compose in registration order; dropping their stream must release unfinished work.
/// Trusted host implementations must bound any model-visible content they synthesize.
pub trait ModelResponseInterceptor: Send + Sync {
    /// Wrap the response stream, optionally buffering, inspecting, or transforming events.
    /// The returned stream must own request state and propagate cancellation by dropping upstream.
    fn intercept(self: Box<Self>, stream: ModelResponseStream) -> ModelResponseStream;
}
