//! Skel starts its own file as the helper of each sandbox. A command can have put another program at the
//! path of it by then. The test is a program of its own, since what it says holds for a whole process.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use codex_protocol::config_types::WindowsSandboxLevel;
use codex_protocol::models::PermissionProfile;
use codex_sandboxing::SandboxCommand;
use codex_sandboxing::SandboxExecRequest;
use codex_sandboxing::SandboxExecutables;
use codex_sandboxing::SandboxManager;
use codex_sandboxing::SandboxSelection;
use codex_sandboxing::SandboxTransformError;
use codex_sandboxing::SandboxTransformRequest;
use codex_sandboxing::SandboxType;
use codex_sandboxing::linux::itself;
use codex_sandboxing::linux::register_self_helper;
use codex_utils_path_uri::PathUri;
use pretty_assertions::assert_eq;

fn launch(helper: &Path, cwd: &Path) -> anyhow::Result<Result<SandboxExecRequest, String>> {
    let cwd = PathUri::from_host_native_path(cwd)?;
    let request = SandboxTransformRequest {
        command: SandboxCommand {
            program: "true".into(),
            args: vec![],
            cwd: cwd.clone(),
            env: HashMap::new(),
            managed_network: None,
            additional_permissions: None,
        },
        permissions: &PermissionProfile::read_only(),
        workspace_roots: Some(std::slice::from_ref(&cwd)),
        selection: SandboxSelection::Explicit(SandboxType::LinuxSeccomp),
        network: Default::default(),
        sandbox_policy_cwd: &cwd,
        executables: SandboxExecutables::Launcher(Some(helper)),
        use_legacy_landlock: false,
        windows_sandbox_level: WindowsSandboxLevel::Disabled,
    };
    match SandboxManager::new().transform(request) {
        Ok(request) => Ok(Ok(request.into_command_request()?)),
        Err(SandboxTransformError::MissingLinuxSandboxExecutable) => Ok(Err("refused".into())),
        Err(err) => Err(anyhow::anyhow!("{err}")),
    }
}

#[test]
fn no_way_leads_back_to_the_path() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let alias = folder.path().join("codex-linux-sandbox");
    // Not one that every message can hold.
    let exe = folder.path().join(OsStr::from_bytes(b"sk\xffel"));
    // Any other program of these crates has a gate for it, and is as it was.
    assert_eq!(
        launch(&alias, folder.path())?
            .map_err(anyhow::Error::msg)?
            .command[0],
        alias.to_string_lossy()
    );
    assert_eq!(itself(&exe), exe);

    codex_sandboxing::keep_read_only(vec![folder.path().join("home")], Vec::new);
    assert_eq!(itself(&exe), Path::new("/proc/self/exe"));
    // Before it is known which file this is, and for one that is not it.
    assert_eq!(launch(&alias, folder.path())?.err(), Some("refused".into()));
    register_self_helper(exe.clone(), Some(alias.clone()), || {
        Err(io::ErrorKind::Unsupported.into())
    });
    let other = Path::new("/bin/true");
    assert_eq!(launch(other, folder.path())?.err(), Some("refused".into()));

    for own in [&alias, &exe] {
        let command = launch(own, folder.path())?
            .map_err(anyhow::Error::msg)?
            .command;
        assert_eq!(command[0], "/proc/self/exe");
        assert!(command[1].starts_with("--pin-inner-helper"), "{command:?}");
        // A bubblewrap beside it that nobody could check is none.
        assert!(
            !command.iter().any(|arg| arg == "--allow-unsealed-bwrap"),
            "{command:?}"
        );
    }
    Ok(())
}
