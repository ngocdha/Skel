//! Model steps from a host-owned subprocess. There is no HTTP transport here.
//! Use the same ordered history, frozen tool schemas and replay groups as Chat.
use super::*;
use codex_api::ResponseEvent;
use codex_extension_api::ModelProposal;
use codex_extension_api::ModelProposalEvent;
use codex_extension_api::ModelProposalStream;
use futures::StreamExt;
use std::collections::BTreeSet;
use tokio::sync::mpsc;

type Events = mpsc::Sender<std::result::Result<ResponseEvent, ApiError>>;

fn rejected() -> ApiError {
    ApiError::InvalidRequest {
        message: "Claude Code returned an invalid or duplicate proposal".into(),
    }
}

pub(super) fn encode(request: &ChatRequest, budget: Option<usize>) -> Result<Vec<u8>> {
    let input = serde_json::to_vec(&json!({
        "transport":"claude_code_session",
        "model": request.model,
        "messages": request.messages,
        "tools": request.tools
    }))
    .map_err(|_| invalid("cannot encode the Claude Code request"))?;
    if input.len() > budget.unwrap_or(usize::MAX).min(256 * 1024) {
        if !request.tools.is_empty()
            && request
                .messages
                .iter()
                .any(|m| matches!(m, ChatMessage::Assistant { .. }))
        {
            return Err(CodexErr::ContextWindowExceeded);
        }
        return Err(CodexErr::InvalidRequest(
            "Claude Code request exceeds the context limit".into(),
        ));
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

/// Check the whole step before any of its calls can run.
fn check(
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
        return Err(rejected());
    }
    let calls = step
        .calls
        .into_iter()
        .map(|call| ChatCall::new(call.id, call.name, call.arguments.to_string()))
        .collect();
    let mut items = validate_batch(catalog, calls, group).map_err(|_| rejected())?;
    if !shown.is_empty() {
        items.insert(0, message(group, shown.to_owned()));
    }
    Ok(items)
}

async fn run(
    mut steps: ModelProposalStream,
    earlier: BTreeSet<String>,
    catalog: Catalog,
    tx: &Events,
) -> std::result::Result<(), ApiError> {
    let send = async |event| tx.send(Ok(event)).await.map_err(|_| rejected());
    let group = uuid::Uuid::new_v4().to_string();
    let response_id = format!("claude_session_{group}");
    let mut shown = String::new();
    let step = loop {
        let event = steps.next().await.ok_or_else(rejected)?;
        match event.map_err(|message| ApiError::InvalidRequest { message })? {
            ModelProposalEvent::Text(text) => {
                if shown.is_empty() {
                    send(ResponseEvent::Created {
                        response_id: Some(response_id.clone()),
                    })
                    .await?;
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
    let items = check(step, &shown, &earlier, &catalog, &group)?;
    if shown.is_empty() {
        send(ResponseEvent::Created {
            response_id: Some(response_id.clone()),
        })
        .await?;
    }
    for item in items {
        if !matches!(item, ResponseItem::Message { .. }) {
            send(ResponseEvent::OutputItemAdded(item.clone())).await?;
        }
        send(ResponseEvent::OutputItemDone(item)).await?;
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
            result = run(steps, earlier, catalog, &tx) => if let Err(error) = result {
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
