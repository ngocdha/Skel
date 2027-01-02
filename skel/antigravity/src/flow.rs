//! What to send `agy` and its tool server, and when a step is done.
//!
//! This does no input or output. `session.rs` runs it over a process and a socket.
use crate::is_version;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use codex_claude_code::arguments::Check;
use codex_claude_code::arguments::mismatch;
use codex_claude_code::session::Call;
use codex_claude_code::session::Message;
use codex_claude_code::session::Piece;
use codex_claude_code::session::Request;
use codex_claude_code::session::blocks;
use serde_json::Value;
use serde_json::json;
use std::collections::VecDeque;

pub(crate) const SERVER: &str = "skel";
/// The agent in the private folder that holds Skel's prompt.
pub(crate) const AGENT: &str = "skel";
const MAX_ANSWER: usize = 1024 * 1024;
/// How often one step may send a call back.
const MAX_CORRECTIONS: u8 = 2;
/// What is left when an agent names no tools. They reach only tasks and resources, and here there
/// are none of either.
const HARMLESS: [&str; 3] = ["list_resources", "manage_task", "read_resource"];

pub const VERSION: &str = "another version of agy";
pub const SIGNED_OUT: &str = "signed out";
pub const VERIFY: &str = "Google wants the account verified";
pub const NO_MODEL: &str = "the model is not offered";
pub const NO_EFFORT: &str = "the effort is not offered";
pub const TOO_LONG: &str = "the conversation is too long for the model";
pub const OVERLOADED: &str = "the service failed or is overloaded";
pub const FILTERED: &str = "the answer was filtered";
pub const CUT_OFF: &str = "the answer was cut off or refused";
pub const EMPTY: &str = "empty answer";
pub const FOREIGN: &str = "a tool that is not Skel's";
pub const WRONG: &str = "wrong arguments again";
pub const FAILED: &str = "the request failed";
pub const TIER: &str = "not a personal plan";
/// `agy` names a tool `mcp_skel_NAME`, and takes 64 characters.
const MAX_NAME: usize = 55;

/// The plan's quota is used up. When it starts again is as `agy` words it, such as `2h30m0s`.
#[derive(Debug, Eq, PartialEq)]
pub struct Limit {
    pub resets_in: Option<String>,
}

impl std::fmt::Display for Limit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the plan's quota is used up")
    }
}

impl std::error::Error for Limit {}

/// Tokens of one model request. The input is all of it, with what came from the cache.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    pub input: i64,
    pub cached: i64,
    pub output: i64,
    pub thought: i64,
}

#[derive(Debug, PartialEq)]
pub struct Step {
    pub text: String,
    pub calls: Vec<Call>,
    /// Missing where no model was asked since the last step.
    pub usage: Option<Usage>,
}

/// A line to write, and to whom.
#[derive(Debug, PartialEq)]
pub(crate) enum Out {
    Agy(Value),
    /// The connection that asked, as `agy` may start its tool server again.
    Tools(usize, Value),
}

/// What `agy` still has to be asked for before a first prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stage {
    Greeting,
    Opening,
    Model,
    Effort,
    Idle,
    Answering,
}

#[derive(Debug)]
struct Asked {
    connection: usize,
    id: Value,
    name: String,
    arguments: Value,
}

#[derive(Debug)]
pub(crate) struct Flow {
    model: String,
    effort: String,
    system: String,
    tools: Vec<Value>,
    folder: String,
    stage: Stage,
    session: String,
    options: Value,
    /// The ID of the last request to `agy`. An answer to an earlier one counts for nothing.
    sent: u64,
    /// The conversation as the process holds it.
    seen: Vec<Message>,
    /// The same with what the step in progress adds.
    next: Vec<Message>,
    /// The call of the last step, and who waits for its result.
    open: Option<(Call, usize, Value)>,
    /// Calls that came while another one was out.
    waiting: VecDeque<Asked>,
    /// Begins the IDs of this process's calls, so that no other one has them.
    tag: String,
    calls: u64,
    /// A result that waits until the prompt before the last one has ended.
    held: Option<(u64, Out)>,
    text: String,
    /// The message of `agy`'s that the text so far belongs to.
    part: Option<String>,
    size: usize,
    /// What went wrong, unless more of an answer follows.
    trouble: Option<Trouble>,
    corrections: u8,
    /// What this prompt has used in all, and the last model request, until a step tells it.
    total: Usage,
    latest: Option<Usage>,
    out: Vec<Out>,
}

impl Flow {
    pub(crate) fn new(request: &Request, folder: &str, tag: &str) -> Self {
        let mut flow = Self {
            model: request.model.clone(),
            effort: request.effort.clone(),
            system: request.system.clone(),
            tools: plain(&request.tools),
            folder: folder.to_owned(),
            stage: Stage::Greeting,
            session: String::new(),
            options: Value::Null,
            sent: 0,
            seen: Vec::new(),
            next: Vec::new(),
            open: None,
            waiting: VecDeque::new(),
            tag: tag.to_owned(),
            calls: 0,
            held: None,
            text: String::new(),
            part: None,
            size: 0,
            trouble: None,
            corrections: 0,
            total: Usage::default(),
            latest: None,
            out: Vec::new(),
        };
        flow.ask(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false,
                },
                "clientInfo": {"name": "skel", "title": "Skel", "version": env!("CARGO_PKG_VERSION")},
            }),
        );
        flow
    }

    pub(crate) fn idle(&self) -> bool {
        self.stage == Stage::Idle
    }

    /// The model may be silent for longer than `agy` itself.
    pub(crate) fn answering(&self) -> bool {
        self.stage == Stage::Answering
    }

    pub(crate) fn take(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    fn ask(&mut self, method: &str, params: Value) {
        self.sent += 1;
        self.out.push(Out::Agy(
            json!({"jsonrpc": "2.0", "id": self.sent, "method": method, "params": params}),
        ));
    }

    /// Whether the request carries on from what this process already holds.
    pub(crate) fn continues(&self, request: &Request) -> bool {
        if !self.idle()
            || request.model != self.model
            || request.effort != self.effort
            || request.system != self.system
            || plain(&request.tools) != self.tools
        {
            return false;
        }
        let Some(new) = request.messages.strip_prefix(self.seen.as_slice()) else {
            return false;
        };
        let rest = match (&self.open, new) {
            (None, new) => new,
            (Some((call, ..)), [Message::Tool { tool_call_id, .. }, rest @ ..])
                if *tool_call_id == call.id =>
            {
                rest
            }
            _ => return false,
        };
        let asks = |m: &Message| matches!(m, Message::User { .. });
        rest.iter()
            .all(|m| asks(m) || matches!(m, Message::System { .. }))
            && (self.open.is_some() || rest.iter().any(asks))
    }

    /// Begin a step. A new process takes any request, and another only one that `continues` its
    /// conversation.
    pub(crate) fn begin(&mut self, request: &Request) -> Result<()> {
        ensure!(self.idle(), "a step is in progress");
        self.next.clone_from(&request.messages);
        self.text.clear();
        (self.part, self.size, self.trouble, self.corrections) = (None, 0, None, 0);
        self.stage = Stage::Answering;
        let new = &request.messages[self.seen.len()..];
        let Some((_, connection, id)) = self.open.take() else {
            let new = blocks(new);
            self.prompt(&new);
            return Ok(());
        };
        let Some((Message::Tool { content, .. }, rest)) = new.split_first() else {
            bail!("missing result");
        };
        // A prompt that comes while a call is out joins the turn, and the model sees it with the
        // result. So it has to go first.
        let result = result(connection, id, content, /*wrong*/ false);
        if rest.is_empty() {
            self.out.push(result);
        } else {
            // The two go different ways, and the end of the earlier prompt says that this one is there.
            self.held = Some((self.sent, result));
            let rest = blocks(rest);
            self.prompt(&rest);
        }
        Ok(())
    }

    fn prompt(&mut self, new: &[Value]) {
        // `agy` puts the blocks of a prompt together without a space.
        let texts: Vec<_> = new.iter().filter_map(|own| own["text"].as_str()).collect();
        let text = as_written(&texts.join("\n\n"));
        // It counts from nothing for each prompt.
        (self.total, self.latest) = Default::default();
        self.ask(
            "session/prompt",
            json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]}),
        );
    }

    /// Take one line of `agy`'s. After an error the process must be dropped.
    pub(crate) fn receive(
        &mut self,
        line: &Value,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Option<Step>> {
        let Some(method) = line["method"].as_str() else {
            // An earlier prompt ends as soon as the next one joins it.
            if line["id"] == self.sent {
                return self.answered(line);
            }
            if let Some((earlier, _)) = &self.held
                && line["id"] == *earlier
                && let Some((_, result)) = self.held.take()
            {
                self.out.push(result);
            }
            return Ok(None);
        };
        match method {
            "session/update" => self.update(&line["params"], on_piece)?,
            "session/request_permission" => {
                let call = &line["params"]["toolCall"];
                let own = call["name"].as_str().is_some_and(|name| self.is_own(name));
                let kind = if own { "allow_once" } else { "reject_once" };
                let options = line["params"]["options"].as_array();
                let option = options
                    .into_iter()
                    .flatten()
                    .find(|own| own["kind"] == kind);
                let outcome = match option {
                    Some(own) => json!({"outcome": "selected", "optionId": own["optionId"]}),
                    None => json!({"outcome": "cancelled"}),
                };
                self.out.push(Out::Agy(
                    json!({"jsonrpc": "2.0", "id": line["id"], "result": {"outcome": outcome}}),
                ));
                // Skel asks about its own calls itself, once they are there.
                ensure!(own, FOREIGN);
            }
            _ if line["id"].is_null() => {}
            _ => self.out.push(Out::Agy(json!({
                "jsonrpc": "2.0",
                "id": line["id"],
                "error": {"code": -32601, "message": "unsupported"},
            }))),
        }
        Ok(None)
    }

    fn answered(&mut self, line: &Value) -> Result<Option<Step>> {
        if let Some(error) = line.get("error") {
            let words = format!("{} {}", error["message"], error["data"]);
            return Err(match error["code"].as_i64() {
                Some(-32000) => anyhow::anyhow!(SIGNED_OUT),
                _ => Trouble::of(&words).into(),
            });
        }
        let result = &line["result"];
        match self.stage {
            Stage::Greeting => {
                let version = result["agentInfo"]["version"].as_str().unwrap_or_default();
                ensure!(is_version(version), VERSION);
                self.stage = Stage::Opening;
                let params = json!({
                    "cwd": self.folder,
                    "mcpServers": [],
                });
                self.ask("session/new", params);
            }
            Stage::Opening => {
                // Others can be billed for use, whatever the setting for credits says.
                let tier = result["_meta"]["antigravity"]["tier"]["id"].as_str();
                ensure!(tier.is_some_and(is_personal), TIER);
                let id = result["sessionId"].as_str().context("no session")?;
                id.clone_into(&mut self.session);
                self.options = result["configOptions"].clone();
                self.stage = Stage::Model;
                let model = self.model.clone();
                self.choose("model", &model, NO_MODEL)?;
            }
            Stage::Model | Stage::Effort => {
                self.options = result["configOptions"].clone();
                if self.stage == Stage::Model {
                    ensure!(self.is_chosen("model", &self.model), NO_MODEL);
                    self.stage = Stage::Effort;
                    let effort = self.effort.clone();
                    self.choose("thought_level", &effort, NO_EFFORT)?;
                } else {
                    ensure!(self.is_chosen("thought_level", &self.effort), NO_EFFORT);
                    self.stage = Stage::Idle;
                }
            }
            Stage::Idle => {}
            Stage::Answering => {
                if let Some(trouble) = self.trouble.take() {
                    return Err(trouble.into());
                }
                ensure!(result["stopReason"] == "end_turn", CUT_OFF);
                ensure!(!self.text.trim().is_empty(), EMPTY);
                return Ok(Some(self.step(None)));
            }
        }
        Ok(None)
    }

    fn option(&self, category: &str) -> Option<&Value> {
        let all = self.options.as_array()?;
        all.iter().find(|own| own["category"] == category)
    }

    fn is_chosen(&self, category: &str, value: &str) -> bool {
        let own = self.option(category);
        own.is_some_and(|own| own["currentValue"] == value)
    }

    fn choose(&mut self, category: &str, value: &str, missing: &'static str) -> Result<()> {
        let own = self.option(category).context(missing)?;
        let offered = own["options"].as_array().into_iter().flatten();
        ensure!(offered.clone().any(|one| one["value"] == value), missing);
        let params = json!({"sessionId": self.session, "configId": own["id"], "value": value});
        self.ask("session/set_config_option", params);
        Ok(())
    }

    /// Whether `name` is how `agy` calls a tool of Skel's.
    fn is_own(&self, name: &str) -> bool {
        let own = name
            .strip_prefix("mcp_")
            .and_then(|name| name.strip_prefix(SERVER))
            .and_then(|name| name.strip_prefix('_'));
        own.is_some_and(|own| self.tools.iter().any(|tool| tool["name"] == own))
    }

    fn update(&mut self, params: &Value, on_piece: &mut dyn FnMut(Piece)) -> Result<()> {
        let update = &params["update"];
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        if let "tool_call" | "tool_call_update" = kind {
            let name = update["name"].as_str();
            // An update can leave out the name that its call had.
            let known = match name {
                Some(name) => self.is_own(name) || HARMLESS.contains(&name),
                None => kind == "tool_call_update",
            };
            ensure!(known, FOREIGN);
        }
        if params["sessionId"] != self.session.as_str() || !self.answering() {
            return Ok(());
        }
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let Some(text) = update["content"]["text"].as_str() else {
                    return Ok(());
                };
                if text.is_empty() {
                    return Ok(());
                }
                self.size += text.len();
                ensure!(self.size <= MAX_ANSWER, "output limit");
                if kind == "agent_thought_chunk" {
                    on_piece(Piece::Thought(text));
                    return Ok(());
                }
                let part = update["messageId"].as_str().map(str::to_owned);
                // What goes on with a message is the model's.
                let goes_on = !self.text.is_empty() && self.part == part;
                if let Some(notice) = notice(text).filter(|_| !goes_on) {
                    // It asks again by itself after an answer that it could not read.
                    if !notice.contains("Model produced invalid output") {
                        self.trouble = Some(Trouble::of(notice));
                    }
                    return Ok(());
                }
                self.trouble = None;
                if !self.text.is_empty() && !goes_on {
                    self.say("\n\n", on_piece);
                }
                self.part = part;
                self.say(text, on_piece);
            }
            "usage_update" => {
                let own = &update["_meta"]["antigravity"]["turnUsage"];
                let count = |key: &str| own[key].as_i64().unwrap_or_default();
                if own.is_object() {
                    // Its count of the input leaves out what came from the cache.
                    let cached = count("cachedReadTokens");
                    let now = Usage {
                        input: count("inputTokens") + cached + count("cachedWriteTokens"),
                        cached,
                        output: count("outputTokens"),
                        thought: count("thoughtTokens"),
                    };
                    let before = std::mem::replace(&mut self.total, now);
                    // The size of the conversation is that of the last request, not of all.
                    if now.input > before.input {
                        self.latest = Some(Usage {
                            input: now.input - before.input,
                            cached: now.cached - before.cached,
                            output: now.output - before.output,
                            thought: now.thought - before.thought,
                        });
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn say(&mut self, text: &str, on_piece: &mut dyn FnMut(Piece)) {
        self.text.push_str(text);
        on_piece(Piece::Text(text));
    }

    /// Take one line from the tool server that `agy` started.
    pub(crate) fn serve(
        &mut self,
        connection: usize,
        line: &Value,
        check: Check,
    ) -> Result<Option<Step>> {
        let (id, params) = (line["id"].clone(), &line["params"]);
        let result = match line["method"].as_str() {
            Some("initialize") => json!({
                "protocolVersion": params["protocolVersion"],
                "capabilities": {"tools": {}},
                "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
            }),
            Some("tools/list") => json!({"tools": self.tools}),
            Some("ping") => json!({}),
            Some("tools/call") => {
                self.waiting.push_back(Asked {
                    connection,
                    id,
                    name: params["name"].as_str().unwrap_or_default().to_owned(),
                    arguments: params["arguments"].clone(),
                });
                return self.called(check);
            }
            _ if id.is_null() => return Ok(None),
            _ => {
                self.out.push(Out::Tools(
                    connection,
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unsupported"}}),
                ));
                return Ok(None);
            }
        };
        self.out.push(Out::Tools(
            connection,
            json!({"jsonrpc": "2.0", "id": id, "result": result}),
        ));
        Ok(None)
    }

    /// The next call as a step, if one waits and nothing is wrong with it. `agy` sends the calls of
    /// an answer one after the other, each once it has the result of the one before.
    pub(crate) fn called(&mut self, check: Check) -> Result<Option<Step>> {
        while self.answering()
            && let Some(asked) = self.waiting.pop_front()
        {
            match self.arguments(&asked.name, asked.arguments, check) {
                Ok(arguments) => {
                    let call = Call {
                        id: self.new_id(),
                        name: asked.name,
                        arguments,
                    };
                    return Ok(Some(self.step(Some((call, asked.connection, asked.id)))));
                }
                Err(reason) => {
                    ensure!(self.corrections < MAX_CORRECTIONS, WRONG);
                    self.corrections += 1;
                    let text = format!(
                        "Skel did not run this call: {reason}. Send it again with correct arguments."
                    );
                    let refused = result(asked.connection, asked.id, &text, /*wrong*/ true);
                    self.out.push(refused);
                }
            }
        }
        Ok(None)
    }

    fn arguments(&self, name: &str, mut own: Value, check: Check) -> Result<Value, String> {
        let tool = self.tools.iter().find(|tool| tool["name"] == name);
        let schema = &tool.ok_or_else(|| format!("no tool is called `{name}`"))?["inputSchema"];
        if own.is_null() {
            own = json!({});
        }
        // `agy` asks for this word with every call, for its own display.
        if schema["properties"]["toolSummary"].is_null()
            && let Some(own) = own.as_object_mut()
        {
            own.remove("toolSummary");
        }
        if let Some(wrong) = mismatch(schema, &own, "") {
            return Err(wrong);
        }
        if !own.is_object() {
            return Err("the arguments must be an object".into());
        }
        check(name, &own)?;
        Ok(own)
    }

    fn new_id(&mut self) -> String {
        self.calls += 1;
        format!("agy_{}_{}", self.tag, self.calls)
    }

    fn step(&mut self, call: Option<(Call, usize, Value)>) -> Step {
        let step = Step {
            text: std::mem::take(&mut self.text),
            calls: call.iter().map(|(call, ..)| call.clone()).collect(),
            usage: self.latest.take(),
        };
        self.open = call;
        self.seen = std::mem::take(&mut self.next);
        self.seen.push(Message::Assistant {
            content: (!step.text.is_empty()).then(|| step.text.clone()),
            tool_calls: step.calls.clone(),
        });
        self.stage = Stage::Idle;
        step
    }
}

/// What `agy` gets for a call.
fn result(connection: usize, id: Value, text: &str, wrong: bool) -> Out {
    let result = json!({
        "content": [{"type": "text", "text": shortened(text)}],
        "isError": wrong,
    });
    Out::Tools(
        connection,
        json!({"jsonrpc": "2.0", "id": id, "result": result}),
    )
}

/// The free plan, or one that Google sells to a person with its AI plans.
fn is_personal(tier: &str) -> bool {
    tier == "free-tier" || tier.starts_with("g1-")
}

/// Without the notes that only Claude Code reads, and without those whose names `agy` can't take.
pub(crate) fn plain(tools: &[Value]) -> Vec<Value> {
    let plain = |tool: &Value| {
        let mut tool = tool.clone();
        if let Some(own) = tool.as_object_mut() {
            own.remove("_meta");
        }
        tool
    };
    let fits = |tool: &&Value| {
        tool["name"]
            .as_str()
            .is_some_and(|name| name.len() <= MAX_NAME)
    };
    tools.iter().filter(fits).map(plain).collect()
}

/// `agy` runs a `/word` anywhere in a prompt as a command, and the model never sees it. With a
/// space of no width after the slash it is only text. A path has a second slash and stays as it is.
fn as_written(text: &str) -> String {
    let mut all = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        match bare.strip_prefix('/') {
            Some(rest) if !rest.is_empty() && !rest.contains('/') => {
                all.push_str("/\u{200b}");
                all.push_str(&word[1..]);
            }
            _ => all.push_str(word),
        }
    }
    all
}

/// Cuts the middle out, as `agy` would, but without pointing to a file that no tool here can read.
/// Skel's tools stay below this by themselves.
fn shortened(text: &str) -> std::borrow::Cow<'_, str> {
    if text.len() <= crate::MAX_RESULT_BYTES {
        return text.into();
    }
    let half = crate::MAX_RESULT_BYTES / 2 - 100;
    let head = &text[..text.floor_char_boundary(half)];
    let tail = &text[text.ceil_char_boundary(text.len() - half)..];
    let left = text.len() - head.len() - tail.len();
    format!("{head}\n[Skel left out {left} bytes here. Ask for a smaller part.]\n{tail}").into()
}

/// The words of a notice that `agy` shows in the place of an answer: a piece of its own, on one
/// line, with a warning sign.
fn notice(text: &str) -> Option<&str> {
    let framed = text.starts_with(['\n', '\r']) && text.ends_with('\n');
    let own = text.trim().strip_prefix("\u{26a0} ")?;
    if own.contains('\n') && framed {
        return None;
    }
    let known = ["agent executor error: ", "failed to construct executor: "];
    (framed || known.iter().any(|lead| own.starts_with(lead))).then_some(own)
}

#[derive(Debug, Eq, PartialEq)]
enum Trouble {
    Limit(Option<String>),
    Other(&'static str),
}

impl Trouble {
    /// By the words that `agy` and Google's service have for it.
    fn of(words: &str) -> Self {
        let has = |all: &[&str]| all.iter().any(|own| words.contains(own));
        if has(&["VALIDATION_REQUIRED"]) {
            return Self::Other(VERIFY);
        }
        if has(&[
            "quota reached",
            "limit reached",
            "exhausted your",
            "RESOURCE_EXHAUSTED",
        ]) {
            let after = words.split_once("Resets in ").map(|(_, after)| after);
            let time = after.map(|after| {
                let time = |c: &char| c.is_ascii_digit() || "hms".contains(*c);
                after.chars().take_while(time).take(16).collect::<String>()
            });
            return Self::Limit(time.filter(|own| !own.is_empty()));
        }
        Self::Other(
            if has(&["UNAUTHENTICATED", "uthentication required", "not signed in"]) {
                SIGNED_OUT
            } else if has(&["content safety filters", "blocked by Gemini's filters"]) {
                FILTERED
            } else if has(&["exceeds the maximum number of tokens", "prompt is too long"]) {
                TOO_LONG
            } else if has(&[
                "UNAVAILABLE",
                "INTERNAL",
                "DEADLINE_EXCEEDED",
                "network issue",
            ]) {
                OVERLOADED
            } else {
                FAILED
            },
        )
    }
}

impl From<Trouble> for anyhow::Error {
    fn from(own: Trouble) -> Self {
        match own {
            Trouble::Limit(resets_in) => Limit { resets_in }.into(),
            Trouble::Other(why) => anyhow::anyhow!(why),
        }
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
