use std::fmt;
use std::io::IsTerminal;
use std::io::Read;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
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
use codex_protocol::protocol::TruncationPolicy;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use serde_json::Value;
use serde_json::json;
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::counters::Counters;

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
    /// `--background detached`: a turn that fails or that Core aborts leaves
    /// the servers its commands started for the shutdown to hand over, as a
    /// turn that completes does. Ctrl-C still stops them: a person who aborts
    /// the run has nothing left to check them.
    pub keep_background: bool,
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

/// Say why a command failed, such as a write the sandbox blocked. The last
/// line of output is usually the reason. Core replaces the output of a command
/// blocked at once with a fixed message. Debug escapes control characters.
fn failure(exit_code: i32, output: &str) -> String {
    let reason: String = output
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default()
        .trim()
        .chars()
        .take(200)
        .collect();
    if reason.is_empty() {
        format!("Failed with exit code {exit_code}")
    } else {
        format!("Failed with exit code {exit_code}: {reason:?}")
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

    /// Ask for an approval. Remember and report a denial at once, because the
    /// turn can still fail or be cancelled before it ends.
    async fn approve(
        &self,
        kind: &str,
        call_id: &str,
        details: Option<Value>,
        denied: &mut bool,
    ) -> anyhow::Result<bool> {
        let allow = match details {
            Some(details) => self.ask(kind, details).await?,
            None => false,
        };
        if !allow {
            *denied = true;
            self.emit("approval.denied", json!({"kind":kind,"call_id":call_id}))?;
        }
        Ok(allow)
    }

    async fn ask(&self, kind: &str, details: Value) -> anyhow::Result<bool> {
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
        truncation: TruncationPolicy,
        skel_tools: bool,
    ) -> anyhow::Result<()> {
        let mut data = json!({"thread_id": id});
        if let Some(value) = temperature {
            data["temperature"] = json!(value);
        }
        self.emit("thread.started", data)?;
        if !self.batch {
            eprintln!("Thread {id}");
        }
        let cwd = thread.config_snapshot().await.cwd().to_path_buf();
        loop {
            let mut denied = false;
            let mut counters = Counters::new(cwd.clone(), Some(truncation), skel_tools);
            let mut ctrl_c = false;
            let result = tokio::select! {
                result = self.turn(thread, prompt, &mut denied, &mut counters) => result,
                signal = tokio::signal::ctrl_c() => {
                    signal?;
                    ctrl_c = true;
                    Err(Outcome::Cancelled.into())
                }
            };
            if let Err(err) = result {
                if !matches!(err.downcast_ref::<Outcome>(), Some(Outcome::Denied)) {
                    interrupt(thread, self.keep_background && !ctrl_c).await;
                }
                let kind = match err.downcast_ref::<Outcome>() {
                    Some(Outcome::Denied) => "turn.denied",
                    Some(Outcome::Cancelled) => "turn.cancelled",
                    None => "turn.failed",
                };
                self.emit(
                    kind,
                    json!({"message":err.to_string(),"denied":denied,"counters":counters.to_json(kind)}),
                )?;
                // A caller must not retry a declined request because the turn
                // failed later. Keep the failure as the cause of the denial.
                return Err(if denied && kind == "turn.failed" {
                    err.context(Outcome::Denied)
                } else {
                    err
                });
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

    async fn turn(
        &self,
        thread: &Arc<CodexThread>,
        prompt: String,
        denied: &mut bool,
        counters: &mut Counters,
    ) -> anyhow::Result<()> {
        let submission = thread
            .start_turn_if_idle(TurnInputRequest::user_input(vec![UserInput::Text {
                text: prompt,
                text_elements: vec![],
            }]))
            .await?;
        if let StartIfIdleSubmission::NotSubmitted { reason } = submission {
            bail!("turn was not submitted: {reason:?}");
        }
        loop {
            let msg = thread.next_event().await.context("read thread event")?.msg;
            counters.observe(&msg);
            match msg {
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
                    *denied |= matches!(e.status, ExecCommandStatus::Declined);
                    if !self.batch && matches!(e.status, ExecCommandStatus::Failed) {
                        eprintln!("{}", failure(e.exit_code, &e.aggregated_output));
                    }
                    self.emit(
                        "command.finished",
                        json!({"call_id":e.call_id,"status":e.status,"exit_code":e.exit_code}),
                    )?;
                }
                EventMsg::PatchApplyEnd(e) => {
                    *denied |= matches!(e.status, PatchApplyStatus::Declined);
                    if !self.batch {
                        eprintln!("Patch {:?} {:?}", e.status, e.changes.keys());
                    }
                    self.emit("patch.finished", json!({"call_id":e.call_id,"status":e.status,"files":e.changes.keys().collect::<Vec<_>>()}))?;
                }
                EventMsg::ExecApprovalRequest(e) => {
                    // Without an approve option there is nothing to ask.
                    let details = e
                        .effective_available_decisions()
                        .contains(&ReviewDecision::Approved)
                        .then(|| json!(e));
                    let allow = self.approve("command", &e.call_id, details, denied).await?;
                    thread
                        .submit(Op::ExecApproval {
                            id: e.effective_approval_id(),
                            turn_id: Some(e.turn_id),
                            decision: decision(allow),
                        })
                        .await?;
                }
                EventMsg::ApplyPatchApprovalRequest(e) => {
                    let allow = self
                        .approve("patch", &e.call_id, Some(json!(e)), denied)
                        .await?;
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
                    let kind = "permissions for this turn";
                    let allow = self
                        .approve(kind, &e.call_id, Some(json!(e)), denied)
                        .await?;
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
                    let answer = e.last_agent_message.filter(|m| !m.trim().is_empty());
                    if let Some(message) = &answer {
                        if !self.batch {
                            println!("{message}");
                        }
                        self.emit("message", json!({"text":message}))?;
                    }
                    if *denied {
                        return Err(Outcome::Denied.into());
                    }
                    if answer.is_none() {
                        // Someone at the prompt can ask again. A script cannot
                        // tell this from a finished task unless the turn fails.
                        ensure!(!self.batch, "the model returned an empty answer");
                        eprintln!("The model returned an empty answer");
                    }
                    let kind = "turn.completed";
                    return self.emit(
                        kind,
                        json!({"turn_id":e.turn_id,"counters":counters.to_json(kind)}),
                    );
                }
                _ => {}
            }
        }
    }
}

/// Stop the turn. Unless `keep_background` is set, also stop every command
/// and the servers commands left running. With it set they stay for the
/// shutdown, which stops running commands and hands the servers over.
async fn interrupt(thread: &CodexThread, keep_background: bool) {
    let drain = async {
        thread.submit(Op::Interrupt).await?;
        if !keep_background {
            thread.submit(Op::CleanBackgroundTerminals).await?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_shows_the_last_line_without_control_characters() {
        assert_eq!(failure(2, " \n"), "Failed with exit code 2");
        assert_eq!(
            failure(1, "first\nsed: a.py: Operation not permitted\n\n"),
            r#"Failed with exit code 1: "sed: a.py: Operation not permitted""#
        );
        assert_eq!(
            failure(1, "\u{1b}[2Jgone"),
            r#"Failed with exit code 1: "\u{1b}[2Jgone""#
        );
        assert!(failure(1, &"x".repeat(5_000)).len() < 300);
    }
}
