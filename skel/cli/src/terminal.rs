//! Plain-prompt and unattended (`skel exec` / `--json`) terminal runner.
//!
//! Drives a single turn or line-by-line interactive session without full-screen redrawing,
//! emits versioned JSONL records and turn counters, handles approval prompts with typed-ahead
//! stdin flushing (`tcflush`), and returns steering refusals when unattended runs deny an
//! approval.

use std::fmt;
use std::fmt::Display;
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
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::ExecCommandStatus;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::protocol::StreamErrorEvent;
use codex_protocol::protocol::TruncationPolicy;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use serde_json::Value;
use serde_json::json;
pub use skel_tui::printable;
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::budget::Budget;
use crate::counters::Counters;
use crate::cut_off::CutOff;
use crate::mcp;
use crate::mcp::Servers;

#[derive(Debug)]
pub enum Outcome {
    /// An approval or an answer was needed that nobody gave.
    Denied,
    Cancelled,
    /// A ceiling on requests, tokens or spending kept the next request from being sent.
    Limited,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Outcome {}

/// The model's side of a turn failed: the server refused, the stream broke for
/// good or the context is full. The thread is intact, so someone at the prompt
/// can go on.
#[derive(Debug)]
struct RequestFailed(ErrorEvent);

impl fmt::Display for RequestFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl std::error::Error for RequestFailed {}

/// How long a turn whose request failed gets to end by itself, before it is interrupted.
const SETTLES: Duration = Duration::from_secs(3);

/// The data of the record that ends a turn without an answer. A failed request also names its
/// kind, and the time the server gave to try again.
fn ending(err: &anyhow::Error, denied: bool, counters: Value, budget: Option<&Budget>) -> Value {
    let mut data = json!({"message": err.to_string(), "denied": denied, "counters": counters});
    if let Some(budget) = budget {
        data["used"] = budget.used();
        if let (Some(Outcome::Limited), Some(ceiling)) = (err.downcast_ref(), budget.hit()) {
            data["limit"] = json!(ceiling.name());
        }
    }
    if let Some(RequestFailed(error)) = err.downcast_ref() {
        data["cause"] = json!(crate::failure::cause(error.codex_error_info.as_ref()));
        if let Some(retry_at) = error.retry_at {
            data["retry_at"] = json!(retry_at);
        }
    }
    data
}

/// The data of `request.retrying`, and the line at the plain prompt.
fn retrying(e: StreamErrorEvent) -> (Value, String) {
    let mut message = e.message.clone();
    if let Some(details) = &e.additional_details {
        message = format!("{message}: {details}");
    }
    let mut data = json!({"message": message});
    let retry = crate::failure::retry(e);
    for (name, value) in [
        ("wait_ms", retry.wait_ms),
        ("attempt", retry.attempt),
        ("limit", retry.limit),
    ] {
        if let Some(value) = value {
            data[name] = json!(value);
        }
    }
    let line = match retry.wait_ms {
        Some(wait) => format!(
            "{} · {}",
            retry.why,
            retry.when(Some(Duration::from_millis(wait)))
        ),
        None => message,
    };
    (data, line)
}

/// What stopped the run from outside: Ctrl-C, or SIGTERM or SIGHUP by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    CtrlC,
    Signal(&'static str),
}

impl Stop {
    /// Both cancel. A signal names itself, since no one at the terminal sent it.
    pub fn into_error(self) -> anyhow::Error {
        match self {
            Stop::CtrlC => Outcome::Cancelled.into(),
            Stop::Signal(name) => {
                anyhow::Error::new(Outcome::Cancelled).context(format!("stopped by {name}"))
            }
        }
    }
}

/// Ctrl-C ends this process at once, until [`Signals`] takes it.
#[cfg(unix)]
static ENDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Until [`Signals`] takes it, Ctrl-C ends this process with a status of its own and not by the
/// signal. `ssh` says of a program that a signal ended what it says of a lost connection.
#[cfg(unix)]
pub fn interrupts_end_this() {
    extern "C" fn end(_signal: libc::c_int) {
        // The handler stays in place under the one that comes later.
        if ENDS.load(std::sync::atomic::Ordering::Relaxed) {
            // SAFETY: `_exit` is async-signal-safe.
            unsafe { libc::_exit(130) };
        }
    }
    ENDS.store(true, std::sync::atomic::Ordering::Relaxed);
    let end: extern "C" fn(libc::c_int) = end;
    // SAFETY: the handler only reads an atomic and ends the process.
    unsafe { libc::signal(libc::SIGINT, end as libc::sighandler_t) };
}

/// Ctrl-C, SIGTERM and SIGHUP for the rest of the run. A signal that arrives
/// while nothing waits, such as during startup, is kept for the next wait.
/// Tokio's `ctrl_c()` sees only the signals sent after each call.
#[cfg(unix)]
pub struct Signals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
    hangup: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    pub fn new() -> anyhow::Result<Self> {
        use tokio::signal::unix::SignalKind;
        use tokio::signal::unix::signal;
        let interrupt = signal(SignalKind::interrupt()).context("listen for Ctrl-C")?;
        ENDS.store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(Self {
            interrupt,
            terminate: signal(SignalKind::terminate()).context("listen for SIGTERM")?,
            hangup: signal(SignalKind::hangup()).context("listen for SIGHUP")?,
        })
    }

    pub async fn recv(&mut self) -> Stop {
        tokio::select! {
            _ = self.interrupt.recv() => Stop::CtrlC,
            _ = self.terminate.recv() => Stop::Signal("SIGTERM"),
            _ = self.hangup.recv() => Stop::Signal("SIGHUP"),
        }
    }
}

#[cfg(not(unix))]
pub struct Signals;

#[cfg(not(unix))]
impl Signals {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self)
    }

    pub async fn recv(&mut self) -> Stop {
        match tokio::signal::ctrl_c().await {
            Ok(()) => Stop::CtrlC,
            Err(_) => std::future::pending().await,
        }
    }
}

pub struct Terminal {
    /// One turn with nobody to ask: `exec`, `--json`, or a prompt that is piped in.
    pub unattended: bool,
    /// Stdout carries JSON lines. Without it stdout carries the answer alone, and what happens on
    /// the way goes to stderr.
    pub json: bool,
    /// The session's ceilings, where it has any.
    pub budget: Option<Arc<Budget>>,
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

/// Drop what was typed before an approval prompt appears, so a line typed
/// while the model worked cannot answer a request no one has seen.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
pub(crate) fn discard_typed_ahead(input: std::ffi::c_int) {
    // `TCIFLUSH` from <termios.h>.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const TCIFLUSH: std::ffi::c_int = 0;
    #[cfg(target_vendor = "apple")]
    const TCIFLUSH: std::ffi::c_int = 1;
    unsafe extern "C" {
        safe fn tcflush(fd: std::ffi::c_int, queue: std::ffi::c_int) -> std::ffi::c_int;
    }
    // It does nothing to an input that is no terminal.
    tcflush(input, TCIFLUSH);
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
pub(crate) fn discard_typed_ahead(_input: std::ffi::c_int) {}

/// Asks at the terminal. Only a clear yes is one.
async fn yes_to(question: &str) -> anyhow::Result<bool> {
    discard_typed_ahead(/*stdin*/ 0);
    eprint!("{}\n[y/N] ", printable(question));
    Ok(read_input(true)
        .await?
        .is_some_and(|s| matches!(s.trim(), "y" | "Y" | "yes")))
}

/// What the model reads where nobody was asked.
const NOBODY: &str = "nobody can approve anything in this run, so this was not done. Do not ask \
     again and do not get around it. Go on without it, and say in your report what could not be done";

/// A person's answer, or that there is `nobody`.
fn decision(allow: bool, nobody: bool) -> ReviewDecision {
    match (allow, nobody) {
        (true, _) => ReviewDecision::Approved,
        (false, true) => ReviewDecision::denied(NOBODY),
        (false, false) => ReviewDecision::denied("skel: denied"),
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
    pub async fn read_prompt(&self, signals: &mut Signals) -> anyhow::Result<Option<String>> {
        let tty = std::io::stdin().is_terminal();
        if tty {
            eprint!("> ");
        }
        tokio::select! {
            result = read_input(tty) => result,
            stop = signals.recv() => Err(stop.into_error()),
        }
    }

    fn emit(&self, kind: &str, data: Value) -> anyhow::Result<()> {
        if self.json {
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
        details: Option<impl Display>,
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

    /// Nobody is there who could be asked.
    fn nobody(&self) -> bool {
        self.unattended || !std::io::stderr().is_terminal()
    }

    async fn ask(&self, kind: &str, details: impl Display) -> anyhow::Result<bool> {
        if self.nobody() {
            eprintln!("Denied {kind}: nobody is here to approve it");
            return Ok(false);
        }
        // JSON escapes most control characters in model-supplied commands and
        // diffs, and `printable` the rest and the invisible ones.
        yes_to(&format!("Allow {kind}?\n{details:#}")).await
    }

    /// Whether the person goes on with a session after a crash. Nothing is sent before that.
    async fn goes_on(&self, cut_off: &CutOff) -> anyhow::Result<bool> {
        let facts = cut_off
            .facts
            .map(|(name, value)| format!("{name}: {value}"));
        // Set in, so that no line of it can pass for one of Skel's.
        let what = cut_off.what.replace('\n', "\n    ");
        let facts = facts.join("\n");
        yes_to(&format!("{}\n    {what}\n{facts}", cut_off.title)).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn session(
        &self,
        thread: &Arc<CodexThread>,
        id: ThreadId,
        cut_off: Option<CutOff>,
        mut prompt: String,
        profile: &str,
        temperature: Option<f64>,
        // Where the model's server is, when that is another machine of the person's network.
        server: Option<&str>,
        truncation: TruncationPolicy,
        skel_tools: bool,
        sandbox_available: Option<bool>,
        read_only: bool,
        mut servers: Servers,
        signals: &mut Signals,
    ) -> anyhow::Result<()> {
        let limits = self.budget.as_ref().and_then(|budget| budget.limits());
        let mut data = started(&id, profile, temperature, server, sandbox_available);
        if read_only {
            data["read_only"] = json!(true);
        }
        if let Some(limits) = limits {
            data["limits"] = limits;
        }
        self.emit("thread.started", data)?;
        if !self.json {
            eprintln!("Session {id}");
            if read_only {
                eprintln!("Read-only: no edits, network or approvals");
            }
            if let Some(told) = self.budget.as_ref().and_then(|budget| budget.told()) {
                eprintln!("The session {told}");
            }
        }
        if let Some(cut_off) = cut_off {
            let allow = tokio::select! {
                allow = self.goes_on(&cut_off) => allow?,
                stop = signals.recv() => return Err(stop.into_error()),
            };
            if !allow {
                return Err(Outcome::Denied.into());
            }
        }
        let cwd = thread.config_snapshot().await.cwd().to_path_buf();
        loop {
            let mut denied = false;
            let mut counters = Counters::new(cwd.clone(), Some(truncation), skel_tools);
            let mut running = false;
            let mut stop = None;
            // A signal kept from startup ends the run before a turn starts.
            let result = tokio::select! {
                biased;
                received = signals.recv() => {
                    stop = Some(received);
                    Err(received.into_error())
                }
                result = self.turn(
                    thread,
                    prompt,
                    &mut denied,
                    &mut running,
                    &mut counters,
                    &mut servers,
                ) => result,
            };
            // Someone at the prompt can try again, as after an empty answer.
            let again = !self.unattended
                && !denied
                && result
                    .as_ref()
                    .is_err_and(anyhow::Error::is::<RequestFailed>);
            if let (true, Err(err)) = (again, &result) {
                eprintln!("skel: {}", printable(&format!("{err:#}")));
                // Settle the failed turn, but keep servers earlier turns started.
                interrupt(thread, running, true, &mut counters).await;
            } else if let Err(err) = result {
                if !matches!(err.downcast_ref::<Outcome>(), Some(Outcome::Denied)) {
                    // SIGTERM and SIGHUP leave detached servers, as a failure does.
                    let keep = self.keep_background && stop != Some(Stop::CtrlC);
                    interrupt(thread, running, keep, &mut counters).await;
                }
                let kind = match err.downcast_ref::<Outcome>() {
                    Some(Outcome::Denied) => "turn.denied",
                    Some(Outcome::Cancelled) => "turn.cancelled",
                    Some(Outcome::Limited) => "turn.limited",
                    None => "turn.failed",
                };
                let data = ending(&err, denied, counters.to_json(kind), self.budget.as_deref());
                self.emit(kind, data)?;
                // A caller must not retry a declined request because the turn
                // failed later. Keep the failure as the cause of the denial.
                return Err(if denied && kind == "turn.failed" {
                    err.context(Outcome::Denied)
                } else {
                    err
                });
            }
            if self.unattended {
                return Ok(());
            }
            let Some(next) = self.read_prompt(signals).await? else {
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
        running: &mut bool,
        counters: &mut Counters,
        servers: &mut Servers,
    ) -> anyhow::Result<()> {
        let submission = thread
            .start_turn_if_idle(TurnInputRequest::user_input(vec![UserInput::Text {
                text: prompt,
                text_elements: vec![],
            }]))
            .await?;
        if let StartIfIdleSubmission::NotSubmitted { reason } = submission {
            bail!("could not start the turn: {reason:?}");
        }
        *running = true;
        loop {
            let msg = thread.next_event().await.context("read thread event")?.msg;
            counters.observe(&msg);
            // At once, so that a run that is killed has told what it used.
            if let EventMsg::RawResponseCompleted(e) = &msg {
                self.emit("request.finished", Counters::usage(e))?;
            }
            if matches!(msg, EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_)) {
                *running = false;
            }
            for event in servers.told(&msg) {
                match event {
                    skel_tui::Event::Warning(text) => eprintln!("warning: {text}"),
                    skel_tui::Event::Note(text) => eprintln!("{text}"),
                    _ => {}
                }
            }
            match msg {
                EventMsg::TurnStarted(e) => {
                    self.emit("turn.started", json!({"turn_id":e.turn_id}))?
                }
                EventMsg::ExecCommandBegin(e) => {
                    if !self.json {
                        eprintln!("Running {:?}", e.command);
                    }
                    self.emit(
                        "command.started",
                        json!({"call_id":e.call_id,"command":e.command}),
                    )?;
                }
                EventMsg::ExecCommandEnd(e) => {
                    *denied |= matches!(e.status, ExecCommandStatus::Declined);
                    if !self.json && matches!(e.status, ExecCommandStatus::Failed) {
                        eprintln!("{}", failure(e.exit_code, &e.aggregated_output));
                    }
                    self.emit(
                        "command.finished",
                        json!({"call_id":e.call_id,"status":e.status,"exit_code":e.exit_code}),
                    )?;
                }
                EventMsg::PatchApplyEnd(e) => {
                    *denied |= matches!(e.status, PatchApplyStatus::Declined);
                    if !self.json {
                        eprintln!("Patch {:?} {:?}", e.status, e.changes.keys());
                    }
                    // `json!` panics on a path that is not UTF-8.
                    let files: Vec<_> = e.changes.keys().map(|p| p.to_string_lossy()).collect();
                    self.emit(
                        "patch.finished",
                        json!({"call_id":e.call_id,"status":e.status,"files":files}),
                    )?;
                }
                EventMsg::ExecApprovalRequest(e) => {
                    // Without an approve option there is nothing to ask.
                    let details = if e
                        .effective_available_decisions()
                        .contains(&ReviewDecision::Approved)
                    {
                        Some(serde_json::to_value(&e)?)
                    } else {
                        None
                    };
                    let allow = self.approve("command", &e.call_id, details, denied).await?;
                    thread
                        .submit(Op::ExecApproval {
                            id: e.effective_approval_id(),
                            turn_id: Some(e.turn_id),
                            decision: decision(allow, self.nobody()),
                        })
                        .await?;
                }
                EventMsg::ApplyPatchApprovalRequest(e) => {
                    let allow = self
                        .approve("patch", &e.call_id, Some(serde_json::to_value(&e)?), denied)
                        .await?;
                    thread
                        .submit(Op::PatchApproval {
                            id: e.call_id,
                            decision: decision(allow, self.nobody()),
                        })
                        .await?;
                }
                EventMsg::RequestPermissions(e) => {
                    let Some(reply) = thread.permissions_reply(&e).await else {
                        continue;
                    };
                    let kind = "permissions for this turn";
                    let allow = self
                        .approve(kind, &e.call_id, Some(serde_json::to_value(&e)?), denied)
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
                EventMsg::Warning(e) => eprintln!("warning: {}", printable(&e.message)),
                EventMsg::McpToolCallBegin(e) => {
                    let own = &e.invocation;
                    if !self.json {
                        let arguments = own.arguments.as_ref().map(Value::to_string);
                        let arguments = arguments.unwrap_or_default();
                        let call = format!("{}/{} {arguments}", own.server, own.tool);
                        eprintln!("Calling {}", mcp::row(&call));
                    }
                    self.emit(
                        "tool.started",
                        json!({"call_id":e.call_id,"server":own.server,"tool":own.tool,"arguments":own.arguments}),
                    )?;
                }
                EventMsg::McpToolCallEnd(e) => {
                    let status = if e.is_success() {
                        "completed"
                    } else {
                        "failed"
                    };
                    let own = &e.invocation;
                    if !self.json && !e.is_success() {
                        let call = format!("{}/{}", own.server, own.tool);
                        eprintln!("The call to {} failed", mcp::row(&call));
                    }
                    self.emit(
                        "tool.finished",
                        json!({"call_id":e.call_id,"server":own.server,"tool":own.tool,"status":status}),
                    )?;
                }
                EventMsg::ElicitationRequest(e) => {
                    let (allow, why) = match servers.question(&e) {
                        Some(asked) => {
                            let details = asked.details();
                            let kind = "MCP tool call";
                            let allow = self
                                .approve(kind, &asked.call_id, Some(details), denied)
                                .await?;
                            (allow, self.nobody().then_some(NOBODY))
                        }
                        // Only a server could ask anything else, and it gets no answer from here.
                        None => (false, None),
                    };
                    let answer = mcp::answer(&e, allow, /*lasting*/ false, why);
                    thread.submit(answer).await?;
                }
                // Skel offers the model none of these. One that asks all the same waits for an
                // answer that nobody can give, as a denied approval does.
                EventMsg::RequestUserInput(_) => return Err(unanswered("a question")),
                EventMsg::DynamicToolCallRequest(_) => bail!("unsupported dynamic tool"),
                EventMsg::PermissionReplyError { message } => bail!("{message}"),
                EventMsg::TurnAborted(_) => return Err(Outcome::Cancelled.into()),
                EventMsg::StreamError(e) => {
                    let (data, line) = retrying(e);
                    if !self.json {
                        eprintln!("{}", printable(&line));
                    }
                    self.emit("request.retrying", data)?;
                }
                EventMsg::Error(e) => {
                    // The turn is about to end by itself. Interrupted before that, it would tell
                    // the model that the person stopped it on purpose.
                    if settled(thread, counters).await {
                        *running = false;
                    }
                    return Err(self.failed(e));
                }
                EventMsg::TurnComplete(e) => {
                    if let Some(error) = e.error {
                        return Err(self.failed(error));
                    }
                    let answer = e.last_agent_message.filter(|m| !m.trim().is_empty());
                    if let Some(message) = &answer {
                        if !self.json {
                            println!("{}", printable(message));
                        }
                        self.emit("message", json!({"text":message}))?;
                    }
                    if *denied {
                        return Err(Outcome::Denied.into());
                    }
                    if answer.is_none() {
                        // Someone at the prompt can ask again. A script cannot
                        // tell this from a finished task unless the turn fails.
                        ensure!(!self.unattended, "the model returned an empty answer");
                        eprintln!("The model returned an empty answer");
                    }
                    let kind = "turn.completed";
                    let mut data = json!({"turn_id":e.turn_id,"counters":counters.to_json(kind)});
                    if let Some(budget) = &self.budget {
                        data["used"] = budget.used();
                    }
                    return self.emit(kind, data);
                }
                _ => {}
            }
        }
    }

    /// A request that failed, or the ceiling that kept one from being sent.
    fn failed(&self, error: ErrorEvent) -> anyhow::Error {
        let kept = matches!(
            error.codex_error_info,
            Some(CodexErrorInfo::SessionBudgetExceeded)
        );
        let budget = self.budget.as_ref().filter(|_| kept);
        match budget.and_then(|budget| budget.stopped()) {
            Some(why) => anyhow::Error::new(Outcome::Limited).context(why),
            None => RequestFailed(error).into(),
        }
    }
}

/// The model asked for `what`, and this run has nobody who could give it.
fn unanswered(what: &str) -> anyhow::Error {
    anyhow::anyhow!("the model asked {what}, which nobody here can answer").context(Outcome::Denied)
}

/// The data of `thread.started`. A script cannot read the warning on stderr,
/// and without `sandbox` a machine where no command can run looks like a
/// model whose commands all fail. It is left out when commands run on another
/// machine, which this one has not checked.
fn started(
    id: &ThreadId,
    profile: &str,
    temperature: Option<f64>,
    server: Option<&str>,
    sandbox_available: Option<bool>,
) -> Value {
    let mut data = json!({"thread_id": id, "profile": profile});
    if let Some(available) = sandbox_available {
        data["sandbox"] = json!(if available { "ok" } else { "unavailable" });
    }
    if let Some(value) = temperature {
        data["temperature"] = json!(value);
    }
    if let Some(server) = server {
        data["server"] = json!(server);
    }
    data
}

/// Say `text` on stderr. The terminal may be gone, and `eprintln!` would then
/// panic in the middle of an orderly shutdown.
pub fn complain(text: &str) {
    let _ = writeln!(std::io::stderr(), "{}", printable(text));
}

/// Read on until a turn whose request failed has ended, and say whether it has.
async fn settled(thread: &CodexThread, counters: &mut Counters) -> bool {
    let end = async {
        while let Ok(event) = thread.next_event().await {
            counters.observe(&event.msg);
            if matches!(
                event.msg,
                EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_)
            ) {
                return true;
            }
        }
        false
    };
    timeout(SETTLES, end).await.unwrap_or(false)
}

/// Stop the turn if it is `running`. Unless `keep_background` is set, also
/// stop every command and the servers commands left running. With it set they
/// stay for the shutdown, which stops running commands and hands the servers
/// over. The turn's last events, such as its usage, still go to `counters`.
pub async fn interrupt(
    thread: &CodexThread,
    running: bool,
    keep_background: bool,
    counters: &mut Counters,
) {
    let drain = async {
        // A turn that already ended has nothing to interrupt or drain.
        if running {
            thread.submit(Op::Interrupt).await?;
        }
        if !keep_background {
            thread.submit(Op::CleanBackgroundTerminals).await?;
        }
        if running {
            loop {
                let msg = thread.next_event().await?.msg;
                counters.observe(&msg);
                if matches!(
                    msg,
                    EventMsg::TurnAborted(_)
                        | EventMsg::TurnComplete(_)
                        | EventMsg::ShutdownComplete
                ) {
                    break;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    };
    if !matches!(timeout(Duration::from_secs(3), drain).await, Ok(Ok(()))) {
        complain("the turn did not stop in time, so its last events may be missing");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_started_says_whether_commands_can_run_in_their_sandbox() {
        let id = ThreadId::new();
        assert_eq!(
            started(&id, "own", None, None, Some(true)),
            json!({"thread_id": id, "profile": "own", "sandbox": "ok"})
        );
        assert_eq!(
            started(&id, "own", Some(0.5), None, Some(false)),
            json!({"thread_id": id, "profile": "own", "sandbox": "unavailable", "temperature": 0.5})
        );
        // Nor does it say where the model's server is, but for one on the person's network.
        assert_eq!(
            started(&id, "own", None, None, None),
            json!({"thread_id": id, "profile": "own"})
        );
        assert_eq!(
            started(&id, "own", None, Some("another machine"), None),
            json!({"thread_id": id, "profile": "own", "server": "another machine"})
        );
    }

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

    #[test]
    fn printable_escapes_terminal_controls_and_hidden_characters() {
        let text = "ok\tline\n\u{1b}]52;c;eA==\u{7}\r\u{9b}rm \u{202e}txt.exe\u{200b}\u{e0041}";
        assert_eq!(
            printable(text),
            "ok\tline\n\\u{1b}]52;c;eA==\\u{7}\\u{d}\\u{9b}rm \\u{202e}txt.exe\\u{200b}\\u{e0041}"
        );
        assert_eq!(printable("naïve 日本語 \"q\" \\"), "naïve 日本語 \"q\" \\");
        // Joiners shape emoji and scripts such as Persian, so they stay.
        assert_eq!(
            printable("👩\u{200d}💻 می\u{200c}خواهم"),
            "👩\u{200d}💻 می\u{200c}خواهم"
        );
    }

    #[test]
    fn a_failed_request_names_its_kind_and_when_to_try_again() {
        let failed = |value| -> anyhow::Error {
            RequestFailed(serde_json::from_value(value).unwrap()).into()
        };
        let busy = failed(json!({
            "message": "busy",
            "codex_error_info": {"response_too_many_failed_attempts": {"http_status_code": 429}},
            "retry_at": 1_798_300_000,
        }));
        let whole = json!({
            "message": "busy", "denied": false, "counters": {},
            "cause": "busy", "retry_at": 1_798_300_000,
        });
        assert_eq!(ending(&busy, false, json!({}), None), whole);
        let key = failed(json!({"message": "no", "codex_error_info": "unauthorized"}));
        let whole = json!({"message": "no", "denied": true, "counters": {}, "cause": "key"});
        assert_eq!(ending(&key, true, json!({}), None), whole);
        // What is not the server's doing has no such cause.
        let other = anyhow::anyhow!("the model returned an empty answer");
        let said = ending(&other, false, json!({}), None);
        assert!(said.get("cause").is_none() && said.get("retry_at").is_none());
    }

    #[test]
    fn a_retry_says_how_long_it_waits() {
        let event = |value| serde_json::from_value::<StreamErrorEvent>(value).unwrap();
        let (data, line) = retrying(event(json!({
            "message": "Reconnecting... 1/4", "additional_details": "the server answered 429",
            "retry_delay_ms": 27_400, "retry_attempt": 1, "retry_limit": 4,
        })));
        assert_eq!(
            data,
            json!({
                "message": "Reconnecting... 1/4: the server answered 429",
                "wait_ms": 27_400, "attempt": 1, "limit": 4,
            })
        );
        assert_eq!(line, "the server answered 429 · retrying in 28s (1/4)");
        let old = json!({"message": "Reconnecting... 1/4", "additional_details": "reset"});
        let (data, line) = retrying(event(old));
        assert_eq!(data, json!({"message": "Reconnecting... 1/4: reset"}));
        assert_eq!(line, "Reconnecting... 1/4: reset");
    }

    #[test]
    fn a_signal_cancels_and_names_itself() {
        let err = Stop::Signal("SIGTERM").into_error();
        assert!(matches!(
            err.downcast_ref::<Outcome>(),
            Some(Outcome::Cancelled)
        ));
        assert_eq!(err.to_string(), "stopped by SIGTERM");
        assert!(matches!(
            Stop::CtrlC.into_error().downcast_ref::<Outcome>(),
            Some(Outcome::Cancelled)
        ));
    }
}
