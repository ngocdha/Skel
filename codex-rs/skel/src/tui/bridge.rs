//! What Core says becomes what the interface shows, and what the person wants becomes what is
//! asked of Core. Nothing here waits or touches the thread: it takes one event or request, and
//! says what is to be done. So `model.rs` can run this code in every order Core allows.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;

use anyhow::bail;
use codex_core_api::EventMsg;
use codex_core_api::TurnInputSubmission;
use codex_protocol::items::ContextCompactionKind;
use codex_protocol::items::TurnItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::Event as CoreEvent;
use codex_protocol::protocol::ExecApprovalRequestEvent;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::ExecCommandStatus;
use codex_protocol::protocol::FileChange;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::protocol::TokenUsageInfo;
use codex_protocol::request_permissions::RequestPermissionsEvent;
use serde_json::Value;
use skel_tui::Ask;
use skel_tui::Change;
use skel_tui::Compacted;
use skel_tui::Edit;
use skel_tui::End;
use skel_tui::Event;
use skel_tui::Finish;
use skel_tui::Request;
use skel_tui::Subject;
use skel_tui::Tool;
use skel_tui::Usage;

/// What an approval's answer goes to.
#[derive(Clone, Debug)]
enum Waiting {
    Command {
        id: String,
        turn_id: String,
        call_id: String,
    },
    Patch {
        id: String,
    },
    Permissions(Box<RequestPermissionsEvent>),
}

/// How far a call got, by what Core said of it.
#[derive(Clone, Debug)]
enum Call {
    /// Known only from the model's request: its output ends it.
    Asked { tool: Tool },
    /// Core reports its beginning and end itself.
    Reported(Reported),
    /// A stop caught it before Core said it began, and it was shown as stopped. Core can still
    /// tell of it.
    Cut,
}

#[derive(Clone, Debug, Default)]
struct Reported {
    running: bool,
    /// The model went on without waiting for it to end.
    background: bool,
    /// The ID its process is stopped by.
    process: Option<i32>,
    /// How it ended, by the result of its call. Core's own word comes with more of the output,
    /// and most often first.
    returned: Option<Finish>,
}

/// A message Core took.
#[derive(Clone, Debug)]
struct Told {
    turn: String,
    text: String,
    /// It began the turn, which reads it whatever happens. The same words can be said again
    /// before it does, so it is told apart by its place.
    began: bool,
}

/// What is to be done, in order.
#[derive(Clone, Debug)]
pub(super) enum Step {
    Show(Event),
    /// Core starts a turn with it, or gives it to the one running. [`Bridge::said`] takes which.
    Say(String),
    Interrupt,
    /// [`Bridge::compacts`] takes the turn that does it.
    Compact,
    Command {
        id: String,
        turn_id: String,
        decision: ReviewDecision,
    },
    Patch {
        id: String,
        decision: ReviewDecision,
    },
    Permissions {
        request: Box<RequestPermissionsEvent>,
        allow: bool,
    },
    /// The command with this process ends.
    Stop(i32),
}

#[derive(Clone, Debug, Default)]
pub(super) struct Bridge {
    /// What is yet to be done.
    pub(super) steps: VecDeque<Step>,
    /// The turn whose events are taken now.
    turn: Option<String>,
    /// A turn Core said it starts, before its first event.
    expected: Option<String>,
    /// Core can start a turn before it says that the one before is complete. The events of such
    /// turns wait here for that end.
    later: BTreeSet<String>,
    held: Vec<CoreEvent>,
    /// The turn that only compacts, which answers nothing.
    compaction: Option<String>,
    /// The calls, by the names given here. A provider can use a call ID again in a later step,
    /// while the command of the earlier one still runs.
    calls: BTreeMap<String, Call>,
    /// The name of the latest call with an ID, and of the call that a process is for.
    named: BTreeMap<String, String>,
    processes: BTreeMap<i32, String>,
    next_call: u64,
    /// The commands started, by the session ID `wait_command` names them with.
    commands: BTreeMap<String, String>,
    /// What was said and Core has not told as read yet, oldest first.
    unread: Vec<Told>,
    approvals: BTreeMap<u64, Waiting>,
    /// Calls the person said no to. Core reports some of them as failures.
    denied: BTreeSet<String>,
    next_approval: u64,
    /// The error the turn already showed.
    failure: Option<String>,
    /// The processes that `wait_command` calls wait for, by call ID.
    waits: BTreeMap<String, i32>,
}

impl Bridge {
    /// Whether a turn runs, or is about to.
    pub(super) fn running(&self) -> bool {
        self.turn.is_some() || self.expected.is_some() || !self.held.is_empty()
    }

    /// A name for a call that begins with this ID.
    fn name(&mut self, call_id: String) -> String {
        self.next_call += 1;
        let name = format!("{call_id} {}", self.next_call);
        self.named.insert(call_id, name.clone());
        name
    }

    /// The name of the call that Core means now by this ID.
    fn named(&self, call_id: String) -> String {
        self.named.get(&call_id).cloned().unwrap_or(call_id)
    }

    fn show(&mut self, event: Event) {
        self.steps.push_back(Step::Show(event));
    }

    pub(super) fn request(&mut self, request: Request) {
        match request {
            Request::Say(text) => self.steps.push_back(Step::Say(text)),
            Request::Interrupt => self.steps.push_back(Step::Interrupt),
            Request::Compact => self.steps.push_back(Step::Compact),
            Request::Answer { id, allow, why } => {
                if let Some(waiting) = self.approvals.remove(&id) {
                    self.answer(waiting, allow, why);
                }
            }
            Request::Alert(_) | Request::Resting(_) | Request::Quit | Request::Lost => {}
        }
    }

    /// What became of a [`Step::Say`].
    pub(super) fn said(&mut self, text: String, outcome: Result<TurnInputSubmission, String>) {
        let why = match outcome {
            Ok(TurnInputSubmission::Steered { turn_id: turn, .. }) => {
                let began = false;
                self.unread.push(Told { turn, text, began });
                return;
            }
            Ok(TurnInputSubmission::Started { turn_id: turn, .. }) => {
                self.expected = Some(turn.clone());
                let began = true;
                self.unread.push(Told { turn, text, began });
                return;
            }
            // Only what one agent tells another.
            Ok(TurnInputSubmission::Accepted) => return,
            Ok(TurnInputSubmission::NotSubmitted { reason }) => {
                format!("the message was not sent: {reason:?}")
            }
            Err(err) => format!("the message was not sent: {err}"),
        };
        self.show(Event::Refused { text, why });
    }

    pub(super) fn compacts(&mut self, turn: String) {
        self.expected = Some(turn.clone());
        self.compaction = Some(turn);
    }

    fn answer(&mut self, waiting: Waiting, allow: bool, why: Option<String>) {
        let decision = match (allow, why) {
            (true, _) => ReviewDecision::Approved,
            (false, None) => ReviewDecision::denied("skel: denied"),
            (false, Some(why)) => {
                ReviewDecision::denied(format!("skel: denied. The user said: {why}"))
            }
        };
        self.steps.push_back(match waiting {
            Waiting::Command {
                id,
                turn_id,
                call_id,
            } => {
                if !allow {
                    self.denied.insert(self.named(call_id));
                }
                Step::Command {
                    id,
                    turn_id,
                    decision,
                }
            }
            Waiting::Patch { id } => Step::Patch { id, decision },
            Waiting::Permissions(request) => Step::Permissions { request, allow },
        });
    }

    fn ask(&mut self, waiting: Waiting, title: &str, subject: Subject, facts: Value) {
        self.next_approval += 1;
        let id = self.next_approval;
        self.approvals.insert(id, waiting);
        self.show(Event::Ask(Ask {
            id,
            title: title.to_string(),
            subject,
            facts: shown_facts(facts),
        }));
    }

    pub(super) fn event(&mut self, event: CoreEvent) -> anyhow::Result<()> {
        let starts = matches!(event.msg, EventMsg::TurnStarted(_));
        if starts && self.turn.as_ref().is_some_and(|turn| *turn != event.id) {
            self.later.insert(event.id.clone());
        }
        if self.later.contains(&event.id) {
            self.held.push(event);
            return Ok(());
        }
        self.take(event)?;
        if self.turn.is_none() {
            self.later.clear();
            for event in std::mem::take(&mut self.held) {
                self.event(event)?;
            }
        }
        Ok(())
    }

    fn take(&mut self, CoreEvent { id: turn, msg }: CoreEvent) -> anyhow::Result<()> {
        match msg {
            EventMsg::TurnStarted(_) => {
                self.expected.take_if(|expected| *expected == turn);
                self.turn = Some(turn);
                self.failure = None;
                self.show(Event::TurnStarted);
            }
            EventMsg::UserMessage(e) => {
                let mut unread = self.unread.iter();
                if let Some(at) = unread.position(|t| t.turn == turn && t.text == e.message) {
                    self.unread.remove(at);
                }
                self.show(Event::Heard(e.message));
            }
            EventMsg::ReasoningContentDelta(e) => self.show(Event::Thinking(e.delta)),
            EventMsg::ReasoningRawContentDelta(e) => self.show(Event::Thinking(e.delta)),
            EventMsg::AgentReasoningSectionBreak(_) => {
                self.show(Event::Thinking("\n\n".into()));
            }
            EventMsg::AgentMessageContentDelta(e) => self.show(Event::Text(e.delta)),
            EventMsg::AgentMessage(e) => self.show(Event::Answer(e.message)),
            EventMsg::RawResponseItem(e) => self.item(e.item),
            EventMsg::ExecCommandBegin(e) => {
                // Waiting on a running command is a call of its own, which its request shows.
                if e.source != ExecCommandSource::UnifiedExecInteraction {
                    let command = command_text(&e.command);
                    let process = e.process_id.as_ref().and_then(|id| id.parse().ok());
                    if let Some(session) = e.process_id {
                        self.commands.insert(session, command.clone());
                    }
                    let name = self.named(e.call_id);
                    if let Some(process) = process {
                        self.processes.insert(process, name.clone());
                    }
                    self.reported(name, Tool::Run { command }, process);
                }
            }
            EventMsg::ExecCommandOutputDelta(e) => {
                let text = String::from_utf8_lossy(&e.chunk).into_owned();
                let id = self.named(e.call_id);
                self.show(Event::Output { id, text });
            }
            EventMsg::ExecCommandEnd(e) => {
                if e.source == ExecCommandSource::UnifiedExecInteraction {
                    return Ok(());
                }
                let finish = match e.status {
                    ExecCommandStatus::Declined => Finish::Declined,
                    ExecCommandStatus::Completed | ExecCommandStatus::Failed => Finish::Ran {
                        code: e.exit_code,
                        output: e.aggregated_output,
                        millis: u64::try_from(e.duration.as_millis()).unwrap_or(u64::MAX),
                    },
                };
                let process = e.process_id.as_ref().and_then(|id| id.parse().ok());
                let name = process.and_then(|process: i32| self.processes.remove(&process));
                let name = name.unwrap_or_else(|| self.named(e.call_id));
                self.finished(name, finish);
            }
            EventMsg::PatchApplyBegin(e) => {
                let changes = changes(&e.changes);
                let name = self.named(e.call_id);
                self.reported(name, Tool::Patch { changes }, None);
            }
            EventMsg::PatchApplyEnd(e) => {
                let finish = match e.status {
                    PatchApplyStatus::Completed => Finish::Patched,
                    PatchApplyStatus::Declined => Finish::Declined,
                    PatchApplyStatus::Failed => {
                        let why = [e.stderr, e.stdout];
                        let why = why.into_iter().find(|text| !text.trim().is_empty());
                        Finish::Failed(why.unwrap_or_else(|| "the patch did not apply".into()))
                    }
                };
                // The end can name what the beginning did not.
                let name = self.named(e.call_id);
                if !matches!(self.calls.get(&name), Some(Call::Reported(_))) {
                    let changes = changes(&e.changes);
                    self.reported(name.clone(), Tool::Patch { changes }, None);
                }
                self.finished(name, finish);
            }
            EventMsg::ExecApprovalRequest(e) => self.command_approval(&e)?,
            EventMsg::ApplyPatchApprovalRequest(e) => {
                let mut facts = serde_json::to_value(&e)?;
                remove(&mut facts, &["changes"]);
                let title = match e.changes.len() {
                    1 => "Change this file?",
                    _ => "Change these files?",
                };
                let subject = Subject::Changes(changes(&e.changes));
                self.ask(Waiting::Patch { id: e.call_id }, title, subject, facts);
            }
            EventMsg::RequestPermissions(e) => {
                let facts = serde_json::to_value(&e)?;
                let waiting = Waiting::Permissions(Box::new(e));
                let title = "Allow this for the rest of the turn?";
                self.ask(waiting, title, Subject::Facts, facts);
            }
            EventMsg::TokenCount(e) => {
                if let Some(info) = &e.info {
                    self.show(Event::Usage(tokens(info)));
                }
            }
            EventMsg::ItemStarted(e) => {
                if matches!(e.item, TurnItem::ContextCompaction(_)) {
                    self.show(Event::Compacting);
                }
            }
            // Core also sends the legacy ContextCompacted for this item.
            EventMsg::ItemCompleted(e) => {
                if let TurnItem::ContextCompaction(item) = e.item {
                    self.show(Event::Compacted(match item.kind {
                        Some(ContextCompactionKind::Checkpoint) => Compacted::Checkpoint,
                        Some(ContextCompactionKind::Masked) => Compacted::Masked,
                        Some(ContextCompactionKind::Summary) | None => Compacted::Summary,
                    }));
                }
            }
            EventMsg::StreamError(e) => {
                let mut why = e.message;
                if let Some(details) = e.additional_details {
                    why = format!("{why}: {details}");
                }
                self.show(Event::Retrying(why));
            }
            EventMsg::Warning(e) => self.show(Event::Note(format!("warning: {}", e.message))),
            EventMsg::Error(e) => {
                // A turn that cannot start says only this.
                self.expected.take_if(|expected| *expected == turn);
                self.show(Event::Error(e.message.clone()));
                self.failure = Some(e.message);
            }
            EventMsg::TurnAborted(e) => {
                if let Some(error) = e.error {
                    self.fail(error.message);
                }
                let end = match self.failure {
                    Some(_) => End::Failed,
                    None => End::Stopped,
                };
                self.stop_commands();
                self.ended(&turn, end);
            }
            EventMsg::TurnComplete(e) => {
                if let Some(error) = e.error {
                    self.fail(error.message);
                }
                let said = e.last_agent_message.is_some_and(|m| !m.trim().is_empty());
                let end = match self.failure {
                    Some(_) => End::Failed,
                    None => End::Done,
                };
                if end == End::Done && !said && self.compaction.as_ref() != Some(&turn) {
                    self.show(Event::Note("the model returned an empty answer".into()));
                }
                self.ended(&turn, end);
            }
            // The connection it was for is gone, and nothing takes an answer any more.
            EventMsg::NetworkApprovalResolved { approval_id } => {
                let gone: Vec<u64> = self
                    .approvals
                    .iter()
                    .filter(|(_, waiting)| matches!(waiting, Waiting::Command { id, .. } if *id == approval_id))
                    .map(|(id, _)| *id)
                    .collect();
                for id in gone {
                    self.approvals.remove(&id);
                    self.show(Event::Withdrawn { id });
                }
            }
            EventMsg::PermissionReplyError { message } => bail!("{message}"),
            EventMsg::RequestUserInput(_) => bail!("unsupported question tool"),
            EventMsg::DynamicToolCallRequest(_) => bail!("unsupported dynamic tool"),
            EventMsg::ElicitationRequest(_) => bail!("unsupported MCP elicitation"),
            _ => {}
        }
        Ok(())
    }

    fn command_approval(&mut self, e: &ExecApprovalRequestEvent) -> anyhow::Result<()> {
        let waiting = Waiting::Command {
            id: e.effective_approval_id(),
            turn_id: e.turn_id.clone(),
            call_id: e.call_id.clone(),
        };
        // Without an approve option there is nothing to ask.
        if !e
            .effective_available_decisions()
            .contains(&ReviewDecision::Approved)
        {
            let why = "a request that cannot be approved here was denied";
            self.show(Event::Note(why.into()));
            self.answer(waiting, false, None);
            return Ok(());
        }
        let mut facts = serde_json::to_value(e)?;
        remove(
            &mut facts,
            &[
                "command",
                "parsed_cmd",
                "available_decisions",
                // Rules this answer could also add. It never does.
                "proposed_execpolicy_amendment",
                "proposed_network_policy_amendments",
            ],
        );
        let title = if e.network_approval_context.is_some() {
            "Allow this network access?"
        } else {
            match e.kind {
                codex_protocol::approvals::ExecApprovalKind::WriteStdin => {
                    "Send this to the running command?"
                }
                _ => "Run this command?",
            }
        };
        let subject = Subject::Command(command_text(&e.command));
        self.ask(waiting, title, subject, facts);
        Ok(())
    }

    /// Core reports this call itself from here on.
    fn reported(&mut self, id: String, tool: Tool, process: Option<i32>) {
        if matches!(self.calls.get(&id), Some(Call::Cut)) {
            return;
        }
        let call = Reported {
            running: true,
            process,
            ..Reported::default()
        };
        self.calls.insert(id.clone(), Call::Reported(call));
        self.show(Event::Started { id, tool });
    }

    fn finished(&mut self, id: String, finish: Finish) {
        let ended = Call::Reported(Reported::default());
        if !matches!(self.calls.insert(id.clone(), ended), Some(Call::Cut)) {
            self.show(Event::Finished { id, finish });
        }
    }

    /// Core ends an aborted turn without its command, which would go on unseen. Stop
    /// each one the turn was still waiting for, and leave the servers that earlier
    /// calls left running.
    fn stop_commands(&mut self) {
        for call in self.calls.values() {
            if let Call::Reported(Reported {
                running: true,
                background: false,
                process: Some(process),
                ..
            }) = call
            {
                self.steps.push_back(Step::Stop(*process));
            }
        }
        for process in self.waits.values() {
            self.steps.push_back(Step::Stop(*process));
        }
    }

    fn fail(&mut self, message: String) {
        if self.failure.as_ref() != Some(&message) {
            self.show(Event::Error(message.clone()));
        }
        self.failure = Some(message);
    }

    fn ended(&mut self, turn: &str, end: End) {
        // Core has yet to say how these ended, but the turn did not leave them running.
        let returned = self.calls.iter_mut().filter_map(|(id, call)| match call {
            Call::Reported(call) if call.running => Some((id.clone(), call.returned.take()?)),
            _ => None,
        });
        for (id, finish) in returned.collect::<Vec<_>>() {
            self.finished(id, finish);
        }
        self.turn = None;
        self.expected.take_if(|expected| *expected == turn);
        self.waits.clear();
        self.approvals.clear();
        self.denied.clear();
        // Commands in the background still end, each under its call's ID.
        self.calls.retain(|_, call| match call {
            Call::Asked { .. } => false,
            Call::Reported(call) => call.running,
            Call::Cut => true,
        });
        let unread = self.unread.extract_if(.., |told| told.turn == turn);
        let unread = unread.filter(|told| !told.began).map(|told| told.text);
        let unread = unread.collect();
        self.show(Event::TurnEnded { end, unread });
    }

    /// An item the model wrote or was given. It shows the calls Core does not
    /// report itself: a read, a wait, and any that ended before it began.
    fn item(&mut self, item: ResponseItem) {
        match item {
            ResponseItem::FunctionCall {
                name,
                arguments,
                call_id,
                ..
            } => {
                let call_id = self.name(call_id);
                if let Some(process) = waited_for(&name, &arguments) {
                    self.waits.insert(call_id.clone(), process);
                }
                let tool = asked_tool(&name, &arguments, &self.commands);
                // A command and a patch are shown once Core says they began.
                if matches!(name.as_str(), "read" | "wait_command" | "write_stdin") {
                    self.show(Event::Started {
                        id: call_id.clone(),
                        tool: tool.clone(),
                    });
                }
                self.calls.insert(call_id, Call::Asked { tool });
            }
            ResponseItem::CustomToolCall { name, call_id, .. } => {
                let call_id = self.name(call_id);
                let detail = String::new();
                let tool = Tool::Other { name, detail };
                self.calls.insert(call_id, Call::Asked { tool });
            }
            ResponseItem::FunctionCallOutput {
                call_id: Some(id),
                output,
                ..
            } => {
                let name = self.named(id);
                self.output(name, &output);
            }
            ResponseItem::CustomToolCallOutput {
                call_id, output, ..
            } => {
                let name = self.named(call_id);
                self.output(name, &output);
            }
            _ => {}
        }
    }

    fn output(&mut self, id: String, output: &FunctionCallOutputPayload) {
        let text = output.body.to_text().unwrap_or_default();
        // A call that a stop cuts off returns too. What it waited for is about to be stopped.
        let cut = cut_off(&text);
        if !cut {
            self.waits.remove(&id);
        }
        if let Some(Call::Reported(call)) = self.calls.get_mut(&id) {
            if !call.running || cut {
                return;
            }
            if goes_on(&text) {
                call.background = true;
                self.show(Event::Background { id });
            } else if call.process.is_some() {
                call.returned = Some(ran(&text));
            }
            return;
        }
        if let Some(Call::Asked { tool }) = self.calls.remove(&id) {
            let said = command_output(&text).to_string();
            // A checkpoint is told when it is installed.
            let quiet = matches!(&tool, Tool::Other { name, .. } if name == CHECKPOINT);
            if quiet && output.success != Some(false) {
                return;
            }
            let finish = match &tool {
                _ if self.denied.remove(&id) => Finish::Declined,
                _ if cut || never_ran(&text) => Finish::Stopped(String::new()),
                _ if output.success == Some(false) => Finish::Failed(said),
                Tool::Read { .. } => read_finish(&text),
                Tool::Other { name, .. } if WAITS.contains(&name.as_str()) => Finish::Done(said),
                // A command or a patch that never began.
                _ => Finish::Failed(said),
            };
            if cut && matches!(tool, Tool::Run { .. }) {
                self.calls.insert(id.clone(), Call::Cut);
            }
            self.show(Event::Started {
                id: id.clone(),
                tool,
            });
            self.show(Event::Finished { id, finish });
        }
    }
}

/// What stands above a command's output in a tool result.
fn header(result: &str) -> Option<&str> {
    result.split_once("\nOutput:\n").map(|(header, _)| header)
}

/// Whether a call returned only because the turn was stopped, by Core's words for that.
fn cut_off(result: &str) -> bool {
    if header(result).is_some() {
        return false;
    }
    let result = command_output(result);
    result.starts_with("aborted by user after ")
        || result.starts_with("Wall time: ") && result.ends_with("\naborted by user")
}

/// Whether a call was let go before it began: the turn was stopped, or it was told something
/// that it reads first. In that case it goes on, so nothing is to be stopped.
fn never_ran(result: &str) -> bool {
    command_output(result) == "aborted before dispatch"
}

/// Whether a call returned before its command ended.
fn goes_on(result: &str) -> bool {
    header(result).is_some_and(|header| header.contains(" running with session ID "))
}

/// How a command ended, by its call's result.
fn ran(result: &str) -> Finish {
    let output = command_output(result).to_string();
    let value = |name: &str| {
        let mut lines = header(result)?.lines();
        lines.find_map(|line| line.strip_prefix(name))
    };
    let Some(code) = value("Process exited with code ").and_then(|code| code.parse().ok()) else {
        return Finish::Failed(output);
    };
    let took = value("Wall time: ").and_then(|took| took.strip_suffix(" seconds"));
    let took = took.and_then(|took| took.parse().ok()).unwrap_or(0.0);
    let millis = std::time::Duration::try_from_secs_f64(took).unwrap_or_default();
    Finish::Ran {
        code,
        output,
        millis: u64::try_from(millis.as_millis()).unwrap_or(u64::MAX),
    }
}

/// The process a `wait_command` call waits for. The tool's session ID is the process's.
fn waited_for(name: &str, arguments: &str) -> Option<i32> {
    if !matches!(name, "wait_command" | "write_stdin") {
        return None;
    }
    let args: Value = serde_json::from_str(arguments).ok()?;
    let id = &args["session_id"];
    let id = id.as_i64().or_else(|| id.as_str()?.parse().ok())?;
    i32::try_from(id).ok()
}

/// What `wait_command` can do, as the interface names it.
const WAITS: [&str; 3] = ["Wait", "Send", "Stop"];

const CHECKPOINT: &str = "Checkpoint";

/// What a command printed, out of a tool result: without the header above it and
/// the context meter Skel adds under it for the model.
fn command_output(result: &str) -> &str {
    let output = result
        .split_once("\nOutput:\n")
        .map_or(result, |(_, output)| output)
        .trim_end();
    match output.rsplit_once('\n') {
        Some((output, meter)) if is_meter(meter) => output,
        None if is_meter(output) => "",
        _ => output,
    }
}

fn is_meter(line: &str) -> bool {
    line.starts_with("context: ") && line.contains(" tokens (")
}

/// What a call does, from the model's own arguments.
fn asked_tool(name: &str, arguments: &str, commands: &BTreeMap<String, String>) -> Tool {
    let args: Value = serde_json::from_str(arguments).unwrap_or_default();
    let text = |key: &str| args[key].as_str().map(str::to_string);
    let other = |detail: Option<String>| Tool::Other {
        name: name.to_string(),
        detail: detail.unwrap_or_else(|| arguments.to_string()),
    };
    match name {
        "read" => match text("path") {
            Some(path) => Tool::Read {
                path,
                offset: args["offset"].as_u64(),
                limit: args["limit"].as_u64(),
            },
            None => other(None),
        },
        "exec_command" => match text("cmd") {
            Some(command) => Tool::Run { command },
            None => other(None),
        },
        "wait_command" | "write_stdin" => {
            let input = text("input")
                .or(text("chars"))
                .filter(|text| !text.is_empty());
            let [wait, send, stop] = WAITS;
            let session = match &args["session_id"] {
                Value::String(id) => id.clone(),
                id => id.to_string(),
            };
            let command = commands.get(&session).cloned();
            let command = command.unwrap_or_else(|| format!("session {session}"));
            let (name, detail) = match input {
                _ if args["stop"] == true => (stop, command),
                Some(input) => (send, format!("{input:?} to {command}")),
                None => (wait, command),
            };
            Tool::Other {
                name: name.to_string(),
                detail,
            }
        }
        "checkpoint" => Tool::Other {
            name: CHECKPOINT.to_string(),
            detail: String::new(),
        },
        _ => other(None),
    }
}

/// How much a read returned: `120 lines`, or its note about an image.
fn read_finish(text: &str) -> Finish {
    let page: Option<Value> = serde_json::from_str(text).ok();
    let content = page
        .as_ref()
        .and_then(|page| page["content"].as_str())
        .unwrap_or(text);
    let lines = content
        .lines()
        .filter(|line| !line.starts_with("[More lines: ") && *line != "[End of file]")
        .filter(|line| !is_meter(line))
        .count();
    Finish::Read(match lines {
        1 => "1 line".to_string(),
        lines => format!("{lines} lines"),
    })
}

/// A command as the model wrote it: the script of a shell call, else its words
/// quoted where a shell would need it.
fn command_text(command: &[String]) -> String {
    if let [shell, flag, script] = command {
        let name = shell.rsplit('/').next().unwrap_or_default();
        if matches!(name, "sh" | "bash" | "zsh") && matches!(flag.as_str(), "-c" | "-lc") {
            return script.clone();
        }
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c);
    let words = command.iter().map(|word| {
        if !word.is_empty() && word.chars().all(plain) {
            word.clone()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    });
    words.collect::<Vec<_>>().join(" ")
}

fn changes(changes: &HashMap<std::path::PathBuf, FileChange>) -> Vec<Change> {
    let mut changes: Vec<Change> = changes
        .iter()
        .map(|(path, change)| {
            let (edit, moved_to) = match change {
                FileChange::Add { content } => (Edit::Added(content.clone()), None),
                FileChange::Delete { content } => (Edit::Removed(content.clone()), None),
                FileChange::Update {
                    unified_diff,
                    move_path,
                } => (Edit::Changed(unified_diff.clone()), move_path.clone()),
            };
            Change {
                path: path.clone(),
                moved_to,
                edit,
            }
        })
        .collect();
    changes.sort_by(|a, b| a.path.cmp(&b.path));
    changes
}

fn remove(facts: &mut Value, keys: &[&str]) {
    if let Some(facts) = facts.as_object_mut() {
        facts.retain(|key, _| !keys.contains(&key.as_str()));
    }
}

/// Every fact of a request that is set, under its own name. Only the IDs and the
/// time, which say nothing of what is allowed, are left out: a field this does not
/// know is shown rather than hidden.
fn shown_facts(facts: Value) -> Vec<(String, String)> {
    let hidden: HashSet<&str> = ["call_id", "turn_id", "approval_id", "started_at_ms"].into();
    let Value::Object(facts) = facts else {
        return vec![];
    };
    facts
        .into_iter()
        .filter(|(key, value)| !hidden.contains(key.as_str()) && !value.is_null())
        .filter(|(key, value)| !(key == "kind" && value == "command"))
        .filter(|(key, value)| !(key == "environmentId" && value == "local"))
        .map(|(key, value)| {
            let text = match value {
                Value::String(text) => text,
                value => value.to_string(),
            };
            (key.replace('_', " "), text)
        })
        .collect()
}

pub(super) fn tokens(info: &TokenUsageInfo) -> Usage {
    let count = |tokens: i64| u64::try_from(tokens).unwrap_or(0);
    let total = &info.total_token_usage;
    Usage {
        input: count(total.input_tokens),
        cached: count(total.cached_input_tokens),
        output: count(total.output_tokens),
        context: count(info.last_token_usage.total_tokens),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_reads_as_it_was_written() {
        let text = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(ToString::to_string).collect();
            command_text(&words)
        };
        assert_eq!(text(&["/bin/zsh", "-lc", "a && b"]), "a && b");
        assert_eq!(text(&["rm", "a b", "it's", ""]), r"rm 'a b' 'it'\''s' ''");
        // Any other program that takes `-c` keeps its name.
        assert_eq!(text(&["python3", "-c", "x"]), "python3 -c x");
    }

    #[test]
    fn a_request_hides_no_fact_it_does_not_know() {
        let facts = shown_facts(json!({
            "call_id": "1", "started_at_ms": 5, "kind": "command", "reason": null,
            "cwd": "/w", "new_field": {"root": true},
        }));
        assert_eq!(
            facts,
            [
                ("cwd".to_string(), "/w".to_string()),
                ("new field".into(), r#"{"root":true}"#.into())
            ]
        );
        let stdin = shown_facts(json!({"kind": "write_stdin"}));
        assert_eq!(stdin, [("kind".into(), "write_stdin".into())]);
    }

    #[test]
    fn a_wait_names_its_command_and_shows_only_what_it_printed() {
        let commands = BTreeMap::from([("7".to_string(), "make serve".to_string())]);
        let shown = |arguments: &str| match asked_tool("wait_command", arguments, &commands) {
            Tool::Other { name, detail } => format!("{name}({detail})"),
            other => panic!("{other:?}"),
        };
        assert_eq!(shown(r#"{"session_id":7,"wait":1000}"#), "Wait(make serve)");
        assert_eq!(shown(r#"{"session_id":7,"stop":true}"#), "Stop(make serve)");
        assert_eq!(
            shown(r#"{"session_id":"8","input":"y\n"}"#),
            r#"Send("y\n" to session 8)"#
        );
        let result = "Wall time: 1 s\nOutput:\nready\ncontext: 9 of 99 tokens (9%)";
        assert_eq!(command_output(result), "ready");
        assert_eq!(
            command_output("Output:\ncontext: fine"),
            "Output:\ncontext: fine"
        );
    }

    #[test]
    fn a_result_says_how_its_command_ended() {
        let meter = "\ncontext: 9 of 99 tokens (9%)";
        let ended =
            "Chunk ID: a1\nWall time: 1.2500 seconds\nProcess exited with code 3\nOutput:\nno";
        let expected = Finish::Ran {
            code: 3,
            output: "no".into(),
            millis: 1250,
        };
        assert_eq!(ran(&format!("{ended}{meter}")), expected);
        let failed = "exec_command failed: no shell";
        assert_eq!(ran(failed), Finish::Failed(failed.into()));
        for (result, on, cut) in [
            (ended, false, false),
            (
                "Wall time: 1 seconds\nProcess running with session ID 7\nOutput:\n",
                true,
                false,
            ),
            ("Wall time: 1.0 seconds\naborted by user", false, true),
            ("aborted by user after 1.0s", false, true),
            ("aborted before dispatch", false, false),
            // What a command prints says nothing of the call.
            (
                "Wall time: 1 seconds\nProcess exited with code 0\nOutput:\naborted by user after 1s running with session ID 7",
                false,
                false,
            ),
        ] {
            let metered = format!("{result}{meter}");
            assert_eq!(
                (goes_on(&metered), cut_off(&metered)),
                (on, cut),
                "{result}"
            );
        }
    }

    #[test]
    fn a_read_is_told_by_its_lines() {
        let lines = |text: &str| match read_finish(text) {
            Finish::Read(said) => said,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            lines(r#"{"content":"1: a\n2: b\n","next_offset":3}"#),
            "2 lines"
        );
        assert_eq!(
            lines("1\ta\n[End of file]\ncontext: 9 of 99 tokens (9%)"),
            "1 line"
        );
        assert_eq!(
            lines("1: a\n[More lines: continue with offset=2]"),
            "1 line"
        );
    }
}
