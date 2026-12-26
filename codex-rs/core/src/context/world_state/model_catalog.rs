//! Keeps the section that once listed the models for spawned agents.
//!
//! No listing is made any more. A history that still has one is told that it no longer applies.

use super::PreviousSectionState;
use super::SectionTransition;
use super::WorldStateHash;
use super::WorldStateSection;
use super::WorldStateUpdate;
use crate::context::ContextualUserFragment;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ContentItemMetadata;
use codex_protocol::models::input_text;

/// An empty catalog, which invalidates a retained listing.
#[derive(Clone)]
pub(crate) struct ModelCatalogState;

impl ContextualUserFragment for ModelCatalogState {
    fn content_metadata(&self) -> ContentItemMetadata {
        ContentItemMetadata::tool(/*namespace*/ None)
    }

    fn content_kind(&self) -> ContentItemKind {
        ContentItemKind("multi_agent.model_catalog".to_string())
    }

    fn role(&self) -> &'static str {
        "developer"
    }

    fn markers(&self) -> (&'static str, &'static str) {
        Self::type_markers()
    }

    fn type_markers() -> (&'static str, &'static str) {
        ("<model_catalog>", "</model_catalog>")
    }

    fn body(&self) -> ContentItem {
        input_text("\nThe previous spawn_agent model catalog no longer applies.\n")
    }
}

impl WorldStateSection for ModelCatalogState {
    const ID: &'static str = "model_catalog";
    type Snapshot = WorldStateHash;

    fn matches_legacy_fragment(role: &str, text: &str) -> bool {
        role == "developer" && Self::matches_text(text)
    }

    fn has_retained_fragment_matcher() -> bool {
        true
    }

    fn matches_retained_fragment(role: &str, text: &str) -> bool {
        Self::matches_legacy_fragment(role, text)
    }

    fn render_diff(
        &self,
        previous: PreviousSectionState<'_, Self::Snapshot>,
    ) -> SectionTransition<Self::Snapshot> {
        let current = WorldStateHash::from_fragment(self);
        let updates = match previous {
            PreviousSectionState::Absent => Vec::new(),
            PreviousSectionState::Known(previous) if previous == &current => Vec::new(),
            PreviousSectionState::Known(_) | PreviousSectionState::Unknown => {
                vec![WorldStateUpdate::fragment(self.clone())]
            }
        };
        (Some(current), updates)
    }
}

#[cfg(test)]
#[path = "model_catalog_tests.rs"]
mod tests;
