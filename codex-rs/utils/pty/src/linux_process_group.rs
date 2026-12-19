//! Linux 6.9+ can signal a process group through its leader's pidfd even after
//! the leader is reaped. An unreaped leader would keep the group visible for
//! the entire grace period even if all the server processes had exited.

use std::io;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::time::Duration;

use crate::Child;

/// Signal and wait for a group started with [`crate::ProcessMode::NewGroup`].
/// Only `Ok(false)` permits falling back to a numeric group ID. In that case
/// `leader` is still unreaped. This call blocks during the grace period.
pub fn try_terminate_process_group_via_pidfd(
    leader: &mut Child,
    grace: Duration,
) -> io::Result<bool> {
    let pid = leader
        .id()
        .ok_or_else(|| io::Error::other("missing process group leader"))?;
    let Ok(group) = PidfdGroup::terminate(pid) else {
        return Ok(false);
    };
    if !group.wait_for_exit(leader, grace) {
        match group.signal(libc::SIGKILL) {
            Ok(()) => {
                group.wait_for_exit(leader, Duration::from_secs(1));
            }
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

pub(crate) struct PidfdGroup(OwnedFd);

impl PidfdGroup {
    /// Open the leader's pidfd without signalling the group.
    /// Open it before the leader is reaped, so the descriptor names that group
    /// and not a later group that reuses the number.
    pub(crate) fn open(pid: u32) -> io::Result<Self> {
        // SAFETY: pidfd_open takes a PID and flags and returns a new descriptor.
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0_u32) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: This is the sole owner of the descriptor just returned by pidfd_open.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd as _) }))
    }

    /// Probe and signal the group while the caller still owns its unreaped leader.
    /// Older kernels or restrictive sandboxes can reject either syscall.
    fn terminate(pid: u32) -> io::Result<Self> {
        let group = Self::open(pid)?;
        group.signal(0)?;
        group.signal(libc::SIGTERM)?;
        Ok(group)
    }

    pub(crate) fn signal(&self, signal: libc::c_int) -> io::Result<()> {
        // SAFETY: The descriptor is live and a null siginfo asks the kernel to fill it in.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                libc::PIDFD_SIGNAL_PROCESS_GROUP,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn wait_for_exit(&self, leader: &mut Child, grace: Duration) -> bool {
        super::wait_for_exit(grace, || {
            // Reap even if the Tokio runtime is idle. Only ESRCH for the group
            // confirms that there are no surviving descendants.
            let _ = leader.try_wait();
            self.signal(0)
                .is_err_and(|err| err.raw_os_error() == Some(libc::ESRCH))
        })
    }
}

/// Return true when `/proc` lists members of the group and every one is a
/// zombie. Return false when any member runs, or when none is listed, for
/// example because `/proc` hides them, so that the caller's signal probe
/// decides.
pub(crate) fn group_has_only_zombies(process_group_id: u32) -> bool {
    // A leader that still runs, such as a launcher that outlives its command,
    // settles it without listing every process.
    if member_state(&process_group_id.to_string(), process_group_id)
        .is_some_and(|state| !is_zombie(state))
    {
        return false;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    let mut found_zombie = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .filter(|name| name.bytes().all(|byte| byte.is_ascii_digit()))
        else {
            continue;
        };
        match member_state(pid, process_group_id) {
            Some(state) if is_zombie(state) => found_zombie = true,
            Some(_) => return false,
            None => {}
        }
    }
    found_zombie
}

fn is_zombie(state: char) -> bool {
    matches!(state, 'Z' | 'X')
}

/// The state of process `pid` if it is in the group. `None` when it is not,
/// or when it exits before its entry is read.
fn member_state(pid: &str, process_group_id: u32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat_group_and_state(&stat)
        .filter(|(group, _)| *group == process_group_id)
        .map(|(_, state)| state)
}

/// Parse the state and process group from `/proc/<pid>/stat`. The command
/// name comes first in parentheses and may itself contain them.
fn stat_group_and_state(stat: &str) -> Option<(u32, char)> {
    let (_, rest) = stat.rsplit_once(')')?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    let _parent = fields.next()?;
    let group = fields.next()?.parse().ok()?;
    Some((group, state))
}

#[cfg(test)]
#[path = "linux_process_group_tests.rs"]
mod tests;
