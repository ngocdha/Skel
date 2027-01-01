//! Pipe and PTY compatibility under inherited-descriptor pressure.

use std::collections::HashMap;
use std::io;
use std::io::Seek;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::path::Path;

use pretty_assertions::assert_eq;

#[tokio::test]
async fn descriptor_capture_pressure_falls_back_to_direct_spawn() -> anyhow::Result<()> {
    if std::env::var_os("CODEX_TEST_PIPE_FD_PRESSURE").is_none() {
        let output = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "pipe::unix_tests::descriptor_capture_pressure_falls_back_to_direct_spawn",
                "--nocapture",
            ])
            .env("CODEX_TEST_PIPE_FD_PRESSURE", "1")
            .output()?;
        assert!(output.status.success(), "{output:?}");
        return Ok(());
    }
    let root = tempfile::tempdir()?;
    let path = root.path().join("input");
    std::fs::write(&path, "preserved")?;
    let mut source = std::fs::File::open(path)?;
    let descriptors = (0..17)
        .map(|_| {
            // SAFETY: fcntl duplicates a live source into a newly owned slot.
            let fd = unsafe { libc::fcntl(source.as_raw_fd(), libc::F_DUPFD, 3) };
            anyhow::ensure!(fd >= 3, "{}", io::Error::last_os_error());
            Ok(unsafe { OwnedFd::from_raw_fd(fd) })
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let targets = descriptors[..16]
        .iter()
        .map(AsRawFd::as_raw_fd)
        .collect::<Vec<_>>();
    let excluded = descriptors[16].as_raw_fd();
    let script = format!(
        "for fd in \"$@\"; do test -e /dev/fd/$fd || exit 10; done; \
         test ! -e /dev/fd/{excluded} || exit 11; /bin/cat /dev/fd/$1"
    );
    let mut args = vec!["-c".to_owned(), script, "sh".to_owned()];
    args.extend(targets.iter().map(ToString::to_string));
    let mut limit = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    // SAFETY: getrlimit initializes writable storage.
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, limit.as_mut_ptr()) },
        0
    );
    let mut limit = unsafe { limit.assume_init() };
    limit.rlim_cur = limit.rlim_cur.min(128);
    // SAFETY: Only this isolated subprocess's soft descriptor limit changes.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
    enum Transport {
        Pipe(super::PipeStdinMode),
        Pty,
    }
    for (spare_slots, transport) in [
        (12, Transport::Pipe(super::PipeStdinMode::Piped)),
        (12, Transport::Pipe(super::PipeStdinMode::Null)),
        (12, Transport::Pty),
        (20, Transport::Pipe(super::PipeStdinMode::Piped)),
        (20, Transport::Pipe(super::PipeStdinMode::Null)),
        (20, Transport::Pipe(super::PipeStdinMode::NullAndOneOutput)),
        (20, Transport::Pty),
    ] {
        source.rewind()?;
        let mut occupied = Vec::new();
        loop {
            let fd = unsafe { libc::fcntl(source.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
            if fd == -1 {
                assert_eq!(
                    io::Error::last_os_error().raw_os_error(),
                    Some(libc::EMFILE)
                );
                break;
            }
            occupied.push(unsafe { OwnedFd::from_raw_fd(fd) });
        }
        // Twelve slots reject capture itself; twenty allow all sixteen copies
        // but leave too little room for stdio. Both must preserve the old launch.
        anyhow::ensure!(
            occupied.len() >= spare_slots,
            "not enough descriptors to reserve"
        );
        occupied.truncate(occupied.len() - spare_slots);
        let mut spawned = match transport {
            Transport::Pipe(stdin) => {
                super::spawn_process_with_stdin_mode(
                    std::ffi::OsStr::new("/bin/sh"),
                    &args,
                    Path::new("."),
                    &HashMap::new(),
                    &None,
                    stdin,
                    &targets,
                )
                .await?
            }
            Transport::Pty => {
                crate::spawn_pty_process(
                    "/bin/sh",
                    &args,
                    Path::new("."),
                    &HashMap::new(),
                    &None,
                    crate::TerminalSize::default(),
                    crate::ChildFds::Inherited(&targets),
                )
                .await?
            }
        };
        drop(occupied);
        spawned.session.close_stdin();
        let mut stdout = Vec::new();
        while let Some(bytes) = spawned.stdout_rx.recv().await {
            stdout.extend(bytes);
        }
        let mut stderr = Vec::new();
        while let Some(bytes) = spawned.stderr_rx.recv().await {
            stderr.extend(bytes);
        }
        assert_eq!(
            (spawned.exit_rx.await?, stdout, stderr),
            (0, b"preserved".to_vec(), vec![])
        );
        for fd in &descriptors {
            assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) }, 0);
        }
    }
    Ok(())
}

/// Whoever makes one of them not wait for space would make the other fail as well, if they were copies.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_ends_of_one_output_have_flags_of_their_own() -> anyhow::Result<()> {
    let mut command = crate::Command::new("unused");
    let _reader = super::share_output(&mut command)?;
    let ends = [&command.stdout_file, &command.stderr_file];
    let ends = ends.map(|end| end.as_ref().map(AsRawFd::as_raw_fd).unwrap_or(-1));
    // SAFETY: both descriptors are open as long as `command` is.
    let waits = |fd| unsafe { libc::fcntl(fd, libc::F_GETFL) & libc::O_NONBLOCK == 0 };
    assert_eq!(ends.map(waits), [true, true]);
    assert_eq!(
        unsafe { libc::fcntl(ends[1], libc::F_SETFL, libc::O_NONBLOCK) },
        0
    );
    assert_eq!(ends.map(waits), [true, false]);
    Ok(())
}

/// The leader's pidfd. Only Linux has one.
#[cfg(target_os = "linux")]
type TestPidfd = crate::process_group::PidfdGroup;
#[cfg(not(target_os = "linux"))]
type TestPidfd = ();

/// Spawn a group whose leader exits at once and leaves `sleep` behind.
/// Return the group ID, the leader's pidfd when the kernel supports it, and
/// the sleep's PID. The leader is reaped before this returns.
fn reaped_leader_with_background_sleep() -> io::Result<(u32, Option<TestPidfd>, libc::pid_t)> {
    use std::io::BufRead;
    use std::os::unix::process::CommandExt;

    let mut leader = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 30 & echo $!; exit 0"])
        .process_group(0)
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let pid = leader.id();
    #[cfg(target_os = "linux")]
    let pidfd = crate::process_group::PidfdGroup::open(pid)
        .ok()
        .filter(|group| group.signal(0).is_ok());
    #[cfg(not(target_os = "linux"))]
    let pidfd: Option<TestPidfd> = None;
    let mut line = String::new();
    let stdout = leader
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    std::io::BufReader::new(stdout).read_line(&mut line)?;
    leader.wait()?;
    let sleep_pid = line
        .trim()
        .parse()
        .map_err(|_| io::Error::other(format!("bad sleep pid {line:?}")))?;
    Ok((pid, pidfd, sleep_pid))
}

fn wait_for_group(terminator: &super::PipeChildTerminator, alive: bool) -> bool {
    use crate::process::ChildTerminator;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while terminator.group_alive() != alive {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    true
}

#[test]
fn numeric_group_probe_sees_members_after_the_leader_is_reaped() -> io::Result<()> {
    use crate::process::ChildTerminator;

    let (process_group_id, _pidfd, sleep_pid) = reaped_leader_with_background_sleep()?;
    let mut terminator = super::PipeChildTerminator {
        process_group_id,
        leader: crate::process_group::LeaderPidfd::numeric(),
        #[cfg(target_os = "macos")]
        _death_watch: None,
    };

    let alive = terminator.group_alive();
    terminator.kill_group()?;
    let emptied = wait_for_group(&terminator, /*alive*/ false);
    if !emptied {
        // SAFETY: kill only signals the test's own child.
        unsafe { libc::kill(sleep_pid, libc::SIGKILL) };
    }

    assert_eq!((alive, emptied), (true, true));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn pidfd_group_probe_sees_members_after_the_leader_is_reaped() -> io::Result<()> {
    use crate::process::ChildTerminator;

    let (process_group_id, pidfd, sleep_pid) = reaped_leader_with_background_sleep()?;
    let Some(pidfd) = pidfd else {
        // SAFETY: kill only signals the test's own child.
        unsafe { libc::kill(sleep_pid, libc::SIGKILL) };
        eprintln!("pidfd process-group signaling unavailable");
        return Ok(());
    };
    let terminator = super::PipeChildTerminator {
        process_group_id,
        leader: crate::process_group::LeaderPidfd::from_pidfd(pidfd),
    };

    let alive = terminator.group_alive();
    let term_sent = terminator.request_group_exit();
    let emptied = wait_for_group(&terminator, /*alive*/ false);
    if !emptied {
        // SAFETY: kill only signals the test's own child.
        unsafe { libc::kill(sleep_pid, libc::SIGKILL) };
    }

    assert_eq!(
        (alive, term_sent, emptied, terminator.request_group_exit()),
        (true, true, true, false)
    );
    Ok(())
}

/// A launcher that outlives its command reports the command's exit on the
/// report pipe: the handle shows that exit at once while the launcher's group
/// is still alive. A launcher that never reports leaves its own exit in charge.
#[tokio::test]
async fn exit_report_is_the_exit_while_the_launcher_lingers() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let env: HashMap<String, String> = std::env::vars().collect();

    let report = crate::ExitReportPipe::new()?;
    let fd = report.child_fd();
    // Exit code 3 as four little-endian bytes, then linger.
    let script = format!("printf '\\003\\000\\000\\000' >&{fd}; exec {fd}>&-; exec sleep 30");
    let spawned = crate::pipe::spawn_process_no_stdin(
        // bash, not /bin/sh: the report fd can be 10 or more, and dash (Linux's
        // /bin/sh) rejects a two-digit fd in `>&N` with "Bad fd number".
        "/bin/bash",
        &["-c".to_owned(), script],
        &cwd,
        &env,
        &None,
        &[fd],
    )
    .await?;
    let spawned = report.attach(spawned);
    let reports_early = spawned.session.reports_exit_early();
    let code = tokio::time::timeout(std::time::Duration::from_secs(5), spawned.exit_rx).await??;
    let lingering = (
        spawned.session.exit_code(),
        spawned.session.process_group_alive(),
    );
    spawned.session.terminate();

    let report = crate::ExitReportPipe::new()?;
    let fd = report.child_fd();
    let spawned = crate::pipe::spawn_process_no_stdin(
        "/bin/sh",
        &["-c".to_owned(), "exit 7".to_owned()],
        &cwd,
        &env,
        &None,
        &[fd],
    )
    .await?;
    let spawned = report.attach(spawned);
    let unreported =
        tokio::time::timeout(std::time::Duration::from_secs(5), spawned.exit_rx).await??;

    assert_eq!(
        (reports_early, code, lingering, unreported),
        (true, 3, (Some(3), true), 7)
    );
    Ok(())
}
