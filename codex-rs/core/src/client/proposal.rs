//! Single, non-streaming hosted proposals. There is no HTTP transport here.
//! Use the same ordered history, frozen tool schemas and replay groups as Chat.
use super::*;
use codex_api::ResponseEvent;
use codex_extension_api::ModelProposal;

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Decision {
    Tool {
        id: String,
        name: String,
        arguments: Value,
    },
    Final {
        answer: String,
    },
}

fn rejected() -> CodexErr {
    CodexErr::Fatal("Claude Code returned an invalid or duplicate proposal".into())
}

pub(super) fn encode(request: &ChatRequest, budget: Option<usize>) -> Result<Vec<u8>> {
    let input = serde_json::to_vec(&json!({
        "transport":"claude_code_proposal",
        "model": request.model,
        "messages": request.messages,
        "tools": request.tools
    }))
    .map_err(|_| rejected())?;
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

pub(super) fn events(
    reply: ModelProposal,
    request: &ChatRequest,
    catalog: &Catalog,
) -> Result<codex_api::ResponseStream> {
    let decision = serde_json::from_value(reply.decision).map_err(|_| rejected())?;
    let group = uuid::Uuid::new_v4().to_string();
    let item = match decision {
        Decision::Tool {
            id,
            name,
            arguments,
        } => {
            if id.is_empty()
                || id.len() > 128
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                || !arguments.is_object()
                || request.messages.iter().any(
                    |m| matches!(m, ChatMessage::Tool { tool_call_id, .. } if tool_call_id == &id),
                )
            {
                return Err(rejected());
            }
            let call = ChatCall::new(id, name, arguments.to_string());
            validate_batch(catalog, vec![call], &group)
                .map_err(|_| rejected())?
                .pop()
                .ok_or_else(rejected)?
        }
        Decision::Final { answer } if !answer.trim().is_empty() => ResponseItem::Message {
            id: Some(ResponseItemId::with_suffix("msg_claude", &group)),
            role: "assistant".into(),
            content: vec![ContentItem::OutputText {
                text: answer,
                annotations: None,
                logprobs: None,
            }],
            encrypted_content: None,
            status: None,
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        _ => return Err(rejected()),
    };
    // Publish only after checking the entire response, including its EOF.
    let response_id = format!("claude_proposal_{group}");
    let events = [
        ResponseEvent::Created {
            response_id: Some(response_id.clone()),
        },
        ResponseEvent::OutputItemAdded(item.clone()),
        ResponseEvent::OutputItemDone(item),
        ResponseEvent::Completed {
            response_id,
            token_usage: reply.usage,
            engine_timing: None,
            usage_metadata: None,
            reasoning_removals: None,
            end_turn: None,
        },
    ];
    let (tx, rx_event) = tokio::sync::mpsc::channel(events.len());
    for event in events {
        tx.try_send(Ok(event)).map_err(|_| rejected())?;
    }
    Ok(codex_api::ResponseStream {
        rx_event,
        routing_affinity: None,
        upstream_request_id: None,
        interrupt: None,
    })
}
