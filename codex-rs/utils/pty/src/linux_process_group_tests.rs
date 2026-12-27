use super::*;
use crate::Command;
use crate::ProcessMode;

#[tokio::test]
async fn exited_leader_does_not_consume_the_grace_period() -> io::Result<()> {
    let mut command = Command::new("/bin/true");
    command.process_mode(ProcessMode::NewGroup);
    let mut child = command.spawn()?;
    let pid = child
        .id()
        .ok_or_else(|| io::Error::other("missing leader"))?;
    let group = match PidfdGroup::terminate(pid) {
        Ok(group) => group,
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOSYS | libc::EINVAL | libc::EPERM | libc::EACCES)
            ) =>
        {
            eprintln!("pidfd process-group signaling unavailable: {error}");
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    assert!(group.wait_for_exit(&mut child, Duration::from_secs(5)));
    Ok(())
}

/// A group whose only member is an unreaped zombie still answers the signal
/// probe, but has nothing left that runs.
#[test]
fn zombie_only_group_counts_as_empty() -> io::Result<()> {
    use std::os::unix::process::CommandExt;

    let mut zombie = std::process::Command::new("/bin/true")
        .process_group(0)
        .spawn()?;
    let pid = zombie.id();
    // Not reaped until `wait` below, so it stays a zombie in its own group.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while member_state(&pid.to_string(), pid) != Some('Z') && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let probed = (
        crate::process_group::process_group_exists(pid),
        group_has_only_zombies(pid),
        crate::process_group::group_alive(&crate::process_group::LeaderPidfd::numeric(), pid),
    );
    zombie.wait()?;

    assert_eq!(probed, (true, true, false));
    Ok(())
}

/// A zombie leader does not hide a member that still runs.
#[test]
fn group_with_a_running_member_is_alive() -> io::Result<()> {
    use std::os::unix::process::CommandExt;

    let dir = tempfile::tempdir()?;
    let ready = dir.path().join("ready");
    // The leader exits at once and stays a zombie; its background job runs on.
    let mut leader = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("sleep 30 & echo $! > '{}'", ready.display()))
        .process_group(0)
        .spawn()?;
    let pid = leader.id();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::fs::read_to_string(&ready).map_or(true, |text| !text.ends_with('\n'))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    let probed = (
        group_has_only_zombies(pid),
        crate::process_group::group_alive(&crate::process_group::LeaderPidfd::numeric(), pid),
    );
    let _ = crate::process_group::kill_process_group(pid);
    leader.wait()?;

    assert_eq!(probed, (false, true));
    Ok(())
}

#[test]
fn stat_parsing_handles_parentheses_in_the_command_name() {
    assert_eq!(
        stat_group_and_state("42 (a) b (c)) Z 1 4242 4242 0 -1"),
        Some((4242, 'Z'))
    );
    assert_eq!(stat_group_and_state("42 (sleep) S 1 7 7 0"), Some((7, 'S')));
    assert_eq!(stat_group_and_state("garbage"), None);
}

/// A zombie that is reaped while the group is looked at does not bring the
/// group back.
#[test]
fn a_group_that_ended_does_not_come_back_as_it_is_reaped() -> io::Result<()> {
    use std::os::unix::process::CommandExt;

    let leader = crate::process_group::LeaderPidfd::numeric();
    let mut came_back = 0;
    for round in 0..200 {
        let mut child = std::process::Command::new("/bin/true")
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        let reaper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_micros(500 + round * 10));
            child.wait()
        });
        let mut ended = false;
        while !reaper.is_finished() {
            let alive = crate::process_group::group_alive(&leader, pid);
            came_back += usize::from(ended && alive);
            ended |= !alive;
        }
        reaper.join().expect("reaper")?;
    }

    assert_eq!(came_back, 0);
    Ok(())
}
