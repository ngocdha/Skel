//! Serializable capability overrides for custom providers.
//!
//! Unspecified capabilities inherit the provider's existing defaults. Model and
//! turn settings may further restrict the capabilities declared here.

use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

/// Runtime proof that the host checked the destination and credential source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidatedRoute {
    /// A server on this device, at a loopback address.
    Device,
    /// A server on another machine of the user's own network, at a private address.
    Network,
    HostedChat,
    HostedResponses,
    /// Another provider's Responses API, with its own key and no stored history.
    CustomResponses,
    ChatGptSubscription,
    ClaudeCode,
    Antigravity,
}

/// Overrides for the optional API features supported by a custom provider.
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ModelProviderCapabilities {
    /// Config files and remote provider definitions cannot grant dispatch.
    #[serde(skip)]
    #[schemars(skip)]
    pub validated_route: Option<ValidatedRoute>,
    /// Whether the provider accepts explicit `access_programs.cyber` selections.
    /// Defaults to enabled for the built-in OpenAI provider and disabled otherwise.
    /// This does not grant program access or change authentication.
    pub cyber_access_programs: Option<bool>,
    /// Whether hosted web search may access the live web.
    pub external_web_access: Option<bool>,
    /// Remote context-compaction protocol; omission preserves provider defaults.
    pub remote_compaction: Option<RemoteCompactionSupport>,
    /// Whether Chat Completions requests ask for token usage with
    /// `stream_options.include_usage`. Defaults to true. Set it to false only for a
    /// server that refuses the option.
    pub stream_usage: Option<bool>,
}

/// Remote context-compaction protocols supported by a model provider.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RemoteCompactionSupport {
    /// Use local compaction instead of a provider compaction protocol.
    Unsupported,
    /// Send `compaction_trigger` items over the Responses endpoint.
    V2,
}
