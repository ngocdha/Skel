use super::*;
use crate::sandboxing::ExecOptions;
use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;
use crate::unified_exec::clamp_yield_time;
use crate::unified_exec::process_tests::Cleanup;
use crate::unified_exec::process_tests::remote_process_with_cleanup;
use codex_exec_server::ExecOutputStream;
use codex_network_proxy::ManagedNetworkSandboxContext;
use codex_network_proxy::NetworkProxyConfig;
use codex_network_proxy::RemoteNetworkProxyConfig;
use codex_network_proxy::RemoteNetworkProxyLaunchConfig;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::sandbox::SandboxOverride;
use codex_sandboxing::SandboxExecRequest;
use codex_sandboxing::SandboxType;
use core_test_support::assert_regex_match;
use pretty_assertions::assert_eq;
use tokio::sync::Notify;
use tokio::time::Duration;
use tokio::time::Instant;

#[test]
fn unified_exec_env_injects_defaults() {
    let env = apply_unified_exec_env(HashMap::new());
    let expected = HashMap::from([
        ("NO_COLOR".to_string(), "1".to_string()),
        ("TERM".to_string(), "dumb".to_string()),
        ("LANG".to_string(), "C.UTF-8".to_string()),
        ("LC_CTYPE".to_string(), "C.UTF-8".to_string()),
        ("LC_ALL".to_string(), "C.UTF-8".to_string()),
        ("COLORTERM".to_string(), String::new()),
        ("PAGER".to_string(), "cat".to_string()),
        ("GIT_PAGER".to_string(), "cat".to_string()),
        ("GH_PAGER".to_string(), "cat".to_string()),
        ("CODEX_CI".to_string(), "1".to_string()),
    ]);

    assert_eq!(env, expected);
}

#[test]
fn unified_exec_env_overrides_existing_values() {
    let mut base = HashMap::new();
    base.insert("NO_COLOR".to_string(), "0".to_string());
    base.insert("PATH".to_string(), "/usr/bin".to_string());

    let env = apply_unified_exec_env(base);

    assert_eq!(env.get("NO_COLOR"), Some(&"1".to_string()));
    assert_eq!(env.get("PATH"), Some(&"/usr/bin".to_string()));
}

#[tokio::test]
async fn deterministic_process_ids_are_not_reused_after_release() {
    let manager = UnifiedExecProcessManager::default();
    let first = manager.reserve_process_id().await.id;
    let second = manager.reserve_process_id().await.id;

    assert_eq!((first, second), (1000, 1001));
}

#[tokio::test]
async fn deterministic_process_ids_are_not_reused_after_removal() {
    let (context, terminal, _cleanup) =
        remote_terminal(codex_exec_server::WriteStatus::Accepted, /*tty*/ true).await;
    let manager = &context.session.services.unified_exec_manager;
    let first = terminal.process_id;
    assert!(
        manager
            .process_store
            .lock()
            .await
            .try_reserve(first)
            .is_none()
    );
    manager.release_process(first, &terminal.process).await;
    let second = manager.reserve_process_id().await.id;

    assert_eq!((first, second), (1000, 1001));
}

#[test]
fn env_overlay_for_exec_server_keeps_runtime_changes_only() {
    let local_policy_env = HashMap::from([
        ("HOME".to_string(), "/client-home".to_string()),
        ("PATH".to_string(), "/client-path".to_string()),
        ("SHELL_SET".to_string(), "policy".to_string()),
        (
            CODEX_VERSION_ENV_VAR.to_string(),
            "client-version".to_string(),
        ),
        (
            CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
            "current-profile".to_string(),
        ),
        (
            codex_apply_patch::CODEX_APPLY_PATCH_PRESERVE_LINE_ENDINGS_ENV_VAR.to_string(),
            "1".to_string(),
        ),
    ]);
    let request_env = HashMap::from([
        ("HOME".to_string(), "/client-home".to_string()),
        ("PATH".to_string(), "/sandbox-path".to_string()),
        ("OpenAI_Federation_Rule_Id".to_string(), "rule".to_string()),
        ("SHELL_SET".to_string(), "policy".to_string()),
        ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
        (
            CODEX_VERSION_ENV_VAR.to_string(),
            "client-version".to_string(),
        ),
        (
            CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
            "current-profile".to_string(),
        ),
        (
            codex_apply_patch::CODEX_APPLY_PATCH_PRESERVE_LINE_ENDINGS_ENV_VAR.to_string(),
            "1".to_string(),
        ),
        (
            "CODEX_SANDBOX_NETWORK_DISABLED".to_string(),
            "1".to_string(),
        ),
    ]);

    assert_eq!(
        env_overlay_for_exec_server(&request_env, &local_policy_env),
        HashMap::from([
            ("PATH".to_string(), "/sandbox-path".to_string()),
            ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
            (
                CODEX_VERSION_ENV_VAR.to_string(),
                "client-version".to_string()
            ),
            (
                CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
                "current-profile".to_string(),
            ),
            (
                codex_apply_patch::CODEX_APPLY_PATCH_PRESERVE_LINE_ENDINGS_ENV_VAR.to_string(),
                "1".to_string(),
            ),
            (
                "CODEX_SANDBOX_NETWORK_DISABLED".to_string(),
                "1".to_string()
            ),
        ])
    );
}

#[test]
fn exec_env_policy_excludes_non_inheritable_and_runtime_variables() {
    let policy = ShellEnvironmentPolicy {
        r#set: HashMap::from([
            ("codex_version".to_string(), "stale-version".to_string()),
            (
                "codex_permission_profile".to_string(),
                "stale-profile".to_string(),
            ),
            (
                "openai_identity_token_file".to_string(),
                "/run/identity-token".to_string(),
            ),
            (
                "codex_apply_patch_preserve_line_endings".to_string(),
                "1".to_string(),
            ),
            (
                "codex_plugin_metrics_output".to_string(),
                "/stale/sidecar".to_string(),
            ),
            ("KEEP".to_string(), "value".to_string()),
        ]),
        ..Default::default()
    };

    assert_eq!(
        exec_env_policy_from_shell_policy(&policy),
        codex_exec_server::ExecEnvPolicy {
            inherit: policy.inherit,
            ignore_default_excludes: policy.ignore_default_excludes,
            exclude: vec![
                CODEX_PERMISSION_PROFILE_ENV_VAR.to_string(),
                CODEX_VERSION_ENV_VAR.to_string(),
                codex_apply_patch::CODEX_APPLY_PATCH_PRESERVE_LINE_ENDINGS_ENV_VAR.to_string(),
                PLUGIN_METRICS_OUTPUT_ENV_VAR.to_string(),
            ],
            r#set: HashMap::from([("KEEP".to_string(), "value".to_string())]),
            include_only: Vec::new(),
        }
    );
}

#[tokio::test]
async fn exec_server_params_use_path_uri_and_env_policy_overlay_contract() {
    let policy_cwd = PathUri::parse("file:///workspace").expect("policy cwd");
    let command_cwd = PathUri::parse("file:///workspace/subdir").expect("command cwd");
    let permission_profile = codex_protocol::models::PermissionProfile::Disabled;
    let managed_network = ManagedNetworkSandboxContext {
        loopback_ports: vec![43123],
        allow_local_binding: false,
        transparent_tcp: true,
        ..Default::default()
    };
    let launch = SandboxExecRequest {
        command: vec!["bash".to_string(), "-lc".to_string(), "true".to_string()],
        native_program: None,
        attached_fds: Vec::new(),
        cwd: command_cwd.clone(),
        sandbox_policy_cwd: policy_cwd.clone(),
        env: HashMap::from([
            ("HOME".to_string(), "/client-home".to_string()),
            ("PATH".to_string(), "/sandbox-path".to_string()),
            ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
            (
                "HTTP_PROXY".to_string(),
                "http://127.0.0.1:43123".to_string(),
            ),
            ("CODEX_NETWORK_PROXY_ACTIVE".to_string(), "1".to_string()),
            (
                "SSL_CERT_FILE".to_string(),
                "/client/custom-ca.pem".to_string(),
            ),
        ]),
        network: None,
        network_environment_id: None,
        sandbox: SandboxType::None,
        sandbox_override: SandboxOverride::NoOverride,
        windows_sandbox_level: WindowsSandboxLevel::Disabled,
        permission_profile: permission_profile.clone(),
        arg0: None,
    };
    let mut request = ExecRequest::from_sandbox_exec_request(
        launch,
        ExecOptions {
            expiration: crate::exec::ExecExpiration::DefaultTimeout,
            capture_policy: crate::exec::ExecCapturePolicy::ShellTool,
        },
        &[],
    )
    .await
    .expect("exec request");
    request.exec_server_env_config = Some(ExecServerEnvConfig {
        policy: codex_exec_server::ExecEnvPolicy {
            inherit: codex_protocol::config_types::ShellEnvironmentPolicyInherit::Core,
            ignore_default_excludes: false,
            exclude: Vec::new(),
            r#set: HashMap::new(),
            include_only: Vec::new(),
        },
        local_policy_env: HashMap::from([
            ("HOME".to_string(), "/client-home".to_string()),
            ("PATH".to_string(), "/client-path".to_string()),
            (
                "HTTP_PROXY".to_string(),
                "http://127.0.0.1:43123".to_string(),
            ),
            ("CODEX_NETWORK_PROXY_ACTIVE".to_string(), "1".to_string()),
            (
                "SSL_CERT_FILE".to_string(),
                "/client/custom-ca.pem".to_string(),
            ),
        ]),
    });
    request.exec_server_enforce_managed_network = true;
    request.exec_server_managed_network = Some(managed_network.clone());
    let proxy_settings_mode = codex_sandboxing::WindowsSandboxProxySettingsMode::Preserve;
    let params_for_request = |request: &ExecRequest| {
        exec_server_params_for_request(
            /*process_id*/ 123,
            request,
            /*tool_ctx*/ None,
            proxy_settings_mode,
            /*tty*/ true,
        )
    };
    let params = params_for_request(&request);

    assert_regex_match(
        r"^123-[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$",
        params.process_id.as_str(),
    );
    assert_ne!(params.process_id, params_for_request(&request).process_id);
    assert_eq!(params.metadata, None);
    assert!(params.enforce_managed_network);
    assert_eq!(
        params.managed_network,
        Some(ManagedNetworkSandboxContext {
            transparent_tcp: false,
            ..managed_network
        })
    );
    assert!(params.env_policy.is_some());
    assert_eq!(
        params.env,
        HashMap::from([
            ("PATH".to_string(), "/sandbox-path".to_string()),
            ("CODEX_THREAD_ID".to_string(), "thread-1".to_string()),
            (
                "HTTP_PROXY".to_string(),
                "http://127.0.0.1:43123".to_string(),
            ),
            ("CODEX_NETWORK_PROXY_ACTIVE".to_string(), "1".to_string(),),
        ])
    );
    request.exec_server_shell_snapshot = Some(codex_exec_server::ShellSnapshotRequest {
        scope_id: "attachment-1".to_string(),
        shell: codex_exec_server::ShellInfo {
            name: "bash".to_string(),
            path: "/bin/bash".to_string(),
        },
    });
    let mut snapshot_env = params.env;
    snapshot_env.remove("PATH");
    assert_eq!(params_for_request(&request).env, snapshot_env);
    request.exec_server_sandbox = Some(
        codex_exec_server::FileSystemSandboxContext::from_permission_profile(
            permission_profile,
            request.sandbox_policy_cwd().clone(),
        ),
    );
    let first = params_for_request(&request);
    let second = params_for_request(&request);
    assert_eq!(first.cwd, command_cwd);
    assert_eq!(
        first.sandbox.as_ref().map(|sandbox| &sandbox.cwd),
        Some(&policy_cwd)
    );
    assert_eq!(first.requests_transparent_tcp(), cfg!(target_os = "linux"));
    assert_eq!(
        first
            .sandbox
            .as_ref()
            .and_then(|sandbox| sandbox.windows_sandbox_proxy_settings_mode),
        Some(codex_sandboxing::WindowsSandboxProxySettingsMode::Preserve)
    );
    assert!(first.process_id.as_str().starts_with("123-"));
    assert!(second.process_id.as_str().starts_with("123-"));
    assert_ne!(first.process_id, second.process_id);

    request.exec_server_shell_snapshot = None;
    request.exec_server_managed_network = None;
    request.exec_server_network_proxy = Some(RemoteNetworkProxyLaunchConfig::new(
        RemoteNetworkProxyConfig::from_effective_config(&NetworkProxyConfig {
            enabled: true,
            transparent_tcp: true,
            ..Default::default()
        })
        .unwrap(),
    ));
    assert!(params_for_request(&request).requests_transparent_tcp());
    request.exec_server_sandbox = None;
    let proxy = params_for_request(&request).network_proxy.unwrap().proxy;
    assert!(proxy.enabled);
    assert!(!proxy.transparent_tcp);
}

#[cfg(windows)]
#[test]
fn initial_exec_yield_time_uses_windows_floor() {
    let above_max_yield_time_ms = crate::unified_exec::MAX_YIELD_TIME_MS + 1;

    assert_eq!(
        clamp_yield_time(/*yield_time_ms*/ 1_000),
        crate::unified_exec::WINDOWS_INITIAL_EXEC_YIELD_TIME_FLOOR_MS
    );
    assert_eq!(
        clamp_yield_time(/*yield_time_ms*/ 2_000),
        crate::unified_exec::WINDOWS_INITIAL_EXEC_YIELD_TIME_FLOOR_MS
    );
    assert_eq!(
        clamp_yield_time(/*yield_time_ms*/ 5_000),
        crate::unified_exec::WINDOWS_INITIAL_EXEC_YIELD_TIME_FLOOR_MS
    );
    assert_eq!(clamp_yield_time(/*yield_time_ms*/ 10_000), 10_000);
    assert_eq!(
        clamp_yield_time(/*yield_time_ms*/ above_max_yield_time_ms),
        crate::unified_exec::MAX_YIELD_TIME_MS
    );
}

#[cfg(not(windows))]
#[test]
fn initial_exec_yield_time_has_no_platform_floor() {
    assert_eq!(clamp_yield_time(/*yield_time_ms*/ 1_000), 1_000);
    assert_eq!(
        clamp_yield_time(/*yield_time_ms*/ 1),
        crate::unified_exec::MIN_YIELD_TIME_MS
    );
}

#[tokio::test(start_paused = true)]
async fn output_collection_stays_bounded_across_repeated_drains() {
    let output = OutputHandles {
        output_buffer: Arc::new(tokio::sync::Mutex::new(OutputBuffers::<10>::default())),
        output_notify: Arc::new(Notify::new()),
        output_closed: CancellationToken::new(),
        output_marks: Arc::default(),
        cancellation_token: CancellationToken::new(),
        collection_finished: CancellationToken::new(),
        drain_policy: OutputDrainPolicy::BoundedAfterExit,
    };
    let collect = UnifiedExecProcessManager::collect_output_until_deadline(
        &output,
        /*pause_state*/ None,
        Instant::now() + Duration::from_secs(5),
    );
    tokio::pin!(collect);

    let chunks: [&[u8]; 3] = [b"01234567", b"89ABCDEF", b"ghijklmnopq"];
    for chunk in chunks {
        output
            .output_buffer
            .lock()
            .await
            .push_chunk(ExecOutputStream::Stdout, chunk);
        output.output_notify.notify_waiters();
        assert!(futures::poll!(collect.as_mut()).is_pending());
        assert_eq!(output.output_buffer.lock().await.pending.total_bytes(), 0);
    }

    // Closure alone must wake the post-exit wait and drain the last bytes.
    output.cancellation_token.cancel();
    assert!(futures::poll!(collect.as_mut()).is_pending());
    output
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"rs");
    output.output_closed.cancel();

    let mut expected = HeadTailBuffer::<10>::default();
    expected.push_chunk(b"0123456789ABCDEFghijklmnopqrs");
    assert_eq!(collect.await, expected);
    assert_eq!(output.output_buffer.lock().await.transcript, expected);
}

/// A command that is about to end when the person writes would otherwise cost the model one more
/// request. One that writes without a pause gives the wait no moment to look for the message.
#[tokio::test(start_paused = true)]
async fn a_message_leaves_a_command_the_shortest_wait_to_end() {
    const WRITES: u64 = 2_000;
    // When the command ends, and when the wait for it, each in milliseconds from the start.
    for (ends, flood, expected) in [
        (1_000, false, 1_000),
        (WRITES + 200, false, WRITES + 200),
        (60_000, false, WRITES + MIN_YIELD_TIME_MS),
        (60_000, true, WRITES + MIN_YIELD_TIME_MS),
    ] {
        let output = OutputHandles {
            output_buffer: Arc::new(tokio::sync::Mutex::new(OutputBuffers::<10>::default())),
            output_notify: Arc::new(Notify::new()),
            output_closed: CancellationToken::new(),
            output_marks: Arc::default(),
            cancellation_token: CancellationToken::new(),
            collection_finished: CancellationToken::new(),
            drain_policy: OutputDrainPolicy::BoundedAfterExit,
        };
        let command = output.clone();
        let start = Instant::now();
        let command = tokio::spawn(async move {
            let end = start + Duration::from_millis(ends);
            while flood && Instant::now() < end {
                command
                    .output_buffer
                    .lock()
                    .await
                    .push_chunk(ExecOutputStream::Stdout, b"y");
                command.output_notify.notify_waiters();
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            tokio::time::sleep_until(end).await;
            command.cancellation_token.cancel();
            command.output_closed.cancel();
        });
        let mut message = PersonsMessage::default();
        let came = message.came.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(WRITES)).await;
            came.cancel();
        });
        let deadline = start + Duration::from_secs(30);
        UnifiedExecProcessManager::collect_output_until(
            &output,
            /*pause_state*/ None,
            deadline,
            &mut message,
        )
        .await;
        let took = start.elapsed().as_millis() as u64;
        assert!(
            (expected..=expected + 2).contains(&took),
            "{ends} {flood}: {took}"
        );
        command.abort();
    }
}

#[tokio::test]
async fn output_collection_preserves_omissions_from_drained_buffer() {
    let mut buffered_output = OutputBuffers::<10>::default();
    buffered_output.push_chunk(ExecOutputStream::Stdout, &[b'a'; 10]);
    buffered_output.push_chunk(ExecOutputStream::Stdout, b"overflow");
    let mut expected = HeadTailBuffer::<10>::default();
    expected.push_chunk(&[b'a'; 10]);
    expected.push_chunk(b"overflow");
    let output_buffer = Arc::new(tokio::sync::Mutex::new(buffered_output));
    let output_notify = Arc::new(Notify::new());
    let output = OutputHandles {
        output_buffer,
        output_notify,
        output_closed: CancellationToken::new(),
        output_marks: Arc::default(),
        cancellation_token: CancellationToken::new(),
        collection_finished: CancellationToken::new(),
        drain_policy: OutputDrainPolicy::BoundedAfterExit,
    };

    output.output_closed.cancel();
    output.cancellation_token.cancel();
    let collected = UnifiedExecProcessManager::collect_output_until_deadline(
        &output,
        /*pause_state*/ None,
        Instant::now() + Duration::from_secs(1),
    )
    .await;

    assert_eq!(collected, expected);
}

#[tokio::test]
async fn network_denial_fallback_message_names_sandbox_network_proxy() {
    let message = network_denial_message(/*deferred*/ None);

    assert_eq!(
        message,
        "Network access was denied by the Codex sandbox network proxy."
    );
}

#[tokio::test(start_paused = true)]
async fn late_network_denial_grace_observes_cancellation_after_exit() -> anyhow::Result<()> {
    use crate::environment_selection::EnvironmentAttachment;
    use crate::environment_selection::TurnEnvironmentSnapshot;
    use crate::environment_selection::TurnEnvironmentState;
    use crate::guardian::GuardianNetworkAccessTrigger;
    use crate::tools::network_approval::NetworkApprovalSpec;
    use crate::tools::network_approval::begin_network_approval;
    use crate::tools::network_approval::build_blocked_request_observer;
    use codex_network_proxy::BlockedRequest;
    use codex_network_proxy::BlockedRequestArgs;
    use codex_network_proxy::environment_policy_from_config;
    use codex_tools::ToolName;

    let (session, mut turn) = crate::session::tests::make_session_and_context().await;
    let session = Arc::new(session);
    Arc::make_mut(&mut turn.config).permissions.network = None;
    let mut remote = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .expect("default environment")
        .clone();
    let remote_id = codex_exec_server::REMOTE_ENVIRONMENT_ID;
    let (attachment, _guard, _) = EnvironmentAttachment::new(
        remote_id,
        Arc::new(codex_exec_server::Environment::create_for_tests(Some(
            "ws://127.0.0.1:1".into(),
        ))?),
    );
    remote.attachment = attachment;
    remote.selection.environment_id = remote_id.to_string();
    remote.config_mut().permission_profile =
        codex_protocol::models::PermissionProfileSnapshot::legacy(
            codex_protocol::models::PermissionProfile::workspace_write(),
        );
    remote.config_mut().network_policy = Some(environment_policy_from_config(
        &codex_network_proxy::NetworkProxyConfig {
            enabled: true,
            ..Default::default()
        },
        /*managed_allowed_domains_only*/ false,
    ));
    let environments = TurnEnvironmentSnapshot {
        environments: vec![TurnEnvironmentState::Ready(remote)],
    };
    let remote = environments
        .resolve_env(/*target*/ None)
        .expect("remote environment");

    for register_shared_listener in [false, true] {
        let approval = begin_network_approval(
            &session,
            &turn,
            &environments,
            /*managed_network_active*/ true,
            Some(NetworkApprovalSpec {
                network: None,
                environment_id: remote_id.to_string(),
                tool_name: ToolName::plain("exec_command"),
                command: "pwd".into(),
                trigger: GuardianNetworkAccessTrigger {
                    call_id: "exec".into(),
                    tool_name: "exec_command".into(),
                    command: vec!["pwd".into()],
                    cwd: remote.cwd().clone(),
                    sandbox_permissions: crate::sandboxing::SandboxPermissions::UseDefault,
                    additional_permissions: None,
                    justification: None,
                    tty: None,
                },
                permission_profile: remote.permission_profile().clone(),
                network_policy: remote.config().network_policy.clone(),
            }),
        )
        .expect("build network proxy")
        .expect("network approval");
        let callback = approval
            .execution_proxy()
            .remote_policy_decider(/*allow_local_binding*/ true)
            .expect("remote policy callback");
        let finish = finish_deferred_network_approval_after_process_exit(
            Some(approval.into_deferred()),
            /*left_nothing*/ false,
        );
        tokio::pin!(finish);
        assert!(futures::poll!(&mut finish).is_pending());

        let observer = register_shared_listener.then(|| {
            build_blocked_request_observer(Arc::clone(&session.services.network_approval))
        });
        drop(callback);
        if let Some(observer) = observer {
            // A shared listener started during the command and can report an untagged denial.
            tokio::time::advance(Duration::from_millis(10)).await;
            assert!(futures::poll!(&mut finish).is_pending());
            let blocked = BlockedRequest::new(BlockedRequestArgs {
                host: "blocked.example".into(),
                protocol: "http".into(),
                port: Some(80),
                reason: "not_allowed".into(),
                decision: Some("deny".into()),
                source: Some("decider".into()),
                client: None,
                method: None,
                mode: None,
            });
            let expected = crate::network_policy_decision::denied_network_policy_message(&blocked)
                .expect("blocked request must describe the denied host");
            observer.on_blocked_request(blocked).await;
            assert_eq!(finish.await, Err(expected));
        } else {
            assert_eq!(futures::poll!(&mut finish), std::task::Poll::Ready(Ok(())));
        }
    }

    Ok(())
}

/// The proxy of this process can say when nothing is left to deny, so only what is open costs time.
#[cfg(unix)]
#[tokio::test]
async fn a_command_waits_for_the_proxy_only_if_it_may_still_be_denied_something()
-> anyhow::Result<()> {
    use crate::guardian::GuardianNetworkAccessTrigger;
    use crate::tools::network_approval::NetworkApprovalSpec;
    use crate::tools::network_approval::begin_network_approval;
    use codex_network_proxy::ConfigState;
    use codex_network_proxy::NetworkProxyState;

    let (session, turn) = crate::session::tests::make_session_and_context().await;
    let session = Arc::new(session);
    let state = ConfigState::new(
        NetworkProxyConfig::default(),
        Default::default(),
        codex_utils_path_uri::Platform::native(),
    )
    .map_err(|err| anyhow::anyhow!("{err}"))?;
    let state =
        NetworkProxyState::from_static_config(state, Default::default(), Default::default());
    let proxy = NetworkProxy::builder()
        .state(Arc::new(state))
        .build()
        .await?;
    let environment = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .expect("default environment");
    let environment_id = &environment.selection.environment_id;
    let begin = || {
        let approval = begin_network_approval(
            &session,
            &turn,
            &turn.initial_environments,
            /*managed_network_active*/ true,
            Some(NetworkApprovalSpec {
                network: Some(proxy.clone()),
                environment_id: environment_id.clone(),
                tool_name: codex_tools::ToolName::plain("exec_command"),
                command: "pwd".into(),
                trigger: GuardianNetworkAccessTrigger {
                    call_id: "exec".into(),
                    tool_name: "exec_command".into(),
                    command: vec!["pwd".into()],
                    cwd: environment.cwd().clone(),
                    sandbox_permissions: crate::sandboxing::SandboxPermissions::UseDefault,
                    additional_permissions: None,
                    justification: None,
                    tty: None,
                },
                permission_profile: environment.permission_profile().clone(),
                network_policy: None,
            }),
        );
        approval.expect("local proxy").expect("network approval")
    };

    // It asked for nothing and has ended.
    let approval = begin();
    let finish = finish_deferred_network_approval_after_process_exit(
        Some(approval.into_deferred()),
        /*left_nothing*/ true,
    );
    tokio::pin!(finish);
    assert_eq!(futures::poll!(finish), std::task::Poll::Ready(Ok(())));

    // What it left running can ask for something at any time.
    let started = Instant::now();
    let approval = begin();
    finish_deferred_network_approval_after_process_exit(
        Some(approval.into_deferred()),
        /*left_nothing*/ false,
    )
    .await
    .map_err(anyhow::Error::msg)?;
    assert!(started.elapsed() >= LATE_NETWORK_DENIAL_GRACE_PERIOD);

    // The proxy still has something of it.
    let approval = begin();
    let env = approval
        .execution_proxy()
        .prepare_for_optional_environment(HashMap::new(), Some(environment_id))?
        .env;
    let address = env["HTTP_PROXY"].trim_start_matches("http://");
    let connection = std::net::TcpStream::connect(address)?;
    let finish = finish_deferred_network_approval_after_process_exit(
        Some(approval.into_deferred()),
        /*left_nothing*/ true,
    );
    tokio::pin!(finish);
    assert!(futures::poll!(&mut finish).is_pending());
    drop(connection);
    finish.await.map_err(anyhow::Error::msg)
}

async fn remote_terminal(
    write_status: codex_exec_server::WriteStatus,
    tty: bool,
) -> (
    UnifiedExecContext,
    TerminalSession,
    tokio::sync::mpsc::UnboundedReceiver<Cleanup>,
) {
    let (session, turn, _events) = crate::session::tests::make_session_and_context_with_rx().await;
    let manager = &session.services.unified_exec_manager;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
        CancellationToken::new(),
        "call".to_string(),
    );
    let environment = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .expect("default environment");
    let (process, observed) = remote_process_with_cleanup(
        write_status,
        /*terminate_error*/ None,
        /*sandbox_type*/ None,
    )
    .await;
    let process = Arc::new(process);
    let reservation = manager.reserve_process_id().await;
    start_streaming_output(&process, &context);
    UnifiedExecProcessManager::handoff_to_exit_watcher(
        Some(manager.process_store.lock().await),
        /*pending_begin*/ None::<std::future::Ready<()>>,
        Arc::clone(&process),
        &context,
        &["command".to_string()],
        "command".to_string(),
        environment.cwd().clone(),
        environment.selection.environment_id.clone(),
        super::super::TerminalPermissions::for_launch(
            environment,
            &turn,
            super::super::TerminalSandboxSource::Native,
            crate::sandboxing::SandboxPermissions::UseDefault,
            /*additional_permissions*/ None,
            /*internal_permissions*/ None,
        ),
        /*plugin_attribution*/ None,
        Instant::now(),
        &reservation,
        tty,
        /*network_approval*/ None,
        /*network_denial_monitor*/ None,
        /*publication*/ None,
        /*metrics_sidecar*/ None,
        Arc::clone(&process.output_handles().output_buffer),
        Arc::new(AtomicBool::new(false)),
    );
    let terminal = manager.resolve_terminal(reservation.id).await.unwrap();
    (context, terminal, observed)
}

#[tokio::test(start_paused = true)]
async fn accepted_terminal_input_starts_the_output_window_immediately() {
    let (context, terminal, _cleanup) =
        remote_terminal(codex_exec_server::WriteStatus::Accepted, /*tty*/ true).await;
    let manager = &context.session.services.unified_exec_manager;
    let mut write = Box::pin(
        manager.write_stdin(
            &context,
            WriteStdinRequest {
                terminal: &terminal,
                input: "hello\n",
                yield_time_ms: MIN_YIELD_TIME_MS,
                max_output_tokens: None,
                truncation_policy: context
                    .step_context
                    .turn
                    .model_info()
                    .truncation_policy
                    .into(),
                interaction_event: None,
            },
        ),
    );
    // The mock acknowledges immediately. Output can arrive anywhere in the yield window.
    let started = Instant::now();
    assert!(futures::poll!(&mut write).is_pending());
    let output = terminal.process.output_handles();
    output
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"reply");
    output.output_notify.notify_waiters();
    assert!(futures::poll!(&mut write).is_pending());
    let response = write.await.unwrap();
    assert_eq!(started.elapsed(), response.wall_time);
    assert_eq!(response.raw_output, CapturedStream::from("reply"));
    assert_eq!(response.process_id, Some(terminal.process_id));
    manager
        .release_process(terminal.process_id, &terminal.process)
        .await;
}

#[tokio::test(start_paused = true)]
async fn cancelled_write_after_remote_exit_preserves_output_and_normal_cleanup() {
    let (context, terminal, mut observed) = remote_terminal(
        codex_exec_server::WriteStatus::StdinClosed,
        /*tty*/ false,
    )
    .await;
    let manager = &context.session.services.unified_exec_manager;
    let process_id = terminal.process_id;
    let process = &terminal.process;

    // A rejected write ends collection without an exit report from the executor.
    assert!(matches!(
        process.write(b"input").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process
        .output_handles()
        .output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"final output");

    // A surviving Code Mode call still has a live call token after its turn is cancelled.
    let request = |input| WriteStdinRequest {
        terminal: &terminal,
        input,
        yield_time_ms: MIN_YIELD_TIME_MS,
        max_output_tokens: None,
        truncation_policy: context
            .step_context
            .turn
            .model_info()
            .truncation_policy
            .into(),
        interaction_event: None,
    };
    context.step_context.turn_cancellation.cancel();
    let write = manager.write_stdin(&context, request("stale")).await;
    assert!(
        matches!(write, Err(UnifiedExecError::Cancelled)),
        "{write:?}"
    );
    let poll = manager.write_stdin(&context, request("")).await.unwrap();
    assert_eq!(poll.raw_output, CapturedStream::from("final output"));

    manager.release_process(process_id, process).await;
    drop(terminal);
    assert_eq!(observed.recv().await, Some(Cleanup::Terminate));
    assert_eq!(observed.recv().await, None);
}

#[tokio::test]
async fn failed_initial_end_for_unstored_process_uses_fallback_output() {
    let (session, turn, rx_event) = crate::session::tests::make_session_and_context_with_rx().await;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
        tokio_util::sync::CancellationToken::new(),
        "call-unified-denied".to_string(),
    );
    let environment = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .expect("default environment");
    let prepared = ParsedExecCommand::parse(
        r#"{"cmd":"echo before"}"#,
        &session,
        &context.step_context,
        environment,
    )
    .expect("parse command")
    .prepare(ExecCommandLifetime::Interactive)
    .expect("prepare command");
    let request = ExecCommandRequest {
        prepared,
        reservation: session
            .services
            .unified_exec_manager
            .reserve_process_id()
            .await,
        network: None,
    };

    let output_buffer = Arc::new(tokio::sync::Mutex::new(OutputBuffers::default()));
    output_buffer
        .lock()
        .await
        .push_chunk(ExecOutputStream::Stdout, b"PARTIAL_TRANSCRIPT");

    emit_failed_initial_exec_end_if_unstored(
        /*process_stored*/ false,
        Some(codex_protocol::sandbox::SandboxType::WindowsMxc),
        &context,
        &request,
        request.prepared.cwd.clone(),
        /*plugin_attribution*/ None,
        output_buffer,
        "PRE_DENIAL_MARKER".to_string(),
        "Network access denied".to_string(),
        Duration::from_millis(7),
    )
    .await;

    let event = tokio::time::timeout(Duration::from_secs(1), rx_event.recv())
        .await
        .expect("timed out waiting for failed command execution item")
        .expect("event channel closed");
    let codex_protocol::protocol::EventMsg::ItemCompleted(completed_event) = event.msg else {
        panic!("expected ItemCompleted event");
    };
    let codex_protocol::items::TurnItem::CommandExecution(item) = completed_event.item else {
        panic!("expected CommandExecution item");
    };
    assert_eq!(item.id, "call-unified-denied");
    assert_eq!(
        item.sandbox_type,
        Some(codex_protocol::sandbox::SandboxType::WindowsMxc)
    );
    assert_eq!(
        item.status,
        codex_protocol::items::CommandExecutionStatus::Failed
    );
    assert_eq!(item.exit_code, Some(-1));
    assert_eq!(item.process_id, Some(request.reservation.id.to_string()));
    assert_eq!(
        item.aggregated_output.as_deref(),
        Some("PRE_DENIAL_MARKER\nNetwork access denied")
    );
}

#[test]
fn pruning_prefers_exited_processes_outside_recently_used() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), PruneTier::Live),
        (2, now - Duration::from_secs(30), PruneTier::Finished),
        (3, now - Duration::from_secs(20), PruneTier::Live),
        (4, now - Duration::from_secs(19), PruneTier::Live),
        (5, now - Duration::from_secs(18), PruneTier::Live),
        (6, now - Duration::from_secs(17), PruneTier::Live),
        (7, now - Duration::from_secs(16), PruneTier::Live),
        (8, now - Duration::from_secs(15), PruneTier::Live),
        (9, now - Duration::from_secs(14), PruneTier::Live),
        (10, now - Duration::from_secs(13), PruneTier::Live),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    assert_eq!(candidate, Some(2));
}

#[test]
fn pruning_falls_back_to_lru_when_no_exited() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), PruneTier::Live),
        (2, now - Duration::from_secs(30), PruneTier::Live),
        (3, now - Duration::from_secs(20), PruneTier::Live),
        (4, now - Duration::from_secs(19), PruneTier::Live),
        (5, now - Duration::from_secs(18), PruneTier::Live),
        (6, now - Duration::from_secs(17), PruneTier::Live),
        (7, now - Duration::from_secs(16), PruneTier::Live),
        (8, now - Duration::from_secs(15), PruneTier::Live),
        (9, now - Duration::from_secs(14), PruneTier::Live),
        (10, now - Duration::from_secs(13), PruneTier::Live),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    assert_eq!(candidate, Some(1));
}

#[test]
fn pruning_protects_recent_processes_even_if_exited() {
    let now = Instant::now();
    let meta = vec![
        (1, now - Duration::from_secs(40), PruneTier::Live),
        (2, now - Duration::from_secs(30), PruneTier::Live),
        (3, now - Duration::from_secs(20), PruneTier::Finished),
        (4, now - Duration::from_secs(19), PruneTier::Live),
        (5, now - Duration::from_secs(18), PruneTier::Live),
        (6, now - Duration::from_secs(17), PruneTier::Live),
        (7, now - Duration::from_secs(16), PruneTier::Live),
        (8, now - Duration::from_secs(15), PruneTier::Live),
        (9, now - Duration::from_secs(14), PruneTier::Live),
        (10, now - Duration::from_secs(13), PruneTier::Finished),
    ];

    let candidate = UnifiedExecProcessManager::process_id_to_prune_from_meta(&meta);

    // (10) is exited but among the last 8; we should drop the LRU outside that set.
    assert_eq!(candidate, Some(1));
}

#[cfg(unix)]
#[tokio::test]
async fn pruning_does_not_evict_live_process_while_exited_process_is_finalizing() {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let exited_process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::Accepted,
            /*terminate_error*/ None,
            codex_sandboxing::SandboxType::None,
        )
        .await,
    );
    exited_process
        .terminate_confirmed()
        .await
        .expect("exited process should terminate");
    let live_process = Arc::new(
        crate::unified_exec::process_tests::remote_process(
            codex_exec_server::WriteStatus::Accepted,
            /*terminate_error*/ None,
            codex_sandboxing::SandboxType::None,
        )
        .await,
    );
    let _interaction_guard = exited_process.interaction_lock().lock_owned().await;
    let now = Instant::now();
    let cwd = PathUri::parse("file:///tmp").expect("test cwd should be valid");
    let mut store = ProcessStore::default();
    let max_process_id =
        i32::try_from(MAX_UNIFIED_EXEC_PROCESSES).expect("process cap should fit in i32");

    for process_id in 1..=max_process_id {
        let is_exited = process_id == 1;
        store.processes.insert(
            process_id,
            ProcessEntry {
                process: if is_exited {
                    Arc::clone(&exited_process)
                } else {
                    Arc::clone(&live_process)
                },
                plugin_metrics_sidecar: None,
                call_id: format!("call-{process_id}"),
                process_id,
                cwd: cwd.clone(),
                initial_exec_command_active: Arc::new(AtomicBool::new(false)),
                hook_command: format!("command-{process_id}"),
                tty: false,
                environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
                permissions: super::super::TerminalPermissions::for_launch(
                    turn.initial_environments
                        .resolve_env(/*target*/ None)
                        .expect("turn environment"),
                    &turn,
                    super::super::TerminalSandboxSource::Native,
                    crate::sandboxing::SandboxPermissions::UseDefault,
                    /*additional_permissions*/ None,
                    /*internal_permissions*/ None,
                ),
                network_approval: None,
                session: std::sync::Weak::new(),
                last_used: if is_exited {
                    now - Duration::from_secs(1)
                } else {
                    now
                },
            },
        );
    }

    let pruned = UnifiedExecProcessManager::prune_processes_if_needed(&mut store);

    assert_eq!(
        (pruned.map(|entry| entry.process_id), store.processes.len()),
        (None, MAX_UNIFIED_EXEC_PROCESSES)
    );
}

#[test]
fn pruning_evicts_background_groups_after_finished_and_before_live() {
    let now = Instant::now();
    let recent = (5..13).map(|process_id| {
        (
            process_id,
            now - Duration::from_secs(15 - process_id as u64),
            PruneTier::Finished,
        )
    });
    let with_finished = [
        (1, now - Duration::from_secs(40), PruneTier::Live),
        (2, now - Duration::from_secs(30), PruneTier::Background),
        (3, now - Duration::from_secs(20), PruneTier::Finished),
    ]
    .into_iter()
    .chain(recent.clone())
    .collect::<Vec<_>>();
    let without_finished = [
        (1, now - Duration::from_secs(40), PruneTier::Live),
        (2, now - Duration::from_secs(30), PruneTier::Background),
        (3, now - Duration::from_secs(20), PruneTier::Background),
    ]
    .into_iter()
    .chain(recent)
    .collect::<Vec<_>>();

    assert_eq!(
        (
            UnifiedExecProcessManager::process_id_to_prune_from_meta(&with_finished),
            UnifiedExecProcessManager::process_id_to_prune_from_meta(&without_finished),
        ),
        (Some(3), Some(2))
    );
}

#[cfg(unix)]
async fn local_shell_process(script: &str) -> anyhow::Result<Arc<UnifiedExecProcess>> {
    local_shell_process_in(script, SandboxType::None).await
}

/// A local shell process recorded as running under `sandbox_type`. Nothing
/// actually sandboxes it.
#[cfg(unix)]
async fn local_shell_process_in(
    script: &str,
    sandbox_type: SandboxType,
) -> anyhow::Result<Arc<UnifiedExecProcess>> {
    let spawned = codex_utils_pty::spawn_pipe_process_no_stdin(
        "/bin/sh",
        &["-c".to_string(), script.to_string()],
        std::path::Path::new("."),
        &HashMap::new(),
        &None,
        &[],
    )
    .await?;
    Ok(Arc::new(UnifiedExecProcess::from_spawned(
        spawned,
        sandbox_type,
    )))
}

#[cfg(unix)]
fn store_local_process(
    store: &mut ProcessStore,
    turn: &crate::session::turn_context::TurnContext,
    process_id: i32,
    process: &Arc<UnifiedExecProcess>,
) {
    store.processes.insert(
        process_id,
        ProcessEntry {
            process: Arc::clone(process),
            plugin_metrics_sidecar: None,
            call_id: format!("call-{process_id}"),
            process_id,
            cwd: PathUri::parse("file:///tmp").expect("test cwd should be valid"),
            initial_exec_command_active: Arc::new(AtomicBool::new(false)),
            hook_command: format!("command-{process_id}"),
            tty: false,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: super::super::TerminalPermissions::for_launch(
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment"),
                turn,
                super::super::TerminalSandboxSource::Native,
                crate::sandboxing::SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            network_approval: None,
            session: std::sync::Weak::new(),
            last_used: Instant::now(),
        },
    );
}

/// The status name, exit code and whether this poll is the first report.
#[cfg(unix)]
fn status_summary(status: &ProcessStatus) -> (&'static str, Option<i32>, bool) {
    match status {
        ProcessStatus::Alive { .. } => ("alive", None, false),
        ProcessStatus::Background {
            exit_code,
            first_report,
            ..
        } => ("background", *exit_code, *first_report),
        ProcessStatus::Exited { exit_code, .. } => ("exited", *exit_code, false),
        ProcessStatus::Unknown => ("unknown", None, false),
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_reports_a_retained_group_once_and_only_while_it_runs() -> anyhow::Result<()> {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let process = local_shell_process("sleep 0.5 & exit 3").await?;
    process.retain_background();
    process.wait_for_exit().await;
    store_local_process(
        &mut *manager.process_store.lock().await,
        &turn,
        /*process_id*/ 1000,
        &process,
    );

    let first = manager
        .refresh_process_state(1000, &process, OutputRetention::UntilCollected)
        .await;
    let second = manager
        .refresh_process_state(1000, &process, OutputRetention::UntilCollected)
        .await;
    let listed = manager.list_processes().await.len();
    let deadline = Instant::now() + Duration::from_secs(5);
    while process.background_retained() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after_exit = manager
        .refresh_process_state(1000, &process, OutputRetention::UntilCollected)
        .await;
    let removed = manager
        .refresh_process_state(1000, &process, OutputRetention::UntilCollected)
        .await;

    assert_eq!(
        (
            status_summary(&first),
            status_summary(&second),
            listed,
            status_summary(&after_exit),
            status_summary(&removed),
        ),
        (
            ("background", Some(3), true),
            ("background", Some(3), false),
            1,
            ("exited", Some(3), false),
            ("unknown", None, false),
        )
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_reports_exit_when_background_is_not_retained() -> anyhow::Result<()> {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let process = local_shell_process("sleep 30 & exit 0").await?;
    process.wait_for_exit().await;
    store_local_process(
        &mut *manager.process_store.lock().await,
        &turn,
        /*process_id*/ 1000,
        &process,
    );

    let status = manager
        .refresh_process_state(1000, &process, OutputRetention::UntilCollected)
        .await;
    let summary = status_summary(&status);
    // Dropping the removed entry kills the group, as before.
    drop(status);
    drop(process);

    assert_eq!(summary, ("exited", Some(0), false));
    Ok(())
}

/// Wait until no process is left in the group, killing it if one remains.
/// Return true if the group emptied on its own.
#[cfg(unix)]
async fn wait_for_group_exit(process_group_id: libc::pid_t) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    // SAFETY: kill with signal 0 only probes the test's own group.
    while unsafe { libc::kill(-process_group_id, 0) } == 0 {
        if Instant::now() >= deadline {
            // SAFETY: kill only signals the test's own group.
            unsafe { libc::kill(-process_group_id, libc::SIGKILL) };
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    true
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_retained_group_terms_it_and_ends_retention() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let group_path = dir.path().join("group");
    let marker_path = dir.path().join("term");
    // The job waits on its own sleep, so a trapped TERM runs at once.
    let process = local_shell_process(&format!(
        "printf %s $$ > '{group}'; sh -c 'trap \"echo term > {marker}; exit 0\" TERM; sleep 30 & wait' & exit 0",
        group = group_path.display(),
        marker = marker_path.display(),
    ))
    .await?;
    process.retain_background();
    process.wait_for_exit().await;
    let process_group_id: libc::pid_t = std::fs::read_to_string(&group_path)?.trim().parse()?;
    // Let the job install its trap before it is stopped.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let retained = process.background_retained();
    process.terminate_gracefully().await;
    let emptied = wait_for_group_exit(process_group_id).await;

    assert_eq!(
        (
            retained,
            process.background_retained(),
            process.finished(),
            emptied,
            std::fs::read_to_string(&marker_path).ok(),
        ),
        (true, false, true, true, Some("term\n".to_string()))
    );
    Ok(())
}

/// Start `job` in the background of a shell that records its group ID and
/// exits, and keep the group. Return the process and its group ID.
#[cfg(unix)]
async fn retained_group(
    dir: &std::path::Path,
    name: &str,
    job: &str,
    sandbox_type: SandboxType,
) -> anyhow::Result<(Arc<UnifiedExecProcess>, libc::pid_t)> {
    let group_path = dir.join(name);
    let process = local_shell_process_in(
        &format!(
            "printf %s $$ > '{group}'; {job} & exit 0",
            group = group_path.display(),
        ),
        sandbox_type,
    )
    .await?;
    process.retain_background();
    process.wait_for_exit().await;
    let process_group_id = std::fs::read_to_string(&group_path)?.trim().parse()?;
    Ok((process, process_group_id))
}

/// The person's stop gives a server the time to clean up that the model's does.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_the_person_stops_can_clean_up() -> anyhow::Result<()> {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let dir = tempfile::tempdir()?;
    let job = |marker: &std::path::Path| {
        format!(
            "sh -c 'trap \"sleep 0.3; echo term > {}; exit 0\" TERM; sleep 30 & wait'",
            marker.display()
        )
    };
    // One that its shell left behind, and one that still runs in it.
    let (left, waited) = (dir.path().join("left"), dir.path().join("waited"));
    let (retained, _) = retained_group(dir.path(), "group", &job(&left), SandboxType::None).await?;
    let running = local_shell_process(&job(&waited)).await?;
    running.retain_background();
    for (process_id, process) in [(1000, &retained), (1001, &running)] {
        store_local_process(
            &mut *manager.process_store.lock().await,
            &turn,
            process_id,
            process,
        );
    }
    // Let the jobs install their traps.
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert!(manager.terminate_process(/*process_id*/ 1000).await);
    assert!(manager.terminate_process(/*process_id*/ 1001).await);
    for marker in [left, waited] {
        assert_eq!(std::fs::read_to_string(marker)?, "term\n");
    }
    assert!(manager.process_store.lock().await.processes.is_empty());
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detach_leaves_a_group_whose_stop_was_cut_short_to_be_killed() -> anyhow::Result<()> {
    use futures::FutureExt;

    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let dir = tempfile::tempdir()?;
    // The job ignores TERM, so only the stop's final kill would end it.
    let (process, process_group_id) = retained_group(
        dir.path(),
        "group",
        "sh -c 'trap \"\" TERM; sleep 30 & wait'",
        SandboxType::None,
    )
    .await?;
    store_local_process(
        &mut *manager.process_store.lock().await,
        &turn,
        /*process_id*/ 1000,
        &process,
    );
    // Let the job ignore TERM before it is stopped.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let detachable_before = process.background_detachable();

    // The stop sends TERM and is dropped during its grace period, as when
    // shutdown aborts the turn that asked for it.
    let cut_short = process.terminate_gracefully().now_or_never().is_none();
    let after_stop = (
        process.background_retained(),
        process.background_detachable(),
    );
    manager
        .detach_background_processes(/*drain_exe*/ None)
        .await;
    let kept = manager
        .process_store
        .lock()
        .await
        .processes
        .contains_key(&1000);
    manager.terminate_all_processes(/*graceful*/ false).await;
    let emptied = wait_for_group_exit(process_group_id).await;

    assert_eq!(
        (detachable_before, cut_short, after_stop, kept, emptied),
        (true, true, (true, false), true, true)
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detach_takes_only_unsandboxed_and_seatbelt_groups() -> anyhow::Result<()> {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let dir = tempfile::tempdir()?;
    let mut groups = Vec::new();
    let mut states = Vec::new();
    for (process_id, sandbox_type) in [
        (1000, SandboxType::None),
        (1001, SandboxType::MacosSeatbelt),
        (1002, SandboxType::LinuxSeccomp),
    ] {
        let (process, process_group_id) = retained_group(
            dir.path(),
            &process_id.to_string(),
            "sleep 30",
            sandbox_type,
        )
        .await?;
        store_local_process(
            &mut *manager.process_store.lock().await,
            &turn,
            process_id,
            &process,
        );
        states.push((
            process.background_retained(),
            process.background_detachable(),
        ));
        groups.push(process_group_id);
    }

    // Without a drain the detachable groups leave the store and are killed.
    manager
        .detach_background_processes(/*drain_exe*/ None)
        .await;
    let mut kept: Vec<i32> = manager
        .process_store
        .lock()
        .await
        .processes
        .keys()
        .copied()
        .collect();
    kept.sort_unstable();
    manager.terminate_all_processes(/*graceful*/ false).await;
    let mut emptied = Vec::new();
    for process_group_id in groups {
        emptied.push(wait_for_group_exit(process_group_id).await);
    }

    assert_eq!(
        (states, kept, emptied),
        (
            vec![(true, true), (true, true), (true, false)],
            vec![1002],
            vec![true, true, true],
        )
    );
    Ok(())
}

/// A group on a terminal has no pipes to hand to the drain process, and the
/// terminal hangs it up once Skel exits, so shutdown kills it even when
/// detached.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detach_leaves_a_group_on_a_terminal_to_be_killed() -> anyhow::Result<()> {
    let (_, turn) = crate::session::tests::make_session_and_context().await;
    let manager = UnifiedExecProcessManager::default();
    let dir = tempfile::tempdir()?;
    let group_path = dir.path().join("group");
    // The job ignores the hangup the shell's exit sends, as under a lingering
    // session leader nothing hangs it up while Skel runs.
    let spawned = codex_utils_pty::spawn_pty_process(
        "/bin/sh",
        &[
            "-c".to_string(),
            format!(
                "printf %s $$ > '{group}'; trap '' HUP; sleep 30 & exit 0",
                group = group_path.display(),
            ),
        ],
        std::path::Path::new("."),
        &HashMap::new(),
        &None,
        codex_utils_pty::TerminalSize::default(),
        codex_utils_pty::ChildFds::Inherited(&[]),
    )
    .await?;
    let process = Arc::new(UnifiedExecProcess::from_spawned(spawned, SandboxType::None));
    process.retain_background();
    process.wait_for_exit().await;
    let process_group_id: libc::pid_t = std::fs::read_to_string(&group_path)?.trim().parse()?;
    store_local_process(
        &mut *manager.process_store.lock().await,
        &turn,
        /*process_id*/ 1000,
        &process,
    );
    let state = (
        process.background_retained(),
        process.background_detachable(),
    );

    manager
        .detach_background_processes(/*drain_exe*/ None)
        .await;
    let kept = manager
        .process_store
        .lock()
        .await
        .processes
        .contains_key(&1000);
    manager.terminate_all_processes(/*graceful*/ false).await;
    let emptied = wait_for_group_exit(process_group_id).await;

    assert_eq!((state, kept, emptied), ((true, false), true, true));
    Ok(())
}

/// A launcher that reports its command's exit early answers for its group:
/// the group stays retained while the launcher keeps its report end open,
/// and ends as soon as the launcher says nothing is left, well inside the
/// watcher's poll interval. The launcher itself still runs then, so a group
/// probe would still have counted it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_group_of_a_lingering_launcher_ends_on_its_release() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let pid_path = dir.path().join("pid");
    let go = dir.path().join("go");
    let report = codex_utils_pty::ExitReportPipe::new()?;
    let fd = report.child_fd();
    let script = format!(
        "printf %s $$ > '{pid}'; printf '\\000\\000\\000\\000' >&{fd}; \
         while [ ! -e '{go}' ]; do sleep 0.02; done; \
         printf '\\000' >&{fd}; exec sleep 30",
        pid = pid_path.display(),
        go = go.display(),
    );
    let spawned = codex_utils_pty::spawn_pipe_process_no_stdin(
        // bash, not /bin/sh: the report fd can be 10 or more, and dash (Linux's
        // /bin/sh) rejects a two-digit fd in `>&N` with "Bad fd number".
        "/bin/bash",
        &["-c".to_string(), script],
        std::path::Path::new("."),
        &HashMap::new(),
        &None,
        &[fd],
    )
    .await?;
    let process = Arc::new(UnifiedExecProcess::from_spawned(
        report.attach(spawned),
        SandboxType::LinuxSeccomp,
    ));
    process.retain_background();
    process.wait_for_exit().await;
    let watcher = UnifiedExecProcessManager::watch_background_group(&process);
    let kept = (
        process.reports_exit_early(),
        process.exit_code(),
        process.background_retained(),
    );

    std::fs::write(&go, "")?;
    let forgotten = tokio::time::timeout(Duration::from_millis(500), watcher)
        .await
        .is_ok_and(|joined| joined.is_ok());
    let launcher: libc::pid_t = std::fs::read_to_string(&pid_path)?.trim().parse()?;
    // SAFETY: signal 0 only checks that the process exists.
    let launcher_runs = unsafe { libc::kill(launcher, 0) } == 0;
    // It can still pass on what the group asked the proxy for.
    assert!(!process.left_nothing());
    // The group handle is forgotten, so end the launcher here.
    // SAFETY: the launcher is this test's child and has not been reaped.
    unsafe { libc::kill(launcher, libc::SIGKILL) };

    assert_eq!(
        (
            kept,
            forgotten,
            process.background_retained(),
            launcher_runs
        ),
        ((true, Some(0), true), true, false, true)
    );
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn background_group_watcher_keeps_the_group_until_it_ends() -> anyhow::Result<()> {
    let process = local_shell_process("sleep 2 & exit 0").await?;
    process.retain_background();
    process.wait_for_exit().await;
    let watcher = UnifiedExecProcessManager::watch_background_group(&process);

    // Past the first poll interval the group still runs, so the watcher keeps
    // the group handle and the group stays retained.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let kept = (!watcher.is_finished(), process.background_retained());
    assert!(!process.left_nothing());
    // The watcher returns only after it drops the handle of the empty group.
    let forgotten = tokio::time::timeout(Duration::from_secs(5), watcher)
        .await
        .is_ok_and(|joined| joined.is_ok());

    assert_eq!(
        (kept, forgotten, process.background_retained()),
        ((true, true), true, false)
    );
    assert!(process.left_nothing());
    Ok(())
}
