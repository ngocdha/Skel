use codex_protocol::config_types::Personality;
use codex_protocol::openai_models::ModelsResponse;

#[derive(Debug, Clone, Default)]
pub struct ModelsManagerConfig {
    pub model_context_window: Option<i64>,
    pub model_auto_compact_token_limit: Option<i64>,
    pub tool_output_token_limit: Option<usize>,
    pub base_instructions: Option<String>,
    pub personality: Option<Personality>,
    pub model_catalog: Option<ModelsResponse>,
    /// Run every model with direct tool calls, whatever its catalog entry selects.
    pub direct_tools: bool,
    /// Declare the patch tool for models whose catalog entry declares none.
    pub declare_apply_patch: bool,
    /// Whether the model takes images, whatever its catalog entry says.
    pub images: Option<bool>,
}
