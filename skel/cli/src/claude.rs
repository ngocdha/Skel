//! Claude Code supplies the model only. Skel owns the loop, the history and all tools.
use anyhow::Context;
use anyhow::ensure;
use codex_claude_code::protocol;
use codex_claude_code::session::ALONE;
use codex_claude_code::session::BILLING;
use codex_claude_code::session::CREDITS;
use codex_claude_code::session::Limit;
use codex_claude_code::session::OVERLOADED;
use codex_claude_code::session::PLAN;
use codex_claude_code::session::Piece;
use codex_claude_code::session::Request;
use codex_claude_code::session::Session;
use codex_claude_code::session::TOO_LONG;
use codex_claude_code::session::UNREAD;
use codex_claude_code::session::WRONG;
use codex_claude_code::team::Missing;
use codex_claude_code::team::OTHER_FOLDER;
use codex_claude_code::team::Team;
use codex_claude_code::team::Unfit;
use codex_extension_api::ModelProposal;
use codex_extension_api::ModelProposalCall;
use codex_extension_api::ModelProposalError;
use codex_extension_api::ModelProposalEvent;
use codex_extension_api::ModelProposalStream;
use codex_extension_api::ModelRequestContributor;
use codex_extension_api::ModelRequestInput;
use codex_extension_api::ModelResponseInterceptor;
use codex_protocol::protocol::RateLimitSnapshot;
use codex_protocol::protocol::RateLimitWindow;
use codex_protocol::protocol::SessionRoute;
use codex_protocol::protocol::TokenUsage;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
#[cfg(unix)]
use skel_events::window::Standing;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

use crate::route::CLAUDE_CODE;

/// Part of what a saved session is tied to, from when every session ran at this
/// effort. A session may change its effort, so the mark stays as it was.
const EFFORT: &str = "medium";
/// The name Claude Code reports to Anthropic for Skel's requests. `off` leaves
/// Claude Code's own name for print mode. Naming another program is not offered.
const LABEL: &str = "SKEL_CLAUDE_LABEL";

struct Seat {
    team: Team,
    project: PathBuf,
    label: Option<&'static str>,
    started: usize,
    live: Option<Session>,
    /// A step ended over credits or billing.
    wary: bool,
}

pub struct Adapter(Arc<Mutex<Seat>>);

impl std::fmt::Debug for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClaudeCode")
    }
}

fn label(value: Option<&str>) -> anyhow::Result<Option<&'static str>> {
    match value {
        None | Some("skel") => Ok(Some("skel")),
        Some("off") => Ok(None),
        Some(_) => anyhow::bail!("{LABEL} must be skel or off"),
    }
}

#[cfg(not(feature = "claude-fixtures"))]
fn team() -> anyhow::Result<Team> {
    ensure!(
        std::env::var_os("SKEL_FIXTURE_CASE").is_none(),
        "offline tests need a build with --features claude-fixtures"
    );
    Team::new()
}

#[cfg(feature = "claude-fixtures")]
fn team() -> anyhow::Result<Team> {
    // The real CLI, against a model server that the test runs on this machine.
    if let Some(cli) = std::env::var_os("SKEL_FIXTURE_CLI") {
        let port = std::env::var("SKEL_FIXTURE_PORT")?.parse()?;
        return Ok(Team::loopback(cli.into(), port));
    }
    let case =
        std::env::var("SKEL_FIXTURE_CASE").context("this build is only for offline tests")?;
    Ok(Team::fixture(&format!("skel_{case}")))
}

impl Adapter {
    pub fn open(route: &mut SessionRoute, project: &Path) -> anyhow::Result<Self> {
        let label = label(std::env::var(LABEL).ok().as_deref())?;
        let mut team = team()?;
        team.session_command(project, label, 0, &AtomicBool::new(false))
            .map_err(|error| anyhow::anyhow!(explain(&error)))?;
        let (org, email, policy) = team.identity().context("missing Claude identity")?;
        let digest = Sha256::digest(serde_json::to_vec(&(
            org,
            email,
            format!("{policy:?}"),
            EFFORT,
        ))?);
        route.wire_api = "claude_code_session".into();
        if let Some(policy) = &mut route.policy {
            let version = protocol::VERSION.to_string();
            policy.parts.insert(CLAUDE_CODE.into(), version);
        }
        let source = if team.live() { "claude.ai" } else { "fixture" };
        route.credential_source = format!("{source}:team:included:{digest:x}");
        Ok(Self(Arc::new(Mutex::new(Seat {
            team,
            project: project.to_path_buf(),
            label,
            started: 0,
            live: None,
            wary: false,
        }))))
    }
}

/// How to sign in, which only the person does.
const LOGIN: &str = "claude auth login";
const CREDITS_ON: &str = "Claude Code says that usage credits are on for this account. Nothing was sent. Turn them off on claude.ai under Settings > Usage, or on a Team or Enterprise plan under Organization settings > Usage. It can take a while until Claude Code notices";
const NO_PLAN: &str = "Claude Code is no longer signed in to a Claude plan. Nothing was sent. Run `claude auth login` to sign in again";
const REJECTED: &str = "Anthropic rejected Claude Code's login, or does not allow this request. Run `claude auth login` to sign in again";

/// The checks that a session begins with, for someone who has none yet. No model is asked. Whether
/// usage credits are off is only known for sure once a session asks, right before its first
/// message.
#[cfg(unix)]
pub fn standing(stop: &AtomicBool) -> Standing {
    let checked = team().and_then(|mut team| {
        let folder = std::env::temp_dir();
        team.session_command(&folder, None, 0, stop).map(drop)
    });
    match checked {
        Ok(()) => Standing::Ready { labels: vec![] },
        Err(err) => unfit(&err),
    }
}

/// Has Claude Code sign the person in with their browser, until `stop`. The login is Claude Code's
/// own, and Skel reads nothing of it.
#[cfg(unix)]
pub fn sign_in(stop: &AtomicBool) -> anyhow::Result<()> {
    team()?.sign_in(stop)
}

/// Has Claude Code sign the person out, everywhere on this machine.
#[cfg(unix)]
pub fn sign_out() -> anyhow::Result<Option<&'static str>> {
    team()?.sign_out()
}

#[cfg(unix)]
fn unfit(err: &anyhow::Error) -> Standing {
    let login = LOGIN.to_string();
    if err.is::<Missing>() {
        return Standing::NotInstalled {
            why: format!(
                "Skel works only with Claude Code {}, and could not find it. A newer version can stay \
                 beside it, but Claude Code may delete old versions when it updates. If you do \
                 not have Claude Code at all, install that first",
                protocol::VERSION
            ),
            command: format!("claude install {}", protocol::VERSION),
        };
    }
    match err.downcast_ref::<Unfit>() {
        Some(Unfit::SignedOut) => Standing::SignedOut { login },
        Some(Unfit::WrongAccount) => Standing::WrongAccount {
            why: "Claude Code is signed in without a Claude plan, or it uses an API key".into(),
            login,
        },
        Some(Unfit::CreditsOn) => Standing::CreditsOn {
            why: CREDITS_ON.into(),
        },
        None => Standing::Unknown { why: explain(err) },
    }
}

/// What a failure that a session told says of the account.
#[cfg(unix)]
pub fn told(text: &str) -> Option<Standing> {
    let (login, why) = (LOGIN.to_string(), text.to_string());
    match text {
        CREDITS_ON => Some(Standing::CreditsOn { why }),
        NO_PLAN => Some(Standing::WrongAccount { why, login }),
        REJECTED => Some(Standing::SignedOut { login }),
        _ => None,
    }
}

fn usage(value: &Value) -> Option<TokenUsage> {
    let cached_input_tokens = value["cache_read_input_tokens"].as_i64()?;
    let cache_write_input_tokens = value["cache_creation_input_tokens"].as_i64()?;
    let input_tokens = value["input_tokens"]
        .as_i64()?
        .checked_add(cached_input_tokens)?
        .checked_add(cache_write_input_tokens)?;
    let output_tokens = value["output_tokens"].as_i64()?;
    Some(TokenUsage {
        input_tokens,
        cached_input_tokens,
        cache_write_input_tokens,
        output_tokens,
        total_tokens: input_tokens.checked_add(output_tokens)?,
        ..Default::default()
    })
}

/// How much of the plan is used, by what Claude Code said as it checked the credits.
fn limits(own: &Value) -> Option<RateLimitSnapshot> {
    let window = |name: &str, minutes| {
        let resets = own[name]["resets_at"].as_str();
        let resets = resets.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        Some(RateLimitWindow {
            used_percent: own[name]["utilization"].as_f64()?,
            window_minutes: Some(minutes),
            resets_at: resets.map(|at| at.timestamp()),
        })
    };
    let (primary, secondary) = (window("five_hour", 300), window("seven_day", 10_080));
    (primary.is_some() || secondary.is_some()).then_some(RateLimitSnapshot {
        limit_id: None,
        limit_name: None,
        normal_model_slug: None,
        primary,
        secondary,
        credits: None,
        individual_limit: None,
        spend_control_reached: None,
        plan_type: None,
        rate_limit_reached_type: None,
    })
}

impl Seat {
    fn step(
        &mut self,
        input: &[u8],
        stop: &AtomicBool,
        on_piece: &mut dyn FnMut(Piece),
    ) -> anyhow::Result<ModelProposal> {
        let result = self.try_step(input, stop, on_piece);
        if let Err(error) = &result {
            self.wary |= [CREDITS, BILLING].contains(&error.to_string().as_str());
        }
        result
    }

    fn try_step(
        &mut self,
        input: &[u8],
        stop: &AtomicBool,
        on_piece: &mut dyn FnMut(Piece),
    ) -> anyhow::Result<ModelProposal> {
        let request = Request::parse(input)?;
        // A rollback, a compaction or a stop leaves the process with a
        // conversation that is no longer Skel's. Skel's history is the one that counts.
        // Another effort needs another process too.
        let mut live = match self.live.take().filter(|live| live.continues(&request)) {
            Some(live) => live,
            None => {
                self.started += 1;
                let (cmd, policy, login) =
                    self.team
                        .session_command(&self.project, self.label, self.started, stop)?;
                Session::open(cmd, &request, policy, login, self.wary, stop)?
            }
        };
        let step = live.step(&request, stop, &check, on_piece)?;
        ensure!(!stop.load(Ordering::SeqCst), "interrupted");
        // Kept only after a clean step. Dropping it ends the process.
        self.live = Some(live);
        Ok(ModelProposal {
            text: step.text,
            calls: step
                .calls
                .into_iter()
                .map(|call| ModelProposalCall {
                    id: call.id,
                    name: call.name,
                    arguments: call.arguments,
                })
                .collect(),
            usage: usage(&step.usage),
            rate_limits: limits(&step.limits),
        })
    }
}

/// Core runs no patch that does not parse. Told while its call is still open,
/// Claude can send another.
pub(crate) fn check(name: &str, arguments: &Value) -> Result<(), String> {
    if name != "apply_patch" {
        return Ok(());
    }
    let patch = arguments["patch"].as_str().unwrap_or_default();
    codex_apply_patch::parse_patch(patch)
        .map(drop)
        .map_err(|error| error.to_string())
}

/// The plan's limit is used up, and with credits off that ends the turn. Says
/// which window, and how long until it starts again when that is known.
fn limit_reached(limit: &Limit, now: u64) -> String {
    let window = match limit.window.as_deref() {
        Some("five_hour") => "five-hour ",
        Some("seven_day") => "seven-day ",
        Some("seven_day_opus") => "seven-day Opus ",
        Some("seven_day_sonnet") => "seven-day Sonnet ",
        _ => "",
    };
    let minutes = limit
        .resets_at
        .and_then(|at| at.checked_sub(now))
        .map(|seconds| seconds.div_ceil(60))
        .filter(|minutes| (1..=30 * 24 * 60).contains(minutes));
    let wait = match minutes {
        Some(minutes) if minutes < 60 => format!(" It resets in {minutes} min."),
        Some(minutes) if minutes % 60 == 0 => format!(" It resets in {} h.", minutes / 60),
        Some(minutes) => format!(" It resets in {} h {} min.", minutes / 60, minutes % 60),
        None => String::new(),
    };
    format!(
        "Claude's {window}usage limit is reached, so Anthropic refused the request.{wait} Continue after the reset"
    )
}

/// Why a step or a start failed, for the person. The reasons are fixed words from
/// the adapter, and none holds anything that Claude Code or the account sent.
fn explain(error: &anyhow::Error) -> String {
    let version = protocol::VERSION;
    if let Some(limit) = error.downcast_ref::<Limit>() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        return limit_reached(limit, now.map_or(0, |now| now.as_secs()));
    }
    if let Some(missing) = error.downcast_ref::<Missing>() {
        return missing.to_string();
    }
    if let Some(unfit) = error.downcast_ref::<Unfit>() {
        return match unfit {
            Unfit::SignedOut => "Claude Code is signed out. Run `claude auth login` to sign in",
            Unfit::WrongAccount => {
                "Claude Code is signed in without a Claude plan, or it uses an API key. Check `claude auth status`, and sign in to your plan with `claude auth login`"
            }
            Unfit::CreditsOn => CREDITS_ON,
        }
        .to_owned();
    }
    let reason = error.to_string();
    match reason.as_str() {
        BILLING => {
            "Skel could not confirm that your Claude plan paid for the last request, so it ran nothing from the answer. Usage credits may have been charged. Before you continue, check in your Claude account that they are off"
        }
        CREDITS => CREDITS_ON,
        UNREAD => {
            "Claude Code could not read your account's usage page, or the page has a value that Skel does not know. Nothing was sent. After a billing problem, or with such a value, Skel waits until the page says that usage credits are off. Run `claude` and type /usage, then try again"
        }
        PLAN => NO_PLAN,
        ALONE => {
            "Claude called a tool that does not exist, or sent arguments that are not JSON. Claude Code answered it by itself and sent another request before Skel could check what paid, so Skel stopped the turn. Try again"
        }
        OVERLOADED => {
            "The Claude API is overloaded or had an error, so there is no answer. Try again in a moment"
        }
        TOO_LONG => {
            "The conversation is too long for the model. Run /compact, then try again"
        }
        WRONG => {
            "Claude sent tool calls with wrong arguments three times in a row, so Skel stopped the turn. Try again, or tell Claude what the call should be"
        }
        "Team account changed" => {
            "This session started with another Claude account. Sign in to that one again with `claude auth login`, or start a new session"
        }
        "login rejected" => REJECTED,
        "expected first-party Claude login without key or extra usage"
        | "missing account identity"
        | "unexpected key source" => {
            "Claude Code has to be signed in to a Claude plan, with usage credits off and without an API key. Check `claude auth status`"
        }
        OTHER_FOLDER => OTHER_FOLDER,
        "timed out" => {
            "Claude Code did not respond in time, or did not say what paid for its answer. Nothing from that answer was run. Try again"
        }
        "interrupted" => "Claude Code was stopped",
        "answer cut off or refused" => {
            "Claude's answer was cut off, or Claude refused to answer. Try again, or ask in another way"
        }
        "empty answer" => "Claude sent an empty answer. Try again",
        "Claude Code stopped" => {
            "Claude Code ended unexpectedly, or sent data that was cut off or too large. Try again"
        }
        "identity mismatch" | "unexpected Claude version" => {
            return format!(
                "Claude Code is not version {version}, or another model answered than the one you chose. Run `claude install {version}`, and check the model in the profile"
            );
        }
        "independent activity" | "unexpected compaction" => {
            "Claude Code retried, compacted or started work of its own, which only Skel may do. Skel stopped the turn. Try again"
        }
        "unexpected capabilities"
        | "plugin preflight mismatch"
        | "plugin policy changed"
        | "unexpected plugin"
        | "unexpected managed policy inventory"
        | "incomplete managed policy inventory"
        | "unexpected managed policy cost or trailing inventory" => {
            "Claude Code has a plugin, tool or server that Skel does not allow. Check `claude plugin list`, and your organization's managed settings"
        }
        "repeated call" | "too many calls" | "output limit" => {
            "Claude's answer repeated a tool call or was too large, so Skel stopped the turn. Try again"
        }
        _ => {
            return format!(
                "Claude Code failed one of Skel's checks: {reason}. Check the model in the profile, the login with `claude auth status`, and that Claude Code {version} is still installed"
            );
        }
    }
    .to_owned()
}

// Dropping a spawn_blocking handle does not cancel the OS process.
pub(crate) struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

type Events = mpsc::UnboundedSender<Result<ModelProposalEvent, ModelProposalError>>;

impl Cancel {
    /// Runs `step` on a thread of its own. It is told to stop once nobody reads the stream.
    pub(crate) fn stream(
        step: impl FnOnce(&AtomicBool, &Events) -> Result<ModelProposal, ModelProposalError>
        + Send
        + 'static,
    ) -> ModelProposalStream {
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Self(Arc::clone(&stop));
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::task::spawn_blocking(move || {
            let done = step(&stop, &tx);
            let _ = tx.send(done.map(ModelProposalEvent::Done));
        });
        Box::pin(futures::stream::unfold(
            (rx, cancel),
            |(mut rx, cancel)| async move { Some((rx.recv().await?, (rx, cancel))) },
        ))
    }
}

impl ModelRequestContributor for Adapter {
    fn request(&self, _: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>> {
        None
    }

    fn proposal(&self, input: &[u8]) -> Option<ModelProposalStream> {
        let input = input.to_vec();
        let seat = Arc::clone(&self.0);
        Some(Cancel::stream(move |stop, tx| match seat.lock() {
            Ok(mut seat) => seat
                .step(&input, stop, &mut |piece| {
                    let _ = tx.send(Ok(match piece {
                        Piece::Thought(text) => ModelProposalEvent::Thought(text.to_owned()),
                        Piece::Text(text) => ModelProposalEvent::Text(text.to_owned()),
                    }));
                })
                .map_err(|error| match error.to_string().as_str() {
                    TOO_LONG => ModelProposalError::TooLong,
                    _ => ModelProposalError::Failed(explain(&error)),
                }),
            Err(_) => Err(ModelProposalError::Failed(
                "The connection to Claude Code failed. Leave and resume the session".into(),
            )),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plans_limits_are_read_where_they_are_told() {
        let own = serde_json::json!({
            "five_hour": {"utilization": 18.6, "resets_at": "2026-12-30T10:00:00.5+00:00"},
            "seven_day": {"utilization": 7},
        });
        let told = limits(&own).unwrap();
        let first = told.primary.unwrap();
        assert_eq!(
            (first.used_percent, first.window_minutes),
            (18.6, Some(300))
        );
        assert_eq!(first.resets_at, Some(1_798_624_800));
        let week = told.secondary.unwrap();
        assert_eq!((week.used_percent, week.resets_at), (7.0, None));
        // The page often is not there.
        assert!(limits(&Value::Null).is_none());
        assert!(limits(&serde_json::json!({"five_hour": null, "seven_day": {}})).is_none());
    }

    #[test]
    fn the_label_names_skel_or_nothing() {
        assert_eq!(label(None).unwrap(), Some("skel"));
        assert_eq!(label(Some("skel")).unwrap(), Some("skel"));
        assert_eq!(label(Some("off")).unwrap(), None);
        for other in ["", "cli", "t3-code", "claude-vscode", "Skel"] {
            assert!(label(Some(other)).is_err(), "{other}");
        }
    }

    #[test]
    fn a_patch_that_does_not_parse_is_refused_with_the_reason() {
        let good = "*** Begin Patch\n*** Update File: a\n@@\n-x\n+y\n*** End Patch\n";
        assert_eq!(
            check("apply_patch", &serde_json::json!({"patch": good})),
            Ok(())
        );
        assert_eq!(check("read", &serde_json::json!({"path": "a"})), Ok(()));
        let wrong = check(
            "apply_patch",
            &serde_json::json!({"patch": "--- a\n+++ b\n"}),
        );
        assert!(wrong.unwrap_err().contains("*** Begin Patch"));
    }

    #[test]
    fn a_reached_limit_says_which_one_and_how_long_it_lasts() {
        let limit = |window: Option<&str>, resets_at| Limit {
            window: window.map(str::to_owned),
            resets_at,
        };
        let said = |limit: Limit| limit_reached(&limit, 1_000_000);
        assert_eq!(
            said(limit(Some("five_hour"), Some(1_000_000 + 2 * 3600 + 61))),
            "Claude's five-hour usage limit is reached, so Anthropic refused the request. It resets in 2 h 2 min. Continue after the reset"
        );
        assert!(said(limit(Some("seven_day"), Some(1_000_000 + 7200))).contains("in 2 h."));
        assert!(said(limit(Some("seven_day_opus"), Some(1_000_030))).contains("in 1 min."));
        // A window Skel does not know, and a time that is past, missing or absurd.
        for resets_at in [
            None,
            Some(999_999),
            Some(1_000_000),
            Some(1_000_000 + 40 * 86400),
        ] {
            assert_eq!(
                said(limit(Some("other"), resets_at)),
                "Claude's usage limit is reached, so Anthropic refused the request. Continue after the reset"
            );
        }
        let error = anyhow::Error::new(limit(None, None));
        assert!(explain(&error).starts_with("Claude's usage limit is reached"));
    }

    #[test]
    fn a_failure_says_what_to_do_about_it() {
        let told = |reason: &'static str| explain(&anyhow::anyhow!(reason));
        for nothing in [CREDITS, UNREAD, PLAN] {
            assert!(told(nothing).contains("Nothing was sent"), "{nothing}");
        }
        assert!(told(CREDITS).contains("are on") && told(UNREAD).contains("could not read"));
        assert!(told(BILLING).contains("may have been charged"));
        assert!(told(ALONE).contains("does not exist"));
        assert!(told(WRONG).contains("three times"));
        assert!(told("identity mismatch").contains(protocol::VERSION));
        let missing = Missing("/h/versions/2".into());
        assert!(explain(&missing.into()).contains("could not find /h/versions/2"));
        assert!(told("independent activity").contains("of its own"));
        assert!(told("Claude Code stopped").contains("ended"));
        assert!(told(OVERLOADED).contains("in a moment"));
        assert!(told(TOO_LONG).contains("/compact"));
        assert_eq!(
            told("bad event"),
            format!(
                "Claude Code failed one of Skel's checks: bad event. Check the model in the profile, the login with `claude auth status`, and that Claude Code {} is still installed",
                protocol::VERSION
            )
        );
        // What a start says of the account, which a session would not get as far as asking about.
        let unfit = |why: Unfit| explain(&why.into());
        assert!(unfit(Unfit::SignedOut).contains("claude auth login"));
        assert!(unfit(Unfit::WrongAccount).contains("without a Claude plan"));
        assert_eq!(unfit(Unfit::CreditsOn), CREDITS_ON);
    }

    #[cfg(unix)]
    #[test]
    fn what_a_session_says_of_the_account_is_told_apart() {
        let of = |reason: &'static str| told(&explain(&anyhow::anyhow!(reason)));
        assert!(matches!(of(CREDITS), Some(Standing::CreditsOn { .. })));
        assert!(matches!(of(PLAN), Some(Standing::WrongAccount { .. })));
        assert!(matches!(
            of("login rejected"),
            Some(Standing::SignedOut { .. })
        ));
        for other in [UNREAD, BILLING, OVERLOADED, "timed out"] {
            assert_eq!(of(other), None, "{other}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_check_says_what_is_wrong_and_names_nobody() {
        let of = |why: Unfit| unfit(&anyhow::Error::new(why).context("preflight failed"));
        assert_eq!(
            of(Unfit::SignedOut),
            Standing::SignedOut {
                login: "claude auth login".into()
            }
        );
        assert!(matches!(
            of(Unfit::WrongAccount),
            Standing::WrongAccount { .. }
        ));
        assert!(matches!(of(Unfit::CreditsOn), Standing::CreditsOn { .. }));
        // What is not known is not taken for ready.
        let other = unfit(&anyhow::anyhow!("subprocess failed"));
        assert!(matches!(other, Standing::Unknown { .. }));
    }
}
