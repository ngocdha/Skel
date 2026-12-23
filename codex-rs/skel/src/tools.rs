//! The complete set of tools Skel can offer. Core intersects it with the
//! session's own policy for every request, on a new thread and on resume.
use std::sync::Arc;

use codex_core_api::Config;
use codex_core_api::Feature;
use codex_extension_api::HostToolPolicy;
use codex_extension_api::ToolName;
use codex_extension_api::ToolPolicy;
use codex_extension_api::ToolRestriction;

pub(crate) fn policy() -> Arc<HostToolPolicy<Config>> {
    let allowing = |poller: &str, checkpoint: bool| {
        let mut allowed_tools = vec![
            ToolName::plain("exec_command"),
            ToolName::plain(poller),
            ToolName::plain("apply_patch"),
            ToolName::plain("read"),
            ToolName::namespaced("permissions", "request_permissions"),
        ];
        // The `skel_checkpoint` setting adds Core's `checkpoint`.
        if checkpoint {
            allowed_tools.push(ToolName::plain("checkpoint"));
        }
        Arc::new(ToolPolicy {
            allowed_tools: Some(allowed_tools),
            ..Default::default()
        })
    };
    // The `skel_tools` setting renames Core's `write_stdin` to `wait_command`.
    let policies = [false, true].map(|checkpoint| {
        (
            allowing("write_stdin", checkpoint),
            allowing("wait_command", checkpoint),
        )
    });
    Arc::new(move |config: &Config, _, _| {
        let (stock, skel) =
            &policies[usize::from(config.features.enabled(Feature::SkelCheckpoint))];
        let policy = if config.features.enabled(Feature::SkelTools) {
            skel
        } else {
            stock
        };
        Some(ToolRestriction::Remove(Arc::clone(policy)))
    })
}

#[cfg(test)]
mod tests {
    use super::policy;
    use codex_core::config::ConfigBuilder;
    use codex_core_api::Feature;
    use codex_extension_api::ExtensionData;
    use codex_extension_api::ToolName;
    use codex_extension_api::ToolRestriction;
    use codex_protocol::protocol::SessionSource;

    #[tokio::test]
    async fn the_poller_follows_the_tool_setting() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let mut config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .build()
            .await?;
        let policy = policy();
        let allowed = |config: &_| {
            let Some(ToolRestriction::Remove(policy)) =
                policy(config, &SessionSource::Exec, &ExtensionData::new("test"))
            else {
                panic!("Skel always restricts tools");
            };
            policy.allowed_tools.clone().unwrap_or_default()
        };
        let stock = allowed(&config);
        assert!(stock.contains(&ToolName::plain("write_stdin")));
        assert!(!stock.contains(&ToolName::plain("wait_command")));

        config.features.set_enabled(Feature::SkelTools, true)?;
        let skel = allowed(&config);
        assert!(skel.contains(&ToolName::plain("wait_command")));
        assert!(!skel.contains(&ToolName::plain("write_stdin")));
        assert_eq!(stock.len(), skel.len());

        // `checkpoint` is offered only under its own setting.
        assert!(!skel.contains(&ToolName::plain("checkpoint")));
        config.features.set_enabled(Feature::SkelCheckpoint, true)?;
        let with_checkpoint = allowed(&config);
        assert!(with_checkpoint.contains(&ToolName::plain("checkpoint")));
        assert_eq!(with_checkpoint.len(), skel.len() + 1);
        Ok(())
    }
}
