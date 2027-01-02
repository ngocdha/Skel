//! Login, subscription-plan, and managed-plugin verification for Claude Code.
//!
//! Launches `claude` with locked-down `SETTINGS` (disabling hooks, auto-memory, fast mode,
//! fallback models, and built-in plugins), verifies that the signed-in account uses a Claude
//! subscription plan rather than an API key, fingerprints the seat without storing PII, and
//! checks usage-credit status before turns.

use std::env;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::io::Seek;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::Result;
use anyhow::ensure;
use serde_json::Value;

use crate::process;
use crate::protocol::VERSION;
use crate::protocol::unique_json;
use crate::session::Login;

pub const SETTINGS: &str = r#"{"disableAllHooks":true,"autoMemoryEnabled":false,"fallbackModel":[],"fastMode":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-flag@builtin":false,"cc-plugin-flag-gate@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}"#;

// Only the official CLI handles login. Keep these two identity fields in
// memory to catch account changes between steps. Never print auth output.
#[derive(PartialEq)]
struct Seat(String, String);

/// Why a login is not taken, for the person. It names nobody.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unfit {
    SignedOut,
    /// Not a plan of Claude's own login, or one with a key.
    WrongAccount,
    /// Paid usage is on for the seat.
    CreditsOn,
}

impl std::fmt::Display for Unfit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("expected first-party Claude login without key or extra usage")
    }
}

impl std::error::Error for Unfit {}

impl Unfit {
    /// Which it is, of a status that [`seat`] did not take.
    fn of(status: &Value) -> Self {
        let credits = &status["extraUsageEnabled"];
        if status["loggedIn"] != true || status.get("expired").is_some_and(|v| *v != false) {
            Self::SignedOut
        } else if status["apiProvider"] == "firstParty"
            && status["authMethod"] == "claude.ai"
            && has_plan(&status["subscriptionType"])
            && status["apiKeySource"].is_null()
            && !(credits.is_null() || *credits == false)
        {
            Self::CreditsOn
        } else {
            Self::WrongAccount
        }
    }
}

/// Whether Claude Code names a plan, whichever it is.
pub(crate) fn has_plan(subscription: &Value) -> bool {
    subscription
        .as_str()
        .is_some_and(|plan| !plan.trim().is_empty())
}

fn seat(status: &Value) -> Result<Seat> {
    ensure!(
        status["loggedIn"] == true
            && status["apiProvider"] == "firstParty"
            && status["authMethod"] == "claude.ai"
            && has_plan(&status["subscriptionType"])
            && status["apiKeySource"].is_null()
            && status.get("expired").is_none_or(|v| v == false)
            && (status["extraUsageEnabled"].is_null() || status["extraUsageEnabled"] == false),
        Unfit::of(status)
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

const POLICY: &str = "cc-plugin-sec-default@builtin";
/// What the person reads where Claude Code keeps its login in another place.
pub const OTHER_FOLDER: &str = "CLAUDE_CONFIG_DIR is set, but Skel uses only the login in Claude Code's usual folder, ~/.claude. Unset it, then try again";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Policy {
    NoPlugins,
    ManagedSecurity,
}

impl Policy {
    fn from_list(plugins: &Value) -> Result<Self> {
        let mut policy = Self::NoPlugins;
        for plugin in plugins
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("missing plugin list"))?
        {
            if plugin["enabled"] == false {
                continue;
            }
            ensure!(
                policy == Self::NoPlugins
                    && plugin["enabled"] == true
                    && plugin["id"] == POLICY
                    && plugin["scope"] == "managed",
                "unexpected plugin"
            );
            policy = Self::ManagedSecurity;
        }
        Ok(policy)
    }

    // The pinned CLI reports a display name in init. Require any additional
    // identity fields it supplies to agree with the authoritative plugin list.
    pub fn matches_init(self, plugins: &Value) -> bool {
        match (self, plugins.as_array().map(Vec::as_slice)) {
            (Self::NoPlugins, Some([])) => true,
            (Self::ManagedSecurity, Some([plugin])) => {
                matches!(
                    plugin["name"].as_str(),
                    Some("cc-plugin-sec-default" | POLICY)
                ) && plugin.get("id").is_none_or(|id| id == POLICY)
                    && plugin.get("scope").is_none_or(|scope| scope == "managed")
                    && plugin.get("enabled").is_none_or(|enabled| enabled == true)
            }
            _ => false,
        }
    }
}

// The pinned CLI emits human-readable section headings. A zero heading
// somewhere in the output is insufficient if another section contradicts it.
fn check_inventory(details: &str) -> Result<()> {
    const COMPONENTS: [&str; 5] = ["Skills", "Agents", "Hooks", "MCP servers", "LSP servers"];
    let mut expected = std::collections::HashSet::from(COMPONENTS);
    let mut in_inventory = false;
    let mut lines = details
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    while let Some(line) = lines.next() {
        if line == "Projected token cost" {
            ensure!(
                expected.is_empty()
                    && lines.next().is_some_and(|cost| cost.split_whitespace().eq([
                        "Always-on:",
                        "~0",
                        "tok",
                        "added",
                        "to",
                        "every",
                        "session"
                    ]))
                    && lines.next().is_none(),
                "unexpected managed policy cost or trailing inventory"
            );
            break;
        }
        // A display name may have a nonnumeric scope suffix such as "(managed)".
        if !in_inventory
            && !COMPONENTS.iter().any(|name| line.starts_with(name))
            && !line
                .split_once('(')
                .is_some_and(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()))
        {
            continue;
        }
        in_inventory = true;
        ensure!(
            line.strip_suffix(" (0)")
                .is_some_and(|name| expected.remove(name)),
            "unexpected managed policy inventory"
        );
    }
    ensure!(expected.is_empty(), "incomplete managed policy inventory");
    Ok(())
}

/// The pinned version is not where its installer puts it.
#[derive(Debug)]
pub struct Missing(pub PathBuf);

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Claude Code {VERSION} is not installed: could not find {}. Run `claude install {VERSION}`. \
             A newer version can stay beside it, but Claude Code may delete old versions when it updates",
            self.0.display()
        )
    }
}

impl std::error::Error for Missing {}

/// The pinned version under `home`. `~/.local/bin/claude` may already name a later one, which is
/// never run.
fn installed(home: &Path) -> Result<PathBuf> {
    let binary = home.join(".local/share/claude/versions").join(VERSION);
    let there = home.is_absolute() && binary.canonicalize().is_ok_and(|found| found.is_file());
    ensure!(there, Missing(binary));
    Ok(binary)
}

/// How long the person has for a sign-in in their browser.
#[cfg(unix)]
const SIGN_IN: std::time::Duration = std::time::Duration::from_secs(600);

/// What Claude Code says when a sign-out left something.
#[cfg(unix)]
const LEFT: [&str; 2] = ["may still work until", "may remain in"];

/// Waits for `cmd`, and kills it once `stop` is set or its time is over. `None` if it was stopped.
#[cfg(unix)]
fn ends(
    mut cmd: Command,
    stop: &AtomicBool,
    most: Duration,
) -> Result<Option<std::process::ExitStatus>> {
    let end = std::time::Instant::now() + most;
    let mut child = cmd.spawn()?;
    let late = loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            break false;
        }
        if std::time::Instant::now() > end {
            break true;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = child.kill();
    let _ = child.wait();
    ensure!(!late, TooLong);
    Ok(None)
}

/// A program did not end in the time it had.
#[derive(Debug)]
struct TooLong;

impl std::fmt::Display for TooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Claude Code took too long")
    }
}

impl std::error::Error for TooLong {}

/// Waits for a sign-in to end, and ends it once `stop` is set or its time is over.
#[cfg(unix)]
fn signed_in(cmd: Command, stop: &AtomicBool, most: Duration) -> Result<()> {
    match ends(cmd, stop, most) {
        Ok(Some(status)) => ensure!(
            status.success(),
            "Claude Code could not sign you in. To see why, run `claude auth login` in a terminal"
        ),
        Ok(None) => anyhow::bail!("The sign-in was cancelled"),
        Err(err) if err.is::<TooLong>() => {
            anyhow::bail!("The sign-in took longer than ten minutes. Try again")
        }
        Err(err) => return Err(err),
    }
    Ok(())
}

enum Source {
    Fixture(String),
    Installed(PathBuf),
    Loopback(PathBuf, u16),
}

pub struct Team {
    source: Source,
    seat: Option<Seat>,
    policy: Option<Policy>,
}

impl Team {
    pub fn new() -> Result<Self> {
        // The CLI starts with an environment of its own, so a provider's key or a proxy in this
        // one never reaches it. Neither would another place for its login.
        ensure!(env::var_os("CLAUDE_CONFIG_DIR").is_none(), OTHER_FOLDER);
        let home =
            PathBuf::from(env::var_os("HOME").ok_or_else(|| anyhow::anyhow!("missing home"))?);
        Ok(Self {
            source: Source::Installed(installed(&home)?),
            seat: None,
            policy: None,
        })
    }

    pub fn fixture(case: &str) -> Self {
        Self {
            source: Source::Fixture(case.to_owned()),
            seat: None,
            policy: None,
        }
    }

    /// The real CLI with a dummy key and a model server on this machine. Its HOME
    /// must hold no login. For fixture builds only.
    pub fn loopback(binary: PathBuf, port: u16) -> Self {
        Self {
            source: Source::Loopback(binary, port),
            seat: Some(Seat("fixture".into(), "fixture".into())),
            policy: Some(Policy::NoPlugins),
        }
    }

    /// For a one-way route fingerprint only. Never log or store these fields.
    pub fn identity(&self) -> Option<(&str, &str, Policy)> {
        let Seat(org, email) = self.seat.as_ref()?;
        Some((org, email, self.policy?))
    }

    pub fn live(&self) -> bool {
        matches!(self.source, Source::Installed(_))
    }

    fn cli(&self, cwd: &Path, step: usize) -> Command {
        let binary = match &self.source {
            Source::Fixture(case) => {
                let mut cmd = crate::python(
                    cwd,
                    concat!(
                        include_str!("fake.py"),
                        include_str!("fake_session.py"),
                        include_str!("fake_step.py")
                    ),
                );
                cmd.arg(case).arg(step.to_string()).arg(env::temp_dir());
                return cmd;
            }
            Source::Installed(binary) | Source::Loopback(binary, _) => binary,
        };
        let mut cmd = Command::new(binary);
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

    /// Runs Claude Code's own sign-in, which opens the person's browser and waits for it, until
    /// `stop`. Nothing that it prints is kept, since an address in it is a part of the login.
    #[cfg(unix)]
    pub fn sign_in(&self, stop: &AtomicBool) -> Result<()> {
        let mut cmd = self.cli(&env::temp_dir(), 0);
        // To find the browser on Linux.
        for key in [
            "BROWSER",
            "DBUS_SESSION_BUS_ADDRESS",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XAUTHORITY",
            "XDG_CURRENT_DESKTOP",
            "XDG_RUNTIME_DIR",
        ] {
            if let Some(own) = env::var_os(key) {
                cmd.env(key, own);
            }
        }
        cmd.args(["auth", "login", "--claudeai"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        signed_in(cmd, stop, SIGN_IN)
    }

    /// Runs Claude Code's own sign-out. The login is the one of the person's terminal too. Says what may
    /// be left, if Claude Code does. Nothing that it prints is repeated.
    #[cfg(unix)]
    pub fn sign_out(&self) -> Result<Option<&'static str>> {
        let most = Duration::from_secs(30);
        let stop = AtomicBool::new(false);
        let mut printed = tempfile::tempfile()?;
        let mut cmd = self.cli(&env::temp_dir(), 0);
        cmd.args(["auth", "logout"])
            .stdin(std::process::Stdio::null())
            .stdout(printed.try_clone()?)
            .stderr(printed.try_clone()?);
        let ended = ends(cmd, &stop, most);
        let (status, ..) = process::run_to_end(
            self.cli(&env::temp_dir(), 0).args([
                "--safe-mode",
                "--restricted",
                "auth",
                "status",
                "--json",
            ]),
            &[],
            &stop,
            Duration::from_secs(10),
        )?;
        // It can have done its work and still fail, so what counts is how it stands now.
        let out = unique_json(&status).is_ok_and(|status| status["loggedIn"] == false);
        ensure!(
            out,
            "Claude Code is still signed in. To see why, run `claude auth logout` in a terminal"
        );
        let mut said = String::new();
        printed.rewind()?;
        let _ = printed.take(64 << 10).read_to_string(&mut said);
        let whole = matches!(ended, Ok(Some(status)) if status.success())
            && !LEFT.iter().any(|own| said.contains(own));
        Ok((!whole).then_some(
            "You are signed out here, but Claude Code could not confirm that every login has ended. Check your active sessions on claude.ai, and the accounts of your MCP servers",
        ))
    }

    /// A checked command that serves a whole conversation from `project`. Its own
    /// tools are off, and Skel's file policy covers the ones it is given.
    pub fn session_command(
        &mut self,
        project: &Path,
        label: Option<&str>,
        step: usize,
        stop: &AtomicBool,
    ) -> Result<(Command, Policy, Login)> {
        let (policy, login) = if matches!(self.source, Source::Loopback(..)) {
            (Policy::NoPlugins, Login::Loopback)
        } else {
            let empty = tempfile::tempdir()?;
            let (_, policy) = self.checked_command(empty.path(), step, stop)?;
            ensure!(
                empty.path().read_dir()?.next().is_none(),
                "unexpected preflight write"
            );
            (policy, Login::Plan)
        };
        let mut cmd = self.cli(project, step);
        cmd.envs([
            // Skel's tools under their own names, all ready before the first request.
            ("CLAUDE_AGENT_SDK_MCP_NO_PREFIX", "1"),
            ("MCP_CONNECTION_NONBLOCKING", "0"),
            // A call waits for as long as Skel runs it.
            ("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", "0"),
            ("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", "0"),
            ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
            // Skel compacts, and its file policy decides what is read.
            ("DISABLE_COMPACT", "1"),
            ("CLAUDE_CODE_DISABLE_ATTACHMENTS", "1"),
            ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
            ("CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS", "1"),
            // None may move a request to something that costs credits. The 1M
            // context is left on: it is the window of both models.
            ("CLAUDE_CODE_DISABLE_FAST_MODE", "1"),
            ("CLAUDE_CODE_DISABLE_MODEL_ACCESS_FALLBACK", "1"),
            ("CLAUDE_CODE_DISABLE_REFUSAL_FALLBACK", "1"),
        ]);
        if let Some(label) = label {
            cmd.env("CLAUDE_CODE_ENTRYPOINT", label);
        }
        if let Source::Loopback(_, port) = &self.source {
            cmd.env("ANTHROPIC_API_KEY", "dummy")
                .env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}"));
        }
        Ok((cmd, policy, login))
    }

    pub fn checked_command(
        &mut self,
        cwd: &Path,
        step: usize,
        stop: &AtomicBool,
    ) -> Result<(Command, Policy)> {
        let check = |args: &[&str]| {
            process::run(
                self.cli(cwd, step).args(args),
                &[],
                stop,
                Duration::from_secs(10),
            )
            .map(|(bytes, _)| bytes)
        };
        let version = check(&["--version"])?;
        ensure!(
            version == format!("{VERSION} (Claude Code)\n").as_bytes(),
            "unexpected Claude version"
        );
        // Signed out, the CLI says so and fails. No other failure says anything of the login.
        let (status, _, success) = process::run_to_end(
            self.cli(cwd, step)
                .args(["--safe-mode", "--restricted", "auth", "status", "--json"]),
            &[],
            stop,
            Duration::from_secs(10),
        )?;
        let status = unique_json(&status);
        if !success {
            let out = status.is_ok_and(|status| status["loggedIn"] == false);
            ensure!(!out, Unfit::SignedOut);
            anyhow::bail!("subprocess failed");
        }
        let current = seat(&status.map_err(|_| anyhow::anyhow!("bad login status"))?)?;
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
            unique_json(&plugins).map_err(|_| anyhow::anyhow!("invalid plugin list"))?;
        let policy = Policy::from_list(&plugins)?;
        ensure!(
            self.policy.is_none_or(|previous| previous == policy),
            "plugin policy changed"
        );
        if policy == Policy::ManagedSecurity {
            let details = check(&[
                "--safe-mode",
                "--restricted",
                "--settings",
                SETTINGS,
                "plugin",
                "details",
                POLICY,
            ])?;
            check_inventory(std::str::from_utf8(&details)?)?;
        }
        self.policy = Some(policy);
        self.seat = Some(current);
        Ok((self.cli(cwd, step), policy))
    }
}

pub fn configure(cmd: &mut Command, prompt: &str, effort: &str) {
    cmd.args([
        "--safe-mode",
        "--restricted",
        "--print",
        "--verbose",
        "--output-format",
        "stream-json",
        "--model",
        crate::protocol::MODEL,
        "--effort",
        effort,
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
        SETTINGS,
        "--system-prompt",
        prompt,
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[cfg(unix)]
    #[test]
    fn a_sign_in_ends_with_its_program_or_when_it_is_given_up() {
        use std::time::Duration;
        let run = |script: &str, stop: bool, most: u64| {
            let mut cmd = Command::new("/bin/sh");
            cmd.args(["-c", script]);
            let most = Duration::from_millis(most);
            let done = signed_in(cmd, &AtomicBool::new(stop), most);
            done.map_err(|err| err.to_string())
        };
        assert_eq!(run("exit 0", false, 9000), Ok(()));
        let failed = run("exit 1", false, 9000);
        let why =
            "Claude Code could not sign you in. To see why, run `claude auth login` in a terminal";
        assert_eq!(failed, Err(why.into()));
        let given_up = run("exec sleep 60", true, 9000);
        assert_eq!(given_up, Err("The sign-in was cancelled".into()));
        let late = run("exec sleep 60", false, 200);
        let why = "The sign-in took longer than ten minutes. Try again";
        assert_eq!(late, Err(why.into()));
    }

    #[test]
    fn only_the_pinned_version_is_run_and_a_missing_one_is_named() {
        let home = tempfile::tempdir().unwrap();
        let versions = home.path().join(".local/share/claude/versions");
        std::fs::create_dir_all(&versions).unwrap();
        // Another version in its place is not taken for it.
        std::fs::write(versions.join("9.9.9"), "").unwrap();
        let own = versions.join(VERSION);
        let said = installed(home.path()).unwrap_err().to_string();
        assert!(said.contains(&own.display().to_string()), "{said}");
        assert!(said.contains(VERSION), "{said}");
        std::fs::write(&own, "").unwrap();
        assert_eq!(installed(home.path()).unwrap(), own);
        assert!(installed(Path::new("relative")).is_err());
    }

    #[test]
    fn rejects_unqualified_seats_and_identity_changes() {
        let ok = json!({"loggedIn":true,"apiProvider":"firstParty","authMethod":"claude.ai",
            "subscriptionType":"team","orgId":"fixture","email":"test@example.invalid"});
        let seat1 = seat(&ok).unwrap();
        for plan in ["pro", "max", "enterprise"] {
            let mut other = ok.clone();
            other["subscriptionType"] = json!(plan);
            assert!(seat(&other).unwrap() == seat1, "{plan}");
        }
        for (key, value) in [
            ("loggedIn", json!(false)),
            ("apiProvider", json!("bedrock")),
            ("authMethod", json!("api_key")),
            ("subscriptionType", json!(null)),
            ("apiKeySource", json!("user")),
            ("extraUsageEnabled", json!(true)),
            ("orgId", json!("")),
        ] {
            let mut bad = ok.clone();
            bad[key] = value;
            assert!(seat(&bad).is_err());
        }
        let unfit = |key: &str, value: Value| {
            let mut bad = ok.clone();
            bad[key] = value;
            let error = seat(&bad).err().unwrap();
            // As a start wraps it.
            let error = error.context("preflight failed");
            *error.downcast_ref::<Unfit>().unwrap()
        };
        for (key, value, why) in [
            ("loggedIn", json!(false), Unfit::SignedOut),
            ("loggedIn", json!(null), Unfit::SignedOut),
            ("expired", json!(true), Unfit::SignedOut),
            ("expired", json!("yes"), Unfit::SignedOut),
            ("apiProvider", json!("bedrock"), Unfit::WrongAccount),
            ("authMethod", json!("api_key"), Unfit::WrongAccount),
            ("subscriptionType", json!(null), Unfit::WrongAccount),
            ("apiKeySource", json!("user"), Unfit::WrongAccount),
            ("extraUsageEnabled", json!(true), Unfit::CreditsOn),
            ("extraUsageEnabled", json!("unknown"), Unfit::CreditsOn),
        ] {
            assert_eq!(unfit(key, value.clone()), why, "{key} {value}");
        }
        // Credits of an account without a plan are not the first thing to say.
        let mut both = ok.clone();
        both["subscriptionType"] = json!(null);
        both["extraUsageEnabled"] = json!(true);
        assert_eq!(Unfit::of(&both), Unfit::WrongAccount);
        let mut changed = ok;
        changed["orgId"] = json!("other");
        assert!(seat(&changed).unwrap() != seat1);
    }

    #[test]
    fn inventory_requires_each_empty_section_exactly_once() {
        let sections = [
            "Skills (0)",
            "Agents (0)",
            "Hooks (0)",
            "MCP servers (0)",
            "LSP servers (0)",
        ];
        let inventory = sections.join("\n");
        let footer = "Projected token cost\n  Always-on:   ~0 tok   added to every session";
        let full = format!("Component inventory\n{inventory}\n\n{footer}");
        check_inventory(&full).unwrap();
        assert!(check_inventory(&full.replace("~0", "~1")).is_err());
        assert!(check_inventory(&format!("{full}\nHooks (1)")).is_err());
        assert!(check_inventory(&format!("{POLICY} (managed)\n{inventory}")).is_ok());
        for section in sections {
            assert!(check_inventory(&inventory.replace(section, "")).is_err());
            assert!(
                check_inventory(&inventory.replace(section, &section.replace('0', "1"))).is_err()
            );
            assert!(check_inventory(&format!("{section}\n{inventory}")).is_err());
        }
        for extra in ["Hooks: 1", "Commands (1)", "Hooks (unknown)"] {
            assert!(check_inventory(&format!("{extra}\n{inventory}")).is_err());
        }
    }

    #[test]
    fn only_the_managed_security_policy_can_remain() {
        let policy = json!({"id":POLICY,"scope":"managed","enabled":true});
        assert_eq!(
            Policy::from_list(&json!([policy])).unwrap(),
            Policy::ManagedSecurity
        );
        assert_eq!(
            Policy::from_list(&json!([{"enabled":false}])).unwrap(),
            Policy::NoPlugins
        );
        assert!(Policy::from_list(&json!([policy, policy])).is_err());
        assert!(Policy::from_list(&json!([{"id":POLICY,"scope":"user","enabled":true}])).is_err());
        assert!(
            Policy::from_list(&json!([{"id":"other","scope":"managed","enabled":true}])).is_err()
        );
    }
}
