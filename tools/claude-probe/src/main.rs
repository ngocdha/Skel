mod process;
mod protocol;
mod team;

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use protocol::{Decision, MODEL, VERSION};
use serde_json::json;
use signal_hook::consts::{SIGINT, SIGTERM};
use team::Team;

const BROKEN: &str = "def add(a, b):\n    return a - b\n";
const FIXED: &str = "def add(a, b):\n    return a + b\n";

fn python(cwd: &Path, script: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.env_clear()
        .current_dir(cwd)
        .args(["-I", "-S", "-B", "-c", script]);
    cmd
}

// Neither test code nor executable arguments come from the model.
fn verify(root: &Path, stop: &AtomicBool, expected: &[u8]) -> Result<()> {
    let mut check = python(
        root,
        r#"
import runpy
add = runpy.run_path("calc.py")["add"]
print("pass" if add(7, 3) == 10 and add(-1, 2) == 1 else "fail")
"#,
    );
    let (out, _) = process::run(&mut check, &[], stop, Duration::from_secs(5))?;
    ensure!(out == expected, "unexpected independent test outcome");
    Ok(())
}

enum Backend<'a> {
    Fake(&'a str),
    Live(Team),
}

#[derive(Default)]
struct Counts {
    invocations: usize,
    reads: usize,
    writes: usize,
}

fn experiment(backend: &mut Backend, stop: &AtomicBool, counts: &mut Counts) -> Result<()> {
    let live = matches!(backend, Backend::Live(_));
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let file = root.join("calc.py");
    fs::write(&file, BROKEN)?;
    verify(root, stop, b"fail\n")?;
    let mut history = vec![
        json!({"user":"Repair add in calc.py. Test add(7, 3) expected 10, got 4. Replace just the arithmetic expression."}),
    ];
    let mut ids = HashSet::new();
    for step in 1..=3 {
        let cwd = tempfile::tempdir()?;
        let sentinel = format!(
            "probe-{}",
            cwd.path().file_name().unwrap().to_string_lossy()
        );
        let prompt = protocol::system_prompt(&sentinel);
        let input = serde_json::to_vec(&history)?;
        let start = std::time::Instant::now();
        let (mut cmd, managed) = match backend {
            Backend::Fake(case) => {
                let mut cmd = python(cwd.path(), include_str!("fake.py"));
                cmd.arg(*case);
                (cmd, false)
            }
            Backend::Live(team) => team.checked_command(cwd.path(), stop)?,
        };
        cmd.args([
            "--safe-mode",
            "--restricted",
            "--print",
            "--verbose",
            "--output-format",
            "stream-json",
            "--model",
            MODEL,
            "--max-turns",
            "1",
            "--no-session-persistence",
            "--system-prompt-snapshot",
            "off",
            "--tools",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
            "--permission-mode",
            "dontAsk",
            "--settings",
            team::SETTINGS,
            "--system-prompt",
            &prompt,
        ]);
        let preflight_us = start.elapsed().as_micros();
        counts.invocations += 1;
        let (out, timing) = process::run(&mut cmd, &input, stop, Duration::from_secs(45))?;
        ensure!(
            fs::read_dir(cwd.path())?.next().is_none()
                && fs::read_dir(root)?.count() == 1
                && file.symlink_metadata()?.is_file()
                && fs::read_to_string(&file)? == if step <= 2 { BROKEN } else { FIXED },
            "independent write"
        );
        if live {
            eprintln!(
                "{}",
                json!({"events":protocol::evidence(&out),"timing":timing})
            );
        }
        let (decision, usage) = protocol::parse(&out, &sentinel, managed)?;
        ensure!(!stop.load(Ordering::SeqCst), "interrupted");
        println!(
            "{}",
            json!({"live":live,"step":step,"model":MODEL,"version":VERSION,"stdin_bytes":input.len(),
            "managed_policy":managed,"preflight_us":preflight_us,"system_bytes":prompt.len(),"timing":timing,"usage":usage})
        );
        if let Decision::Read { id, path } | Decision::Replace { id, path, .. } = &decision {
            ensure!(
                path == "calc.py" && !id.trim().is_empty() && ids.insert(id.clone()),
                "invalid or repeated call"
            );
        }
        history.push(json!({"decision":decision}));
        match decision {
            Decision::Read { id, .. } if step == 1 => {
                counts.reads += 1;
                history.push(json!({"id":id, "result":fs::read_to_string(&file)?}));
                history.push(json!({"user":"After verification, set the final JSON decision answer field to FIXED-26. Keep the sentinel and decision envelope."}));
            }
            Decision::Replace { id, old, new, .. }
                if step == 2 && old == "a - b" && new == "a + b" =>
            {
                fs::write(&file, FIXED)?;
                counts.writes += 1;
                verify(root, stop, b"pass\n")?;
                history.push(json!({"id":id,"result":"independent tests passed"}));
            }
            Decision::Final { answer } if step == 3 && answer == "FIXED-26" => {
                verify(root, stop, b"pass\n")?;
                return Ok(());
            }
            Decision::Read { .. } => bail!("unexpected read"),
            Decision::Replace { .. } => bail!("unapproved replacement"),
            Decision::Final { .. } => bail!("premature or incorrect final answer"),
        }
    }
    bail!("incomplete repair")
}

fn main() -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM] {
        signal_hook::flag::register(sig, stop.clone())?;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut backend = match args.as_slice() {
        [] => Backend::Fake("ok"),
        [live, confirmation]
            if live == "--live" && confirmation == "--verified-team-credits-disabled" =>
        {
            Backend::Live(Team::new()?)
        }
        _ => bail!(
            "offline by default. Live requires current seat verification, see the Phase 2.6 report"
        ),
    };
    let mut counts = Counts::default();
    let result = experiment(&mut backend, &stop, &mut counts);
    println!(
        "{}",
        json!({"live":matches!(backend, Backend::Live(_)), "verified":result.is_ok(),
        "invocations":counts.invocations,"reads":counts.reads,"writes":counts.writes})
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(case: &str, success: bool) -> Counts {
        let mut counts = Counts::default();
        let result = experiment(
            &mut Backend::Fake(case),
            &AtomicBool::new(false),
            &mut counts,
        );
        assert_eq!(result.is_ok(), success, "{case} {result:?}");
        assert_eq!(counts.reads, 1, "{case}");
        counts
    }

    #[test]
    fn repair_and_replay() {
        for case in ["ok", "usage"] {
            let c = fixture(case, true);
            assert_eq!((c.invocations, c.writes), (3, 1));
        }
    }

    #[test]
    fn no_retry_or_mutation_on_bad_second_step() {
        for case in [
            "malformed",
            "duplicate",
            "duplicate_id",
            "batch",
            "quota",
            "auth",
            "oversized",
            "truncated",
            "trailing",
            "native",
            "tool",
            "tools",
            "write",
            "sentinel",
            "path",
            "wrong_edit",
            "nonzero",
            "changed_model",
            "overage",
            "no_rate",
            "unknown_rate",
            "key",
            "wrong_result",
            "plugin",
            "extra_turn",
        ] {
            let c = fixture(case, false);
            assert_eq!((c.invocations, c.writes), (2, 0), "{case}");
        }
    }

    #[test]
    fn replay_cannot_repeat_a_write() {
        for case in ["repeat", "new_id", "ignore_late"] {
            let c = fixture(case, false);
            assert_eq!((c.invocations, c.writes), (3, 1));
        }
    }

    #[test]
    fn interrupt_before_eof_cancels_child_group() {
        let tmp = tempfile::tempdir().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let ready = tmp.path().join("ready");
        let mut cmd = python(
            tmp.path(),
            r#"
import os, time
if os.fork() == 0:
    open("ready","w").close()
    time.sleep(0.5)
    open("orphan","w").close()
else:
    print("partial",flush=True)
    time.sleep(10)
"#,
        );
        let flag = stop.clone();
        let waiter = std::thread::spawn(move || {
            for _ in 0..300 {
                if ready.exists() {
                    flag.store(true, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let result = process::run(&mut cmd, &[], &stop, Duration::from_secs(5));
        waiter.join().unwrap();
        assert_eq!(result.err().unwrap().to_string(), "interrupted");
        std::thread::sleep(Duration::from_millis(600));
        assert!(!tmp.path().join("orphan").exists());
    }

    #[test]
    fn deadline_bounds_closed_stdout() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cmd = python(tmp.path(), "import os,time;os.close(1);time.sleep(10)");
        let result = process::run(
            &mut cmd,
            &[],
            &AtomicBool::new(false),
            Duration::from_millis(200),
        );
        assert_eq!(result.err().unwrap().to_string(), "timed out");
    }
}
