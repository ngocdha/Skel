//! The complete set of tools Skel can offer. Core intersects it with the
//! session's own policy for every request, on a new thread and on resume.
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use codex_core_api::Config;
use codex_core_api::Feature;
use codex_extension_api::HostToolPolicy;
use codex_extension_api::ToolName;
use codex_extension_api::ToolPolicy;
use codex_extension_api::ToolRestriction;

/// The policy for a session. While `read_only` is set the model is offered nothing that changes a
/// file or asks for more than the sandbox gives. `skills` says whether the session has any.
pub(crate) fn policy(read_only: Arc<AtomicBool>, skills: bool) -> Arc<HostToolPolicy<Config>> {
    let allowing = |poller: &str, checkpoint: bool, read_only: bool| {
        let mut allowed_tools = vec![
            ToolName::plain("exec_command"),
            ToolName::plain(poller),
            ToolName::plain("read"),
        ];
        if !read_only {
            allowed_tools.push(ToolName::plain("apply_patch"));
            allowed_tools.push(ToolName::namespaced("permissions", "request_permissions"));
        }
        // The `skel_checkpoint` setting adds Core's `checkpoint`.
        if checkpoint {
            allowed_tools.push(ToolName::plain("checkpoint"));
        }
        if skills {
            allowed_tools.push(ToolName::plain(crate::skills::TOOL));
        }
        Arc::new(ToolPolicy {
            allowed_tools: Some(allowed_tools),
            expose_additional_permissions: !read_only,
            ..Default::default()
        })
    };
    // The `skel_tools` setting renames Core's `write_stdin` to `wait_command`.
    let policies = [false, true].map(|read_only| {
        [false, true].map(|checkpoint| {
            (
                allowing("write_stdin", checkpoint, read_only),
                allowing("wait_command", checkpoint, read_only),
            )
        })
    });
    Arc::new(move |config: &Config, _, _| {
        // Read at each request, so that the mode counts from the one after it is turned on.
        let policies = &policies[usize::from(read_only.load(Ordering::Relaxed))];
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
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;

    #[tokio::test]
    async fn the_poller_follows_the_tool_setting() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let mut config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .build()
            .await?;
        let read_only = Arc::new(AtomicBool::new(false));
        let policy = policy(Arc::clone(&read_only), false);
        let allowed = |config: &_| {
            let Some(ToolRestriction::Remove(policy)) =
                policy(config, &SessionSource::Exec, &ExtensionData::new("test"))
            else {
                panic!("Skel always restricts tools");
            };
            policy.allowed_tools.clone().unwrap_or_default()
        };
        let skel = allowed(&config);
        assert!(skel.contains(&ToolName::plain("wait_command")));
        assert!(!skel.contains(&ToolName::plain("write_stdin")));
        assert!(skel.contains(&ToolName::plain("checkpoint")));

        // `checkpoint` is offered only under its own setting.
        config
            .features
            .set_enabled(Feature::SkelCheckpoint, false)?;
        let without = allowed(&config);
        assert!(!without.contains(&ToolName::plain("checkpoint")));
        assert_eq!(without.len() + 1, skel.len());

        config.features.set_enabled(Feature::SkelTools, false)?;
        let codex = allowed(&config);
        assert!(codex.contains(&ToolName::plain("write_stdin")));
        assert!(!codex.contains(&ToolName::plain("wait_command")));
        assert_eq!(codex.len(), without.len());
        Ok(())
    }

    #[tokio::test]
    async fn read_only_offers_nothing_that_writes_or_asks_for_more() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .build()
            .await?;
        let read_only = Arc::new(AtomicBool::new(false));
        let policy = policy(Arc::clone(&read_only), false);
        let now = || {
            let Some(ToolRestriction::Remove(policy)) =
                policy(&config, &SessionSource::Exec, &ExtensionData::new("test"))
            else {
                panic!("Skel always restricts tools");
            };
            policy
        };
        let writes = [
            ToolName::plain("apply_patch"),
            ToolName::namespaced("permissions", "request_permissions"),
        ];
        let before = now();
        assert!(writes.iter().all(|tool| before.allows(tool)));
        assert!(before.expose_additional_permissions);

        // The same session, from the request after the mode was turned on.
        read_only.store(true, Ordering::Relaxed);
        let during = now();
        assert!(writes.iter().all(|tool| !during.allows(tool)));
        assert!(!during.expose_additional_permissions);
        for tool in ["exec_command", "wait_command", "read", "checkpoint"] {
            assert!(during.allows(&ToolName::plain(tool)), "{tool}");
        }

        read_only.store(false, Ordering::Relaxed);
        assert!(writes.iter().all(|tool| now().allows(tool)));
        Ok(())
    }

    #[tokio::test]
    async fn skills_add_the_tool_that_reads_them_and_no_other() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let mut config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .build()
            .await?;
        // It changes nothing, so read-only offers it too.
        for read_only in [false, true] {
            for checkpoint in [false, true] {
                config
                    .features
                    .set_enabled(Feature::SkelCheckpoint, checkpoint)?;
                let [without, with] = [false, true].map(|skills| {
                    let policy = policy(Arc::new(AtomicBool::new(read_only)), skills);
                    let Some(ToolRestriction::Remove(policy)) =
                        policy(&config, &SessionSource::Exec, &ExtensionData::new("test"))
                    else {
                        panic!("Skel always restricts tools");
                    };
                    policy.allowed_tools.clone().unwrap_or_default()
                });
                let tool = ToolName::plain("read_skill");
                assert!(!without.contains(&tool));
                assert_eq!(with, [without, vec![tool]].concat());
            }
        }
        Ok(())
    }
}
