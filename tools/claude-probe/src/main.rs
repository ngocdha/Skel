use codex_claude_code::process;
use codex_claude_code::protocol;
use codex_claude_code::python;
use codex_claude_code::team;

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use protocol::Decision;
use protocol::MODEL;
use protocol::VERSION;
use serde_json::json;
use signal_hook::consts::SIGINT;
use signal_hook::consts::SIGTERM;
use team::Policy;
use team::Team;

const BROKEN: &str = "def add(a, b):\n    return a - b\n";
const FIXED: &str = "def add(a, b):\n    return a + b\n";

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

#[derive(Default)]
struct Counts {
    invocations: usize,
    reads: usize,
    writes: usize,
}

fn experiment(
    backend: &mut Team,
    stop: &AtomicBool,
    counts: &mut Counts,
    plumbing: bool,
) -> Result<()> {
    let live = backend.live();
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let file = root.join("calc.py");
    fs::write(&file, BROKEN)?;
    verify(root, stop, b"fail\n")?;
    let mut history = vec![
        json!({"user":"Repair add in calc.py. Test add(7, 3) expected 10, got 4. Replace just the arithmetic expression."}),
    ];
    let mut ids = HashSet::new();
    if plumbing {
        history = vec![json!({"user":"Return READY in the final answer field."})];
    }
    let effort = if plumbing { "low" } else { "medium" };
    for step in 1..=3 {
        let cwd = tempfile::tempdir()?;
        let sentinel = format!(
            "probe-{}",
            cwd.path().file_name().unwrap().to_string_lossy()
        );
        let prompt = if plumbing {
            format!(
                r#"Return exactly this JSON object and nothing else: {{"sentinel":"{sentinel}","decision":{{"action":"final","answer":"READY"}}}}"#
            )
        } else {
            protocol::system_prompt(&sentinel)
        };
        let input = serde_json::to_vec(&history)?;
        let start = std::time::Instant::now();
        let (mut cmd, policy) = backend.checked_command(cwd.path(), step, stop)?;
        let check_workspace = || -> Result<()> {
            ensure!(
                fs::read_dir(cwd.path())?.next().is_none()
                    && fs::read_dir(root)?.count() == 1
                    && file.symlink_metadata()?.is_file()
                    && fs::read_to_string(&file)? == if step <= 2 { BROKEN } else { FIXED },
                "independent write"
            );
            Ok(())
        };
        check_workspace()?;
        team::configure(&mut cmd, &prompt, effort);
        let preflight_us = start.elapsed().as_micros();
        counts.invocations += 1;
        let (out, timing) = process::run(&mut cmd, &input, stop, Duration::from_secs(45))?;
        check_workspace()?;
        if live {
            eprintln!(
                "{}",
                json!({"events":protocol::evidence(&out),"timing":timing})
            );
        }
        let (decision, usage) = protocol::parse(&out, &sentinel, policy)?;
        ensure!(!stop.load(Ordering::SeqCst), "interrupted");
        println!(
            "{}",
            json!({"live":live,"step":step,"model":MODEL,"effort":effort,"version":VERSION,"stdin_bytes":input.len(),
            "managed_policy":policy == Policy::ManagedSecurity,"preflight_us":preflight_us,"system_bytes":prompt.len(),"timing":timing,"usage":usage})
        );
        if plumbing {
            ensure!(
                matches!(decision, Decision::Final { answer } if answer == "READY"),
                "unexpected plumbing decision"
            );
            return Ok(());
        }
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

/// Whether a variable could change who pays. The CLI starts without any of them, so this is only
/// a second look before a live run.
fn conflict(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    [
        "ANTHROPIC_",
        "CLAUDE_",
        "AWS_",
        "BEDROCK_",
        "GOOGLE_",
        "VERTEX_",
        "AZURE_",
        "FOUNDRY_",
        "OPENAI_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
        || name.ends_with("_PROXY")
        || name.ends_with("_API_KEY")
}

fn main() -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [SIGINT, SIGTERM] {
        signal_hook::flag::register(sig, stop.clone())?;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let plumbing = args.first().is_some_and(|a| a == "--plumbing");
    let mut backend = match &args[usize::from(plumbing)..] {
        [] if plumbing => Team::fixture("plumbing"),
        [] => Team::fixture("ok"),
        [mode] if !plumbing && mode == "--fixture-managed" => Team::fixture("managed"),
        [live, confirmation]
            if live == "--live" && confirmation == "--verified-team-credits-disabled" =>
        {
            ensure!(
                !std::env::vars_os().any(|(key, _)| conflict(&key.to_string_lossy())),
                "conflicting provider or proxy environment"
            );
            Team::new()?
        }
        _ => bail!(
            "offline by default. Live requires current seat verification, see the Phase 2.6 report"
        ),
    };
    let mut counts = Counts::default();
    let result = experiment(&mut backend, &stop, &mut counts, plumbing);
    println!(
        "{}",
        json!({"live":backend.live(), "verified":result.is_ok(),
        "invocations":counts.invocations,"reads":counts.reads,"writes":counts.writes})
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(case: &'static str, success: bool) -> Counts {
        let mut counts = Counts::default();
        let result = experiment(
            &mut Team::fixture(case),
            &AtomicBool::new(false),
            &mut counts,
            false,
        );
        assert_eq!(result.is_ok(), success, "{case} {result:?}");
        assert_eq!(counts.reads, 1, "{case}");
        counts
    }

    #[test]
    fn rejects_provider_overrides() {
        for key in [
            "ANTHROPIC_API_KEY",
            "CLAUDE_CODE_USE_BEDROCK",
            "ANTHROPIC_BASE_URL",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CONFIG_DIR",
            "https_proxy",
            "OPENAI_API_KEY",
        ] {
            assert!(conflict(key));
        }
    }

    #[test]
    fn repair_and_replay() {
        for case in ["ok", "usage", "thinking", "warning"] {
            let c = fixture(case, true);
            assert_eq!((c.invocations, c.writes), (3, 1));
        }
    }

    #[test]
    fn changed_preflight_stops_before_the_next_model_process() {
        for case in [
            "added",
            "managed_removed",
            "managed_extra",
            "managed_scope",
            "managed_hook",
            "managed_missing",
            "managed_contradiction",
            "managed_unknown",
            "managed_account",
            "managed_write",
        ] {
            let c = fixture(case, false);
            assert_eq!((c.invocations, c.writes), (1, 0), "{case}");
        }
        let c = fixture("managed_late", false);
        assert_eq!((c.invocations, c.writes), (2, 1));
    }

    #[test]
    fn managed_policy_cannot_grant_independent_activity() {
        for case in [
            "managed_init_missing",
            "managed_init_scope",
            "managed_init_id",
            "managed_init_extra",
            "managed_skills",
            "managed_mcp_servers",
            "managed_hooks",
            "managed_lsp_servers",
            "managed_hook_event",
            "managed_child",
            "managed_server_tool",
            "managed_result_tool",
        ] {
            let c = fixture(case, false);
            assert_eq!((c.invocations, c.writes), (2, 0), "{case}");
        }
    }

    #[test]
    fn reject_ambiguous_decisions_and_events() {
        for case in [
            "warning_overage",
            "warning_missing",
            "credits_required",
            "duplicate_field",
            "extra_field",
            "duplicate_action",
            "markdown",
            "mixed",
            "incomplete",
            "denied",
        ] {
            let c = fixture(case, false);
            assert_eq!((c.invocations, c.writes), (2, 0), "{case}");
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
