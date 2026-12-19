//! The linger leader against a real report pipe. The leader runs in a child
//! copy of this test binary, through `linger_leader_entry`.

use std::collections::HashMap;
use std::time::Duration;

use pretty_assertions::assert_eq;

use super::run_linger_leader_main;
use crate::ExitReportPipe;
use crate::exit_report::LauncherState;
use crate::process::SpawnedProcess;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Holds the leader's arguments, separated by newlines, in the child copy.
const LEADER_ARGS_ENV: &str = "CODEX_TEST_LINGER_LEADER_ARGS";

/// Runs the leader in a child copy of this binary. Does nothing otherwise.
#[test]
#[ignore = "entry point for the leader in a child test process"]
fn linger_leader_entry() {
    let Some(args) = std::env::var_os(LEADER_ARGS_ENV) else {
        return;
    };
    let args = args
        .to_string_lossy()
        .split('\n')
        .map(std::ffi::OsString::from)
        .collect::<Vec<_>>();
    run_linger_leader_main(args);
}

async fn spawn_leader(script: &str) -> anyhow::Result<SpawnedProcess> {
    let report = ExitReportPipe::new()?;
    let fd = report.child_fd();
    let cwd = std::env::current_dir()?;
    let mut env: HashMap<String, String> = std::env::vars().collect();
    env.insert(
        LEADER_ARGS_ENV.to_owned(),
        [fd.to_string().as_str(), "/bin/sh", "-c", script].join("\n"),
    );
    let launched = crate::pipe::spawn_process_no_stdin(
        std::env::current_exe()?,
        &[
            "--exact".to_owned(),
            "linger_leader::tests::linger_leader_entry".to_owned(),
            "--include-ignored".to_owned(),
            "--test-threads=1".to_owned(),
        ],
        &cwd,
        &env,
        &None,
        &[fd],
    )
    .await?;
    Ok(report.attach(launched))
}

/// A command that leaves a process running: the leader reports the code at
/// once and answers for its group, and says nothing is left once that
/// process ends.
#[tokio::test]
async fn leader_reports_early_and_releases_when_the_leftover_ends() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let go = root.path().join("go");
    let script = format!(
        "(while [ ! -e {go} ]; do sleep 0.05; done) & exit 3",
        go = go.display()
    );
    let SpawnedProcess {
        session, exit_rx, ..
    } = spawn_leader(&script).await?;
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    let keeping = (session.launcher_state(), session.process_group_alive());
    std::fs::write(&go, "")?;
    let settled = session
        .launcher_settled()
        .ok_or_else(|| anyhow::anyhow!("no launcher state"))?;
    tokio::time::timeout(TIMEOUT, settled).await?;
    assert_eq!(
        (
            code,
            keeping,
            session.launcher_state(),
            session.process_group_alive()
        ),
        (
            3,
            (Some(LauncherState::Keeping), true),
            Some(LauncherState::Released),
            false
        )
    );
    Ok(())
}

/// A command that leaves nothing: the leader reports nothing and its own
/// exit carries the code.
#[tokio::test]
async fn leader_with_nothing_left_reports_its_own_exit() -> anyhow::Result<()> {
    let SpawnedProcess {
        session, exit_rx, ..
    } = spawn_leader("exit 4").await?;
    let code = tokio::time::timeout(TIMEOUT, exit_rx).await??;
    assert_eq!(
        (
            code,
            session.launcher_state(),
            session.process_group_alive()
        ),
        (4, Some(LauncherState::Unknown), false)
    );
    Ok(())
}
