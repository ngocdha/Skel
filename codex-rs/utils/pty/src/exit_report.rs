//! Early exit reports from a process that outlives the command it runs.
//!
//! A launcher that stays alive for the processes a command left running, such
//! as a sandbox's PID 1 or a terminal's session leader, cannot report the
//! command's exit through its own wait status until they all end. It writes
//! the command's exit code to a pipe instead, as four little-endian bytes.
//! The handle then reports the exit at once, while the launcher's process
//! group stays alive for as long as anything the command left behind. A
//! launcher whose command leaves nothing running writes nothing and exits, so
//! the handle reports the launcher's own exit as usual.
//!
//! A launcher that reported early keeps its end open while it lingers, and
//! writes one more byte once nothing it keeps is left, just before it exits.
//! Until then the handle counts the group as alive without probing it; after
//! that byte, as gone. A probe could still see the launcher itself, or the
//! sandbox tearing down, as a member. A launcher that goes without the byte,
//! for example killed, leaves the group to the usual probe, which still finds
//! anything it left running. The launcher must keep its end out of the
//! command, or a process the command left behind would hold it open.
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
use tokio::sync::watch;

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
        // Linux creates both ends close-on-exec at once, so a launch on another
        // thread cannot inherit them. macOS has no pipe2.
        // SAFETY: `fds` is a valid array of two descriptors to fill.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let created = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
        // SAFETY: `fds` is a valid array of two descriptors to fill.
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let created = unsafe { libc::pipe(fds.as_mut_ptr()) };
        if created == -1 {
            return Err(io::Error::last_os_error());
        }
        Self::from_new_fds(fds, /*stop_requests*/ false)
    }

    /// Like `new`, for a launcher that also reads stop requests from its
    /// end: the handle's group stop then asks the launcher instead of
    /// signalling its group.
    pub fn with_stop_requests() -> io::Result<Self> {
        let mut fds = [0 as RawFd; 2];
        // As in `new`: close-on-exec from the start where the platform allows.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let kind = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let kind = libc::SOCK_STREAM;
        // SAFETY: `fds` is a valid array of two descriptors to fill.
        if unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, fds.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let pipe = Self::from_new_fds(fds, /*stop_requests*/ true)?;
        // Without MSG_NOSIGNAL, a stop request to a launcher that has gone
        // would raise SIGPIPE. The socket option keeps it from this end.
        #[cfg(any(target_vendor = "apple", target_os = "freebsd"))]
        {
            let on: libc::c_int = 1;
            // SAFETY: `on` is valid for its size, on a live socket.
            if unsafe {
                libc::setsockopt(
                    pipe.read_end.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_NOSIGPIPE,
                    (&on as *const libc::c_int).cast(),
                    std::mem::size_of_val(&on) as libc::socklen_t,
                )
            } == -1
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(pipe)
    }

    fn from_new_fds(fds: [RawFd; 2], stop_requests: bool) -> io::Result<Self> {
        // SAFETY: the caller just created these descriptors and nothing else owns them.
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        // Elsewhere the descriptors are set close-on-exec only now, which
        // leaves a short window for a launch on another thread.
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

/// What the handle knows about a launcher that reports its command's exit
/// on a pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LauncherState {
    /// The launcher runs: its command still runs, or it keeps what the
    /// command left running. Its group counts as alive.
    Keeping,
    /// The launcher said nothing it keeps is left. Its group counts as gone.
    Released,
    /// The launcher closed the pipe or exited without saying so. Its group
    /// is probed as usual.
    Unknown,
}

impl SpawnedProcess {
    /// Report the exit code read from `read_end` as this process's exit, even
    /// while the process itself stays alive. If the pipe closes without a
    /// code, the process's own exit is reported as usual. After a code, keep
    /// reading for the launcher's release (see the module docs).
    fn with_exit_report(mut self, read_end: OwnedFd) -> Self {
        let (exit_tx, exit_rx) = oneshot::channel();
        let mut own_exit = std::mem::replace(&mut self.exit_rx, exit_rx);
        let exit_code = Arc::clone(self.session.exit_code_cell());
        let (state_tx, state_rx) = watch::channel(LauncherState::Keeping);
        self.session.set_launcher_state(state_rx);
        tokio::spawn(async move {
            let reader = ReportReader::new(read_end);
            let reported = match &reader {
                Some(reader) => tokio::select! {
                    biased;
                    code = reader.read_exit_code() => code,
                    code = &mut own_exit => {
                        state_tx.send_replace(LauncherState::Unknown);
                        if let Ok(code) = code {
                            let _ = exit_tx.send(code);
                        }
                        return;
                    }
                },
                None => None,
            };
            let (Some(code), Some(reader)) = (reported, reader) else {
                state_tx.send_replace(LauncherState::Unknown);
                if let Ok(code) = own_exit.await {
                    let _ = exit_tx.send(code);
                }
                return;
            };
            let _ = exit_code.set(code);
            let _ = exit_tx.send(code);
            // The launcher's own exit without the byte, as after a leak of its
            // end into another process, leaves the group to the probe.
            let mut release = [0u8];
            let released = tokio::select! {
                biased;
                released = reader.read_exact(&mut release) => released,
                _ = &mut own_exit => false,
            };
            state_tx.send_replace(if released {
                LauncherState::Released
            } else {
                LauncherState::Unknown
            });
        });
        self
    }
}

/// Reads a launcher's reports without blocking the runtime.
struct ReportReader(AsyncFd<OwnedFd>);

impl ReportReader {
    fn new(read_end: OwnedFd) -> Option<Self> {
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
        AsyncFd::with_interest(read_end, Interest::READABLE)
            .ok()
            .map(Self)
    }

    /// Read one exit code. Return `None` if the pipe closes or fails first.
    async fn read_exit_code(&self) -> Option<i32> {
        let mut code = [0u8; 4];
        self.read_exact(&mut code)
            .await
            .then(|| i32::from_le_bytes(code))
    }

    /// Fill `buf`. Return false if the pipe closes or fails first.
    async fn read_exact(&self, buf: &mut [u8]) -> bool {
        let mut filled = 0;
        while filled < buf.len() {
            let Ok(mut ready) = self.0.readable().await else {
                return false;
            };
            let rest = &mut buf[filled..];
            let read = ready.try_io(|fd| {
                // SAFETY: `rest` is valid for its length.
                let read =
                    unsafe { libc::read(fd.as_raw_fd(), rest.as_mut_ptr().cast(), rest.len()) };
                if read == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(read as usize)
                }
            });
            match read {
                Ok(Ok(0)) => return false,
                Ok(Ok(read)) => filled += read,
                Ok(Err(err)) if err.kind() == io::ErrorKind::Interrupted => {}
                Ok(Err(_)) => return false,
                // Not ready after all.
                Err(_) => {}
            }
        }
        true
    }
}

/// Read one exit code. Return `None` if the pipe closes or fails first.
#[cfg(test)]
async fn read_exit_code(read_end: OwnedFd) -> Option<i32> {
    ReportReader::new(read_end)?.read_exit_code().await
}

/// Ask the launcher at the other end of `stop_channel` to stop what it
/// keeps. Return false if no launcher is there to read the request.
pub(crate) fn request_stop(stop_channel: &OwnedFd) -> bool {
    let request = [1u8];
    // A launcher that has gone must not raise SIGPIPE here. Where there is no
    // MSG_NOSIGNAL, `with_stop_requests` set SO_NOSIGPIPE on the socket.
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

/// Tell the host, after `write_exit_code`, that nothing the launcher keeps is
/// left. Launchers call this once, just before they exit.
pub fn write_release(fd: RawFd) -> io::Result<()> {
    let byte = [0u8];
    loop {
        // SAFETY: `byte` is valid for its length.
        let written = unsafe { libc::write(fd, byte.as_ptr().cast(), byte.len()) };
        if written == 1 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

#[cfg(test)]
#[path = "exit_report_tests.rs"]
mod tests;
