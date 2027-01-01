#![allow(clippy::module_inception)]

use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tokio::sync::Mutex;
use tokio::sync::Notify;
use tokio::sync::broadcast;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Duration;
use tokio_util::sync::CancellationToken;

use codex_exec_server::ExecOutputStream;
use codex_exec_server::ExecProcess;
use codex_exec_server::ExecProcessEvent;
use codex_exec_server::ProcessSignal as ExecServerProcessSignal;
use codex_exec_server::ReadResponse as ExecReadResponse;
use codex_exec_server::StartedExecProcess;
use codex_exec_server::WriteStatus;
use codex_protocol::exec_output::ExecToolCallOutput;
use codex_protocol::exec_output::StreamOutput;
use codex_protocol::protocol::TruncationPolicy;
use codex_sandboxing::SandboxType;
use codex_sandboxing::is_likely_sandbox_denied;
use codex_sandboxing::record_filesystem_sandbox_violation;
use codex_utils_head_tail_buffer::HeadTailBuffer;
use codex_utils_output_truncation::formatted_truncate_text;
use codex_utils_pty::ExecCommandSession;
use codex_utils_pty::OutputMarks;
use codex_utils_pty::ProcessSignal as PtyProcessSignal;
use codex_utils_pty::SpawnedPty;

use super::UNIFIED_EXEC_OUTPUT_MAX_BYTES;
use super::UNIFIED_EXEC_OUTPUT_MAX_TOKENS;
use super::UnifiedExecError;
use super::process_state::ProcessState;
use crate::shell_snapshot::ShellSnapshotFile;

const EARLY_EXIT_GRACE_PERIOD: Duration = Duration::from_millis(150);
const REMOTE_OUTPUT_DRAIN_GRACE: Duration = Duration::from_secs(5);
/// The longest wait for output that was written before an exit. It is there for a reader that never
/// answers: the wait ends as soon as the output is read.
const LAST_OUTPUT_WAIT: Duration = Duration::from_secs(5);

/// Output pending model polling and the retained completion transcript.
/// Append both under the same lock so cancellation cannot split an update.
#[derive(Default)]
pub(crate) struct OutputBuffers<const MAX_BYTES: usize = UNIFIED_EXEC_OUTPUT_MAX_BYTES> {
    pub(super) pending: HeadTailBuffer<MAX_BYTES>,
    pub(super) transcript: HeadTailBuffer<MAX_BYTES>,
}

impl<const MAX_BYTES: usize> OutputBuffers<MAX_BYTES> {
    pub(super) fn push_chunk(&mut self, _stream: ExecOutputStream, chunk: &[u8]) {
        self.pending.push_chunk(chunk);
        self.transcript.push_chunk(chunk);
    }
}

/// Shared output state exposed to polling and streaming consumers.
#[derive(Clone)]
pub(crate) struct OutputHandles<const MAX_BYTES: usize = UNIFIED_EXEC_OUTPUT_MAX_BYTES> {
    pub(crate) output_buffer: Arc<Mutex<OutputBuffers<MAX_BYTES>>>,
    pub(crate) output_notify: Arc<Notify>,
    /// Cancelled once the producer can no longer append or broadcast output.
    pub(crate) output_closed: CancellationToken,
    pub(super) output_marks: Arc<MarkedOutput>,
    pub(crate) cancellation_token: CancellationToken,
    pub(super) drain_policy: OutputDrainPolicy,
    /// The initial exec call returned or was cancelled, so background draining may begin.
    pub(crate) collection_finished: CancellationToken,
}

/// Stands for the marks of an output that is closed.
const CLOSED: u64 = u64::MAX;

/// How far the output is that reached the buffer, by the marks that its readers give.
#[derive(Default)]
pub(super) struct MarkedOutput {
    readers: OutputMarks,
    /// How many marks came by each output, and [`CLOSED`] for one by which nothing more comes.
    seen: watch::Sender<[u64; 2]>,
    /// One asks at a time, so that a mark is the answer to who waits for it. Only a mark for one that
    /// gave up can answer the next, who asked right behind it.
    asks: Mutex<()>,
}

impl<const MAX_BYTES: usize> OutputHandles<MAX_BYTES> {
    /// Waits until all that was written up to now is in the buffer. After a command exited that is all
    /// of its output, and what it left running can go on writing. It takes no time but on a busy
    /// machine, where the exit can be told first. Where the readers give no marks it does not wait.
    pub(super) async fn written_so_far(&self) {
        let _ = tokio::time::timeout(LAST_OUTPUT_WAIT, async {
            let marks = &self.output_marks;
            let _ask = marks.asks.lock().await;
            let mut seen = marks.seen.subscribe();
            let before = *seen.borrow_and_update();
            if !marks.readers.request() {
                return;
            }
            tokio::select! {
                _ = seen.wait_for(|seen| {
                    let mut outputs = seen.iter().zip(before);
                    outputs.all(|(now, before)| *now > before || *now == CLOSED)
                }) => {}
                () = self.output_closed.cancelled() => {}
            }
        })
        .await;
    }
}

/// Controls whether process exit can start the collectors' bounded output drain.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputDrainPolicy {
    /// Match direct local execution when descendants retain inherited output pipes.
    BoundedAfterExit,
    /// Remote foreground output may still be buffered or in transit after exit.
    WaitForOutputClosure,
}

/// Transport-specific process handle used by unified exec.
enum ProcessHandle {
    Local(Box<ExecCommandSession>),
    ExecServer(Arc<dyn ExecProcess>),
}

/// Before handoff, dropping the caller must abandon a live process, including
/// during the early-exit grace period.
enum StartupHandoff {
    Managed,
    Abandoned,
}

/// Unified wrapper over directly spawned PTY sessions and exec-server-backed
/// processes.
pub(crate) struct UnifiedExecProcess {
    process_handle: ProcessHandle,
    startup_handoff: OnceLock<StartupHandoff>,
    output_tx: broadcast::Sender<Vec<u8>>,
    /// Made with the channel, so the first receiver taken misses nothing printed before it.
    first_output_rx: std::sync::Mutex<Option<broadcast::Receiver<Vec<u8>>>>,
    output: OutputHandles,
    output_drained: Arc<Notify>,
    interaction_lock: Arc<Mutex<()>>,
    state_tx: watch::Sender<ProcessState>,
    state_rx: watch::Receiver<ProcessState>,
    output_task: Option<JoinHandle<()>>,
    sandbox_type: Option<SandboxType>,
    timed_out: AtomicBool,
    /// Explicit termination overrides retention of remote output after exit.
    pub(super) termination_requested: AtomicBool,
    /// Skel's `skel_tools` setting: keep the process group running after the
    /// shell exits, so `cmd &` lives for the session. Set only for local processes.
    retain_background: AtomicBool,
    /// Set once a poll has reported a retained background group.
    background_reported: AtomicBool,
    /// Set before a graceful stop sends its first signal, so a stop cut short
    /// still keeps the group from being detached.
    stop_requested: AtomicBool,
    /// How many programs the system had stopped for want of memory as this one began. Not known for
    /// one on another machine.
    memory_before: Option<u64>,
    // The shell may still need to replay this file after process startup returns.
    pub(crate) _shell_snapshot: Option<Arc<ShellSnapshotFile>>,
}

impl std::fmt::Debug for UnifiedExecProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnifiedExecProcess")
            .field("has_exited", &self.has_exited())
            .field("exit_code", &self.exit_code())
            .field("sandbox_type", &self.sandbox_type)
            .finish_non_exhaustive()
    }
}

impl UnifiedExecProcess {
    fn new(
        process_handle: ProcessHandle,
        sandbox_type: Option<SandboxType>,
        drain_policy: OutputDrainPolicy,
    ) -> Self {
        let memory_before = matches!(process_handle, ProcessHandle::Local(_))
            .then(super::exit_note::stopped_for_memory)
            .flatten();
        let output = OutputHandles {
            output_buffer: Arc::new(Mutex::new(OutputBuffers::default())),
            output_notify: Arc::new(Notify::new()),
            output_closed: CancellationToken::new(),
            output_marks: Arc::default(),
            cancellation_token: CancellationToken::new(),
            drain_policy,
            collection_finished: CancellationToken::new(),
        };
        let output_drained = Arc::new(Notify::new());
        let (output_tx, first_output_rx) = broadcast::channel(64);
        let (state_tx, state_rx) = watch::channel(ProcessState::default());

        Self {
            process_handle,
            startup_handoff: OnceLock::new(),
            output_tx,
            first_output_rx: std::sync::Mutex::new(Some(first_output_rx)),
            output,
            output_drained,
            interaction_lock: Arc::new(Mutex::new(())),
            state_tx,
            state_rx,
            output_task: None,
            sandbox_type,
            timed_out: AtomicBool::new(false),
            termination_requested: AtomicBool::new(false),
            retain_background: AtomicBool::new(false),
            background_reported: AtomicBool::new(false),
            stop_requested: AtomicBool::new(false),
            memory_before,
            _shell_snapshot: None,
        }
    }

    pub(super) async fn write(&self, data: &[u8]) -> Result<(), UnifiedExecError> {
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => process_handle
                .writer_sender()
                .send(data.to_vec())
                .await
                .map_err(|_| UnifiedExecError::WriteToStdin),
            ProcessHandle::ExecServer(process_handle) => {
                match process_handle.write(data.to_vec()).await {
                    Ok(response) => match response.status {
                        WriteStatus::Accepted => Ok(()),
                        WriteStatus::UnknownProcess | WriteStatus::StdinClosed => {
                            self.state_tx.send_modify(|state| state.has_exited = true);
                            self.output.cancellation_token.cancel();
                            Err(UnifiedExecError::WriteToStdin)
                        }
                        WriteStatus::Starting => Err(UnifiedExecError::WriteToStdin),
                    },
                    Err(err) => Err(UnifiedExecError::process_failed(err.to_string())),
                }
            }
        }
    }

    pub(super) fn output_handles(&self) -> &OutputHandles {
        &self.output
    }

    pub(super) fn output_receiver(&self) -> tokio::sync::broadcast::Receiver<Vec<u8>> {
        self.first_output_rx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| self.output_tx.subscribe())
    }

    pub(super) fn cancellation_token(&self) -> CancellationToken {
        self.output.cancellation_token.clone()
    }

    pub(super) fn output_drained_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.output_drained)
    }

    pub(super) fn interaction_lock(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.interaction_lock)
    }

    pub(super) fn has_exited(&self) -> bool {
        let has_exited = self.state_rx.borrow().has_exited;
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => has_exited || process_handle.has_exited(),
            ProcessHandle::ExecServer(_) => has_exited,
        }
    }

    pub(super) async fn wait_for_exit(&self) {
        let mut state = self.state_rx.clone();
        let _ = state.wait_for(|state| state.has_exited).await;
    }

    /// What the exit code of `command`, which this is, means where it would mislead.
    pub(super) fn exit_note(&self, command: &str, code: i32) -> Option<&'static str> {
        super::exit_note::exit_note(command, code, self.memory_before)
    }

    pub(super) fn exit_code(&self) -> Option<i32> {
        if self.timed_out() {
            return Some(124);
        }
        let exit_code = self.state_rx.borrow().exit_code;
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => {
                exit_code.or_else(|| process_handle.exit_code())
            }
            ProcessHandle::ExecServer(_) => exit_code,
        }
    }

    pub(super) fn exit_reported(&self) -> bool {
        match &self.process_handle {
            ProcessHandle::Local(handle) => handle.has_exited(),
            ProcessHandle::ExecServer(handle) => {
                self.state_rx.borrow().exit_code.is_some() || handle.exit_reported()
            }
        }
    }

    pub(super) fn mark_timed_out(&self) {
        self.timed_out.store(true, Ordering::Release);
    }

    pub(super) fn timed_out(&self) -> bool {
        self.timed_out.load(Ordering::Acquire)
    }

    /// Keep the process group after the shell exits while it still has members.
    /// Only local processes can be retained.
    pub(super) fn retain_background(&self) {
        if matches!(self.process_handle, ProcessHandle::Local(_)) {
            self.retain_background.store(true, Ordering::Release);
        }
    }

    /// True when the launched process outlives its command and reports the
    /// command's exit early (see `codex_sandboxing::Linger`).
    pub(super) fn reports_exit_early(&self) -> bool {
        match &self.process_handle {
            ProcessHandle::Local(handle) => handle.reports_exit_early(),
            ProcessHandle::ExecServer(_) => false,
        }
    }

    /// Completes once a launcher that reports exit early stops answering for
    /// its group: it said nothing it keeps is left, or it went without saying.
    /// Never completes for other processes. Holds no reference to `self`.
    pub(super) fn launcher_settled(
        &self,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        let settled = match &self.process_handle {
            ProcessHandle::Local(handle) => handle.launcher_settled(),
            ProcessHandle::ExecServer(_) => None,
        };
        async move {
            match settled {
                Some(settled) => settled.await,
                None => std::future::pending().await,
            }
        }
    }

    pub(super) fn retains_background(&self) -> bool {
        self.retain_background.load(Ordering::Acquire)
    }

    /// True while the shell has exited but processes it started in the
    /// background still run in its group and nothing has stopped them.
    pub(super) fn background_retained(&self) -> bool {
        let ProcessHandle::Local(handle) = &self.process_handle else {
            return false;
        };
        self.retains_background()
            && self.exit_reported()
            && !self.termination_requested.load(Ordering::Acquire)
            && !self.timed_out()
            && handle.process_group_alive()
    }

    /// The process has exited and leaves nothing running.
    pub(super) fn finished(&self) -> bool {
        self.has_exited() && !self.background_retained()
    }

    /// Whether an exited command left nothing that could still reach the network: no process of its
    /// own, and no launcher, which passes on what those asked for. Only local processes can tell.
    pub(super) fn left_nothing(&self) -> bool {
        match &self.process_handle {
            ProcessHandle::Local(handle) => {
                !handle.launcher_lingers() && !handle.process_group_alive()
            }
            ProcessHandle::ExecServer(_) => false,
        }
    }

    /// Return true the first time a retained background group is reported.
    pub(super) fn take_first_background_report(&self) -> bool {
        !self.background_reported.swap(true, Ordering::AcqRel)
    }

    /// Drop the group handle once the retained group is empty, so a later
    /// stop or drop cannot signal a reused group ID. Return true when no
    /// group remains to watch.
    pub(super) fn forget_empty_background_group(&self) -> bool {
        match &self.process_handle {
            ProcessHandle::Local(handle) => handle.forget_empty_group(),
            ProcessHandle::ExecServer(_) => true,
        }
    }

    /// True for a retained background group that may outlive the session:
    /// one that runs unsandboxed or under the macOS seatbelt, on pipes, and
    /// that no stop has started on. A group on a terminal is left out: only
    /// pipes can be handed to the drain process, and once Skel exits and
    /// closes the terminal's master end, the terminal hangs the group up.
    pub(super) fn background_detachable(&self) -> bool {
        let ProcessHandle::Local(handle) = &self.process_handle else {
            return false;
        };
        self.background_retained()
            && !self.stop_requested.load(Ordering::Acquire)
            && !handle.has_terminal()
            && matches!(
                self.sandbox_type.unwrap_or(SandboxType::None),
                SandboxType::None | SandboxType::MacosSeatbelt
            )
    }

    /// Stop reading the group's output and return the pipes' read ends, still
    /// open, so another process can keep draining them.
    #[cfg(unix)]
    pub(super) async fn hand_over_background_output(&self) -> Vec<std::os::fd::OwnedFd> {
        match &self.process_handle {
            ProcessHandle::Local(handle) => handle.hand_over_output().await,
            ProcessHandle::ExecServer(_) => Vec::new(),
        }
    }

    /// Give up the group without a signal, so dropping this process leaves
    /// the group running.
    pub(super) fn detach_background(&self) {
        if let ProcessHandle::Local(handle) = &self.process_handle {
            handle.detach();
        }
    }

    fn finish_termination(&self) {
        self.termination_requested.store(true, Ordering::Release);
        self.output.cancellation_token.cancel();
        if let Some(output_task) = &self.output_task {
            output_task.abort();
        }
    }

    pub(super) async fn terminate_gracefully(self: &Arc<Self>) {
        // The stop can be cancelled during its grace period, before the
        // termination is recorded.
        self.stop_requested.store(true, Ordering::Release);
        match &self.process_handle {
            ProcessHandle::Local(handle) => {
                if self.retains_background() {
                    // The shell may have exited while its background group still runs.
                    handle.terminate_group_gracefully().await;
                } else {
                    handle.terminate_gracefully().await;
                }
                self.complete_termination(Ok(()));
            }
            ProcessHandle::ExecServer(handle) => {
                // Keep the process alive until the executor replies. Ending collection early
                // can make a one-shot command time out and kill the group during cleanup.
                let process = Arc::clone(self);
                let handle = Arc::clone(handle);
                tokio::spawn(async move {
                    let result = handle.terminate_gracefully().await;
                    process.complete_termination(result.map_err(|err| err.to_string()));
                });
            }
        }
    }

    pub(super) async fn wait_for_graceful_termination(&self) {
        // Exec-server waits before publishing the exit.
        if let ProcessHandle::Local(handle) = &self.process_handle {
            handle.wait_for_graceful_termination().await;
        }
    }

    pub(super) fn terminate(&self) {
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => process_handle.terminate(),
            ProcessHandle::ExecServer(process_handle) => {
                let process_handle = Arc::clone(process_handle);
                tokio::spawn(async move {
                    let _ = process_handle.terminate().await;
                });
            }
        }
        self.finish_termination();
    }

    pub(super) fn mark_managed(&self) {
        self.startup_handoff.get_or_init(|| StartupHandoff::Managed);
    }

    pub(super) fn abandon_start(&self) {
        if self.startup_handoff.set(StartupHandoff::Abandoned).is_err() {
            return;
        }
        match &self.process_handle {
            ProcessHandle::Local(handle) => handle.terminate(),
            ProcessHandle::ExecServer(handle) => Arc::clone(handle).abandon_start(),
        }
        self.finish_termination();
    }

    pub(super) async fn terminate_confirmed(&self) -> Result<(), UnifiedExecError> {
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => process_handle.terminate(),
            ProcessHandle::ExecServer(process_handle) => {
                process_handle
                    .terminate()
                    .await
                    .map_err(|err| UnifiedExecError::process_failed(err.to_string()))?;
            }
        }
        self.complete_termination(Ok(()));
        Ok(())
    }

    /// Stop the process for the person: it gets the same time to clean up as
    /// when the model stops it. Unlike `terminate_gracefully`, this waits for
    /// a remote executor and says when that failed.
    pub(super) async fn stop_confirmed(self: &Arc<Self>) -> Result<(), UnifiedExecError> {
        match &self.process_handle {
            ProcessHandle::Local(_) => self.terminate_gracefully().await,
            // Only its output producer is left to stop.
            ProcessHandle::ExecServer(_) if self.has_exited() => self.terminate(),
            ProcessHandle::ExecServer(handle) => {
                handle
                    .terminate_gracefully()
                    .await
                    .map_err(|err| UnifiedExecError::process_failed(err.to_string()))?;
                self.complete_termination(Ok(()));
            }
        }
        Ok(())
    }

    fn complete_termination(&self, result: Result<(), String>) {
        // Keep any exit code the collector received while termination was in flight.
        self.state_tx.send_modify(|state| {
            state.has_exited = true;
            state.cleanup_complete = true;
            if let Err(message) = result {
                state.failure_message.get_or_insert(message);
            }
        });
        self.finish_termination();
    }

    pub(super) async fn interrupt(&self) -> Result<(), UnifiedExecError> {
        match &self.process_handle {
            ProcessHandle::Local(process_handle) => process_handle
                .signal(PtyProcessSignal::Interrupt)
                .map_err(|err| UnifiedExecError::process_failed(err.to_string())),
            ProcessHandle::ExecServer(process_handle) => process_handle
                .signal(ExecServerProcessSignal::Interrupt)
                .await
                .map_err(|err| UnifiedExecError::process_failed(err.to_string())),
        }
    }

    pub(super) fn fail_and_terminate(&self, message: String) {
        self.state_tx.send_if_modified(|state| {
            if state.failure_message.is_some() {
                return false;
            }
            state.failed(message);
            true
        });
        self.terminate();
    }

    /// Adds to `collected` what was written until now and no collection got yet. Call it once the
    /// command, or the group that it left, is known to be gone, and before that is told. Returns
    /// whether there was any.
    pub(super) async fn collect_last_output(
        &self,
        collected: &mut HeadTailBuffer<UNIFIED_EXEC_OUTPUT_MAX_BYTES>,
    ) -> bool {
        self.output.written_so_far().await;
        let last = std::mem::take(&mut self.output.output_buffer.lock().await.pending);
        let is_new = last.total_bytes() > 0;
        collected.push_buffer(last);
        is_new
    }

    async fn snapshot_output(&self) -> Vec<u8> {
        let guard = self.output.output_buffer.lock().await;
        guard.pending.to_bytes()
    }

    pub(crate) fn sandbox_type(&self) -> Option<SandboxType> {
        self.sandbox_type
    }

    pub(super) fn failure_message(&self) -> Option<String> {
        self.state_rx.borrow().failure_message.clone()
    }

    /// Give the sandbox a bounded window to report an immediate denial.
    pub(crate) async fn check_for_early_sandbox_denial(self) -> Result<Self, UnifiedExecError> {
        if tokio::time::timeout(EARLY_EXIT_GRACE_PERIOD, self.wait_for_exit())
            .await
            .is_ok()
        {
            self.check_for_sandbox_denial().await?;
        }
        Ok(self)
    }

    pub(super) async fn check_for_sandbox_denial(&self) -> Result<(), UnifiedExecError> {
        // The model gets the output of a denied command from here, so its first chunk is not enough.
        if self.has_exited() {
            self.output.written_so_far().await;
        }
        tokio::select! {
            _ = self.output.output_closed.cancelled() => {}
            _ = tokio::time::sleep(Duration::from_millis(20)) => {}
        }

        let aggregated = self.snapshot_output().await;
        let aggregated_text = String::from_utf8_lossy(&aggregated);
        self.check_for_sandbox_denial_with_text(aggregated_text.as_ref())
            .await?;

        Ok(())
    }

    pub(super) async fn check_for_sandbox_denial_with_text(
        &self,
        text: &str,
    ) -> Result<(), UnifiedExecError> {
        let executor_reported_denial = self.state_rx.borrow().sandbox_denied;
        let sandbox_type = self.sandbox_type().unwrap_or(SandboxType::None);
        if !self.has_exited() || (!executor_reported_denial && sandbox_type == SandboxType::None) {
            return Ok(());
        }

        let exit_code = self.exit_code().unwrap_or(-1);
        // The heuristic only considers failed commands. Explicit executor denials still win.
        if exit_code == 0 && !executor_reported_denial {
            return Ok(());
        }
        let exec_output = ExecToolCallOutput {
            exit_code,
            stderr: StreamOutput::new(text.to_string()),
            aggregated_output: StreamOutput::new(text.to_string()),
            ..Default::default()
        };
        let likely_sandbox_denial = is_likely_sandbox_denied(sandbox_type, &exec_output);
        if likely_sandbox_denial {
            record_filesystem_sandbox_violation(sandbox_type, &exec_output);
        }
        if executor_reported_denial || likely_sandbox_denial {
            let snippet = formatted_truncate_text(
                text,
                TruncationPolicy::Tokens(UNIFIED_EXEC_OUTPUT_MAX_TOKENS),
            );
            let message = if snippet.is_empty() {
                format!("Process exited with code {exit_code}")
            } else {
                snippet
            };
            return Err(UnifiedExecError::sandbox_denied(message, exec_output));
        }
        Ok(())
    }

    pub(super) fn from_spawned(spawned: SpawnedPty, sandbox_type: SandboxType) -> Self {
        let SpawnedPty {
            session: process_handle,
            stdout_rx,
            stderr_rx,
            exit_rx,
        } = spawned;
        let output_marks = process_handle.output_marks();
        let mut managed = Self::new(
            ProcessHandle::Local(Box::new(process_handle)),
            Some(sandbox_type),
            OutputDrainPolicy::BoundedAfterExit,
        );
        managed.output.output_marks = Arc::new(MarkedOutput {
            readers: output_marks,
            ..Default::default()
        });
        managed.output_task = Some(Self::spawn_local_output_task(
            stdout_rx,
            stderr_rx,
            managed.output_handles().clone(),
            managed.output_tx.clone(),
        ));

        tokio::spawn({
            let state_tx = managed.state_tx.clone();
            let cancellation_token = managed.output.cancellation_token.clone();
            async move {
                let exit_code = exit_rx.await.ok();
                state_tx.send_modify(|state| state.exited(exit_code));
                cancellation_token.cancel();
            }
        });

        managed
    }

    pub(super) fn from_exec_server_started(
        started: StartedExecProcess,
        output_drain_policy: OutputDrainPolicy,
    ) -> Self {
        let process_handle = ProcessHandle::ExecServer(Arc::clone(&started.process));
        // Older peers do not report this field. In that case, skip local
        // classification rather than attributing a violation to a guessed backend.
        let sandbox_type = started.sandbox_type;
        let mut managed = Self::new(process_handle, sandbox_type, output_drain_policy);
        let output_handles = managed.output_handles().clone();
        managed.output_task = Some(Self::spawn_exec_server_output_task(
            started,
            output_drain_policy,
            output_handles,
            managed.output_tx.clone(),
            managed.state_tx.clone(),
            managed.interaction_lock(),
        ));

        managed
    }

    fn spawn_exec_server_output_task(
        started: StartedExecProcess,
        output_drain_policy: OutputDrainPolicy,
        output_handles: OutputHandles,
        output_tx: broadcast::Sender<Vec<u8>>,
        state_tx: watch::Sender<ProcessState>,
        interaction_lock: Arc<Mutex<()>>,
    ) -> JoinHandle<()> {
        let OutputHandles {
            output_buffer,
            output_notify,
            output_closed,
            cancellation_token,
            collection_finished,
            ..
        } = output_handles;
        let process = started.process;
        let mut events = process.subscribe_events();
        let mut state_rx = state_tx.subscribe();
        let close_output = output_closed.drop_guard();
        tokio::spawn(async move {
            let drain = async {
                collection_finished.cancelled().await;
                let _ = state_rx.wait_for(|state| state.has_exited).await;
                tokio::time::sleep(REMOTE_OUTPUT_DRAIN_GRACE).await;
                // An active poll keeps its own deadline, including transport recovery.
                interaction_lock.lock_owned().await
            };
            tokio::pin!(drain);
            let mut final_drain = false;
            let mut last_seq: u64 = 0;
            loop {
                let received = tokio::select! {
                    received = events.recv() => Some(received),
                    guard = &mut drain, if output_drain_policy == OutputDrainPolicy::WaitForOutputClosure
                        && !final_drain => {
                        // Later polls must remain able to collect output while this read recovers.
                        drop(guard);
                        final_drain = true;
                        None
                    }
                };
                let event = match received {
                    Some(Ok(event)) => Some(event),
                    Some(Err(broadcast::error::RecvError::Lagged(_))) | None => None,
                    Some(Err(broadcast::error::RecvError::Closed)) => {
                        state_tx.send_modify(|state| {
                            state.failed("exec-server process event stream closed".to_string());
                        });
                        break;
                    }
                };
                let event_seq = event.as_ref().and_then(|event| match event {
                    ExecProcessEvent::Output(chunk) => Some(chunk.seq),
                    ExecProcessEvent::Exited { seq, .. } | ExecProcessEvent::Closed { seq } => {
                        Some(*seq)
                    }
                    ExecProcessEvent::Failed(_) => None,
                });
                let missing_sandbox_denial = matches!(
                    event.as_ref(),
                    Some(ExecProcessEvent::Exited {
                        sandbox_denied: None,
                        ..
                    })
                );
                if event.is_none()
                    || event_seq.is_some_and(|seq| seq > last_seq.saturating_add(1))
                    || missing_sandbox_denial
                {
                    // The final drain read waits for transport recovery and collects retained
                    // output before closing an idle session with inherited pipes still open.
                    let response = match process
                        .read(
                            Some(last_seq),
                            /*max_bytes*/ None,
                            /*wait_ms*/ Some(0),
                        )
                        .await
                    {
                        Ok(response) => response,
                        Err(err) => {
                            state_tx.send_modify(|state| state.failed(err.to_string()));
                            break;
                        }
                    };
                    let ExecReadResponse {
                        chunks,
                        next_seq,
                        exited,
                        exit_code,
                        closed,
                        failure,
                        sandbox_denied,
                    } = response;
                    for chunk in chunks.into_iter().filter(|chunk| chunk.seq > last_seq) {
                        let bytes = chunk.chunk.into_inner();
                        let mut guard = output_buffer.lock().await;
                        guard.push_chunk(chunk.stream, &bytes);
                        drop(guard);
                        let _ = output_tx.send(bytes);
                        output_notify.notify_waiters();
                    }
                    last_seq = last_seq.max(next_seq.saturating_sub(1));
                    if let Some(message) = failure {
                        state_tx.send_modify(|state| state.failed(message));
                        break;
                    }
                    if sandbox_denied || exited {
                        state_tx.send_modify(|state| {
                            state.sandbox_denied |= sandbox_denied;
                            if exited {
                                state.exited(exit_code);
                            }
                        });
                    }
                    if closed || final_drain {
                        break;
                    }
                    if exited && output_drain_policy == OutputDrainPolicy::BoundedAfterExit {
                        cancellation_token.cancel();
                    }
                    continue;
                }

                let Some(event) = event else {
                    continue;
                };
                match event {
                    ExecProcessEvent::Output(chunk) => {
                        if chunk.seq <= last_seq {
                            continue;
                        }
                        last_seq = chunk.seq;
                        let bytes = chunk.chunk.into_inner();
                        let mut guard = output_buffer.lock().await;
                        guard.push_chunk(chunk.stream, &bytes);
                        drop(guard);
                        let _ = output_tx.send(bytes);
                        output_notify.notify_waiters();
                    }
                    ExecProcessEvent::Exited {
                        seq,
                        exit_code,
                        sandbox_denied,
                    } => {
                        if seq <= last_seq {
                            continue;
                        }
                        last_seq = seq;
                        state_tx.send_modify(|state| {
                            state.sandbox_denied |= sandbox_denied.unwrap_or(false);
                            state.exited(Some(exit_code));
                        });
                        if output_drain_policy == OutputDrainPolicy::BoundedAfterExit {
                            cancellation_token.cancel();
                        }
                    }
                    ExecProcessEvent::Closed { seq } => {
                        if seq <= last_seq {
                            continue;
                        }
                        break;
                    }
                    ExecProcessEvent::Failed(message) => {
                        state_tx.send_modify(|state| state.failed(message));
                        break;
                    }
                }
            }
            drop(close_output);
            cancellation_token.cancel();
            if final_drain {
                tokio::spawn(async move {
                    let _ = process.terminate().await;
                });
            }
        })
    }

    fn spawn_local_output_task(
        mut stdout: tokio::sync::mpsc::Receiver<Vec<u8>>,
        mut stderr: tokio::sync::mpsc::Receiver<Vec<u8>>,
        output_handles: OutputHandles,
        output_tx: broadcast::Sender<Vec<u8>>,
    ) -> JoinHandle<()> {
        let OutputHandles {
            output_buffer,
            output_notify,
            output_closed,
            output_marks,
            ..
        } = output_handles;
        let close_output = output_closed.drop_guard();
        tokio::spawn(async move {
            let _close_output = close_output;
            let mut marks = [0u64; 2];
            while marks != [CLOSED; 2] {
                let (stream, chunk) = tokio::select! {
                    chunk = stdout.recv(), if marks[0] != CLOSED => (ExecOutputStream::Stdout, chunk),
                    chunk = stderr.recv(), if marks[1] != CLOSED => (ExecOutputStream::Stderr, chunk),
                };
                let own = usize::from(stream != ExecOutputStream::Stdout);
                match chunk {
                    Some(chunk) if chunk.is_empty() => marks[own] += 1,
                    Some(chunk) => {
                        output_buffer.lock().await.push_chunk(stream, &chunk);
                        let _ = output_tx.send(chunk);
                        output_notify.notify_waiters();
                        continue;
                    }
                    None => marks[own] = CLOSED,
                }
                output_marks.seen.send_replace(marks);
            }
        })
    }
}

impl Drop for UnifiedExecProcess {
    fn drop(&mut self) {
        if self.state_rx.borrow().cleanup_complete {
            return;
        }
        match self.startup_handoff.get() {
            Some(StartupHandoff::Abandoned) => {}
            None if !self.exit_reported() => self.abandon_start(),
            None | Some(StartupHandoff::Managed) => self.terminate(),
        }
    }
}
