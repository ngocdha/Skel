#![cfg(test)]

use super::process::OutputDrainPolicy;
use super::process::UnifiedExecProcess;
use crate::unified_exec::UnifiedExecError;
use codex_exec_server::ExecOutputStream;
use codex_exec_server::ExecProcess;
use codex_exec_server::ExecProcessEventReceiver;
use codex_exec_server::ExecProcessFuture;
use codex_exec_server::ExecServerError;
use codex_exec_server::ProcessId;
use codex_exec_server::ProcessSignal;
use codex_exec_server::ReadResponse;
use codex_exec_server::StartedExecProcess;
use codex_exec_server::WriteResponse;
use codex_exec_server::WriteStatus;
use pretty_assertions::assert_eq;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::sync::mpsc;
use tokio::sync::watch;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Cleanup {
    Terminate,
    AbandonStart,
}

struct MockExecProcess {
    process_id: ProcessId,
    write_response: WriteResponse,
    read_responses: Mutex<VecDeque<ReadResponse>>,
    terminate_error: Option<String>,
    wake_tx: watch::Sender<u64>,
    cleanup: mpsc::UnboundedSender<Cleanup>,
}

impl MockExecProcess {
    async fn read(&self) -> Result<ReadResponse, ExecServerError> {
        Ok(self
            .read_responses
            .lock()
            .await
            .pop_front()
            .unwrap_or(ReadResponse {
                chunks: Vec::new(),
                next_seq: 1,
                exited: false,
                exit_code: None,
                closed: false,
                failure: None,
                sandbox_denied: false,
            }))
    }

    async fn terminate(&self) -> Result<(), ExecServerError> {
        let _ = self.cleanup.send(Cleanup::Terminate);
        if let Some(message) = &self.terminate_error {
            return Err(ExecServerError::Protocol(message.clone()));
        }
        Ok(())
    }
}

impl ExecProcess for MockExecProcess {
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
        Box::pin(MockExecProcess::read(self))
    }

    fn write(&self, _chunk: Vec<u8>) -> ExecProcessFuture<'_, WriteResponse> {
        Box::pin(async { Ok(self.write_response.clone()) })
    }

    fn signal(&self, _signal: ProcessSignal) -> ExecProcessFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn terminate(&self) -> ExecProcessFuture<'_, ()> {
        Box::pin(MockExecProcess::terminate(self))
    }

    fn abandon_start(self: Arc<Self>) {
        let _ = self.cleanup.send(Cleanup::AbandonStart);
    }
}

fn remote_start(
    write_status: WriteStatus,
    terminate_error: Option<String>,
    sandbox_type: impl Into<Option<codex_sandboxing::SandboxType>>,
) -> (StartedExecProcess, mpsc::UnboundedReceiver<Cleanup>) {
    let (wake_tx, _wake_rx) = watch::channel(0);
    let (cleanup, observed) = mpsc::unbounded_channel();
    let started = StartedExecProcess {
        process: Arc::new(MockExecProcess {
            process_id: "test-process".to_string().into(),
            write_response: WriteResponse {
                status: write_status,
            },
            read_responses: Mutex::new(VecDeque::new()),
            terminate_error,
            wake_tx,
            cleanup,
        }),
        sandbox_type: sandbox_type.into(),
    };

    (started, observed)
}

pub(super) async fn remote_process(
    write_status: WriteStatus,
    terminate_error: Option<String>,
    sandbox_type: impl Into<Option<codex_sandboxing::SandboxType>>,
) -> UnifiedExecProcess {
    remote_process_with_cleanup(write_status, terminate_error, sandbox_type)
        .await
        .0
}

pub(super) async fn remote_process_with_cleanup(
    write_status: WriteStatus,
    terminate_error: Option<String>,
    sandbox_type: impl Into<Option<codex_sandboxing::SandboxType>>,
) -> (UnifiedExecProcess, mpsc::UnboundedReceiver<Cleanup>) {
    let (started, observed) = remote_start(write_status, terminate_error, sandbox_type);
    let process = UnifiedExecProcess::from_exec_server_started(
        started,
        OutputDrainPolicy::WaitForOutputClosure,
    )
    .check_for_early_sandbox_denial()
    .await
    .expect("remote process should start");
    (process, observed)
}

#[tokio::test]
async fn dropping_remote_start_during_exit_grace_abandons_it_once() {
    let (started, mut observed) = remote_start(
        WriteStatus::Accepted,
        /*terminate_error*/ None,
        /*sandbox_type*/ None,
    );
    let process = UnifiedExecProcess::from_exec_server_started(
        started,
        OutputDrainPolicy::WaitForOutputClosure,
    );
    let mut starting = Box::pin(process.check_for_early_sandbox_denial());
    assert!(futures::poll!(&mut starting).is_pending());
    drop(starting);

    assert_eq!(observed.recv().await, Some(Cleanup::AbandonStart));
    assert_eq!(observed.recv().await, None);
}

#[tokio::test(start_paused = true)]
async fn dropping_explicitly_abandoned_remote_start_does_not_clean_up_twice() {
    let (process, mut observed) = remote_process_with_cleanup(
        WriteStatus::Accepted,
        /*terminate_error*/ None,
        /*sandbox_type*/ None,
    )
    .await;
    process.abandon_start();
    assert_eq!(observed.try_recv(), Ok(Cleanup::AbandonStart));

    drop(process);
    assert_eq!(observed.recv().await, None);
}

#[tokio::test]
async fn remote_write_unknown_process_marks_process_exited() {
    let process = remote_process(
        WriteStatus::UnknownProcess,
        /*terminate_error*/ None,
        codex_sandboxing::SandboxType::None,
    )
    .await;

    let err = process
        .write(b"hello")
        .await
        .expect_err("expected write failure");

    assert!(matches!(err, UnifiedExecError::WriteToStdin));
    assert!(process.has_exited());
}

#[tokio::test]
async fn remote_write_closed_stdin_marks_process_exited() {
    let process = remote_process(
        WriteStatus::StdinClosed,
        /*terminate_error*/ None,
        codex_sandboxing::SandboxType::None,
    )
    .await;

    let err = process
        .write(b"hello")
        .await
        .expect_err("expected write failure");

    assert!(matches!(err, UnifiedExecError::WriteToStdin));
    assert!(process.has_exited());
}

#[tokio::test]
async fn fail_and_terminate_preserves_failure_message() {
    let process = remote_process(
        WriteStatus::StdinClosed,
        /*terminate_error*/ None,
        codex_sandboxing::SandboxType::None,
    )
    .await;

    process.fail_and_terminate("network denied".to_string());
    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");
    process.fail_and_terminate("second failure".to_string());

    assert_eq!(
        (
            process.has_exited(),
            process.exit_code(),
            process.failure_message()
        ),
        (true, None, Some("network denied".to_string()))
    );
}

#[test_case::test_case(WriteStatus::UnknownProcess, 7; "unknown_process")]
#[test_case::test_case(WriteStatus::StdinClosed, 7; "closed_stdin")]
#[test_case::test_case(WriteStatus::StdinClosed, 0; "explicit_denial_with_zero_exit_code")]
#[tokio::test(start_paused = true)]
async fn remote_lifecycle_updates_preserve_recovered_exit_state(
    write_status: WriteStatus,
    exit_code: i32,
) {
    let (wake_tx, _wake_rx) = watch::channel(0);
    let process = UnifiedExecProcess::from_exec_server_started(
        StartedExecProcess {
            process: Arc::new(MockExecProcess {
                process_id: "test-process".to_string().into(),
                write_response: WriteResponse {
                    status: write_status,
                },
                read_responses: Mutex::new(VecDeque::from([ReadResponse {
                    chunks: Vec::new(),
                    next_seq: 1,
                    exited: true,
                    exit_code: Some(exit_code),
                    closed: true,
                    failure: None,
                    sandbox_denied: true,
                }])),
                terminate_error: None,
                wake_tx,
                cleanup: mpsc::unbounded_channel().0,
            }),
            sandbox_type: Some(codex_sandboxing::SandboxType::None),
        },
        OutputDrainPolicy::WaitForOutputClosure,
    )
    .check_for_early_sandbox_denial()
    .await
    .expect("remote process should start");

    // A rejected write first reports exit without a status. The final read then
    // recovers the executor's actual exit code and sandbox-denial classification.
    process.output_handles().collection_finished.cancel();
    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process.output_handles().output_closed.cancelled().await;

    assert!(matches!(
        process.write(b"hello").await,
        Err(UnifiedExecError::WriteToStdin)
    ));
    process.fail_and_terminate("network denied".to_string());
    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");

    assert_eq!(
        (
            process.has_exited(),
            process.exit_code(),
            process.failure_message()
        ),
        (true, Some(exit_code), Some("network denied".to_string()))
    );
    assert!(matches!(
        process
            .check_for_sandbox_denial_with_text("unrelated output")
            .await,
        Err(UnifiedExecError::SandboxDenied { .. })
    ));
}

#[tokio::test]
async fn remote_terminate_confirmed_updates_state_on_success_only() {
    let process = remote_process(
        WriteStatus::Accepted,
        Some("terminate unavailable".to_string()),
        codex_sandboxing::SandboxType::None,
    )
    .await;

    let err = process
        .terminate_confirmed()
        .await
        .expect_err("expected terminate failure");

    assert!(matches!(err, UnifiedExecError::ProcessFailed { .. }));
    assert!(!process.has_exited());

    let process = remote_process(
        WriteStatus::Accepted,
        /*terminate_error*/ None,
        codex_sandboxing::SandboxType::None,
    )
    .await;

    process
        .terminate_confirmed()
        .await
        .expect("terminate should succeed");

    assert!(process.has_exited());
}

#[tokio::test]
async fn remote_process_preserves_executor_sandbox_type() {
    use codex_sandboxing::SandboxType;
    for sandbox_type in [
        None,
        Some(SandboxType::None),
        Some(SandboxType::LinuxSeccomp),
    ] {
        let process = remote_process(
            WriteStatus::Accepted,
            /*terminate_error*/ None,
            sandbox_type,
        )
        .await;
        assert_eq!(process.sandbox_type(), sandbox_type);
    }
}

#[tokio::test(start_paused = true)]
async fn closed_output_is_classified_without_waiting_for_more_output() {
    use codex_sandboxing::SandboxType;
    for sandbox_type in [SandboxType::None, SandboxType::LinuxSeccomp] {
        let process = remote_process(
            WriteStatus::Accepted,
            /*terminate_error*/ None,
            sandbox_type,
        )
        .await;
        let output = process.output_handles();
        output
            .output_buffer
            .lock()
            .await
            .push_chunk(ExecOutputStream::Stderr, b"permission denied");
        process.terminate_confirmed().await.expect("terminate");
        output.output_closed.cancelled().await;

        let start = tokio::time::Instant::now();
        let result = process.check_for_sandbox_denial().await;
        assert_eq!(start.elapsed(), std::time::Duration::ZERO);
        if sandbox_type == SandboxType::None {
            result.expect("unsandboxed failure is not a sandbox denial");
        } else {
            assert!(matches!(
                result,
                Err(UnifiedExecError::SandboxDenied { .. })
            ));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn output_closing_during_denial_check_wakes_without_timeout() {
    use codex_sandboxing::SandboxType;
    for sandbox_type in [SandboxType::None, SandboxType::LinuxSeccomp] {
        let process = remote_process(
            WriteStatus::Accepted,
            /*terminate_error*/ None,
            sandbox_type,
        )
        .await;
        process
            .output_handles()
            .output_buffer
            .lock()
            .await
            .push_chunk(ExecOutputStream::Stderr, b"permission denied");

        let check = process.check_for_sandbox_denial();
        tokio::pin!(check);
        let start = tokio::time::Instant::now();
        assert!(futures::poll!(check.as_mut()).is_pending());
        process.terminate_confirmed().await.expect("terminate");

        let result = check.await;
        assert_eq!(start.elapsed(), std::time::Duration::ZERO);
        if sandbox_type == SandboxType::None {
            result.expect("unsandboxed failure is not a sandbox denial");
        } else {
            assert!(matches!(
                result,
                Err(UnifiedExecError::SandboxDenied { .. })
            ));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn open_output_preserves_denial_context_timeout() {
    let process = remote_process(
        WriteStatus::Accepted,
        /*terminate_error*/ None,
        codex_sandboxing::SandboxType::None,
    )
    .await;

    let start = tokio::time::Instant::now();
    process
        .check_for_sandbox_denial()
        .await
        .expect("running process is not a sandbox denial");
    assert_eq!(start.elapsed(), std::time::Duration::from_millis(20));
}

/// Starts `script` with something on the way of its output that holds back each chunk.
#[cfg(unix)]
async fn with_late_output(
    script: &str,
    late: std::time::Duration,
    sandbox_type: codex_sandboxing::SandboxType,
) -> UnifiedExecProcess {
    let args = ["-c".to_string(), script.to_string()];
    let mut spawned = codex_utils_pty::spawn_pipe_process_no_stdin(
        "/bin/sh",
        &args,
        std::path::Path::new("/"),
        &std::collections::HashMap::new(),
        /*arg0*/ &None,
        /*inherited_fds*/ &[],
    )
    .await
    .expect("start the shell");
    let (late_tx, late_rx) = mpsc::channel(8);
    let mut on_time = std::mem::replace(&mut spawned.stdout_rx, late_rx);
    tokio::spawn(async move {
        while let Some(chunk) = on_time.recv().await {
            tokio::time::sleep(late).await;
            let _ = late_tx.send(chunk).await;
        }
    });
    UnifiedExecProcess::from_spawned(spawned, sandbox_type)
}

/// As on a busy machine, where the exit of a command is known before its last output was read.
#[cfg(unix)]
#[tokio::test]
async fn output_that_comes_after_the_exit_is_told_was_not_lost() {
    use crate::unified_exec::UnifiedExecProcessManager;

    let late = std::time::Duration::from_millis(200);
    for (script, held_open) in [("echo early", false), ("sleep 5 & echo early", true)] {
        let process = with_late_output(script, late, codex_sandboxing::SandboxType::None).await;
        let mut collected = UnifiedExecProcessManager::collect_output_until_deadline(
            process.output_handles(),
            /*pause_state*/ None,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await;
        assert!(process.has_exited(), "{script}");
        assert_eq!(collected.to_bytes(), b"", "{script}: it was not late");
        assert!(process.collect_last_output(&mut collected).await);
        assert_eq!(collected.to_bytes(), b"early\n", "{script}");
        assert_eq!(
            process.output_handles().output_closed.is_cancelled(),
            !held_open
        );
        // There is no more, and the next question is answered as well.
        assert!(!process.collect_last_output(&mut collected).await);
        assert_eq!(collected.to_bytes(), b"early\n", "{script}");
    }
}

/// What a command printed beside the words of the denial can come after them.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_denied_command_is_told_of_with_all_of_its_output() {
    let process = with_late_output(
        "echo 'cat: secret: Permission denied' >&2; echo allowed; exit 1",
        std::time::Duration::from_millis(100),
        codex_sandboxing::SandboxType::LinuxSeccomp,
    )
    .await;
    process.wait_for_exit().await;
    let denied = process.check_for_early_sandbox_denial().await;
    let Err(UnifiedExecError::SandboxDenied { output, .. }) = denied else {
        panic!("not taken for a denial: {denied:?}");
    };
    let text = output.aggregated_output.text;
    assert!(text.contains("Permission denied"), "{text}");
    assert!(text.contains("allowed\n"), "{text}");
}

/// A poll that tells an exit has the last output with it, also while something that the command left
/// is kept running, and so has the poll that tells the end of that.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_poll_tells_an_exit_with_the_last_output() -> anyhow::Result<()> {
    let late = std::time::Duration::from_millis(600);
    let kept = "(sleep 2; echo last) & echo early";
    for (script, is_kept) in [("echo early", false), (kept, true)] {
        let (session, turn) = crate::session::tests::make_session_and_context().await;
        let (session, turn) = (Arc::new(session), Arc::new(turn));
        let manager = &session.services.unified_exec_manager;
        let id = manager.reserve_process_id().await.id;
        let process = with_late_output(script, late, codex_sandboxing::SandboxType::None).await;
        let process = Arc::new(process);
        if is_kept {
            process.retain_background();
        }
        process.wait_for_exit().await;
        #[allow(deprecated)]
        let cwd = turn.cwd.clone();
        let entry = super::ProcessEntry {
            process: Arc::clone(&process),
            plugin_metrics_sidecar: None,
            call_id: "call".to_string(),
            process_id: id,
            cwd: cwd.into(),
            initial_exec_command_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            hook_command: script.to_string(),
            tty: true,
            environment_id: codex_exec_server::LOCAL_ENVIRONMENT_ID.to_string(),
            permissions: super::TerminalPermissions::for_launch(
                turn.initial_environments
                    .resolve_env(/*target*/ None)
                    .expect("turn environment"),
                &turn,
                super::TerminalSandboxSource::Native,
                crate::sandboxing::SandboxPermissions::UseDefault,
                /*additional_permissions*/ None,
                /*internal_permissions*/ None,
            ),
            network_approval: None,
            session: Arc::downgrade(&session),
            last_used: tokio::time::Instant::now(),
        };
        manager
            .process_store
            .lock()
            .await
            .processes
            .insert(id, entry);

        // With some input a poll is as short as it was asked to be.
        let told = super::tests::write_stdin(&session, &turn, id, "x", 250).await?;
        assert_eq!(told.exit_code, Some(0), "{script}");
        assert_eq!(told.raw_output.text, "early\n", "{script}");
        assert_eq!(told.process_id.is_some(), is_kept, "{script}");
        if is_kept {
            let told = super::tests::write_stdin(&session, &turn, id, "", 250).await?;
            assert_eq!((told.process_id, told.exit_code), (None, Some(0)));
            assert_eq!(told.raw_output.text, "last\n");
        }
    }
    Ok(())
}
