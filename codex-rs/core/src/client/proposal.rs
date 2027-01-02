//! Model steps from a host-owned subprocess. There is no HTTP transport here.
//! Use the same ordered history, frozen tool schemas and replay groups as Chat.
use super::*;
use codex_api::ResponseEvent;
use codex_extension_api::ModelProposal;
use codex_extension_api::ModelProposalError;
use codex_extension_api::ModelProposalEvent;
use codex_extension_api::ModelProposalStream;
use codex_protocol::models::ReasoningItemReasoningSummary;
use futures::StreamExt;
use std::collections::BTreeSet;
use tokio::sync::mpsc;

type Events = mpsc::Sender<std::result::Result<ResponseEvent, ApiError>>;

/// A subprocess that answers, by the names that a person knows it by.
#[derive(Clone, Copy)]
pub(super) struct Program {
    pub(super) name: &'static str,
    /// What of the person's pays for it.
    pub(super) plan: &'static str,
    transport: &'static str,
}

impl Program {
    /// The one that answers on `route`, if it is not a server.
    pub(super) fn of(route: codex_model_provider_info::ValidatedRoute) -> Option<Self> {
        use codex_model_provider_info::ValidatedRoute;
        match route {
            ValidatedRoute::ClaudeCode => Some(Self {
                name: "Claude Code",
                plan: "a Claude plan",
                transport: "claude_code_session",
            }),
            ValidatedRoute::Antigravity => Some(Self {
                name: "Antigravity",
                plan: "an Antigravity plan",
                transport: "antigravity_acp",
            }),
            _ => None,
        }
    }

    fn rejected(self) -> ApiError {
        ApiError::InvalidRequest {
            message: format!("{} returned an invalid or duplicate proposal", self.name),
        }
    }
}

pub(super) fn encode(
    program: Program,
    request: &ChatRequest,
    effort: Option<&ReasoningEffortConfig>,
    budget: Option<usize>,
) -> Result<Vec<u8>> {
    let input = serde_json::to_vec(&json!({
        "transport": program.transport,
        "model": request.model,
        "effort": effort.map(ToString::to_string),
        "messages": request.messages,
        "tools": request.tools
    }))
    .map_err(|_| invalid(&format!("cannot encode the {} request", program.name)))?;
    // The model's own window is the only limit. A fixed 256 KiB stood here from when
    // a process answered once and was given a window of 65,536 tokens.
    if input.len() > budget.unwrap_or(usize::MAX) {
        if !request.tools.is_empty()
            && request
                .messages
                .iter()
                .any(|m| matches!(m, ChatMessage::Assistant { .. }))
        {
            return Err(CodexErr::ContextWindowExceeded);
        }
        return Err(CodexErr::InvalidRequest(format!(
            "{} request exceeds the context limit",
            program.name
        )));
    }
    Ok(input)
}

fn message(group: &str, text: String) -> ResponseItem {
    ResponseItem::Message {
        // The prefix ties the text to the calls of the same step in history.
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

/// What the model thought before it wrote. The program keeps its own copy for
/// the model, so this one has nothing a model could take back.
fn thought(group: &str, text: String) -> ResponseItem {
    ResponseItem::Reasoning {
        id: Some(ResponseItemId::with_suffix("rs_chat", group)),
        summary: vec![ReasoningItemReasoningSummary::SummaryText { text }],
        content: None,
        encrypted_content: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

/// Check the whole step before any of its calls can run.
fn check(
    program: Program,
    step: ModelProposal,
    shown: &str,
    earlier: &BTreeSet<String>,
    catalog: &Catalog,
    group: &str,
) -> std::result::Result<Vec<ResponseItem>, ApiError> {
    let mut ids = earlier.clone();
    let valid = |id: &str| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    };
    if step.text != shown
        || (step.calls.is_empty() && shown.trim().is_empty())
        || step.calls.len() > 64
        || !step
            .calls
            .iter()
            .all(|call| valid(&call.id) && ids.insert(call.id.clone()))
    {
        return Err(program.rejected());
    }
    let calls = step
        .calls
        .into_iter()
        .map(|call| ChatCall::new(call.id, call.name, call.arguments.to_string()))
        .collect::<Vec<_>>();
    // The adapters have a wrong call corrected, so one that gets here ends the turn.
    let mut items = check_offered(catalog, &calls)
        .and_then(|()| batch_items(calls, group))
        .map_err(|_| program.rejected())?;
    if !shown.is_empty() {
        items.insert(0, message(group, shown.to_owned()));
    }
    Ok(items)
}

async fn run(
    program: Program,
    mut steps: ModelProposalStream,
    earlier: BTreeSet<String>,
    catalog: Catalog,
    tx: &Events,
) -> std::result::Result<(), ApiError> {
    let send = async |event| {
        let sent = tx.send(Ok(event)).await;
        sent.map_err(|_| program.rejected())
    };
    let group = uuid::Uuid::new_v4().to_string();
    let response_id = format!("{}_{group}", program.transport);
    let mut shown = String::new();
    // The thought in progress. One item holds what came before the text. A
    // thought after that is neither shown nor kept: the text is Core's open item.
    let mut thinks: Option<String> = None;
    let mut created = false;
    let step = loop {
        let event = steps.next().await.ok_or_else(|| program.rejected())?;
        let event = event.map_err(|error| match error {
            // As for a request that is too large to send: Core shortens and retries.
            ModelProposalError::TooLong => ApiError::ContextWindowExceeded,
            ModelProposalError::Failed(message) => ApiError::InvalidRequest { message },
        })?;
        if !created {
            created = true;
            send(ResponseEvent::Created {
                response_id: Some(response_id.clone()),
            })
            .await?;
        }
        match event {
            ModelProposalEvent::Thought(_) if !shown.is_empty() => {}
            ModelProposalEvent::Thought(text) => {
                if thinks.is_none() {
                    send(ResponseEvent::OutputItemAdded(thought(
                        &group,
                        String::new(),
                    )))
                    .await?;
                }
                thinks.get_or_insert_default().push_str(&text);
                send(ResponseEvent::ReasoningSummaryDelta {
                    delta: text,
                    summary_index: 0,
                })
                .await?;
            }
            ModelProposalEvent::Text(text) => {
                if shown.is_empty() {
                    if let Some(text) = thinks.take() {
                        send(ResponseEvent::OutputItemDone(thought(&group, text))).await?;
                    }
                    send(ResponseEvent::OutputItemAdded(message(
                        &group,
                        String::new(),
                    )))
                    .await?;
                }
                shown.push_str(&text);
                send(ResponseEvent::OutputTextDelta(text)).await?;
            }
            ModelProposalEvent::Done(step) => break step,
        }
    };
    let token_usage = step.usage.clone();
    let rate_limits = step.rate_limits.clone();
    let items = check(program, step, &shown, &earlier, &catalog, &group)?;
    if let Some(text) = thinks.take() {
        send(ResponseEvent::OutputItemDone(thought(&group, text))).await?;
    }
    for item in items {
        if !matches!(item, ResponseItem::Message { .. }) {
            send(ResponseEvent::OutputItemAdded(item.clone())).await?;
        }
        send(ResponseEvent::OutputItemDone(item)).await?;
    }
    if let Some(limits) = rate_limits {
        send(ResponseEvent::RateLimits(limits)).await?;
    }
    send(ResponseEvent::Completed {
        response_id,
        token_usage,
        engine_timing: None,
        usage_metadata: None,
        reasoning_removals: None,
        end_turn: None,
    })
    .await
}

pub(super) fn events(
    program: Program,
    steps: ModelProposalStream,
    request: &ChatRequest,
    catalog: Catalog,
) -> codex_api::ResponseStream {
    let earlier = request
        .messages
        .iter()
        .filter_map(|m| match m {
            ChatMessage::Tool { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let (tx, rx_event) = mpsc::channel(64);
    tokio::spawn(async move {
        tokio::select! {
            // Dropping the steps stops the subprocess.
            () = tx.closed() => {}
            result = run(program, steps, earlier, catalog, &tx) => if let Err(error) = result {
                let _ = tx.send(Err(error)).await;
            }
        }
    });
    codex_api::ResponseStream {
        rx_event,
        routing_affinity: None,
        upstream_request_id: None,
        interrupt: None,
    }
}

#[cfg(test)]
#[path = "proposal_tests.rs"]
mod tests;
