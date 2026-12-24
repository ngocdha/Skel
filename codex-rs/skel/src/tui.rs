//! Drives the terminal interface from a thread: Core's events become the interface's, and what
//! the person wants becomes operations. The interface itself is the `skel-tui` crate.

mod bridge;
#[cfg(test)]
mod model;

use std::io::IsTerminal;
use std::sync::Arc;

use anyhow::Context;
use codex_core_api::CodexThread;
use codex_core_api::Config;
use codex_core_api::EventMsg;
use codex_core_api::Feature;
use codex_core_api::Op;
use codex_core_api::TurnInputRequest;
use codex_core_api::UserInput;
use codex_history::RolloutItem;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::TurnItem;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use codex_rollout::RolloutRecorder;
use skel_tui::Request;
use skel_tui::Said;
use skel_tui::Session;
use skel_tui::Ui;
use tokio::sync::mpsc;

use self::bridge::Bridge;
use self::bridge::Step;
use self::bridge::tokens;
use crate::counters::Counters;
use crate::terminal::Signals;
use crate::terminal::Stop;
use crate::terminal::interrupt;

/// The share of the compaction limit from which Core's meter line asks for a checkpoint
/// (`CUE_PERCENT`, which Core keeps private).
const CUE: u8 = 85;
/// Messages of a resumed session that are shown again.
const EARLIER: usize = 12;

/// Whether the interface can be drawn here. Without a `TERM` that says what the
/// terminal can do, the plain prompt is used, as with `--plain`.
pub fn available() -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && !matches!(term.as_str(), "" | "dumb")
}

/// What the interface shows of `config`, before the thread takes it.
pub fn describe(config: &Config, profile: &str) -> Session {
    let provider = &config.model_provider;
    let host = provider
        .base_url
        .as_deref()
        .and_then(|url| url::Url::parse(url).ok())
        .and_then(|url| {
            let host = url.host_str()?.to_string();
            Some(
                url.port()
                    .map_or(host.clone(), |port| format!("{host}:{port}")),
            )
        });
    let place = host.unwrap_or_else(|| config.model_provider_id.clone());
    let route = if provider.is_device() {
        format!("{place} · device")
    } else {
        place
    };
    Session {
        version: match env!("CARGO_PKG_VERSION") {
            "0.0.0" => "development build".to_string(),
            version => version.to_string(),
        },
        profile: profile.to_string(),
        model: config.model.clone().unwrap_or_default(),
        effort: config
            .model_reasoning_effort
            .as_ref()
            .map(ToString::to_string),
        route,
        approvals: config.permissions.approval_policy.get().to_string(),
        cwd: config.cwd.to_path_buf(),
        cue: config
            .features
            .enabled(Feature::SkelCheckpoint)
            .then_some(CUE),
        notes: config.startup_warnings.clone(),
        motion: config.animations,
        ..Session::default()
    }
}

/// The last messages of a resumed session, as they were said. What the model
/// is given as a user can also be context that no one typed, so this reads the
/// items Core recorded for people.
fn earlier(history: &[RolloutItem]) -> Vec<Said> {
    let said = history.iter().filter_map(|item| match item {
        RolloutItem::EventMsg {
            event: EventMsg::ItemCompleted(e),
            ..
        } => match &e.item {
            TurnItem::UserMessage(item) => Some(Said::Person(item.message())),
            TurnItem::AgentMessage(item) => {
                let text = item.content.iter().map(|part| match part {
                    AgentMessageContent::Text { text } => text.as_str(),
                });
                Some(Said::Model(text.collect()))
            }
            _ => None,
        },
        _ => None,
    });
    let mut said: Vec<Said> = said.collect();
    said.split_off(said.len().saturating_sub(EARLIER))
}

/// Runs the session until the person leaves.
pub async fn session(
    thread: &Arc<CodexThread>,
    mut session: Session,
    resumed: bool,
    signals: &mut Signals,
) -> anyhow::Result<()> {
    let settings = thread.config_snapshot().await;
    session.sandbox = settings.sandbox_policy().to_string();
    if let Some(usage) = thread.token_usage_info().await {
        session.usage = tokens(&usage);
    }
    if resumed {
        // The store pages a long thread, so its whole history is only in the file.
        let path = thread.rollout_path().context("the session has no file");
        let items = match path {
            Ok(path) => RolloutRecorder::load_rollout_items(&path)
                .await
                .map(|(items, ..)| items)
                .map_err(anyhow::Error::from),
            Err(err) => Err(err),
        };
        match items {
            Ok(items) => session.earlier = earlier(&items),
            Err(err) => session
                .notes
                .push(format!("could not show the earlier messages: {err:#}")),
        }
    }
    let (requests, mut asked) = mpsc::unbounded_channel();
    let ui = skel_tui::start(session, move |request| {
        let _ = requests.send(request);
    })
    .context("start the terminal interface")?;
    let mut bridge = Bridge::default();
    let result = loop {
        let step = tokio::select! {
            stop = signals.recv() => break Err(stop.into_error()),
            request = asked.recv() => match request {
                None | Some(Request::Quit) => break Ok(()),
                // Its signal comes too, before or after.
                Some(Request::Lost) => break Err(Stop::Signal("SIGHUP").into_error()),
                Some(request) => {
                    bridge.request(request);
                    Ok(())
                }
            },
            event = thread.next_event() => match event {
                Ok(event) => bridge.event(event),
                Err(err) => Err(err.into()),
            },
        };
        // What came before an error is still shown.
        let done = perform(&mut bridge, thread, &ui).await;
        if let Err(err) = step.and(done) {
            break Err(err);
        }
    };
    let running = bridge.running();
    // The run is over, so every command goes with it, as after Ctrl-C at the plain prompt.
    // After a signal they go first: the person's editor can have the terminal, and giving it
    // back waits for that to end.
    let mut ui = Some(ui);
    if result.is_ok() {
        drop(ui.take());
    }
    interrupt(thread, running, false, &mut Counters::default()).await;
    drop(ui);
    result
}

/// Does what the bridge says is to be done, in order.
async fn perform(bridge: &mut Bridge, thread: &Arc<CodexThread>, ui: &Ui) -> anyhow::Result<()> {
    while let Some(step) = bridge.steps.pop_front() {
        match step {
            Step::Show(event) => ui.send(event),
            Step::Say(text) => {
                let input = TurnInputRequest::user_input(vec![UserInput::Text {
                    text: text.clone(),
                    text_elements: vec![],
                }]);
                let outcome = thread.start_or_steer_turn(input).await;
                bridge.said(text, outcome.map_err(|err| format!("{err:#}")));
            }
            Step::Interrupt => {
                thread.submit(Op::Interrupt).await?;
            }
            Step::Compact => {
                let turn = thread.submit(Op::Compact).await?;
                bridge.compacts(turn);
            }
            Step::Command {
                id,
                turn_id,
                decision,
            } => {
                let turn_id = Some(turn_id);
                let op = Op::ExecApproval {
                    id,
                    turn_id,
                    decision,
                };
                thread.submit(op).await?;
            }
            Step::Patch { id, decision } => {
                thread.submit(Op::PatchApproval { id, decision }).await?;
            }
            Step::Permissions { request, allow } => {
                // Without a reply the request no longer waits.
                if let Some(reply) = thread.permissions_reply(&request).await {
                    let permissions = if allow {
                        request.permissions
                    } else {
                        Default::default()
                    };
                    reply
                        .send(RequestPermissionsResponse {
                            permissions,
                            scope: PermissionGrantScope::Turn,
                            strict_auto_review: false,
                        })
                        .await?;
                }
            }
            Step::Stop(process) => {
                thread.terminate_background_terminal(process).await;
            }
        }
    }
    Ok(())
}
