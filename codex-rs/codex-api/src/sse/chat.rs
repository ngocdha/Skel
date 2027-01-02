//! Chat has no actionable partial items. A finish reason is provisional until
//! the optional usage chunk and [DONE] have been consumed.
//!
//! Servers add fields of their own. Skel acts only on text and tool calls, so
//! a field it does not know is ignored. What a call needs before it may run
//! is checked as strictly as before. Thinking is shown and saved as an item
//! of its own. Core's Chat history sends it to no model.
use crate::ApiError;
use crate::ChatCall;
use crate::ChatThought;
use crate::PromptProgress;
use crate::ResponseEvent;
use crate::ResponseStream;
use crate::api_bridge::names_spent_balance;
use crate::error::parse_terminal_provider_error;
use crate::sse::ReplyLoop;
use crate::sse::Silence;
use crate::sse::Wait;
use crate::sse::finish_body;
use crate::sse::is_chunked;
use crate::sse::responses_error::retry_delay_in;
use codex_client::ByteStream;
use codex_client::StreamResponse;
use codex_http_client::CodexHeaderMap;
use codex_http_client::RetryAfter;
use codex_protocol::ResponseItemId;
use codex_protocol::error::IncompleteKind;
use codex_protocol::error::ResponseIncompleteError;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::TokenUsage;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::HashSet;
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

const MAX_EVENT: usize = 1024 * 1024;
/// Bytes on the wire, not of text. A server wraps each token in about 280 bytes of JSON, so this
/// is some 240,000 tokens.
const MAX_STREAM: usize = 64 * MAX_EVENT;
const MAX_ARGUMENTS: usize = 2 * MAX_EVENT;
const MAX_CALLS: usize = 64;
// The most of a server's own words that a reason may carry.
const MAX_REASON: usize = 160;
const MAX_FINISH: usize = 32;
const MAX_CODE: usize = 64;

type Events = mpsc::Sender<Result<ResponseEvent, ApiError>>;

fn incomplete(reason: &str) -> ApiError {
    incomplete_as(IncompleteKind::Final, reason)
}

fn incomplete_as(kind: IncompleteKind, reason: &str) -> ApiError {
    ApiError::ResponseIncomplete(Box::new(ResponseIncompleteError {
        kind,
        reason: format!("Chat Completions: {reason}"),
        response_id: None,
        partial_output: vec![],
        token_usage: None,
    }))
}

/// A server's own words in a reason: printable ASCII only, and not many.
fn bounded(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|c| {
            if c == ' ' || c.is_ascii_graphic() {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// The server's own message and code, as far as it gave them.
fn told(error: &Value) -> String {
    let message = [error.get("message"), Some(error)]
        .into_iter()
        .flatten()
        .find_map(Value::as_str)
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .map(|message| bounded(message, MAX_REASON));
    let code = [error.get("code"), error.get("type")]
        .into_iter()
        .flatten()
        .find_map(|code| match code {
            Value::String(code) if !code.is_empty() => Some(bounded(code, MAX_CODE)),
            Value::Number(code) => Some(code.to_string()),
            _ => None,
        });
    match (message, code) {
        (Some(message), Some(code)) => format!("{message} ({code})"),
        (Some(text), None) | (None, Some(text)) => text,
        (None, None) => "no reason given".into(),
    }
}

/// The same request again can succeed after these. The kind is the one that
/// Core asks again for on Chat and that keeps the message.
fn passing_error(error: &Value) -> Option<ApiError> {
    // Waiting does not refill a balance, whether an HTTP status or the stream says it.
    if names_spent_balance(error) {
        return None;
    }
    let names = [error.get("code"), error.get("type")];
    let names = names.into_iter().flatten().map(|name| match name {
        Value::String(name) => name.to_ascii_lowercase().replace(['_', '-', ' '], ""),
        name => name.to_string(),
    });
    let mut told = told(error);
    let mut limited = false;
    let mut overloaded = false;
    for name in names {
        if name == "insufficientquota" {
            // Waiting does not help, whatever code stands beside it.
            return None;
        }
        limited |= ["ratelimit", "toomanyrequests"]
            .iter()
            .any(|own| name.contains(own))
            || matches!(name.as_str(), "slowdown" | "429");
        overloaded |= name.contains("overload") || matches!(name.as_str(), "503" | "529");
    }
    if !limited && !overloaded {
        return None;
    }
    if !limited {
        told.insert_str(0, "the server is overloaded: ");
    }
    let message = error.get("message").and_then(Value::as_str);
    Some(ApiError::RateLimitExceeded {
        message: told,
        retry_after: message
            .and_then(retry_delay_in)
            .and_then(RetryAfter::from_delay),
    })
}

// Each function puts its field's name before an error from inside the field,
// so the reason says where a chunk could not be read.
mod field {
    use serde::Deserialize;
    use serde::Deserializer;
    use serde::de::Error;

    macro_rules! named {
        ($($function:ident $name:literal),*) => {$(
            pub(super) fn $function<'de, D, T>(from: D) -> Result<T, D::Error>
            where
                D: Deserializer<'de>,
                T: Deserialize<'de>,
            {
                T::deserialize(from)
                    .map_err(|error| D::Error::custom(format_args!(concat!($name, ": {}"), error)))
            }
        )*};
    }
    named!(
        id "id", choices "choices", index "index", delta "delta",
        finish_reason "finish_reason", role "role", content "content",
        tool_calls "tool_calls", kind "type", function "function", name "name",
        arguments "arguments"
    );
}

// Only the fields Skel acts on are typed. A known field of the wrong type and
// a known field given twice still fail the chunk.
#[derive(Deserialize)]
struct Chunk {
    #[serde(default, deserialize_with = "field::id")]
    id: Option<String>,
    error: Option<Value>,
    #[serde(default, deserialize_with = "field::choices")]
    choices: Option<Vec<Choice>>,
    usage: Option<Value>,
    /// From llama.cpp, where the request asks for it.
    prompt_progress: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(deserialize_with = "field::index")]
    index: usize,
    message: Option<Value>,
    error: Option<Value>,
    #[serde(default, deserialize_with = "field::delta")]
    delta: Delta,
    #[serde(default, deserialize_with = "field::finish_reason")]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct Delta {
    #[serde(default, deserialize_with = "field::role")]
    role: Option<String>,
    #[serde(default, deserialize_with = "field::content")]
    content: Option<String>,
    #[serde(default, deserialize_with = "field::tool_calls")]
    tool_calls: Option<Vec<CallDelta>>,
    refusal: Option<Value>,
    function_call: Option<Value>,
    // Thinking: llama.cpp, DeepSeek and older vLLM use the first name, and
    // Ollama, LM Studio, vLLM and OpenRouter the second.
    reasoning_content: Option<Value>,
    reasoning: Option<Value>,
}

impl Delta {
    /// Thinking is text under either name. Null and other values are no thought.
    fn thought(&self) -> Option<ChatThought> {
        let text = |value: &Option<Value>| {
            let text = value.as_ref()?.as_str()?;
            (!text.is_empty()).then(|| text.to_owned())
        };
        text(&self.reasoning_content)
            .map(ChatThought::ReasoningContent)
            .or_else(|| text(&self.reasoning).map(ChatThought::Reasoning))
    }

    fn is_empty(&self) -> bool {
        self.content.as_deref().is_none_or(str::is_empty)
            && self.tool_calls.as_deref().is_none_or(<[_]>::is_empty)
            && self.thought().is_none()
            && self.refusal.is_none()
            && self.function_call.is_none()
    }
}

#[derive(Deserialize)]
struct CallDelta {
    #[serde(deserialize_with = "field::index")]
    index: usize,
    #[serde(default, deserialize_with = "field::id")]
    id: Option<String>,
    #[serde(default, rename = "type", deserialize_with = "field::kind")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "field::function")]
    function: FunctionDelta,
}

#[derive(Default, Deserialize)]
struct FunctionDelta {
    #[serde(default, deserialize_with = "field::name")]
    name: Option<String>,
    #[serde(default, deserialize_with = "field::arguments")]
    arguments: Option<String>,
}

/// Other names for the part of the prompt that came from the server's cache: DeepSeek's, Moonshot's,
/// and the one that gateways pass on from Claude.
const CACHED: [&str; 3] = [
    "prompt_cache_hit_tokens",
    "cached_tokens",
    "cache_read_input_tokens",
];

/// Read a usage report as far as it goes. Servers count thinking and cached
/// tokens in different places, so the counts may not add up. The larger total
/// stands: compaction may then start earlier, never later. Without both the
/// prompt and the completion count the report is of no use.
fn usage(report: &Value) -> Option<TokenUsage> {
    let count = |from: &Value, key: &str| from.get(key)?.as_i64().filter(|n| *n >= 0);
    let detail = |object: &str, key: &str| count(report.get(object)?, key);
    let input = count(report, "prompt_tokens")?;
    let output = count(report, "completion_tokens")?;
    let cached = detail("prompt_tokens_details", "cached_tokens").or_else(|| {
        let own = CACHED.iter().find_map(|key| count(report, key));
        // A server with more of them than input counts them beside it, as Anthropic does. Then none
        // counts: all of the input would pass for cached, at a price too low.
        own.filter(|cached| *cached <= input)
    });
    let cached = cached.unwrap_or(0).min(input);
    let written = detail("prompt_tokens_details", "cache_write_tokens")
        .or_else(|| count(report, "cache_creation_input_tokens"));
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: count(report, "total_tokens")
            .unwrap_or(0)
            .max(input.saturating_add(output)),
        cached_input_tokens: cached,
        cache_write_input_tokens: written.unwrap_or(0).min(input - cached),
        reasoning_output_tokens: detail("completion_tokens_details", "reasoning_tokens")
            .unwrap_or(0),
        ..Default::default()
    })
}

#[derive(Default)]
struct Pending {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
}

fn retain(slot: &mut Option<String>, fragment: Option<String>) -> Result<(), ApiError> {
    if let Some(value) = fragment.filter(|s| !s.is_empty()) {
        if value.len() > 512 || value.trim() != value || slot.as_ref().is_some_and(|v| v != &value)
        {
            return Err(incomplete("invalid or conflicting identifier"));
        }
        *slot = Some(value);
    }
    Ok(())
}

/// A finish reason that ends the turn with an error once the stream is drained.
#[derive(Clone, Copy)]
enum CutOff {
    Length,
    ContentFilter,
    /// The model was done before it said or called anything.
    Empty,
}

/// What one chunk gives the person to read.
#[derive(Default)]
struct Step {
    thought: Option<ChatThought>,
    text: Option<String>,
    progress: Option<PromptProgress>,
}

#[derive(Default)]
struct Answer {
    id: Option<String>,
    text: String,
    calls: BTreeMap<usize, Pending>,
    argument_bytes: usize,
    /// Whether the model thought at all.
    thought: bool,
    /// The thought being shown. It is whole when the text starts, or before
    /// the calls of an answer without text. The name of its first piece stands.
    thinks: Option<ChatThought>,
    /// The finish reason as the server gave it, once there is one.
    finish: Option<String>,
    cut_off: Option<CutOff>,
    usage: Option<TokenUsage>,
    reply: ReplyLoop,
}

impl Answer {
    /// A cut-off answer keeps its finish reason whatever ends the stream, and
    /// an incomplete answer carries the usage the provider reported.
    fn fail(&self, error: ApiError, group: &str) -> ApiError {
        let error = match self.cut_off {
            Some(CutOff::Length) => incomplete("length"),
            Some(CutOff::ContentFilter) => return ApiError::ContentFilter,
            Some(CutOff::Empty) => {
                let reason = match self.thought {
                    true => "the answer was only thinking",
                    false => "empty answer",
                };
                incomplete_as(IncompleteKind::Empty, reason)
            }
            None => error,
        };
        match (error, &self.usage) {
            (ApiError::ResponseIncomplete(mut error), Some(usage)) => {
                error.token_usage.get_or_insert_with(|| usage.clone());
                error
                    .response_id
                    .get_or_insert_with(|| self.response_id(group));
                ApiError::ResponseIncomplete(error)
            }
            (error, _) => error,
        }
    }

    /// Whether anything of the answer has come. Some servers open it with an empty chunk.
    fn has_begun(&self) -> bool {
        self.finish.is_some() || self.thought || !self.text.is_empty() || !self.calls.is_empty()
    }

    fn response_id(&self, group: &str) -> String {
        self.id.clone().unwrap_or_else(|| format!("chat_{group}"))
    }

    fn push(&mut self, data: &str) -> Result<Step, ApiError> {
        let chunk: Chunk = serde_json::from_str(data).map_err(|error| {
            let error = bounded(&error.to_string(), MAX_REASON);
            incomplete(&format!("unreadable chunk: {error}"))
        })?;
        let choices = chunk.choices.iter().flatten();
        let error = chunk
            .error
            .as_ref()
            .or_else(|| choices.clone().find_map(|choice| choice.error.as_ref()));
        if let Some(error) = error {
            // Never turn a late error into a retry or a compaction after output.
            // OpenRouter's error has a choice beside it, with nothing in it.
            let before_output = !self.has_begun()
                && choices
                    .clone()
                    .all(|choice| choice.message.is_none() && choice.delta.is_empty());
            if before_output
                && let Some(kind) = parse_terminal_provider_error(Some(error), None)
                    .or_else(|| passing_error(error))
            {
                return Err(kind);
            }
            return Err(incomplete(&format!(
                "provider reported a stream error: {}",
                told(error)
            )));
        }
        retain(&mut self.id, chunk.id)?;
        let progress = chunk
            .prompt_progress
            .and_then(|own| PromptProgress::deserialize(own).ok());
        let choices = chunk.choices.ok_or_else(|| incomplete("missing choices"))?;
        // A report may come on any chunk, before or after the finish. The
        // latest one that can be read counts. It never ends the answer.
        if let Some(report) = &chunk.usage {
            match usage(report) {
                Some(usage) => self.usage = Some(usage),
                None => tracing::debug!("ignored a Chat usage report without both counts"),
            }
        }
        if choices.is_empty() {
            // The usage chunk, or the chunk Azure opens with.
            return Ok(Step {
                progress,
                ..Step::default()
            });
        }
        let [choice]: [Choice; 1] = choices
            .try_into()
            .map_err(|_| incomplete("expected one choice"))?;
        if choice.index != 0 || choice.message.is_some() {
            return Err(incomplete("unexpected choice index or message"));
        }
        let delta = choice.delta;
        if delta
            .role
            .as_deref()
            .is_some_and(|role| role != "assistant")
            || delta.function_call.is_some()
            || delta.refusal.is_some()
        {
            return Err(incomplete(
                "unexpected role, refusal or legacy function call",
            ));
        }
        let mut thought = delta.thought();
        if let Some(finish) = &self.finish {
            // OpenRouter ends with a usage chunk whose choice repeats the
            // finish reason. Anything more would be a second answer.
            return if delta.is_empty() && choice.finish_reason.as_ref().is_none_or(|r| r == finish)
            {
                Ok(Step::default())
            } else {
                Err(incomplete("text, thinking or a call after the finish"))
            };
        }
        self.thought |= thought.is_some();
        let looped = thought
            .as_mut()
            .is_some_and(|own| self.reply.thought(own.text_mut()))
            || delta
                .content
                .as_ref()
                .is_some_and(|own| self.reply.answer(own));
        if looped {
            return Err(incomplete(ReplyLoop::REASON));
        }
        // A thought after the text began is neither shown nor kept: the text
        // is Core's open item by then.
        let thought = thought.filter(|_| self.text.is_empty());
        for part in delta.tool_calls.unwrap_or_default() {
            if part.index >= MAX_CALLS
                || part.kind.as_deref().is_some_and(|kind| kind != "function")
            {
                return Err(incomplete("invalid call index or type"));
            }
            let call = self.calls.entry(part.index).or_default();
            retain(&mut call.id, part.id)?;
            retain(&mut call.name, part.function.name)?;
            if let Some(args) = part.function.arguments {
                self.argument_bytes += args.len();
                if self.argument_bytes > MAX_ARGUMENTS {
                    return Err(incomplete("tool arguments too large"));
                }
                if self.reply.arguments(&args) {
                    return Err(incomplete(ReplyLoop::REASON));
                }
                call.arguments.push_str(&args);
            }
        }
        let text = delta.content.filter(|s| !s.is_empty());
        if let Some(value) = &text {
            self.text.push_str(value);
        }
        let step = Step {
            thought,
            text,
            progress,
        };
        let Some(finish) = choice.finish_reason else {
            return Ok(step);
        };
        let called = !self.calls.is_empty();
        match finish.as_str() {
            "stop" if called => {
                return Err(incomplete("finish reason stop with a tool call pending"));
            }
            "stop" if !self.text.trim().is_empty() => {}
            // Keep reading after this and the next ones, so the usage chunk that follows is
            // not lost.
            "stop" => self.cut_off = Some(CutOff::Empty),
            "tool_calls" if called => {}
            "tool_calls" => {
                return Err(incomplete("finish reason tool_calls without a tool call"));
            }
            // Mistral says `model_length` when the model's own window is full.
            "length" | "model_length" => self.cut_off = Some(CutOff::Length),
            "content_filter" => self.cut_off = Some(CutOff::ContentFilter),
            other => {
                let other = bounded(other, MAX_FINISH);
                return Err(incomplete(&format!("unsupported finish reason `{other}`")));
            }
        }
        self.finish = Some(finish);
        Ok(step)
    }

    fn take_calls(&mut self) -> Result<Vec<ChatCall>, ApiError> {
        if self.finish.is_none() {
            return Err(incomplete("missing finish reason"));
        }
        if self.cut_off.is_some() {
            // `fail` reports the finish reason.
            return Err(incomplete("cut off"));
        }
        let mut ids = HashSet::new();
        let mut calls = Vec::new();
        for (index, (key, call)) in std::mem::take(&mut self.calls).into_iter().enumerate() {
            let id = call.id.ok_or_else(|| incomplete("missing tool ID"))?;
            let name = call.name.ok_or_else(|| incomplete("missing tool name"))?;
            if index != key || !ids.insert(id.clone()) || call.arguments.is_empty() {
                return Err(incomplete("incomplete or duplicate tool call"));
            }
            calls.push(ChatCall::new(id, name, call.arguments));
        }
        Ok(calls)
    }
}

// Bound the raw frame *before* trying to parse any line, even if the peer never
// sends a newline. CR, LF and CRLF may all straddle transport chunks.
#[derive(Default)]
struct Frames {
    line: Vec<u8>,
    data: String,
    size: usize,
    after_cr: bool,
}

impl Frames {
    fn byte(&mut self, byte: u8) -> Result<Option<String>, ApiError> {
        if std::mem::replace(&mut self.after_cr, byte == b'\r') && byte == b'\n' {
            return Ok(None);
        }
        self.size += 1;
        if self.size > MAX_EVENT {
            return Err(incomplete("SSE event too large"));
        }
        if !matches!(byte, b'\r' | b'\n') {
            self.line.push(byte);
        } else if self.line.is_empty() {
            self.size = 0;
            let mut data = std::mem::take(&mut self.data);
            data.pop();
            // An event without data, as some gateways send, is a keepalive.
            if !data.trim().is_empty() {
                return Ok(Some(data));
            }
        } else {
            let line = std::str::from_utf8(&self.line).map_err(|_| incomplete("invalid UTF-8"))?;
            if let Some(value) = line.strip_prefix("data:") {
                self.data.push_str(value.strip_prefix(' ').unwrap_or(value));
                self.data.push('\n');
            } else if !line.starts_with(':')
                && !matches!(line, "event: message" | "event:message")
                && !line.starts_with("id:")
                && !line.starts_with("retry:")
            {
                return Err(incomplete("unexpected SSE field"));
            }
            self.line.clear();
        }
        Ok(None)
    }
}

fn message(group: &str, text: String) -> ResponseItem {
    ResponseItem::Message {
        id: Some(ResponseItemId::with_suffix("msg_chat", group)),
        role: "assistant".into(),
        content: vec![ContentItem::OutputText {
            text,
            annotations: None,
            logprobs: None,
        }],
        encrypted_content: None,
        status: None,
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

/// What the model thought before it wrote. Nothing in it is sealed. Its ID has the
/// name that the server gave it, under which Core's Chat history returns it.
fn thought(group: &str, mut whole: ChatThought) -> ResponseItem {
    let id = ResponseItemId::with_suffix(whole.id_prefix(), group);
    let text = std::mem::take(whole.text_mut());
    ResponseItem::Reasoning {
        id: Some(id),
        summary: vec![ReasoningItemReasoningSummary::SummaryText { text }],
        content: None,
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

async fn send(tx: &Events, event: ResponseEvent) -> Result<(), ApiError> {
    tx.send(Ok(event))
        .await
        .map_err(|_| incomplete("stream dropped"))
}

async fn read_answer(
    body: &mut ByteStream,
    silence: Silence,
    tx: &Events,
    group: &str,
    answer: &mut Answer,
) -> Result<(), ApiError> {
    let mut frames = Frames::default();
    let mut remaining = MAX_STREAM;
    let mut wait = Wait::new(silence, Instant::now(), Instant::now());
    let mut started = false;
    loop {
        // A server that is done with its answer and sends no `[DONE]` would leave it out again.
        let stopped = match answer.finish {
            Some(_) => IncompleteKind::Final,
            None => IncompleteKind::Broken,
        };
        let bytes = tokio::time::timeout_at(wait.deadline(), body.next())
            .await
            .map_err(|_| {
                wait.unbegun().unwrap_or_else(|| match wait.quiet() {
                    // It is there and does not go on. Another request would wait as long.
                    Some(reason) => incomplete(&reason),
                    None => incomplete_as(stopped, "idle timeout"),
                })
            })?
            .ok_or_else(|| incomplete_as(stopped, "EOF before [DONE]"))?
            .map_err(|_| incomplete_as(IncompleteKind::Broken, "stream disconnected"))?;
        // The `[DONE]` frame ends the answer. Count bytes only through it and
        // ignore what follows, so the outcome cannot depend on how the
        // transport split the body.
        for (i, byte) in bytes.iter().enumerate() {
            if i >= remaining {
                return Err(incomplete("stream too large"));
            }
            let Some(data) = frames.byte(*byte)? else {
                continue;
            };
            if data == "[DONE]" {
                return Ok(());
            }
            let first_text = answer.text.is_empty();
            let step = answer.push(&data)?;
            if answer.has_begun() || step.progress.is_some() {
                wait.begun();
            }
            if !started {
                send(
                    tx,
                    ResponseEvent::Created {
                        response_id: answer.id.clone(),
                    },
                )
                .await?;
                started = true;
            }
            if let Some(progress) = step.progress {
                send(tx, ResponseEvent::PromptProgress(progress)).await?;
            }
            if let Some(mut part) = step.thought {
                let delta = std::mem::take(part.text_mut());
                if answer.thinks.is_none() {
                    let opened = thought(group, part.clone());
                    send(tx, ResponseEvent::OutputItemAdded(opened)).await?;
                }
                answer
                    .thinks
                    .get_or_insert(part)
                    .text_mut()
                    .push_str(&delta);
                send(
                    tx,
                    ResponseEvent::ReasoningSummaryDelta {
                        delta,
                        summary_index: 0,
                    },
                )
                .await?;
            }
            if let Some(text) = step.text {
                if first_text {
                    // Core has one open item. The thought ends where the text starts.
                    if let Some(whole) = answer.thinks.take() {
                        send(tx, ResponseEvent::OutputItemDone(thought(group, whole))).await?;
                    }
                    send(
                        tx,
                        ResponseEvent::OutputItemAdded(message(group, String::new())),
                    )
                    .await?;
                }
                send(tx, ResponseEvent::OutputTextDelta(text)).await?;
            }
            wait.event();
        }
        // A comment or a part of a frame is no event, and still shows the server is there.
        if !bytes.is_empty() {
            wait.bytes();
        }
        remaining -= bytes.len();
    }
}

pub(crate) fn spawn_stream(
    stream: StreamResponse,
    silence: impl Into<Silence>,
    validate_batch: impl FnOnce(Vec<ChatCall>, &str) -> Result<Vec<ResponseItem>, ApiError>
    + Send
    + 'static,
) -> ResponseStream {
    let upstream_request_id = CodexHeaderMap::from_http(&stream.headers)
        .preferred_request_id()
        .map(str::to_owned);
    let chunked = is_chunked(&stream.headers);
    let silence = silence.into();
    let mut body = stream.bytes;
    let (tx, rx_event) = mpsc::channel(64);
    tokio::spawn(async move {
        let group = Uuid::new_v4().to_string();
        let run = async {
            let mut answer = Answer::default();
            let read = read_answer(&mut body, silence, &tx, &group, &mut answer).await;
            let items = read
                .and_then(|()| answer.take_calls())
                .and_then(|calls| validate_batch(calls, &group))
                .map_err(|error| answer.fail(error, &group))?;
            // No text followed this thought. It ends here, before the calls.
            if let Some(whole) = answer.thinks.take() {
                send(&tx, ResponseEvent::OutputItemDone(thought(&group, whole))).await?;
            }
            if !answer.text.is_empty() {
                let text = std::mem::take(&mut answer.text);
                send(&tx, ResponseEvent::OutputItemDone(message(&group, text))).await?;
            }
            for item in items {
                send(&tx, ResponseEvent::OutputItemAdded(item.clone())).await?;
                send(&tx, ResponseEvent::OutputItemDone(item)).await?;
            }
            send(
                &tx,
                ResponseEvent::Completed {
                    response_id: answer.response_id(&group),
                    token_usage: answer.usage,
                    engine_timing: None,
                    usage_metadata: None,
                    reasoning_removals: None,
                    end_turn: None,
                },
            )
            .await
        };
        let whole = tokio::select! {
            _ = tx.closed() => false,
            result = run => match result {
                Ok(()) => true,
                Err(error) => {
                    let _ = tx.send(Err(error)).await;
                    false
                }
            }
        };
        drop(tx);
        // All has been told, so what comes after `[DONE]` changes nothing.
        if whole && chunked {
            finish_body(&mut body).await;
        }
    });
    ResponseStream {
        routing_affinity: None,
        rx_event,
        upstream_request_id,
        interrupt: None,
    }
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
