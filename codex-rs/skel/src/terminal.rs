use std::fmt;
use std::io::IsTerminal;
use std::io::Read;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use anyhow::bail;
use codex_core_api::CodexThread;
use codex_core_api::EventMsg;
use codex_core_api::Op;
use codex_core_api::StartIfIdleSubmission;
use codex_core_api::ThreadId;
use codex_core_api::TurnInputRequest;
use codex_core_api::UserInput;
use codex_protocol::protocol::ExecCommandStatus;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use serde_json::Value;
use serde_json::json;
use tokio::sync::oneshot;
use tokio::time::timeout;

#[derive(Debug)]
pub enum Outcome {
    Denied,
    Cancelled,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Outcome {}

pub struct Terminal {
    pub batch: bool,
}

// Tokio waits for blocking stdin tasks at runtime shutdown. A detached reader
// can be abandoned safely when a signal interrupts an approval prompt.
async fn read_input(line: bool) -> anyhow::Result<Option<String>> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new().spawn(move || {
        let mut text = String::new();
        let result = if line {
            std::io::stdin().read_line(&mut text)
        } else {
            std::io::stdin().read_to_string(&mut text)
        };
        let _ = tx.send(result.map(|size| (size > 0).then_some(text)));
    })?;
    Ok(rx.await??)
}

fn decision(allow: bool) -> ReviewDecision {
    if allow {
        ReviewDecision::Approved
    } else {
        ReviewDecision::denied("skel: denied")
    }
}

impl Terminal {
    pub async fn read_prompt(&self) -> anyhow::Result<Option<String>> {
        let tty = std::io::stdin().is_terminal();
        if tty {
            eprint!("> ");
        }
        tokio::select! {
            result = read_input(tty) => result,
            signal = tokio::signal::ctrl_c() => { signal?; Err(Outcome::Cancelled.into()) }
        }
    }

    fn emit(&self, kind: &str, data: Value) -> anyhow::Result<()> {
        if self.batch {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{}", json!({"version":1, "type":kind, "data":data}))?;
            out.flush()?;
        }
        Ok(())
    }

    async fn approve(&self, kind: &str, details: Value) -> anyhow::Result<bool> {
        if self.batch || !std::io::stderr().is_terminal() {
            eprintln!("Denied unattended {kind} request");
            return Ok(false);
        }
        // JSON escapes control characters in model-supplied commands and diffs.
        eprint!("Allow {kind}?\n{details:#}\n[y/N] ");
        Ok(read_input(true)
            .await?
            .is_some_and(|s| matches!(s.trim(), "y" | "Y" | "yes")))
    }

    pub async fn session(
        &self,
        thread: &Arc<CodexThread>,
        id: ThreadId,
        mut prompt: String,
        temperature: Option<f64>,
    ) -> anyhow::Result<()> {
        let mut data = json!({"thread_id": id});
        if let Some(value) = temperature {
            data["temperature"] = json!(value);
        }
        self.emit("thread.started", data)?;
        if !self.batch {
            eprintln!("Thread {id}");
        }
        loop {
            let result = tokio::select! {
                result = self.turn(thread, prompt) => result,
                signal = tokio::signal::ctrl_c() => {
                    signal?;
                    Err(Outcome::Cancelled.into())
                }
            };
            if let Err(err) = result {
                if !matches!(err.downcast_ref::<Outcome>(), Some(Outcome::Denied)) {
                    interrupt(thread).await;
                }
                let kind = match err.downcast_ref::<Outcome>() {
                    Some(Outcome::Denied) => "turn.denied",
                    Some(Outcome::Cancelled) => "turn.cancelled",
                    None => "turn.failed",
                };
                self.emit(kind, json!({"message":err.to_string()}))?;
                return Err(err);
            }
            if self.batch {
                return Ok(());
            }
            let Some(next) = self.read_prompt().await? else {
                return Ok(());
            };
            if next.trim().is_empty() {
                return Ok(());
            }
            prompt = next;
        }
    }

    async fn turn(&self, thread: &Arc<CodexThread>, prompt: String) -> anyhow::Result<()> {
        let submission = thread
            .start_turn_if_idle(TurnInputRequest::user_input(vec![UserInput::Text {
                text: prompt,
                text_elements: vec![],
            }]))
            .await?;
        if let StartIfIdleSubmission::NotSubmitted { reason } = submission {
            bail!("turn was not submitted: {reason:?}");
        }
        let mut denied = false;
        loop {
            match thread.next_event().await.context("read thread event")?.msg {
                EventMsg::TurnStarted(e) => {
                    self.emit("turn.started", json!({"turn_id":e.turn_id}))?
                }
                EventMsg::ExecCommandBegin(e) => {
                    if !self.batch {
                        eprintln!("Running {:?}", e.command);
                    }
                    self.emit(
                        "command.started",
                        json!({"call_id":e.call_id,"command":e.command}),
                    )?;
                }
                EventMsg::ExecCommandEnd(e) => {
                    denied |= matches!(e.status, ExecCommandStatus::Declined);
                    self.emit(
                        "command.finished",
                        json!({"call_id":e.call_id,"status":e.status,"exit_code":e.exit_code}),
                    )?;
                }
                EventMsg::PatchApplyEnd(e) => {
                    denied |= matches!(e.status, PatchApplyStatus::Declined);
                    if !self.batch {
                        eprintln!("Patch {:?} {:?}", e.status, e.changes.keys());
                    }
                    self.emit("patch.finished", json!({"call_id":e.call_id,"status":e.status,"files":e.changes.keys().collect::<Vec<_>>()}))?;
                }
                EventMsg::ExecApprovalRequest(e) => {
                    let allow = e
                        .effective_available_decisions()
                        .contains(&ReviewDecision::Approved)
                        && self.approve("command", json!(e)).await?;
                    denied |= !allow;
                    thread
                        .submit(Op::ExecApproval {
                            id: e.effective_approval_id(),
                            turn_id: Some(e.turn_id),
                            decision: decision(allow),
                        })
                        .await?;
                }
                EventMsg::ApplyPatchApprovalRequest(e) => {
                    let allow = self.approve("patch", json!(e)).await?;
                    denied |= !allow;
                    thread
                        .submit(Op::PatchApproval {
                            id: e.call_id,
                            decision: decision(allow),
                        })
                        .await?;
                }
                EventMsg::RequestPermissions(e) => {
                    let Some(reply) = thread.permissions_reply(&e).await else {
                        continue;
                    };
                    let allow = self.approve("permissions for this turn", json!(e)).await?;
                    denied |= !allow;
                    reply
                        .send(RequestPermissionsResponse {
                            permissions: if allow {
                                e.permissions
                            } else {
                                Default::default()
                            },
                            scope: PermissionGrantScope::Turn,
                            strict_auto_review: false,
                        })
                        .await?;
                }
                EventMsg::Warning(e) => eprintln!("warning: {}", e.message),
                EventMsg::RequestUserInput(_) => bail!("unsupported question tool"),
                EventMsg::DynamicToolCallRequest(_) => bail!("unsupported dynamic tool"),
                EventMsg::ElicitationRequest(_) => bail!("unsupported MCP elicitation"),
                EventMsg::PermissionReplyError { message } => bail!("{message}"),
                EventMsg::TurnAborted(_) => return Err(Outcome::Cancelled.into()),
                EventMsg::Error(e) => bail!("{}", e.message),
                EventMsg::TurnComplete(e) => {
                    if let Some(error) = e.error {
                        bail!("{}", error.message);
                    }
                    if let Some(message) = e.last_agent_message {
                        if !self.batch {
                            println!("{message}");
                        }
                        self.emit("message", json!({"text":message}))?;
                    }
                    if denied {
                        return Err(Outcome::Denied.into());
                    }
                    return self.emit("turn.completed", json!({"turn_id":e.turn_id}));
                }
                _ => {}
            }
        }
    }
}

async fn interrupt(thread: &CodexThread) {
    let drain = async {
        thread.submit(Op::Interrupt).await?;
        thread.submit(Op::CleanBackgroundTerminals).await?;
        loop {
            match thread.next_event().await?.msg {
                EventMsg::TurnAborted(_)
                | EventMsg::TurnComplete(_)
                | EventMsg::ShutdownComplete => return Ok::<_, anyhow::Error>(()),
                _ => {}
            }
        }
    };
    if !matches!(timeout(Duration::from_secs(3), drain).await, Ok(Ok(()))) {
        eprintln!("interrupt drain incomplete, shutting down thread");
    }
}
