//! Early exit reports from a process that outlives the command it runs.
//!
//! A launcher that stays alive for the processes a command left running, such
//! as a sandbox's PID 1 or a terminal's session leader, cannot report the
//! command's exit through its own wait status until they all end. It writes
//! the command's exit code to a pipe instead, as four little-endian bytes.
//! The handle then reports the exit at once, while the launcher's process
//! group stays alive for as long as anything the command left behind.
//!
//! Some launchers cannot be asked to stop with a signal: one to bubblewrap's
//! outer process ends the whole namespace at once. For those the pipe is a
//! socket pair, and one byte written back asks the launcher to send SIGTERM
//! to everything it keeps.

use std::io;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::fd::RawFd;
use std::sync::Arc;

use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::sync::oneshot;

use crate::process::SpawnedProcess;

/// A pipe on which a launcher reports its command's exit code.
pub struct ExitReportPipe {
    read_end: OwnedFd,
    write_end: OwnedFd,
    /// The launcher reads stop requests from its end.
    stop_requests: bool,
}

impl ExitReportPipe {
    /// Create the pipe. Both ends are close-on-exec, so only a launch that
    /// lists `child_fd` as inherited passes the write end on.
    pub fn new() -> io::Result<Self> {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` is a valid array of two descriptors to fill.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Self::from_new_fds(fds, /*stop_requests*/ false)
    }

    /// Like `new`, for a launcher that also reads stop requests from its
    /// end: the handle's group stop then asks the launcher instead of
    /// signalling its group.
    pub fn with_stop_requests() -> io::Result<Self> {
        let mut fds = [0 as RawFd; 2];
        // SAFETY: `fds` is a valid array of two descriptors to fill.
        if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } == -1
        {
            return Err(io::Error::last_os_error());
        }
        Self::from_new_fds(fds, /*stop_requests*/ true)
    }

    fn from_new_fds(fds: [RawFd; 2], stop_requests: bool) -> io::Result<Self> {
        // SAFETY: the caller just created these descriptors and nothing else owns them.
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        for fd in [&read_end, &write_end] {
            // SAFETY: fcntl only changes this process's flags on a live descriptor.
            if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self {
            read_end,
            write_end,
            stop_requests,
        })
    }

    /// The write end's number, which the launched process inherits unchanged.
    pub fn child_fd(&self) -> RawFd {
        self.write_end.as_raw_fd()
    }

    /// Close this process's copy of the write end after the launch and attach
    /// the read end to the spawned process.
    pub fn attach(self, spawned: SpawnedProcess) -> SpawnedProcess {
        drop(self.write_end);
        if self.stop_requests
            && let Ok(stop_channel) = self.read_end.try_clone()
        {
            spawned.session.set_stop_channel(stop_channel);
        }
        spawned.with_exit_report(self.read_end)
    }
}

impl SpawnedProcess {
    /// Report the exit code read from `read_end` as this process's exit, even
    /// while the process itself stays alive. If the pipe closes without a
    /// code, the process's own exit is reported as usual.
    fn with_exit_report(mut self, read_end: OwnedFd) -> Self {
        let (exit_tx, exit_rx) = oneshot::channel();
        let mut own_exit = std::mem::replace(&mut self.exit_rx, exit_rx);
        let exit_code = Arc::clone(self.session.exit_code_cell());
        self.session.mark_exit_reported_early();
        tokio::spawn(async move {
            let reported = tokio::select! {
                biased;
                code = read_exit_code(read_end) => code,
                code = &mut own_exit => {
                    if let Ok(code) = code {
                        let _ = exit_tx.send(code);
                    }
                    return;
                }
            };
            let code = match reported {
                Some(code) => code,
                None => match own_exit.await {
                    Ok(code) => code,
                    Err(_) => return,
                },
            };
            let _ = exit_code.set(code);
            let _ = exit_tx.send(code);
        });
        self
    }
}

/// Read one exit code. Return `None` if the pipe closes or fails first.
async fn read_exit_code(read_end: OwnedFd) -> Option<i32> {
    // SAFETY: fcntl only changes this process's flags on a live descriptor.
    let flags = unsafe { libc::fcntl(read_end.as_raw_fd(), libc::F_GETFL) };
    if flags == -1
        || unsafe {
            libc::fcntl(
                read_end.as_raw_fd(),
                libc::F_SETFL,
                flags | libc::O_NONBLOCK,
            )
        } == -1
    {
        return None;
    }
    let read_end = AsyncFd::with_interest(read_end, Interest::READABLE).ok()?;
    let mut code = [0u8; 4];
    let mut filled = 0;
    while filled < code.len() {
        let mut ready = read_end.readable().await.ok()?;
        let rest = &mut code[filled..];
        let read = ready.try_io(|fd| {
            // SAFETY: `rest` is valid for its length.
            let read = unsafe { libc::read(fd.as_raw_fd(), rest.as_mut_ptr().cast(), rest.len()) };
            if read == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(read as usize)
            }
        });
        match read {
            Ok(Ok(0)) => return None,
            Ok(Ok(read)) => filled += read,
            Ok(Err(err)) if err.kind() == io::ErrorKind::Interrupted => {}
            Ok(Err(_)) => return None,
            // Not ready after all.
            Err(_) => {}
        }
    }
    Some(i32::from_le_bytes(code))
}

/// Ask the launcher at the other end of `stop_channel` to stop what it
/// keeps. Return false if no launcher is there to read the request.
pub(crate) fn request_stop(stop_channel: &OwnedFd) -> bool {
    let request = [1u8];
    // A launcher that has gone must not raise SIGPIPE here.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = libc::MSG_NOSIGNAL;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let flags = 0;
    // SAFETY: `request` is valid for its length.
    let sent = unsafe {
        libc::send(
            stop_channel.as_raw_fd(),
            request.as_ptr().cast(),
            request.len(),
            flags,
        )
    };
    sent == request.len() as isize
}

/// Write `code` to `fd` in the format `ExitReportPipe` reads. Launchers call
/// this once, when their command exits.
pub fn write_exit_code(fd: RawFd, code: i32) -> io::Result<()> {
    let bytes = code.to_le_bytes();
    // SAFETY: `bytes` is valid for its length. Four bytes fit a pipe atomically.
    let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if written == bytes.len() as isize {
        Ok(())
    } else if written == -1 {
        Err(io::Error::last_os_error())
    } else {
        Err(io::Error::other("short write of exit code"))
    }
}
