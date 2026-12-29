//! The command a user names to be alerted by, for example to play a sound or to message a phone.
//! It is told what happened and in which folder, and nothing that was said or run.

use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::ensure;
use codex_utils_pty::process_group::kill_process_group;
use skel_tui::Alert;
use tokio::task::JoinHandle;

use crate::config::CREDENTIALS;
use crate::config::named_keys;

/// What Skel sets to keep Core in its own home, which a stock Codex must not read.
const ISOLATION: [&str; 2] = ["CODEX_HOME", "CODEX_SQLITE_HOME"];
/// How long the command may run. It should start what takes longer in the background.
const LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlertCommand {
    command: Vec<String>,
    /// Where it runs. Commands cannot write the Skel home under a sandbox, so a relative name
    /// in the command's arguments finds nothing a project or the model put there.
    home: PathBuf,
}

impl AlertCommand {
    pub fn new(command: Vec<String>, home: PathBuf) -> anyhow::Result<Self> {
        let program = command.first().map(String::as_str).unwrap_or_default();
        ensure!(
            !program.trim().is_empty(),
            "skel.alert_command names no program"
        );
        ensure!(
            Path::new(program).is_absolute() || !program.contains(std::path::is_separator),
            "skel.alert_command needs an absolute path or a program on PATH, not {program:?}"
        );
        Ok(Self { command, home })
    }

    /// Starts the command and waits for nothing: an alert that fails must not disturb the session.
    /// What it gives back ends with the command.
    pub fn run(&self, alert: Alert, folder: &Path) -> Option<JoinHandle<()>> {
        self.run_for(alert, folder, LIMIT)
    }

    fn run_for(&self, alert: Alert, folder: &Path, limit: Duration) -> Option<JoinHandle<()>> {
        let mut command = tokio::process::Command::new(&self.command[0]);
        command
            .args(&self.command[1..])
            .current_dir(&self.home)
            .env("SKEL_ALERT", name(alert))
            .env("SKEL_ALERT_FOLDER", folder)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        hide_credentials(command.as_std_mut());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().ok()?;
        let mut group = Group(child.id());
        Some(tokio::spawn(async move {
            if tokio::time::timeout(limit, child.wait()).await.is_ok() {
                // It may have left something behind on purpose.
                group.let_go();
            }
        }))
    }
}

/// The variable that the session's own provider takes its key from, under any name.
pub(crate) static OWN_KEY: OnceLock<String> = OnceLock::new();

/// Keeps what gives access to a model, and Skel's home, from a program that is not a tool of the
/// session's.
pub fn hide_credentials(command: &mut std::process::Command) {
    // Any profile's key, since `ssh` is run for none. `CODEX_HOME` is Skel's own home here.
    let home = std::env::var_os(ISOLATION[0]).map(PathBuf::from);
    let mut keys = home.map_or_else(BTreeSet::new, |home| named_keys(&home));
    keys.extend(OWN_KEY.get().cloned());
    for (name, _) in std::env::vars_os() {
        if hidden(&name, &keys) {
            command.env_remove(name);
        }
    }
}

/// Whether the variable `name` is kept from such a program. `keys` are those that profiles name.
fn hidden(name: &std::ffi::OsStr, keys: &BTreeSet<String>) -> bool {
    let fixed = CREDENTIALS.iter().chain(&ISOLATION).copied();
    fixed
        .chain(keys.iter().map(String::as_str))
        .any(|hidden| name.eq_ignore_ascii_case(hidden))
}

/// The processes of a command that runs. They go with it: at its limit, and as Skel ends.
struct Group(Option<u32>);

impl Group {
    fn let_go(&mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = kill_process_group(group);
        }
    }
}

fn name(alert: Alert) -> &'static str {
    match alert {
        Alert::Asked => "needs-approval",
        Alert::Finished => "finished",
        Alert::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use anyhow::Context;

    use super::*;

    #[test]
    fn a_command_is_named_by_an_absolute_path_or_on_the_path() {
        let of = |command: &[&str]| {
            let command = command.iter().map(ToString::to_string).collect();
            AlertCommand::new(command, "/".into())
        };
        for command in [&["notify-send", "Skel"][..], &["/usr/bin/true"]] {
            assert!(of(command).is_ok(), "{command:?}");
        }
        for command in [&[][..], &[""], &["./alert"], &["bin/alert"], &["../alert"]] {
            assert!(of(command).is_err(), "{command:?}");
        }
    }

    /// A hosted service's key has a name of its own since the service is known by its address.
    #[test]
    fn a_key_that_a_profile_names_is_hidden_under_any_name() {
        let hides = |name: &str, keys: &[&str]| {
            let keys = keys.iter().map(ToString::to_string).collect();
            hidden(std::ffi::OsStr::new(name), &keys)
        };
        let both = &["DEEPSEEK_API_KEY", "KIMI_API_KEY"][..];
        for name in ["DEEPSEEK_API_KEY", "deepseek_api_key", "KIMI_API_KEY"] {
            assert!(hides(name, both), "{name}");
            assert!(!hides(name, &[]), "{name}");
        }
        assert!(!hides("DEEPSEEK_API_KEY", &["KIMI_API_KEY"]));
        for name in ["HOSTED_RESPONSES_API_KEY", "OPENAI_API_KEY", "CODEX_HOME"] {
            assert!(hides(name, both) && hides(name, &[]), "{name}");
        }
        assert!(!hides("PATH", both));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_command_is_told_the_event_and_the_folder() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let told = temp.path().join("told");
        let home = temp
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let script = "printf '%s\\n' \"${PWD##*/}\" \"$SKEL_ALERT\" \"$SKEL_ALERT_FOLDER\" \"$@\" > \"$0.new\" && mv \"$0.new\" \"$0\"";
        let command = ["/bin/sh", "-c", script, told.to_str().unwrap(), "more"];
        let command = command.map(String::from).to_vec();
        let command = AlertCommand::new(command, temp.path().into())?;
        for (alert, name) in [
            (Alert::Asked, "needs-approval"),
            (Alert::Finished, "finished"),
            (Alert::Failed, "failed"),
        ] {
            command.run(alert, Path::new("/w/a b"));
            let mut said = String::new();
            for _ in 0..200 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                if let Ok(text) = std::fs::read_to_string(&told) {
                    said = text;
                    break;
                }
            }
            assert_eq!(said, format!("{home}\n{name}\n/w/a b\nmore\n"));
            std::fs::remove_file(&told)?;
        }
        // One that cannot start is let go.
        AlertCommand::new(vec!["/no/such/program".into()], temp.path().into())?
            .run(Alert::Asked, Path::new("/"));

        // One that takes too long goes with what it started.
        let pid = temp.path().join("pid");
        let script = "sleep 60 & echo $! > \"$0\"; wait";
        let slow = ["/bin/sh", "-c", script, pid.to_str().unwrap()].map(String::from);
        let slow = AlertCommand::new(slow.to_vec(), temp.path().into())?;
        let limit = Duration::from_millis(500);
        slow.run_for(Alert::Asked, Path::new("/"), limit)
            .context("it did not start")?
            .await?;
        let pid = std::fs::read_to_string(&pid)?;
        let mut alive = true;
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let mut look = std::process::Command::new("ps");
            let state = look
                .args(["-o", "stat=", "-p", pid.trim()])
                .output()?
                .stdout;
            alive = !state.is_empty() && !state.starts_with(b"Z");
            if !alive {
                break;
            }
        }
        assert!(!alive, "process {pid} still runs");
        Ok(())
    }
}
