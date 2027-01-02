use super::process::OutputDrainPolicy;
use super::*;
use crate::codex_thread::BackgroundTerminalInfo;
use crate::exec::ExecCapturePolicy;
use crate::exec::ExecExpiration;
use crate::sandboxing::ExecRequest;
use crate::sandboxing::SandboxPermissions;
use crate::session::session::Session;
use crate::session::tests::make_session_and_context;
use crate::session::turn_context::TurnContext;
use crate::tools::context::ExecCommandToolOutput;
use crate::unified_exec::WriteStdinRequest;
use crate::unified_exec::output::CapturedStream;
use codex_exec_server::ExecProcess;
use codex_exec_server::ExecProcessEventReceiver;
use codex_exec_server::ExecProcessFuture;
use codex_exec_server::ProcessId;
use codex_exec_server::ProcessSignal;
use codex_exec_server::ReadResponse;
use codex_exec_server::StartedExecProcess;
use codex_exec_server::WriteResponse;
use codex_exec_server::WriteStatus;
use codex_sandboxing::SandboxType;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::approx_tokens_from_byte_count;
use core_test_support::skip_if_no_remote_env;
use core_test_support::skip_if_sandbox;
use core_test_support::test_codex::test_env as remote_test_env;
use pretty_assertions::assert_eq;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Notify;
use tokio::sync::watch;
use tokio::time::Duration;
use tokio::time::Instant;

async fn test_session_and_turn() -> (Arc<Session>, Arc<TurnContext>) {
    let (session, turn) = make_session_and_context().await;
    (Arc::new(session), Arc::new(turn))
}

async fn exec_command(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    cmd: &str,
    yield_time_ms: u64,
    workdir: Option<PathBuf>,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    exec_command_with_tty(
        session,
        turn,
        cmd,
        yield_time_ms,
        workdir,
        /*tty*/ true,
    )
    .await
}

#[tokio::test]
async fn a_profile_limit_stands_in_for_the_size_a_model_cannot_ask_for() {
    let (_session, turn) = make_session_and_context().await;
    let mut config = crate::config::Config::clone(&turn.config);
    let skel_tools = codex_features::Feature::SkelTools;
    for (on, set, requested, expected) in [
        // Skel's tools: the profile's limit, or none, which is the default of 10,000 tokens.
        (true, Some(50_000), None, Some(50_000)),
        (true, Some(1_024), None, Some(1_024)),
        (true, None, None, None),
        // Upstream's tools let the model ask, and the policy bounds what it gets.
        (false, Some(50_000), None, None),
        (false, Some(50_000), Some(300), Some(300)),
    ] {
        config
            .features
            .set_enabled(skel_tools, on)
            .expect("feature");
        config.tool_output_token_limit = set;
        assert_eq!(output_token_limit(&config, requested), expected);
    }
    assert_eq!(resolve_max_tokens(None), DEFAULT_MAX_OUTPUT_TOKENS);
}

fn shell_env() -> HashMap<String, String> {
    std::env::vars().collect()
}

fn test_exec_request(
    turn: &TurnContext,
    command: Vec<String>,
    cwd: AbsolutePathBuf,
    env: HashMap<String, String>,
) -> ExecRequest {
    let permission_profile = turn.permission_profile();
    let arg0 = None;
    ExecRequest::new(
        command,
        cwd,
        env,
        ExecExpiration::DefaultTimeout,
        ExecCapturePolicy::ShellTool,
        SandboxType::None,
        turn.config
            .effective_workspace_roots()
            .iter()
            .map(PathUri::to_abs_path)
            .collect::<std::io::Result<Vec<_>>>()
            .expect("test workspace roots are host-native"),
        turn.windows_sandbox_level,
        permission_profile,
        arg0,
    )
}

async fn exec_command_with_tty(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    cmd: &str,
    yield_time_ms: u64,
    workdir: Option<PathBuf>,
    tty: bool,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    let manager = &session.services.unified_exec_manager;
    let reservation = manager.reserve_process_id().await;
    let process_id = reservation.id;
    #[allow(deprecated)]
    let cwd = workdir
        .as_ref()
        .map_or_else(|| turn.cwd.clone(), |workdir| turn.cwd.join(workdir));
    let command = vec!["bash".to_string(), "-lc".to_string(), cmd.to_string()];
    let request = test_exec_request(turn, command.clone(), cwd.clone(), shell_env());

    let process = Arc::new(
        manager
            .open_session_with_prepared_exec_env(
                process_id,
                &request,
                /*tool_ctx*/ None,
                /*keep_background*/ false,
                codex_sandboxing::WindowsSandboxProxySettingsMode::Reconcile,
                codex_exec_server::ExecStartOptions::default(),
                tty,
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment")
                    .environment()
                    .as_ref(),
            )
            .await?
            .check_for_early_sandbox_denial()
            .await?,
    );
    let context = UnifiedExecContext::new(
        Arc::clone(session),
        crate::session::step_context::StepContext::for_test(Arc::clone(turn)),
        tokio_util::sync::CancellationToken::new(),
        "call".to_string(),
    );
    let started_at = Instant::now();
    let process_started_alive = !process.has_exited() && process.exit_code().is_none();
    if process_started_alive {
        let entry = ProcessEntry {
            process: Arc::clone(&process),
            plugin_metrics_sidecar: None,
            call_id: context.call_id.clone(),
            process_id,
            cwd: cwd.clone().into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            hook_command: cmd.to_string(),
            tty,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment"),
                turn,
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            network_approval: None,
            session: Arc::downgrade(session),
            last_used: started_at,
        };
        manager
            .process_store
            .lock()
            .await
            .processes
            .insert(process_id, entry);
    }

    let deadline = started_at + Duration::from_millis(yield_time_ms);
    let collected_output = UnifiedExecProcessManager::collect_output_until_deadline(
        process.output_handles(),
        Some(session.subscribe_elicitation_pause_state()),
        deadline,
    )
    .await;
    let wall_time = Instant::now().saturating_duration_since(started_at);
    let original_token_count = usize::try_from(approx_tokens_from_byte_count(
        collected_output.total_bytes(),
    ))
    .unwrap_or(usize::MAX);
    let collected = CapturedStream::from(&collected_output);
    let has_exited = process.has_exited();
    let exit_code = process.exit_code();
    let response_process_id = if process_started_alive && !has_exited {
        Some(process_id)
    } else {
        manager.release_process(process_id, &process).await;
        None
    };
    if response_process_id.is_some()
        && let Some(entry) = manager
            .process_store
            .lock()
            .await
            .processes
            .get_mut(&process_id)
    {
        entry
            .initial_exec_command_active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    Ok(ExecCommandToolOutput {
        event_call_id: context.call_id,
        chunk_id: generate_chunk_id(),
        wall_time,
        raw_output: collected,
        truncation_policy: turn.model_info().truncation_policy.into(),
        max_output_tokens: None,
        process_id: response_process_id,
        exit_code,
        original_token_count: Some(original_token_count),
        hook_command: Some(cmd.to_string()),
        tool_cwd: None,
        skel_tools: false,
        complete_output: true,
        full_output_path: None,
        exit_note: None,
        twin: None,
        kept_from: Vec::new(),
    })
}

struct BlockingTerminateExecProcess {
    process_id: ProcessId,
    terminate_started: watch::Sender<bool>,
    allow_terminate: Arc<Notify>,
    wake_tx: watch::Sender<u64>,
}

impl BlockingTerminateExecProcess {
    async fn read(&self) -> Result<ReadResponse, codex_exec_server::ExecServerError> {
        Ok(ReadResponse {
            chunks: Vec::new(),
            next_seq: 1,
            exited: false,
            exit_code: None,
            closed: false,
            failure: None,
            sandbox_denied: false,
        })
    }

    async fn write(&self) -> Result<WriteResponse, codex_exec_server::ExecServerError> {
        Ok(WriteResponse {
            status: WriteStatus::Accepted,
        })
    }

    async fn terminate(&self) -> Result<(), codex_exec_server::ExecServerError> {
        let _ = self.terminate_started.send(true);
        self.allow_terminate.notified().await;
        Ok(())
    }
}

impl ExecProcess for BlockingTerminateExecProcess {
    fn process_id(&self) -> &ProcessId {
        &self.process_id
    }

    fn subscribe_wake(&self) -> watch::Receiver<u64> {
        self.wake_tx.subscribe()
    }

    fn subscribe_events(&self) -> ExecProcessEventReceiver {
        ExecProcessEventReceiver::empty()
    }

    fn read(
        &self,
        _after_seq: Option<u64>,
        _max_bytes: Option<usize>,
        _wait_ms: Option<u64>,
    ) -> ExecProcessFuture<'_, ReadResponse> {
        Box::pin(BlockingTerminateExecProcess::read(self))
    }

    fn write(&self, _chunk: Vec<u8>) -> ExecProcessFuture<'_, WriteResponse> {
        Box::pin(BlockingTerminateExecProcess::write(self))
    }

    fn signal(&self, _signal: ProcessSignal) -> ExecProcessFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn terminate(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(BlockingTerminateExecProcess::terminate(self))
    }
}

async fn blocking_terminate_unified_process(
    process_id: i32,
    terminate_started: watch::Sender<bool>,
    allow_terminate: Arc<Notify>,
) -> anyhow::Result<Arc<UnifiedExecProcess>> {
    let (wake_tx, _wake_rx) = watch::channel(0);
    Ok(Arc::new(
        UnifiedExecProcess::from_exec_server_started(
            StartedExecProcess {
                process: Arc::new(BlockingTerminateExecProcess {
                    process_id: process_id.to_string().into(),
                    terminate_started,
                    allow_terminate,
                    wake_tx,
                }),
                sandbox_type: Some(codex_sandboxing::SandboxType::None),
            },
            OutputDrainPolicy::WaitForOutputClosure,
        )
        .check_for_early_sandbox_denial()
        .await?,
    ))
}

pub(super) async fn write_stdin(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    process_id: i32,
    input: &str,
    yield_time_ms: u64,
) -> Result<ExecCommandToolOutput, UnifiedExecError> {
    let manager = &session.services.unified_exec_manager;
    let terminal = manager.resolve_terminal(process_id).await?;
    manager
        .write_stdin(
            &UnifiedExecContext::new(
                Arc::clone(session),
                crate::session::step_context::StepContext::for_test(Arc::clone(turn)),
                tokio_util::sync::CancellationToken::new(),
                "write".to_string(),
            ),
            WriteStdinRequest {
                terminal: &terminal,
                input,
                yield_time_ms,
                max_output_tokens: None,
                truncation_policy: TruncationPolicy::Tokens(10_000),
                interaction_event: None,
            },
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_persists_across_requests() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();

    let open_shell = exec_command(
        &session, &turn, "bash -i", /*yield_time_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let process_id = open_shell.process_id.expect("expected process_id");
    assert_eq!(
        session.list_background_terminals().await,
        vec![BackgroundTerminalInfo {
            item_id: "call".to_string(),
            process_id: process_id.to_string(),
            command: "bash -i".to_string(),
            cwd: cwd.into(),
            read_only: true,
        }]
    );

    write_stdin(
        &session,
        &turn,
        process_id,
        "export CODEX_INTERACTIVE_SHELL_VAR=codex\n",
        /*yield_time_ms*/ 2_500,
    )
    .await?;

    let out_2 = write_stdin(
        &session,
        &turn,
        process_id,
        "echo $CODEX_INTERACTIVE_SHELL_VAR\n",
        /*yield_time_ms*/ 2_500,
    )
    .await?;
    assert!(
        out_2
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "expected environment variable output"
    );

    assert!(session.terminate_background_terminal(process_id).await);
    assert!(!session.terminate_background_terminal(process_id).await);
    assert!(session.list_background_terminals().await.is_empty());

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multi_unified_exec_sessions() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;

    let shell_a = exec_command(
        &session, &turn, "bash -i", /*yield_time_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let session_a = shell_a.process_id.expect("expected process id");

    write_stdin(
        &session,
        &turn,
        session_a,
        "export CODEX_INTERACTIVE_SHELL_VAR=codex\n",
        /*yield_time_ms*/ 2_500,
    )
    .await?;

    let out_2 = exec_command(
        &session,
        &turn,
        "echo $CODEX_INTERACTIVE_SHELL_VAR",
        /*yield_time_ms*/ 2_500,
        /*workdir*/ None,
    )
    .await?;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(
        out_2.process_id.is_none(),
        "short command should not report a process id if it exits quickly"
    );
    assert!(
        !out_2
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "short command should run in a fresh shell"
    );

    let out_3 = write_stdin(
        &session,
        &turn,
        shell_a.process_id.expect("expected process id"),
        "echo $CODEX_INTERACTIVE_SHELL_VAR\n",
        /*yield_time_ms*/ 2_500,
    )
    .await?;
    assert!(
        out_3
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("codex"),
        "session should preserve state"
    );

    Ok(())
}

#[test_case::test_case(false; "denied after clearing terminals")]
#[test_case::test_case(true; "cancelled during approval")]
#[tokio::test]
async fn failed_launch_releases_only_its_own_id(drop_launch: bool) -> anyhow::Result<()> {
    use crate::session::tests::make_session_and_context_with_rx;
    use crate::state::ActiveTurn;
    use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
    use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;
    use codex_protocol::protocol::EventMsg;
    use codex_protocol::protocol::ReviewDecision;

    skip_if_sandbox!(Ok(()));
    let (session, turn, events) = make_session_and_context_with_rx().await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let manager = &session.services.unified_exec_manager;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
        CancellationToken::new(),
        "pending".to_string(),
    );
    let environment = turn.initial_environments.resolve_env(/*target*/ None)?;
    let prepared = ParsedExecCommand::parse(
        r#"{"cmd":"echo pending","sandbox_permissions":"require_escalated","justification":"test"}"#,
        &session,
        &context.step_context,
        environment,
    )?.prepare(ExecCommandLifetime::Interactive)?;
    let request = ExecCommandRequest {
        prepared,
        reservation: manager.reserve_process_id().await,
        network: None,
    };
    let pending_id = request.reservation.id;
    let mut launch = Box::pin(manager.exec_command(request, &context));

    // Leave the first launch queued. In the denial case, reset deterministic
    // numbering so the next command tries the same ID.
    if !drop_launch {
        session.close_unified_exec_processes().await;
    }
    let command = r#"read -r code && exit "$code""#;
    let opened = exec_command(
        &session, &turn, command, /*yield_time_ms*/ 250, /*workdir*/ None,
    )
    .await?;
    let process_id = opened.process_id.expect("running terminal");

    let approval_id = loop {
        tokio::select! {
            result = &mut launch => panic!("launch ended before approval: {result:?}"),
            event = events.recv() => if let EventMsg::ExecApprovalRequest(approval) = event?.msg {
                break approval.effective_approval_id();
            }
        }
    };
    if drop_launch {
        drop(launch);
        manager.startup_publications.close();
        manager.startup_publications.wait().await;
    } else {
        session
            .notify_approval(&approval_id, ReviewDecision::denied("test denial"))
            .await;
        let denied = launch.await.unwrap_err();
        assert!(denied.to_string().contains("test denial"), "{denied}");
    }

    // A write can yield before the shell reads its input.
    let mut response = write_stdin(&session, &turn, process_id, "42\n", MIN_YIELD_TIME_MS).await?;
    while let Some(id) = response.process_id {
        response = write_stdin(&session, &turn, id, "", MIN_EMPTY_YIELD_TIME_MS).await?;
    }
    assert_eq!(response.exit_code, Some(42));
    assert_ne!(process_id, pending_id);
    // A production draw of the first ID can now succeed.
    let store = manager.process_store.lock().await;
    assert!(store.try_reserve(pending_id).is_some());
    Ok(())
}

/// Wall time covers starting the command, and not the wait for a person's answer before it.
#[tokio::test]
async fn wall_time_runs_from_before_the_start_and_after_the_approval() -> anyhow::Result<()> {
    use crate::session::tests::make_session_and_context_with_rx;
    use crate::state::ActiveTurn;
    use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
    use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;
    use codex_protocol::protocol::EventMsg;
    use codex_protocol::protocol::ReviewDecision;

    skip_if_sandbox!(Ok(()));
    let (session, turn, events) = make_session_and_context_with_rx().await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let manager = &session.services.unified_exec_manager;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(Arc::clone(&turn)),
        CancellationToken::new(),
        "timed".to_string(),
    );
    let environment = turn.initial_environments.resolve_env(/*target*/ None)?;
    let prepared = ParsedExecCommand::parse(
        r#"{"cmd":"sleep 0.3","login":false,"yield_time_ms":30000,"sandbox_permissions":"require_escalated","justification":"test"}"#,
        &session,
        &context.step_context,
        environment,
    )?.prepare(ExecCommandLifetime::Interactive)?;
    let request = ExecCommandRequest {
        prepared,
        reservation: manager.reserve_process_id().await,
        network: None,
    };
    let mut launch = Box::pin(manager.exec_command(request, &context));
    let approval_id = loop {
        tokio::select! {
            result = &mut launch => panic!("launch ended before approval: {result:?}"),
            event = events.recv() => if let EventMsg::ExecApprovalRequest(approval) = event?.msg {
                break approval.effective_approval_id();
            }
        }
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    let approved = Instant::now();
    session
        .notify_approval(&approval_id, ReviewDecision::Approved)
        .await;
    let output = launch.await?;
    let most = approved.elapsed();
    assert_eq!(output.exit_code, Some(0));
    let wall_time = output.wall_time;
    assert!(
        wall_time >= Duration::from_millis(300) && wall_time <= most,
        "{wall_time:?} of {most:?}"
    );
    Ok(())
}

/// Whether this is a process of its own for the test called `name`, which turns Skel's read-only mode
/// on: that counts for all of a process. Where it is not, the test has run in one by then.
async fn is_alone(name: &str) -> anyhow::Result<bool> {
    const CHILD: &str = "SKEL_TEST_READ_ONLY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        return Ok(true);
    }
    let name = format!("unified_exec::tests::{name}");
    let child = tokio::process::Command::new(std::env::current_exe()?)
        .args(["--exact", &name])
        .env(CHILD, "1")
        .output()
        .await?;
    let ran = String::from_utf8_lossy(&child.stdout).contains("1 passed");
    assert!(child.status.success() && ran, "{child:?}");
    Ok(false)
}

/// Skel only: a terminal from before read-only mode takes nothing that the model writes, also where the
/// person's settings ask about no input. It can be looked at and stopped, and one that was opened in
/// the mode is used as always.
#[tokio::test]
async fn a_terminal_that_may_do_more_takes_no_input_while_read_only() -> anyhow::Result<()> {
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::tools::sandboxing::ToolError;
    use codex_features::Feature;
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::models::PermissionProfileSnapshot;

    skip_if_sandbox!(Ok(()));
    if !is_alone("a_terminal_that_may_do_more_takes_no_input_while_read_only").await? {
        return Ok(());
    }
    for asks in [false, true] {
        // The turn is one of a read-only session, and so is what it opens.
        let (session, turn, _events) = make_session_and_context_with_auth_and_config_and_rx(
            codex_login::CodexAuth::from_api_key("Test API Key"),
            Vec::new(),
            move |config| {
                let features = &mut config.features;
                features
                    .set_enabled(Feature::WriteStdinApproval, asks)
                    .unwrap();
                config
                    .permissions
                    .set_permission_profile(PermissionProfile::read_only())
                    .unwrap();
            },
        )
        .await;
        let (session, turn) = (&session, &turn);
        let manager = &session.services.unified_exec_manager;
        // It answers an interrupt, and goes on.
        let command = "trap 'echo got:interrupt' INT; \
             while :; do IFS= read -r line && echo \"got:$line\"; done";
        let open = async || {
            let opened = exec_command(session, turn, command, 250, /*workdir*/ None).await?;
            anyhow::Ok(opened.process_id.expect("a running terminal"))
        };
        // As if it was opened before the session became read-only.
        let widen = async |process_id: i32, process: Option<UnifiedExecProcess>| {
            let mut environment = turn
                .initial_environments
                .resolve_env(/*target*/ None)?
                .clone();
            environment.config_mut().permission_profile =
                PermissionProfileSnapshot::legacy(PermissionProfile::workspace_write());
            let mut store = manager.process_store.lock().await;
            let entry = store.processes.get_mut(&process_id).unwrap();
            entry.permissions = TerminalPermissions::for_launch(
                &environment,
                turn,
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            );
            if let Some(process) = process {
                entry.process = Arc::new(process);
            }
            anyhow::Ok(())
        };
        let (before, during) = (open().await?, open().await?);
        widen(before, None).await?;
        let type_in = async |process_id: i32, input: &str| {
            let result = write_stdin(session, turn, process_id, input, 1_000).await?;
            Ok::<_, UnifiedExecError>((result.raw_output.text, result.process_id))
        };
        // What comes of it, for which a busy machine may need more than the second.
        let gets = async |process_id: i32, input: &str, answer: &str| {
            let (mut text, mut runs) = type_in(process_id, input).await?;
            for _ in 0..3 {
                if runs.is_some() && !text.contains(answer) {
                    let more = type_in(process_id, "").await?;
                    text.push_str(&more.0);
                    runs = more.1;
                }
            }
            assert!(text.contains(answer), "{text}");
            anyhow::Ok(runs)
        };
        if !asks {
            gets(before, "one\n", "got:one").await?;
        }

        codex_sandboxing::confine(true);
        let refused = type_in(before, "two\n").await;
        let Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason))) = refused else {
            panic!("{refused:?}");
        };
        assert!(reason.starts_with("read-only mode is on"), "{reason}");
        gets(during, "three\n", "got:three").await?;
        let listed = session.list_background_terminals().await.into_iter();
        let mut listed: Vec<_> = listed.map(|own| (own.process_id, own.read_only)).collect();
        listed.sort_by_key(|(_, read_only)| *read_only);
        assert_eq!(
            listed,
            [(before.to_string(), false), (during.to_string(), true)]
        );

        // Nothing of it came there, and the command does not get to answer the interrupt either.
        let (text, process_id) = type_in(before, "").await?;
        assert_eq!((text.as_str(), process_id), ("", Some(before)));
        let (text, process_id) = type_in(before, "\u{3}").await?;
        assert!(!text.contains("got:") && process_id.is_none(), "{text}");
        assert!(manager.resolve_terminal(before).await.is_err());
        let runs = gets(during, "\u{3}", "got:interrupt").await?;
        assert_eq!(runs, Some(during));
        assert!(session.terminate_background_terminal(during).await);

        // One on another machine has ended once that machine says so.
        for fails in [None, Some("no route".to_string())] {
            let process_id = open().await?;
            let status = WriteStatus::Accepted;
            let remote =
                super::process_tests::remote_process(status, fails.clone(), SandboxType::None);
            widen(process_id, Some(remote.await)).await?;
            let stopped = type_in(process_id, "\u{3}").await;
            match fails {
                None => assert!(matches!(stopped, Ok((_, None))), "{stopped:?}"),
                Some(_) => assert!(
                    matches!(stopped, Err(UnifiedExecError::ProcessFailed { .. })),
                    "{stopped:?}"
                ),
            }
        }
        codex_sandboxing::confine(false);
    }
    Ok(())
}

/// Skel only: read-only was turned on while a command waited for its yes, or while it had been given
/// more than its sandbox.
#[tokio::test]
async fn a_command_that_read_only_overtakes_does_not_run() -> anyhow::Result<()> {
    use crate::environment_selection::TurnEnvironmentState;
    use crate::session::step_context::StepContext;
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::state::ActiveTurn;
    use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
    use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;
    use codex_features::Feature;
    use codex_protocol::models::AdditionalPermissionProfile;
    use codex_protocol::models::FileSystemPermissions;
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::models::PermissionProfileSnapshot;
    use codex_protocol::protocol::EventMsg;
    use codex_protocol::protocol::ReviewDecision;

    skip_if_sandbox!(Ok(()));
    if !is_alone("a_command_that_read_only_overtakes_does_not_run").await? {
        return Ok(());
    }
    let (session, turn, events) = make_session_and_context_with_auth_and_config_and_rx(
        codex_login::CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            config.features.enable(Feature::SkelTools).unwrap();
            config.permissions.approval_policy = crate::config::Constrained::allow_any(
                codex_protocol::protocol::AskForApproval::OnRequest,
            );
        },
    )
    .await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let manager = &session.services.unified_exec_manager;
    let folder = tempfile::tempdir()?;
    let (session, turn) = (&session, &turn);
    let launch = async |step: Arc<StepContext>, made: PathBuf, asks: bool, goes_on: bool| {
        let mut arguments = serde_json::json!({"cmd": format!("touch {}", made.display())});
        if asks {
            arguments["sandbox_permissions"] = "require_escalated".into();
            arguments["justification"] = "May I?".into();
        }
        let context = UnifiedExecContext::new(
            Arc::clone(session),
            step,
            CancellationToken::new(),
            made.display().to_string(),
        );
        let environment = context
            .step_context
            .environments
            .resolve_env(/*target*/ None)?;
        let prepared = ParsedExecCommand::parse(
            &arguments.to_string(),
            session,
            &context.step_context,
            environment,
        )?
        .prepare(ExecCommandLifetime::Interactive)?;
        let request = ExecCommandRequest {
            prepared,
            reservation: manager.reserve_process_id().await,
            network: None,
        };
        let mut launch = Box::pin(manager.exec_command(request, &context));
        if asks {
            let id = loop {
                tokio::select! {
                    result = &mut launch => panic!("it ended before the question: {result:?}"),
                    event = events.recv() => if let EventMsg::ExecApprovalRequest(asked) = event?.msg {
                        break asked.effective_approval_id();
                    }
                }
            };
            codex_sandboxing::confine(!goes_on);
            session.notify_approval(&id, ReviewDecision::Approved).await;
        }
        anyhow::Ok((launch.await.map(drop), made.exists()))
    };
    let refused = |(result, made): (Result<(), UnifiedExecError>, bool)| {
        let Err(UnifiedExecError::Refused(reason)) = result else {
            panic!("{result:?}");
        };
        assert!(
            reason.starts_with("read-only mode was turned on"),
            "{reason}"
        );
        assert!(!made);
    };
    let step = |profile: PermissionProfile| {
        let mut step = StepContext::for_test(Arc::clone(turn));
        let own = Arc::get_mut(&mut step).expect("nobody else has the step");
        let [TurnEnvironmentState::Ready(environment)] =
            own.environments.environments.as_mut_slice()
        else {
            panic!("one environment");
        };
        environment.config_mut().permission_profile = PermissionProfileSnapshot::legacy(profile);
        step
    };
    let writes = || step(PermissionProfile::workspace_write());
    let path = |name: &str| folder.path().join(name);

    let (result, made) = launch(
        writes(),
        path("allowed"),
        /*asks*/ true,
        /*goes_on*/ true,
    )
    .await?;
    assert!(result.is_ok() && made, "{result:?}");
    refused(
        launch(
            writes(),
            path("overtaken"),
            /*asks*/ true,
            /*goes_on*/ false,
        )
        .await?,
    );

    // It is on. A step from before has its old sandbox, and no question is asked.
    refused(
        launch(
            writes(),
            path("older"),
            /*asks*/ false,
            /*goes_on*/ false,
        )
        .await?,
    );

    // One with the narrowed sandbox, in a turn that was given more.
    let narrowed = step(PermissionProfile::read_only());
    let grant = AdditionalPermissionProfile {
        file_system: Some(FileSystemPermissions::from_read_write_roots(
            /*read*/ None,
            Some(vec![AbsolutePathBuf::try_from(folder.path())?]),
        )),
        ..Default::default()
    };
    let environment = narrowed.environments.resolve_env(/*target*/ None)?;
    let id = environment.selection.environment_id.clone();
    turn.record_granted_permissions(&id, grant, /*strict_auto_review*/ false);
    refused(
        launch(
            narrowed,
            path("granted"),
            /*asks*/ false,
            /*goes_on*/ false,
        )
        .await?,
    );
    Ok(())
}

/// A session whose commands run without a sandbox and without a question, with Skel's tools or Codex's.
async fn session_with_tools_of(skel: bool) -> (Arc<Session>, Arc<TurnContext>) {
    use codex_protocol::models::PermissionProfile;
    use codex_protocol::protocol::AskForApproval;

    let (session, turn, _events) =
        crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
            codex_login::CodexAuth::from_api_key("Test API Key"),
            Vec::new(),
            move |config| {
                config
                    .features
                    .set_enabled(codex_features::Feature::SkelTools, skel)
                    .expect("feature");
                config
                    .permissions
                    .set_permission_profile(PermissionProfile::Disabled)
                    .expect("permissions");
                config.permissions.approval_policy =
                    codex_config::Constrained::allow_any(AskForApproval::Never);
            },
        )
        .await;
    (session, turn)
}

/// Calls the command tool with these arguments. The person writes a message once `message` is over.
async fn run_until_message(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    arguments: &str,
    message: impl Future<Output = ()> + Send + 'static,
) -> (Duration, ExecCommandToolOutput) {
    use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
    use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;

    let manager = &session.services.unified_exec_manager;
    let (context, _said) = context_with_message(session, turn, message);
    let environment = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .expect("default environment");
    let prepared = ParsedExecCommand::parse(arguments, session, &context.step_context, environment)
        .expect("arguments")
        .prepare(ExecCommandLifetime::Interactive)
        .expect("command");
    let request = ExecCommandRequest {
        prepared,
        reservation: manager.reserve_process_id().await,
        network: None,
    };
    let started = Instant::now();
    let output = manager.exec_command(request, &context).await;
    (started.elapsed(), output.expect("result"))
}

/// The context of a call during which the person writes a message once `message` is over. It is never
/// written if the task that comes with it is dropped before.
fn context_with_message(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    message: impl Future<Output = ()> + Send + 'static,
) -> (UnifiedExecContext, tokio_util::task::AbortOnDropHandle<()>) {
    let step = crate::session::step_context::StepContext::for_test(Arc::clone(turn));
    let wrote = step.preempt.clone().expect("a message can preempt");
    let said = tokio::spawn(async move {
        message.await;
        wrote.cancel();
    });
    let context = UnifiedExecContext::new(
        Arc::clone(session),
        step,
        CancellationToken::new(),
        "call".to_string(),
    );
    (context, tokio_util::task::AbortOnDropHandle::new(said))
}

/// The model reads a message with the next request, which comes only after the call. So neither half a
/// minute for a command nor five for a server may be between them. The command goes on meanwhile.
#[tokio::test]
async fn a_message_ends_the_wait_for_a_command_and_not_the_command() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));
    const SOON: Duration = Duration::from_millis(400);
    const LONG: Duration = Duration::from_secs(10);
    let (session, turn) = session_with_tools_of(/*skel*/ true).await;
    let manager = &session.services.unified_exec_manager;
    let folder = tempfile::tempdir()?;
    // It would be waited for to the end otherwise. One of them never stops to write.
    for command in ["sleep 20", "yes"] {
        let mark = folder.path().join(command);
        let before = format!("echo before; touch '{}'; {command}", mark.display());
        let arguments = serde_json::json!({"cmd": before, "login": false}).to_string();
        let message = async move {
            while !mark.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let (took, output) = run_until_message(&session, &turn, &arguments, message).await;
        assert!(took < LONG, "{command}: {took:?}");
        assert!(output.raw_output.text.starts_with("before\n"), "{command}");
        assert_eq!(output.exit_code, None, "{command}");
        let process_id = output.process_id.expect("the command goes on");

        // The same while the model waits for it, and for what a command left running.
        let terminal = manager.resolve_terminal(process_id).await?;
        assert!(terminal.command_runs());
        let (took, poll) = wait_until_message(&session, &turn, &terminal, SOON).await;
        assert!(took >= SOON && took < LONG, "{command}: {took:?}");
        assert_eq!(poll.process_id, Some(process_id), "{command}");
        assert!(manager.terminate_process(process_id).await);
    }
    let arguments = r#"{"cmd":"sleep 20 & echo up","login":false}"#;
    let message = tokio::time::sleep(LONG);
    let (took, output) = run_until_message(&session, &turn, arguments, message).await;
    assert!(took < LONG, "{took:?}");
    assert_eq!(output.exit_code, Some(0));
    let process_id = output.process_id.expect("something is left running");
    let terminal = manager.resolve_terminal(process_id).await?;
    assert!(!terminal.command_runs());
    let (took, _) = wait_until_message(&session, &turn, &terminal, SOON).await;
    assert!(took >= SOON && took < LONG, "{took:?}");
    session.close_unified_exec_processes().await;

    // Codex's own tools wait for as long as they were told.
    let (session, turn) = session_with_tools_of(/*skel*/ false).await;
    let arguments = r#"{"cmd":"sleep 20","login":false,"yield_time_ms":1000}"#;
    let message = std::future::ready(());
    let (took, _) = run_until_message(&session, &turn, arguments, message).await;
    assert!(took >= Duration::from_secs(1), "{took:?}");
    session.close_unified_exec_processes().await;
    Ok(())
}

async fn wait_until_message(
    session: &Arc<Session>,
    turn: &Arc<TurnContext>,
    terminal: &TerminalSession,
    message: Duration,
) -> (Duration, ExecCommandToolOutput) {
    let (context, _said) = context_with_message(session, turn, tokio::time::sleep(message));
    let request = WriteStdinRequest {
        terminal,
        input: "",
        yield_time_ms: DEFAULT_MAX_BACKGROUND_TERMINAL_TIMEOUT_MS,
        max_output_tokens: None,
        truncation_policy: turn.model_info().truncation_policy.into(),
        interaction_event: None,
    };
    let started = Instant::now();
    let manager = &session.services.unified_exec_manager;
    let output = manager.write_stdin(&context, request).await;
    (started.elapsed(), output.expect("result"))
}

/// An error stands under the step it belongs to, and not after what came later.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_model_reads_output_and_errors_in_the_order_they_were_written() {
    skip_if_sandbox!();
    let (session, turn) = session_with_tools_of(/*skel*/ true).await;
    let command = "for i in $(seq 300); do echo out$i; echo err$i >&2; done";
    let arguments = serde_json::json!({"cmd": command, "login": false}).to_string();
    let no_message = std::future::pending();
    let (_, output) = run_until_message(&session, &turn, &arguments, no_message).await;
    let expected = (1..=300)
        .map(|i| format!("out{i}\nerr{i}\n"))
        .collect::<String>();
    assert_eq!(output.raw_output.text, expected);
}

/// A call that names no time waits for Skel's or for Codex's, and both end with the command.
#[tokio::test]
async fn skel_waits_longer_for_a_command_that_runs() -> anyhow::Result<()> {
    use crate::tools::handlers::unified_exec::preparation::ExecCommandLifetime;
    use crate::tools::handlers::unified_exec::preparation::ParsedExecCommand;

    for (skel, expected) in [(true, 30_000), (false, 10_000)] {
        let (session, turn) = session_with_tools_of(skel).await;
        let step = crate::session::step_context::StepContext::for_test(Arc::clone(&turn));
        let environment = turn.initial_environments.resolve_env(/*target*/ None)?;
        for (arguments, expected) in [
            (r#"{"cmd":"true"}"#, expected),
            (r#"{"cmd":"true","yield_time_ms":500}"#, 500),
        ] {
            let prepared = ParsedExecCommand::parse(arguments, &session, &step, environment)?
                .prepare(ExecCommandLifetime::Interactive)?;
            assert_eq!(prepared.yield_time_ms, expected, "{skel} {arguments}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn unified_exec_timeouts() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    const TEST_VAR_VALUE: &str = "unified_exec_var_123";

    let (session, turn) = test_session_and_turn().await;

    let open_shell = exec_command(
        &session, &turn, "bash -i", /*yield_time_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let process_id = open_shell.process_id.expect("expected process id");

    write_stdin(
        &session,
        &turn,
        process_id,
        format!("export CODEX_INTERACTIVE_SHELL_VAR={TEST_VAR_VALUE}\n").as_str(),
        /*yield_time_ms*/ 2_500,
    )
    .await?;

    let out_2 = write_stdin(
        &session,
        &turn,
        process_id,
        "sleep 5 && echo $CODEX_INTERACTIVE_SHELL_VAR\n",
        /*yield_time_ms*/ 10,
    )
    .await?;
    assert!(
        !out_2
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains(TEST_VAR_VALUE),
        "timeout too short should yield incomplete output"
    );

    tokio::time::sleep(Duration::from_secs(7)).await;

    let out_3 = write_stdin(&session, &turn, process_id, "", /*yield_time_ms*/ 100).await?;

    assert!(
        out_3
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains(TEST_VAR_VALUE),
        "subsequent poll should retrieve output"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_pause_blocks_yield_timeout() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;
    let elicitation = session.services.elicitations.register();

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        drop(elicitation);
    });

    let started = tokio::time::Instant::now();
    let response = exec_command(
        &session,
        &turn,
        "sleep 1 && echo unified-exec-done",
        /*yield_time_ms*/ 250,
        /*workdir*/ None,
    )
    .await?;

    assert!(
        started.elapsed() >= Duration::from_secs(2),
        "pause should block the unified exec yield timeout"
    );
    assert!(
        response
            .truncated_output(DEFAULT_MAX_OUTPUT_TOKENS)
            .contains("unified-exec-done"),
        "exec_command should wait for output after the pause lifts"
    );
    assert!(
        response.process_id.is_none(),
        "completed command should not leave a background process"
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reusing_completed_process_returns_unknown_process() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));

    let (session, turn) = test_session_and_turn().await;

    let open_shell = exec_command(
        &session, &turn, "bash -i", /*yield_time_ms*/ 2_500, /*workdir*/ None,
    )
    .await?;
    let process_id = open_shell.process_id.expect("expected process id");

    tokio::time::timeout(Duration::from_secs(/*secs*/ 10), async {
        let mut response = write_stdin(
            &session, &turn, process_id, "exit\n", /*yield_time_ms*/ 2_500,
        )
        .await?;
        while response.process_id.is_some() {
            response = write_stdin(&session, &turn, process_id, "", /*yield_time_ms*/ 100).await?;
        }
        anyhow::Ok(())
    })
    .await??;

    let err = write_stdin(&session, &turn, process_id, "", /*yield_time_ms*/ 100)
        .await
        .expect_err("expected unknown process error");

    match err {
        UnifiedExecError::UnknownProcessId { process_id: err_id } => {
            assert_eq!(err_id, process_id, "process id should match request");
        }
        other => panic!("expected UnknownProcessId, got {other:?}"),
    }

    assert!(
        session
            .services
            .unified_exec_manager
            .process_store
            .lock()
            .await
            .processes
            .is_empty()
    );

    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminating_initial_exec_command_rechecks_initial_response_state() -> anyhow::Result<()> {
    let (session, turn) = test_session_and_turn().await;
    let manager = &session.services.unified_exec_manager;
    let reservation = manager.reserve_process_id().await;
    let process_id = reservation.id;
    let (terminate_started_tx, mut terminate_started_rx) = watch::channel(false);
    let allow_terminate = Arc::new(Notify::new());
    let process = blocking_terminate_unified_process(
        process_id,
        terminate_started_tx,
        Arc::clone(&allow_terminate),
    )
    .await?;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    manager.process_store.lock().await.processes.insert(
        process_id,
        ProcessEntry {
            process,
            plugin_metrics_sidecar: None,
            call_id: "call".to_string(),
            process_id,
            cwd: cwd.into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            hook_command: "sleep 60".to_string(),
            tty: true,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment"),
                &turn,
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            network_approval: None,
            session: Arc::downgrade(&session),
            last_used: Instant::now(),
        },
    );

    let terminate_task = tokio::spawn({
        let session = Arc::clone(&session);
        async move { session.terminate_background_terminal(process_id).await }
    });
    tokio::time::timeout(
        Duration::from_secs(2),
        terminate_started_rx.wait_for(|started| *started),
    )
    .await
    .expect("terminate should start")
    .expect("terminate signal sender should stay open");

    {
        let mut store = manager.process_store.lock().await;
        let entry = store
            .processes
            .get_mut(&process_id)
            .expect("process should remain stored until initial response returns");
        entry
            .initial_exec_command_active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    // Retain the release even if the sole termination waiter has not registered yet.
    allow_terminate.notify_one();
    let terminated = tokio::time::timeout(Duration::from_secs(2), terminate_task)
        .await
        .expect("terminate should finish")
        .expect("terminate task should not panic");
    assert!(terminated);
    assert!(
        !manager
            .process_store
            .lock()
            .await
            .processes
            .contains_key(&process_id)
    );

    Ok(())
}

#[test_case::test_case(false; "terminal removed")]
#[test_case::test_case(true; "session id reused")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn terminating_during_stdin_poll_returns_exited_response(
    reuse_id: bool,
) -> anyhow::Result<()> {
    let (session, turn) = test_session_and_turn().await;
    let manager = &session.services.unified_exec_manager;
    let reservation = manager.reserve_process_id().await;
    let process_id = reservation.id;
    let (terminate_started_tx, mut terminate_started_rx) = watch::channel(false);
    let allow_terminate = Arc::new(Notify::new());
    let process = blocking_terminate_unified_process(
        process_id,
        terminate_started_tx,
        Arc::clone(&allow_terminate),
    )
    .await?;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    let last_used = Instant::now() - Duration::from_secs(1);
    manager.process_store.lock().await.processes.insert(
        process_id,
        ProcessEntry {
            process: Arc::clone(&process),
            plugin_metrics_sidecar: None,
            call_id: "call".to_string(),
            process_id,
            cwd: cwd.into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hook_command: "sleep 60".to_string(),
            tty: true,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: TerminalPermissions::for_launch(
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment"),
                &turn,
                TerminalSandboxSource::Native,
                SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            network_approval: None,
            session: Arc::downgrade(&session),
            last_used,
        },
    );

    let poll_task = tokio::spawn({
        let session = Arc::clone(&session);
        let turn = Arc::clone(&turn);
        async move {
            write_stdin(
                &session, &turn, process_id, "", /*yield_time_ms*/ 60_000,
            )
            .await
        }
    });
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let poll_started = manager
                .process_store
                .lock()
                .await
                .processes
                .get(&process_id)
                .is_some_and(|entry| entry.last_used != last_used);
            if poll_started {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("poll should clone process handles");

    if reuse_id {
        let replacement = super::process_tests::remote_process(
            WriteStatus::Accepted,
            /*terminate_error*/ None,
            SandboxType::None,
        )
        .await;
        let mut store = manager.process_store.lock().await;
        let entry = store.processes.get_mut(&process_id).unwrap();
        entry.process = Arc::new(replacement);
        entry.call_id = "replacement".into();
    } else {
        manager.release_process(process_id, &process).await;
    }
    process.terminate_gracefully().await;
    tokio::time::timeout(
        Duration::from_secs(2),
        terminate_started_rx.wait_for(|started| *started),
    )
    .await??;
    assert!(!process.cancellation_token().is_cancelled());
    allow_terminate.notify_one();

    let output = tokio::time::timeout(Duration::from_secs(2), poll_task)
        .await
        .expect("poll should finish")
        .expect("poll task should not panic")?;
    assert_eq!(
        (output.process_id, output.event_call_id.as_str()),
        (None, "call")
    );
    assert_eq!(
        manager
            .process_store
            .lock()
            .await
            .processes
            .contains_key(&process_id),
        reuse_id
    );

    Ok(())
}

#[test_case::test_case(false; "pipe")]
#[cfg_attr(target_os = "linux", test_case::test_case(true; "PTY with non-UTF-8 sandbox launcher"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn completed_local_commands_preserve_exit_code(tty: bool) -> anyhow::Result<()> {
    let (_, turn) = make_session_and_context().await;
    #[allow(deprecated)]
    let cwd = turn.cwd.clone();
    let request = test_exec_request(
        &turn,
        vec!["bash".to_string(), "-lc".to_string(), "exit 17".to_string()],
        cwd.clone(),
        shell_env(),
    );
    #[cfg(target_os = "linux")]
    let dir = tempfile::tempdir()?;
    #[cfg(target_os = "linux")]
    let request = if tty {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        // The probe stands in for the configured helper. The lossy spelling names a different executable.
        let helper = dir.path().join(OsStr::from_bytes(b"helper-\xff"));
        std::fs::write(&helper, "#!/bin/sh\nexit 17\n")?;
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        std::os::unix::fs::symlink("/bin/false", helper.to_string_lossy().as_ref())?;
        crate::exec::build_exec_request(
            crate::exec::ExecParams {
                command: vec!["/bin/false".to_owned()],
                cwd: cwd.clone(),
                expiration: request.expiration,
                capture_policy: request.capture_policy,
                env: shell_env(),
                network: None,
                network_environment_id: None,
                sandbox_permissions: SandboxPermissions::UseDefault,
                windows_sandbox_level: turn.windows_sandbox_level,
                justification: None,
                arg0: None,
            },
            &codex_protocol::models::PermissionProfile::read_only(),
            &cwd,
            &[],
            &Some(helper),
            /*codex_self_exe*/ &None,
            SandboxType::None,
            /*use_legacy_landlock*/ false,
        )
        .await?
        .into_exec_request()
    } else {
        request
    };

    let environment = codex_exec_server::Environment::default_for_tests();
    let process = UnifiedExecProcessManager::default()
        .open_session_with_prepared_exec_env(
            /*process_id*/ 1234,
            &request,
            /*tool_ctx*/ None,
            /*keep_background*/ false,
            codex_sandboxing::WindowsSandboxProxySettingsMode::Reconcile,
            codex_exec_server::ExecStartOptions::default(),
            tty,
            &environment,
        )
        .await?;

    if !process.has_exited() {
        let exit_signal = process.cancellation_token();
        assert!(
            tokio::time::timeout(Duration::from_secs(2), exit_signal.cancelled())
                .await
                .is_ok(),
            "process did not report exit within timeout"
        );
    }

    assert!(process.has_exited());
    assert_eq!(process.exit_code(), Some(17));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unified_exec_uses_remote_exec_server_when_configured() -> anyhow::Result<()> {
    skip_if_sandbox!(Ok(()));
    skip_if_no_remote_env!(Ok(()));

    let remote_test_env = remote_test_env().await?;
    let (_, turn) = make_session_and_context().await;
    let request = test_exec_request(
        &turn,
        vec!["bash".to_string(), "-i".to_string()],
        remote_test_env.cwd().clone(),
        shell_env(),
    );

    let manager = UnifiedExecProcessManager::default();
    let process = manager
        .open_session_with_prepared_exec_env(
            /*process_id*/ 1234,
            &request,
            /*tool_ctx*/ None,
            /*keep_background*/ false,
            codex_sandboxing::WindowsSandboxProxySettingsMode::Reconcile,
            codex_exec_server::ExecStartOptions::default(),
            /*tty*/ true,
            remote_test_env.environment(),
        )
        .await?;

    process.write(b"printf 'remote-unified-exec\\n'\n").await?;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let collected = UnifiedExecProcessManager::collect_output_until_deadline(
        process.output_handles(),
        /*pause_state*/ None,
        Instant::now() + Duration::from_millis(2_500),
    )
    .await
    .to_bytes_with_omission_marker();

    assert!(String::from_utf8_lossy(&collected).contains("remote-unified-exec"));
    Ok(())
}

#[tokio::test]
async fn stdin_approval_preserves_the_reviewed_terminal() -> anyhow::Result<()> {
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::state::ActiveTurn;
    use crate::tools::sandboxing::ToolError;
    use codex_features::Feature;
    use codex_protocol::config_types::ApprovalsReviewer;
    use codex_protocol::protocol::AskForApproval;
    use codex_protocol::protocol::EventMsg;
    use codex_protocol::protocol::ReviewDecision;

    skip_if_sandbox!(Ok(()));
    let (session, mut turn, events) = make_session_and_context_with_auth_and_config_and_rx(
        codex_login::CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            config.features.enable(Feature::WriteStdinApproval).unwrap();
            config.permissions.approval_policy =
                crate::config::Constrained::allow_any(AskForApproval::OnRequest);
            config.approvals_reviewer = ApprovalsReviewer::AutoReview;
        },
    )
    .await;
    *session.active_turn.lock().await = Some(ActiveTurn::default());
    let manager = &session.services.unified_exec_manager;
    let command = "while IFS= read -r line; do printf 'received:%s\\n' \"$line\"; done";
    let opened = exec_command(
        &session, &turn, command, /*yield_time_ms*/ 250, /*workdir*/ None,
    )
    .await?;
    let process_id = opened.process_id.expect("running terminal");
    let cwd = PathUri::parse("file:///C:/workspace")?;
    {
        let mut store = manager.process_store.lock().await;
        let entry = store.processes.get_mut(&process_id).unwrap();
        entry.permissions = TerminalPermissions::for_launch(
            turn.initial_environments
                .resolve_env(/*target*/ None)
                .expect("turn environment"),
            &turn,
            TerminalSandboxSource::Native,
            SandboxPermissions::RequireEscalated,
            /*additional_permissions*/ None,
            /*internal_permissions*/ None,
        );
        entry.environment_id = "unselected-executor".to_string();
        entry.cwd = cwd.clone();
    }
    let original = manager.resolve_terminal(process_id).await?;
    assert_eq!(original.environment_id, "unselected-executor");
    // Empty polling must complete without an approval response.
    // The test deadline must allow the minimum empty-poll wait.
    tokio::time::timeout(
        Duration::from_millis(MIN_EMPTY_YIELD_TIME_MS) + Duration::from_secs(/*secs*/ 5),
        write_stdin(&session, &turn, process_id, "", /*yield_time_ms*/ 250),
    )
    .await??;
    let input = "rejected\n";
    let denied = write_stdin(
        &session, &turn, process_id, input, /*yield_time_ms*/ 250,
    )
    .await;
    assert!(
        matches!(denied, Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
        if reason.contains("select it before retrying"))
    );
    Arc::make_mut(&mut Arc::get_mut(&mut turn).unwrap().config).approvals_reviewer =
        ApprovalsReviewer::User;
    assert!(matches!(
        write_stdin(&session, &turn, process_id, input, /*yield_time_ms*/ 250).await,
        Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
            if reason.contains("select it before retrying")
    ));
    manager
        .process_store
        .lock()
        .await
        .processes
        .get_mut(&process_id)
        .unwrap()
        .environment_id = turn
        .initial_environments
        .resolve_env(/*target*/ None)
        .unwrap()
        .selection
        .environment_id
        .clone();
    for (input, decision) in [
        ("rejected\n", ReviewDecision::denied("test denial")),
        ("accepted\n", ReviewDecision::Approved),
        ("replace\n", ReviewDecision::Approved),
    ] {
        let review = async {
            loop {
                let EventMsg::ExecApprovalRequest(approval) = events.recv().await?.msg else {
                    continue;
                };
                assert_eq!(
                    (
                        approval.call_id.as_str(),
                        approval.approval_id.as_deref(),
                        approval.cwd
                    ),
                    ("call", Some("write"), cwd.clone().into())
                );
                assert!(
                    original
                        .process
                        .interaction_lock()
                        .try_lock_owned()
                        .is_err()
                );
                if input == "replace\n" {
                    let replacement = super::process_tests::remote_process(
                        WriteStatus::Accepted,
                        /*terminate_error*/ None,
                        SandboxType::None,
                    )
                    .await;
                    let mut store = manager.process_store.lock().await;
                    store.processes.get_mut(&process_id).unwrap().process = Arc::new(replacement);
                }
                session.notify_approval("write", decision).await;
                return anyhow::Ok(());
            }
        };
        let (result, reviewed) = tokio::time::timeout(Duration::from_secs(/*secs*/ 5), async {
            tokio::join!(
                write_stdin(
                    &session, &turn, process_id, input, /*yield_time_ms*/ 250
                ),
                review
            )
        })
        .await?;
        reviewed?;
        match input {
            "rejected\n" => assert!(matches!(result, Err(UnifiedExecError::StdinApproval(_)))),
            "accepted\n" => {
                let output = result?.truncated_output(DEFAULT_MAX_OUTPUT_TOKENS);
                assert!(output.contains("received:accepted"), "{output}");
                assert!(!output.contains("received:rejected"), "{output}");
            }
            _ => assert!(
                matches!(result, Err(UnifiedExecError::UnknownProcessId { process_id: id }) if id == process_id)
            ),
        }
        assert!(original.process.interaction_lock().try_lock_owned().is_ok());
    }
    // Reusing the numeric ID must also reject a subsequent write to the original terminal.
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        crate::session::step_context::StepContext::for_test(turn),
        tokio_util::sync::CancellationToken::new(),
        "stale".to_string(),
    );
    let stale = manager
        .write_stdin(
            &context,
            WriteStdinRequest {
                terminal: &original,
                input: "",
                yield_time_ms: 250,
                max_output_tokens: None,
                truncation_policy: TruncationPolicy::Tokens(10_000),
                interaction_event: None,
            },
        )
        .await;
    assert!(
        matches!(stale, Err(UnifiedExecError::UnknownProcessId { process_id: id }) if id == process_id)
    );
    original.process.terminate();
    assert!(session.terminate_background_terminal(process_id).await);
    Ok(())
}

/// A queued write observes strict review enabled on its captured step while waiting
/// for another terminal interaction to finish.
#[tokio::test]
async fn stdin_approval_observes_strict_review_enabled_while_queued() -> anyhow::Result<()> {
    use crate::session::step_context::StepContext;
    use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
    use crate::tools::sandboxing::ToolError;
    use codex_features::Feature;

    skip_if_sandbox!(Ok(()));
    let (session, turn, _events) = make_session_and_context_with_auth_and_config_and_rx(
        codex_login::CodexAuth::from_api_key("Test API Key"),
        Vec::new(),
        |config| {
            config.features.enable(Feature::WriteStdinApproval).unwrap();
        },
    )
    .await;
    let manager = &session.services.unified_exec_manager;
    let opened = exec_command(
        &session, &turn, "cat", /*yield_time_ms*/ 250, /*workdir*/ None,
    )
    .await?;
    let process_id = opened.process_id.expect("running terminal");
    let terminal = manager.resolve_terminal(process_id).await?;
    let context = UnifiedExecContext::new(
        Arc::clone(&session),
        StepContext::for_test(turn),
        tokio_util::sync::CancellationToken::new(),
        "write".to_string(),
    );
    let interaction = terminal.process.interaction_lock().lock_owned().await;
    let mut queued = Box::pin(manager.write_stdin(
        &context,
        WriteStdinRequest {
            terminal: &terminal,
            // NUL input must be rejected when strict review becomes required.
            input: "\0",
            yield_time_ms: 250,
            max_output_tokens: None,
            truncation_policy: TruncationPolicy::Tokens(10_000),
            interaction_event: None,
        },
    ));
    let mut task_context = std::task::Context::from_waker(futures::task::noop_waker_ref());
    assert!(queued.as_mut().poll(&mut task_context).is_pending());
    context.step_context.turn.record_granted_permissions(
        codex_exec_server::LOCAL_ENVIRONMENT_ID,
        Default::default(),
        /*strict_auto_review*/ true,
    );
    drop(interaction);
    assert!(matches!(
        queued.await,
        Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason)))
            if reason.contains("NUL byte")
    ));
    assert!(session.terminate_background_terminal(process_id).await);
    Ok(())
}
