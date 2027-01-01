//! Construct and share the harness-owned runtime credential context.

use crate::config::Config;
use codex_features::Feature;
use codex_login::AuthManager;
use codex_runtime_agent_instance::RuntimeAuthManager;
use std::sync::Arc;
use std::sync::OnceLock;

// A later thread may enable runtime auth even when harness startup left it disabled.
pub(crate) type RuntimeAuthSlot = Arc<OnceLock<Arc<RuntimeAuthManager>>>;

pub(crate) fn runtime_for_config(
    slot: &RuntimeAuthSlot,
    config: &Config,
    credentials: Arc<AuthManager>,
    installation_id: &str,
) -> Option<Arc<RuntimeAuthManager>> {
    config
        .features
        .enabled(Feature::RuntimeAgentInstances)
        .then(|| {
            Arc::clone(slot.get_or_init(|| {
                Arc::new(RuntimeAuthManager::for_codex(
                    credentials,
                    &config.chatgpt_base_url,
                    installation_id,
                ))
            }))
        })
}

#[cfg(test)]
#[path = "runtime_auth_tests.rs"]
mod tests;
