//! A small process that keeps reading pipes whose writers outlive the host.
//!
//! A background server left running after the host exits still writes to the
//! pipes the host read. Without a reader it would get SIGPIPE, or block once a
//! pipe fills. The drain process reads those pipes and discards the bytes, so
//! nothing reaches the disk. It runs in its own session without a parent-death
//! signal, keeps only the pipes, and exits once every writer has closed them.

use std::ffi::OsString;
use std::io;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;

/// The argument that runs an arg0-dispatching executable as the drain process.
pub const OUTPUT_DRAIN_ARG1: &str = "--codex-run-as-output-drain";

/// Start the drain process from `exe`, which must dispatch
/// `OUTPUT_DRAIN_ARG1` to `run_output_drain_main`, and give it `read_ends`.
/// The process is not waited for after the host exits.
pub fn spawn_output_drain(exe: &Path, read_ends: Vec<OwnedFd>) -> io::Result<()> {
    if read_ends.is_empty() {
        return Ok(());
    }
    let fds: Vec<RawFd> = read_ends.iter().map(AsRawFd::as_raw_fd).collect();
    let mut command = std::process::Command::new(exe);
    command
        .arg(OUTPUT_DRAIN_ARG1)
        .args(fds.iter().map(ToString::to_string))
        // It outlives the host and needs none of the host's settings or secrets.
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: the child hook only calls async-signal-safe setsid and fcntl.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            crate::pty::make_fds_inheritable(&fds)
        });
    }
    let mut child = command.spawn()?;
    drop(read_ends);
    // Reap the drain process if it ends while the host still runs.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Entry point for `OUTPUT_DRAIN_ARG1`: drain the descriptors named by `args`
/// to EOF, then exit.
pub fn run_output_drain_main(args: impl IntoIterator<Item = OsString>) -> ! {
    let fds: Vec<RawFd> = args
        .into_iter()
        .filter_map(|arg| arg.to_str()?.parse().ok())
        .filter(|fd| *fd > 2)
        .collect();
    close_other_fds(&fds);
    // SAFETY: the host passed these descriptors to this process alone.
    let read_ends = fds
        .into_iter()
        .map(|fd| unsafe { OwnedFd::from_raw_fd(fd) })
        .collect();
    drain_to_eof(read_ends);
    std::process::exit(0)
}

/// Close every inherited descriptor above stderr that is not in `keep`.
fn close_other_fds(keep: &[RawFd]) {
    let Ok(entries) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    // Collect first: the directory listing holds a descriptor of its own.
    let open: Vec<RawFd> = entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
        .collect();
    for fd in open {
        if fd > 2 && !keep.contains(&fd) {
            // SAFETY: nothing in this process uses the inherited descriptor.
            unsafe { libc::close(fd) };
        }
    }
}

/// Read each pipe and discard the bytes until all of them reach EOF.
pub(crate) fn drain_to_eof(mut read_ends: Vec<OwnedFd>) {
    let mut buf = vec![0u8; 64 * 1024];
    while !read_ends.is_empty() {
        let mut polls: Vec<libc::pollfd> = read_ends
            .iter()
            .map(|fd| libc::pollfd {
                fd: fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            })
            .collect();
        // SAFETY: `polls` is a valid array of `polls.len()` entries.
        let ready = unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, -1) };
        if ready == -1 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        let mut open = Vec::with_capacity(read_ends.len());
        for (read_end, poll) in read_ends.into_iter().zip(polls) {
            if poll.revents == 0 || read_chunk(&read_end, &mut buf) {
                open.push(read_end);
            }
        }
        read_ends = open;
    }
}

/// Read and discard one chunk. Return false at EOF or on a read error.
fn read_chunk(read_end: &OwnedFd, buf: &mut [u8]) -> bool {
    // SAFETY: `buf` is valid for `buf.len()` bytes.
    let read = unsafe { libc::read(read_end.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
    if read > 0 {
        return true;
    }
    read == -1
        && matches!(
            io::Error::last_os_error().kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
        )
}
