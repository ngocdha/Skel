//! Edge cases of the exit report pipe and its stop channel.

use std::collections::HashMap;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::Duration;

use pretty_assertions::assert_eq;

use super::ExitReportPipe;
use super::LauncherState;
use super::ReportReader;
use super::read_exit_code;
use super::request_stop;
use super::write_exit_code;
use super::write_release;
use crate::process::ProcessHandle;
use crate::process::SpawnedProcess;

const TIMEOUT: Duration = Duration::from_secs(30);

async fn spawn_launcher(report: &ExitReportPipe, script: String) -> anyhow::Result<SpawnedProcess> {
    let cwd = std::env::current_dir()?;
    let env: HashMap<String, String> = std::env::vars().collect();
    let fd = report.child_fd();
    crate::pipe::spawn_process_no_stdin(
        // bash, not /bin/sh: the report fd can be 10 or more, and dash (Linux's
        // /bin/sh) rejects a two-digit fd in `>&N` with "Bad fd number".
        "/bin/bash",
        &["-c".to_owned(), script, "sh".to_owned(), fd.to_string()],
        &cwd,
        &env,
        &None,
        &[fd],
    )
    .await
}

fn close_on_exec(fd: &OwnedFd) -> bool {
    // SAFETY: fcntl only reads this process's flags on a live descriptor.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
    assert_ne!(flags, -1, "{}", std::io::Error::last_os_error());
    flags & libc::FD_CLOEXEC != 0
}

/// Both kinds of pipe keep both ends out of launches that do not list them.
#[test]
fn both_ends_are_close_on_exec() -> anyhow::Result<()> {
    let pipe = ExitReportPipe::new()?;
    let socket_pair = ExitReportPipe::with_stop_requests()?;
    assert_eq!(
        (
            close_on_exec(&pipe.read_end),
            close_on_exec(&pipe.write_end),
            pipe.stop_requests,
            close_on_exec(&socket_pair.read_end),
            close_on_exec(&socket_pair.write_end),
            socket_pair.stop_requests,
        ),
        (true, true, false, true, true, true)
    );
    Ok(())
}

/// What `write_exit_code` writes, `read_exit_code` reads back, on both kinds
/// of pipe and for codes whose bytes include zeros and high bits.
#[tokio::test]
async fn written_codes_read_back() -> anyhow::Result<()> {
    let mut read = Vec::new();
    for code in [0, 3, 255, 256, -1, i32::MIN, i32::MAX] {
        for pipe in [
            ExitReportPipe::new()?,
            ExitReportPipe::with_stop_requests()?,
        ] {
            write_exit_code(pipe.write_end.as_raw_fd(), code)?;
            read.push(tokio::time::timeout(TIMEOUT, read_exit_code(pipe.read_end)).await?);
        }
    }
    let expected = [0, 3, 255, 256, -1, i32::MIN, i32::MAX]
        .into_iter()
        .flat_map(|code| [Some(code), Some(code)])
        .collect::<Vec<_>>();
    assert_eq!(read, expected);
    Ok(())
}

/// A pipe that closes after fewer than four bytes carries no code.
#[tokio::test]
async fn short_reads_carry_no_code() -> anyhow::Result<()> {
    let mut read = Vec::new();
    for len in 0..4 {
        let pipe = ExitReportPipe::new()?;
        let bytes = [7u8; 3];
        // SAFETY: `bytes` is valid for `len` bytes.
        let written =
            unsafe { libc::write(pipe.write_end.as_raw_fd(), bytes.as_ptr().cast(), len) };
        assert_eq!(written, len as isize);
        drop(pipe.write_end);
        read.push(tokio::time::timeout(TIMEOUT, read_exit_code(pipe.read_end)).await?);
    }
    assert_eq!(read, vec![None; 4]);
    Ok(())
}

/// A launcher that writes part of a code and exits leaves its own exit in
/// charge, for every short length.
#[tokio::test]
async fn short_write_falls_back_to_the_launcher_exit() -> anyhow::Result<()> {
    let mut exits = Vec::new();
    for partial in ["\\003", "\\003\\000", "\\003\\000\\000"] {
        let report = ExitReportPipe::new()?;
        let script = format!("printf '{partial}' >&$1; exit 9");
        let launched = spawn_launcher(&report, script).await?;
        let spawned = report.attach(launched);
        let code = tokio::time::timeout(TIMEOUT, spawned.exit_rx).await??;
        exits.push((code, spawned.session.exit_code()));
    }
    assert_eq!(exits, vec![(9, Some(9)); 3]);
    Ok(())
}

/// A launcher killed before it reports leaves its own (signal) exit in charge.
#[tokio::test]
async fn launcher_killed_before_reporting_reports_its_own_exit() -> anyhow::Result<()> {
    let report = ExitReportPipe::new()?;
    // Half a code, then die by SIGKILL with the write end still open.
    let script = "printf '\\003\\000' >&$1; kill -KILL $$".to_owned();
    let launched = spawn_launcher(&report, script).await?;
    let spawned = report.attach(launched);
    let reports_early = spawned.session.reports_exit_early();
    let code = tokio::time::timeout(TIMEOUT, spawned.exit_rx).await??;
    assert_eq!(
        (reports_early, code, spawned.session.exit_code()),
        (true, 128 + libc::SIGKILL, Some(128 + libc::SIGKILL))
    );
    Ok(())
}

/// For a launcher that takes stop requests, a graceful group stop asks it
/// with one byte on the socket instead of sending TERM to its group.
///
/// The far end is read through a copy the test keeps, and the launcher's TERM
/// trap must not have run. The stop ends with SIGKILL to the group after a
/// short grace period, so anything the launcher itself recorded after reading
/// the byte would race that kill.
#[tokio::test]
async fn graceful_group_stop_goes_through_the_stop_channel() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let marker = root.path().join("term");
    let report = ExitReportPipe::with_stop_requests()?;
    let far_end = report.write_end.try_clone()?;
    // The launcher keeps the far end open but leaves the byte for the test.
    let script = format!(
        "trap 'echo term > {}; exit 0' TERM; echo ready; sleep 30 & wait",
        marker.display()
    );
    let launched = spawn_launcher(&report, script).await?;
    let mut spawned = report.attach(launched);
    // Wait until the trap is installed.
    let ready = tokio::time::timeout(TIMEOUT, spawned.stdout_rx.recv()).await?;
    anyhow::ensure!(
        ready.is_some(),
        "launcher closed stdout before it was ready"
    );

    tokio::time::timeout(TIMEOUT, spawned.session.terminate_group_gracefully()).await?;

    let mut far_end = UnixStream::from(far_end);
    far_end.set_read_timeout(Some(TIMEOUT))?;
    let mut byte = [0u8; 1];
    far_end.read_exact(&mut byte)?;
    // Exactly one byte: nothing else is waiting.
    far_end.set_nonblocking(true)?;
    let extra = far_end.read(&mut [0u8; 8]);
    let nothing_more = matches!(&extra, Err(err) if err.kind() == std::io::ErrorKind::WouldBlock)
        || matches!(extra, Ok(0));
    assert_eq!((byte[0], nothing_more, marker.exists()), (1, true, false));
    Ok(())
}

/// A stop request to a launcher that has gone fails quietly: no SIGPIPE ends
/// the caller. The check runs in a child test process with SIGPIPE at its
/// default action, since the test harness ignores it.
#[test]
#[cfg_attr(
    not(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        target_os = "freebsd"
    )),
    ignore = "this platform has neither MSG_NOSIGNAL nor SO_NOSIGPIPE, so SIGPIPE at its default action would end the caller"
)]
fn stop_request_to_a_closed_peer_does_not_raise_sigpipe() -> anyhow::Result<()> {
    if std::env::var_os("CODEX_TEST_EXIT_REPORT_SIGPIPE").is_none() {
        let output = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "exit_report::tests::stop_request_to_a_closed_peer_does_not_raise_sigpipe",
                "--include-ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("CODEX_TEST_EXIT_REPORT_SIGPIPE", "1")
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{output:?}"
        );
        return Ok(());
    }
    // SAFETY: this child test process runs only this test.
    assert_ne!(
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) },
        libc::SIG_ERR
    );
    let pipe = ExitReportPipe::with_stop_requests()?;
    drop(pipe.write_end);
    let first = request_stop(&pipe.read_end);
    let second = request_stop(&pipe.read_end);
    assert_eq!((first, second), (false, false));
    Ok(())
}

/// Wait for the launcher to stop answering for its group, then return what
/// it last said.
async fn settled_state(session: &ProcessHandle) -> anyhow::Result<Option<LauncherState>> {
    let settled = session
        .launcher_settled()
        .ok_or_else(|| anyhow::anyhow!("no launcher state"))?;
    tokio::time::timeout(TIMEOUT, settled).await?;
    Ok(session.launcher_state())
}

/// After an early code the launcher answers for its group while its end
/// stays open, and its release byte ends the group at once, without a probe:
/// here the launcher itself still runs after the byte, so a probe would
/// still find it.
#[tokio::test]
async fn release_after_the_code_ends_the_group_while_the_launcher_runs() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let go = root.path().join("go");
    let report = ExitReportPipe::new()?;
    // Its pid, code 3, then the release byte once the test says go, then stay.
    let script = format!(
        "echo $$; printf '\\003\\000\\000\\000' >&$1; \
         while [ ! -e {go} ]; do sleep 0.05; done; \
         printf '\\000' >&$1; exec sleep 30",
        go = go.display()
    );
    let launched = spawn_launcher(&report, script).await?;
    let SpawnedProcess {
        session,
        mut stdout_rx,
        exit_rx,
        ..
    } = report.attach(launched);
    let pid_line = tokio::time::timeout(TIMEOUT, stdout_rx.recv())
        .await?
        .ok_or_else(|| anyhow::anyhow!("launcher closed stdout"))?;
    let pid: libc::pid_t = String::from_utf8(pid_line)?.trim().parse()?;
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    let keeping = (session.launcher_state(), session.process_group_alive());
    std::fs::write(&go, "")?;
    let settled = settled_state(&session).await?;
    let released = (
        session.process_group_alive(),
        session.forget_empty_group(),
        session.exit_code(),
    );
    // The launcher still runs, so a group probe would have counted it.
    // SAFETY: signal 0 only checks that the process exists.
    let launcher_runs = unsafe { libc::kill(pid, 0) } == 0;
    // The group handle is forgotten, so end the launcher here.
    // SAFETY: the launcher is this test's child and has not been reaped.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    assert_eq!(
        (code, keeping, settled, released, launcher_runs),
        (
            3,
            (Some(LauncherState::Keeping), true),
            Some(LauncherState::Released),
            (false, true, Some(3)),
            true,
        )
    );
    Ok(())
}

/// A launcher killed after its code, without the release byte, leaves its
/// group to the probe, which still finds what it left running.
#[tokio::test]
async fn launcher_killed_after_the_code_leaves_the_group_to_the_probe() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let go = root.path().join("go");
    let report = ExitReportPipe::new()?;
    // The leftover closes its copy of the report end, as a launcher's command
    // must. Once the test has the code, the launcher dies with its own copy
    // still open. Dying sooner could beat the read, and then the launcher's
    // own exit would be the one reported.
    let script = format!(
        "printf '\\005\\000\\000\\000' >&$1; \
         (eval \"exec $1>&-\"; exec sleep 30) & \
         while [ ! -e {go} ]; do sleep 0.02; done; kill -KILL $$",
        go = go.display()
    );
    let launched = spawn_launcher(&report, script).await?;
    let SpawnedProcess {
        session, exit_rx, ..
    } = report.attach(launched);
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    std::fs::write(&go, "")?;
    let settled = settled_state(&session).await?;
    let probed = session.process_group_alive();
    session.terminate();
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while session.process_group_alive() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        (code, settled, probed, session.process_group_alive()),
        (5, Some(LauncherState::Unknown), true, false)
    );
    Ok(())
}

/// A launcher that exits after its code without the release byte, leaving
/// nothing, leaves the group to the probe, which finds it gone.
#[tokio::test]
async fn launcher_exit_after_the_code_without_release_is_probed() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let go = root.path().join("go");
    let report = ExitReportPipe::new()?;
    // As above, the launcher exits only once the test has the code.
    let script = format!(
        "printf '\\006\\000\\000\\000' >&$1; \
         while [ ! -e {go} ]; do sleep 0.02; done; exit 0",
        go = go.display()
    );
    let launched = spawn_launcher(&report, script).await?;
    let SpawnedProcess {
        session, exit_rx, ..
    } = report.attach(launched);
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    std::fs::write(&go, "")?;
    let settled = settled_state(&session).await?;
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while session.process_group_alive() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        (
            code,
            settled,
            session.process_group_alive(),
            session.exit_code()
        ),
        (6, Some(LauncherState::Unknown), false, Some(6))
    );
    Ok(())
}

/// A launcher that reports nothing leaves its own exit in charge and its
/// group to the probe.
#[tokio::test]
async fn launcher_without_a_code_settles_unknown() -> anyhow::Result<()> {
    let report = ExitReportPipe::new()?;
    let launched = spawn_launcher(&report, "exit 8".to_owned()).await?;
    let SpawnedProcess {
        session, exit_rx, ..
    } = report.attach(launched);
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    let settled = settled_state(&session).await?;
    assert_eq!(
        (code, settled, session.process_group_alive()),
        (8, Some(LauncherState::Unknown), false)
    );
    Ok(())
}

/// `write_release` writes the one byte the reader waits for after a code.
#[tokio::test]
async fn written_release_reads_back_after_the_code() -> anyhow::Result<()> {
    let pipe = ExitReportPipe::new()?;
    write_exit_code(pipe.write_end.as_raw_fd(), 9)?;
    write_release(pipe.write_end.as_raw_fd())?;
    drop(pipe.write_end);
    let reader = ReportReader::new(pipe.read_end).ok_or_else(|| anyhow::anyhow!("no reader"))?;
    let code = tokio::time::timeout(TIMEOUT, reader.read_exit_code()).await?;
    let mut release = [7u8];
    let released = tokio::time::timeout(TIMEOUT, reader.read_exact(&mut release)).await?;
    let mut more = [0u8];
    let eof = !tokio::time::timeout(TIMEOUT, reader.read_exact(&mut more)).await?;
    assert_eq!((code, released, release, eof), (Some(9), true, [0], true));
    Ok(())
}
