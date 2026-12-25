//! Claude Code supplies the model only. Skel owns the loop, the history and all tools.
use anyhow::Context;
use anyhow::ensure;
use codex_claude_code::protocol;
use codex_claude_code::session::BILLING;
use codex_claude_code::session::CREDITS;
use codex_claude_code::session::Request;
use codex_claude_code::session::Session;
use codex_claude_code::team::Team;
use codex_extension_api::ModelProposal;
use codex_extension_api::ModelProposalCall;
use codex_extension_api::ModelProposalEvent;
use codex_extension_api::ModelProposalStream;
use codex_extension_api::ModelRequestContributor;
use codex_extension_api::ModelRequestInput;
use codex_extension_api::ModelResponseInterceptor;
use codex_protocol::protocol::SessionRoute;
use codex_protocol::protocol::TokenUsage;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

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
        "use a fixture build for offline tests"
    );
    Team::new()
}

#[cfg(feature = "claude-fixtures")]
fn team() -> anyhow::Result<Team> {
    Team::check_environment()?;
    // The real CLI, against a model server that the test runs on this machine.
    if let Some(cli) = std::env::var_os("SKEL_FIXTURE_CLI") {
        let port = std::env::var("SKEL_FIXTURE_PORT")?.parse()?;
        return Ok(Team::loopback(cli.into(), port));
    }
    let case = std::env::var("SKEL_FIXTURE_CASE").context("offline Claude fixture build")?;
    Ok(Team::fixture(&format!("skel_{case}")))
}

impl Adapter {
    pub fn open(route: &mut SessionRoute, project: &Path) -> anyhow::Result<Self> {
        let label = label(std::env::var(LABEL).ok().as_deref())?;
        let mut team = team()?;
        team.session_command(project, label, 0, &AtomicBool::new(false))
            .context("Claude Code Team preflight failed. Check login and included usage")?;
        let (org, email, policy) = team.identity().context("missing Claude identity")?;
        let digest = Sha256::digest(serde_json::to_vec(&(
            org,
            email,
            format!("{policy:?}"),
            EFFORT,
        ))?);
        route.wire_api = "claude_code_session".into();
        route.base_url = format!("claude-code://team/{}", protocol::VERSION);
        let source = if team.live() { "claude.ai" } else { "fixture" };
        route.credential_source = format!("{source}:team:included:{digest:x}");
        Ok(Self(Arc::new(Mutex::new(Seat {
            team,
            project: project.to_path_buf(),
            label,
            started: 0,
            live: None,
        }))))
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

impl Seat {
    fn step(
        &mut self,
        input: &[u8],
        stop: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
    ) -> anyhow::Result<ModelProposal> {
        let request = Request::parse(input)?;
        // A rollback, a compaction or a stop leaves the process with a
        // conversation that is no longer Skel's. Skel's history is the one that counts.
        let mut live = match self.live.take().filter(|live| live.continues(&request)) {
            Some(live) => live,
            None => {
                self.started += 1;
                let (cmd, policy, login) =
                    self.team
                        .session_command(&self.project, self.label, self.started, stop)?;
                Session::open(cmd, &request, EFFORT, policy, login, stop)?
            }
        };
        let step = live.step(&request, stop, on_text)?;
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
        })
    }
}

fn explain(error: &anyhow::Error) -> &'static str {
    match error.to_string().as_str() {
        BILLING => {
            "Claude Code quota or billing check failed. Verify included usage before resuming"
        }
        CREDITS => {
            "Claude Code usage credits are on, or could not be checked. Nothing was sent. Turn them off for this seat"
        }
        "Team account changed" => "Claude Code account changed",
        "login rejected" => "Claude Code login was rejected. Run `claude auth login`",
        "timed out" => "Claude Code timed out",
        "answer cut off or refused" => "Claude Code's answer was cut off or refused",
        _ => {
            "Claude Code check failed. Verify Team login, policy and response format before resuming"
        }
    }
}

// Dropping a spawn_blocking handle does not cancel the OS process.
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl ModelRequestContributor for Adapter {
    fn request(&self, _: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>> {
        None
    }

    fn proposal(&self, input: &[u8]) -> Option<ModelProposalStream> {
        let input = input.to_vec();
        let seat = Arc::clone(&self.0);
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = Cancel(Arc::clone(&stop));
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::task::spawn_blocking(move || {
            let result = match seat.lock() {
                Ok(mut seat) => seat
                    .step(&input, &stop, &mut |text| {
                        let _ = tx.send(Ok(ModelProposalEvent::Text(text.to_owned())));
                    })
                    .map_err(|error| explain(&error).to_owned()),
                Err(_) => Err("Claude Code session unavailable".into()),
            };
            let _ = tx.send(result.map(ModelProposalEvent::Done));
        });
        Some(Box::pin(futures::stream::unfold(
            (rx, cancel),
            |(mut rx, cancel)| async move { Some((rx.recv().await?, (rx, cancel))) },
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_names_skel_or_nothing() {
        assert_eq!(label(None).unwrap(), Some("skel"));
        assert_eq!(label(Some("skel")).unwrap(), Some("skel"));
        assert_eq!(label(Some("off")).unwrap(), None);
        for other in ["", "cli", "t3-code", "claude-vscode", "Skel"] {
            assert!(label(Some(other)).is_err(), "{other}");
        }
    }
}
