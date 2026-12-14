//! Chat has no actionable partial items. A finish reason is provisional until
//! the optional usage chunk and [DONE] have been consumed.
use crate::ApiError;
use crate::ChatCall;
use crate::ResponseEvent;
use crate::ResponseStream;
use crate::error::parse_terminal_provider_error;
use codex_client::StreamResponse;
use codex_http_client::CodexHeaderMap;
use codex_protocol::ResponseItemId;
use codex_protocol::error::ResponseIncompleteError;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::TokenUsage;
use futures::StreamExt;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

const MAX_EVENT: usize = 1024 * 1024;
const MAX_STREAM: usize = 16 * MAX_EVENT;
const MAX_ARGUMENTS: usize = 2 * MAX_EVENT;
const MAX_CALLS: usize = 64;

type Events = mpsc::Sender<Result<ResponseEvent, ApiError>>;

fn incomplete(reason: &str) -> ApiError {
    ApiError::ResponseIncomplete(Box::new(ResponseIncompleteError {
        reason: format!("Chat Completions: {reason}"),
        response_id: None,
        partial_output: vec![],
        token_usage: None,
    }))
}

#[derive(Deserialize)]
struct Chunk {
    id: Option<String>,
    error: Option<Value>,
    choices: Option<Vec<Choice>>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    index: usize,
    message: Option<Value>,
    error: Option<Value>,
    #[serde(default)]
    delta: Delta,
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    tool_calls: Option<Vec<CallDelta>>,
    refusal: Option<String>,
    function_call: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CallDelta {
    index: usize,
    id: Option<String>,
    r#type: Option<String>,
    #[serde(default)]
    function: FunctionDelta,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    prompt_tokens: i64,
    completion_tokens: i64,
    total_tokens: i64,
    prompt_tokens_details: Option<PromptDetails>,
    completion_tokens_details: Option<CompletionDetails>,
}

#[derive(Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: i64,
}

#[derive(Deserialize)]
struct CompletionDetails {
    #[serde(default)]
    reasoning_tokens: i64,
}

impl Usage {
    fn checked(self) -> Result<TokenUsage, ApiError> {
        let cached = self.prompt_tokens_details.map_or(0, |d| d.cached_tokens);
        let reasoning = self
            .completion_tokens_details
            .map_or(0, |d| d.reasoning_tokens);
        if !(0..=self.prompt_tokens).contains(&cached)
            || !(0..=self.completion_tokens).contains(&reasoning)
            || self.prompt_tokens.checked_add(self.completion_tokens) != Some(self.total_tokens)
        {
            return Err(incomplete("invalid usage"));
        }
        Ok(TokenUsage {
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            cached_input_tokens: cached,
            reasoning_output_tokens: reasoning,
            ..Default::default()
        })
    }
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

#[derive(Default)]
struct Answer {
    id: Option<String>,
    text: String,
    calls: BTreeMap<usize, Pending>,
    argument_bytes: usize,
    finished: bool,
    usage: Option<TokenUsage>,
}

impl Answer {
    fn push(&mut self, data: &str) -> Result<Option<String>, ApiError> {
        let chunk: Chunk =
            serde_json::from_str(data).map_err(|_| incomplete("malformed or unsupported chunk"))?;
        if let Some(error) = chunk.error {
            // Never turn a late error into a compaction retry after output.
            if !self.finished
                && self.text.is_empty()
                && self.calls.is_empty()
                && chunk.choices.as_ref().is_none_or(Vec::is_empty)
                && let Some(terminal) = parse_terminal_provider_error(Some(&error), None)
            {
                return Err(terminal);
            }
            return Err(incomplete("provider reported a stream error"));
        }
        retain(&mut self.id, chunk.id)?;
        let choices = chunk.choices.ok_or_else(|| incomplete("missing choices"))?;
        if choices.is_empty()
            && self.finished
            && self.usage.is_none()
            && let Some(usage) = chunk.usage
        {
            self.usage = Some(usage.checked()?);
            return Ok(None);
        }
        let [choice]: [Choice; 1] = choices
            .try_into()
            .map_err(|_| incomplete("expected one choice"))?;
        if self.finished || choice.index != 0 || choice.message.is_some() || choice.error.is_some()
        {
            return Err(incomplete("unexpected choice or data after finish"));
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
        for part in delta.tool_calls.unwrap_or_default() {
            if part.index >= MAX_CALLS
                || part
                    .r#type
                    .as_deref()
                    .is_some_and(|kind| kind != "function")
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
                call.arguments.push_str(&args);
            }
        }
        let text = delta.content.filter(|s| !s.is_empty());
        if let Some(value) = &text {
            self.text.push_str(value);
        }
        match choice.finish_reason.as_deref() {
            None => {}
            Some("stop") if self.calls.is_empty() && !self.text.trim().is_empty() => {
                self.finished = true
            }
            Some("tool_calls") if !self.calls.is_empty() => self.finished = true,
            Some("length") => return Err(incomplete("length")),
            Some("content_filter") => return Err(ApiError::ContentFilter),
            Some(_) => return Err(incomplete("unsupported or mismatched finish reason")),
        }
        if let Some(usage) = chunk.usage {
            if !self.finished {
                return Err(incomplete("usage before finish"));
            }
            self.usage = Some(usage.checked()?);
        }
        Ok(text)
    }

    fn take_calls(&mut self) -> Result<Vec<ChatCall>, ApiError> {
        if !self.finished {
            return Err(incomplete("missing finish reason"));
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
            if !self.data.is_empty() {
                self.data.pop();
                return Ok(Some(std::mem::take(&mut self.data)));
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

async fn send(tx: &Events, event: ResponseEvent) -> Result<(), ApiError> {
    tx.send(Ok(event))
        .await
        .map_err(|_| incomplete("stream dropped"))
}

async fn read_answer(
    mut stream: StreamResponse,
    idle: Duration,
    tx: &Events,
    group: &str,
) -> Result<Answer, ApiError> {
    let mut answer = Answer::default();
    let mut frames = Frames::default();
    let mut remaining = MAX_STREAM;
    let mut deadline = Instant::now() + idle;
    let mut started = false;
    loop {
        let bytes = tokio::time::timeout_at(deadline, stream.bytes.next())
            .await
            .map_err(|_| incomplete("idle timeout"))?
            .ok_or_else(|| incomplete("EOF before [DONE]"))?
            .map_err(|_| incomplete("stream disconnected"))?;
        remaining = remaining
            .checked_sub(bytes.len())
            .ok_or_else(|| incomplete("stream too large"))?;
        for (i, byte) in bytes.iter().enumerate() {
            let Some(data) = frames.byte(*byte)? else {
                continue;
            };
            if data == "[DONE]" {
                if bytes[i + 1..].iter().any(|b| !b.is_ascii_whitespace()) {
                    return Err(incomplete("data after [DONE]"));
                }
                return Ok(answer);
            }
            let first_text = answer.text.is_empty();
            let text = answer.push(&data)?;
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
            if let Some(text) = text {
                if first_text {
                    send(
                        tx,
                        ResponseEvent::OutputItemAdded(message(group, String::new())),
                    )
                    .await?;
                }
                send(tx, ResponseEvent::OutputTextDelta(text)).await?;
            }
            deadline = Instant::now() + idle;
        }
    }
}

pub(crate) fn spawn_stream(
    stream: StreamResponse,
    idle: Duration,
    validate_batch: impl FnOnce(Vec<ChatCall>, &str) -> Result<Vec<ResponseItem>, ApiError>
    + Send
    + 'static,
) -> ResponseStream {
    let upstream_request_id = CodexHeaderMap::from_http(&stream.headers)
        .preferred_request_id()
        .map(str::to_owned);
    let (tx, rx_event) = mpsc::channel(64);
    tokio::spawn(async move {
        let group = Uuid::new_v4().to_string();
        let run = async {
            let mut answer = read_answer(stream, idle, &tx, &group).await?;
            let items = validate_batch(answer.take_calls()?, &group)?;
            if !answer.text.is_empty() {
                send(
                    &tx,
                    ResponseEvent::OutputItemDone(message(&group, answer.text)),
                )
                .await?;
            }
            for item in items {
                send(&tx, ResponseEvent::OutputItemAdded(item.clone())).await?;
                send(&tx, ResponseEvent::OutputItemDone(item)).await?;
            }
            send(
                &tx,
                ResponseEvent::Completed {
                    response_id: answer.id.unwrap_or_else(|| format!("chat_{group}")),
                    token_usage: answer.usage,
                    engine_timing: None,
                    usage_metadata: None,
                    reasoning_removals: None,
                    end_turn: None,
                },
            )
            .await
        };
        tokio::select! {
            _ = tx.closed() => {}
            result = run => if let Err(error) = result {
                let _ = tx.send(Err(error)).await;
            }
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
