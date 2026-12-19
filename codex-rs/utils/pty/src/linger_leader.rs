//! A session leader that outlives the command it runs on a terminal.
//!
//! When a terminal's session leader exits, the kernel sends SIGHUP to the
//! terminal's foreground process group. A shell that leads the session takes
//! a server it started with `&` down with it, because a shell without job
//! control leaves the server in its own group. The linger leader leads the
//! session instead. It runs the command as a child. If the command leaves
//! processes running, the leader reports the command's exit code on a pipe
//! when it exits (see `ExitReportPipe`) and then stays until those processes
//! have ended, so no hangup reaches them. It then says so on the pipe and
//! exits with the command's exit code.

use std::ffi::OsString;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;

use crate::process::exit_code_from_status;

/// The argument that runs an arg0-dispatching executable as the linger
/// leader. The report descriptor's number, the program and the program's
/// arguments follow it.
pub const LINGER_LEADER_ARG1: &str = "--codex-run-as-linger-leader";

/// Signals sent to the whole group, which the leader shares with the command.
/// The terminal's are meant for the command. A stop's SIGTERM is meant for
/// everything else in the group: if the leader died of it, the terminal would
/// hang up a server that is still cleaning up.
const TERMINAL_SIGNALS: [libc::c_int; 4] =
    [libc::SIGINT, libc::SIGQUIT, libc::SIGTSTP, libc::SIGTERM];

/// Entry point for `LINGER_LEADER_ARG1`.
pub fn run_linger_leader_main(args: impl IntoIterator<Item = OsString>) -> ! {
    let mut args = args.into_iter();
    let report_fd: Option<RawFd> = args
        .next()
        .and_then(|arg| arg.to_str()?.parse().ok())
        .filter(|fd| *fd > libc::STDERR_FILENO);
    let Some(program) = args.next() else {
        eprintln!("linger leader: missing program");
        std::process::exit(127);
    };
    // SAFETY: these calls only change this single-threaded process's own
    // descriptor flags, signal dispositions and reaper setting.
    unsafe {
        if let Some(fd) = report_fd {
            // The command must not inherit the report descriptor.
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        for signal in TERMINAL_SIGNALS {
            libc::signal(signal, libc::SIG_IGN);
        }
        // Adopt the processes the command leaves behind, so waiting sees them.
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1);
    }

    let mut command = std::process::Command::new(&program);
    command.args(args);
    // SAFETY: the hook only calls async-signal-safe signal.
    unsafe {
        command.pre_exec(|| {
            for signal in TERMINAL_SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            eprintln!("{}: {err}", program.to_string_lossy());
            std::process::exit(127);
        }
    };
    let code = child.wait().map_or(-1, exit_code_from_status);
    // With nothing left the leader is about to exit, so report nothing and
    // let the host take the leader's own exit. Otherwise a host that probed
    // the group before then would see a finished command as one that left
    // processes running. Nothing can rejoin an empty group.
    let reported = report_fd.filter(|fd| {
        // The host may have gone. The leader's own exit still carries the code.
        others_remain() && crate::exit_report::write_exit_code(*fd, code).is_ok()
    });
    wait_for_others_to_exit();
    if let Some(fd) = reported {
        // The descriptor stayed open while the leader lingered, which told the
        // host the group is still in use. Now nothing is left.
        let _ = crate::exit_report::write_release(fd);
    }
    if let Some(fd) = report_fd {
        // SAFETY: the leader owns the descriptor and does not use it again.
        unsafe { libc::close(fd) };
    }
    std::process::exit(code)
}

/// Return true while a process the command left behind still runs. Reap
/// those that have already exited.
#[cfg(target_os = "linux")]
fn others_remain() -> bool {
    // The leader is a child subreaper, so every such process is its child.
    loop {
        let mut status: libc::c_int = 0;
        // SAFETY: `status` is valid for the call to write.
        match unsafe { libc::waitpid(-1, &mut status, libc::WNOHANG) } {
            0 => return true,
            -1 => match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                Some(libc::ECHILD) => return false,
                // Cannot tell: keep reporting early, as before.
                _ => return true,
            },
            _ => {}
        }
    }
}

/// Return true while the leader is not alone in its process group.
#[cfg(target_os = "macos")]
fn others_remain() -> bool {
    // SAFETY: getpid and getpgrp have no preconditions.
    let (pid, group) = unsafe { (libc::getpid(), libc::getpgrp()) };
    let mut members = [0 as libc::pid_t; 1024];
    // SAFETY: the buffer is valid for the size passed.
    let listed = unsafe {
        libc::proc_listpgrppids(
            group,
            members.as_mut_ptr().cast(),
            std::mem::size_of_val(&members) as libc::c_int,
        )
    };
    // Unused entries stay zero, whether the call counts bytes or members.
    listed > 0 && members.iter().any(|member| *member != 0 && *member != pid)
}

/// Other platforms cannot tell, so the leader always reports early.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn others_remain() -> bool {
    true
}

/// Return once no process the command left behind remains.
#[cfg(target_os = "linux")]
fn wait_for_others_to_exit() {
    // The leader is a child subreaper, so every such process is its child.
    loop {
        let mut status: libc::c_int = 0;
        // SAFETY: `status` is valid for the call to write.
        if unsafe { libc::waitpid(-1, &mut status, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
        {
            return;
        }
    }
}

/// Return once the leader is alone in its process group. macOS has no child
/// subreaper, so list the group's members until only the leader is left.
#[cfg(target_os = "macos")]
fn wait_for_others_to_exit() {
    while others_remain() {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Other platforms cannot tell, so the leader exits with the command.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn wait_for_others_to_exit() {}

#[cfg(all(test, target_os = "linux"))]
#[path = "linger_leader_tests.rs"]
mod tests;
