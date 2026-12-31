//! A ChatGPT session gets its bearer by rerunning Skel's hidden session-token
//! command. Check that wiring end to end with a saved token that needs no refresh.
#![cfg(unix)]

use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;
use std::process::Output;
use std::process::Stdio;

fn save(home: &Path, expires_at: i64) -> anyhow::Result<()> {
    std::fs::create_dir_all(home)?;
    let dir = home.join("chatgpt-auth");
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("siwc.json"))?;
    serde_json::to_writer(
        file,
        &serde_json::json!({
            "ext_agent_host_id": format!("urn:uuid:{}", uuid::Uuid::new_v4()),
            "active": "work",
            "accounts": {"work": {
                "client_id": "oaiapp_test",
                "subject": "user",
                "credentials": {
                    "id_token": "id",
                    "access_token": "saved-access",
                    "refresh_token": "saved-refresh",
                    "expires_at": expires_at,
                    "scopes": ["chatgpt.tokens.use.direct"],
                },
            }},
        }),
    )?;
    Ok(())
}

fn session_token(root: &Path, account: &str) -> anyhow::Result<Output> {
    Ok(Command::new(env!("CARGO_BIN_EXE_skel"))
        .args([
            "--profile",
            "chatgpt",
            "session-token",
            "--account",
            account,
        ])
        .env_clear()
        .env("HOME", root.join("user"))
        .env("SKEL_HOME", root.join("skel"))
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .output()?)
}

#[test]
fn session_token_prints_only_the_saved_token() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let expires_at = chrono::Utc::now().timestamp() + 3600;
    save(&root.path().join("skel"), expires_at)?;
    let output = session_token(root.path(), "work")?;
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"saved-access");
    // Only the active sign-in can supply a session token.
    let output = session_token(root.path(), "other")?;
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("another account is in use"));
    Ok(())
}
