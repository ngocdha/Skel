//! What the context holds, by kind. Servers count only all of it, so each part is an estimate from the
//! length of its text, by the same rule that decides when to compact.

use codex_protocol::models::ResponseItem;
use codex_tools::ToolSpec;
use codex_utils_output_truncation::approx_token_count;

use super::session::Session;
use crate::client_common::Prompt;
use crate::context_manager::estimate_item_token_count;
use crate::event_mapping::is_contextual_user_message_content;

/// Estimated tokens in the context, by what they are for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextParts {
    /// The model's instructions, with those of the user's files and what the harness says of the
    /// environment.
    pub instructions: u64,
    /// The declarations of the built-in tools, and those of MCP servers.
    pub tools: u64,
    pub mcp_tools: u64,
    /// What the user and the model said, or the summary in its place.
    pub messages: u64,
    /// The calls of tools and what they returned.
    pub results: u64,
}

/// What each request carries beside the history. The last one says it, since the tools can change.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Around(ContextParts);

impl Around {
    pub(super) fn of(prompt: &Prompt) -> Self {
        let mut parts = ContextParts {
            instructions: count(approx_token_count(&prompt.base_instructions.text)),
            ..ContextParts::default()
        };
        for tool in prompt.tools.iter() {
            parts.declares(
                &serde_json::to_value(tool).unwrap_or_default(),
                is_mcp(tool),
            );
        }
        Self(parts)
    }
}

fn is_mcp(tool: &ToolSpec) -> bool {
    matches!(tool, ToolSpec::Namespace(own) if own.name.starts_with("mcp__"))
}

fn count(tokens: usize) -> u64 {
    u64::try_from(tokens).unwrap_or(u64::MAX)
}

impl ContextParts {
    fn declares(&mut self, tool: &serde_json::Value, mcp: bool) {
        let part = if mcp {
            &mut self.mcp_tools
        } else {
            &mut self.tools
        };
        *part = part.saturating_add(count(approx_token_count(&tool.to_string())));
    }

    fn add(&mut self, item: &ResponseItem) {
        let part = match item {
            ResponseItem::AdditionalTools { tools, .. } => {
                for tool in tools.iter() {
                    let name = tool["name"].as_str().unwrap_or_default();
                    let mcp = tool["type"] == "namespace" && name.starts_with("mcp__");
                    self.declares(tool, mcp);
                }
                return;
            }
            ResponseItem::Message { role, content, .. } => match role.as_str() {
                "developer" | "system" => &mut self.instructions,
                "user" if is_contextual_user_message_content(content) => &mut self.instructions,
                _ => &mut self.messages,
            },
            ResponseItem::Reasoning { .. }
            | ResponseItem::AgentMessage { .. }
            | ResponseItem::Compaction { .. }
            | ResponseItem::ContextCompaction { .. } => &mut self.messages,
            _ => &mut self.results,
        };
        let tokens = u64::try_from(estimate_item_token_count(item)).unwrap_or(0);
        *part = part.saturating_add(tokens);
    }

    pub(super) fn with_history<'a>(
        around: Around,
        history: impl Iterator<Item = &'a ResponseItem>,
    ) -> Self {
        let mut parts = around.0;
        history.for_each(|item| parts.add(item));
        parts
    }
}

impl Session {
    /// What the context holds now. `None` until something was sent to the model, as the tools are
    /// known only then.
    pub(crate) async fn context_parts(&self) -> Option<ContextParts> {
        let around = self.services.thread_extension_data.get::<Around>()?;
        let history = self.clone_history().await;
        Some(ContextParts::with_history(*around, history.raw_items()))
    }
}

#[cfg(test)]
#[path = "context_parts_tests.rs"]
mod tests;
