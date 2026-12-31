//! Tells a model that a tool call which it wrote into its answer did nothing.

use super::ContextualUserFragment;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::input_text;

pub(crate) struct WrittenToolCall {
    pub(crate) tool: String,
}

impl ContextualUserFragment for WrittenToolCall {
    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("generic.written_tool_call".to_string())
    }

    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("<written_tool_call>", "</written_tool_call>")
    }

    fn body(&self) -> ContentItem {
        input_text(format!(
            "\nYour last answer has a call of `{}` in its text. It was not run, and no text ever is. If you \
             still want it, make it as a tool call. If it was only an example, end your turn.\n",
            self.tool
        ))
    }
}
