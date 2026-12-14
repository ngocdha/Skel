use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::{Result, ensure};
use serde_json::Value;

use crate::{process, protocol::VERSION};

pub const SETTINGS: &str = r#"{"disableAllHooks":true,"autoMemoryEnabled":false,"alwaysThinkingEnabled":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}"#;

// Only the official CLI handles login. Keep these two identity fields in
// memory to catch account changes between steps. Never print auth output.
#[derive(PartialEq)]
struct Seat(String, String);

fn seat(status: &Value) -> Result<Seat> {
    ensure!(
        status["loggedIn"] == true
            && status["apiProvider"] == "firstParty"
            && status["authMethod"] == "claude.ai"
            && status["subscriptionType"] == "team"
            && status["apiKeySource"].is_null()
            && (status["extraUsageEnabled"].is_null() || status["extraUsageEnabled"] == false),
        "expected first-party Claude Team login without key or extra usage"
    );
    let field = |key: &str| {
        status[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("missing account identity"))
    };
    Ok(Seat(field("orgId")?, field("email")?))
}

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

const POLICY: &str = "cc-plugin-sec-default@builtin";

fn managed_policy(plugins: &Value) -> Result<bool> {
    let mut managed = false;
    for plugin in plugins
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing plugin list"))?
    {
        if plugin["enabled"] == false {
            continue;
        }
        ensure!(
            !managed
                && plugin["enabled"] == true
                && plugin["id"] == POLICY
                && plugin["scope"] == "managed",
            "unexpected plugin"
        );
        managed = true;
    }
    Ok(managed)
}

pub struct Team {
    binary: PathBuf,
    seat: Option<Seat>,
}

impl Team {
    // Only called by the explicit, per-run overage attestation in main.
    pub fn new() -> Result<Self> {
        ensure!(
            !env::vars_os().any(|(key, _)| conflict(&key.to_string_lossy())),
            "conflicting provider or proxy environment"
        );
        let home =
            PathBuf::from(env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("missing home"))?);
        let binary = home.join(".local/share/claude/versions").join(VERSION);
        ensure!(
            home.is_absolute()
                && binary.canonicalize()? == home.join(".local/bin/claude").canonicalize()?,
            "Claude version link changed"
        );
        Ok(Self { binary, seat: None })
    }

    fn cli(&self, cwd: &Path) -> Command {
        let mut cmd = Command::new(&self.binary);
        cmd.current_dir(cwd)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("DISABLE_AUTOUPDATER", "1")
            .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CODE_MAX_RETRIES", "0");
        for key in ["HOME", "USER", "LOGNAME", "TMPDIR"] {
            if let Some(v) = env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd
    }

    pub fn checked_command(&mut self, cwd: &Path, stop: &AtomicBool) -> Result<(Command, bool)> {
        let check = |args: &[&str]| {
            process::run(self.cli(cwd).args(args), &[], stop, Duration::from_secs(10))
                .map(|(bytes, _)| bytes)
        };
        let version = check(&["--version"])?;
        ensure!(
            version == format!("{VERSION} (Claude Code)\n").as_bytes(),
            "unexpected Claude version"
        );
        let status = check(&["--safe-mode", "--restricted", "auth", "status", "--json"])?;
        let current = seat(
            &serde_json::from_slice(&status).map_err(|_| anyhow::anyhow!("bad login status"))?,
        )?;
        ensure!(
            self.seat.as_ref().is_none_or(|s| s == &current),
            "Team account changed"
        );
        let plugins = check(&[
            "--safe-mode",
            "--restricted",
            "--settings",
            SETTINGS,
            "plugin",
            "list",
            "--json",
        ])?;
        let plugins: Value =
            serde_json::from_slice(&plugins).map_err(|_| anyhow::anyhow!("invalid plugin list"))?;
        // A mandatory security policy can remain active even in safe mode.
        // Never attempt to turn it off. This is a diagnostic run only.
        let managed = managed_policy(&plugins)?;
        if managed {
            let details = check(&[
                "--safe-mode",
                "--restricted",
                "--settings",
                SETTINGS,
                "plugin",
                "details",
                POLICY,
            ])?;
            let details = std::str::from_utf8(&details)?;
            for component in [
                "Skills (0)",
                "Agents (0)",
                "Hooks (0)",
                "MCP servers (0)",
                "LSP servers (0)",
            ] {
                ensure!(
                    details.lines().any(|line| line.trim() == component),
                    "managed policy inventory changed"
                );
            }
        }
        self.seat = Some(current);
        Ok((self.cli(cwd), managed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_unqualified_seats_and_identity_changes() {
        let ok = json!({"loggedIn":true,"apiProvider":"firstParty","authMethod":"claude.ai",
            "subscriptionType":"team","orgId":"fixture","email":"test@example.invalid"});
        let seat1 = seat(&ok).unwrap();
        for (key, value) in [
            ("loggedIn", json!(false)),
            ("apiProvider", json!("bedrock")),
            ("authMethod", json!("api_key")),
            ("subscriptionType", json!("max")),
            ("apiKeySource", json!("user")),
            ("extraUsageEnabled", json!(true)),
            ("orgId", json!("")),
        ] {
            let mut bad = ok.clone();
            bad[key] = value;
            assert!(seat(&bad).is_err());
        }
        let mut changed = ok;
        changed["orgId"] = json!("other");
        assert!(seat(&changed).unwrap() != seat1);
    }

    #[test]
    fn only_the_managed_security_policy_can_remain() {
        let policy = json!({"id":POLICY,"scope":"managed","enabled":true});
        assert!(managed_policy(&json!([policy])).unwrap());
        assert!(!managed_policy(&json!([{"enabled":false}])).unwrap());
        assert!(managed_policy(&json!([policy, policy])).is_err());
        assert!(managed_policy(&json!([{"id":POLICY,"scope":"user","enabled":true}])).is_err());
        assert!(managed_policy(&json!([{"id":"other","scope":"managed","enabled":true}])).is_err());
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
}
