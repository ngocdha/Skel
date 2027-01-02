//! Subprocess spawning, polling, and process-group termination for the Claude Code CLI.
//!
//! Runs short-lived auth/status probes and long-lived stdio sessions with bounded timeouts,
//! cancellation support, and clean process-group teardown (`killpg`) so no child process
//! outlives Skel.

use std::io::Read;
use std::io::Seek;
use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use nix::errno::Errno;
use nix::poll::PollFd;
use nix::poll::PollFlags;
use nix::poll::poll;
use nix::sys::signal::Signal;
use nix::sys::signal::killpg;
use nix::unistd::Pid;
use serde::Serialize;

#[derive(Serialize)]
pub struct Timing {
    spawn_us: u128,
    first_stdout_us: Option<u128>,
    total_us: u128,
}

// Keep the leader unreaped until stdout closes. A descendant can hold the pipe
// open even after the leader exits. On cancellation kill the whole group.
pub struct Group {
    pub child: Child,
    reaped: bool,
}

impl Group {
    pub fn spawn(cmd: &mut Command) -> Result<Self> {
        Ok(Self {
            child: cmd.process_group(0).spawn()?,
            reaped: false,
        })
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        let _ = killpg(Pid::from_raw(self.child.id() as i32), Signal::SIGKILL);
        let _ = self.child.wait();
    }
}

pub fn run(
    cmd: &mut Command,
    input: &[u8],
    interrupted: &AtomicBool,
    limit: Duration,
) -> Result<(Vec<u8>, Timing)> {
    let (data, timing, success) = run_to_end(cmd, input, interrupted, limit)?;
    ensure!(success, "subprocess failed");
    Ok((data, timing))
}

/// The same, for a command whose words count when it fails too. Whether it went well comes last.
pub fn run_to_end(
    cmd: &mut Command,
    input: &[u8],
    interrupted: &AtomicBool,
    limit: Duration,
) -> Result<(Vec<u8>, Timing, bool)> {
    // An anonymous file avoids blocking on a child that never reads stdin.
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input)?;
    stdin.rewind()?;
    cmd.stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    ensure!(!interrupted.load(Ordering::SeqCst), "interrupted");
    let start = Instant::now();
    let mut group = Group::spawn(cmd)?;
    let spawn_us = start.elapsed().as_micros();
    let mut stdout = group.child.stdout.take().context("child has no stdout")?;
    let mut data = Vec::new();
    let mut first_stdout_us = None;
    let mut buf = [0; 4096];
    let mut eof = false;
    let success = loop {
        ensure!(!interrupted.load(Ordering::SeqCst), "interrupted");
        ensure!(start.elapsed() < limit, "timed out");
        if eof {
            if let Some(status) = group.child.try_wait()? {
                // Already reaped. Never signal a potentially reused PID.
                group.reaped = true;
                break status.success();
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        let mut fds = [PollFd::new(stdout.as_fd(), PollFlags::POLLIN)];
        match poll(&mut fds, 25u16) {
            Ok(0) | Err(Errno::EINTR) => continue,
            Err(_) => bail!("poll failed"),
            Ok(_) => {}
        }
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            eof = true;
            continue;
        }
        first_stdout_us.get_or_insert(start.elapsed().as_micros());
        ensure!(data.len() + n <= 65536, "output limit");
        data.extend_from_slice(&buf[..n]);
    };
    Ok((
        data,
        Timing {
            spawn_us,
            first_stdout_us,
            total_us: start.elapsed().as_micros(),
        },
        success,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_keeps_its_words_only_for_who_asks_for_them() {
        let stop = AtomicBool::new(false);
        let limit = Duration::from_secs(10);
        let shell = |script: &str| {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script]);
            cmd
        };
        let (said, _, success) =
            run_to_end(&mut shell("cat; exit 3"), b"in", &stop, limit).unwrap();
        assert_eq!((said.as_slice(), success), (&b"in"[..], false));
        let error = run(&mut shell("exit 3"), b"", &stop, limit).err().unwrap();
        assert_eq!(error.to_string(), "subprocess failed");
        assert!(run(&mut shell("true"), b"", &stop, limit).is_ok());
        stop.store(true, Ordering::SeqCst);
        let error = run(&mut shell("true"), b"", &stop, limit).err().unwrap();
        assert_eq!(error.to_string(), "interrupted");
    }
}
