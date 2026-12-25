//! Drives the terminal interface from a thread: Core's events become the interface's, and what
//! the person wants becomes operations. The interface itself is the `skel-tui` crate.

mod bridge;
#[cfg(test)]
mod model;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use codex_config::config_toml::SkelTheme;
use codex_config::types::NotificationCondition;
use codex_config::types::NotificationMethod;
use codex_config::types::Notifications;
use codex_config::types::TuiNotificationSettings;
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
use skel_tui::Alerts;
use skel_tui::Last;
use skel_tui::Request;
use skel_tui::Said;
use skel_tui::Session;
use skel_tui::Theme;
use skel_tui::Ui;
use skel_tui::Visitor;
use skel_tui::Way;
use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;

use self::bridge::Bridge;
use self::bridge::Step;
use self::bridge::tokens;
use crate::config::Settings;
use crate::counters::Counters;
use crate::detach::Host;
use crate::terminal::Signals;
use crate::terminal::Stop;
use crate::terminal::interrupt;

/// The share of the compaction limit from which Core's meter line asks for a checkpoint
/// (`CUE_PERCENT`, which Core keeps private).
const CUE: u8 = 85;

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
        elsewhere: std::env::current_dir().ok().as_deref() != Some(config.cwd.as_path()),
        cue: config
            .features
            .enabled(Feature::SkelCheckpoint)
            .then_some(CUE),
        notes: config.startup_warnings.clone(),
        motion: config.animations,
        alerts: alerts(&config.tui_notifications),
        ..Session::default()
    }
}

/// When the inherited `[tui]` settings want the person alerted. A list names the kinds as the
/// stock interface does. With `notifications = false` the terminal is left alone, and only the
/// user's own command still hears of it.
fn alerts(settings: &TuiNotificationSettings) -> Alerts {
    let kind = |name: &str| match &settings.notifications {
        Notifications::Enabled(_) => true,
        Notifications::Custom(kinds) => kinds.iter().any(|kind| kind == name),
    };
    Alerts {
        asked: kind("approval-requested"),
        ended: kind("agent-turn-complete"),
        always: settings.condition == NotificationCondition::Always,
        way: match settings.method {
            NotificationMethod::Auto => None,
            NotificationMethod::Osc9 => Some(Way::Osc9),
            NotificationMethod::Osc777 => Some(Way::Osc777),
            NotificationMethod::Bel => Some(Way::Bell),
        },
        silent: settings.notifications == Notifications::Enabled(false),
    }
}

/// The last messages of a resumed session, as they were said. What the model
/// is given as a user can also be context that no one typed, so this reads the
/// items Core recorded for people.
fn earlier(history: &[RolloutItem], most: usize) -> Vec<Said> {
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
    said.split_off(said.len().saturating_sub(most))
}

/// Runs the session until the person leaves.
pub async fn session(
    thread: &Arc<CodexThread>,
    mut session: Session,
    own: Settings,
    signals: &mut Signals,
    door: Option<(&mut Host, Option<Visitor>, PathBuf)>,
) -> (anyhow::Result<()>, Option<Last>) {
    match prepared(thread, &mut session, &own).await {
        Ok(()) => run(thread, session, own, signals, door).await,
        Err(err) => (Err(err), None),
    }
}

/// Fills in what only the thread knows.
async fn prepared(
    thread: &Arc<CodexThread>,
    session: &mut Session,
    own: &Settings,
) -> anyhow::Result<()> {
    session.theme = match own.theme {
        SkelTheme::Auto => Theme::Auto,
        SkelTheme::Dark => Theme::Dark,
        SkelTheme::Light => Theme::Light,
        SkelTheme::Terminal => Theme::Terminal,
    };
    let settings = thread.config_snapshot().await;
    session.sandbox = settings.sandbox_policy().to_string();
    if let Some(usage) = thread.token_usage_info().await {
        session.usage = tokens(&usage);
    }
    if session.resumed {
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
            Ok(items) => session.earlier = earlier(&items, own.earlier),
            Err(err) => session
                .notes
                .push(format!("could not show the earlier messages: {err:#}")),
        }
    }
    Ok(())
}

/// How often a session that nobody watches looks whether it is done.
const DONE: Duration = Duration::from_secs(1);

async fn run(
    thread: &Arc<CodexThread>,
    session: Session,
    own: Settings,
    signals: &mut Signals,
    door: Option<(&mut Host, Option<Visitor>, PathBuf)>,
) -> (anyhow::Result<()>, Option<Last>) {
    let folder = session.cwd.clone();
    let session_detaches = door.is_some();
    let (requests, mut asked) = mpsc::unbounded_channel();
    let send = move |request| {
        let _ = requests.send(request);
    };
    let (ui, mut host) = match door {
        None => (skel_tui::start(session, send), None),
        Some((host, visitor, home)) => {
            let known = session.clone();
            let ui = skel_tui::host(session, send);
            let opened = ui.as_ref().map_or(Ok(()), |ui| {
                host.open(&home, &known, visitor, ui.entrance())
            });
            if let (Ok(_), Err(err)) = (&ui, opened) {
                return (Err(err), None);
            }
            (ui, Some(host))
        }
    };
    let ui = match ui.context("start the terminal interface") {
        Ok(ui) => ui,
        Err(err) => return (Err(err), None),
    };
    let mut bridge = Bridge::default();
    // Nothing on the screen waits, and there is no screen.
    let mut resting = false;
    let mut looks = tokio::time::interval(DONE);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut alerts = vec![];
    let mut rested = false;
    let result = loop {
        let stops = async {
            match &mut host {
                Some(host) => host.stops.recv().await,
                None => std::future::pending().await,
            }
        };
        let step = tokio::select! {
            stop = signals.recv() => match stop {
                // A terminal that hangs up is not this process's own.
                Stop::Signal("SIGHUP") if session_detaches => continue,
                stop => break Err(stop.into_error()),
            },
            Some(stream) = stops => {
                let stop = host.as_mut().map(|host| host.stop(stream));
                break Err(stop.unwrap_or(Stop::CtrlC).into_error());
            }
            // A command that was left running keeps the session, which would end it.
            _ = looks.tick(), if resting && !bridge.running() => {
                let idle = thread.list_background_terminals().await.is_empty();
                if idle && ui.entrance().close(false) {
                    rested = true;
                    break Ok(());
                }
                continue;
            }
            request = asked.recv() => match request {
                None | Some(Request::Quit) => break Ok(()),
                // Its signal comes too, before or after.
                Some(Request::Lost) => break Err(Stop::Signal("SIGHUP").into_error()),
                Some(Request::Alert(alert)) => {
                    if let Some(command) = &own.alert {
                        alerts.extend(command.run(alert, &folder));
                    }
                    Ok(())
                }
                Some(Request::Resting(rests)) => {
                    resting = rests;
                    Ok(())
                }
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
    // Those who come now wait for the end, and then go on from what is saved.
    ui.entrance().close(true);
    let running = bridge.running();
    // The run is over, so every command goes with it, as after Ctrl-C at the plain prompt.
    // After a signal they go first: the person's editor can have the terminal, and giving it
    // back waits for that to end.
    let mut ui = Some(ui);
    let mut last = None;
    if result.is_ok() {
        last = ui.take().map(Ui::finish);
    }
    interrupt(thread, running, false, &mut Counters::default()).await;
    let last = last.or_else(|| ui.take().map(Ui::finish));
    if rested {
        // Nobody is there to see that it ended but for these.
        for alert in alerts {
            let _ = alert.await;
        }
    }
    (result, last)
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_inherited_settings_say_when_and_how_to_alert() -> anyhow::Result<()> {
        let of = |settings: serde_json::Value| -> anyhow::Result<Alerts> {
            Ok(alerts(&serde_json::from_value(settings)?))
        };
        let on = Alerts {
            asked: true,
            ended: true,
            ..Alerts::default()
        };
        let kinds = |kinds: &[&str]| json!({ "notifications": kinds });
        for (settings, expected) in [
            (json!({}), on),
            (json!({"notifications": true}), on),
            (
                json!({"notifications": false}),
                Alerts { silent: true, ..on },
            ),
            (kinds(&[]), Alerts::default()),
            (
                kinds(&["approval-requested"]),
                Alerts { ended: false, ..on },
            ),
            (
                kinds(&["agent-turn-complete", "other"]),
                Alerts { asked: false, ..on },
            ),
            (
                json!({"notification_condition": "always"}),
                Alerts { always: true, ..on },
            ),
            (json!({"notification_condition": "unfocused"}), on),
            (json!({"notification_method": "auto"}), on),
        ] {
            assert_eq!(of(settings.clone())?, expected, "{settings}");
        }
        for (method, way) in [
            ("osc9", Way::Osc9),
            ("osc777", Way::Osc777),
            ("bel", Way::Bell),
        ] {
            let settings = json!({"notification_method": method});
            assert_eq!(of(settings)?.way, Some(way), "{method}");
        }
        Ok(())
    }
}
