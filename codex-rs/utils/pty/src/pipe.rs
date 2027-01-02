//! Pipe I/O and process-tree ownership on top of the shared local child launcher.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::io::ErrorKind;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::fd::OwnedFd;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;

use crate::ChildStdin;
use crate::Command;
#[cfg(unix)]
use crate::DescriptorPolicy;
#[cfg(unix)]
use crate::ProcessMode;
use crate::child_command::ChildDropPolicy;
use anyhow::Result;
#[cfg(unix)]
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
#[cfg(unix)]
use tokio::sync::Notify;
use tokio::sync::mpsc;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::process::ChildTerminator;
use crate::process::ProcessHandle;
use crate::process::ProcessSignal;
use crate::process::SpawnedProcess;
use crate::process::exit_code_from_status;

#[cfg(windows)]
enum WindowsChildTerminator {
    Job(Arc<crate::win::JobObject>),
    Process(u32),
}

struct PipeChildTerminator {
    #[cfg(windows)]
    windows: WindowsChildTerminator,
    #[cfg(unix)]
    process_group_id: u32,
    /// The leader's pidfd, opened before the leader can be reaped. Only the
    /// group methods use it; the stock signals keep the numeric group ID.
    #[cfg(unix)]
    leader: crate::process_group::LeaderPidfd,
    /// Stops the group if this process is killed. It ends with the right to signal the group.
    #[cfg(target_os = "macos")]
    _death_watch: Option<crate::death_watch::DeathWatch>,
}

impl ChildTerminator for PipeChildTerminator {
    #[cfg(unix)]
    fn request_exit(&self) -> bool {
        crate::process_group::terminate_process_group(self.process_group_id).unwrap_or(false)
    }

    #[cfg(unix)]
    fn group_alive(&self) -> bool {
        crate::process_group::group_alive(&self.leader, self.process_group_id)
    }

    #[cfg(unix)]
    fn request_group_exit(&self) -> bool {
        self.leader
            .signal_group(libc::SIGTERM)
            .unwrap_or_else(|| self.request_exit())
    }

    #[cfg(unix)]
    fn kill_group(&mut self) -> io::Result<()> {
        match self.leader.signal_group(libc::SIGKILL) {
            Some(_) => Ok(()),
            None => self.kill(),
        }
    }

    fn signal(&mut self, signal: ProcessSignal) -> io::Result<()> {
        match signal {
            ProcessSignal::Interrupt => {
                #[cfg(unix)]
                {
                    crate::process_group::interrupt_process_group(self.process_group_id)
                }

                #[cfg(windows)]
                {
                    self.kill()
                }

                #[cfg(not(any(unix, windows)))]
                {
                    Err(crate::process::unsupported_signal(signal))
                }
            }
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        {
            crate::process_group::kill_process_group(self.process_group_id)
        }

        #[cfg(windows)]
        {
            match &self.windows {
                WindowsChildTerminator::Job(job) => job.terminate(),
                WindowsChildTerminator::Process(pid) => kill_process(*pid),
            }
        }

        #[cfg(not(any(unix, windows)))]
        {
            Ok(())
        }
    }
}

#[cfg(windows)]
fn kill_process(pid: u32) -> io::Result<()> {
    unsafe {
        let handle = winapi::um::processthreadsapi::OpenProcess(
            winapi::um::winnt::PROCESS_TERMINATE,
            0,
            pid,
        );
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let success = winapi::um::processthreadsapi::TerminateProcess(handle, 1);
        let err = io::Error::last_os_error();
        winapi::um::handleapi::CloseHandle(handle);
        if success == 0 { Err(err) } else { Ok(()) }
    }
}

async fn read_output_stream<R>(mut reader: R, output_tx: mpsc::Sender<Vec<u8>>)
where
    R: AsyncRead + Unpin,
{
    let mut buf = vec![0u8; 8_192];
    while forward_output_chunk(&mut reader, &mut buf, &output_tx).await {}
}

/// Read one chunk and forward it. Return false at EOF or on a read error.
async fn forward_output_chunk<R>(
    reader: &mut R,
    buf: &mut [u8],
    output_tx: &mpsc::Sender<Vec<u8>>,
) -> bool
where
    R: AsyncRead + Unpin,
{
    match reader.read(buf).await {
        Ok(0) => false,
        Ok(n) => {
            let _ = output_tx.send(buf[..n].to_vec()).await;
            true
        }
        Err(ref e) if e.kind() == ErrorKind::Interrupted => true,
        Err(_) => false,
    }
}

/// Like `forward_output_chunk`, or forward what is there and a mark if one was requested.
#[cfg(unix)]
async fn forward_output_chunk_or_mark<R>(
    reader: &mut BufReader<R>,
    buf: &mut [u8],
    output_tx: &mpsc::Sender<Vec<u8>>,
    mark: &Notify,
) -> bool
where
    R: AsyncRead + AsRawFd + Unpin,
{
    let requested = tokio::select! {
        biased;
        () = mark.notified() => true,
        // This waits and takes nothing out, so what it finds is there for the next step.
        _ = reader.fill_buf() => false,
    };
    if !requested {
        return forward_output_chunk(reader, buf, output_tx).await;
    }
    let taken = reader.buffer().to_vec();
    if !taken.is_empty() {
        reader.consume(taken.len());
        let _ = output_tx.send(taken).await;
    }
    let fd = reader.get_ref().as_raw_fd();
    crate::unix_io::forward_then_mark(|buf| read_now(fd, buf), output_tx).await;
    true
}

/// Read what a pipe has. Tokio made it one that does not block.
#[cfg(unix)]
fn read_now(fd: RawFd, buf: &mut [u8]) -> io::Result<usize> {
    // SAFETY: `buf` is valid for `buf.len()` bytes, and its caller holds the reader of `fd`.
    let read = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    usize::try_from(read).map_err(|_| io::Error::last_os_error())
}

/// Like `read_output_stream`, but a handover request stops reading and sends
/// back the pipe's read end, still open, instead of closing it.
#[cfg(unix)]
async fn read_output_stream_until_handover<R>(
    mut reader: BufReader<R>,
    output_tx: mpsc::Sender<Vec<u8>>,
    mut handover: oneshot::Receiver<oneshot::Sender<OwnedFd>>,
    into_fd: fn(R) -> io::Result<OwnedFd>,
    mark: Arc<Notify>,
) where
    R: AsyncRead + AsRawFd + Unpin,
{
    let mut buf = vec![0u8; 8_192];
    loop {
        tokio::select! {
            biased;
            request = &mut handover => {
                match request {
                    Ok(reply) => {
                        if let Ok(read_end) = into_fd(reader.into_inner()) {
                            let _ = reply.send(read_end);
                        }
                    }
                    // The handle is gone, so nothing can ask any more.
                    Err(_) => read_output_stream(reader, output_tx).await,
                }
                return;
            }
            more = forward_output_chunk_or_mark(&mut reader, &mut buf, &output_tx, &mark) => {
                if !more {
                    return;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum PipeStdinMode {
    Piped,
    Null,
    /// No stdin, and on Linux one pipe for stdout and stderr, which keeps the order of what is written.
    NullAndOneOutput,
}

/// Gives the stdout and the stderr of `command` an end each of one pipe, and returns the one to read from.
///
/// The second end is opened anew. As a copy it would share with the first whether a write waits for space. A
/// program that turns this off for its errors, as Node.js does, would then make others lose output.
#[cfg(target_os = "linux")]
fn share_output(command: &mut Command) -> io::Result<tokio::process::ChildStdout> {
    let (reader, writer) = io::pipe()?;
    let second = std::fs::OpenOptions::new()
        .write(true)
        .open(format!("/proc/self/fd/{}", writer.as_raw_fd()))?;
    let reader = tokio::process::ChildStdout::from_std(OwnedFd::from(reader).into())?;
    command.stdout_file = Some(writer.into());
    command.stderr_file = Some(second.into());
    Ok(reader)
}

/// On Windows, process-tree containment is best-effort because Tokio returns
/// only after the root process starts, so job assignment cannot be atomic.
async fn spawn_process_with_stdin_mode(
    program: &OsStr,
    args: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    arg0: &Option<String>,
    stdin_mode: PipeStdinMode,
    inherited_fds: &[i32],
) -> Result<SpawnedProcess> {
    if program.is_empty() {
        anyhow::bail!("missing program for pipe spawn");
    }

    #[cfg(not(unix))]
    let _ = inherited_fds;

    let mut command = Command::new(program);
    #[cfg(unix)]
    if let Some(arg0) = arg0 {
        command.arg0(arg0);
    }
    #[cfg(unix)]
    command
        .process_mode(ProcessMode::NewSession)
        .descriptor_policy(DescriptorPolicy::Explicit)
        .inherit_fds(inherited_fds);
    #[cfg(target_os = "linux")]
    command.terminate_on_parent_death();
    #[cfg(not(unix))]
    let _ = arg0;
    command
        .current_dir(cwd)
        .envs(env)
        .args(args)
        .drop_policy(ChildDropPolicy::ReapOnly)
        .stdin(match stdin_mode {
            PipeStdinMode::Piped => ChildStdin::Piped,
            PipeStdinMode::Null | PipeStdinMode::NullAndOneOutput => ChildStdin::Null,
        });
    // The ends to write to are closed here with the command. Without this it gets two pipes.
    #[cfg(target_os = "linux")]
    let one_output = match stdin_mode {
        PipeStdinMode::NullAndOneOutput => share_output(&mut command).ok(),
        PipeStdinMode::Piped | PipeStdinMode::Null => None,
    };

    #[cfg(windows)]
    let job = crate::win::JobObject::create().map(Arc::new);
    #[cfg(target_os = "linux")]
    let mut child =
        match crate::spawn_helper::spawn(&command, crate::spawn_helper::Setup::Pipe).await? {
            Some(child) => child,
            None => command.spawn()?,
        };
    #[cfg(not(target_os = "linux"))]
    let mut child = command.spawn()?;
    #[cfg(windows)]
    let windows_terminator = {
        // Accept the small race: a descendant created between spawn and
        // assignment is not guaranteed to join the job and can escape termination.
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("missing child pid"))?;
        let assigned_job = job.and_then(|job| {
            let crate::child::ChildKind::Tokio(child) = &child.inner;
            let process_handle = child
                .raw_handle()
                .ok_or_else(|| io::Error::other("missing child process handle"))?;
            job.assign_process(process_handle)?;
            Ok(job)
        });
        match assigned_job {
            Ok(job) => WindowsChildTerminator::Job(job),
            Err(err) => {
                log::warn!(
                    "Windows pipe process tree containment unavailable for pid {pid}: {err}"
                );
                WindowsChildTerminator::Process(pid)
            }
        }
    };
    #[cfg(unix)]
    let process_group_id = child
        .id()
        .ok_or_else(|| io::Error::other("missing child pid"))?;
    // Open the pidfd before the wait task can reap the leader.
    #[cfg(unix)]
    let leader = crate::process_group::LeaderPidfd::open(process_group_id);
    #[cfg(unix)]
    crate::process_group::end_first(process_group_id);
    // Without one the command runs as before, and only outlives a killed parent.
    #[cfg(target_os = "macos")]
    let death_watch = crate::death_watch::DeathWatch::start(process_group_id).ok();

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    #[cfg(target_os = "linux")]
    let stdout = one_output.or(stdout);
    let stderr = child.stderr.take();

    let (writer_tx, mut writer_rx) = mpsc::channel::<Vec<u8>>(128);
    let (stdout_tx, stdout_rx) = mpsc::channel::<Vec<u8>>(128);
    let (stderr_tx, stderr_rx) = mpsc::channel::<Vec<u8>>(128);
    let writer_handle = if let Some(stdin) = stdin {
        tokio::spawn(async move {
            let mut writer = stdin;
            while let Some(bytes) = writer_rx.recv().await {
                let _ = writer.write_all(&bytes).await;
                let _ = writer.flush().await;
            }
        })
    } else {
        drop(writer_rx);
        tokio::spawn(async {})
    };

    #[cfg(unix)]
    let mut output_handovers = Vec::new();
    #[cfg(unix)]
    let mut output_marks = Vec::new();
    let stdout_handle = stdout.map(|stdout| {
        let stdout_tx = stdout_tx.clone();
        #[cfg(unix)]
        {
            let (handover_tx, handover_rx) = oneshot::channel();
            output_handovers.push(handover_tx);
            let mark = Arc::new(Notify::new());
            output_marks.push(Arc::clone(&mark));
            tokio::spawn(read_output_stream_until_handover(
                BufReader::new(stdout),
                stdout_tx,
                handover_rx,
                tokio::process::ChildStdout::into_owned_fd,
                mark,
            ))
        }
        #[cfg(not(unix))]
        tokio::spawn(async move {
            read_output_stream(BufReader::new(stdout), stdout_tx).await;
        })
    });
    let stderr_handle = stderr.map(|stderr| {
        let stderr_tx = stderr_tx.clone();
        #[cfg(unix)]
        {
            let (handover_tx, handover_rx) = oneshot::channel();
            output_handovers.push(handover_tx);
            let mark = Arc::new(Notify::new());
            output_marks.push(Arc::clone(&mark));
            tokio::spawn(read_output_stream_until_handover(
                BufReader::new(stderr),
                stderr_tx,
                handover_rx,
                tokio::process::ChildStderr::into_owned_fd,
                mark,
            ))
        }
        #[cfg(not(unix))]
        tokio::spawn(async move {
            read_output_stream(BufReader::new(stderr), stderr_tx).await;
        })
    });

    let (exit_tx, exit_rx) = oneshot::channel::<i32>();
    let exit_code = Arc::new(OnceLock::new());
    let wait_exit_code = Arc::clone(&exit_code);
    #[cfg(windows)]
    let wait_job = match &windows_terminator {
        WindowsChildTerminator::Job(job) => Some(Arc::clone(job)),
        WindowsChildTerminator::Process(_) => None,
    };
    let wait_handle: JoinHandle<()> = tokio::spawn(async move {
        let code = match child.wait().await {
            Ok(status) => {
                #[cfg(windows)]
                if let Some(job) = wait_job
                    && let Err(err) = job.preserve_descendants()
                {
                    log::warn!(
                        "Windows pipe failed to preserve descendants after root exit: {err}"
                    );
                }
                exit_code_from_status(status)
            }
            Err(_) => -1,
        };
        let _ = wait_exit_code.set(code);
        let _ = exit_tx.send(code);
    });

    let handle = ProcessHandle::new(
        writer_tx,
        Box::new(PipeChildTerminator {
            #[cfg(windows)]
            windows: windows_terminator,
            #[cfg(unix)]
            process_group_id,
            #[cfg(unix)]
            leader,
            #[cfg(target_os = "macos")]
            _death_watch: death_watch,
        }),
        stdout_handle,
        stderr_handle,
        writer_handle,
        wait_handle,
        exit_code,
        /*pty_handles*/ None,
        /*resizer*/ None,
    );
    #[cfg(unix)]
    let handle = handle
        .with_output_handovers(output_handovers)
        .with_output_marks(output_marks);

    Ok(SpawnedProcess {
        session: handle,
        stdout_rx,
        stderr_rx,
        exit_rx,
    })
}

/// Spawn a process using regular pipes and preserve selected inherited file
/// descriptors across exec on Unix. The executable path retains its native encoding.
pub async fn spawn_process(
    program: impl AsRef<OsStr>,
    args: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    arg0: &Option<String>,
    inherited_fds: &[i32],
) -> Result<SpawnedProcess> {
    spawn_process_with_stdin_mode(
        program.as_ref(),
        args,
        cwd,
        env,
        arg0,
        PipeStdinMode::Piped,
        inherited_fds,
    )
    .await
}

/// Spawn a process using regular pipes, close stdin immediately, and preserve
/// selected inherited file descriptors across exec on Unix. The executable path
/// retains its native encoding.
pub async fn spawn_process_no_stdin(
    program: impl AsRef<OsStr>,
    args: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    arg0: &Option<String>,
    inherited_fds: &[i32],
) -> Result<SpawnedProcess> {
    spawn_process_with_stdin_mode(
        program.as_ref(),
        args,
        cwd,
        env,
        arg0,
        PipeStdinMode::Null,
        inherited_fds,
    )
    .await
}

/// Like [`spawn_process_no_stdin`], but on Linux all that the process writes to stdout and to stderr comes as
/// its stdout, in the order in which it was written. Elsewhere the two stay apart.
pub async fn spawn_process_one_output(
    program: impl AsRef<OsStr>,
    args: &[String],
    cwd: &Path,
    env: &HashMap<String, String>,
    arg0: &Option<String>,
    inherited_fds: &[i32],
) -> Result<SpawnedProcess> {
    spawn_process_with_stdin_mode(
        program.as_ref(),
        args,
        cwd,
        env,
        arg0,
        PipeStdinMode::NullAndOneOutput,
        inherited_fds,
    )
    .await
}

#[cfg(all(test, windows))]
#[path = "pipe_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "pipe_unix_tests.rs"]
mod unix_tests;
