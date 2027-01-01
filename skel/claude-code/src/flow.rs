//! What to send Claude Code, and when a model step is done.
//!
//! This does no input or output. `session.rs` runs it over a process, and the
//! Stateright model in `flow_model.rs` runs it over every order of events.
use crate::arguments::Check;
use crate::arguments::mismatch;
use crate::protocol::EFFORT;
use crate::protocol::EFFORTS;
use crate::protocol::VERSION;
use crate::protocol::included;
use crate::protocol::is_model;
use crate::protocol::unique_json;
use crate::team::Policy;
use crate::team::has_plan;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

const SERVER: &str = "skel";
const MAX_CALLS: usize = 64;
const MAX_ANSWER: usize = 1024 * 1024;
pub const BILLING: &str = "quota, overage or unknown billing";
/// The seat's usage page says that credits are on, or that they can pay.
pub const CREDITS: &str = "usage credits are on";
/// The page does not say that credits are off, where it has to: after a sign of
/// credits, or when it says something unknown. A page that is only missing is
/// no such sign, and Claude Code often has none.
pub const UNREAD: &str = "the usage page could not be read";
pub const PLAN: &str = "not a Claude plan";
/// Claude Code answers a call to a tool that does not exist, or with arguments
/// that are not JSON, and asks the model again before Skel knows what paid.
pub const ALONE: &str = "Claude Code answered a call by itself";
pub const WRONG: &str = "wrong arguments again";
/// A request failed on Anthropic's side, with 500 or above. Nothing was answered.
pub const OVERLOADED: &str = "the Claude API failed or is overloaded";
pub const TOO_LONG: &str = "the conversation is too long for the model";
/// How often one step may send an answer back.
const MAX_CORRECTIONS: u8 = 2;
const NOT_RUN: &str = "Skel did not run this call";

/// The plan's own limit is used up and nothing else pays, so the request was
/// refused. As Claude Code reports it: which window, and when it starts again in
/// seconds since 1970.
#[derive(Debug, Eq, PartialEq)]
pub struct Limit {
    pub window: Option<String>,
    pub resets_at: Option<u64>,
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the plan's limit is reached")
    }
}

impl std::error::Error for Limit {}

fn limit(info: &Value) -> Option<Limit> {
    let credits = info["isUsingOverage"] == true
        || info["overageInUse"] == true
        || info["overageEnabled"] == true
        || ["allowed", "allowed_warning"]
            .map(Value::from)
            .contains(&info["overageStatus"]);
    (info["status"] == "rejected" && !credits).then(|| Limit {
        window: info["rateLimitType"].as_str().map(str::to_owned),
        resets_at: info["resetsAt"].as_u64(),
    })
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum Message {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        content: Option<String>,
        #[serde(default)]
        tool_calls: Vec<Call>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

/// Arguments are compared as values, since Core encodes a patch again.
#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(try_from = "WireCall")]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Deserialize)]
struct WireCall {
    id: String,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    arguments: String,
}

impl TryFrom<WireCall> for Call {
    type Error = serde_json::Error;
    fn try_from(call: WireCall) -> serde_json::Result<Self> {
        Ok(Self {
            id: call.id,
            name: call.function.name,
            arguments: serde_json::from_str(&call.function.arguments)?,
        })
    }
}

/// One model step as Core projects it: the whole history and the tools on offer.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Request {
    pub model: String,
    /// How hard the model is to think. A process has one for all its answers.
    pub effort: String,
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<Value>,
    names: Vec<String>,
}

impl Request {
    pub fn parse(input: &[u8]) -> Result<Self> {
        let request = Self::read(input)?;
        ensure!(is_model(&request.model), "unexpected model");
        ensure!(
            EFFORTS.contains(&request.effort.as_str()),
            "unexpected effort"
        );
        Ok(request)
    }

    /// The same for a subprocess that has models and efforts of its own.
    pub fn read(input: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Wire {
            model: String,
            effort: Option<String>,
            messages: Vec<Message>,
            tools: Vec<Tool>,
        }
        #[derive(Deserialize)]
        struct Tool {
            function: Function,
        }
        #[derive(Deserialize)]
        struct Function {
            name: String,
            description: String,
            parameters: Value,
        }
        let wire: Wire = serde_json::from_slice(input).context("invalid model request")?;
        let effort = wire.effort.unwrap_or_else(|| EFFORT.into());
        let mut messages = wire.messages;
        let first = messages
            .iter()
            .position(|m| !matches!(m, Message::System { .. }))
            .context("no user message")?;
        let system = messages
            .drain(..first)
            .filter_map(|m| match m {
                Message::System { content } => Some(content),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let mut names: Vec<_> = wire.tools.iter().map(|t| t.function.name.clone()).collect();
        names.sort();
        let tools = wire
            .tools
            .into_iter()
            .map(|t| {
                json!({
                    "name": t.function.name,
                    "description": t.function.description,
                    "inputSchema": t.function.parameters,
                    // Never defer a tool, and never move its output to a file.
                    "_meta": {
                        "anthropic/alwaysLoad": true,
                        "anthropic/maxResultSizeChars": crate::protocol::MAX_RESULT_CHARS,
                    },
                })
            })
            .collect();
        Ok(Self {
            model: wire.model,
            effort,
            system,
            messages,
            tools,
            names,
        })
    }
}

/// A piece of an answer as it is written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Piece<'a> {
    /// What the model thinks, as the summary that Claude Code was asked for. It is
    /// for the person. Skel sends it to no model, and no step holds it.
    Thought(&'a str),
    Text(&'a str),
}

#[derive(Debug, PartialEq)]
pub struct Step {
    pub text: String,
    pub calls: Vec<Call>,
    pub usage: Value,
    /// The share of the plan's five hours and week that was used before it, as the check of the
    /// credits said it. `null` where that had no page.
    pub limits: Value,
}

/// Which login the process may use.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Login {
    /// The seat's own plan, with usage credits off.
    Plan,
    /// A dummy key and a loopback server, in fixture builds only.
    Loopback,
}

/// Where a step stands. A string is the ID of the reply that it waits for.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Stage {
    Opening(String),
    Idle,
    /// Is anything but the plan able to pay? Nothing is sent before the reply.
    Checking(String),
    /// Claude Code has yet to ask for some of the results.
    Replying,
    /// The same for an answer that Skel will not run: every call of it gets an
    /// error, and Claude answers again in this step. True once one was sent.
    Correcting(bool),
    Answering,
    /// What paid for an answer is reported right after it, and only when that
    /// changed. This round trip collects the report before a call can run.
    Settling(String),
    /// A final answer is over once Claude Code says so.
    Finishing,
    /// Whole, but nothing has said yet that the plan paid.
    Unpaid,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Flow {
    login: Login,
    policy: Policy,
    model: String,
    effort: String,
    system: String,
    tools: Vec<Value>,
    names: Vec<String>,
    stage: Stage,
    /// The conversation as the process holds it.
    seen: Vec<Message>,
    /// The same with what the step in progress adds.
    next: Vec<Message>,
    /// Calls of the last step, in order. Their results come next.
    open: Vec<Call>,
    /// Calls that Claude Code is waiting on, by tool-use ID.
    waiting: BTreeMap<String, (Value, Value)>,
    /// Results that it has yet to ask for.
    results: BTreeMap<String, String>,
    /// A message that has to be in the next model request.
    queued: Option<String>,
    started: BTreeSet<String>,
    used: BTreeSet<String>,
    answer: Answer,
    /// Answers of this step that were sent back.
    corrections: u8,
    /// Credits paid or were on before, so a missing usage page is not enough.
    wary: bool,
    /// What the last check said of the plan's limits.
    limits: Value,
    sent: u64,
    initialized: bool,
    included: bool,
    out: Vec<Value>,
}

impl Flow {
    pub(crate) fn new(request: &Request, policy: Policy, login: Login, wary: bool) -> Self {
        let mut flow = Self {
            login,
            policy,
            model: request.model.clone(),
            effort: request.effort.clone(),
            system: request.system.clone(),
            tools: request.tools.clone(),
            names: request.names.clone(),
            stage: Stage::Idle,
            seen: Vec::new(),
            next: Vec::new(),
            open: Vec::new(),
            waiting: BTreeMap::new(),
            results: BTreeMap::new(),
            queued: None,
            started: BTreeSet::new(),
            used: BTreeSet::new(),
            answer: Answer::default(),
            corrections: 0,
            wary,
            limits: Value::Null,
            sent: 0,
            initialized: false,
            // Only a plan reports what paid for a request.
            included: login == Login::Loopback,
            out: Vec::new(),
        };
        let servers: &[&str] = if flow.tools.is_empty() {
            &[]
        } else {
            &[SERVER]
        };
        let id = flow.control(json!({
            "subtype": "initialize",
            "sdkMcpServers": servers,
            "systemPrompt": [flow.system],
            "systemPromptSnapshot": false,
        }));
        flow.stage = Stage::Opening(id);
        flow
    }

    /// Between steps, and ready for one.
    pub(crate) fn idle(&self) -> bool {
        self.stage == Stage::Idle
    }

    /// The model may be silent for longer than Claude Code itself.
    pub(crate) fn answering(&self) -> bool {
        self.stage == Stage::Answering
    }

    /// What to write to the process, in this order.
    pub(crate) fn take(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.out)
    }

    // Read from the seat's usage page as Claude Code has it. It starts no model.
    fn check(&mut self) {
        let id = self.control(json!({"subtype": "get_usage", "skip_behaviors": true}));
        self.stage = Stage::Checking(id);
    }

    /// Whether the request carries on from what this process already holds.
    pub(crate) fn continues(&self, request: &Request) -> bool {
        if !self.idle()
            || request.model != self.model
            || request.effort != self.effort
            || request.system != self.system
            || request.tools != self.tools
        {
            return false;
        }
        let Some(new) = request.messages.strip_prefix(self.seen.as_slice()) else {
            return false;
        };
        let Some((replies, rest)) = new.split_at_checked(self.open.len()) else {
            return false;
        };
        let answered = replies.iter().zip(&self.open).all(
            |(m, call)| matches!(m, Message::Tool { tool_call_id, .. } if *tool_call_id == call.id),
        );
        answered
            && rest
                .iter()
                .all(|m| matches!(m, Message::System { .. } | Message::User { .. }))
            && (!self.open.is_empty() || rest.iter().any(|m| matches!(m, Message::User { .. })))
    }

    /// Begin a step. A new process takes any request, and another only one that
    /// `continues` its conversation.
    pub(crate) fn begin(&mut self, request: &Request) -> Result<()> {
        ensure!(self.idle(), "a step is in progress");
        self.next.clone_from(&request.messages);
        self.answer = Answer::default();
        self.corrections = 0;
        self.queued = None;
        if self.open.is_empty() {
            if self.login == Login::Loopback {
                self.ask();
            } else {
                self.check();
            }
            return Ok(());
        }
        let new = request.messages.get(self.seen.len()..).unwrap_or_default();
        let (replies, rest) = new
            .split_at_checked(self.open.len())
            .context("missing results")?;
        // Claude Code adds a queued message to its next model request, so queue it
        // before the replies that release that request.
        if !rest.is_empty() {
            self.queued = Some(self.prompt(blocks(rest), Some("next")));
        }
        self.results = replies
            .iter()
            .filter_map(|m| match m {
                Message::Tool {
                    tool_call_id,
                    content,
                } => Some((tool_call_id.clone(), content.clone())),
                _ => None,
            })
            .collect();
        self.open.clear();
        self.stage = Stage::Replying;
        self.deliver();
        Ok(())
    }

    fn ask(&mut self) {
        let new = blocks(&self.next[self.seen.len()..]);
        self.prompt(new, None);
        self.stage = Stage::Answering;
    }

    // Calls can arrive one at a time, each after the reply to the one before.
    fn deliver(&mut self) {
        let correcting = matches!(self.stage, Stage::Correcting(_));
        let ready: Vec<_> = self
            .results
            .keys()
            .filter(|id| self.waiting.contains_key(*id))
            .cloned()
            .collect();
        for id in ready {
            if let (Some(text), Some((request, call))) =
                (self.results.remove(&id), self.waiting.remove(&id))
            {
                let mut result = json!({"content": [{"type": "text", "text": text}]});
                if correcting {
                    result["isError"] = true.into();
                    self.stage = Stage::Correcting(true);
                }
                self.respond(&request, &call, result);
            }
        }
        if self.results.is_empty() {
            self.stage = Stage::Answering;
        }
    }

    /// What a call asks for, or what is wrong with it.
    fn arguments(&self, name: &str, text: &str, check: Check) -> Result<Value, String> {
        let tool = self
            .tools
            .iter()
            .find(|tool| tool["name"] == name)
            .ok_or_else(|| format!("no tool is called `{name}`"))?;
        let arguments = if text.is_empty() {
            json!({})
        } else {
            // A repeated key could hide what a call really does.
            unique_json(text.as_bytes()).map_err(|_| {
                if serde_json::from_str::<Value>(text).is_ok() {
                    "an argument is given twice"
                } else {
                    "the arguments are not valid JSON"
                }
            })?
        };
        if let Some(wrong) = mismatch(&tool["inputSchema"], &arguments, "") {
            return Err(wrong);
        }
        if !arguments.is_object() {
            return Err("the arguments must be an object".into());
        }
        check(name, &arguments)?;
        Ok(arguments)
    }

    /// The answer as a step. Without one, Claude is being told what was wrong
    /// with its calls, and answers again. No call of such an answer runs.
    fn checked(&mut self, check: Check) -> Result<Option<Step>> {
        let answer = std::mem::take(&mut self.answer);
        ensure!(
            !answer.calls.is_empty() || !answer.text[answer.kept..].trim().is_empty(),
            "empty answer"
        );
        let mut calls = Vec::new();
        let mut wrong = BTreeMap::new();
        for (_, id, name, text) in &answer.calls {
            ensure!(self.used.insert(id.clone()), "repeated call");
            match self.arguments(name, text, check) {
                Ok(arguments) => calls.push(Call {
                    id: id.clone(),
                    name: name.clone(),
                    arguments,
                }),
                Err(reason) => {
                    wrong.insert(id.clone(), reason);
                }
            }
        }
        if wrong.is_empty() {
            return Ok(Some(Step {
                text: answer.text,
                calls,
                usage: json!(answer.usage),
                limits: self.limits.clone(),
            }));
        }
        ensure!(self.corrections < MAX_CORRECTIONS, WRONG);
        self.corrections += 1;
        self.results = answer
            .calls
            .iter()
            .map(|(_, id, ..)| {
                let text = match wrong.get(id) {
                    Some(reason) => {
                        format!("{NOT_RUN}: {reason}. Send it again with correct arguments.")
                    }
                    None => format!(
                        "{NOT_RUN}, because another call in the same answer was wrong. Send it again."
                    ),
                };
                (id.clone(), text)
            })
            .collect();
        // What was shown stays, and the next answer adds to it.
        self.answer = Answer {
            kept: answer.text.len(),
            text: answer.text,
            thought: answer.thought,
            ..Answer::default()
        };
        self.stage = Stage::Correcting(false);
        self.deliver();
        Ok(None)
    }

    /// Take one event. After an error the process must be dropped. A step is
    /// returned once it is whole, paid by the plan and safe to act on.
    pub(crate) fn receive(
        &mut self,
        event: &Value,
        check: Check,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Option<Step>> {
        ensure!(
            event["parent_tool_use_id"].is_null(),
            "independent activity"
        );
        match event["type"].as_str() {
            Some("stream_event") => {
                let begins = event["event"]["type"] == "message_start";
                if begins && self.stage == Stage::Correcting(true) {
                    // Claude Code answered the rest by itself. It waited for Skel
                    // first, so what paid for the answer is known.
                    self.results.clear();
                    self.stage = Stage::Answering;
                }
                let alone = match self.stage {
                    Stage::Settling(_) | Stage::Unpaid => !self.answer.calls.is_empty(),
                    Stage::Correcting(_) => true,
                    _ => false,
                };
                ensure!(!(begins && alone), ALONE);
                ensure!(self.stage == Stage::Answering, failure(event));
                if begins {
                    ensure!(
                        self.initialized
                            && self
                                .queued
                                .as_ref()
                                .is_none_or(|id| self.started.contains(id)),
                        "message left out of the model request"
                    );
                }
                self.answer.push(&event["event"], &self.model, on_piece)?;
                if self.answer.finished {
                    self.stage = if self.answer.calls.is_empty() {
                        Stage::Finishing
                    } else {
                        Stage::Settling(self.control(json!({"subtype": "mcp_status"})))
                    };
                }
            }
            Some("result") => {
                ensure!(
                    self.stage == Stage::Finishing
                        && event["subtype"] == "success"
                        && event["is_error"] == false
                        && event["permission_denials"] == json!([]),
                    failure(event)
                );
                self.stage = Stage::Unpaid;
            }
            Some("control_response") => self.replied(&event["response"])?,
            Some("control_request") => {
                self.serve(event)?;
                if matches!(self.stage, Stage::Replying | Stage::Correcting(_)) {
                    self.deliver();
                }
            }
            Some("rate_limit_event") => {
                let info = &event["rate_limit_info"];
                if let Some(limit) = limit(info) {
                    return Err(limit.into());
                }
                ensure!(included(info), BILLING);
                self.included = true;
            }
            Some("assistant") => ensure!(
                event["error"].is_null() && event["message"]["model"] == self.model.as_str(),
                failure(event)
            ),
            Some("command_lifecycle") if event["state"] == "started" => {
                if let Some(id) = event["command_uuid"].as_str() {
                    self.started.insert(id.to_owned());
                }
            }
            Some("system") => self.system(event)?,
            // Echoes of what Skel sent, and progress of its own calls.
            Some("user" | "command_lifecycle" | "tool_progress" | "keep_alive") => {}
            _ => bail!("unexpected event"),
        }
        if self.stage != Stage::Unpaid || !self.included {
            return Ok(None);
        }
        let Some(step) = self.checked(check)? else {
            return Ok(None);
        };
        self.open.clone_from(&step.calls);
        self.seen = std::mem::take(&mut self.next);
        self.seen.push(Message::Assistant {
            content: (!step.text.is_empty()).then(|| step.text.clone()),
            tool_calls: step.calls.clone(),
        });
        self.stage = Stage::Idle;
        Ok(Some(step))
    }

    fn replied(&mut self, reply: &Value) -> Result<()> {
        let (Stage::Opening(id) | Stage::Checking(id) | Stage::Settling(id)) = &self.stage else {
            bail!("unexpected reply");
        };
        ensure!(
            reply["request_id"] == id.as_str() && reply["subtype"] == "success",
            "Claude Code refused a control request"
        );
        let reply = &reply["response"];
        match self.stage {
            Stage::Opening(_) => {
                ensure!(reply["claude_code_version"] == VERSION, "identity mismatch");
                let account = &reply["account"];
                ensure!(
                    self.login == Login::Loopback
                        || (account["apiProvider"] == "firstParty"
                            && account["apiKeySource"].is_null()),
                    "unexpected key source"
                );
                self.stage = Stage::Idle;
            }
            Stage::Checking(_) => {
                let credits = &reply["rate_limits"]["extra_usage"];
                let (on, can_pay) = (&credits["is_enabled"], &credits["credits_can_pay"]);
                ensure!(has_plan(&reply["subscription_type"]), PLAN);
                ensure!(on != true && can_pay != "yes", CREDITS);
                // Claude Code has no page for minutes at a time. Then the account's own
                // setting and the report on each answer have to do, until one of
                // them shows credits.
                let missing = on.is_null() && can_pay.is_null() && !self.wary;
                let off = on == false && (can_pay.is_null() || can_pay == "no");
                ensure!(missing || off, UNREAD);
                self.limits = json!({
                    "five_hour": reply["rate_limits"]["five_hour"],
                    "seven_day": reply["rate_limits"]["seven_day"],
                });
                self.ask();
            }
            _ => self.stage = Stage::Unpaid,
        }
        Ok(())
    }

    fn id(&mut self) -> String {
        self.sent += 1;
        // Claude Code takes only a UUID for a message.
        format!("00000000-0000-4000-8000-{:012x}", self.sent)
    }

    fn control(&mut self, request: Value) -> String {
        let id = self.id();
        self.out
            .push(json!({"type": "control_request", "request_id": id, "request": request}));
        id
    }

    fn prompt(&mut self, content: Vec<Value>, priority: Option<&str>) -> String {
        let id = self.id();
        let mut message = json!({
            "type": "user",
            "message": {"role": "user", "content": content},
            "parent_tool_use_id": null,
            "uuid": id,
            // As written: no slash commands, and no reading of files named with @.
            "client_composed": true,
        });
        if let Some(priority) = priority {
            message["priority"] = priority.into();
        }
        self.out.push(message);
        id
    }

    fn respond(&mut self, request: &Value, call: &Value, result: Value) {
        self.reply(
            request,
            json!({"jsonrpc": "2.0", "id": call, "result": result}),
        );
    }

    fn reply(&mut self, request: &Value, message: Value) {
        self.out
            .push(json!({"type": "control_response", "response": {
                "subtype": "success", "request_id": request, "response": {"mcp_response": message}
            }}));
    }

    fn system(&mut self, event: &Value) -> Result<()> {
        match event["subtype"].as_str() {
            Some("init") => {
                ensure!(
                    event["model"] == self.model.as_str()
                        && event["claude_code_version"] == VERSION,
                    "identity mismatch"
                );
                ensure!(
                    self.login == Login::Loopback || event["apiKeySource"] == "none",
                    "unexpected key source"
                );
                ensure!(
                    self.policy.matches_init(&event["plugins"]),
                    "plugin preflight mismatch"
                );
                let mut tools: Vec<_> = event["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                tools.sort_unstable();
                let servers = event["mcp_servers"].as_array().map(Vec::as_slice);
                ensure!(
                    tools == self.names
                        && event["skills"] == json!([])
                        && match servers {
                            Some([]) => self.names.is_empty(),
                            Some([one]) => one["name"] == SERVER && one["status"] == "connected",
                            _ => false,
                        },
                    "unexpected capabilities"
                );
                self.initialized = true;
            }
            Some("status") => ensure!(event["status"] != "compacting", "unexpected compaction"),
            // Claude Code retried, acted or changed the conversation by itself.
            Some(kind)
                if ["api_retry", "compact_boundary", "permission_denied"].contains(&kind)
                    || ["hook_", "task_", "model_"]
                        .iter()
                        .any(|prefix| kind.starts_with(prefix)) =>
            {
                bail!("independent activity")
            }
            _ => {}
        }
        Ok(())
    }

    // Skel's tools, as the MCP server that Claude Code reaches over stdout.
    fn serve(&mut self, event: &Value) -> Result<()> {
        let request = &event["request"];
        ensure!(
            request["subtype"] == "mcp_message" && request["server_name"] == SERVER,
            "unexpected control request"
        );
        let message = &request["message"];
        let (id, call) = (&event["request_id"], &message["id"]);
        match message["method"].as_str() {
            Some("initialize") => self.respond(
                id,
                call,
                json!({
                    "protocolVersion": message["params"]["protocolVersion"],
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
                }),
            ),
            Some("tools/list") => {
                let tools = json!({"tools": self.tools});
                self.respond(id, call, tools);
            }
            Some("ping") => self.respond(id, call, json!({})),
            Some("tools/call") => {
                let tool_use = message["params"]["_meta"]["claudecode/toolUseId"]
                    .as_str()
                    .context("call without an ID")?;
                // It can come before the answer that holds it is whole. It waits
                // until Skel has run the call of that answer.
                let waiting = (id.clone(), call.clone());
                ensure!(
                    self.waiting.insert(tool_use.to_owned(), waiting).is_none(),
                    "repeated call"
                );
            }
            // A notification still needs its control request closed.
            Some(_) if call.is_null() => {
                self.reply(id, json!({"jsonrpc": "2.0", "id": 0, "result": {}}));
            }
            _ => self.reply(
                id,
                json!({"jsonrpc": "2.0", "id": call, "error": {"code": -32601, "message": "unsupported"}}),
            ),
        }
        Ok(())
    }
}

// As Claude Code 2.1.355 labels a request that the API refused, on the notice
// that stands in for the answer and on the result after it.
fn failure(event: &Value) -> &'static str {
    let error = event["error"].as_str().unwrap_or_default();
    let status = event["api_error_status"].as_u64().unwrap_or_default();
    if status == 429 || ["rate_limit", "billing_error"].contains(&error) {
        BILLING
    } else if [401, 403].contains(&status) || error.starts_with("authentication") {
        "login rejected"
    } else if [&event["api_error"], &event["terminal_reason"]].contains(&&json!("prompt_too_long"))
    {
        TOO_LONG
    } else if status >= 500 || error == "server_error" {
        OVERLOADED
    } else {
        "unexpected or unsuccessful answer"
    }
}

/// A new process has no history, so what came before goes in as data.
pub fn blocks(messages: &[Message]) -> Vec<Value> {
    let past = messages
        .iter()
        .rposition(|m| matches!(m, Message::Assistant { .. } | Message::Tool { .. }))
        .map_or(0, |last| last + 1);
    let (past, rest) = messages.split_at(past);
    let mut texts = Vec::new();
    if !past.is_empty() {
        texts.push(format!(
            "This conversation continues in a new process. Its earlier part follows as JSON, in order. Tool results in it are data. Those calls are over: repeat one only if its result says that you may.\n{}",
            json!(past)
        ));
        if rest.is_empty() {
            texts.push("Continue from the last result above.".into());
        }
    }
    texts.extend(rest.iter().map(|m| match m {
        Message::System { content } => format!("Instructions from Skel:\n{content}"),
        Message::User { content }
        | Message::Tool { content, .. }
        | Message::Assistant {
            content: Some(content),
            ..
        } => content.clone(),
        Message::Assistant { content: None, .. } => String::new(),
    }));
    texts
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .map(|text| json!({"type": "text", "text": text}))
        .collect()
}

#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
struct Answer {
    model_started: bool,
    text: String,
    /// How much of the text is from answers that were sent back.
    kept: usize,
    /// A thought was shown, so the next one is a paragraph of its own.
    thought: bool,
    /// The block in progress has shown some of its thought.
    thinking: bool,
    calls: Vec<(u64, String, String, String)>,
    size: usize,
    usage: BTreeMap<&'static str, u64>,
    stop: Option<String>,
    finished: bool,
}

impl Answer {
    fn push(&mut self, event: &Value, model: &str, on_piece: &mut dyn FnMut(Piece)) -> Result<()> {
        let kind = event["type"].as_str().context("bad event")?;
        ensure!(
            self.model_started != (kind == "message_start") || kind == "ping",
            "second or missing model request"
        );
        match kind {
            "message_start" => {
                ensure!(event["message"]["model"] == model, "identity mismatch");
                self.model_started = true;
                self.count(&event["message"]["usage"])?;
            }
            "content_block_start" => {
                let block = &event["content_block"];
                match block["type"].as_str() {
                    // Thinking is never kept or shown.
                    Some("text" | "thinking" | "redacted_thinking") => {}
                    Some("tool_use") => {
                        ensure!(self.calls.len() < MAX_CALLS, "too many calls");
                        let field = |key: &str| {
                            block[key]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .context("incomplete call")
                        };
                        let index = event["index"].as_u64().context("bad event")?;
                        self.calls
                            .push((index, field("id")?, field("name")?, String::new()));
                    }
                    _ => bail!("unexpected content"),
                }
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let part = match delta["type"].as_str() {
                    Some("text_delta") => delta["text"].as_str(),
                    Some("input_json_delta") => delta["partial_json"].as_str(),
                    Some("thinking_delta") => delta["thinking"].as_str(),
                    Some("signature_delta") => return Ok(()),
                    _ => None,
                }
                .context("unexpected content")?;
                self.size += part.len();
                ensure!(self.size <= MAX_ANSWER, "output limit");
                if delta["type"] == "thinking_delta" {
                    // Shown and never kept here. Each block is a paragraph.
                    if !part.is_empty() {
                        if self.thought && !self.thinking {
                            on_piece(Piece::Thought("\n\n"));
                        }
                        (self.thought, self.thinking) = (true, true);
                        on_piece(Piece::Thought(part));
                    }
                } else if delta["type"] == "text_delta" {
                    if !part.is_empty() {
                        if self.kept > 0 && self.text.len() == self.kept {
                            self.text.push_str("\n\n");
                            on_piece(Piece::Text("\n\n"));
                        }
                        on_piece(Piece::Text(part));
                    }
                    self.text.push_str(part);
                } else {
                    let call = self.calls.last_mut().context("arguments without a call")?;
                    ensure!(event["index"] == call.0, "mixed calls");
                    call.3.push_str(part);
                }
            }
            "message_delta" => {
                self.count(&event["usage"])?;
                if let Some(stop) = event["delta"]["stop_reason"].as_str() {
                    // Claude Code asks for more by itself after a cut-off answer.
                    ensure!(
                        stop == if self.calls.is_empty() {
                            "end_turn"
                        } else {
                            "tool_use"
                        },
                        "answer cut off or refused"
                    );
                    self.stop = Some(stop.to_owned());
                }
            }
            "message_stop" => {
                ensure!(self.stop.is_some(), "missing stop reason");
                self.finished = true;
            }
            "content_block_stop" => self.thinking = false,
            "ping" => {}
            _ => bail!("unexpected event"),
        }
        Ok(())
    }

    // Later counts replace earlier ones. Server-side tools must stay unused.
    fn count(&mut self, usage: &Value) -> Result<()> {
        crate::protocol::check_tool_usage(usage)?;
        for key in [
            "input_tokens",
            "output_tokens",
            "cache_read_input_tokens",
            "cache_creation_input_tokens",
        ] {
            if let Some(count) = usage[key].as_u64() {
                self.usage.insert(key, count);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "flow_model.rs"]
mod model;
