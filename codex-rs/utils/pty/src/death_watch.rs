//! Stop a command's process group when this process dies without warning.
//!
//! Linux signals a child whose parent died (see `set_parent_death_signal`).
//! macOS cannot, so commands went on after a SIGKILL or a crash. Here a small
//! shell waits on a pipe that only this process holds open. The kernel closes
//! the pipe however this process ends, and the shell then stops the group.
//!
//! The watch belongs to whoever may signal the group. Dropping it says that the
//! group ended, was stopped or is meant to go on, and the shell leaves it alone.
//! As with a stop, a process that left the group with `setsid` is not reached.

use std::io;
use std::io::PipeWriter;
use std::io::Write;
use std::os::fd::OwnedFd;

use crate::ChildStdin;
use crate::Command;
use crate::DescriptorPolicy;
use crate::ProcessMode;
use crate::child_command::ChildDropPolicy;

/// A line means the watch is over and the end of the pipe that its owner died.
/// TERM comes first, and KILL after two seconds, as when a server is stopped.
const WATCH: &str = r#"read -r over && exit 0
kill -TERM -- "-$1" || exit 0
for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
  /bin/sleep 0.1
  kill -0 -- "-$1" || exit 0
done
kill -KILL -- "-$1""#;

pub(crate) struct DeathWatch {
    owner: PipeWriter,
}

impl DeathWatch {
    /// Watch over a group whose leader was not reaped yet. It needs a Tokio runtime.
    pub(crate) fn start(process_group_id: u32) -> io::Result<Self> {
        // Close-on-exec, so that no other child can hold the pipe open.
        let (watched, owner) = io::pipe()?;
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", WATCH, "sh"])
            .arg(process_group_id.to_string())
            .current_dir("/")
            // Out of reach of what stops this process's own group or terminal.
            .process_mode(ProcessMode::NewSession)
            .descriptor_policy(DescriptorPolicy::Explicit)
            .drop_policy(ChildDropPolicy::ReapOnly)
            .stdin(ChildStdin::File(watched.into()));
        let null = || -> io::Result<OwnedFd> {
            Ok(std::fs::File::options()
                .write(true)
                .open("/dev/null")?
                .into())
        };
        command.stdout_file = Some(null()?);
        command.stderr_file = Some(null()?);
        // Its drop leaves the shell running and has it reaped once it ends.
        drop(command.spawn()?);
        Ok(Self { owner })
    }
}

impl Drop for DeathWatch {
    fn drop(&mut self) {
        let _ = self.owner.write_all(b"\n");
    }
}

#[cfg(test)]
#[path = "death_watch_tests.rs"]
mod tests;
