pub mod cache;
mod catalog;
pub mod collaboration_mode_presets;
pub(crate) mod config;
mod lookup;
pub mod manager;
pub mod model_info;
pub mod model_presets;
mod originator;
mod popular;
pub mod test_support;

pub use catalog::CatalogModel;
pub use catalog::ModelOrigin;
pub use codex_protocol::auth::AuthMode;
pub use config::ModelsManagerConfig;
pub use lookup::CatalogLookupPurpose;
pub use originator::ModelCatalogOriginator;

/// Load the bundled model catalog shipped with `codex-models-manager`.
///
/// Skel: `models.json` holds model metadata and no message text. Every entry gets the same
/// general prompt as a model without an entry, and Core's defaults for other messages. An empty
/// string in the file still silences one.
pub fn bundled_models_response()
-> std::result::Result<codex_protocol::openai_models::ModelsResponse, serde_json::Error> {
    // `ModelsResponse` rejects entries without a prompt, so read the entries themselves.
    #[derive(serde::Deserialize)]
    struct Metadata {
        models: Vec<codex_protocol::openai_models::ModelInfo>,
    }

    let Metadata { mut models } = serde_json::from_str(include_str!("../models.json"))?;
    for model in &mut models {
        model
            .model_messages
            .get_or_insert_default()
            .instructions_template = Some(model_info::BASE_INSTRUCTIONS.into());
    }
    Ok(codex_protocol::openai_models::ModelsResponse { models })
}

/// Skel: the widely used models that `models.json` does not list.
pub use popular::all as popular_models;

/// Convert the client version string to a whole version string (e.g. "1.2.3-alpha.4" -> "1.2.3").
pub fn client_version_to_whole() -> String {
    format!(
        "{}.{}.{}",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    )
}
