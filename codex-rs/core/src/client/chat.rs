//! Project Core's ordered history at the HTTP boundary. Freeze exactly the
//! schemas advertised on this step for the lifetime of the response.
use super::*;
use crate::function_tool::FunctionCallError;
use crate::tools::context::ToolPayload;
use crate::tools::handlers::shell_spec::ESCALATION_PARAMETERS;
use crate::tools::handlers::unified_exec::check_declared_arguments;
use crate::tools::router::ToolCall;
use codex_api::CHAT_PATH;
use codex_api::ChatCall;
use codex_api::ChatClient;
use codex_api::ChatContent;
use codex_api::ChatFunction;
use codex_api::ChatMessage;
use codex_api::ChatPart;
use codex_api::ChatRequest;
use codex_api::ChatThought;
use codex_api::ChatTool;
use codex_protocol::models::ContentItem;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ImageReference;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_tools::AdditionalProperties;
use codex_tools::JsonSchema;
use codex_tools::JsonSchemaPrimitiveType as Primitive;
use codex_tools::JsonSchemaType;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;

#[path = "proposal.rs"]
mod proposal;

type Catalog = BTreeMap<String, JsonSchema>;

fn invalid(message: &str) -> CodexErr {
    CodexErr::InvalidRequest(format!("Chat Completions: {message}"))
}

// Reject unsupported constraints at declaration time. Never treat a schema
// keyword that the validator doesn't implement as a successful validation.
fn supported(schema: &JsonSchema) -> bool {
    schema.schema_ref.is_none()
        && schema.defs.is_none()
        && schema.definitions.is_none()
        && schema.encrypted.is_none()
        && schema.any_of.is_none()
        && schema.one_of.is_none()
        && schema.all_of.is_none()
        && matches!(schema.schema_type, Some(JsonSchemaType::Single(_)))
        && !matches!(
            schema.additional_properties,
            Some(AdditionalProperties::Schema(_))
        )
        && schema.items.as_deref().is_none_or(supported)
        && schema
            .properties
            .as_ref()
            .is_none_or(|props| props.values().all(supported))
}

fn accepts(schema: &JsonSchema, value: &Value) -> bool {
    if schema
        .enum_values
        .as_ref()
        .is_some_and(|values| !values.contains(value))
    {
        return false;
    }
    let Some(JsonSchemaType::Single(kind)) = schema.schema_type else {
        return false;
    };
    match kind {
        Primitive::String => value.is_string(),
        Primitive::Number => value.is_number(),
        Primitive::Integer => value.is_i64() || value.is_u64(),
        Primitive::Boolean => value.is_boolean(),
        Primitive::Null => value.is_null(),
        Primitive::Array => value.as_array().is_some_and(|values| {
            values.len() >= schema.min_items.unwrap_or_default()
                && schema
                    .items
                    .as_ref()
                    .is_none_or(|item| values.iter().all(|v| accepts(item, v)))
        }),
        Primitive::Object => value.as_object().is_some_and(|fields| {
            schema
                .required
                .as_deref()
                .unwrap_or_default()
                .iter()
                .all(|key| fields.contains_key(key))
                && fields.iter().all(|(name, v)| {
                    match schema.properties.as_ref().and_then(|props| props.get(name)) {
                        Some(prop) => accepts(prop, v),
                        None => !matches!(
                            schema.additional_properties,
                            Some(AdditionalProperties::Boolean(false))
                        ),
                    }
                })
        }),
    }
}

/// The part of `arguments` that the offered schema judges. Where nobody can approve anything, a
/// command is not offered the parameters that ask for it. A model that knows them from elsewhere
/// then gets the tool's own answer, and its step does not fail for them.
fn judged(name: &str, schema: &JsonSchema, mut arguments: Value) -> Value {
    let offered = |own: &String| {
        schema
            .properties
            .as_ref()
            .is_some_and(|all| all.contains_key(own))
    };
    if name == "exec_command"
        && let Some(fields) = arguments.as_object_mut()
    {
        fields.retain(|own, _| offered(own) || !ESCALATION_PARAMETERS.contains(&own.as_str()));
    }
    arguments
}

/// Whether a function with this name and these arguments can be offered.
fn takes(name: &str, schema: &JsonSchema) -> bool {
    supported(schema)
        && schema.schema_type == Some(JsonSchemaType::Single(Primitive::Object))
        && (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// The same for the tool of a server, which is left out if not. One would fail the whole request.
pub(crate) fn takes_function(spec: &ToolSpec) -> bool {
    matches!(spec, ToolSpec::Function(tool) if takes(&tool.name, &tool.parameters))
}

/// What a small model needs to see of a patch. With these, Qwen3-4B wrote 48 of 48 simple patches
/// that apply, and 12 of 48 without, on 30 December 2026.
const PATCH_EXAMPLES: &str = "\n\nA new file:\n*** Begin Patch\n*** Add File: new.txt\n+first line\n+second line\n*** End Patch\n\nA change, with only the lines around it:\n*** Begin Patch\n*** Update File: list.txt\n@@\n apples\n-pears\n+plums\n cherries\n*** End Patch";

/// What the patch tool says of itself, and its arguments, where it is offered as a function. A
/// server of the user's own often has a small model, which gets `examples`.
pub(super) fn patch_function(examples: bool) -> (String, JsonSchema) {
    let examples = if examples { PATCH_EXAMPLES } else { "" };
    (
        format!(
            "Edit files with a patch string starting with *** Begin Patch and ending with *** End Patch. Use *** Add File:, *** Delete File: or *** Update File: followed by the path. Use @@ for update hunks, prefix context with a space, removed lines with - and added lines with +.{examples}"
        ),
        JsonSchema::object(
            BTreeMap::from([("patch".into(), JsonSchema::string(None))]),
            Some(vec!["patch".into()]),
            Some(false.into()),
        ),
    )
}

fn tools(specs: &[ToolSpec], examples: bool) -> Result<(Vec<ChatTool>, Catalog)> {
    let mut catalog = Catalog::new();
    let mut tools = Vec::new();
    for spec in specs {
        let name = spec.name();
        let (description, schema) = match spec {
            ToolSpec::Function(tool)
                if name != "apply_patch" && tool.defer_loading != Some(true) =>
            {
                (tool.description.clone(), tool.parameters.clone())
            }
            ToolSpec::Freeform(tool)
                if name == "apply_patch" && tool.defer_loading != Some(true) =>
            {
                patch_function(examples)
            }
            _ => return Err(invalid(&format!("unsupported tool {name}"))),
        };
        if !takes(name, &schema) {
            return Err(invalid(&format!(
                "unsupported function or schema for {name}"
            )));
        }
        let parameters =
            serde_json::to_value(&schema).map_err(|_| invalid("invalid tool schema"))?;
        if catalog.insert(name.to_owned(), schema).is_some() {
            return Err(invalid("duplicate function name"));
        }
        tools.push(ChatTool::Function {
            function: ChatFunction {
                name: name.to_owned(),
                description,
                parameters,
            },
        });
    }
    Ok((tools, catalog))
}

/// Fail the answer if one of its calls is not what the request offered. For a
/// host that runs each call as it comes, so that no other call of the group runs.
fn check_offered(catalog: &Catalog, calls: &[ChatCall]) -> std::result::Result<(), ApiError> {
    let fits = |call: &ChatCall| {
        let name = &call.function.name;
        let Ok(value) = serde_json::from_str::<Value>(&call.function.arguments) else {
            return false;
        };
        catalog
            .get(name)
            .is_some_and(|schema| accepts(schema, &judged(name, schema, value.clone())))
            && (name != "apply_patch"
                || value["patch"]
                    .as_str()
                    .is_some_and(|patch| codex_apply_patch::parse_patch(patch).is_ok()))
    };
    match calls.iter().all(fits) {
        true => Ok(()),
        false => Err(ApiError::InvalidRequest {
            message: "Chat returned an unknown tool or invalid arguments".into(),
        }),
    }
}

/// What Core's group check says of a call on Chat, given what the tool itself
/// said. A tool's parser may pass over an argument that it does not know, so
/// the schema that the request offered has the last word.
pub(crate) fn check_chat_call(
    offered: &[ToolSpec],
    call: &ToolCall,
    checked: std::result::Result<(), FunctionCallError>,
) -> std::result::Result<(), FunctionCallError> {
    let refuse = |reason: &str| {
        let name = &call.tool_name.name;
        Err(FunctionCallError::RespondToModel(format!(
            "{name}: {reason}"
        )))
    };
    let spec = offered
        .iter()
        .find(|spec| spec.name() == call.tool_name.name);
    let (Some(spec), ToolPayload::Function { arguments }) = (spec, &call.payload) else {
        return checked;
    };
    let ToolSpec::Function(tool) = spec else {
        // `batch_items` made no patch of these arguments.
        return refuse("pass one argument, `patch`, a string with the whole patch");
    };
    checked?;
    let schema = &tool.parameters;
    if serde_json::from_str(arguments)
        .is_ok_and(|value| accepts(schema, &judged(&tool.name, schema, value)))
    {
        return Ok(());
    }
    check_declared_arguments(spec, arguments)?;
    refuse(&format!(
        "{} has a type or value that this tool does not take. Leave out what you do not need",
        misfits(&tool.parameters, arguments).join(", ")
    ))
}

/// The declared arguments whose values the schema does not accept.
fn misfits(schema: &JsonSchema, arguments: &str) -> Vec<String> {
    let given = serde_json::from_str::<BTreeMap<String, Value>>(arguments).unwrap_or_default();
    given
        .iter()
        .filter(|(name, value)| {
            let declared = schema.properties.as_ref().and_then(|own| own.get(*name));
            declared.is_some_and(|declared| !accepts(declared, value))
        })
        .map(|(name, _)| format!("`{name}`"))
        .collect()
}

/// The items of a complete answer's calls. Core's group check decides whether
/// they run. It cannot repair arguments that are no object, and the history
/// could not send them back, so they fail the answer.
fn batch_items(
    calls: Vec<ChatCall>,
    group: &str,
) -> std::result::Result<Vec<ResponseItem>, ApiError> {
    let count = calls.len();
    calls
        .into_iter()
        .enumerate()
        .map(|(index, call)| {
            let name = call.function.name;
            let arguments = call.function.arguments;
            let fields = serde_json::from_str::<serde_json::Map<String, Value>>(&arguments)
                .map_err(|_| ApiError::InvalidRequest {
                    message: "Chat returned a call whose arguments are not a JSON object".into(),
                })?;
            // The local item ID survives rollout serialization. It is never sent as
            // a Chat call ID. The count also detects partial groups after trimming.
            let id = Some(ResponseItemId::with_suffix(
                "fc_chat",
                format!("{group}_{index}_{count}"),
            ));
            let call_id = call.id;
            // Anything but one string stays as it came, for the group check to refuse.
            let patch = fields
                .get("patch")
                .and_then(Value::as_str)
                .filter(|_| name == "apply_patch" && fields.len() == 1);
            if let Some(input) = patch {
                Ok(ResponseItem::CustomToolCall {
                    id,
                    call_id,
                    name,
                    input: input.to_owned(),
                    namespace: None,
                    status: None,
                    encrypted_content: None,
                    internal_chat_message_metadata_passthrough: None,
                })
            } else {
                Ok(ResponseItem::FunctionCall {
                    id,
                    call_id,
                    name,
                    arguments,
                    namespace: None,
                    status: None,
                    encrypted_content: None,
                    encrypted_function_args: None,
                    internal_chat_message_metadata_passthrough: None,
                })
            }
        })
        .collect()
}

/// A tool's name as Chat servers take it back. A model can make up a name with
/// other characters, and a server that refuses it would refuse every later turn.
fn sent_name(name: &str) -> String {
    name.chars()
        .take(64)
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => c,
            _ => '_',
        })
        .collect()
}

/// The text of a tool's result, and the pictures in it.
fn tool_result(output: &FunctionCallOutputPayload) -> Result<(String, Vec<String>)> {
    let mut pictures = Vec::new();
    for part in output.content_items().unwrap_or_default() {
        match part {
            FunctionCallOutputContentItem::InputText { .. } => {}
            FunctionCallOutputContentItem::InputImage { image, .. } => {
                pictures.push(picture_url(image)?.to_owned());
            }
            _ => return Err(invalid("a tool output that is neither text nor a picture")),
        }
    }
    match output.body.to_text() {
        Some(text) => Ok((text, pictures)),
        None if !pictures.is_empty() => Ok((String::new(), pictures)),
        None => Err(invalid("missing tool output")),
    }
}

/// Only what the request can carry itself. An uploaded file is known to its own service alone.
fn picture_url(image: &ImageReference) -> Result<&str> {
    match image {
        ImageReference::Inline { image_url } => Ok(image_url),
        ImageReference::File { .. } => Err(invalid("a picture that was uploaded elsewhere")),
    }
}

/// Many servers take only text as a tool's result. So a picture follows in a message after all the
/// results of its step, and each result says which are its own. Nothing here repeats what a file or
/// a tool said, since this message has the role of the person.
fn show_pictures(
    replies: &mut [ChatMessage],
    pictures: Vec<(usize, String, String)>,
) -> Option<ChatMessage> {
    if pictures.is_empty() {
        return None;
    }
    let mut parts = Vec::with_capacity(pictures.len() * 2);
    for (number, (reply, tool, url)) in pictures.into_iter().enumerate() {
        let number = number + 1;
        if let ChatMessage::Tool { content, .. } = &mut replies[reply] {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str(&format!(
                "[picture {number}, in the message after the results]"
            ));
        }
        parts.push(ChatPart::Text {
            text: format!("[picture {number} of the results above, from {tool}. Skel put it here]"),
        });
        parts.push(ChatPart::picture(url));
    }
    Some(ChatMessage::User {
        content: ChatContent::Parts(parts),
    })
}

fn history(prompt: &Prompt, device: bool) -> Result<Vec<ChatMessage>> {
    let mut messages = Vec::new();
    let (base, consumed) = prompt.request_instructions(device);
    if !base.is_empty() {
        messages.push(ChatMessage::System { content: base });
    }
    let mut items = prompt.input[consumed..].iter().peekable();
    let mut previous_message = None;
    // A thought is saved before the text and the calls of its answer.
    let mut thinks: Option<(&str, ChatThought)> = None;
    while let Some(item) = items.next() {
        let previous = previous_message.take();
        match item {
            ResponseItem::Message {
                role,
                content,
                encrypted_content: None,
                ..
            } => {
                previous_message = item.id().map(ResponseItemId::as_str);
                let mut message = chat_message(role, content)?;
                if let ChatMessage::Assistant { thought, .. } = &mut message {
                    let group = previous_message.and_then(|id| id.strip_prefix("msg_chat_"));
                    *thought = thought_of(&mut thinks, group);
                }
                messages.push(message);
            }
            ResponseItem::FunctionCall { .. } | ResponseItem::CustomToolCall { .. } => {
                let (group, count) = group_start(item)?;
                let mut calls = Vec::new();
                let mut results = BTreeMap::new();
                // What was said, or a stop, between the calls and the results that a resume wrote.
                let mut held = Vec::new();
                // Core may persist a result before the next call in the same
                // batch. Collect by ID, then emit replies in original call order.
                let mut next = Some(item);
                while let Some(entry) = next {
                    let call = match entry {
                        ResponseItem::FunctionCall {
                            call_id,
                            name,
                            arguments,
                            namespace: None,
                            encrypted_content: None,
                            encrypted_function_args: None,
                            ..
                        } => ChatCall::new(call_id.clone(), sent_name(name), arguments.clone()),
                        ResponseItem::CustomToolCall {
                            call_id,
                            name,
                            input,
                            namespace: None,
                            encrypted_content: None,
                            ..
                        } if name == "apply_patch" => ChatCall::new(
                            call_id.clone(),
                            name.clone(),
                            json!({"patch":input}).to_string(),
                        ),
                        ResponseItem::FunctionCallOutput {
                            call_id: Some(call_id),
                            output,
                            ..
                        }
                        | ResponseItem::CustomToolCallOutput {
                            call_id, output, ..
                        } => {
                            if results.insert(call_id, tool_result(output)?).is_some() {
                                return Err(invalid("duplicate tool reply"));
                            }
                            next = match results.len() == calls.len() {
                                true if calls.len() == count => None,
                                // A crash can keep the last calls of a step from being saved. None
                                // of it began then, and the resume answers those that were.
                                true => items.next_if(|item| goes_on_with(item)),
                                false => items.next(),
                            };
                            continue;
                        }
                        ResponseItem::Message {
                            role,
                            content,
                            encrypted_content: None,
                            ..
                        } if role != "assistant" && results.len() < calls.len() => {
                            held.push(chat_message(role, content)?);
                            next = items.next();
                            continue;
                        }
                        _ => return Err(invalid("interrupted or unsupported tool group")),
                    };
                    let expected = format!("fc_chat_{group}_{}_{count}", calls.len());
                    if entry.id().map(ResponseItemId::as_str) != Some(expected.as_str()) {
                        return Err(invalid("inconsistent tool group"));
                    }
                    calls.push(call);
                    next = items.next();
                }
                if results.len() != calls.len() {
                    return Err(invalid("incomplete tool group"));
                }
                let mut pictures = Vec::new();
                let mut replies = calls
                    .iter()
                    .enumerate()
                    .map(|(at, call)| {
                        let (content, shown) = results
                            .remove(&call.id)
                            .ok_or_else(|| invalid("unmatched tool call"))?;
                        let tool = &call.function.name;
                        pictures.extend(shown.into_iter().map(|url| (at, tool.clone(), url)));
                        Ok(ChatMessage::Tool {
                            tool_call_id: call.id.clone(),
                            content,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                let shown = show_pictures(&mut replies, pictures);
                let text_id = format!("msg_chat_{group}");
                // Match the persisted model step, never just an adjacent message.
                let (content, thought) = if let Some(ChatMessage::Assistant {
                    content,
                    thought,
                    tool_calls,
                }) = messages.last_mut()
                    && tool_calls.is_empty()
                    && previous == Some(text_id.as_str())
                {
                    let said = (content.take(), thought.take());
                    messages.pop();
                    said
                } else {
                    (None, None)
                };
                messages.push(ChatMessage::Assistant {
                    content,
                    thought: thought.or_else(|| thought_of(&mut thinks, Some(group))),
                    tool_calls: calls,
                });
                messages.extend(replies);
                messages.extend(shown);
                messages.extend(held);
            }
            // It goes back with its answer, if the server that sent it takes it back.
            // The text before it still belongs to its calls.
            ResponseItem::Reasoning {
                encrypted_content: None,
                summary,
                ..
            } => {
                previous_message = previous;
                let text = summary
                    .iter()
                    .map(|ReasoningItemReasoningSummary::SummaryText { text }| text.as_str())
                    .collect();
                thinks = item.id().and_then(|id| ChatThought::saved(id, text));
            }
            _ => return Err(invalid("unsupported history item or orphan tool output")),
        }
    }
    Ok(messages)
}

/// The thought before the answer of this group. It is left out of any other answer.
fn thought_of(
    thinks: &mut Option<(&str, ChatThought)>,
    group: Option<&str>,
) -> Option<ChatThought> {
    let (of, thought) = thinks.take()?;
    (Some(of) == group).then_some(thought)
}

fn chat_message(role: &str, content: &[ContentItem]) -> Result<ChatMessage> {
    let is_picture = |part: &ContentItem| matches!(part, ContentItem::InputImage { .. });
    if role == "user" && content.iter().any(is_picture) {
        let parts = content.iter().map(|part| match part {
            ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                Ok(ChatPart::Text { text: text.clone() })
            }
            ContentItem::InputImage { image, .. } => {
                Ok(ChatPart::picture(picture_url(image)?.to_owned()))
            }
            ContentItem::InputAudio { .. } => Err(invalid("sound is not supported")),
        });
        return Ok(ChatMessage::User {
            content: ChatContent::Parts(parts.collect::<Result<_>>()?),
        });
    }
    let content = content
        .iter()
        .map(|part| match part {
            ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                Ok(text.as_str())
            }
            _ => Err(invalid("only a user's message can have a picture")),
        })
        .collect::<Result<Vec<_>>>()?
        .join("\n");
    Ok(match role {
        "developer" | "system" => ChatMessage::System { content },
        "user" => ChatMessage::User {
            content: content.into(),
        },
        "assistant" => ChatMessage::Assistant {
            content: Some(content),
            thought: None,
            tool_calls: vec![],
        },
        _ => return Err(invalid("unsupported message role")),
    })
}

/// Whether an item after answered calls belongs to their step: a reply, or a call that opens none.
fn goes_on_with(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::FunctionCall { .. } | ResponseItem::CustomToolCall { .. } => {
            group_start(item).is_err()
        }
        ResponseItem::FunctionCallOutput { .. } | ResponseItem::CustomToolCallOutput { .. } => true,
        _ => false,
    }
}

/// The assistant text and calls become a single message on the Chat wire.
pub(crate) fn is_chat_group_message(message: &ResponseItem, first_call: &ResponseItem) -> bool {
    let Ok((group, _)) = group_start(first_call) else {
        return false;
    };
    matches!(message, ResponseItem::Message { role, .. } if role == "assistant")
        && message
            .id()
            .is_some_and(|id| id.strip_prefix("msg_chat_") == Some(group))
}

fn group_start(item: &ResponseItem) -> Result<(&str, usize)> {
    let (group, count) = item
        .id()
        .and_then(|id| id.strip_prefix("fc_chat_"))
        .and_then(|s| s.rsplit_once("_0_"))
        .ok_or_else(|| invalid("missing Chat group boundary"))?;
    let count = count
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=64).contains(n))
        .ok_or_else(|| invalid("invalid Chat group size"))?;
    Ok((group, count))
}

/// The prompt for a template that takes no instructions after the first message.
fn folded_prompt(prompt: &Prompt) -> Prompt {
    let (_, consumed) = prompt.request_instructions(/*device*/ true);
    let mut folded = prompt.clone();
    let later = folded.input.split_off(consumed);
    folded.input.extend(own_server::fold_instructions(later));
    folded
}

fn project(prompt: &Prompt, model: &str, device: bool) -> Result<(ChatRequest, Catalog)> {
    if prompt.output_schema.is_some() || prompt.cyber_access_program.is_some() {
        return Err(invalid(
            "structured output and access programs are unsupported",
        ));
    }
    let (tools, catalog) = tools(&prompt.tools, device)?;
    // The request asks for usage, unless the provider's settings say not to. Without a
    // report the 4-bytes-per-token estimate can trail a tokenizer by half, so compaction
    // starts after the window is full.
    let mut request = ChatRequest::streaming(model.to_owned(), history(prompt, device)?, tools);
    if device {
        markers::break_chat(&mut request);
    }
    Ok((request, catalog))
}

/// A server that refuses the usage field refuses every request, and its own words
/// may not say what sent the field. Skel does not ask again without it.
fn explain_refused_usage(err: CodexErr) -> CodexErr {
    let (answer, shown) = match err.details() {
        CodexErrorDetails::InvalidRequest(body) => (body, body.clone()),
        CodexErrorDetails::UnexpectedStatus(status)
            if status.status == http::StatusCode::UNPROCESSABLE_ENTITY =>
        {
            (&status.body, status.to_string())
        }
        _ => return err,
    };
    // An answer that repeats the whole request names every field of it.
    let named = ["stream_options", "include_usage"]
        .iter()
        .any(|field| answer.contains(field));
    let repeated = ["\"messages\"", "\\\"messages\\\"", "'messages'"]
        .iter()
        .any(|field| answer.contains(field));
    if !named || repeated {
        return err;
    }
    invalid(&format!(
        "this server refuses `stream_options.include_usage`, which Skel sends to learn how \
         many tokens were used. To leave it out, set `capabilities.stream_usage = false` for \
         this provider in config.toml. The server said: {shown}"
    ))
}

impl ModelClientSession {
    pub(super) async fn open_chat_response(
        &mut self,
        prompt: &Arc<Prompt>,
        model: &ModelInfo,
        telemetry: &SessionTelemetry,
        sampling: SamplingOptions,
        metadata: &CodexResponsesMetadata,
        inference: &InferenceTraceContext,
    ) -> Result<OpenedModelResponse> {
        let client = &self.client;
        let route = client
            .state
            .provider
            .info()
            .capabilities
            .and_then(|caps| caps.validated_route)
            .filter(|route| *route != codex_model_provider_info::ValidatedRoute::HostedResponses)
            .ok_or_else(|| invalid("dispatch requires a validated Chat route"))?;
        let info = client.state.provider.info();
        let own = info.is_self_hosted();
        let folded = own && client.state.refused.late_instructions();
        let (mut request, catalog) = match folded {
            true => project(&folded_prompt(prompt), &model.slug, own)?,
            false => project(prompt, &model.slug, own)?,
        };
        request.server = client.server_options(&model.slug);
        if info.capabilities.and_then(|caps| caps.stream_usage) == Some(false) {
            request = request.without_usage();
        }
        let budget = model
            .usable_context_window()
            .and_then(|n| usize::try_from(n).ok())
            .map(codex_utils_string::approx_bytes_for_tokens);
        let thread_id = client.state.thread_id.to_string();
        let kind = codex_extension_api::ModelRequestKind::Generation;
        crate::model_request::check_budget(&client.request_contributors, &thread_id, kind).await?;
        client.check_generation_start(metadata)?;
        let interceptors = crate::model_request::prepare(
            &client.request_contributors,
            &thread_id,
            &model.slug,
            kind,
            &mut None,
        );
        let trace = inference.start_attempt();
        if let Some(program) = proposal::Program::of(route) {
            if request.pictures().0 > 0 {
                return Err(invalid(&format!(
                    "pictures are not supported with {}",
                    program.plan
                )));
            }
            // The program is told the effort when it starts.
            let effort = sampling.reasoning_effort.as_ref();
            let input = proposal::encode(program, &request, effort, budget)?;
            trace.record_started(
                input.clone(),
                client.prepared_prompt_for_trace(&trace, prompt),
                inference.stripped_output_ids(&prompt.input),
                || Ok(None),
            );
            let steps = client
                .request_contributors
                .iter()
                .find_map(|contributor| contributor.proposal(&input))
                .ok_or_else(|| CodexErr::Fatal(format!("{} transport missing", program.name)))
                .inspect_err(|err| trace.record_failed(err, None, &[]))?;
            return Ok(OpenedModelResponse {
                stream: proposal::events(program, steps, &request, catalog),
                wait_for_output: false,
                telemetry: telemetry.clone().with_inference_request(None, None),
                trace,
                client: Arc::clone(&client.state),
                interceptors,
                continuation: None,
                http_completed: None,
            });
        }
        // The model's own default is left to its server, so a profile that names none sends none.
        request.reasoning_effort = sampling
            .reasoning_effort
            .clone()
            .map(|effort| model.resolve_reasoning_effort(effort));
        let setup = client
            .current_client_setup(ClientRouting::ConfiguredProvider)
            .await?;
        // As on the Responses routes: a connection is never lent to another account.
        if self.turn_state.owner != setup.auth_owner {
            self.turn_state =
                ResponsesTurnState::new(setup.auth_owner.clone(), /*token*/ None);
        }
        let http = &mut self.turn_state.http;
        let (transport, _) = http.for_request(&setup, CHAT_PATH).await?;
        let auth = AuthRequestTelemetryContext::new(
            setup.auth.as_ref().map(CodexAuth::auth_mode),
            setup.api_auth.as_ref(),
            setup.agent_identity_telemetry.clone(),
            PendingUnauthorizedRetry::default(),
        )
        .map_err(|e| client.state.provider.map_api_error(e))?;
        let (request_telemetry, _) = Self::build_streaming_telemetry(
            telemetry,
            auth,
            RequestRouteTelemetry::for_endpoint(CHAT_PATH),
            client.state.auth_env_telemetry.clone(),
        );
        let api = ChatClient::new(
            transport,
            setup.api_provider,
            setup.api_auth,
            request_telemetry,
        )
        .with_first_answer(info.first_answer_timeout());
        let http_completed = http.start_request();
        let stream = api
            .stream_request(
                request,
                budget,
                |wire| {
                    trace.record_started(
                        wire.clone(),
                        client.prepared_prompt_for_trace(&trace, prompt),
                        inference.stripped_output_ids(&prompt.input),
                        || Ok(None),
                    )
                },
                move |mut calls, group| {
                    for call in &mut calls {
                        arguments::mend(&mut call.function.arguments);
                    }
                    if !sampling.group_checked {
                        check_offered(&catalog, &calls)?;
                    }
                    batch_items(calls, group)
                },
            )
            .await
            .map_err(|err| {
                if own {
                    client.state.refused.learns(&err);
                }
                let context = extract_response_debug_context_from_api_error(&err);
                let err = explain_refused_usage(client.state.provider.map_api_error(err));
                trace.record_failed(&err, context.request_id.as_deref(), &[]);
                err
            })?;
        Ok(OpenedModelResponse {
            stream,
            wait_for_output: false,
            telemetry: telemetry.clone().with_inference_request(None, None),
            trace,
            client: Arc::clone(&client.state),
            interceptors,
            continuation: None,
            http_completed,
        })
    }
}

#[cfg(test)]
#[path = "chat_tests.rs"]
mod tests;
