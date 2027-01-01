//! Text and direct function calls only. No Responses session fields.
use crate::ServerOptions;
use codex_protocol::openai_models::ReasoningEffort;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ChatTool>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    n: u8,
    /// Only what the settings name. Many servers refuse a field that they do not know.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<ReasoningEffort>,
    #[serde(flatten)]
    pub server: ServerOptions,
}

#[derive(Debug, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

impl ChatRequest {
    pub fn streaming(model: String, messages: Vec<ChatMessage>, tools: Vec<ChatTool>) -> Self {
        Self {
            model,
            messages,
            tools,
            stream: true,
            // Servers report usage only on request.
            stream_options: Some(StreamOptions {
                include_usage: true,
            }),
            n: 1,
            reasoning_effort: None,
            server: ServerOptions::default(),
        }
    }

    /// For a server that refuses the option.
    pub fn without_usage(mut self) -> Self {
        self.stream_options = None;
        self
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum ChatMessage {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        content: Option<String>,
        #[serde(flatten)]
        thought: Option<ChatThought>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ChatCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

/// What the model thought before an answer, under the name that its server gave it. Servers such as
/// DeepSeek refuse a request with tools that leaves it out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatThought {
    ReasoningContent(String),
    Reasoning(String),
}

impl ChatThought {
    const CONTENT_ID: &str = "rs_chat_reasoning_content";
    const ID: &str = "rs_chat_reasoning";

    /// How the ID of the saved thought begins. It keeps the name for the next request.
    pub(crate) fn id_prefix(&self) -> &'static str {
        match self {
            Self::ReasoningContent(_) => Self::CONTENT_ID,
            Self::Reasoning(_) => Self::ID,
        }
    }

    /// The thought saved under this ID, and the answer that it belongs to. One without the name of
    /// a field came from Claude Code or an older Skel, and no server is sent it.
    pub fn saved(id: &str, text: String) -> Option<(&str, Self)> {
        let after = |prefix: &str| id.strip_prefix(prefix)?.strip_prefix('_');
        if let Some(group) = after(Self::CONTENT_ID) {
            return Some((group, Self::ReasoningContent(text)));
        }
        after(Self::ID).map(|group| (group, Self::Reasoning(text)))
    }

    pub fn text_mut(&mut self) -> &mut String {
        match self {
            Self::ReasoningContent(text) | Self::Reasoning(text) => text,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ChatTool {
    Function { function: ChatFunction },
}

#[derive(Debug, Serialize)]
pub struct ChatFunction {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Serialize)]
pub struct ChatCall {
    pub id: String,
    #[serde(rename = "type")]
    kind: CallKind,
    #[serde(rename = "function")]
    pub function: CalledFunction,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum CallKind {
    Function,
}

#[derive(Debug, Serialize)]
pub struct CalledFunction {
    pub name: String,
    pub arguments: String,
}

impl ChatCall {
    pub fn new(id: String, name: String, arguments: String) -> Self {
        Self {
            id,
            kind: CallKind::Function,
            function: CalledFunction { name, arguments },
        }
    }
}
