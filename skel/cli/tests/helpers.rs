//! Sandbox helpers re-execute Skel with a scrubbed environment. They must run
//! before home setup, which would otherwise touch or require the user's home.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

/// Run Skel with a home that does not exist. Report whether the run created it.
fn run(arg0: &str, args: &[&str]) -> anyhow::Result<(Output, bool)> {
    let root = tempfile::tempdir()?;
    let home = root.path().join("home");
    let output = Command::new(env!("CARGO_BIN_EXE_skel"))
        .arg0(arg0)
        .args(args)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()?;
    Ok((output, home.exists()))
}

#[test]
fn helpers_never_set_up_a_home() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    let sandbox = [
        ("codex-linux-sandbox", &["--help"][..], true),
        // Bubblewrap without --argv0 passes the inner descriptor instead.
        ("/proc/self/fd/9", &["--inner-exe-fd=9", "--help"][..], true),
        // Incomplete arguments stop this helper after dispatch.
        ("skel", &["--codex-run-as-process-setup"][..], false),
    ];
    // Seatbelt starts the command itself, and nothing has to be set up for it.
    #[cfg(target_os = "macos")]
    let sandbox = [];
    let others = [
        ("skel", &["--codex-run-as-fs-helper"][..], true),
        // With no descriptors to read, the output drain exits at once.
        ("skel", &["--codex-run-as-output-drain"][..], true),
        ("apply_patch", &["--help"][..], false),
    ];
    for (arg0, args, succeeds) in sandbox.into_iter().chain(others) {
        let (output, created) = run(arg0, args)?;
        assert!(!created, "{arg0} {args:?} created a home");
        assert_eq!(
            output.status.success(),
            succeeds,
            "{arg0} {args:?}: {output:?}"
        );
    }
    Ok(())
}

#[test]
fn host_sets_up_its_home() -> anyhow::Result<()> {
    let (output, created) = run("skel", &[])?;
    assert!(created, "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("--profile NAME is required"));
    Ok(())
}

/// `--read-only` promises that nothing changes, so a command that writes by itself refuses it.
/// An option that would do nothing is refused too.
#[test]
fn options_that_would_do_nothing_are_refused() -> anyhow::Result<()> {
    let id = "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04";
    for args in [
        &["--read-only", "sessions", "prune", "--apply"][..],
        &["--read-only", "sessions", "export", id, "--patch"],
        &["--read-only", "init"],
        &["--read-only", "extensions", "revoke", "notes"],
        &["--read-only", "--profile", "chatgpt", "logout"],
        &["--read-only", "exec-server"],
        &["sessions", "--most", "0"],
        &["sessions", "--most", "0", "--find", "words"],
        &["sessions", "export", id, "--atif", "--recorded"],
        &["sessions", "export", id, "--markdown", "--recorded"],
    ] {
        let (output, _) = run("skel", args)?;
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{args:?}: {output:?}");
    }
    // To look at the sessions changes nothing.
    let (output, _) = run("skel", &["--read-only", "sessions"])?;
    assert!(output.status.success(), "{output:?}");
    Ok(())
}
