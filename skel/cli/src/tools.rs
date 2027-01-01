//! The complete set of tools Skel can offer. Core intersects it with the
//! session's own policy for every request, on a new thread and on resume.
use std::sync::Arc;

use codex_core_api::AskForApproval;
use codex_core_api::Config;
use codex_core_api::Feature;
use codex_extension_api::HostToolPolicy;
use codex_extension_api::ToolName;
use codex_extension_api::ToolPolicy;
use codex_extension_api::ToolRestriction;

use crate::mcp::Offered;
use crate::read_only::REFUSAL;
use crate::read_only::ReadOnly;
use crate::read_only::Tools;

/// The policy for a session, with the tools of its MCP servers. In `mode` the model can use nothing
/// that changes a file or asks for more than the sandbox gives, and none of those tools: nobody knows
/// what they do. They are not offered, or stay as they were and are refused, as [`Tools`] says.
///
/// Where the session is not `attended`, no tool says how to ask for more: nobody could give it.
pub(crate) fn policy(
    mode: ReadOnly,
    servers: Arc<Offered>,
    attended: bool,
) -> Arc<HostToolPolicy<Config>> {
    let allowing = |poller: &str, checkpoint: bool, reads: bool| {
        let mut allowed_tools = vec![
            ToolName::plain("exec_command"),
            ToolName::plain(poller),
            ToolName::plain("read"),
            // Only a session with skills has it.
            ToolName::plain(crate::skills::TOOL),
        ];
        if !reads {
            allowed_tools.push(ToolName::plain("apply_patch"));
        }
        if !reads && attended {
            allowed_tools.push(ToolName::namespaced("permissions", "request_permissions"));
        }
        // The `skel_checkpoint` setting adds Core's `checkpoint`.
        if checkpoint {
            allowed_tools.push(ToolName::plain("checkpoint"));
        }
        Arc::new(ToolPolicy {
            allowed_tools: Some(allowed_tools),
            expose_additional_permissions: !reads && attended,
            declared_approvals: (!attended).then_some(AskForApproval::Never),
            ..Default::default()
        })
    };
    // The `skel_tools` setting renames Core's `write_stdin` to `wait_command`.
    let policies = [false, true].map(|reads| {
        [false, true].map(|checkpoint| {
            (
                allowing("write_stdin", checkpoint, reads),
                allowing("wait_command", checkpoint, reads),
            )
        })
    });
    let refusal: Arc<str> = REFUSAL.into();
    Arc::new(move |config: &Config, _, _| {
        let mcp = servers.begin();
        let policy = |reads: bool| {
            let (stock, skel) = &policies[usize::from(reads)]
                [usize::from(config.features.enabled(Feature::SkelCheckpoint))];
            if config.features.enabled(Feature::SkelTools) {
                skel
            } else {
                stock
            }
        };
        let whole = |approvals: Option<AskForApproval>| {
            let mut whole = ToolPolicy::clone(policy(false));
            whole.allowed_tools.get_or_insert_default().extend(mcp);
            whole.declared_approvals = whole.declared_approvals.or(approvals);
            Arc::new(whole)
        };
        // Read at each request, so that the mode counts from the one after it is turned on. And
        // before each call, so that none of an earlier request runs in it.
        Some(match mode.tools() {
            Tools::Whole => ToolRestriction::Remove(whole(None)),
            Tools::Short => ToolRestriction::Remove(Arc::clone(policy(true))),
            // The turn asks for nothing meanwhile, so the tools are declared as the profile asks.
            Tools::Refused => ToolRestriction::Refuse {
                declared: whole(Some(mode.approvals())),
                callable: Arc::clone(policy(true)),
                refusal: Arc::clone(&refusal),
            },
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use codex_core::config::ConfigBuilder;
    use codex_extension_api::ExtensionData;
    use codex_protocol::protocol::SessionSource;

    /// Settings of a session that asks, and the home they are in.
    async fn config() -> anyhow::Result<(tempfile::TempDir, Config)> {
        let home = tempfile::tempdir()?;
        let mut config = ConfigBuilder::default()
            .codex_home(home.path().to_path_buf())
            .without_project_context()
            .build()
            .await?;
        let approvals = &mut config.permissions.approval_policy;
        approvals.set(AskForApproval::OnRequest)?;
        Ok((home, config))
    }

    fn servers() -> Arc<Offered> {
        let offered = Offered::default();
        assert!(offered.add("docs", "search") && !offered.add("docs", "search"));
        Arc::new(offered)
    }

    fn asked(policy: &HostToolPolicy<Config>, config: &Config) -> ToolRestriction {
        let restriction = policy(config, &SessionSource::Exec, &ExtensionData::new("test"));
        restriction.expect("Skel always restricts tools")
    }

    /// What a request offers where nothing is refused.
    fn offers(policy: &HostToolPolicy<Config>, config: &Config) -> Arc<ToolPolicy> {
        match asked(policy, config) {
            ToolRestriction::Remove(policy) => policy,
            other => panic!("{other:?}"),
        }
    }

    fn changing() -> [ToolName; 3] {
        [
            ToolName::plain("apply_patch"),
            ToolName::plain("mcp__docs__search"),
            ToolName::namespaced("permissions", "request_permissions"),
        ]
    }

    fn reading() -> [ToolName; 5] {
        [
            "exec_command",
            "wait_command",
            "read",
            "read_skill",
            "checkpoint",
        ]
        .map(ToolName::plain)
    }

    #[tokio::test]
    async fn the_poller_follows_the_tool_setting() -> anyhow::Result<()> {
        let (_home, mut config) = config().await?;
        let policy = policy(ReadOnly::of(&config), servers(), /*attended*/ true);
        let allowed = |config: &_| {
            let own = offers(policy.as_ref(), config);
            own.allowed_tools.clone().unwrap_or_default()
        };
        let skel = allowed(&config);
        assert!(skel.contains(&ToolName::plain("wait_command")));
        assert!(!skel.contains(&ToolName::plain("write_stdin")));
        assert!(skel.contains(&ToolName::plain("checkpoint")));
        // The tools of servers are there by name. One that no name is for is not.
        assert!(skel.contains(&ToolName::plain("mcp__docs__search")));
        assert!(!skel.contains(&ToolName::plain("mcp__docs__write")));
        // By this alone the journal knows them, so none of Skel's own may have it.
        let of_servers = skel.iter().filter(|own| own.name.starts_with("mcp__"));
        assert_eq!(of_servers.count(), 1);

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
    async fn a_session_that_begins_read_only_offers_nothing_that_writes_or_asks_for_more()
    -> anyhow::Result<()> {
        let (_home, config) = config().await?;
        let mode = ReadOnly::of(&config);
        let policy = policy(mode.clone(), servers(), /*attended*/ true);
        mode.pretend(Tools::Short);
        let during = offers(policy.as_ref(), &config);
        assert!(changing().iter().all(|tool| !during.allows(tool)));
        assert!(reading().iter().all(|tool| during.allows(tool)));
        assert!(!during.expose_additional_permissions);

        // Once it is off the model needs them all.
        mode.pretend(Tools::Whole);
        let after = offers(policy.as_ref(), &config);
        assert!(changing().iter().all(|tool| after.allows(tool)));
        assert!(after.expose_additional_permissions);
        Ok(())
    }

    #[tokio::test]
    async fn read_only_later_offers_the_same_and_refuses_what_writes_or_asks_for_more()
    -> anyhow::Result<()> {
        let (_home, config) = config().await?;
        let mode = ReadOnly::of(&config);
        let policy = policy(mode.clone(), servers(), /*attended*/ true);
        let before = offers(policy.as_ref(), &config);
        assert_eq!(before.declared_approvals, None);

        mode.pretend(Tools::Refused);
        let ToolRestriction::Refuse {
            declared,
            callable,
            refusal,
        } = asked(policy.as_ref(), &config)
        else {
            panic!("a list that was offered is taken away");
        };
        // By name and order, and as the profile asks, whatever the session itself has now.
        assert_eq!(declared.allowed_tools, before.allowed_tools);
        assert!(declared.expose_additional_permissions);
        assert_eq!(declared.declared_approvals, Some(AskForApproval::OnRequest));
        // By a list of what may run, so that a tool nobody thought of is refused.
        assert!(changing().iter().all(|tool| !callable.allows(tool)));
        assert!(!callable.allows(&ToolName::plain("new_tool")));
        assert!(reading().iter().all(|tool| callable.allows(tool)));
        assert!(refusal.contains("read-only mode is on"), "{refusal}");

        mode.pretend(Tools::Whole);
        let after = offers(policy.as_ref(), &config);
        assert_eq!(after.allowed_tools, before.allowed_tools);
        Ok(())
    }

    #[tokio::test]
    async fn no_tool_says_how_to_ask_where_nobody_could_say_yes() -> anyhow::Result<()> {
        let (_home, config) = config().await?;
        let policy = policy(ReadOnly::of(&config), servers(), /*attended*/ false);
        let alone = offers(policy.as_ref(), &config);
        let [patch, server, permissions] = changing();
        assert!(alone.allows(&patch) && alone.allows(&server) && !alone.allows(&permissions));
        assert!(!alone.expose_additional_permissions);
        assert_eq!(alone.declared_approvals, Some(AskForApproval::Never));
        Ok(())
    }
}
