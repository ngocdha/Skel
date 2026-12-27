//! A Stateright model of one conversation between Skel and Claude Code.
//!
//! The fixtures play the orders someone listed. This model tries every order of
//! the same events within a small bound. All of Skel's side is the real `Flow`,
//! given the real JSON. Claude Code is written by hand from what 2.1.355 was seen
//! to do, so the fixtures and `verify_skel_claude_cli.py` still have to show that
//! the picture is right.
//!
//! What the model takes from Claude Code:
//! - Events and lines keep their order on each pipe, and only there.
//! - Calls are asked for one by one or together, before the answer that holds
//!   them has ended or after it.
//! - What paid for an answer is reported right after its end, and only when that
//!   changed. A round trip that Skel starts after the end comes back after it.
//! - A message queued before the last result joins the next model request.
//! - A call with wrong arguments is asked for like any other, and an error for it
//!   goes to the model as its result.
//! - The usage page comes from Claude Code's own copy, which is missing at times.
//!
//! What it leaves out: text and thinking, the tool listing, damaged or unknown
//! events, time limits, and a usage page that lags behind the account. The tests
//! in `session_tests.rs` cover the events.
use super::*;
use crate::protocol::MODEL;
use stateright::Checker;
use stateright::HasDiscoveries;
use stateright::Model;
use stateright::Property;
use std::collections::BTreeSet;
use std::collections::VecDeque;

/// How far one run of the checker goes.
#[derive(Clone, Copy, Debug)]
struct Bound {
    answers: u8,
    prompts: u8,
    steers: u8,
    stops: u8,
    rewrites: u8,
    /// Answers whose last call has wrong arguments.
    wrongs: u8,
    /// Reads of the usage page for which Claude Code has no copy.
    aways: u8,
}

const BOUND: Bound = Bound {
    answers: 4,
    prompts: 3,
    steers: 1,
    stops: 2,
    rewrites: 1,
    wrongs: 1,
    aways: 2,
};

/// How Claude Code might differ from the picture. Each must break a property,
/// or the model could not tell.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Differs {
    Never,
    /// What paid comes only after the round trip.
    LateReport,
    /// A queued message misses the request it was meant for.
    DropsQueued,
    /// The usage page says that credits are off while they pay.
    WrongPage,
    /// A result is asked for and never used, so the request never comes.
    LosesResult,
    /// Nothing says what paid.
    NoReport,
    /// A wrong call never reaches Skel. Claude Code answers it and asks the model
    /// again, as it does for a tool that does not exist.
    AnswersAlone,
}

const NOT_ON_CREDITS: &str = "no call runs from an answer that credits paid for";
const KNOWN_PAID: &str = "no answer is used or sent back before something said what paid";
const ONE_CHARGE: &str = "credits pay for nothing more once Skel has read that they paid";
const REPLIES_ONCE: &str = "each call gets its own result, once";
const SAME_HISTORY: &str = "every model request holds Skel's history, whole and in order";
const SENT_BACK: &str = "every call of a wrong answer gets an error, and none runs";
const NO_FALSE_ALARM: &str = "a step fails only over credits";
const NEVER_STUCK: &str = "a step in progress can always go on";
const FINISHED: &str = "a turn with calls ends well";
const STEERED: &str = "a message joins the turn it was sent in";
const KEPT: &str = "a prompt after stopped calls stays in the process";
const RESTARTED: &str = "a new process takes over a history with results";
const CAUGHT: &str = "credits end a turn before its calls run";
const REFUSED: &str = "a prompt is held back because credits are on";
const HELD: &str = "a prompt is held back because credits paid and the page is missing";
const REWRITTEN: &str = "a new process takes over a rewritten history";
const CORRECTED: &str = "a step uses the answer that follows a wrong one";

struct Conversation {
    bound: Bound,
    differs: Differs,
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
struct Claude {
    /// What a model request sent now would hold, one string for each part.
    held: Vec<String>,
    queued: Vec<(String, String)>,
    /// Calls of the last answer that have no result, and whether each was asked for.
    calls: Vec<(String, bool)>,
    /// A turn is open, and the model is the next to speak once no call is left.
    turn: bool,
    reported: Option<bool>,
    /// The last answer was wrong, so each of its calls is owed an error.
    wrong: bool,
    /// The next read of the usage page finds no copy.
    away: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct State {
    /// None while no process runs.
    flow: Option<Flow>,
    claude: Claude,
    to_claude: VecDeque<Value>,
    to_skel: VecDeque<Value>,
    /// Skel's own history, the one that counts.
    history: Vec<Message>,
    /// The step that a new process begins with once it is open.
    opening: bool,
    busy: bool,
    /// Calls that Skel may run now.
    released: Vec<Call>,
    credits: bool,
    /// Calls from answers that credits paid for.
    charged: BTreeSet<String>,
    /// Skel has read that credits are on or paid.
    wary: bool,
    answers: u8,
    prompts: u8,
    steers: u8,
    stops: u8,
    rewrites: u8,
    wrongs: u8,
    aways: u8,
    /// Calls of wrong answers. None may run.
    refused: BTreeSet<String>,
    /// The step in progress had a wrong answer.
    again: bool,
    /// Skel has read a report from this process.
    told: bool,
    seen: BTreeSet<&'static str>,
    broken: BTreeSet<&'static str>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Action {
    /// The person sends a prompt between turns.
    Prompt,
    /// Skel runs the released calls and sends their results, with a message that
    /// the person sent meanwhile or without.
    Run {
        steer: bool,
    },
    /// Esc. A step ends its process. Released calls that did not run are answered.
    Stop,
    /// Skel puts a summary in place of the oldest part, as `/compact` does. The
    /// rest stays, so the length says nothing.
    Rewrite,
    /// The seat's plan runs out while its credits are on.
    CreditsPay,
    /// Claude Code drops its copy of the usage page, as it does to fetch another.
    PageAway,
    ToSkel,
    ToClaude,
    /// The model answers with this many calls. The first can be asked for early.
    /// The last has wrong arguments.
    Answer {
        calls: u8,
        early: bool,
        wrong: bool,
    },
    /// Claude Code asks for a call.
    Ask(usize),
}

fn part(message: &Message) -> String {
    match message {
        Message::User { content } | Message::System { content } => format!("said {content}"),
        Message::Assistant { tool_calls, .. } => {
            let ids: Vec<_> = tool_calls.iter().map(|call| call.id.as_str()).collect();
            format!("answered {}", ids.join(" "))
        }
        Message::Tool {
            tool_call_id,
            content,
        } => format!("result {tool_call_id} {content}"),
    }
}

/// What a prompt adds to the conversation. An earlier one arrives as JSON.
fn parts(line: &Value) -> Vec<String> {
    let mut parts = Vec::new();
    for block in line["message"]["content"].as_array().into_iter().flatten() {
        let text = block["text"].as_str().unwrap_or_default();
        if let Some((_, past)) = text.split_once("do not repeat them.\n") {
            let past: Vec<Value> = serde_json::from_str(past).unwrap_or_default();
            parts.extend(past.iter().map(|m| match m["role"].as_str() {
                Some("tool") => format!(
                    "result {} {}",
                    m["tool_call_id"].as_str().unwrap_or_default(),
                    m["content"].as_str().unwrap_or_default()
                ),
                Some("assistant") => {
                    let calls = m["tool_calls"].as_array().into_iter().flatten();
                    let ids: Vec<_> = calls.filter_map(|call| call["id"].as_str()).collect();
                    format!("answered {}", ids.join(" "))
                }
                _ => format!("said {}", m["content"].as_str().unwrap_or_default()),
            }));
        } else if !text.starts_with("Continue from the last result") {
            parts.push(format!("said {text}"));
        }
    }
    parts
}

impl State {
    fn request(&self) -> Request {
        Request {
            model: MODEL.into(),
            effort: crate::protocol::EFFORT.into(),
            system: "S".into(),
            messages: self.history.clone(),
            tools: vec![json!({
                "name": "run",
                "inputSchema": {"type": "object", "additionalProperties": false},
            })],
            names: vec!["run".into()],
        }
    }

    fn flush(&mut self) {
        if let Some(flow) = &mut self.flow {
            self.to_claude.extend(flow.take());
        }
    }

    // As `Seat::step` does: go on with a process that holds the history, or
    // start another.
    fn step(&mut self) {
        let request = self.request();
        self.busy = true;
        match &mut self.flow {
            Some(flow) if flow.continues(&request) => {
                if !flow.open.is_empty() && self.released.is_empty() && self.stops > 0 {
                    self.seen.insert(KEPT);
                }
                if flow.begin(&request).is_err() {
                    self.broken.insert(NO_FALSE_ALARM);
                }
            }
            _ => {
                let wary = self.wary;
                if self
                    .history
                    .iter()
                    .any(|m| matches!(m, Message::Tool { .. }))
                {
                    self.seen.insert(RESTARTED);
                }
                if self.rewrites > 0 && self.flow.is_some() {
                    self.seen.insert(REWRITTEN);
                }
                self.end_process();
                self.busy = true;
                self.flow = Some(Flow::new(
                    &request,
                    Policy::NoPlugins,
                    Login::Plan,
                    wary,
                ));
                self.opening = true;
            }
        }
        self.flush();
    }

    fn end_process(&mut self) {
        self.flow = None;
        self.claude = Claude::default();
        self.to_claude.clear();
        self.to_skel.clear();
        self.opening = false;
        self.busy = false;
        self.told = false;
        self.again = false;
    }

    fn receive(&mut self, event: &Value) {
        let Some(flow) = &mut self.flow else { return };
        self.told |= event["type"] == "rate_limit_event";
        match flow.receive(event, &|_, _| Ok(()), &mut |_| {}) {
            Ok(None) if self.opening && flow.idle() => {
                self.opening = false;
                let request = self.request();
                if self
                    .flow
                    .as_mut()
                    .is_some_and(|flow| flow.begin(&request).is_err())
                {
                    self.broken.insert(NO_FALSE_ALARM);
                }
            }
            Ok(None) => {}
            Ok(Some(step)) => {
                self.busy = false;
                if !self.told {
                    self.broken.insert(KNOWN_PAID);
                }
                if step.calls.iter().any(|call| self.refused.contains(&call.id)) {
                    self.broken.insert(SENT_BACK);
                }
                if std::mem::take(&mut self.again) {
                    self.seen.insert(CORRECTED);
                }
                self.history.push(Message::Assistant {
                    content: (!step.text.is_empty()).then_some(step.text),
                    tool_calls: step.calls.clone(),
                });
                let after_calls = self
                    .history
                    .iter()
                    .any(|m| matches!(m, Message::Tool { .. }));
                if step.calls.is_empty() && after_calls {
                    self.seen.insert(FINISHED);
                }
                self.released = step.calls;
            }
            Err(error) => {
                let error = error.to_string();
                let wary = self.wary;
                self.wary |= [CREDITS, BILLING].contains(&error.as_str());
                match error.as_str() {
                    UNREAD if wary => self.seen.insert(HELD),
                    CREDITS if self.credits => self.seen.insert(REFUSED),
                    BILLING if self.credits => self.seen.insert(CAUGHT),
                    _ => self.broken.insert(NO_FALSE_ALARM),
                };
                self.end_process();
            }
        }
        self.flush();
    }

    /// Claude Code reads one line.
    fn read(&mut self, line: &Value, differs: Differs) {
        let reply = |body: Value| {
            json!({"type": "control_response", "response":
                {"subtype": "success", "request_id": line["request_id"], "response": body}})
        };
        match line["type"].as_str() {
            Some("control_request") => match line["request"]["subtype"].as_str() {
                Some("initialize") => self.to_skel.push_back(reply(json!({
                    "claude_code_version": VERSION, "account": {"apiProvider": "firstParty"}
                }))),
                Some("get_usage") if std::mem::take(&mut self.claude.away) => {
                    self.to_skel.push_back(reply(json!({
                        "subscription_type": "team", "rate_limits_available": false,
                        "rate_limits": null
                    })));
                }
                Some("get_usage") => {
                    let on = self.credits && differs != Differs::WrongPage;
                    self.to_skel.push_back(reply(json!({
                        "subscription_type": "team", "rate_limits_available": true,
                        "rate_limits": {"extra_usage": {"is_enabled": on}}
                    })));
                }
                _ => {
                    self.to_skel.push_back(reply(json!({})));
                    if differs == Differs::LateReport {
                        self.report();
                    }
                }
            },
            Some("user") if line["priority"] == "next" => {
                let id = line["uuid"].as_str().unwrap_or_default().to_owned();
                self.claude.queued.push((id, parts(line).join("\n")));
            }
            Some("user") => {
                self.start(&line["uuid"]);
                self.to_skel.push_back(json!({
                    "type": "system", "subtype": "init", "model": MODEL,
                    "claude_code_version": VERSION, "apiKeySource": "none", "plugins": [],
                    "skills": [], "tools": ["run"],
                    "mcp_servers": [{"name": "skel", "status": "connected"}]
                }));
                self.claude.held.extend(parts(line));
                self.claude.turn = true;
            }
            _ => self.result(line, differs),
        }
    }

    fn start(&mut self, id: &Value) {
        self.to_skel.push_back(
            json!({"type": "command_lifecycle", "state": "started", "command_uuid": id}),
        );
    }

    fn result(&mut self, line: &Value, differs: Differs) {
        let reply = &line["response"];
        let id = reply["request_id"].as_str().unwrap_or_default();
        let result = &reply["response"]["mcp_response"]["result"];
        let text = result["content"][0]["text"].as_str();
        let asked = self
            .claude
            .calls
            .iter()
            .position(|(call, asked)| *asked && call == id);
        let (Some(at), Some(text)) = (asked, text) else {
            self.broken.insert(REPLIES_ONCE);
            return;
        };
        if differs == Differs::LosesResult {
            return;
        }
        self.claude.calls.remove(at);
        if self.claude.wrong {
            // Skel's history has neither the wrong answer nor these.
            self.claude.held.push(format!("wrong result {id}"));
            if result["isError"] != true || !text.starts_with("Skel did not run") {
                self.broken.insert(SENT_BACK);
            }
            // The model answers again after this, so what paid has to be known.
            if !self.told {
                self.broken.insert(KNOWN_PAID);
            }
        } else {
            self.claude.held.push(format!("result {id} {text}"));
            if (!text.ends_with(id) && text != "stopped") || !result["isError"].is_null() {
                self.broken.insert(REPLIES_ONCE);
            }
        }
        // All results are in, so what is queued goes with them.
        if self.claude.calls.is_empty() && differs != Differs::DropsQueued {
            for (id, text) in std::mem::take(&mut self.claude.queued) {
                self.start(&json!(id));
                self.claude.held.push(text);
            }
        }
    }

    fn ask(&mut self, at: usize) {
        let (id, asked) = &mut self.claude.calls[at];
        *asked = true;
        self.to_skel.push_back(json!({
            "type": "control_request", "request_id": id,
            "request": {"subtype": "mcp_message", "server_name": "skel", "message": {
                "jsonrpc": "2.0", "id": at, "method": "tools/call",
                "params": {"name": "run", "arguments": {}, "_meta": {"claudecode/toolUseId": id}}
            }}
        }));
    }

    fn report(&mut self) {
        if self.claude.reported == Some(self.credits) {
            return;
        }
        self.claude.reported = Some(self.credits);
        self.to_skel
            .push_back(json!({"type": "rate_limit_event", "rate_limit_info": {
                "status": "allowed", "isUsingOverage": false, "overageInUse": self.credits
            }}));
    }

    fn reply(&mut self, calls: u8, early: bool, wrong: bool, differs: Differs) {
        // Results of calls that ran together may be in any order.
        let sorted = |parts: Vec<String>| {
            let mut parts = parts;
            for run in parts.chunk_by_mut(|a, b| a.starts_with("result") && b.starts_with("result"))
            {
                run.sort();
            }
            parts
        };
        let history = sorted(self.history.iter().map(part).collect());
        let held = self.claude.held.iter();
        let held = held.filter(|part| !part.starts_with("wrong")).cloned();
        if sorted(held.collect()) != history {
            self.broken.insert(SAME_HISTORY);
        }
        if self.steers > 0
            && matches!(self.history.last(), Some(Message::User { content }) if content == "steer")
        {
            self.seen.insert(STEERED);
        }
        self.answers += 1;
        let stream = |event: Value| json!({"type": "stream_event", "event": event});
        self.to_skel.push_back(stream(json!({
            "type": "message_start", "message": {"model": MODEL, "usage": {}}
        })));
        let ids: Vec<_> = (0..calls)
            .map(|n| format!("c{}{n}", self.answers))
            .collect();
        for (index, id) in ids.iter().enumerate() {
            self.to_skel.push_back(stream(
                json!({"type": "content_block_start", "index": index,
                "content_block": {"type": "tool_use", "id": id, "name": "run"}}),
            ));
            if wrong && index + 1 == ids.len() {
                self.to_skel
                    .push_back(stream(json!({"type": "content_block_delta", "index": index,
                    "delta": {"type": "input_json_delta", "partial_json": "{\"x\":1}"}})));
            }
        }
        if calls == 0 {
            self.to_skel
                .push_back(stream(json!({"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": "done"}})));
        }
        let alone = wrong && differs == Differs::AnswersAlone;
        self.claude.wrong = wrong;
        if wrong {
            self.wrongs += 1;
            self.again = true;
            self.refused.extend(ids.iter().cloned());
            self.claude.held.push("wrong answer".into());
        } else {
            self.claude.held.push(format!("answered {}", ids.join(" ")));
        }
        if !alone {
            self.claude.calls = ids.iter().map(|id| (id.clone(), false)).collect();
        }
        if self.credits {
            if self.wary {
                self.broken.insert(ONE_CHARGE);
            }
            self.charged.extend(ids);
        }
        if early && !alone {
            self.ask(0);
        }
        let stop = if calls == 0 { "end_turn" } else { "tool_use" };
        self.to_skel.push_back(stream(json!({
            "type": "message_delta", "delta": {"stop_reason": stop}, "usage": {}
        })));
        self.to_skel
            .push_back(stream(json!({"type": "message_stop"})));
        if differs != Differs::NoReport && (differs != Differs::LateReport || calls == 0) {
            self.report();
        }
        if calls == 0 {
            self.claude.turn = false;
            self.to_skel.push_back(json!({
                "type": "result", "subtype": "success", "is_error": false, "permission_denials": []
            }));
        }
    }

    fn model_speaks(&self) -> bool {
        self.claude.turn && self.claude.calls.is_empty()
    }
}

impl Model for Conversation {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        vec![State {
            flow: None,
            claude: Claude::default(),
            to_claude: VecDeque::new(),
            to_skel: VecDeque::new(),
            history: Vec::new(),
            opening: false,
            busy: false,
            released: Vec::new(),
            credits: false,
            charged: BTreeSet::new(),
            wary: false,
            answers: 0,
            prompts: 0,
            steers: 0,
            stops: 0,
            rewrites: 0,
            wrongs: 0,
            aways: 0,
            refused: BTreeSet::new(),
            again: false,
            told: false,
            seen: BTreeSet::new(),
            broken: BTreeSet::new(),
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        let between = !state.busy && state.released.is_empty();
        if between && state.prompts < self.bound.prompts {
            actions.push(Action::Prompt);
        }
        if !state.released.is_empty() {
            actions.push(Action::Run { steer: false });
            if state.steers < self.bound.steers {
                actions.push(Action::Run { steer: true });
            }
        }
        if !between && state.stops < self.bound.stops {
            actions.push(Action::Stop);
        }
        if between && !state.history.is_empty() && state.rewrites < self.bound.rewrites {
            actions.push(Action::Rewrite);
        }
        if !state.credits {
            actions.push(Action::CreditsPay);
        }
        // It only matters to a read that is on its way, so only then is it tried.
        let reads = |line: &Value| line["request"]["subtype"] == "get_usage";
        if !state.claude.away
            && state.aways < self.bound.aways
            && state.to_claude.iter().any(reads)
        {
            actions.push(Action::PageAway);
        }
        if !state.to_skel.is_empty() {
            actions.push(Action::ToSkel);
        }
        if !state.to_claude.is_empty() {
            actions.push(Action::ToClaude);
        }
        if state.model_speaks() {
            actions.push(Action::Answer {
                calls: 0,
                early: false,
                wrong: false,
            });
            // The last answer in the bound is a final one, so that turns end.
            if state.answers + 1 < self.bound.answers {
                for calls in 1..=2 {
                    for early in [false, true] {
                        for wrong in [false, true] {
                            if !wrong || state.wrongs < self.bound.wrongs {
                                actions.push(Action::Answer {
                                    calls,
                                    early,
                                    wrong,
                                });
                            }
                        }
                    }
                }
            }
        }
        for (at, (_, asked)) in state.claude.calls.iter().enumerate() {
            if !asked {
                actions.push(Action::Ask(at));
            }
        }
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut state = last.clone();
        match action {
            Action::Prompt => {
                state.prompts += 1;
                let content = format!("prompt {}", state.prompts);
                state.history.push(Message::User { content });
                state.step();
            }
            Action::Run { steer } => {
                for call in std::mem::take(&mut state.released) {
                    if state.charged.contains(&call.id) {
                        state.broken.insert(NOT_ON_CREDITS);
                    }
                    state.history.push(Message::Tool {
                        content: format!("ran {}", call.id),
                        tool_call_id: call.id,
                    });
                }
                if steer {
                    state.steers += 1;
                    let content = "steer".into();
                    state.history.push(Message::User { content });
                }
                state.step();
            }
            Action::Stop => {
                state.stops += 1;
                if state.busy {
                    state.end_process();
                }
                for call in std::mem::take(&mut state.released) {
                    state.history.push(Message::Tool {
                        tool_call_id: call.id,
                        content: "stopped".into(),
                    });
                }
            }
            Action::Rewrite => {
                state.rewrites += 1;
                let content = "summary".into();
                state.history[0] = Message::User { content };
            }
            Action::CreditsPay => state.credits = true,
            Action::PageAway => {
                state.aways += 1;
                state.claude.away = true;
            }
            Action::ToSkel => {
                let event = state.to_skel.pop_front()?;
                state.receive(&event);
            }
            Action::ToClaude => {
                let line = state.to_claude.pop_front()?;
                state.read(&line, self.differs);
            }
            Action::Answer {
                calls,
                early,
                wrong,
            } => state.reply(calls, early, wrong, self.differs),
            Action::Ask(at) => state.ask(at),
        }
        let waits = state.to_skel.is_empty()
            && state.to_claude.is_empty()
            && !state.model_speaks()
            && state.claude.calls.iter().all(|(_, asked)| *asked);
        if state.busy && waits {
            state.broken.insert(NEVER_STUCK);
        }
        Some(state)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(NOT_ON_CREDITS, |_, s: &State| {
                !s.broken.contains(NOT_ON_CREDITS)
            }),
            Property::always(KNOWN_PAID, |_, s: &State| !s.broken.contains(KNOWN_PAID)),
            Property::always(ONE_CHARGE, |_, s: &State| !s.broken.contains(ONE_CHARGE)),
            Property::always(REPLIES_ONCE, |_, s: &State| {
                !s.broken.contains(REPLIES_ONCE)
            }),
            Property::always(SAME_HISTORY, |_, s: &State| {
                !s.broken.contains(SAME_HISTORY)
            }),
            Property::always(SENT_BACK, |_, s: &State| !s.broken.contains(SENT_BACK)),
            Property::always(NO_FALSE_ALARM, |_, s: &State| {
                !s.broken.contains(NO_FALSE_ALARM)
            }),
            Property::always(NEVER_STUCK, |_, s: &State| !s.broken.contains(NEVER_STUCK)),
            Property::sometimes(FINISHED, |_, s: &State| s.seen.contains(FINISHED)),
            Property::sometimes(STEERED, |_, s: &State| s.seen.contains(STEERED)),
            Property::sometimes(KEPT, |_, s: &State| s.seen.contains(KEPT)),
            Property::sometimes(RESTARTED, |_, s: &State| s.seen.contains(RESTARTED)),
            Property::sometimes(CAUGHT, |_, s: &State| s.seen.contains(CAUGHT)),
            Property::sometimes(REFUSED, |_, s: &State| s.seen.contains(REFUSED)),
            Property::sometimes(HELD, |_, s: &State| s.seen.contains(HELD)),
            Property::sometimes(REWRITTEN, |_, s: &State| s.seen.contains(REWRITTEN)),
            Property::sometimes(CORRECTED, |_, s: &State| s.seen.contains(CORRECTED)),
        ]
    }
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().min(8))
}

#[test]
fn no_order_of_events_breaks_the_conversation() {
    let checker = Conversation {
        bound: BOUND,
        differs: Differs::Never,
    }
    .checker()
    .threads(threads())
    .finish_when(HasDiscoveries::AnyFailures)
    .spawn_bfs()
    .join();
    println!("{} unique states", checker.unique_state_count());
    checker.assert_properties();
}

/// Then a step waits, until the time limit of `session.rs` ends it.
#[test]
fn without_a_report_no_answer_is_used() {
    let checker = Conversation {
        bound: BOUND,
        differs: Differs::NoReport,
    }
    .checker()
    .threads(threads())
    .spawn_bfs()
    .join();
    assert!(checker.discovery(KNOWN_PAID).is_none());
    assert!(checker.discovery(NEVER_STUCK).is_some());
}

/// If Claude Code came to behave in one of these ways, the model must say so.
#[test]
fn the_model_notices_when_claude_code_differs() {
    for (differs, broken) in [
        (Differs::LateReport, NOT_ON_CREDITS),
        (Differs::DropsQueued, NO_FALSE_ALARM),
        (Differs::WrongPage, ONE_CHARGE),
        (Differs::LosesResult, NEVER_STUCK),
        (Differs::AnswersAlone, NO_FALSE_ALARM),
    ] {
        let checker = Conversation {
            bound: BOUND,
            differs,
        }
        .checker()
        .threads(threads())
        .finish_when(HasDiscoveries::AnyOf(BTreeSet::from([broken])))
        .spawn_bfs()
        .join();
        let path = checker
            .discovery(broken)
            .unwrap_or_else(|| panic!("{differs:?} did not break \"{broken}\""));
        println!("{differs:?} breaks \"{broken}\": {:?}", path.into_actions());
    }
}
