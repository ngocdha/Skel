use std::io::{Read, Seek, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, poll};
use nix::sys::signal::{Signal, killpg};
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
struct Group {
    child: Child,
    reaped: bool,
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
    // An anonymous file avoids blocking on a child that never reads stdin.
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input)?;
    stdin.rewind()?;
    cmd.stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    ensure!(!interrupted.load(Ordering::SeqCst), "interrupted");
    let start = Instant::now();
    let mut group = Group {
        child: cmd.spawn()?,
        reaped: false,
    };
    let spawn_us = start.elapsed().as_micros();
    let mut stdout = group.child.stdout.take().context("child has no stdout")?;
    let mut data = Vec::new();
    let mut first_stdout_us = None;
    let mut buf = [0; 4096];
    let mut eof = false;
    loop {
        ensure!(!interrupted.load(Ordering::SeqCst), "interrupted");
        ensure!(start.elapsed() < limit, "timed out");
        if eof {
            if let Some(status) = group.child.try_wait()? {
                // Already reaped. Never signal a potentially reused PID.
                group.reaped = true;
                ensure!(status.success(), "subprocess failed");
                break;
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
    }
    Ok((
        data,
        Timing {
            spawn_us,
            first_stdout_us,
            total_us: start.elapsed().as_micros(),
        },
    ))
}
