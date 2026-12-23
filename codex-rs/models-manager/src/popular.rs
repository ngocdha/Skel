//! Skel: limits for widely used models that `models.json` does not list.
//!
//! `scripts/update_model_catalog.py` writes `popular-models.json` and explains
//! how models are chosen. A model found here is treated as an unknown one except
//! for its limits and image support. It is not offered in model lists.

use std::sync::LazyLock;

use codex_protocol::openai_models::CatalogModel;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelOrigin;
use serde::Deserialize;

use crate::model_info::fallback_model_info;

#[derive(Deserialize)]
struct PopularModel {
    name: String,
    names: Vec<String>,
    window: i64,
    max_window: i64,
    images: bool,
}

// Parsed only when a session uses a model that `models.json` does not match.
static MODELS: LazyLock<Vec<PopularModel>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../popular-models.json")).unwrap_or_else(|err| {
        tracing::error!("popular-models.json does not load: {err}");
        Vec::new()
    })
});

/// Find a model by its exact name. A prefix would let `kimi-k3` answer for
/// `kimi-k3.1-pro`. Routers add a variant to a namespaced name, as in
/// `openai/gpt-oss-120b:free`, so that is tried without its variant too.
pub(crate) fn find(slug: &str) -> Option<CatalogModel> {
    let named = |slug: &str| {
        MODELS
            .iter()
            .find(|model| model.names.iter().any(|name| name == slug))
    };
    let known = named(slug).or_else(|| {
        let (name, _variant) = slug.rsplit_once(':')?;
        name.contains('/').then(|| named(name))?
    })?;

    let mut model = fallback_model_info(slug);
    // Keep the default for unknown models, so that a larger published window
    // does not move compaction. A profile may still set any window that it
    // could set before the model was listed.
    let default = model.context_window.unwrap_or(known.window);
    model.context_window = Some(known.window.min(default));
    model.max_context_window = Some(known.max_window.max(default));
    model.display_name = known.name.clone();
    if !known.images {
        model.input_modalities = vec![InputModality::Text];
    }
    Some(CatalogModel {
        model: model.into(),
        origin: ModelOrigin::Bundled,
    })
}

#[cfg(test)]
#[path = "popular_tests.rs"]
mod tests;
