use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::LazyLock;

use codex_utils_pty::ChildFds;
use codex_utils_pty::LINGER_LEADER_ARG1;
use pretty_assertions::assert_eq;

use super::*;

const LEADER_EXE: &str = "/opt/codex/codex";
const NO_ARG0: Option<String> = None;

fn args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

/// Builds a request that lingers with a leader on a terminal, unsandboxed,
/// then lets `edit` change it.
fn plan_with<'a>(
    program: &'a OsStr,
    command_args: &'a [String],
    edit: impl FnOnce(&mut SpawnRequest<'a>),
) -> Option<LingerLaunch> {
    static ENV: LazyLock<HashMap<String, String>> = LazyLock::new(HashMap::new);
    let mut request = SpawnRequest {
        program,
        args: command_args,
        cwd: Path::new("/"),
        env: &ENV,
        arg0: &NO_ARG0,
        sandbox: SandboxType::None,
        windows_sandbox: None,
        tty: true,
        stdin_open: true,
        one_output: false,
        inherited_fds: ChildFds::Inherited(&[]),
        linger: Some(Linger {
            leader_exe: Some(Path::new(LEADER_EXE)),
        }),
    };
    edit(&mut request);
    LingerLaunch::plan(&request)
}

fn file_type(fd: i32) -> libc::mode_t {
    // SAFETY: `stat` is a plain output buffer and `fd` is a live descriptor
    // owned by the launch under test.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::fstat(fd, &mut stat) }, 0);
    stat.st_mode & libc::S_IFMT
}

#[test]
fn linux_sandbox_prepends_command_status_fd_and_takes_stop_requests() {
    let command_args = args(&[
        "--sandbox-policy-cwd",
        "/work",
        "--",
        "bash",
        "-lc",
        "sleep 1",
    ]);
    let arg0 = Some("codex-linux-sandbox".to_owned());
    // The helper keeps the namespace on or off a terminal and with arg0 set,
    // and needs no leader executable.
    for tty in [true, false] {
        let launch = plan_with(
            OsStr::new("/opt/codex/codex-linux-sandbox"),
            &command_args,
            |r| {
                r.sandbox = SandboxType::LinuxSeccomp;
                r.tty = tty;
                r.arg0 = &arg0;
                r.linger = Some(Linger { leader_exe: None });
            },
        )
        .expect("the Linux sandbox lingers");
        let report_fd = launch.report.child_fd();

        assert_eq!(launch.program, OsStr::new("/opt/codex/codex-linux-sandbox"));
        // The flag goes before the helper's own `--`, so clap parses it as the
        // helper's option rather than part of the command.
        let mut expected = vec![format!("--command-status-fd={report_fd}")];
        expected.extend(command_args.iter().cloned());
        assert_eq!(launch.args, expected);
        assert!(report_fd > libc::STDERR_FILENO);
        // A socket pair, so the helper's PID 1 can read stop requests.
        assert_eq!(file_type(report_fd), libc::S_IFSOCK);
        assert_eq!(launch.inherited_fds, vec![report_fd]);
    }
}

#[test]
fn terminal_launch_runs_under_the_linger_leader() {
    let command_args = args(&["-lc", "npm run dev &"]);
    for sandbox in [SandboxType::None, SandboxType::MacosSeatbelt] {
        let launch = plan_with(OsStr::new("/bin/bash"), &command_args, |r| {
            r.sandbox = sandbox
        })
        .expect("a terminal launch lingers under the leader");
        let report_fd = launch.report.child_fd();

        assert_eq!(launch.program, OsStr::new(LEADER_EXE));
        // `run_linger_leader_main` reads the report fd, then the program and
        // its arguments, after the dispatching first argument.
        assert_eq!(
            launch.args,
            args(&[
                LINGER_LEADER_ARG1,
                &report_fd.to_string(),
                "/bin/bash",
                "-lc",
                "npm run dev &",
            ])
        );
        // The leader ignores a report fd at or below stderr.
        assert!(report_fd > libc::STDERR_FILENO);
        // A plain pipe: the leader takes no stop requests.
        assert_eq!(file_type(report_fd), libc::S_IFIFO);
        assert_eq!(launch.inherited_fds, vec![report_fd]);
    }
}

#[test]
fn launches_that_need_no_leader_or_cannot_have_one_are_unchanged() {
    let command_args = args(&["-c", "true"]);
    let arg0 = Some("sh".to_owned());
    let plan = |edit: &dyn Fn(&mut SpawnRequest<'_>)| {
        plan_with(OsStr::new("/bin/sh"), &command_args, |r| edit(r))
    };
    assert!(plan(&|r| r.linger = None).is_none(), "no linger");
    assert!(plan(&|r| r.tty = false).is_none(), "no terminal");
    assert!(
        plan_with(OsStr::new("/bin/sh"), &command_args, |r| r.arg0 = &arg0).is_none(),
        "arg0 set"
    );
    assert!(
        plan(&|r| r.linger = Some(Linger { leader_exe: None })).is_none(),
        "no leader executable"
    );
    assert!(
        plan(&|r| {
            r.sandbox = SandboxType::MacosSeatbelt;
            r.tty = false;
        })
        .is_none(),
        "seatbelt without a terminal"
    );
}

#[test]
fn non_utf8_program_is_not_wrapped_in_the_leader() {
    let program = OsStr::from_bytes(b"/tmp/\xff/sh");
    assert!(plan_with(program, &[], |_| {}).is_none());
    // The Linux sandbox passes the program through unchanged.
    let launch = plan_with(program, &[], |r| r.sandbox = SandboxType::LinuxSeccomp)
        .expect("the Linux sandbox lingers");
    assert_eq!(launch.program, program);
}

#[test]
fn windows_sandboxes_do_not_linger() {
    for sandbox in [SandboxType::WindowsRestrictedToken, SandboxType::WindowsMxc] {
        assert!(
            plan_with(OsStr::new("/bin/sh"), &[], |r| r.sandbox = sandbox).is_none(),
            "{sandbox:?}"
        );
    }
}

#[test]
fn report_fd_follows_the_requested_descriptors_and_keeps_their_kind() {
    let requested = [7, 9];
    for sandbox in [SandboxType::None, SandboxType::LinuxSeccomp] {
        for attached in [false, true] {
            let launch = plan_with(OsStr::new("/bin/sh"), &[], |r| {
                r.sandbox = sandbox;
                r.inherited_fds = if attached {
                    ChildFds::Attached(&requested)
                } else {
                    ChildFds::Inherited(&requested)
                };
            })
            .expect("the launch lingers");
            let report_fd = launch.report.child_fd();
            assert_eq!(launch.inherited_fds, vec![7, 9, report_fd]);

            let expected: &[i32] = &[7, 9, report_fd];
            match launch.child_fds(ChildFds::Inherited(&requested)) {
                ChildFds::Inherited(fds) => assert_eq!(fds, expected),
                ChildFds::Attached(_) => panic!("Inherited became Attached"),
            }
            match launch.child_fds(ChildFds::Attached(&requested)) {
                ChildFds::Attached(fds) => assert_eq!(fds, expected),
                ChildFds::Inherited(_) => panic!("Attached became Inherited"),
            }
        }
    }
}
