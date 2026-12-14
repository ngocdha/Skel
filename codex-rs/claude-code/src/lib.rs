//! Shared, bounded Claude Code print-mode transport for Skel and its probe.
#![cfg(unix)]

pub mod process;
pub mod protocol;
pub mod team;

use std::path::Path;
use std::process::Command;

pub fn python(cwd: &Path, script: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.env_clear()
        .current_dir(cwd)
        .args(["-I", "-S", "-B", "-c", script]);
    cmd
}
