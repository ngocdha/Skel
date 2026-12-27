use super::*;
use crate::session::tests::make_session_and_context_with_auth_and_config_and_rx;
use crate::tools::context::ToolCallSource;
use crate::tools::context::ToolPayload;
use crate::tools::router::ToolCall;
use codex_code_mode::CellId;
use codex_features::Feature;
use codex_history::CodexHarnessMetadata;
use codex_history::ResponseItemEnvelope;
use codex_login::CodexAuth;
use codex_model_provider_info::ModelProviderInfo;
use codex_protocol::ResponseItemId;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ContentItemMetadata;
use codex_protocol::models::DEFAULT_IMAGE_DETAIL;
use codex_protocol::models::ExecutedToolCall;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ImageReference;
use codex_protocol::models::InternalChatMessageMetadataPassthrough;
use codex_tools::ToolName;
use core_test_support::responses;
use core_test_support::skip_if_no_network;
use pretty_assertions::assert_eq;
use serde_json::json;
use test_case::test_case;

#[test_case(true; "metadata enabled")]
#[test_case(false; "metadata disabled after capture")]
#[tokio::test]
async fn local_compaction_retries_preserve_instructions_and_tool_metadata(
    metadata_enabled: bool,
) -> anyhow::Result<()> {
    skip_if_no_network!(Ok(()));
    let server = responses::start_mock_server().await;
    let provider = ModelProviderInfo::create_openai_provider(Some(format!("{}/v1", server.uri())));
    let (session, turn, _events) = make_session_and_context_with_auth_and_config_and_rx(
        CodexAuth::create_dummy_chatgpt_auth_for_testing(),
        Vec::new(),
        move |config| {
            config.model = Some("gpt-5.2".to_string());
            config.model_provider = provider;
            config.model_provider.supports_websockets = false;
            config
                .features
                .enable(Feature::ExecutedToolCallMetadata)
                .expect("enable tool-call metadata");
        },
    )
    .await;

    // Retries trim the original prefix and early user messages.
    let mut items = vec![
        ContextualUserFragment::into(BaseInstructionsFragment("Window A".to_string())),
        user_message("First turn"),
        user_message("Rebuilt context"),
        user_message("Update the plan"),
    ];
    for index in 0..300 {
        let call_id = format!("direct-{index}");
        let arguments = json!({"plan": [{"step": "x".repeat(7 * 1024), "status": "completed"}]});
        assert!(serde_json::to_vec(&arguments)?.len() < 8 * 1024);
        items.push(ResponseItem::FunctionCall {
            status: None,
            encrypted_content: None,
            id: None,
            name: "update_plan".to_string(),
            namespace: None,
            arguments: arguments.to_string(),
            encrypted_function_args: None,
            call_id: call_id.clone(),
            internal_chat_message_metadata_passthrough: None,
        });
        let mut output = ResponseItem::FunctionCallOutput {
            id: None,
            call_id: Some(call_id),
            name: None,
            namespace: None,
            output: FunctionCallOutputPayload::from_text("Plan updated".to_string()),
            internal_chat_message_metadata_passthrough: Some(
                InternalChatMessageMetadataPassthrough {
                    turn_id: Some("metadata-canary".to_string()),
                    create_time: Some(123.into()),
                    ..Default::default()
                },
            ),
        };
        output.append_executed_tool_calls(vec![ExecutedToolCall::new(
            "update_plan".to_string(),
            arguments,
        )]);
        output.mark_tool_calls_complete();
        items.push(output);
    }
    let cell = CellId::new("local-compaction-cell".to_string());
    let nested_call = ExecutedToolCall::new("nested_tool".to_string(), json!({}));
    let recorder = &session.services.executed_tool_calls;
    recorder.start_cell(&cell, "exec");
    recorder.record_tool_call(
        &session,
        &ToolCall {
            tool_name: ToolName::plain("nested_tool"),
            call_id: "nested".into(),
            payload: ToolPayload::Function {
                arguments: "{}".to_string(),
            },
            encrypted_function_args: None,
            native_call: None,
        },
        &ToolCallSource::CodeMode {
            cell_id: cell.as_str().to_string(),
            runtime_tool_call_id: "nested".to_string(),
        },
        &StepContext::for_test(Arc::clone(&turn)),
    );
    recorder.finish_cell_recording(&cell);
    items.push(serde_json::from_value(json!({
        "type": "custom_tool_call", "call_id": "exec", "name": "exec", "input": "",
    }))?);
    items.push(serde_json::from_value(json!({
        "type": "custom_tool_call_output", "call_id": "exec", "output": "done",
    }))?);
    session
        .record_conversation_items(&turn, turn.model_info(), &items)
        .await;
    let live_history = session.clone_history().await;
    let mut expected_code_mode_output = live_history
        .raw_items()
        .find(|item| matches!(item, ResponseItem::CustomToolCallOutput { .. }))
        .expect("Code Mode output recorded")
        .clone();
    if metadata_enabled {
        expected_code_mode_output.append_executed_tool_calls(vec![nested_call]);
        expected_code_mode_output.set_tool_call_cell_id("exec");
        expected_code_mode_output.mark_tool_calls_complete();
    }
    let outputs = live_history
        .raw_items()
        .filter_map(|item| match item {
            ResponseItem::FunctionCallOutput { .. } => Some(serde_json::to_value(item)),
            _ => None,
        })
        .collect::<serde_json::Result<Vec<_>>>()?;
    assert_eq!(outputs.len(), 300);
    let metadata_bytes: usize = outputs
        .iter()
        .map(|item| {
            serde_json::to_vec(&item["internal_chat_message_metadata_passthrough"])
                .unwrap()
                .len()
        })
        .sum();
    // Compaction does not rebudget source records as a normal inference request.
    // Passthrough bytes are also excluded from model token estimates.
    assert!(metadata_bytes > 2 * 1024 * 1024);

    if !metadata_enabled {
        let current_config = session.get_config().await;
        let mut config = current_config.as_ref().clone();
        config.features.disable(Feature::ExecutedToolCallMetadata)?;
        let _ = session.refresh_runtime_config(current_config, config).await;
    }

    let failed = responses::sse_failed("failed", "context_length_exceeded", "Context too long");
    let mock = responses::mount_sse_sequence(
        &server,
        vec![
            failed.clone(),
            failed,
            responses::sse(vec![
                responses::ev_assistant_message("summary", "The prior calls finished."),
                responses::ev_completed("compact-response"),
            ]),
        ],
    )
    .await;
    let step = session
        .capture_step_context(turn, &tokio_util::sync::CancellationToken::new())
        .await?;
    let world_state = Arc::new(
        session
            .build_world_state_for_step(&step, /*new_window*/ true)
            .await?,
    );
    // OpenAI identity keeps the client from removing passthrough for compatibility.
    run_compact_task(
        Arc::clone(&session),
        step,
        world_state,
        vec![ResolvedUserInput::text(
            "Summarize the conversation.".to_string(),
        )],
    )
    .await?;

    let requests = mock.requests();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.message_input_texts("developer").into_iter().next())
            .collect::<Vec<_>>(),
        [
            Some("Window A".to_string()),
            Some("Window A".to_string()),
            Some("Window A".to_string())
        ],
    );
    for request in &requests {
        assert!(request.inputs_of_type("compaction_trigger").is_empty());
        assert_eq!(
            request.custom_tool_call_output("exec"),
            serde_json::to_value(&expected_code_mode_output)?,
        );
    }
    for mut output in outputs {
        if !metadata_enabled {
            let metadata = output["internal_chat_message_metadata_passthrough"]
                .as_object_mut()
                .expect("source metadata");
            metadata.remove("executed_tool_calls");
            metadata.remove("tool_calls_complete");
        }
        let call_id = output["call_id"].as_str().expect("source call id");
        for request in &requests {
            let compact_output = request.function_call_output(call_id);
            assert_eq!(compact_output["output"], json!("Plan updated"));
            assert_eq!(
                compact_output["internal_chat_message_metadata_passthrough"],
                output["internal_chat_message_metadata_passthrough"]
            );
        }
    }
    let compacted_history = session.clone_history().await;
    let expected_summary = format!("{SUMMARY_PREFIX}\nThe prior calls finished.");
    assert!(compacted_history.raw_items().any(|item| {
        matches!(item, ResponseItem::Message { role, content, .. }
            if role == "user"
                && content_items_to_text(content).as_deref() == Some(expected_summary.as_str()))
    }));
    Ok(())
}

fn annotated(items: Vec<ResponseItem>) -> Vec<ResponseItemEnvelope> {
    items.into_iter().map(ResponseItemEnvelope::new).collect()
}

fn raw(items: Vec<ResponseItemEnvelope>) -> Vec<ResponseItem> {
    items
        .into_iter()
        .map(ResponseItemEnvelope::into_item)
        .collect()
}

fn user_message(text: &str) -> ResponseItem {
    ResponseItem::Message {
        status: None,
        encrypted_content: None,
        id: None,
        role: "user".to_string(),
        content: vec![ContentItem::InputText {
            text: text.to_string(),
        }],
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

fn compacted_user_message<'a>(text: &str, original: &'a ResponseItem) -> CompactedUserMessage<'a> {
    CompactedUserMessage {
        message: text.to_string(),
        original,
        harness_metadata: None,
    }
}

fn compact_items(items: &[ResponseItemEnvelope], summary: &str) -> Vec<ResponseItemEnvelope> {
    build_compacted_history_with_limit(
        &Default::default(),
        items,
        summary,
        COMPACT_USER_MESSAGE_MAX_TOKENS,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap()
}

#[tokio::test]
async fn extension_window_prefix_precedes_retained_turns_and_is_not_repeated() {
    use codex_extension_api::PreviousWorldStateSection;
    use codex_extension_api::RenderedWorldStateFragment;
    use codex_extension_api::WorldStateSectionContribution;

    let (session, turn) = crate::session::tests::make_session_and_context().await;
    let step = StepContext::for_test(Arc::new(turn));
    let mut world = WorldState::default();
    world.add_extension_section(
        WorldStateSectionContribution::new("example", |previous| {
            let fragment = (!matches!(previous, PreviousWorldStateSection::Known(_))).then(|| {
                RenderedWorldStateFragment::new(
                    "developer",
                    ("<example>", "</example>"),
                    codex_protocol::models::input_text("active policy"),
                )
            });
            (Some(json!("active policy")), fragment)
        })
        .with_window_prefix()
        .with_retained_fragment_matcher(|role, text| {
            role == "developer" && text == "<example>active policy</example>"
        }),
    );
    let retained = vec![user_message("earlier turn"), user_message("latest turn")];
    let (replacement, snapshot) =
        build_compaction_replacement_history(&session, &step, &world, annotated(retained.clone()))
            .await;
    let items = raw(replacement);
    let ResponseItem::Message { role, content, .. } = &items[0] else {
        panic!("expected a separate developer prefix");
    };
    assert_eq!(role, "developer");
    assert_eq!(
        content,
        &[codex_protocol::models::input_text(
            "<example>active policy</example>"
        )]
    );
    assert_eq!(items[1], retained[0]);
    assert!(
        world
            .render_history_diff(Some(&snapshot), &items)
            .1
            .is_empty()
    );
}

#[test]
fn content_items_to_text_joins_non_empty_segments() {
    let items = vec![
        ContentItem::InputText {
            text: "hello".to_string(),
        },
        ContentItem::OutputText {
            annotations: None,
            logprobs: None,
            text: String::new(),
        },
        ContentItem::OutputText {
            annotations: None,
            logprobs: None,
            text: "world".to_string(),
        },
    ];

    let joined = content_items_to_text(&items);

    assert_eq!(Some("hello\nworld".to_string()), joined);
}

#[test]
fn content_items_to_text_ignores_image_only_content() {
    let items = vec![ContentItem::InputImage {
        image: ImageReference::Inline {
            image_url: "file://image.png".to_string(),
        },
        detail: Some(DEFAULT_IMAGE_DETAIL),
    }];

    let joined = content_items_to_text(&items);

    assert_eq!(None, joined);
}

#[test]
fn collect_user_messages_extracts_user_text_only() {
    let items = vec![
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: Some(ResponseItemId::with_suffix("msg", "assistant")),
            role: "assistant".to_string(),
            content: vec![ContentItem::OutputText {
                annotations: None,
                logprobs: None,
                text: "ignored".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: Some(ResponseItemId::with_suffix("msg", "user")),
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "first".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Other,
    ];

    let collected = collect_user_messages(&items);

    assert_eq!(vec![compacted_user_message("first", &items[1])], collected,);
}

#[test_case(json!([{"type": "input_text", "text": "first"}]), "first", true; "unchanged text")]
#[test_case(json!([
    {"type": "input_text", "text": "first"},
    {"type": "input_text", "text": ""},
    {"type": "input_text", "text": "second"}
]), "firstsecond", true; "text boundaries")]
#[test_case(json!([
    {"type": "input_text", "text": "first"},
    {"type": "input_image", "image_url": "file://image.png"}
]), "first", false; "omitted media")]
fn collect_annotated_user_messages_extracts_user_text_only(
    input_content: serde_json::Value,
    expected_text: &str,
    preserve_content: bool,
) {
    let source = json!({
        "id": {"message_id": "source", "turn_id": "turn", "role": "user"},
        "revision": "retained_revision", "complete": true,
    });
    let metadata: CodexHarnessMetadata = serde_json::from_value(json!({
        "retained_source": source, "guardian_sources": [source],
        "guardian_source_order_guidance": true, "user_input_order": 7,
    }))
    .unwrap();
    let mut item = user_message("first");
    if let ResponseItem::Message { content, .. } = &mut item {
        *content = serde_json::from_value(input_content).unwrap();
    }
    let items = vec![
        ResponseItemEnvelope {
            item: item.clone(),
            metadata: Some(metadata.clone()),
        },
        ResponseItemEnvelope::new(ResponseItem::Other),
    ];

    let collected: Vec<_> = annotated_user_messages(&items)
        .map(|(_, message)| message)
        .collect();

    if !preserve_content {
        item = user_message(expected_text);
        if let ResponseItem::Message {
            internal_chat_message_metadata_passthrough,
            ..
        } = &mut item
        {
            *internal_chat_message_metadata_passthrough =
                Some(InternalChatMessageMetadataPassthrough {
                    content_item_kinds: Some(vec![ContentItemKind("unknown".to_string())]),
                    ..Default::default()
                });
        }
    }
    let expected = ResponseItemEnvelope {
        item,
        metadata: Some(metadata),
    };
    assert_eq!(
        collected,
        vec![CompactedUserMessage {
            message: expected_text.to_owned(),
            original: &items[0].item,
            harness_metadata: items[0].metadata.as_ref(),
        }]
    );
    assert_eq!(
        compact_items(&items, "summary"),
        vec![
            expected,
            ResponseItemEnvelope::new(ContextualUserFragment::into(CompactionSummary::new(
                "summary"
            ))),
        ],
    );
}

#[test]
fn collect_user_messages_filters_session_prefix_entries() {
    let items = vec![
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: r#"# AGENTS.md instructions for project

<INSTRUCTIONS>
do things
</INSTRUCTIONS>"#
                    .to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "<ENVIRONMENT_CONTEXT>cwd=/tmp</ENVIRONMENT_CONTEXT>".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "real user message".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
    ];

    let collected = collect_user_messages(&items);

    assert_eq!(
        vec![compacted_user_message("real user message", &items[2])],
        collected
    );
}

#[test]
fn collect_user_messages_filters_legacy_warnings() {
    let items = vec![
        user_message(
            "Warning: The maximum number of unified exec processes you can keep open is 60 and you currently have 61 processes open. Reuse older processes or close them to prevent automatic pruning of old processes",
        ),
        user_message(
            "Warning: apply_patch was requested via exec_command. Use the apply_patch tool instead of exec_command.",
        ),
        user_message(
            "Warning: Your account was flagged for potentially high-risk cyber activity and this request was routed to gpt-5.2 as a fallback. To regain access to gpt-5.3-codex, apply for trusted access: https://chatgpt.com/cyber or learn more: https://developers.openai.com/codex/concepts/cyber-safety",
        ),
        user_message("real user message"),
    ];

    let collected = collect_user_messages(&items);

    assert_eq!(
        vec![compacted_user_message("real user message", &items[3])],
        collected
    );
}

#[test_case(1, None; "legacy")]
#[test_case(1, Some(vec![ContentItemMetadata::user()]); "user")]
#[test_case(2, Some(vec![ContentItemMetadata::user(); 2]); "multiple user parts")]
#[test_case(2, Some(vec![ContentItemMetadata::user(), ContentItemMetadata::harness()]); "mixed sources")]
#[test_case(1, Some(vec![ContentItemMetadata::default()]); "unknown")]
#[test_case(1, Some(vec![]); "missing entry")]
#[test_case(1, Some(vec![ContentItemMetadata::user(); 2]); "extra entry")]
fn build_token_limited_compacted_history_truncates_overlong_user_messages(
    content_parts: usize,
    attribution: Option<Vec<ContentItemMetadata>>,
) {
    // Use a small truncation limit so the test remains fast while still validating
    // that oversized user content is truncated.
    let max_tokens = 16;
    let big = "word ".repeat(200);
    let mut original = ResponseItemEnvelope::new(user_message(&big));
    if let ResponseItem::Message {
        content,
        internal_chat_message_metadata_passthrough,
        ..
    } = &mut original.item
    {
        *content = vec![ContentItem::InputText { text: big.clone() }; content_parts];
        *internal_chat_message_metadata_passthrough =
            Some(InternalChatMessageMetadataPassthrough {
                content_item_metadata: attribution.clone(),
                ..Default::default()
            });
    }
    original
        .item
        .set_id(Some(ResponseItemId::with_suffix("msg", "long-user")));
    original.metadata = Some(CodexHarnessMetadata::default());
    let history = super::build_compacted_history_with_limit(
        &Default::default(),
        std::slice::from_ref(&original),
        "SUMMARY",
        max_tokens,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap();
    assert_eq!(history.len(), 2);

    let truncated_message = &history[0].item;
    let summary_message = &history[1].item;

    let truncated_text = match truncated_message {
        ResponseItem::Message {
            role,
            content,
            internal_chat_message_metadata_passthrough,
            ..
        } if role == "user" => {
            let source_at = |index| {
                attribution
                    .as_ref()
                    .and_then(|sources| sources.get(index))
                    .cloned()
                    .unwrap_or_default()
            };
            assert_eq!(
                content,
                &vec![
                    ContentItem::InputText {
                        text: big[..32].to_string()
                    },
                    ContentItem::InputText {
                        text: format!("…{} tokens truncated…", 250 * content_parts - max_tokens)
                    },
                    ContentItem::InputText {
                        text: big[big.len() - 32..].to_string()
                    },
                ]
            );
            assert_eq!(
                internal_chat_message_metadata_passthrough
                    .as_ref()
                    .unwrap()
                    .content_item_metadata,
                Some(vec![
                    source_at(0),
                    ContentItemMetadata::harness(),
                    source_at(content_parts - 1)
                ])
            );
            content_items_to_text(content).unwrap_or_default()
        }
        other => panic!("unexpected item in history: {other:?}"),
    };

    assert!(
        truncated_text.contains("tokens truncated"),
        "expected truncation marker in truncated user message"
    );
    assert!(
        !truncated_text.contains(&big),
        "truncated user message should not include the full oversized user text"
    );

    let summary_text = match summary_message {
        ResponseItem::Message { role, content, .. } if role == "user" => {
            content_items_to_text(content).unwrap_or_default()
        }
        other => panic!("unexpected item in history: {other:?}"),
    };
    assert_eq!(summary_text, "SUMMARY");
    assert_eq!(history[0].id(), original.id());
    assert_eq!(history[0].metadata, Some(CodexHarnessMetadata::default()));
    assert_eq!(history[1].metadata, None);
}

#[test]
fn journal_pins_task_and_group_or_stops_compaction() {
    let call = serde_json::from_value(json!({
        "type":"function_call", "call_id":"a", "name":"read", "arguments":"{}"
    }))
    .unwrap();
    let output = serde_json::from_value(json!({
        "type":"function_call_output", "call_id":"a", "output":"diff"
    }))
    .unwrap();
    let intent = codex_history::ToolJournalEntry::group("turn", "step", [&call].into_iter())
        .unwrap()
        .remove(0);
    let outcome = intent.clone().into_outcome(&output).unwrap();
    let mut items = annotated(vec![
        user_message("original task"),
        call,
        output,
        user_message("late"),
    ]);
    items[1].metadata.get_or_insert_default().tool_journal = Some(Box::new(intent));
    items[2].metadata.get_or_insert_default().tool_journal = Some(Box::new(outcome));
    // Only the late constraint fits without a pin.
    let compact = |items: &[ResponseItemEnvelope]| {
        build_compacted_history_with_limit(
            &Default::default(),
            items,
            "summary",
            /*max_tokens*/ 1,
            /*extras*/ None,
            &FileAudioDurations::default(),
        )
    };
    let complete = compact(&items).unwrap();
    assert_eq!(&complete[..4], &items);
    check_tool_journal_compactable(&items).unwrap();
    items.remove(2);
    let error = compact(&items).unwrap_err();
    assert!(matches!(error.details(), CodexErrorDetails::Fatal(_)));
    assert!(error.to_string().contains("uncertain tool outcome"));
    // Checked before the summary request, so a refusal records no summary.
    let error = check_tool_journal_compactable(&items).unwrap_err();
    assert!(matches!(error.details(), CodexErrorDetails::Fatal(_)));
    assert!(error.to_string().contains("uncertain tool outcome"));
    check_tool_journal_compactable(&annotated(vec![user_message("unjournaled")])).unwrap();
}

#[test]
fn local_compaction_keeps_an_ordinary_user_beside_a_pinned_user() {
    use codex_protocol::turn_input::InjectedResponseItem;
    use codex_protocol::turn_input::ItemRetention;

    let ordinary = ResponseItemEnvelope::new(user_message("abcd"));
    let pin = ResponseItemEnvelope::from(InjectedResponseItem {
        item: user_message("larger than the optional budget"),
        retention: ItemRetention::AlwaysInThread,
    });
    let items = [ordinary.clone(), pin.clone()];
    let compacted = build_compacted_history_with_limit(
        &Default::default(),
        &items,
        "summary",
        /*max_tokens*/ 1,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap();
    assert_eq!(&compacted[..2], &[ordinary, pin]);
}

#[test]
fn build_token_limited_compacted_history_appends_summary_message() {
    let items = annotated(vec![user_message("first user message")]);
    let summary_text = "summary text";

    let history = compact_items(&items, summary_text);
    assert!(
        !history.is_empty(),
        "expected compacted history to include summary"
    );

    let last = history.last().expect("history should have a summary entry");
    let summary = match &last.item {
        ResponseItem::Message { role, content, .. } if role == "user" => {
            content_items_to_text(content).unwrap_or_default()
        }
        other => panic!("expected summary message, found {other:?}"),
    };
    assert_eq!(summary, summary_text);
}

#[test_case(false; "legacy")]
#[test_case(true; "attributed text with discarded media")]
fn build_compacted_history_preserves_user_message_passthrough_metadata(attributed: bool) {
    let original = serde_json::from_value(json!({
        "type": "message", "role": "user",
        "id": ResponseItemId::with_suffix("msg", "user"),
        "content": [
            {"type": "input_text", "text": "<image>"},
            {"type": "input_image", "image_url": "file://image.png"},
            {"type": "input_text", "text": "</image>"},
            {"type": "input_text", "text": "first user message"},
            {"type": "input_text", "text": "<audio>"},
            {"type": "input_audio", "file_id": "file-audio"},
            {"type": "input_text", "text": "</audio>"}
        ],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-1",
            "content_item_kinds": ["unknown", "user.image", "unknown", "user.text", "unknown", "user.audio", "unknown"],
            "content_item_metadata": attributed.then(|| {
                let mut sources = vec![ContentItemMetadata::harness(); 7];
                sources[3] = ContentItemMetadata::user();
                sources
            })
        }
    }))
    .unwrap();
    let mut harness_metadata = CodexHarnessMetadata::default();
    harness_metadata
        .file_audio_transcripts
        .insert("file-audio".to_string(), "discarded speech".into());
    let original = ResponseItemEnvelope {
        item: original,
        metadata: Some(harness_metadata),
    };
    let history = compact_items(std::slice::from_ref(&original), "summary text");

    assert_eq!(
        history,
        vec![
            ResponseItemEnvelope {
                item: ResponseItem::Message {
                    encrypted_content: None,
                    status: None,
                    id: Some(ResponseItemId::with_suffix("msg", "user")),
                    role: "user".to_string(),
                    content: vec![ContentItem::InputText {
                        text: "first user message".to_string(),
                    }],
                    phase: None,
                    internal_chat_message_metadata_passthrough: Some(
                        InternalChatMessageMetadataPassthrough {
                            turn_id: Some("turn-1".to_string()),
                            content_item_kinds: Some(vec![ContentItemKind(
                                "user.text".to_string()
                            )]),
                            content_item_metadata: attributed
                                .then(|| vec![ContentItemMetadata::user()]),
                            ..Default::default()
                        },
                    ),
                },
                metadata: Some(CodexHarnessMetadata::default()),
            },
            ResponseItemEnvelope::new(ContextualUserFragment::into(CompactionSummary::new(
                "summary text",
            ))),
        ]
    );
}

#[test]
fn assemble_compaction_history_keeps_prefix_first_and_summary_last() {
    let prefix = ContextualUserFragment::into(crate::context::BaseInstructionsFragment(
        "base instructions".to_string(),
    ));
    let agent_completion = ResponseItem::AgentMessage {
        id: None,
        author: "child".to_string(),
        recipient: "parent".to_string(),
        content: vec![AgentMessageInputContent::InputText {
            text: "Message Type: FINAL_ANSWER\nPayload:\nchild completion".to_string(),
        }],
        internal_chat_message_metadata_passthrough: None,
    };
    let compacted_history = vec![
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "older user".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "latest user".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        agent_completion.clone(),
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: format!("{SUMMARY_PREFIX}\nsummary text"),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    let initial_context = vec![ResponseItem::Message {
        status: None,
        encrypted_content: None,
        id: None,
        role: "developer".to_string(),
        content: vec![ContentItem::InputText {
            text: "fresh permissions".to_string(),
        }],
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }];

    let refreshed = raw(assemble_compaction_history(
        annotated(compacted_history),
        vec![prefix.clone()],
        initial_context,
    ));
    let expected = vec![
        prefix,
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "older user".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "developer".to_string(),
            content: vec![ContentItem::InputText {
                text: "fresh permissions".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: "latest user".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        agent_completion,
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "user".to_string(),
            content: vec![ContentItem::InputText {
                text: format!("{SUMMARY_PREFIX}\nsummary text"),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    assert_eq!(refreshed, expected);
}

#[test]
fn assemble_compaction_history_keeps_compaction_last() {
    let agent_task = ResponseItem::AgentMessage {
        id: None,
        author: "parent".to_string(),
        recipient: "child".to_string(),
        content: Vec::new(),
        internal_chat_message_metadata_passthrough: None,
    };
    let compacted_history = vec![
        agent_task.clone(),
        ResponseItem::Compaction {
            id: None,
            encrypted_content: "encrypted".to_string(),
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    let initial_context = vec![ResponseItem::Message {
        status: None,
        encrypted_content: None,
        id: None,
        role: "developer".to_string(),
        content: vec![ContentItem::InputText {
            text: "fresh permissions".to_string(),
        }],
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }];

    let refreshed = raw(assemble_compaction_history(
        annotated(compacted_history),
        Vec::new(),
        initial_context,
    ));
    let expected = vec![
        ResponseItem::Message {
            status: None,
            encrypted_content: None,
            id: None,
            role: "developer".to_string(),
            content: vec![ContentItem::InputText {
                text: "fresh permissions".to_string(),
            }],
            phase: None,
            internal_chat_message_metadata_passthrough: None,
        },
        agent_task,
        ResponseItem::Compaction {
            id: None,
            encrypted_content: "encrypted".to_string(),
            internal_chat_message_metadata_passthrough: None,
        },
    ];
    assert_eq!(refreshed, expected);
}

/// One journaled step of one call and its result, as the turn loop records it.
fn journaled_step(
    step: &str,
    name: &str,
    arguments: serde_json::Value,
    output: &str,
) -> [ResponseItemEnvelope; 2] {
    let call_id = format!("call_{step}");
    let intent: ResponseItem = serde_json::from_value(json!({
        "type": "function_call",
        "call_id": call_id,
        "name": name,
        "arguments": arguments.to_string(),
    }))
    .unwrap();
    let result: ResponseItem = serde_json::from_value(json!({
        "type": "function_call_output",
        "call_id": call_id,
        "output": output,
    }))
    .unwrap();
    let entry = codex_history::ToolJournalEntry::group("turn", step, [&intent].into_iter())
        .unwrap()
        .remove(0);
    let outcome = entry.clone().into_outcome(&result).unwrap();
    let mut intent = ResponseItemEnvelope::new(intent);
    intent.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry));
    let mut result = ResponseItemEnvelope::new(result);
    result.metadata.get_or_insert_default().tool_journal = Some(Box::new(outcome));
    [intent, result]
}

/// The original task, three steps with user messages between them, and a
/// `checkpoint` call as the latest step.
fn checkpoint_fixture() -> Vec<ResponseItemEnvelope> {
    [
        annotated(vec![user_message("original task")]),
        journaled_step("one", "exec_command", json!({"cmd": "ls"}), "early fact").to_vec(),
        annotated(vec![user_message("middle constraint")]),
        journaled_step("two", "apply_patch", json!({"input": "diff"}), "patched").to_vec(),
        annotated(vec![user_message("late")]),
        journaled_step(
            "three",
            "checkpoint",
            json!({"summary": "the early fact is kept here"}),
            "checkpoint accepted: the summary replaces the rest",
        )
        .to_vec(),
    ]
    .concat()
}

#[test]
fn only_a_pass_after_an_overflow_asks_with_the_short_prompt() {
    assert_eq!(automatic_prompt(None, false), SUMMARIZATION_PROMPT);
    assert_eq!(automatic_prompt(None, true), SHORT_SUMMARIZATION_PROMPT);
    for after_overflow in [false, true] {
        assert_eq!(automatic_prompt(Some("mine"), after_overflow), "mine");
    }
    // Scripts and fixtures tell a summary request by how its prompt starts.
    let first = |prompt: &'static str| prompt.lines().next().unwrap();
    assert_eq!(
        first(SHORT_SUMMARIZATION_PROMPT),
        first(SUMMARIZATION_PROMPT)
    );
    assert!(SHORT_SUMMARIZATION_PROMPT.len() < 500);
}

fn checkpoint_items(items: &[ResponseItemEnvelope], start: usize) -> Vec<ResponseItemEnvelope> {
    // A one-token budget admits only the newest user message.
    build_checkpoint_history_with_limit(
        &Default::default(),
        items,
        start,
        /*max_tokens*/ 1,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap()
    .into_values()
    .collect()
}

#[test]
fn checkpoint_keeps_the_step_before_the_call_and_adds_no_summary() {
    let items = checkpoint_fixture();
    let view = checkpoint_items(&items, 0);
    // The original task is pinned and the late message fits the budget. The
    // patch step stays whole beside the call, and the first step is replaced.
    let expected = [0, 4, 5, 6, 7, 8].map(|pos| items[pos].clone());
    assert_eq!(view, expected);
    assert!(view.iter().all(|envelope| {
        crate::event_mapping::parse_turn_item(&envelope.item).is_none_or(|item| {
            !matches!(item, TurnItem::UserMessage(user) if is_summary_message(&user.message()))
        })
    }));
    codex_history::ToolJournalScan::check_replacement(&items, &view).unwrap();

    // Compaction is unchanged: it keeps only the latest step and adds a summary.
    let compacted = build_compacted_history_with_limit(
        &Default::default(),
        &items,
        "summary",
        /*max_tokens*/ 1,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap();
    assert_eq!(compacted[..4], [0, 6, 7, 8].map(|pos| items[pos].clone()));
    assert_eq!(compacted.len(), 5);
}

/// A latest step that ran nothing does not displace the patch before it from
/// the fallback's view either. A resume that builds an old compaction's view
/// again leaves the patch out, as it always has.
#[test]
fn the_fallback_keeps_the_work_before_a_step_that_did_nothing() {
    let reasoning = |text: &str| -> ResponseItem {
        serde_json::from_value(json!({
            "type": "reasoning",
            "id": format!("rs_{text}"),
            "summary": [],
            "encrypted_content": text,
        }))
        .unwrap()
    };
    let rejected = |step| {
        let summary = json!({"summary": "too long"});
        journaled_step(
            step,
            "checkpoint",
            summary,
            "checkpoint rejected: too large",
        )
    };
    let items = [
        annotated(vec![user_message("original task"), reasoning("one")]),
        journaled_step("one", "exec_command", json!({"cmd": "ls"}), "early fact").to_vec(),
        annotated(vec![reasoning("two")]),
        journaled_step("two", "apply_patch", json!({"input": "diff"}), "patched").to_vec(),
        annotated(vec![reasoning("three")]),
        rejected("three").to_vec(),
        annotated(vec![reasoning("four")]),
        rejected("four").to_vec(),
    ]
    .concat();
    let kept = |view: &[ResponseItemEnvelope]| -> Vec<usize> {
        let (_summary, kept) = view.split_last().unwrap();
        codex_history::ToolJournalScan::check_replacement(&items, view).unwrap();
        kept.iter()
            .map(|kept| items.iter().position(|item| item == kept).unwrap())
            .collect()
    };
    let with_extras = |items: &[ResponseItemEnvelope]| {
        let extras = Extras::new(/*trigger*/ 60_000);
        let limit = COMPACT_USER_MESSAGE_MAX_TOKENS;
        build_compacted_history_with_limit(
            &Default::default(),
            items,
            "summary",
            limit,
            Some(extras),
            &FileAudioDurations::default(),
        )
        .unwrap()
    };
    assert_eq!(kept(&with_extras(&items)), [0, 4, 5, 6, 10, 11, 12]);
    assert_eq!(kept(&compact_items(&items, "summary")), [0, 10, 11, 12]);

    let mut history = ContextManager::default();
    history.replace_annotated(items.clone());
    let items = history.annotated_items();
    let rebuilt = build_compacted_history(&history, "summary").unwrap();
    assert_eq!(rebuilt[..4], [0, 10, 11, 12].map(|pos| items[pos].clone()));
    assert_eq!(rebuilt.len(), 5);

    // Nothing ran at all: only the latest step is left to keep.
    let idle = [
        annotated(vec![user_message("task")]),
        rejected("one").to_vec(),
    ]
    .concat();
    assert_eq!(with_extras(&idle)[..3], idle);
}

/// Each kept step goes back with the reasoning the model sent with it, as an
/// ordinary thread sends it. DeepSeek asks for that, and a view without it
/// missed the provider's cache on every cold resume.
#[test]
fn a_kept_step_keeps_the_reasoning_sent_with_it() {
    let reasoning = |text: &str| -> ResponseItem {
        serde_json::from_value(json!({
            "type": "reasoning",
            "id": format!("rs_{text}"),
            "summary": [],
            "content": [{"type": "reasoning_text", "text": text}],
            "encrypted_content": format!("handle-{text}"),
        }))
        .expect("reasoning item")
    };
    let said = |text: &str| -> ResponseItem {
        serde_json::from_value(json!({
            "type": "message",
            "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        }))
        .expect("assistant message")
    };
    let items = [
        annotated(vec![user_message("original task"), reasoning("one")]),
        journaled_step("one", "exec_command", json!({"cmd": "ls"}), "early fact").to_vec(),
        // Two reasoning items and some text before the patch. The text goes.
        annotated(vec![
            reasoning("two-a"),
            reasoning("two-b"),
            said("I will patch it."),
        ]),
        journaled_step("two", "apply_patch", json!({"input": "diff"}), "patched").to_vec(),
        annotated(vec![user_message("late"), reasoning("three")]),
        journaled_step(
            "three",
            "checkpoint",
            json!({"summary": "the early fact is kept here"}),
            "checkpoint accepted: the summary replaces the rest",
        )
        .to_vec(),
    ]
    .concat();
    let kinds = |view: &[ResponseItemEnvelope]| -> Vec<String> {
        view.iter()
            .map(|envelope| match &envelope.item {
                ResponseItem::Reasoning {
                    encrypted_content, ..
                } => encrypted_content.clone().unwrap_or_default(),
                ResponseItem::Message { role, .. } => role.clone(),
                ResponseItem::FunctionCall { name, .. } => name.clone(),
                ResponseItem::FunctionCallOutput { .. } => "result".to_string(),
                other => panic!("unexpected item {other:?}"),
            })
            .collect()
    };

    // The checkpoint keeps two steps, each behind its own reasoning. The
    // first step's reasoning goes with the step.
    let view = checkpoint_items(&items, 0);
    assert_eq!(
        kinds(&view),
        [
            "user",
            "handle-two-a",
            "handle-two-b",
            "apply_patch",
            "result",
            "user",
            "handle-three",
            "checkpoint",
            "result",
        ]
    );
    codex_history::ToolJournalScan::check_replacement(&items, &view).unwrap();

    // The fallback keeps one step, behind its reasoning.
    let compacted = build_compacted_history_with_limit(
        &Default::default(),
        &items,
        "summary",
        /*max_tokens*/ 1,
        /*extras*/ None,
        &FileAudioDurations::default(),
    )
    .unwrap();
    assert_eq!(
        kinds(&compacted),
        [
            "user",
            "user",
            "handle-three",
            "checkpoint",
            "result",
            "user"
        ]
    );
    codex_history::ToolJournalScan::check_replacement(&items, &compacted).unwrap();

    // Native remote compaction is left as it was.
    let mut selected = BTreeMap::new();
    retain_latest_tool_group(&items, &mut selected).unwrap();
    let remote: Vec<_> = selected.into_values().collect();
    assert_eq!(kinds(&remote), ["user", "checkpoint", "result"]);
}

#[test]
fn checkpoint_with_one_step_keeps_the_task_and_the_call() {
    let items = [
        annotated(vec![user_message("original task")]),
        journaled_step("only", "checkpoint", json!({"summary": "s"}), "accepted").to_vec(),
    ]
    .concat();
    assert_eq!(checkpoint_items(&items, 0), items);
}

#[test]
fn checkpoint_start_point_keeps_earlier_items_as_recorded() {
    let items = checkpoint_fixture();
    // Start after the first step. It and the task stay as recorded, and the
    // middle message is replaced because it is past the start and over budget.
    let view = checkpoint_items(&items, 3);
    assert_eq!(view, [0, 1, 2, 4, 5, 6, 7, 8].map(|pos| items[pos].clone()));
    codex_history::ToolJournalScan::check_replacement(&items, &view).unwrap();

    // Messages before the start cost no budget, so the late one still fits.
    let view = checkpoint_items(&items, 6);
    assert_eq!(view, items);

    // A start at the end keeps everything.
    assert_eq!(checkpoint_items(&items, items.len()), items);
}

/// A later start renders no instructions again, so context the harness
/// recorded past it stays where it is. From the start of the history it is
/// dropped, because the caller renders it again.
#[test]
fn a_later_start_keeps_the_context_recorded_after_it() {
    let developer = |text: &str| -> ResponseItem {
        serde_json::from_value(json!({
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": text}],
        }))
        .expect("developer message")
    };
    let said: ResponseItem = serde_json::from_value(json!({
        "type": "message",
        "role": "assistant",
        "content": [{"type": "output_text", "text": "I will look."}],
    }))
    .expect("assistant message");
    let summary = user_message(&format!("{SUMMARY_PREFIX}\nan earlier summary"));
    let items = [
        annotated(vec![user_message("original task")]),
        journaled_step("one", "exec_command", json!({"cmd": "ls"}), "early fact").to_vec(),
        annotated(vec![developer("the sandbox changed"), summary, said]),
        journaled_step("two", "exec_command", json!({"cmd": "pwd"}), "replaced").to_vec(),
        journaled_step("three", "apply_patch", json!({"input": "diff"}), "patched").to_vec(),
        journaled_step("four", "checkpoint", json!({"summary": "s"}), "accepted").to_vec(),
    ]
    .concat();

    // From step two on: its preamble and the step go. The developer message
    // stays, with the two kept steps. So does the earlier summary, which is all
    // that is left of steps before the start.
    let view = checkpoint_items(&items, 3);
    assert_eq!(
        view,
        [0, 1, 2, 3, 4, 8, 9, 10, 11].map(|pos| items[pos].clone())
    );
    codex_history::ToolJournalScan::check_replacement(&items, &view).unwrap();

    let view = checkpoint_items(&items, 0);
    assert_eq!(view, [0, 8, 9, 10, 11].map(|pos| items[pos].clone()));
}

#[test]
fn checkpoint_refuses_a_bad_start_or_an_incomplete_step() {
    let items = checkpoint_fixture();
    let build = |items: &[ResponseItemEnvelope], start| {
        build_checkpoint_history_with_limit(
            &Default::default(),
            items,
            start,
            COMPACT_USER_MESSAGE_MAX_TOKENS,
            /*extras*/ None,
            &FileAudioDurations::default(),
        )
        .unwrap_err()
        .to_string()
    };
    assert!(build(&items, items.len() + 1).contains("past the end"));
    assert!(build(&items, 2).contains("inside a tool step"));
    // An earlier step without its result is an uncertain outcome.
    let mut broken = items;
    broken.remove(5);
    assert!(build(&broken, 0).contains("uncertain tool outcome"));
}

fn summary_view(body: &str) -> Vec<ResponseItemEnvelope> {
    let mut view = annotated(vec![user_message(&"paste ".repeat(4_000))]);
    view.push(ResponseItemEnvelope::new(ContextualUserFragment::into(
        CompactionSummary::new(format!("{SUMMARY_PREFIX}\n{body}")),
    )));
    view
}

fn summary_text(view: &[ResponseItemEnvelope]) -> String {
    let ResponseItem::Message { content, .. } = &view[1].item else {
        panic!("the summary is a message");
    };
    content_items_to_text(content).unwrap_or_default()
}

#[test]
fn a_summary_that_puts_the_view_over_the_stop_is_cut_to_fit() {
    let base = BaseInstructions {
        text: String::new(),
        provenance: None,
    };
    let audio = FileAudioDurations::default();
    let body: String = (0..200)
        .map(|line| format!("- fact {line} of the summary, with some words\n"))
        .collect();
    let mut view = summary_view(&body);
    let estimate = estimate_view(&view, &base, &audio);
    // Three hundred tokens over the stop, as a longer summary beside two pastes.
    let limits = ShrinkLimits {
        mark: estimate / 2,
        stop: estimate - 300,
        group_floor: 0,
    };

    assert!(cut_summary_to_fit(&mut view, limits, &base, &audio));

    assert!(estimate_view(&view, &base, &audio) <= limits.stop);
    let text = summary_text(&view);
    // It is still told from a user's message, and keeps its start and its end.
    assert!(is_summary_message(&text));
    assert!(text.contains("- fact 0 of") && text.contains("- fact 199 of"));
    assert!(text.matches("- fact ").count() < 200);
}

#[test]
fn a_summary_is_not_cut_below_its_floor_or_without_need() {
    let base = BaseInstructions {
        text: String::new(),
        provenance: None,
    };
    let audio = FileAudioDurations::default();
    let body = "- one short fact\n".repeat(80);
    let mut view = summary_view(&body);
    let before = view.clone();
    let estimate = estimate_view(&view, &base, &audio);

    // Too little would be left: the pass ends as it did before.
    let over = ShrinkLimits {
        mark: estimate / 2,
        stop: estimate - 300,
        group_floor: 0,
    };
    assert!(!cut_summary_to_fit(&mut view, over, &base, &audio));
    assert_eq!(view, before);

    // A view that fits is left alone.
    let fits = ShrinkLimits {
        mark: estimate / 2,
        stop: estimate,
        group_floor: 0,
    };
    assert!(cut_summary_to_fit(&mut view, fits, &base, &audio));
    assert_eq!(view, before);
}

#[path = "compact_retention_tests.rs"]
mod retention;
