use anyhow::Context;
use anyhow::Result;
use codex_core::AgentTreeShutdownFailure;
use codex_core::AgentTreeShutdownFailureReason;
use codex_core::ThreadEvictionOutcome;
use codex_core::TurnInputRequest;
use codex_core::TurnStartOptions;
use codex_core::windows_sandbox::WindowsSandboxLevelExt;
use codex_exec_server::CreateDirectoryOptions;
use codex_extension_api::ExtensionRegistryBuilder;
use codex_features::Feature;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::PermissionProfileSnapshot;
use codex_protocol::protocol::EnvironmentConfig;
use codex_protocol::protocol::EnvironmentConfigState;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::protocol::TurnEnvironmentRequests;
use codex_protocol::protocol::TurnEnvironmentSelection;
use codex_protocol::user_input::UserInput;
use core_test_support::ThreadIdle;
use core_test_support::apps_test_server::AppsTestServer;
use core_test_support::responses::ResponseMock;
use core_test_support::responses::ev_assistant_message;
use core_test_support::responses::ev_completed;
use core_test_support::responses::mount_sse_once;
use core_test_support::responses::sse;
use core_test_support::responses::start_mock_server;
use core_test_support::skip_if_no_network;
use core_test_support::submit_thread_settings;
use core_test_support::test_codex::test_codex;
use core_test_support::wait_for_event;
use core_test_support::wait_for_event_match;
use core_test_support::workers::add_worker;
use core_test_support::workers::send_task;
use futures::FutureExt;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use test_case::test_case;
use tokio::net::TcpListener;

#[tokio::test]
#[tracing_test::traced_test]
async fn child_turn_start_preserves_root_attribution() -> Result<()> {
    let server = start_mock_server().await;
    let answer = |id: &str, text: &str| {
        let mut answer = ev_assistant_message(id, text);
        answer["item"]["phase"] = json!("final_answer");
        sse(vec![answer, ev_completed(id)])
    };
    mount_sse_once(&server, answer("msg-root", "work delegated")).await;
    let worker_requests = mount_sse_once(&server, answer("msg-worker", "worker completed")).await;
    let test = test_codex()
        .with_model("gpt-5.6-sol")
        .with_config(|config| {
            config.otel.log_agent_responses = true;
            config.otel.exporter = codex_config::types::OtelExporterKind::OtlpGrpc {
                endpoint: "http://127.0.0.1:1".into(),
                headers: Default::default(),
                tls: None,
            };
            config.features.enable(Feature::MultiAgentV2).unwrap();
        })
        .build_with_auto_env(&server)
        .await?;
    let worker = add_worker(&test, &test.codex, "first").await?;
    test.codex
        .start_or_steer_turn(TurnInputRequest::user_input(vec![UserInput::Text {
            text: "delegate the first task".to_owned(),
            text_elements: Vec::new(),
        }]))
        .await?;
    let root_turn = wait_for_event_match(&test.codex, |event| match event {
        EventMsg::TurnComplete(event) => Some(event.turn_id.clone()),
        _ => None,
    })
    .await;
    send_task(
        &worker,
        "finish the first task",
        TurnStartOptions {
            parent_turn_id: Some(root_turn.clone()),
            root_turn_id: Some(root_turn),
            ..Default::default()
        },
    )
    .await?;
    wait_for_event(&worker, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    let mut starts = Vec::new();
    for thread in [&test.codex, &worker] {
        let thread_id = thread.startup_metadata().thread_id;
        thread.flush_rollout().await?;
        let history = test
            .thread_store
            .load_latest_model_context(codex_thread_store::LoadThreadHistoryParams {
                thread_id,
                include_archived: false,
            })
            .await?;
        for item in history.items {
            if let codex_history::RolloutItem::EventMsg {
                event: EventMsg::TurnStarted(event),
                ..
            } = item
            {
                starts.push((thread_id, event));
            }
        }
    }
    worker_requests.single_request();
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0].1.turn_id, starts[1].1.turn_id);
    let root_turn_id = &starts
        .iter()
        .find(|(id, _)| *id == test.session_configured.thread_id)
        .expect("root turn")
        .1
        .turn_id;
    assert!(
        starts
            .iter()
            .all(|(_, event)| { event.root_turn_id.as_ref() == Some(root_turn_id) })
    );
    logs_assert(|lines: &[&str]| {
        let logs: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("codex.agent_response"))
            .collect();
        assert_eq!(logs.len(), 2);
        for (id, turn) in &starts {
            let line = logs
                .iter()
                .find(|line| line.contains(&format!(" conversation.id={id}")))
                .expect("response log");
            let (agent, item, text) = if *id == test.session_configured.thread_id {
                ("main", "msg-root", "work delegated")
            } else {
                assert!(line.contains(&format!(
                    " parent.conversation.id=\"{}\"",
                    test.session_configured.thread_id
                )));
                assert!(line.contains(&format!(" parent.turn.id={root_turn_id:?}")));
                assert!(line.contains(" initiating.agent.path=\"/root\""));
                ("subagent", "msg-worker", "worker completed")
            };
            for field in [
                format!(" agent.type={agent:?}"),
                format!(" turn.id={:?}", turn.turn_id),
                format!(" root.turn.id={root_turn_id:?}"),
                format!(" item.id={item:?}"),
                format!(" response={text:?}"),
            ] {
                assert!(line.contains(&field), "missing {field}: {line}");
            }
        }
        Ok(())
    });
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OwnerChange {
    Workspace,
    NarrowsPermissions,
    PreservesStricterChild,
    RevokesWorkspaceRoot,
    PendingConfiguration,
}

#[test_case(OwnerChange::Workspace; "owner retains child workspace")]
#[test_case(OwnerChange::NarrowsPermissions; "owner narrows cached permissions")]
#[test_case(OwnerChange::PreservesStricterChild; "owner preserves stricter child")]
#[test_case(OwnerChange::RevokesWorkspaceRoot; "owner revokes cached workspace root")]
#[test_case(OwnerChange::PendingConfiguration; "owner pending configuration blocks cached authority")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn v2_residency_reload_preserves_inherited_environment_and_tools(
    change: OwnerChange,
) -> Result<()> {
    const FOLLOWUP_TASK: &str = "continue work in the original environment";

    let server = start_mock_server().await;
    let mut extensions = ExtensionRegistryBuilder::new();
    extensions.thread_lifecycle_contributor(Arc::new(ThreadIdle));
    let mut builder = test_codex()
        .with_model("gpt-5.6-sol")
        .with_extensions(Arc::new(extensions.build()))
        .with_exec_server_url("none")
        .with_config(move |config| {
            for feature in [Feature::MultiAgentV2, Feature::SubagentThreadEnvironments] {
                config
                    .features
                    .enable(feature)
                    .expect("test config should allow feature update");
            }
            if change == OwnerChange::Workspace {
                config
                    .features
                    .enable(Feature::DeferredExecutor)
                    .expect("enable deferred executor");
            }
            config.multi_agent_v2.max_concurrent_threads_per_session = 2;
            config
                .permissions
                .set_permission_profile(PermissionProfile::workspace_write())
                .expect("thread permissions should allow workspace writes");
        });
    let test = builder.build_with_remote_and_local_env(&server).await?;
    let mut child_environment = test.executor_environment().selection().clone();
    let (child_permissions, parent_permissions) = match change {
        OwnerChange::Workspace => (
            PermissionProfile::read_only(),
            PermissionProfile::workspace_write(),
        ),
        OwnerChange::NarrowsPermissions => {
            (PermissionProfile::Disabled, PermissionProfile::read_only())
        }
        OwnerChange::PreservesStricterChild => {
            (PermissionProfile::read_only(), PermissionProfile::Disabled)
        }
        OwnerChange::RevokesWorkspaceRoot | OwnerChange::PendingConfiguration => (
            PermissionProfile::workspace_write(),
            PermissionProfile::workspace_write(),
        ),
    };
    if change == OwnerChange::RevokesWorkspaceRoot {
        child_environment.cwd = test.workspace_path_uri("retained")?;
        child_environment.workspace_roots = vec![
            child_environment.cwd.clone(),
            test.workspace_path_uri("revoked")?,
        ];
        for root in &child_environment.workspace_roots {
            test.fs()
                .create_directory(
                    root,
                    CreateDirectoryOptions {
                        recursive: true,
                        follow_symlinks: true,
                    },
                    /*sandbox*/ None,
                )
                .await?;
        }
    } else {
        let mut owner_workspace_roots = child_environment.workspace_roots.clone();
        let owner_workspace_root = test.workspace_path_uri("owner-only-root")?;
        test.fs()
            .create_directory(
                &owner_workspace_root,
                CreateDirectoryOptions {
                    recursive: true,
                    follow_symlinks: true,
                },
                /*sandbox*/ None,
            )
            .await?;
        owner_workspace_roots.push(owner_workspace_root);
        child_environment.config = EnvironmentConfigState::Ready(EnvironmentConfig {
            environment_hooks: Default::default(),
            allow_login_shell: test.config.permissions.allow_login_shell,
            workspace_roots: owner_workspace_roots,
            permission_profile: PermissionProfileSnapshot::legacy(child_permissions),
            shell_environment_policy: Default::default(),
            windows_sandbox_level: WindowsSandboxLevel::from_config(&test.config),
            windows_sandbox_type: test.config.permissions.windows_sandbox_type,
            use_legacy_landlock: test.config.features.use_legacy_landlock(),
            exec_policy: None,
            plugins: Default::default(),
            mcp_policy: None,
            network_policy: None,
            selected_capability_roots: Vec::new(),
        });
    }
    if let Some(exec_server_url) = test.executor_environment().exec_server_url() {
        test.thread_manager
            .environment_manager()
            .upsert_environment(
                child_environment.environment_id.clone(),
                exec_server_url.to_string(),
                /*connect_timeout*/ None,
            )?;
    }
    let deferred_executor = if change == OwnerChange::Workspace {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        child_environment.environment_id = "deferred-child".to_string();
        test.thread_manager
            .environment_manager()
            .upsert_environment(
                child_environment.environment_id.clone(),
                format!("ws://{}", listener.local_addr()?),
                /*connect_timeout*/ None,
            )?;
        let (attach, connection) = tokio::sync::oneshot::channel();
        let (shutdown, stop) = tokio::sync::oneshot::channel();
        let executor = tokio::spawn(super::remote_env::serve_environment_with_agents_md(
            listener, "", connection, stop,
        ));
        Some((attach, shutdown, executor))
    } else {
        None
    };

    let set_environment = async |environment: &TurnEnvironmentSelection| {
        submit_thread_settings(
            &test.codex,
            ThreadSettingsOverrides {
                environments: Some(TurnEnvironmentRequests::new(
                    test.config.cwd.clone(),
                    vec![environment.clone().into_request()],
                )),
                ..Default::default()
            },
        )
        .await
    };
    set_environment(&child_environment).await?;
    let first_thread = add_worker(&test, &test.codex, "first").await?;
    let first_thread_id = first_thread.startup_metadata().thread_id;
    mount_sse_once(&server, sse(vec![ev_completed("first-task")])).await;
    send_task(
        &first_thread,
        "first worker task",
        TurnStartOptions::default(),
    )
    .await?;
    wait_for_event(first_thread.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    ThreadIdle::wait(&first_thread).await;
    let evicted_thread = Arc::downgrade(&first_thread);
    assert_eq!(
        test.thread_manager
            .try_evict_v2_thread(first_thread)
            .await?,
        ThreadEvictionOutcome::Evicted
    );
    assert!(
        test.thread_manager
            .get_thread(first_thread_id)
            .await
            .is_err()
    );
    assert!(
        evicted_thread.upgrade().is_none(),
        "evicted child must be dropped"
    );

    let mut parent_environment = child_environment.clone();
    if change == OwnerChange::Workspace {
        parent_environment.cwd = test.workspace_path_uri("owner-only-root")?;
    }
    if change == OwnerChange::RevokesWorkspaceRoot {
        parent_environment.workspace_roots.truncate(1);
    } else if change == OwnerChange::PendingConfiguration {
        parent_environment.config = EnvironmentConfigState::Pending;
    } else {
        let EnvironmentConfigState::Ready(parent_config) = &mut parent_environment.config else {
            unreachable!("child environment config should be ready");
        };
        parent_config.permission_profile = PermissionProfileSnapshot::legacy(parent_permissions);
    }
    // Complete startup only after eviction has captured the child as Starting.
    let deferred_executor = deferred_executor.map(|(attach, shutdown, executor)| {
        attach.send(()).expect("release executor startup");
        (shutdown, executor)
    });
    set_environment(&parent_environment).await?;
    assert_eq!(
        test.codex.config_snapshot().await.environments.environments,
        vec![parent_environment]
    );
    // Resume is nonblocking: retry while the released executor finishes startup.
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let result = test
                .thread_manager
                .ensure_multi_agent_v2_child_loaded(first_thread_id)
                .await;
            if change != OwnerChange::Workspace
                || !result.as_ref().is_err_and(|err| {
                    err.to_string()
                        .contains("has no matching ready environment binding")
                })
            {
                break result;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("child should resume after deferred startup completes")?;
    let expected_error = match change {
        OwnerChange::RevokesWorkspaceRoot | OwnerChange::PendingConfiguration => {
            Some("has no matching ready environment binding")
        }
        OwnerChange::NarrowsPermissions | OwnerChange::PreservesStricterChild
            if test.executor_environment().environment().is_remote() =>
        {
            Some("permissions changed on a remote executor")
        }
        OwnerChange::Workspace
        | OwnerChange::NarrowsPermissions
        | OwnerChange::PreservesStricterChild => None,
    };
    if let Some(expected_error) = expected_error {
        let error = result.expect_err("reload must reject stale owner authority");
        assert!(
            error.to_string().contains(expected_error),
            "unexpected reload error: {error}"
        );
        assert!(
            test.thread_manager
                .get_thread(first_thread_id)
                .await
                .is_err()
        );
        return Ok(());
    }
    result?;
    let EnvironmentConfigState::Ready(child_config) = &mut child_environment.config else {
        unreachable!("successfully reloaded child environment config should be ready");
    };
    child_config.permission_profile =
        PermissionProfileSnapshot::legacy(PermissionProfile::read_only());

    let reloaded_worker_request =
        mount_sse_once(&server, sse(vec![ev_completed("follow-up-task")])).await;
    let reloaded_worker = test.thread_manager.get_thread(first_thread_id).await?;
    send_task(&reloaded_worker, FOLLOWUP_TASK, TurnStartOptions::default()).await?;
    wait_for_event(reloaded_worker.as_ref(), |event| {
        matches!(event, EventMsg::TurnComplete(_))
    })
    .await;
    assert_eq!(
        reloaded_worker
            .config_snapshot()
            .await
            .environments
            .environments,
        vec![child_environment]
    );
    assert_eq!(
        reloaded_worker.config_snapshot().await.permission_profile,
        PermissionProfile::read_only()
    );

    let worker_tools = |response_mock: &ResponseMock| {
        response_mock
            .requests()
            .into_iter()
            .find_map(|request| {
                let body = request.body_json();
                if body["client_metadata"]["thread_id"] != json!(first_thread_id) {
                    return None;
                }
                body.get("tools")
                    .or_else(|| {
                        body["input"]
                            .as_array()?
                            .iter()
                            .find(|item| item["type"] == "additional_tools")?
                            .get("tools")
                    })
                    .cloned()
            })
            .expect("expected a model request for the original worker")
    };
    let reloaded_tools = worker_tools(&reloaded_worker_request);
    assert!(reloaded_tools.to_string().contains("### `exec_command`"));
    if let Some((shutdown, executor)) = deferred_executor {
        shutdown.send(()).expect("stop executor fixture");
        executor.await?;
    }

    Ok(())
}

/// Tree shutdown waits for all admitted members, even after registry removal, without crossing
/// into another root's tree.
#[tokio::test]
async fn tree_shutdown_waits_for_children_without_affecting_other_roots() -> Result<()> {
    use codex_core::StartThreadOptions;
    use codex_protocol::error::CodexErrorDetails;
    use codex_protocol::protocol::InternalSessionSource;
    use codex_protocol::protocol::SessionSource;

    let server = start_mock_server().await;
    let test = test_codex()
        .with_model("gpt-5.6-sol")
        .with_config(|config| {
            config.features.enable(Feature::MultiAgentV2).unwrap();
        })
        .build_with_auto_env(&server)
        .await?;
    let root_id = test.session_configured.thread_id;
    let worker = add_worker(&test, &test.codex, "worker").await?;
    let worker_id = worker.startup_metadata().thread_id;
    mount_sse_once(&server, sse(vec![ev_completed("worker-done")])).await;
    send_task(&worker, "Finish the task.", TurnStartOptions::default()).await?;
    wait_for_event(&worker, |event| matches!(event, EventMsg::TurnComplete(_))).await;
    let internal = test
        .thread_manager
        .spawn_internal_session(
            root_id,
            StartThreadOptions {
                session_source: Some(SessionSource::Internal(InternalSessionSource::Guardian)),
                ..StartThreadOptions::new(test.config.clone())
            },
        )
        .await?;
    let other = test
        .thread_manager
        .start_thread(StartThreadOptions::new(test.config.clone()))
        .await?;

    assert!(test.codex.wait_until_terminated().now_or_never().is_none());
    let shutdown = test
        .thread_manager
        .request_agent_tree_shutdown(worker_id)
        .await?;
    // A live child can leave the registry before its owner finishes teardown.
    test.thread_manager.remove_thread(&worker_id).await;
    let error = match test
        .thread_manager
        .spawn_internal_session(
            root_id,
            StartThreadOptions {
                session_source: Some(SessionSource::Internal(InternalSessionSource::Guardian)),
                ..StartThreadOptions::new(test.config.clone())
            },
        )
        .await
    {
        Ok(_) => panic!("agent-tree shutdown should reject a new internal session"),
        Err(error) => error,
    };
    assert!(matches!(
        error.details(),
        CodexErrorDetails::InvalidRequest(_)
    ));
    tokio::time::timeout(Duration::from_secs(/*secs*/ 10), shutdown.wait_detailed())
        .await?
        .expect("tree shutdown should succeed");
    // Legacy waiters observe the same successful completion after a detailed wait.
    shutdown.wait().await?;
    assert!(test.codex.wait_until_terminated().now_or_never().is_some());
    assert!(worker.wait_until_terminated().now_or_never().is_some());
    assert!(
        internal
            .thread
            .wait_until_terminated()
            .now_or_never()
            .is_some()
    );
    assert!(
        other
            .thread
            .wait_until_terminated()
            .now_or_never()
            .is_none()
    );
    // A root that has never used collaboration can also receive the signal.
    let other_shutdown = test
        .thread_manager
        .request_agent_tree_shutdown(other.thread_id)
        .await?;
    tokio::time::timeout(Duration::from_secs(/*secs*/ 10), other_shutdown.wait()).await??;
    assert!(
        other
            .thread
            .wait_until_terminated()
            .now_or_never()
            .is_some()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tree_shutdown_cancels_admitted_session_startup() -> Result<()> {
    use codex_core::StartThreadOptions;
    use codex_protocol::error::CodexErrorDetails;
    use codex_protocol::protocol::InternalSessionSource;
    use codex_protocol::protocol::SessionSource;

    skip_if_no_network!(Ok(()));

    let server = start_mock_server().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let root_id = test.session_configured.thread_id;
    let mcp_server = start_mock_server().await;
    let (http_server, control) = AppsTestServer::mount_with_startup_control(&mcp_server).await?;
    let release = control.hold_next_successful_initialize();
    let mut config = test.config.clone();
    let mut servers = config.mcp_servers.get().clone();
    servers.insert(
        "stalled".to_owned(),
        serde_json::from_value(json!({
            "url": format!("{}/api/codex/ps/mcp", http_server.chatgpt_base_url),
            "http_headers": { "Authorization": "Bearer synthetic-test-token" },
            "required": true,
            "startup_timeout_sec": 120,
        }))?,
    );
    config.mcp_servers.set(servers)?;
    let mut start = Box::pin(test.thread_manager.spawn_internal_session(
        root_id,
        StartThreadOptions {
            session_source: Some(SessionSource::Internal(InternalSessionSource::Guardian)),
            ..StartThreadOptions::new(config)
        },
    ));

    tokio::select! {
        _ = &mut start => panic!("startup must wait for the required MCP server"),
        result = tokio::time::timeout(Duration::from_secs(10), async {
            while control.initialize_attempts() == 0 {
                tokio::task::yield_now().await;
            }
        }) => result.context("required MCP initialization did not begin")?,
    }
    let shutdown = test
        .thread_manager
        .request_agent_tree_shutdown(root_id)
        .await?;
    let (start_result, shutdown_result) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(&mut start, shutdown.wait())
    })
    .await
    .context("tree shutdown must cancel admitted startup")?;
    shutdown_result?;
    let error = match start_result {
        Ok(_) => panic!("cancelled internal session startup must not succeed"),
        Err(error) => error,
    };
    assert!(matches!(error.details(), CodexErrorDetails::TurnAborted));
    drop(release);
    test.codex.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test]
async fn tree_shutdown_reports_persistence_writer_failure() -> Result<()> {
    let server = start_mock_server().await;
    let test = test_codex().build_with_auto_env(&server).await?;
    let root_id = test.session_configured.thread_id;

    // Close the real local writer first so Core's shutdown observes a writer failure.
    test.thread_store.shutdown_thread(root_id).await?;
    let shutdown = test
        .thread_manager
        .request_agent_tree_shutdown(root_id)
        .await?;
    let report = tokio::time::timeout(Duration::from_secs(/*secs*/ 10), shutdown.wait_detailed())
        .await?
        .expect_err("shutdown should report the failed persistence writer");

    assert_eq!(
        report.failures,
        vec![AgentTreeShutdownFailure {
            operation: "session_shutdown",
            thread_id: Some(root_id),
            reason: AgentTreeShutdownFailureReason::OperationFailed {
                phase: "close_persistence",
                error_kind: "thread_store_not_found",
            },
        }]
    );
    assert_eq!(report.omitted_failures, 0);
    assert_eq!(
        shutdown
            .wait_detailed()
            .await
            .expect_err("failure persists"),
        report
    );
    shutdown
        .wait()
        .await
        .expect_err("legacy wait must still report the failure");
    Ok(())
}
