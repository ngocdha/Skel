//! Exercises read overlap, ordered identities, and revision-aware history on cold agent resumes.

use anyhow::Context;
use anyhow::Result;
use codex_core::TurnStartOptions;
use codex_core::config::Config;
use codex_features::Feature;
use codex_history::RolloutItem;
use codex_protocol::ThreadId;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::MultiAgentVersion;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_protocol::protocol::ThreadSettingsAppliedEvent;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::protocol::TurnEnvironmentRequests;
use codex_protocol::protocol::TurnEnvironmentSelection;
use codex_thread_store::AppendThreadItemsParams;
use codex_thread_store::ArchiveThreadParams;
use codex_thread_store::CreateThreadParams;
use codex_thread_store::DeleteThreadParams;
use codex_thread_store::ListThreadsParams;
use codex_thread_store::LoadThreadHistoryParams;
use codex_thread_store::PersistContext;
use codex_thread_store::ReadThreadByRolloutPathParams;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::ResumeThreadParams;
use codex_thread_store::StoredModelContext;
use codex_thread_store::StoredThread;
use codex_thread_store::StoredThreadHistory;
use codex_thread_store::ThreadPage;
use codex_thread_store::ThreadStore;
use codex_thread_store::ThreadStoreError;
use codex_thread_store::ThreadStoreFuture;
use codex_thread_store::ThreadStoreResult;
use codex_thread_store::UpdateThreadMetadataParams;
use core_test_support::responses::ev_completed;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::workers::add_worker;
use core_test_support::workers::send_task;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::time::timeout;

const LATE_EDIT: &str = "Durable edit after the child history snapshot";

struct GatedChildMetadataStore {
    inner: Arc<dyn ThreadStore>,
    gates: Mutex<HashMap<ThreadId, oneshot::Receiver<()>>>,
    failed_child: ThreadId,
    edited_child: ThreadId,
    started: mpsc::UnboundedSender<ThreadId>,
    completed: mpsc::UnboundedSender<ThreadId>,
}

macro_rules! delegate_store_methods {
    ($(fn $name:ident($param:ident: $params:ty) -> $result:ty;)*) => {
        $(fn $name(&self, $param: $params) -> ThreadStoreFuture<'_, $result> {
            self.inner.$name($param)
        })*
    };
}

impl ThreadStore for GatedChildMetadataStore {
    fn model_ids(&self) -> ThreadStoreResult<Arc<dyn codex_state::SessionModelIdStore>> {
        self.inner.model_ids()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn default_history_mode(&self) -> ThreadHistoryMode {
        self.inner.default_history_mode()
    }

    delegate_store_methods! {
        fn create_thread(params: CreateThreadParams) -> ();
        fn append_items(params: AppendThreadItemsParams) -> ();
        fn flush_thread(thread_id: ThreadId) -> ();
        fn shutdown_thread(thread_id: ThreadId) -> ();
        fn discard_thread(thread_id: ThreadId) -> ();
        fn read_thread_by_rollout_path(params: ReadThreadByRolloutPathParams) -> StoredThread;
        fn list_threads(params: ListThreadsParams) -> ThreadPage;
        fn update_thread_metadata(params: UpdateThreadMetadataParams) -> Option<StoredThread>;
        fn archive_thread(params: ArchiveThreadParams) -> ();
        fn unarchive_thread(params: ArchiveThreadParams) -> StoredThread;
        fn delete_thread(params: DeleteThreadParams) -> ();
    }

    fn load_history(
        &self,
        params: LoadThreadHistoryParams,
    ) -> ThreadStoreFuture<'_, StoredThreadHistory> {
        Box::pin(async move {
            if params.thread_id != self.failed_child {
                return self.inner.load_history(params).await;
            }
            // Emulate a store that exposes this saved child's header through load_history.
            let context = self.inner.load_latest_model_context(params).await?;
            Ok(StoredThreadHistory {
                thread_id: context.thread_id,
                items: context.items,
                revision: context.revision,
            })
        })
    }

    fn load_latest_model_context(
        &self,
        params: LoadThreadHistoryParams,
    ) -> ThreadStoreFuture<'_, StoredModelContext> {
        Box::pin(async move {
            let omit_header = params.thread_id == self.failed_child;
            let mut context = self.inner.load_latest_model_context(params).await?;
            if omit_header {
                context
                    .items
                    .retain(|item| !matches!(item, RolloutItem::SessionMeta(_)));
            }
            Ok(context)
        })
    }

    fn resume_thread(
        &self,
        params: ResumeThreadParams,
    ) -> ThreadStoreFuture<'_, Arc<Vec<RolloutItem>>> {
        Box::pin(async move {
            assert!(
                params.history_revision.is_some(),
                "core must forward the revision"
            );
            let supplied = params.history.as_ref().expect("preloaded history");
            let unchanged = self.inner.resume_thread(params.clone()).await?;
            assert!(Arc::ptr_eq(supplied, &unchanged));
            if params.thread_id != self.edited_child {
                return Ok(unchanged);
            }

            // Commit an edit after core preloads history, before its writer acquisition finishes.
            let edit: ResponseItem = serde_json::from_value(json!({
                "type": "message", "role": "user",
                "content": [{"type": "input_text", "text": LATE_EDIT}],
            }))
            .expect("late user message");
            self.inner
                .append_items(AppendThreadItemsParams {
                    thread_id: params.thread_id,
                    items: vec![RolloutItem::ResponseItem(edit.into())],
                })
                .await?;
            self.inner.shutdown_thread(params.thread_id).await?;
            let refreshed = self.inner.resume_thread(params).await?;
            assert!(!Arc::ptr_eq(&unchanged, &refreshed));
            Ok(refreshed)
        })
    }

    fn persist_thread(
        &self,
        thread_id: ThreadId,
        context: PersistContext,
    ) -> ThreadStoreFuture<'_, ()> {
        self.inner.persist_thread(thread_id, context)
    }

    fn read_thread(&self, params: ReadThreadParams) -> ThreadStoreFuture<'_, StoredThread> {
        Box::pin(async move {
            let thread_id = params.thread_id;
            let gate = self
                .gates
                .lock()
                .expect("child read gates")
                .remove(&thread_id);
            let Some(gate) = gate else {
                return self.inner.read_thread(params).await;
            };
            assert!(!params.include_history, "restoration only reads metadata");
            self.started.send(thread_id).expect("read started receiver");
            gate.await.expect("release child read");

            let result = if thread_id == self.failed_child {
                Err(ThreadStoreError::Internal {
                    message: "injected child metadata failure".to_owned(),
                })
            } else {
                self.inner.read_thread(params).await.map(|mut thread| {
                    // Only one child can register this path, exposing which result is applied first.
                    thread.agent_path = Some("/root/restored".to_owned());
                    thread
                })
            };
            self.completed
                .send(thread_id)
                .expect("read completed receiver");
            result
        })
    }
}

fn configure_multi_agent_v2(config: &mut Config) {
    for feature in [Feature::MultiAgentV2, Feature::Sqlite] {
        config.features.enable(feature).expect("enable feature");
    }
    // A V3 worker refuses to start without its native tools, unless a host replaces them.
    config.multi_agent_v2.disable_native_tools = true;
    config.multi_agent_v2.max_concurrent_threads_per_session = 4;
}

#[test_case::test_case(MultiAgentVersion::V2; "v2")]
#[test_case::test_case(MultiAgentVersion::V3; "v3")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cold_root_resume_overlaps_child_reads_and_applies_identities_in_graph_order(
    version: MultiAgentVersion,
) -> Result<()> {
    let server = start_mock_server().await;
    let initial = test_codex()
        .with_model_info_override("gpt-5.5", move |model| {
            model.multi_agent_version = Some(version)
        })
        .with_config(configure_multi_agent_v2)
        .build_with_auto_env(&server)
        .await?;
    let root = initial.session_configured.thread_id;

    mount_sse_once(&server, sse(vec![ev_completed("root")])).await;
    initial.submit_turn("start the work").await?;
    for name in ["alpha", "beta", "gamma"] {
        add_worker(&initial, &initial.codex, name).await?;
    }

    let subtree = initial
        .thread_manager
        .list_agent_subtree_thread_ids(root)
        .await?;
    let [listed_root, first, failed, last] = subtree.as_slice() else {
        anyhow::bail!("expected a root and three durable children: {subtree:?}");
    };
    let [first, failed, last] = [*first, *failed, *last];
    assert_eq!(*listed_root, root);
    let mut ordered_children = vec![first, failed, last];
    ordered_children.sort_by_key(ToString::to_string);
    assert_eq!(ordered_children, vec![first, failed, last]);
    for child_id in [first, failed, last] {
        let child = initial.thread_manager.get_thread(child_id).await?;
        child.flush_rollout().await?;
        child.shutdown_and_wait().await?;
    }
    initial.codex.flush_rollout().await?;

    let (started_tx, mut started) = mpsc::unbounded_channel();
    let (completed_tx, mut completed) = mpsc::unbounded_channel();
    let (first_release, first_gate) = oneshot::channel();
    let (failed_release, failed_gate) = oneshot::channel();
    let (last_release, last_gate) = oneshot::channel();
    let store = Arc::new(GatedChildMetadataStore {
        inner: Arc::clone(&initial.thread_store),
        gates: Mutex::new(HashMap::from([
            (first, first_gate),
            (failed, failed_gate),
            (last, last_gate),
        ])),
        failed_child: failed,
        edited_child: first,
        started: started_tx,
        completed: completed_tx,
    });
    let params = LoadThreadHistoryParams {
        thread_id: failed,
        include_archived: false,
    };
    let meta = store.read_session_meta(params).await?;
    assert_eq!((meta.id, meta.session_id), (failed, root.into()));
    let mut resume_builder = test_codex()
        .with_thread_store(store)
        .with_config(configure_multi_agent_v2);

    let (resumed, ()) = tokio::try_join!(resume_builder.restart(&server, &initial), async {
        timeout(Duration::from_secs(10), async {
            // Releasing nothing until all reads start makes a serial implementation fail.
            let mut reads = Vec::new();
            for _ in 0..3 {
                reads.push(started.recv().await.context("child read started")?);
            }
            reads.sort_by_key(ToString::to_string);
            assert_eq!(reads, ordered_children);

            last_release.send(()).expect("release last child");
            assert_eq!(completed.recv().await, Some(last));
            failed_release.send(()).expect("release failed child");
            assert_eq!(completed.recv().await, Some(failed));
            first_release.send(()).expect("release first child");
            assert_eq!(completed.recv().await, Some(first));
            Ok::<(), anyhow::Error>(())
        })
        .await
        .context("child metadata reads should overlap")?
    })?;

    assert_eq!(resumed.codex.multi_agent_version(), Some(version));
    assert_eq!(resumed.thread_manager.list_thread_ids().await, vec![root]);
    for child_id in [last, failed] {
        assert!(matches!(
            resumed.thread_manager.ensure_multi_agent_v2_child_loaded(child_id).await,
            Err(error) if matches!(error.details(), CodexErrorDetails::ThreadNotFound(id) if *id == child_id)
        ));
    }
    resumed
        .thread_manager
        .ensure_multi_agent_v2_child_loaded(first)
        .await?;
    let first_child = resumed.thread_manager.get_thread(first).await?;
    assert_eq!(first_child.multi_agent_version(), Some(version));
    assert!(resumed.thread_manager.get_thread(last).await.is_err());
    assert!(resumed.thread_manager.get_thread(failed).await.is_err());

    let followup =
        mount_sse_once(&server, sse(vec![ev_completed("restored-child-followup")])).await;
    send_task(
        &first_child,
        "continue after resume",
        TurnStartOptions::default(),
    )
    .await?;
    wait_for_event(first_child.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert!(followup.single_request().body_contains_text(LATE_EDIT));
    Ok(())
}

/// A worker's saved environment grant still limits it after its runtime is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resumed_worker_keeps_its_saved_environment_limit() -> Result<()> {
    let server = start_mock_server().await;
    let test = test_codex()
        .with_config(configure_multi_agent_v2)
        .build_with_auto_env(&server)
        .await?;
    let worker = add_worker(&test, &test.codex, "worker").await?;
    let worker_id = worker.startup_metadata().thread_id;
    let environments = worker.environment_selections().await;
    assert!(!environments.is_empty());
    let mut thread_settings = worker.thread_settings_snapshot().await;
    assert_eq!(thread_settings.spawn_environment_ids, None);
    // Save the settings that a worker has when its parent grants it no environment.
    thread_settings.spawn_environment_ids = Some(Vec::new());
    let granted = EventMsg::ThreadSettingsApplied(ThreadSettingsAppliedEvent {
        thread_id: Some(worker_id),
        thread_settings,
    });
    test.thread_store
        .append_items(AppendThreadItemsParams {
            thread_id: worker_id,
            items: vec![RolloutItem::EventMsg(granted)],
        })
        .await?;
    worker.shutdown_and_wait().await?;
    test.thread_manager.remove_thread(&worker_id).await;

    let worker = test
        .thread_manager
        .load_suspended_agent(&test.codex, worker_id)
        .await?;
    let worker = &worker.thread;
    assert_eq!(worker.environment_selections().await, Vec::new());
    assert_eq!(
        worker
            .thread_settings_snapshot()
            .await
            .spawn_environment_ids,
        Some(Vec::new())
    );
    let error = worker
        .update_thread_settings(ThreadSettingsOverrides {
            environments: Some(TurnEnvironmentRequests::new(
                test.config.cwd.clone(),
                environments
                    .into_iter()
                    .map(TurnEnvironmentSelection::into_request)
                    .collect(),
            )),
            ..Default::default()
        })
        .await
        .expect_err("the worker cannot attach an environment outside its grant");
    assert!(
        error.to_string().contains("environments granted at spawn"),
        "{error}"
    );
    Ok(())
}
