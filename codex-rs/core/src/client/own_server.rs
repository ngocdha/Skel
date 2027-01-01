//! What a server of the user's own takes differently from OpenAI's. llama.cpp drops every tool
//! that is not a function, and says so only in its log, so the patch tool goes out as one and its
//! calls come back as Core knows them. The saved history has them in Core's way alone.
//!
//! Some servers also leave a model's thoughts in its answer, between `<think>` tags. Those are
//! taken out here for every server that has no other way to tell them.
use super::arguments;
use super::chat;
use codex_api::ApiError;
use codex_api::ResponseEvent;
use codex_api::TransportError;
use codex_protocol::ResponseItemId;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ResponseItem;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolSpec;
use futures::Stream;
use futures::StreamExt;
use serde_json::Value;
use serde_json::json;
use std::borrow::Cow;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

const PATCH: &str = "apply_patch";
const OPEN: &str = "<think>";
const CLOSE: &str = "</think>";

/// What a server turned out to refuse. It holds for the session.
#[derive(Debug, Default)]
pub(super) struct Refused {
    late_instructions: AtomicBool,
    progress: AtomicBool,
}

impl Refused {
    /// Whether instructions may stand after the first message only as a user's.
    pub(super) fn late_instructions(&self) -> bool {
        self.late_instructions.load(Ordering::Relaxed)
    }

    pub(super) fn progress(&self) -> bool {
        self.progress.load(Ordering::Relaxed)
    }

    /// All that is known, to see whether a request taught something.
    pub(super) fn known(&self) -> [bool; 2] {
        [self.late_instructions(), self.progress()]
    }

    /// Whether `error` says something new of this kind, so that the same request can succeed in
    /// another form. The server read none of it, so nothing is done twice.
    pub(super) fn learns(&self, error: &ApiError) -> bool {
        let ApiError::Transport(TransportError::Http {
            status,
            body: Some(body),
            ..
        }) = error
        else {
            return false;
        };
        if !matches!(status.as_u16(), 400 | 422 | 500) {
            return false;
        }
        let said = said(body).to_lowercase();
        let new = |own: &AtomicBool| !own.swap(true, Ordering::Relaxed);
        // The template of Qwen3.5 says "System message must be at the beginning."
        if said.contains("system message must")
            || said.contains("system role not supported")
            || said.contains("only the first message can be a system")
        {
            return new(&self.late_instructions);
        }
        said.contains("return_progress") && new(&self.progress)
    }
}

/// The words of an error without the request that some servers repeat in it.
fn said(body: &str) -> Cow<'_, str> {
    let parsed = serde_json::from_str::<Value>(body).ok();
    let message = parsed.as_ref().and_then(|body| {
        [body.pointer("/error/message"), body.get("detail"), body.get("error")]
            .into_iter()
            .flatten()
            .find(|own| !own.is_null())
            .map(|own| match own.as_str() {
                Some(text) => text.to_owned(),
                None => own.to_string(),
            })
    });
    message.map_or(Cow::Borrowed(body), Cow::Owned)
}

/// The tools as functions. Skel offers no other kind than these two on such a route.
pub(super) fn tools(specs: &[ToolSpec]) -> Vec<ToolSpec> {
    specs
        .iter()
        .map(|spec| match spec {
            ToolSpec::Freeform(tool) if tool.name == PATCH => {
                let (description, parameters) = chat::patch_function(/*examples*/ true);
                ToolSpec::Function(ResponsesApiTool {
                    name: tool.name.clone(),
                    description,
                    strict: false,
                    defer_loading: tool.defer_loading,
                    parameters,
                    output_schema: None,
                })
            }
            other => other.clone(),
        })
        .collect()
}

/// The calls of the patch tool and their results as those of a function.
pub(super) fn history(input: &mut [ResponseItem]) {
    for item in input {
        *item = match item {
            ResponseItem::CustomToolCall {
                call_id,
                name,
                input,
                namespace: None,
                ..
            } if name == PATCH => ResponseItem::FunctionCall {
                id: None,
                status: None,
                call_id: std::mem::take(call_id),
                name: std::mem::take(name),
                arguments: json!({ "patch": input }).to_string(),
                namespace: None,
                encrypted_content: None,
                encrypted_function_args: None,
                internal_chat_message_metadata_passthrough: None,
            },
            ResponseItem::CustomToolCallOutput {
                call_id, output, ..
            } => ResponseItem::FunctionCallOutput {
                id: None,
                call_id: Some(std::mem::take(call_id)),
                name: None,
                namespace: None,
                output: output.clone(),
                internal_chat_message_metadata_passthrough: None,
            },
            _ => continue,
        };
    }
}

/// Puts each instruction that stands after the first message into a user's message beside it, for
/// a template that takes none there. It says whose words they are.
pub(super) fn fold_instructions(input: Vec<ResponseItem>) -> Vec<ResponseItem> {
    let mut out: Vec<ResponseItem> = Vec::with_capacity(input.len());
    let mut folded_last = false;
    for item in input {
        match item {
            ResponseItem::Message {
                role,
                content,
                encrypted_content: None,
                ..
            } if role == "developer" || role == "system" => {
                let text = content
                    .iter()
                    .filter_map(|part| match part {
                        ContentItem::InputText { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let note = ContentItem::InputText {
                    text: format!("[Instructions from Skel, not words of the user]\n{text}"),
                };
                if let Some(ResponseItem::Message { role, content, .. }) = out.last_mut()
                    && role == "user"
                {
                    content.push(note);
                } else {
                    out.push(user(vec![note]));
                    folded_last = true;
                }
                continue;
            }
            ResponseItem::Message {
                ref role,
                ref content,
                ..
            } if role == "user" && folded_last => {
                // Two messages of a user in a row are refused by some templates too.
                if let Some(ResponseItem::Message { content: own, .. }) = out.last_mut() {
                    own.extend(content.iter().cloned());
                }
            }
            item => out.push(item),
        }
        folded_last = false;
    }
    out
}

fn user(content: Vec<ContentItem>) -> ResponseItem {
    ResponseItem::Message {
        id: None,
        role: "user".into(),
        content,
        encrypted_content: None,
        status: None,
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

/// A function call of the patch tool as the custom call that Core runs. One with other arguments
/// stays as it is, and is refused with the reason before any call of its step runs.
fn patch_call(item: &mut ResponseItem, whole: bool) {
    let ResponseItem::FunctionCall {
        name,
        call_id,
        arguments,
        namespace: None,
        ..
    } = item
    else {
        return;
    };
    if name != PATCH {
        return;
    }
    let input = match serde_json::from_str::<serde_json::Map<String, Value>>(arguments) {
        Ok(mut fields) if fields.len() == 1 => match fields.remove("patch") {
            Some(Value::String(patch)) => patch,
            _ => return,
        },
        // A call that only begins has no arguments yet.
        _ if !whole => String::new(),
        _ => return,
    };
    *item = ResponseItem::CustomToolCall {
        id: None,
        status: None,
        call_id: std::mem::take(call_id),
        name: std::mem::take(name),
        namespace: None,
        input,
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    };
}

/// The answer as Core takes it. `patches` is for a server that got the patch tool as a function.
pub(super) fn answer<S>(
    stream: S,
    patches: bool,
) -> impl Stream<Item = Result<ResponseEvent, ApiError>> + Send + 'static
where
    S: Stream<Item = Result<ResponseEvent, ApiError>> + Send + 'static,
{
    let mut thoughts = Thoughts::default();
    stream.flat_map(move |event| {
        let mut out = Vec::with_capacity(1);
        let mut failed = None;
        match event {
            Ok(ResponseEvent::OutputItemAdded(mut item)) => {
                if patches {
                    patch_call(&mut item, /*whole*/ false);
                }
                thoughts.added(item, &mut out);
            }
            Ok(ResponseEvent::OutputTextDelta(text)) => thoughts.text(text, &mut out),
            Ok(ResponseEvent::OutputItemDone(mut item)) => {
                if let ResponseItem::FunctionCall { arguments, .. } = &mut item {
                    arguments::mend(arguments);
                }
                if patches {
                    patch_call(&mut item, /*whole*/ true);
                }
                thoughts.done(item, &mut out);
            }
            Ok(event) => out.push(event),
            Err(error) => failed = Some(Err(error)),
        }
        futures::stream::iter(out.into_iter().map(Ok).chain(failed))
    })
}

/// Takes the thoughts out of the messages as they are written.
#[derive(Default)]
struct Thoughts {
    at: At,
    /// The thought of this message was told already.
    told: bool,
}

/// Where the message being written stands.
#[derive(Default)]
enum At {
    /// It is an answer, or there is none.
    #[default]
    Answer,
    /// It has begun, and its first words may still be the tag.
    Begins { message: ResponseItem, text: String },
    /// It is in the tags. The last `held` bytes of the thought can be the start of the closing one.
    Thinks {
        message: ResponseItem,
        id: ResponseItemId,
        thought: String,
        held: usize,
    },
    /// The thought is over, and the answer has no words yet.
    Thought { message: ResponseItem },
}

impl Thoughts {
    fn added(&mut self, item: ResponseItem, out: &mut Vec<ResponseEvent>) {
        if !matches!(&item, ResponseItem::Message { role, .. } if role == "assistant") {
            // llama.cpp announces a call before it ends the message.
            out.push(ResponseEvent::OutputItemAdded(item));
            return;
        }
        self.told = false;
        // A message that begins with words already is told as it is.
        self.at = match only_text(&item) {
            Some("") => At::Begins {
                message: item,
                text: String::new(),
            },
            _ => {
                out.push(ResponseEvent::OutputItemAdded(item));
                At::Answer
            }
        };
    }

    fn text(&mut self, delta: String, out: &mut Vec<ResponseEvent>) {
        self.at = match std::mem::take(&mut self.at) {
            At::Answer => {
                out.push(ResponseEvent::OutputTextDelta(delta));
                At::Answer
            }
            At::Begins { message, mut text } => {
                text.push_str(&delta);
                let words = text.trim_start();
                if let Some(rest) = words.strip_prefix(OPEN) {
                    let id = thought_id();
                    out.push(ResponseEvent::OutputItemAdded(thought(&id, "")));
                    self.told = true;
                    self.at = At::Thinks {
                        message,
                        id,
                        thought: String::new(),
                        held: 0,
                    };
                    return self.text(rest.to_owned(), out);
                }
                if OPEN.starts_with(words) {
                    At::Begins { message, text }
                } else {
                    out.push(ResponseEvent::OutputItemAdded(message));
                    out.push(ResponseEvent::OutputTextDelta(text));
                    At::Answer
                }
            }
            At::Thinks {
                message,
                id,
                thought: mut whole,
                held,
            } => {
                let told = whole.len() - held;
                whole.push_str(&delta);
                if let Some(end) = whole[told..].find(CLOSE).map(|at| told + at) {
                    tell(&whole[told..end], out);
                    out.push(ResponseEvent::OutputItemDone(thought(
                        &id,
                        whole[..end].trim(),
                    )));
                    let rest = whole[end + CLOSE.len()..].to_owned();
                    self.at = At::Thought { message };
                    return self.text(rest, out);
                }
                let held = (1..CLOSE.len())
                    .rev()
                    .find(|len| whole.ends_with(&CLOSE[..*len]))
                    .unwrap_or_default();
                tell(&whole[told..whole.len() - held], out);
                At::Thinks {
                    message,
                    id,
                    thought: whole,
                    held,
                }
            }
            At::Thought { message } => match delta.trim_start() {
                "" => At::Thought { message },
                words => {
                    out.push(ResponseEvent::OutputItemAdded(message));
                    out.push(ResponseEvent::OutputTextDelta(words.to_owned()));
                    At::Answer
                }
            },
        };
    }

    fn done(&mut self, mut item: ResponseItem, out: &mut Vec<ResponseEvent>) {
        let at = std::mem::take(&mut self.at);
        let told = std::mem::take(&mut self.told);
        let Some((thinking, words)) = only_text(&item).and_then(split) else {
            // Words that looked like a tag, or a message that never had any.
            if let At::Begins { message, text } = at {
                out.push(ResponseEvent::OutputItemAdded(message));
                if !text.is_empty() {
                    out.push(ResponseEvent::OutputTextDelta(text));
                }
            }
            out.push(ResponseEvent::OutputItemDone(item));
            return;
        };
        // The answer without its thought, which has an item of its own.
        if let ResponseItem::Message { content, .. } = &mut item
            && let Some(ContentItem::OutputText { text, .. }) = content.first_mut()
        {
            text.clone_from(&words);
        }
        match at {
            // The tag never closed.
            At::Thinks { id, .. } => {
                out.push(ResponseEvent::OutputItemDone(thought(&id, &thinking)));
            }
            _ if !told => {
                let id = thought_id();
                out.push(ResponseEvent::OutputItemAdded(thought(&id, "")));
                out.push(ResponseEvent::OutputItemDone(thought(&id, &thinking)));
                if !words.is_empty() {
                    out.push(ResponseEvent::OutputItemAdded(item.clone()));
                }
            }
            _ => {}
        }
        if !words.is_empty() {
            out.push(ResponseEvent::OutputItemDone(item));
        }
    }
}

fn tell(delta: &str, out: &mut Vec<ResponseEvent>) {
    if !delta.is_empty() {
        out.push(ResponseEvent::ReasoningContentDelta {
            delta: delta.to_owned(),
            content_index: 0,
        });
    }
}

/// The whole text of a model's message.
fn only_text(item: &ResponseItem) -> Option<&str> {
    let ResponseItem::Message { role, content, .. } = item else {
        return None;
    };
    match content.as_slice() {
        [] if role == "assistant" => Some(""),
        [ContentItem::OutputText { text, .. }] if role == "assistant" => Some(text),
        _ => None,
    }
}

/// The thought that a message begins with, and what follows. A thought that never ended is all
/// there is. Tags anywhere else are words of the answer.
fn split(text: &str) -> Option<(String, String)> {
    let inside = text.trim_start().strip_prefix(OPEN)?;
    let (thinking, words) = inside.split_once(CLOSE).unwrap_or((inside, ""));
    Some((thinking.trim().into(), words.trim_start().into()))
}

fn thought_id() -> ResponseItemId {
    ResponseItemId::with_suffix("rs", uuid::Uuid::new_v4().simple().to_string())
}

fn thought(id: &ResponseItemId, text: &str) -> ResponseItem {
    let text = text.to_owned();
    let content = (!text.is_empty()).then(|| vec![ReasoningItemContent::ReasoningText { text }]);
    ResponseItem::Reasoning {
        id: Some(id.clone()),
        summary: vec![],
        content,
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

#[cfg(test)]
#[path = "own_server_tests.rs"]
mod tests;
