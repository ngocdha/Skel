//! Text and direct function calls only. No Responses session fields.
use crate::ServerOptions;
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
        #[serde(skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ChatCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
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
