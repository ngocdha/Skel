//! Text and direct function calls only. No Responses session or sampling fields.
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
            stream_options: None,
            n: 1,
        }
    }

    /// Ask for the final usage chunk. Servers report it only on request, and
    /// some reject the field, so enable it per verified route.
    pub fn with_usage(mut self) -> Self {
        self.stream_options = Some(StreamOptions {
            include_usage: true,
        });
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
