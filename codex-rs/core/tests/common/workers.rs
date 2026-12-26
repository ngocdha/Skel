//! Adds V2 workers to a locally controlled root through the public host API.

use crate::test_codex::TestCodex;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use codex_agent_graph_store::ThreadSpawnEdgeStatus;
use codex_core::CodexThread;
use codex_core::TurnInputRequest;
use codex_core::local_agent_graph_store_from_state_db;
use codex_protocol::AgentPath;
use codex_protocol::ContextWindowId;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::BaseInstructionsProvenance;
use codex_protocol::protocol::InterAgentCommunication;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::SubAgentSource;
use codex_protocol::protocol::ThreadMemoryMode;
use codex_protocol::protocol::ThreadSource;
use codex_protocol::turn_input::TurnInput;
use codex_protocol::turn_input::TurnStartOptions;
use codex_thread_store::CreateThreadParams;
use codex_thread_store::InheritedHistoryVisibility;
use codex_thread_store::PersistContext;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::ThreadPersistenceMetadata;
use std::sync::Arc;

/// Adds an idle worker called `name` below `parent`: the test's root or one of its workers.
///
/// The worker's record is written first and then loaded, as a host recovers a suspended
/// worker. It takes its settings and environments from `parent`, and shares the root's
/// budget, service tier, mailboxes, Guardian evidence and shutdown.
pub async fn add_worker(
    test: &TestCodex,
    parent: &CodexThread,
    name: &str,
) -> Result<Arc<CodexThread>> {
    let root_id = test.session_configured.thread_id;
    let parent_id = parent.startup_metadata().thread_id;
    let parent_path = parent
        .session_source()
        .get_agent_path()
        .unwrap_or_else(AgentPath::root);
    let depth = i32::try_from(parent_path.as_str().matches('/').count())?;
    let path = parent_path.join(name).map_err(anyhow::Error::msg)?;
    let settings = parent.config_snapshot().await;
    let store = &test.thread_store;
    test.codex.ensure_rollout_materialized().await;
    let root = store
        .read_thread(ReadThreadParams {
            thread_id: root_id,
            include_archived: true,
            include_history: false,
        })
        .await
        .context("read the root's record")?;
    let thread_id = test.thread_manager.reserve_thread_id();
    store
        .create_thread(CreateThreadParams {
            creator_user_id: None,
            creator_account_id: None,
            session_id: test.session_configured.session_id,
            thread_id,
            extra_config: None,
            forked_from_id: None,
            attached_thread: false,
            parent_thread_id: Some(parent_id),
            source: SessionSource::SubAgent(SubAgentSource::ThreadSpawn {
                parent_thread_id: parent_id,
                depth,
                agent_path: Some(path.clone()),
                agent_nickname: None,
                agent_role: None,
            }),
            thread_source: Some(ThreadSource::Subagent),
            originator: settings.originator,
            base_instructions: BaseInstructions {
                provenance: Some(BaseInstructionsProvenance::Model {
                    model: settings.model,
                }),
                ..Default::default()
            },
            dynamic_tools: Vec::new(),
            selected_capability_roots: Vec::new(),
            multi_agent_version: Some(
                parent
                    .multi_agent_version()
                    .filter(|version| version.uses_v2_runtime())
                    .unwrap_or(MultiAgentVersion::V2),
            ),
            history_mode: root.history_mode,
            history_base: None,
            last_inherited_turn_id: None,
            inherited_history_visibility: InheritedHistoryVisibility::Full,
            subagent_history_start_ordinal: None,
            initial_window_id: ContextWindowId::new_uuid_v7(),
            runtime_workspace_roots: None,
            metadata: ThreadPersistenceMetadata {
                cwd: Some(test.config.cwd.to_path_buf()),
                model_provider: root.model_provider,
                memory_mode: ThreadMemoryMode::Disabled,
            },
        })
        .await?;
    store
        .persist_thread(thread_id, PersistContext::Standard)
        .await?;
    store.shutdown_thread(thread_id).await?;
    if let Some(graph) = local_agent_graph_store_from_state_db(test.codex.state_db().as_ref()) {
        graph
            .upsert_thread_spawn_edge(parent_id, thread_id, ThreadSpawnEdgeStatus::Open)
            .await?;
    }
    let loaded = test
        .thread_manager
        .load_suspended_agent(&test.codex, thread_id)
        .await
        .context("load the worker below its parent")?;
    // The lookup also registers the root, which its workers need for messages and evidence.
    ensure!(
        test.codex.resolve_agent_reference(path.as_str()).await? == thread_id,
        "{path} must be in the root's agent tree"
    );
    Ok(Arc::clone(&loaded.thread))
}

/// Gives `worker` a task from its parent. An idle worker starts a turn with `start`.
pub async fn send_task(worker: &CodexThread, text: &str, start: TurnStartOptions) -> Result<()> {
    let recipient = worker
        .session_source()
        .get_agent_path()
        .context("the recipient must be a named worker")?;
    let author = recipient
        .as_str()
        .rsplit_once('/')
        .and_then(|(parent, _)| AgentPath::try_from(parent).ok())
        .context("a worker's path has a parent")?;
    let task = InterAgentCommunication::new(
        author,
        recipient,
        Vec::new(),
        text.to_owned(),
        /*trigger_turn*/ true,
    );
    worker
        .start_or_steer_turn(
            TurnInputRequest::new(TurnInput::InterAgentCommunication(task)).on_start(start),
        )
        .await?;
    Ok(())
}
