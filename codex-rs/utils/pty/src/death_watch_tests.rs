use std::os::unix::process::CommandExt;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

use super::DeathWatch;

/// A group of its own, whose leader says when it is ready.
fn group(script: &str) -> anyhow::Result<Child> {
    let mut child = Command::new("/bin/sh")
        .args(["-c", script])
        .process_group(0)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut ready = [0; 1];
    let Some(stdout) = child.stdout.as_mut() else {
        anyhow::bail!("no output");
    };
    std::io::Read::read_exact(stdout, &mut ready)?;
    Ok(child)
}

/// How the pipe ends when the process that holds it is killed: without a word.
fn die(watch: DeathWatch) -> anyhow::Result<()> {
    use std::os::fd::AsRawFd;
    let watch = std::mem::ManuallyDrop::new(watch);
    // SAFETY: the watch is never dropped or used again, so this is the only close.
    anyhow::ensure!(unsafe { libc::close(watch.owner.as_raw_fd()) } == 0);
    Ok(())
}

fn ends_within(child: &mut Child, limit: Duration) -> anyhow::Result<bool> {
    let end = Instant::now() + limit;
    while Instant::now() < end {
        if child.try_wait()?.is_some() {
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(false)
}

#[tokio::test]
async fn a_group_ends_with_the_process_that_watches_it() -> anyhow::Result<()> {
    for script in [
        "echo; exec /bin/sleep 60",
        // One that ignores TERM is killed.
        "trap '' TERM; echo; while :; do /bin/sleep 1; done",
    ] {
        let mut child = group(script)?;
        die(DeathWatch::start(child.id())?)?;
        let ended = ends_within(&mut child, Duration::from_secs(10))?;
        crate::process_group::kill_process_group(child.id())?;
        child.wait()?;
        assert!(ended, "it went on: {script}");
    }
    Ok(())
}

#[tokio::test]
async fn a_released_group_goes_on() -> anyhow::Result<()> {
    let mut child = group("echo; exec /bin/sleep 60")?;
    drop(DeathWatch::start(child.id())?);
    let ended = ends_within(&mut child, Duration::from_millis(500))?;
    crate::process_group::kill_process_group(child.id())?;
    child.wait()?;
    assert!(!ended, "it was stopped");
    Ok(())
}
