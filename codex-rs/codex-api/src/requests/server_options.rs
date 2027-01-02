//! Fields of llama.cpp and the servers that follow it, on either wire. Hosted services refuse
//! what they do not know, so a request to one has none of these, but for the field that OpenRouter
//! wants for Claude.
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ServerOptions {
    /// For Chat. A Responses request has a field of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat_penalty: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_template_kwargs: Option<TemplateOptions>,
    /// Ask how far the server is with reading the prompt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub return_progress: bool,
    /// Only for OpenRouter and Claude.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_control: Option<CacheControl>,
}

/// How the host keeps the whole prompt for the next request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CacheControl {
    /// For five minutes after each use.
    Ephemeral,
}

/// What the model's own chat template is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TemplateOptions {
    pub enable_thinking: bool,
}
