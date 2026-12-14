use serde_json::Value;
use std::process::Command;

fn probe() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_claude-probe"));
    cmd.env_clear()
        .env("ANTHROPIC_API_KEY", "synthetic-secret")
        .env("OPENAI_API_KEY", "synthetic-secret");
    cmd
}

#[test]
fn plumbing_is_one_low_effort_step() {
    let out = probe().arg("--plumbing").output().unwrap();
    assert!(out.status.success());
    let rows: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["effort"], "low");
    assert_eq!(rows[0]["model"], "claude-haiku-5-5");
    assert_eq!(rows[1]["invocations"], 1);
    assert_eq!(rows[1]["writes"], 0);
}

#[test]
fn default_run_is_offline_and_reports_unknown_usage() {
    verify_replay(&[], false);
}

#[test]
fn managed_fixture_uses_no_credentials_and_replays_once() {
    verify_replay(&["--fixture-managed"], true);
    let mixed = probe()
        .args([
            "--fixture-managed",
            "--live",
            "--verified-team-credits-disabled",
        ])
        .output()
        .unwrap();
    assert!(!mixed.status.success());
    assert!(mixed.stdout.is_empty());
}

fn verify_replay(args: &[&str], managed: bool) {
    let out = probe().args(args).output().unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(!stdout.contains("synthetic-secret"));
    let rows: Vec<Value> = stdout
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    assert_eq!(rows.len(), 4);
    let mut size = 0;
    for row in &rows[..3] {
        assert_eq!(row["live"], false);
        assert_eq!(row["effort"], "medium");
        assert_eq!(row["model"], "claude-haiku-5-5");
        assert_eq!(row["managed_policy"], managed);
        assert!(row["usage"]["input_tokens"].is_null());
        assert!(row["usage"]["output_tokens"].is_null());
        assert!(row["timing"]["first_stdout_us"].is_number());
        let bytes = row["stdin_bytes"].as_u64().unwrap();
        assert!(bytes > size);
        size = bytes;
    }
    assert_eq!(rows[3]["verified"], true);
    assert_eq!(rows[3]["live"], false);
    assert_eq!(rows[3]["invocations"], 3);
    assert_eq!(rows[3]["reads"], 1);
    assert_eq!(rows[3]["writes"], 1);
}

#[test]
fn live_requires_attestation_and_refuses_keys_before_launch() {
    for args in [
        vec!["--live"],
        vec!["--live", "--verified-team-credits-disabled"],
    ] {
        let out = probe().args(&args).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let reason = String::from_utf8(out.stderr).unwrap();
        assert!(!reason.contains("synthetic-secret"));
        assert!(reason.contains(if args.len() == 1 {
            "seat verification"
        } else {
            "conflicting provider"
        }));
    }
}
