//! Antigravity answers with Skel's prompt and tools. Its own program runs the loop, and Skel has the
//! history and runs every call.
use codex_antigravity::session::CUT_OFF;
use codex_antigravity::session::EMPTY;
use codex_antigravity::session::FILTERED;
use codex_antigravity::session::FOREIGN;
use codex_antigravity::session::Limit;
use codex_antigravity::session::Missing;
use codex_antigravity::session::NO_EFFORT;
use codex_antigravity::session::NO_MODEL;
use codex_antigravity::session::OVERLOADED;
use codex_antigravity::session::Program;
use codex_antigravity::session::Quota;
use codex_antigravity::session::SIGNED_OUT;
use codex_antigravity::session::Session;
use codex_antigravity::session::TIER;
use codex_antigravity::session::TOO_LONG;
use codex_antigravity::session::VERIFY;
use codex_antigravity::session::VERSION;
use codex_antigravity::session::WRONG;
use codex_antigravity::session::Window;
use codex_antigravity::session::find;
use codex_antigravity::session::quota;
use codex_claude_code::session::Piece;
use codex_claude_code::session::Request;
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
use skel_events::window::Standing;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::mpsc;

use crate::claude::Cancel;
use crate::claude::check;

/// Google's installer, as its documentation has it.
const INSTALL: &str = "curl -fsSL https://antigravity.google/cli/install.sh | bash";
/// Where in the Skel home the private folders of `agy` are.
pub const FOLDERS: &str = "antigravity";
/// How old the quota that a person sees may be before it is asked for again.
const FRESH: Duration = Duration::from_secs(60);

/// What the plan had left when it was last asked, and when that was.
#[derive(Default)]
struct Left {
    quota: Option<Quota>,
    asked: Option<Instant>,
}

struct Seat {
    program: Program,
    live: Option<Session>,
    left: Arc<Mutex<Left>>,
}

pub struct Adapter(Arc<Mutex<Seat>>);

impl std::fmt::Debug for Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Antigravity")
    }
}

#[cfg(not(feature = "claude-fixtures"))]
fn agy() -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        std::env::var_os("SKEL_FIXTURE_AGY").is_none(),
        "offline tests need a build with --features claude-fixtures"
    );
    let home = dirs::home_dir().ok_or(Missing)?;
    Ok(find(&home, std::env::var_os("PATH").as_deref())?)
}

/// Such a build never starts the installed program.
#[cfg(feature = "claude-fixtures")]
fn agy() -> anyhow::Result<PathBuf> {
    let folder = std::env::var_os("SKEL_FIXTURE_AGY").ok_or(Missing)?;
    Ok(find(&PathBuf::from("/nonexistent"), Some(&folder))?)
}

impl Adapter {
    /// `skel` is this program itself, where the system still finds it after an update, and `home` the
    /// Skel home.
    pub fn open(route: &mut SessionRoute, skel: PathBuf, home: &Path) -> anyhow::Result<Self> {
        let program = Program {
            path: agy().map_err(|error| anyhow::anyhow!(explain(&error)))?,
            tools: skel,
            folders: home.join(FOLDERS),
        };
        route.wire_api = "antigravity_acp".into();
        // `agy` names no account, so a resumed session can't tell one from another.
        route.credential_source = "antigravity:plan".into();
        Ok(Self(Arc::new(Mutex::new(Seat {
            program,
            live: None,
            left: Arc::default(),
        }))))
    }
}

/// Whether a session could begin. No model is asked.
pub fn standing(stop: &AtomicBool) -> Standing {
    match agy().and_then(|own| quota(&own, stop)) {
        Ok(_) => Standing::Ready { labels: vec![] },
        Err(err) => unfit(&err),
    }
}

fn unfit(err: &anyhow::Error) -> Standing {
    let why = explain(err);
    if err.is::<Missing>() {
        return Standing::NotInstalled {
            why,
            command: INSTALL.into(),
        };
    }
    match err.to_string().as_str() {
        // The person signs in there, as they would without Skel.
        SIGNED_OUT => Standing::NotInstalled {
            why,
            command: "agy login".into(),
        },
        _ => Standing::Unknown { why },
    }
}

fn limits(own: &Quota) -> Option<RateLimitSnapshot> {
    let window = |own: &Option<Window>, minutes| {
        let own = own.as_ref()?;
        let resets = own.resets_at.as_deref();
        let resets = resets.and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
        Some(RateLimitWindow {
            used_percent: (1.0 - own.left).clamp(0.0, 1.0) * 100.0,
            window_minutes: Some(minutes),
            resets_at: resets.map(|at| at.timestamp()),
        })
    };
    let (primary, secondary) = (window(&own.five_hours, 300), window(&own.week, 10_080));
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
        let request = Request::read(input)?;
        // Skel's history is the one that counts. A process that holds another one goes.
        let mut live = match self.live.take().filter(|live| live.continues(&request)) {
            Some(live) => live,
            None => Session::open(&self.program, &request, stop)?,
        };
        let step = live.step(&request, stop, &check, on_piece)?;
        self.live = Some(live);
        self.look();
        let left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        let calls = step.calls.into_iter().map(|call| ModelProposalCall {
            id: call.id,
            name: call.name,
            arguments: call.arguments,
        });
        Ok(ModelProposal {
            text: step.text,
            calls: calls.collect(),
            usage: step.usage.map(|own| TokenUsage {
                input_tokens: own.input,
                cached_input_tokens: own.cached,
                output_tokens: own.output,
                reasoning_output_tokens: own.thought,
                total_tokens: own.input + own.output,
                ..Default::default()
            }),
            rate_limits: left.quota.as_ref().and_then(limits),
        })
    }

    /// Asks for the quota beside the session, so that no answer waits for it. The next step tells it.
    fn look(&self) {
        let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        if left.asked.is_some_and(|at| at.elapsed() < FRESH) {
            return;
        }
        left.asked = Some(Instant::now());
        let (own, path) = (Arc::clone(&self.left), self.program.path.clone());
        std::thread::spawn(move || {
            if let Ok(quota) = quota(&path, &AtomicBool::new(false)) {
                own.lock().unwrap_or_else(PoisonError::into_inner).quota = Some(quota);
            }
        });
    }
}

/// Why a step or a start failed, for the person. The words are Skel's own, but for the time until a
/// quota starts again, which has only digits and the letters h, m and s.
fn explain(error: &anyhow::Error) -> String {
    if let Some(limit) = error.downcast_ref::<Limit>() {
        let wait = limit.resets_in.as_ref();
        let wait = wait.map(|own| format!(" It resets in {own}."));
        return format!(
            "Your Antigravity quota is used up, and Skel lets it spend no AI credits.{} Continue after the reset",
            wait.unwrap_or_default()
        );
    }
    if error.is::<Missing>() {
        return "Skel could not find agy, Antigravity's command-line program. The desktop app alone doesn't have it".into();
    }
    let reason = error.to_string();
    match reason.as_str() {
        SIGNED_OUT => {
            "Antigravity is signed out, or could not reach Google. Run `agy login` to sign in"
        }
        TIER => {
            "Skel takes only a personal Google AI plan. Other plans can bill for use, and Skel cannot keep Antigravity from that. Nothing was sent"
        }
        VERIFY => "Google wants you to verify your account. Run `agy` and follow what it says",
        VERSION => {
            return format!(
                "Skel works with agy {series}{least} and later {series}x versions, and this is another one. Run `agy update` if yours is older",
                series = codex_antigravity::SERIES,
                least = codex_antigravity::LEAST_PATCH,
            );
        }
        NO_MODEL => {
            "Antigravity does not offer this model to your account. Run `agy models` and choose another"
        }
        NO_EFFORT => "This model does not take this effort. Choose another with /effort",
        TOO_LONG => "The conversation is too long for the model. Run /compact, then try again",
        OVERLOADED => {
            "Google's service is overloaded, had an error or could not be reached. Try again in a moment"
        }
        FILTERED => "Google's filters blocked the answer. Try again, or ask in another way",
        CUT_OFF => {
            "The answer was cut off, or the model refused. Try again, or ask in another way"
        }
        EMPTY => "Antigravity sent an empty answer. Try again",
        FOREIGN => {
            "Antigravity wanted to use a tool that is not Skel's. Skel stopped it. If this happens again, your version of agy may not keep to Skel's tools"
        }
        WRONG => {
            "The model sent tool calls with wrong arguments three times in a row, so Skel stopped the turn. Try again, or tell it what the call should be"
        }
        "timed out" => "Antigravity did not respond in time. Try again",
        "interrupted" => "Antigravity was stopped",
        "agy stopped" => "Antigravity ended unexpectedly. Try again",
        _ => {
            return format!(
                "Antigravity failed: {reason}. Check that `agy` itself works, then try again"
            );
        }
    }
    .to_owned()
}

impl ModelRequestContributor for Adapter {
    fn request(&self, _: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>> {
        None
    }

    fn proposal(&self, input: &[u8]) -> Option<ModelProposalStream> {
        let input = input.to_vec();
        let seat = Arc::clone(&self.0);
        Some(Cancel::stream(
            move |stop, tx: &mpsc::UnboundedSender<_>| {
                // A step that panicked left no process behind, so the next one may go on.
                let mut seat = seat.lock().unwrap_or_else(PoisonError::into_inner);
                let done = seat.step(&input, stop, &mut |piece| {
                    let _ = tx.send(Ok(match piece {
                        Piece::Thought(text) => ModelProposalEvent::Thought(text.to_owned()),
                        Piece::Text(text) => ModelProposalEvent::Text(text.to_owned()),
                    }));
                });
                done.map_err(|error| match error.to_string().as_str() {
                    TOO_LONG => ModelProposalError::TooLong,
                    _ => ModelProposalError::Failed(explain(&error)),
                })
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quota_is_told_as_what_was_used() {
        let quota = Quota {
            five_hours: Some(Window {
                left: 0.75,
                resets_at: Some("2027-01-05T16:10:49Z".into()),
            }),
            week: None,
        };
        let told = limits(&quota).unwrap();
        let first = told.primary.unwrap();
        assert_eq!(
            (first.used_percent, first.window_minutes),
            (25.0, Some(300))
        );
        assert_eq!(first.resets_at, Some(1_799_165_449));
        assert!(told.secondary.is_none() && limits(&Quota::default()).is_none());
    }

    #[test]
    fn a_failure_says_what_to_do_about_it() {
        let limit = |resets_in: Option<&str>| {
            explain(
                &Limit {
                    resets_in: resets_in.map(Into::into),
                }
                .into(),
            )
        };
        assert!(limit(Some("2h30m0s")).contains("It resets in 2h30m0s. Continue"));
        assert!(limit(None).contains("no AI credits. Continue"));
        let told = |why: &'static str| explain(&anyhow::anyhow!(why));
        assert!(told(SIGNED_OUT).contains("agy login"));
        assert!(told(VERSION).contains("1.6.7 and later 1.6.x"));
        assert!(told("bad event").contains("failed: bad event"));
        let command = |err: anyhow::Error| match unfit(&err) {
            Standing::NotInstalled { command, .. } => command,
            other => format!("{other:?}"),
        };
        assert_eq!(command(Missing.into()), INSTALL);
        assert_eq!(command(anyhow::anyhow!(SIGNED_OUT)), "agy login");
        // What is not known is not taken for ready.
        assert!(matches!(
            unfit(&anyhow::anyhow!("timed out")),
            Standing::Unknown { .. }
        ));
    }
}
