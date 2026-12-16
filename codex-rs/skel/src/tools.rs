//! The complete set of tools Skel can offer. Core intersects it with the
//! session's own policy for every request, on a new thread and on resume.
use std::sync::Arc;

use codex_core_api::Config;
use codex_extension_api::HostToolPolicy;
use codex_extension_api::ToolName;
use codex_extension_api::ToolPolicy;
use codex_extension_api::ToolRestriction;

pub(crate) fn policy() -> Arc<HostToolPolicy<Config>> {
    let policy = Arc::new(ToolPolicy {
        allowed_tools: Some(vec![
            ToolName::plain("exec_command"),
            ToolName::plain("write_stdin"),
            ToolName::plain("apply_patch"),
            ToolName::plain("read"),
            ToolName::namespaced("permissions", "request_permissions"),
        ]),
        ..Default::default()
    });
    Arc::new(move |_, _, _| Some(ToolRestriction::Remove(Arc::clone(&policy))))
}
