use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;

#[cfg(windows)]
use anyhow::Context;
use anyhow::Result;
use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::models::PermissionProfile;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_pty::SpawnedProcess;
use codex_utils_pty::TerminalSize;

use crate::SandboxType;
use crate::WindowsSandboxFilesystemOverrides;
use crate::WindowsSandboxProxySettingsMode;
use crate::terminal_queries::respond_to_terminal_queries;

/// Terminal and standard I/O options for a prepared command.
pub struct SpawnOptions<'a> {
    pub tty: bool,
    pub stdin_open: bool,
    pub inherited_fds: codex_utils_pty::ChildFds<'a>,
}

/// Windows-specific inputs for an executor-native process spawn.
// TODO(anp): Reconcile the Windows backend copy with the supplied sandbox
// context (TurnEnvironment::sandbox_context for turns), preserving this launch snapshot.
pub struct WindowsSandboxSpawnRequest<'a> {
    pub permission_profile: &'a PermissionProfile,
    pub workspace_roots: &'a [AbsolutePathBuf],
    pub windows_sandbox_level: WindowsSandboxLevel,
    pub proxy_enforced: bool,
    pub network_proxy_restricting_sid: Option<&'a str>,
    pub proxy_settings_mode: WindowsSandboxProxySettingsMode,
    pub filesystem_overrides: Option<&'a WindowsSandboxFilesystemOverrides>,
}

/// Executor-native process launch request shared by local and exec-server execution.
pub struct SpawnRequest<'a> {
    pub program: &'a OsStr,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a HashMap<String, String>,
    pub arg0: &'a Option<String>,
    pub sandbox: SandboxType,
    pub windows_sandbox: Option<WindowsSandboxSpawnRequest<'a>>,
    pub tty: bool,
    pub stdin_open: bool,
    /// Take stdout and stderr as one, in the order in which they are written. Only on Linux, and for a
    /// command without a terminal and without stdin. Otherwise they stay apart.
    pub one_output: bool,
    pub inherited_fds: codex_utils_pty::ChildFds<'a>,
    /// Keep the processes the command leaves running after it exits. `None`
    /// ends them with the command where the launch already did.
    pub linger: Option<Linger<'a>>,
}

/// How a launch keeps the processes a command leaves running. The launched
/// process then outlives the command and reports its exit early: under the
/// Linux sandbox the namespace's PID 1 does, and on a terminal a session
/// leader started from `leader_exe` does. Launches that need neither, or that
/// cannot have one, are unchanged.
#[derive(Clone, Copy)]
pub struct Linger<'a> {
    /// An executable that dispatches `codex_utils_pty::LINGER_LEADER_ARG1`.
    pub leader_exe: Option<&'a Path>,
}

/// A launch rewritten so that the launched process outlives its command.
#[cfg(unix)]
struct LingerLaunch {
    report: codex_utils_pty::ExitReportPipe,
    program: std::ffi::OsString,
    args: Vec<String>,
    inherited_fds: Vec<i32>,
}

#[cfg(unix)]
impl LingerLaunch {
    fn plan(request: &SpawnRequest<'_>) -> Option<Self> {
        let linger = request.linger?;
        // A signal to bubblewrap's outer process ends the namespace at once,
        // so the helper's PID 1 takes stop requests on the report channel.
        let report = if request.sandbox == SandboxType::LinuxSeccomp {
            codex_utils_pty::ExitReportPipe::with_stop_requests()
        } else {
            codex_utils_pty::ExitReportPipe::new()
        }
        .ok()?;
        let report_fd = report.child_fd();
        let (program, args) = match request.sandbox {
            // The helper's PID 1 reports the exit and keeps the namespace.
            SandboxType::LinuxSeccomp => (
                request.program.to_owned(),
                std::iter::once(format!("--command-status-fd={report_fd}"))
                    .chain(request.args.iter().cloned())
                    .collect(),
            ),
            // A terminal hangs up the shell's group when the shell exits,
            // unless another process leads the session.
            SandboxType::None | SandboxType::MacosSeatbelt
                if request.tty && request.arg0.is_none() =>
            {
                let program = request.program.to_str()?;
                (
                    linger.leader_exe?.as_os_str().to_owned(),
                    [
                        codex_utils_pty::LINGER_LEADER_ARG1.to_owned(),
                        report_fd.to_string(),
                        program.to_owned(),
                    ]
                    .into_iter()
                    .chain(request.args.iter().cloned())
                    .collect(),
                )
            }
            _ => return None,
        };
        let mut inherited_fds = request.inherited_fds.as_slice().to_vec();
        inherited_fds.push(report_fd);
        Some(Self {
            report,
            program,
            args,
            inherited_fds,
        })
    }

    /// The launch's descriptors, keeping the kind the request asked for.
    fn child_fds(&self, requested: codex_utils_pty::ChildFds<'_>) -> codex_utils_pty::ChildFds<'_> {
        match requested {
            codex_utils_pty::ChildFds::Inherited(_) => {
                codex_utils_pty::ChildFds::Inherited(&self.inherited_fds)
            }
            codex_utils_pty::ChildFds::Attached(_) => {
                codex_utils_pty::ChildFds::Attached(&self.inherited_fds)
            }
        }
    }
}

/// Spawn a process using the backend selected by the prepared sandbox request.
#[tracing::instrument(name = "codex.process.spawn", skip_all)]
pub async fn spawn_process(request: SpawnRequest<'_>) -> Result<SpawnedProcess> {
    let tty = request.tty;
    let finish_spawn = |spawned| {
        if tty {
            respond_to_terminal_queries(spawned)
        } else {
            spawned
        }
    };

    if request.sandbox == SandboxType::WindowsRestrictedToken {
        #[cfg(target_os = "windows")]
        {
            let windows = request
                .windows_sandbox
                .context("missing Windows sandbox spawn request")?;
            let codex_home = codex_utils_home_dir::find_codex_home()
                .context("windows sandbox: failed to resolve codex_home")?;
            let empty_paths = &[];
            let overrides = windows.filesystem_overrides;

            return codex_windows_sandbox::spawn_windows_sandbox_session_for_level(
                codex_windows_sandbox::WindowsSandboxSessionRequest {
                    permission_profile: windows.permission_profile,
                    workspace_roots: windows.workspace_roots,
                    codex_home: codex_home.as_path(),
                    command: std::iter::once(
                        request
                            .program
                            .to_str()
                            .context("Windows sandbox program path is not UTF-8")?
                            .to_owned(),
                    )
                    .chain(request.args.iter().cloned())
                    .collect(),
                    cwd: request.cwd,
                    env_map: request.env.clone(),
                    windows_sandbox_level: windows.windows_sandbox_level,
                    proxy_enforced: windows.proxy_enforced,
                    network_proxy_restricting_sid: windows
                        .network_proxy_restricting_sid
                        .map(str::to_owned),
                    proxy_settings_mode: windows.proxy_settings_mode,
                    timeout_ms: None,
                    read_roots_override: overrides
                        .and_then(|value| value.read_roots_override.as_deref()),
                    read_roots_include_platform_defaults: overrides
                        .is_some_and(|value| value.read_roots_include_platform_defaults),
                    write_roots_override: overrides
                        .and_then(|value| value.write_roots_override.as_deref()),
                    deny_read_paths_override: overrides.map_or(empty_paths, |value| {
                        value.additional_deny_read_paths.as_slice()
                    }),
                    deny_write_paths_override: overrides.map_or(empty_paths, |value| {
                        value.additional_deny_write_paths.as_slice()
                    }),
                    tty: request.tty,
                    stdin_open: request.stdin_open,
                },
            )
            .await
            .map(finish_spawn);
        }

        #[cfg(not(target_os = "windows"))]
        anyhow::bail!("Windows sandbox process spawn is unavailable on this platform");
    }

    #[cfg(unix)]
    let linger = LingerLaunch::plan(&request);
    #[cfg(unix)]
    let (program, args, inherited_fds) = match &linger {
        Some(launch) => (
            launch.program.as_os_str(),
            launch.args.as_slice(),
            launch.child_fds(request.inherited_fds),
        ),
        None => (request.program, request.args, request.inherited_fds),
    };
    #[cfg(not(unix))]
    let (program, args, inherited_fds) = (request.program, request.args, request.inherited_fds);

    let spawned = if tty {
        codex_utils_pty::pty::spawn_process(
            program,
            args,
            request.cwd,
            request.env,
            request.arg0,
            TerminalSize::default(),
            inherited_fds,
        )
        .await
    } else if request.stdin_open {
        codex_utils_pty::pipe::spawn_process(
            program,
            args,
            request.cwd,
            request.env,
            request.arg0,
            inherited_fds.as_slice(),
        )
        .await
    } else if request.one_output {
        codex_utils_pty::pipe::spawn_process_one_output(
            program,
            args,
            request.cwd,
            request.env,
            request.arg0,
            inherited_fds.as_slice(),
        )
        .await
    } else {
        codex_utils_pty::pipe::spawn_process_no_stdin(
            program,
            args,
            request.cwd,
            request.env,
            request.arg0,
            inherited_fds.as_slice(),
        )
        .await
    };
    // Attaching closes this process's copy of the report's write end, so a
    // launcher that never reports leaves the ordinary exit in charge.
    #[cfg(unix)]
    let spawned = match linger {
        Some(launch) => spawned.map(|spawned| launch.report.attach(spawned)),
        None => spawned,
    };
    spawned.map(finish_spawn)
}

#[cfg(all(test, unix))]
#[path = "spawn_tests.rs"]
mod tests;
