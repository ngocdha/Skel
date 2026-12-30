//! Process-group helpers shared by pipe/pty and shell command execution.
//!
//! This module centralizes the OS-specific pieces that ensure a spawned
//! command can be cleaned up reliably:
//! - `set_process_group` is called in `pre_exec` so the child starts its own
//!   process group.
//! - `detach_from_tty` starts a new session so non-interactive children do not
//!   inherit the controlling TTY.
//! - `kill_process_group_by_pid` targets the whole group (children/grandchildren)
//! - `kill_process_group` targets a known process group ID directly
//!   instead of a single PID.
//! - `set_parent_death_signal` (Linux only) arranges for the child to receive a
//!   `SIGTERM` when the parent exits, and re-checks the parent PID to avoid
//!   races during fork/exec. On macOS, `death_watch` does this for pipe spawns.
//!
//! On macOS, `terminate_process_group` and `kill_process_group` retry denied
//! group signals against individual members.
//! On non-Unix platforms these helpers are no-ops.

use std::io;
use std::time::Duration;

use tokio::process::Child;

#[cfg(target_os = "linux")]
#[path = "linux_process_group.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::PidfdGroup;
#[cfg(target_os = "linux")]
pub use linux::try_terminate_process_group_via_pidfd;

pub const CANCELLATION_TERMINATION_GRACE_PERIOD: Duration = Duration::from_millis(50);

#[cfg(target_os = "linux")]
/// Ensure the child receives SIGTERM when the original parent dies.
///
/// This should run in `pre_exec` and uses `parent_pid` captured before spawn to
/// avoid a race where the parent exits between fork and exec.
pub fn set_parent_death_signal(parent_pid: libc::pid_t) -> io::Result<()> {
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) } == -1 {
        return Err(io::Error::last_os_error());
    }

    if unsafe { libc::getppid() } != parent_pid {
        unsafe {
            libc::raise(libc::SIGTERM);
        }
    }

    Ok(())
}

#[cfg(not(target_os = "linux"))]
/// No-op on non-Linux platforms.
pub fn set_parent_death_signal(_parent_pid: i32) -> io::Result<()> {
    Ok(())
}

/// Has the kernel end this command, and what it starts, before anything else once memory runs out:
/// a build that takes too much must not cost the user their desktop. Raising the mark needs no
/// right. What the command started before this keeps its own, which is why it comes at once.
#[cfg(target_os = "linux")]
pub(crate) fn end_first(pid: u32) {
    let _ = std::fs::write(format!("/proc/{pid}/oom_score_adj"), "1000");
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn end_first(_pid: u32) {}

#[cfg(unix)]
/// Detach from the controlling TTY by starting a new session.
pub fn detach_from_tty() -> io::Result<()> {
    let result = unsafe { libc::setsid() };
    if result == -1 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EPERM) {
            return set_process_group();
        }
        return Err(err);
    }
    Ok(())
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn detach_from_tty() -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
/// Put the calling process into its own process group.
///
/// Intended for use in `pre_exec` so the child becomes the group leader.
pub fn set_process_group() -> io::Result<()> {
    let result = unsafe { libc::setpgid(0, 0) };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn set_process_group() -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
/// Kill the process group for the given PID (best-effort).
///
/// This resolves the PGID for `pid` and sends SIGKILL to the whole group.
pub fn kill_process_group_by_pid(pid: u32) -> io::Result<()> {
    use std::io::ErrorKind;

    let pid = pid as libc::pid_t;
    let pgid = unsafe { libc::getpgid(pid) };
    if pgid == -1 {
        let err = io::Error::last_os_error();
        if err.kind() != ErrorKind::NotFound && err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err);
        }
        return Ok(());
    }

    let result = unsafe { libc::killpg(pgid, libc::SIGKILL) };
    if result == -1 {
        let err = io::Error::last_os_error();
        if err.kind() != ErrorKind::NotFound && err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err);
        }
    }

    Ok(())
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn kill_process_group_by_pid(_pid: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn signal_process_group_id(pgid: libc::pid_t, signal: libc::c_int) -> io::Result<bool> {
    use std::io::ErrorKind;

    let result = unsafe { libc::killpg(pgid, signal) };
    if result == -1 {
        let err = io::Error::last_os_error();
        if err.kind() == ErrorKind::NotFound || err.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        return Err(err);
    }

    Ok(true)
}

/// A process group named by its leader's pidfd where the kernel supports it,
/// so a probe or signal cannot reach a later group that reuses the number.
#[cfg(unix)]
pub(crate) struct LeaderPidfd {
    #[cfg(target_os = "linux")]
    pidfd: Option<PidfdGroup>,
}

#[cfg(unix)]
impl LeaderPidfd {
    /// Open the leader's pidfd. Call this before the leader can be reaped.
    pub(crate) fn open(leader_pid: u32) -> Self {
        #[cfg(not(target_os = "linux"))]
        let _ = leader_pid;
        Self {
            #[cfg(target_os = "linux")]
            pidfd: PidfdGroup::open(leader_pid).ok(),
        }
    }

    /// No pidfd: every probe and signal uses the numeric group ID.
    #[cfg(test)]
    pub(crate) fn numeric() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            pidfd: None,
        }
    }

    /// Use a pidfd the caller opened before the leader was reaped.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn from_pidfd(pidfd: PidfdGroup) -> Self {
        Self { pidfd: Some(pidfd) }
    }

    /// Signal the group through the leader's pidfd. `Some(false)` means the
    /// group is empty. `None` means the caller should use the numeric group
    /// ID, for example on kernels before 6.9 or outside Linux.
    pub(crate) fn signal_group(&self, signal: libc::c_int) -> Option<bool> {
        #[cfg(target_os = "linux")]
        if let Some(pidfd) = &self.pidfd {
            match pidfd.signal(signal) {
                Ok(()) => return Some(true),
                Err(error) if error.raw_os_error() == Some(libc::ESRCH) => return Some(false),
                Err(_) => {}
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = signal;
        None
    }
}

/// Report whether the group led by `leader` still has a member that runs.
/// The signal probe also counts zombies, which stay in the group until their
/// parent reaps them. An orphan's new parent may never do that, as with a
/// container's PID 1 that does not reap, so on Linux a group whose members
/// are all zombies counts as empty.
#[cfg(unix)]
pub(crate) fn group_alive(leader: &LeaderPidfd, process_group_id: u32) -> bool {
    let answers = || {
        leader
            .signal_group(/*signal*/ 0)
            .unwrap_or_else(|| process_group_exists(process_group_id))
    };
    // The last zombie can be reaped after the group answered and before the
    // scan reads it. The scan then finds no member, so the group is asked again.
    #[cfg(target_os = "linux")]
    {
        answers() && !linux::group_has_only_zombies(process_group_id) && answers()
    }
    #[cfg(not(target_os = "linux"))]
    {
        answers()
    }
}

#[cfg(unix)]
/// Report whether a process group ID still has members (best-effort).
///
/// This sends signal 0 to the numeric group ID. A group that may not be
/// signalled still exists. The number can be reused once the group is gone.
pub fn process_group_exists(process_group_id: u32) -> bool {
    let Some(process_group_id) = libc::pid_t::try_from(process_group_id)
        .ok()
        .filter(|process_group_id| *process_group_id > 0)
    else {
        return false;
    };
    match signal_process_group_id(process_group_id, /*signal*/ 0) {
        Ok(exists) => exists,
        Err(error) => error.raw_os_error() == Some(libc::EPERM),
    }
}

#[cfg(not(unix))]
/// No group exists on non-Unix platforms.
pub fn process_group_exists(_process_group_id: u32) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn signal_process_id(pid: libc::pid_t, signal: libc::c_int) -> io::Result<bool> {
    if unsafe { libc::kill(pid, signal) } == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        return Err(error);
    }

    Ok(true)
}

#[cfg(target_os = "macos")]
fn signal_process_group_with_member_fallback(
    process_group_id: u32,
    signal: libc::c_int,
    signal_group: impl FnOnce(libc::pid_t, libc::c_int) -> io::Result<bool>,
    mut signal_member: impl FnMut(libc::pid_t, libc::c_int) -> io::Result<bool>,
) -> io::Result<bool> {
    let process_group_id = libc::pid_t::try_from(process_group_id)
        .ok()
        .filter(|process_group_id| *process_group_id > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid process group ID"))?;

    match signal_group(process_group_id, signal) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
        result => return result,
    }

    let mut process_ids: Vec<libc::pid_t> = vec![0; 16];
    loop {
        let buffer_size = libc::c_int::try_from(std::mem::size_of_val(process_ids.as_slice()))
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "process group is too large")
            })?;
        let count = unsafe {
            libc::proc_listpgrppids(
                process_group_id,
                process_ids.as_mut_ptr().cast(),
                buffer_size,
            )
        };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        let count = count as usize;
        if count < process_ids.len() {
            process_ids.truncate(count);
            break;
        }
        let capacity = process_ids.len().checked_mul(2).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "process group is too large")
        })?;
        process_ids.resize(capacity, 0);
    }
    process_ids.sort_unstable_by_key(|process_id| *process_id == process_group_id);

    let mut signalled = false;
    let mut first_error = None;
    for process_id in process_ids {
        if process_id <= 0 {
            continue;
        }
        let current_group_id = unsafe { libc::getpgid(process_id) };
        if current_group_id == -1 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) && first_error.is_none() {
                first_error = Some(error);
            }
            continue;
        }
        if current_group_id != process_group_id {
            continue;
        }
        match signal_member(process_id, signal) {
            Ok(delivered) => signalled |= delivered,
            Err(error) if first_error.is_none() => first_error = Some(error),
            Err(_) => {}
        }
    }

    if signalled {
        Ok(true)
    } else {
        first_error.map_or(Ok(false), Err)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
/// Send SIGTERM to a specific process group ID (best-effort).
///
/// Returns `Ok(true)` when SIGTERM was delivered to an existing group and
/// `Ok(false)` when the group no longer exists.
pub fn terminate_process_group(process_group_id: u32) -> io::Result<bool> {
    signal_process_group_id(process_group_id as libc::pid_t, libc::SIGTERM)
}

#[cfg(target_os = "macos")]
/// Send SIGTERM to a specific process group, retrying denied signals against its members.
///
/// Returns `Ok(true)` when the group or at least one member was signalled.
pub fn terminate_process_group(process_group_id: u32) -> io::Result<bool> {
    signal_process_group_with_member_fallback(
        process_group_id,
        libc::SIGTERM,
        signal_process_group_id,
        signal_process_id,
    )
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn terminate_process_group(_process_group_id: u32) -> io::Result<bool> {
    Ok(false)
}

#[cfg(unix)]
/// Send SIGINT to a specific process group ID (best-effort).
pub fn interrupt_process_group(process_group_id: u32) -> io::Result<()> {
    signal_process_group_id(process_group_id as libc::pid_t, libc::SIGINT).map(|_| ())
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn interrupt_process_group(_process_group_id: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
/// Kill a specific process group ID (best-effort).
pub fn kill_process_group(process_group_id: u32) -> io::Result<()> {
    signal_process_group_id(process_group_id as libc::pid_t, libc::SIGKILL).map(|_| ())
}

#[cfg(target_os = "macos")]
/// Kill a specific process group, retrying denied signals against its members (best-effort).
pub fn kill_process_group(process_group_id: u32) -> io::Result<()> {
    signal_process_group_with_member_fallback(
        process_group_id,
        libc::SIGKILL,
        signal_process_group_id,
        signal_process_id,
    )
    .map(|_| ())
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn kill_process_group(_process_group_id: u32) -> io::Result<()> {
    Ok(())
}

/// Wait up to `grace` for a signaled group's members to release their resources.
/// After that, allow the caller to proceed. An unreaped zombie or a recycled group ID
/// can remain visible after the original processes have released their resources.
#[cfg(unix)]
pub fn wait_for_process_group_exit(process_group_id: u32, grace: Duration) {
    wait_for_exit(grace, || {
        #[cfg(target_os = "macos")]
        let exists = signal_process_group_with_member_fallback(
            process_group_id,
            /*signal*/ 0,
            signal_process_group_id,
            signal_process_id,
        );
        #[cfg(not(target_os = "macos"))]
        let exists = signal_process_group_id(process_group_id as libc::pid_t, /*signal*/ 0);
        matches!(exists, Ok(false))
    });
}

#[cfg(unix)]
fn wait_for_exit(grace: Duration, mut exited: impl FnMut() -> bool) -> bool {
    let deadline = std::time::Instant::now() + grace;
    while !exited() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    true
}

#[cfg(unix)]
/// Kill the process group for a tokio child (best-effort).
pub fn kill_child_process_group(child: &mut Child) -> io::Result<()> {
    if let Some(pid) = child.id() {
        return kill_process_group_by_pid(pid);
    }

    Ok(())
}

#[cfg(not(unix))]
/// No-op on non-Unix platforms.
pub fn kill_child_process_group(_child: &mut Child) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
#[path = "process_group_tests.rs"]
mod tests;
