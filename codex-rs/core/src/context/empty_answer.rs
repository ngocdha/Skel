//! Tells a model that its last answer was empty, before it is asked once more.

use super::ContextualUserFragment;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::input_text;

pub(crate) struct EmptyAnswer;

impl ContextualUserFragment for EmptyAnswer {
    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("generic.empty_answer".to_string())
    }

    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("<empty_answer>", "</empty_answer>")
    }

    fn body(&self) -> ContentItem {
        input_text(
            "\nYour last answer was empty: it had neither text nor a tool call. Thoughts alone do nothing, and \
             the user does not get them. If there is more to do, make the next tool call. If not, write \
             your answer.\n",
        )
    }
}
