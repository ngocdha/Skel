//! Words that a model's chat template keeps for itself, such as `<|im_end|>`. A server of the user's
//! own turns them into the marks between messages wherever they stand, so a file that holds one could
//! begin a message of its own. llama.cpp does so in results, arguments and tool descriptions alike.
//!
//! Whatever goes to such a server therefore has a space after the first sign of each marker, and one
//! more where there are spaces already. What comes back loses one space again. So a patch or a command
//! has what the file has, and the saved history never holds the changed form.
use codex_api::ChatContent;
use codex_api::ChatMessage;
use codex_api::ChatPart;
use codex_api::ChatRequest;
use codex_api::ChatTool;
use codex_api::ResponseEvent;
use codex_protocol::models::ContentItem;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;
use futures::Stream;
use futures::StreamExt;
use serde_json::Value;
use serde_json::value::RawValue;
use std::borrow::Cow;
use std::sync::Arc;

/// No known marker is longer, without its first sign.
const LONGEST: usize = 80;
/// What is held back of a reply at most, while it may still become a marker.
const MOST_HELD: usize = 128;
const OPENERS: [char; 2] = ['<', '['];
/// DeepSeek writes its markers with the wide one.
const BARS: [char; 2] = ['|', '｜'];

type Change = for<'a> fn(&'a str) -> Cow<'a, str>;

/// The length of the marker, without its first sign, that `body` begins with.
///
/// `<think>` is none of them: it begins no message, and code that deals with models is full of it.
fn marker(opener: char, body: &str) -> Option<usize> {
    let closer = if opener == '<' { '>' } else { ']' };
    let end = body.find([' ', '\t', '\r', '\n', '<', '>', '[', ']'])?;
    if end > LONGEST || !body[end..].starts_with(closer) {
        return None;
    }
    let name = &body[..end];
    let known = if opener == '<' {
        let bare = name.trim_matches(BARS);
        let barred = bare.len() < name.len()
            && (bare == "\"" || bare.contains(|own: char| own.is_alphanumeric()));
        barred
            || matches!(
                name,
                "tool_call"
                    | "/tool_call"
                    | "tool_response"
                    | "/tool_response"
                    | "start_of_turn"
                    | "end_of_turn"
                    | "bos"
                    | "eos"
                    | "s"
                    | "/s"
            )
    } else {
        matches!(
            name.strip_prefix('/').unwrap_or(name),
            "INST" | "SYSTEM_PROMPT" | "AVAILABLE_TOOLS" | "TOOL_CALLS" | "TOOL_RESULTS"
        )
    };
    known.then_some(end + 1)
}

/// Copies `text` with one space more, or one less, in each marker.
fn respaced(text: &str, more: bool) -> Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 0;
    while let Some(found) = text[at..].find(OPENERS) {
        let after = at + found + 1;
        let opener = if text[at + found..].starts_with('<') {
            '<'
        } else {
            '['
        };
        let body = text[after..].trim_start_matches(' ');
        let spaces = text.len() - after - body.len();
        at = after + spaces;
        let Some(length) = marker(opener, body) else {
            continue;
        };
        at += length;
        if more {
            out.push_str(&text[copied..after]);
            out.push(' ');
            copied = after;
        } else if spaces > 0 {
            out.push_str(&text[copied..after]);
            copied = after + 1;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The text as a server of the user's own can have it, with no marker in it.
fn broken(text: &str) -> Cow<'_, str> {
    respaced(text, /*more*/ true)
}

/// The text as it was before [`broken`].
fn whole(text: &str) -> Cow<'_, str> {
    respaced(text, /*more*/ false)
}

fn set(text: &mut String, change: Change) {
    if let Cow::Owned(new) = change(text) {
        *text = new;
    }
}

/// Whether any string or key in `value` was changed.
fn set_value(value: &mut Value, change: Change) -> bool {
    match value {
        Value::String(text) => match change(text) {
            Cow::Owned(new) => {
                *text = new;
                true
            }
            Cow::Borrowed(_) => false,
        },
        Value::Array(all) => all
            .iter_mut()
            .fold(false, |changed, own| set_value(own, change) | changed),
        Value::Object(fields) => {
            let mut changed = false;
            for own in fields.values_mut() {
                changed |= set_value(own, change);
            }
            if fields
                .keys()
                .any(|key| matches!(change(key), Cow::Owned(_)))
            {
                *fields = std::mem::take(fields)
                    .into_iter()
                    .map(|(key, own)| (change(&key).into_owned(), own))
                    .collect();
                changed = true;
            }
            changed
        }
        _ => false,
    }
}

/// JSON is read first, since a server does so too and `\u003c` is a `<` then. It keeps its form
/// where nothing changes.
fn set_json(text: &mut String, change: Change) {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            if set_value(&mut value, change) {
                *text = value.to_string();
            }
        }
        Err(_) => set(text, change),
    }
}

fn set_output(output: &mut FunctionCallOutputPayload, change: Change) {
    match &mut output.body {
        FunctionCallOutputBody::Text(text) => set(text, change),
        FunctionCallOutputBody::ContentItems(parts) => {
            for part in parts {
                if let FunctionCallOutputContentItem::InputText { text } = part {
                    set(text, change);
                }
            }
        }
    }
}

/// Each kind that Skel sends to, or gets from, a server of the user's own.
fn set_item(item: &mut ResponseItem, change: Change) {
    match item {
        ResponseItem::Message { content, .. } => {
            for part in content {
                if let ContentItem::InputText { text } | ContentItem::OutputText { text, .. } = part
                {
                    set(text, change);
                }
            }
        }
        ResponseItem::Reasoning {
            summary, content, ..
        } => {
            for ReasoningItemReasoningSummary::SummaryText { text } in summary {
                set(text, change);
            }
            for part in content.iter_mut().flatten() {
                let (ReasoningItemContent::ReasoningText { text }
                | ReasoningItemContent::Text { text }) = part;
                set(text, change);
            }
        }
        ResponseItem::FunctionCall {
            name, arguments, ..
        } => {
            set(name, change);
            set_json(arguments, change);
        }
        ResponseItem::CustomToolCall { name, input, .. } => {
            set(name, change);
            set(input, change);
        }
        ResponseItem::FunctionCallOutput { output, .. }
        | ResponseItem::CustomToolCallOutput { output, .. } => set_output(output, change),
        _ => {}
    }
}

/// Leaves no marker in what a Responses request says.
pub(super) fn break_items(input: &mut [ResponseItem]) {
    for item in input {
        set_item(item, broken);
    }
}

/// The same for its tools. A server that offers some can write what it likes in their descriptions.
pub(super) fn break_tools(tools: Arc<RawValue>) -> serde_json::Result<Arc<RawValue>> {
    let mut value = serde_json::from_str::<Value>(tools.get())?;
    if !set_value(&mut value, broken) {
        return Ok(tools);
    }
    serde_json::value::to_raw_value(&value).map(Arc::from)
}

/// The same for a whole Chat request.
pub(super) fn break_chat(request: &mut ChatRequest) {
    for message in &mut request.messages {
        match message {
            ChatMessage::System { content }
            | ChatMessage::User {
                content: ChatContent::Text(content),
            }
            | ChatMessage::Tool { content, .. } => set(content, broken),
            ChatMessage::User {
                content: ChatContent::Parts(parts),
            } => {
                for part in parts {
                    if let ChatPart::Text { text } = part {
                        set(text, broken);
                    }
                }
            }
            ChatMessage::Assistant {
                content,
                thought,
                tool_calls,
            } => {
                if let Some(thought) = thought {
                    set(thought.text_mut(), broken);
                }
                if let Some(content) = content {
                    set(content, broken);
                }
                for call in tool_calls {
                    set(&mut call.function.name, broken);
                    set_json(&mut call.function.arguments, broken);
                }
            }
        }
    }
    for ChatTool::Function { function } in &mut request.tools {
        set(&mut function.description, broken);
        set_value(&mut function.parameters, broken);
    }
}

/// The answer of a server that got a request without markers, with each as it was.
pub(super) fn mend<S, E>(stream: S) -> impl Stream<Item = Result<ResponseEvent, E>> + Send + 'static
where
    S: Stream<Item = Result<ResponseEvent, E>> + Send + 'static,
    E: Send + 'static,
{
    let mut held = Held::default();
    stream
        .map(Some)
        // The stream can end in the middle of a word.
        .chain(futures::stream::iter([None]))
        .flat_map(move |event| {
            let mut out = Vec::with_capacity(1);
            match event {
                Some(Ok(event)) => held.take(event, &mut out),
                Some(Err(error)) => {
                    held.release(&mut out);
                    return futures::stream::iter(told(out, Some(error)));
                }
                None => held.release(&mut out),
            }
            futures::stream::iter(told(out, None))
        })
}

fn told<E>(out: Vec<ResponseEvent>, error: Option<E>) -> Vec<Result<ResponseEvent, E>> {
    out.into_iter().map(Ok).chain(error.map(Err)).collect()
}

/// The end of what was written, which may still become a marker.
#[derive(Default)]
struct Held {
    text: String,
    /// The part of a thought it belongs to. None is the answer.
    thought: Option<i64>,
}

impl Held {
    fn take(&mut self, event: ResponseEvent, out: &mut Vec<ResponseEvent>) {
        let (thought, delta) = match event {
            ResponseEvent::OutputTextDelta(delta) => (None, delta),
            ResponseEvent::ReasoningContentDelta {
                delta,
                content_index,
            } => (Some(content_index), delta),
            mut event => {
                self.release(out);
                if let ResponseEvent::OutputItemAdded(item) | ResponseEvent::OutputItemDone(item) =
                    &mut event
                {
                    set_item(item, whole);
                }
                out.push(event);
                return;
            }
        };
        if thought != self.thought {
            self.release(out);
            self.thought = thought;
        }
        self.text.push_str(&delta);
        let rest = self.text.split_off(certain(&self.text));
        self.release(out);
        self.text = rest;
    }

    fn release(&mut self, out: &mut Vec<ResponseEvent>) {
        let mut delta = std::mem::take(&mut self.text);
        if delta.is_empty() {
            return;
        }
        set(&mut delta, whole);
        out.push(match self.thought {
            None => ResponseEvent::OutputTextDelta(delta),
            Some(content_index) => ResponseEvent::ReasoningContentDelta {
                delta,
                content_index,
            },
        });
    }
}

/// How much of `text` no later word can make a part of a marker.
fn certain(text: &str) -> usize {
    let Some(at) = text.rfind(OPENERS) else {
        return text.len();
    };
    let body = text[at + 1..].trim_start_matches(' ');
    let open = text.len() - at <= MOST_HELD
        && body.len() <= LONGEST
        && !body.contains([' ', '\t', '\r', '\n', '>', ']']);
    if open { at } else { text.len() }
}

#[cfg(test)]
#[path = "markers_tests.rs"]
mod tests;
