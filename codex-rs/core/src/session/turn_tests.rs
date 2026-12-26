use super::*;
use crate::context::AudioTranscriber;
use crate::context::AudioTranscriptProvider;
use crate::session::InputOrigin;
use crate::session::UserInputMetadata;
use crate::session::tests::make_session_and_context;
use codex_extension_api::ExtensionData;
use codex_extension_api::NativeRealtimeOrigin;
use codex_extension_api::TurnItemContributor;
use codex_protocol::ResponseItemId;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::models::AudioReference;
use codex_protocol::protocol::ItemCompletedEvent;
use codex_protocol::protocol::ItemStartedEvent;
use futures::FutureExt;
use pretty_assertions::assert_eq;
use std::sync::Arc;
use tracing_subscriber::prelude::*;

#[tokio::test]
async fn journal_owner_drop_during_intent_recording_blocks_a_second_group() {
    let (session, turn) = make_session_and_context().await;
    let session = Arc::new(session);
    let step = StepContext::for_test(Arc::new(turn));
    let pending = session
        .services
        .thread_extension_data
        .get_or_init(PendingToolGroup::default);
    let cancel = CancellationToken::new();
    let group = || {
        let item: ResponseItem = serde_json::from_value(serde_json::json!({
            "type":"function_call", "name":"read", "call_id":"a", "arguments":"{}"
        }))
        .unwrap();
        let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
        let ctx = HandleOutputCtx {
            sess: Arc::clone(&session),
            step_context: Arc::clone(&step),
            turn_store: Arc::new(ExtensionData::new(step.turn.sub_id.clone())),
            tool_runtime: ToolCallRuntime::new(
                Arc::clone(&session),
                Arc::clone(&step),
                Default::default(),
            ),
            cancellation_token: cancel.child_token(),
        };
        vec![(ctx, DeferredItem::Call(item, call))]
    };
    // Block the intent before history publication and drop the owning future.
    let state = session.state.lock().await;
    let first = run_journaled_group(&session, &step, &pending, group(), false, &cancel);
    assert!(first.now_or_never().is_none());
    drop(state);
    assert!(pending.0.load(Ordering::Acquire));
    let err = run_journaled_group(&session, &step, &pending, group(), false, &cancel)
        .await
        .unwrap_err();
    assert!(
        matches!(err.details(), CodexErrorDetails::Fatal(message) if message.contains("unresolved tool group"))
    );
}

#[tokio::test]
async fn invalid_call_arguments_are_refused_instead_of_ending_the_turn() {
    let (session, turn) = make_session_and_context().await;
    let session = Arc::new(session);
    let step = StepContext::for_test(Arc::new(turn));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let items = [r#"{"cmd":"tr"#, "[]", r#"{"cmd":"true"}"#]
        .into_iter()
        .enumerate()
        .map(|(index, arguments)| {
            let item: ResponseItem = serde_json::from_value(serde_json::json!({
                "type":"function_call", "name":"exec_command",
                "call_id": format!("call-{index}"), "arguments": arguments
            }))
            .unwrap();
            let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
            let ctx = HandleOutputCtx {
                sess: Arc::clone(&session),
                step_context: Arc::clone(&step),
                turn_store: Arc::new(ExtensionData::new(step.turn.sub_id.clone())),
                tool_runtime: ToolCallRuntime::new(
                    Arc::clone(&session),
                    Arc::clone(&step),
                    Default::default(),
                ),
                cancellation_token: cancel.child_token(),
            };
            (ctx, DeferredItem::Call(item, call))
        })
        .collect::<Vec<_>>();
    // Journaling the group used to fail first and end the turn as fatal.
    let (entries, refusals) = admit_group(&session, &step, &pending, &items).unwrap();
    assert_eq!(entries.len(), 3);
    let refusals = refusals.expect("an invalid call refuses the whole group");
    assert_eq!(refusals.len(), 3);
    assert!(
        refusals
            .iter()
            .all(|reason| reason.contains("Correct the invalid call and resend.")),
        "{refusals:?}"
    );
    assert!(pending.0.load(Ordering::Acquire));
}

#[tokio::test]
async fn a_single_refused_call_is_marked_as_one_that_did_nothing() {
    let (mut session, turn) = make_session_and_context().await;
    crate::session::tests::attach_thread_persistence(&mut session).await;
    let session = Arc::new(session);
    let step = StepContext::for_test(Arc::new(turn));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let item: ResponseItem = serde_json::from_value(serde_json::json!({
        "type":"function_call", "name":"exec_command", "call_id":"a", "arguments":"[]"
    }))
    .unwrap();
    let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
    let ctx = HandleOutputCtx {
        sess: Arc::clone(&session),
        step_context: Arc::clone(&step),
        turn_store: Arc::new(ExtensionData::new(step.turn.sub_id.clone())),
        tool_runtime: ToolCallRuntime::new(
            Arc::clone(&session),
            Arc::clone(&step),
            Default::default(),
        ),
        cancellation_token: cancel.child_token(),
    };
    let items = vec![(ctx, DeferredItem::Call(item, call))];
    run_journaled_group(&session, &step, &pending, items, false, &cancel)
        .await
        .unwrap();
    let history = session.clone_history().await;
    // As a resumed thread reads it.
    let items: Vec<codex_history::ResponseItemEnvelope> = history
        .annotated_items()
        .iter()
        .map(|own| codex_history::ResponseItemEnvelope {
            item: own.item.clone(),
            metadata: serde_json::from_value(serde_json::to_value(&own.metadata).unwrap()).unwrap(),
        })
        .collect();
    let group = codex_history::ToolJournalEntry::latest_group(&items).unwrap();
    assert_eq!(group.len(), 2);
    assert!(crate::checkpoint::step_did_nothing(&items, &group));
}

#[tokio::test]
async fn missing_or_duplicate_call_ids_end_the_step_as_a_malformed_response() {
    for ids in [["call-a", "call-a"], ["", "call-b"], [" ", "call-b"]] {
        let (session, turn) = make_session_and_context().await;
        let session = Arc::new(session);
        let step = StepContext::for_test(Arc::new(turn));
        let pending = PendingToolGroup::default();
        let cancel = CancellationToken::new();
        let ctx = || HandleOutputCtx {
            sess: Arc::clone(&session),
            step_context: Arc::clone(&step),
            turn_store: Arc::new(ExtensionData::new(step.turn.sub_id.clone())),
            tool_runtime: ToolCallRuntime::new(
                Arc::clone(&session),
                Arc::clone(&step),
                Default::default(),
            ),
            cancellation_token: cancel.child_token(),
        };
        let text: ResponseItem = serde_json::from_value(serde_json::json!({
            "type":"message", "role":"assistant",
            "content":[{"type":"output_text", "text":"checking"}]
        }))
        .unwrap();
        let mut items = vec![(ctx(), DeferredItem::Other(text, None))];
        for id in ids {
            let item: ResponseItem = serde_json::from_value(serde_json::json!({
                "type":"function_call", "name":"exec_command",
                "call_id": id, "arguments": r#"{"cmd":"touch ran"}"#
            }))
            .unwrap();
            let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
            items.push((ctx(), DeferredItem::Call(item, call)));
        }

        let err = run_journaled_group(&session, &step, &pending, items, false, &cancel)
            .await
            .unwrap_err();
        // A provider defect, as on the Chat path. Never a local fatal error,
        // and never retried, since the response was already billed.
        assert!(
            matches!(
                err.details(),
                CodexErrorDetails::ResponseIncomplete(incomplete)
                    if incomplete.reason.contains("missing or duplicate call ID")
                        && incomplete.token_usage.is_none()
            ),
            "{ids:?}: {err:?}"
        );
        assert!(crate::responses_retry::is_terminal_sampling_outcome(&err));
        // Nothing was journaled or run, so the thread can take a new group.
        assert!(!pending.0.load(Ordering::Acquire), "{ids:?}");
        let history = session.clone_history().await;
        // The text is kept. Neither call reaches history.
        let recorded = history.raw_items().collect::<Vec<_>>();
        assert!(
            matches!(recorded.as_slice(), [ResponseItem::Message { role, .. }] if role == "assistant"),
            "{ids:?}: {recorded:?}"
        );
        assert!(history.annotated_items().iter().all(|envelope| {
            envelope
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.tool_journal.as_ref())
                .is_none()
        }));
    }
}

#[tokio::test]
async fn failed_input_save_keeps_its_sibling_and_fails_before_sampling() {
    let (session, turn_context) = make_session_and_context().await;
    // A recording is saved only with its transcript, and this host returns none.
    session
        .services
        .thread_extension_data
        .insert(AudioTranscriptProvider::with_transcriber(|_| {
            let transcribe: AudioTranscriber = Box::new(|_, _| Box::pin(std::future::ready(())));
            Box::pin(std::future::ready(Some(transcribe)))
        }));
    let failed_id = uuid::Uuid::now_v7();
    let sibling_id = uuid::Uuid::now_v7();
    let input = |content, id| TurnInput::UserInput {
        content: vec![content],
        client_id: None,
        metadata: UserInputMetadata {
            response_item_uuid: Some(id),
            ..Default::default()
        },
    };
    let recording = ResolvedUserInput::Audio {
        audio: Arc::new(AudioReference::Inline {
            audio_url: "data:audio/wav;base64,\
                UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA=="
                .to_string(),
        }),
    };
    let session = Arc::new(session);
    let error = run_turn(
        Arc::clone(&session),
        Arc::new(turn_context),
        vec![
            input(recording, failed_id),
            input(
                ResolvedUserInput::text("typed sibling".to_string()),
                sibling_id,
            ),
        ],
        &mut McpStartupRequirements::default(),
        /*prewarmed_client_session*/ None,
        CancellationToken::new(),
    )
    .await
    .expect_err("a turn with an unsaved input must fail before sampling");
    assert!(
        matches!(error.details(), CodexErrorDetails::Io(error) if error.to_string().contains("incomplete batch")),
        "{error:?}"
    );

    let sibling = ResponseItemId::for_admitted_user_input(sibling_id);
    let failed = ResponseItemId::for_admitted_user_input(failed_id);
    let history = session.clone_history().await;
    let recorded: Vec<_> = history
        .raw_items()
        .filter_map(ResponseItem::id)
        .filter(|id| *id == &sibling || *id == &failed)
        .collect();
    assert_eq!(recorded, vec![&sibling]);
}

#[tokio::test]
async fn agent_mail_clears_native_realtime_origin() {
    use codex_protocol::AgentPath;
    use codex_protocol::protocol::InterAgentCommunication;

    let (session, turn) = make_session_and_context().await;
    InputOrigin::Accepted(NativeRealtimeOrigin::Voice {
        media_call_id: "rtc_a".to_owned(),
    })
    .record(&turn);
    let mail = InterAgentCommunication::new(
        AgentPath::root().join("worker").unwrap(),
        AgentPath::root(),
        Vec::new(),
        "Follow up tomorrow.".to_owned(),
        /*trigger_turn*/ false,
    );
    session
        .record_inter_agent_communication(&turn, turn.model_info(), mail)
        .await;
    assert_eq!(
        InputOrigin::for_tools(&turn),
        NativeRealtimeOrigin::Ambiguous,
    );
}

#[tokio::test]
async fn realtime_handoff_cannot_confirm_mixed_or_unknown_early_speech() {
    for conflicting in [Some("rtc_b"), None] {
        let (_, turn) = make_session_and_context().await;
        InputOrigin::transcript(Some("rtc_a")).record(&turn);
        InputOrigin::transcript(conflicting).record(&turn);
        InputOrigin::Accepted(NativeRealtimeOrigin::Voice {
            media_call_id: "rtc_a".to_owned(),
        })
        .record(&turn);
        assert_eq!(
            InputOrigin::for_tools(&turn),
            NativeRealtimeOrigin::Ambiguous
        );
    }
}

struct RewriteAgentMessageContributor;

impl TurnItemContributor for RewriteAgentMessageContributor {
    fn contribute<'a>(
        &'a self,
        _thread_store: &'a ExtensionData,
        _turn_store: &'a ExtensionData,
        item: &'a mut TurnItem,
    ) -> codex_extension_api::ExtensionFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if let TurnItem::AgentMessage(agent_message) = item {
                agent_message.phase = Some(codex_protocol::models::MessagePhase::Commentary);
                agent_message.content = vec![AgentMessageContent::Text {
                    text: "plan contributed assistant text".to_string(),
                }];
            }
            Ok(())
        })
    }
}

fn assistant_output_text(text: &str) -> ResponseItem {
    ResponseItem::Message {
        status: None,
        encrypted_content: None,
        id: Some(ResponseItemId::with_suffix("msg", "1")),
        role: "assistant".to_string(),
        content: vec![ContentItem::OutputText {
            annotations: None,
            logprobs: None,
            text: text.to_string(),
        }],
        phase: None,
        internal_chat_message_metadata_passthrough: None,
    }
}

#[test]
fn post_sampling_token_estimate_is_disabled_by_always_on_sinks() {
    let feedback = codex_feedback::CodexFeedback::new();
    let subscriber = tracing_subscriber::registry()
        .with(feedback.logger_layer())
        .with(tracing_subscriber::fmt::layer().with_filter(codex_state::log_db::default_filter()));

    static METADATA: tracing::Metadata<'static> = tracing::metadata! {
        name: "post sampling token estimate filter probe",
        target: POST_SAMPLING_TOKEN_ESTIMATE_TARGET,
        level: tracing::Level::TRACE,
        fields: &["turn_id", "estimated_token_count", "message"],
        callsite: &CALLSITE,
        kind: tracing::metadata::Kind::EVENT.hint(),
    };
    static CALLSITE: tracing::callsite::DefaultCallsite =
        tracing::callsite::DefaultCallsite::new(&METADATA);

    assert!(tracing::Subscriber::register_callsite(&subscriber, &METADATA).is_never());
}

#[tokio::test]
async fn plan_mode_uses_contributed_turn_item_for_last_agent_message() {
    let (mut session, turn_context) = crate::session::tests::make_session_and_context().await;
    let mut builder = codex_extension_api::ExtensionRegistryBuilder::new();
    builder.turn_item_contributor(Arc::new(RewriteAgentMessageContributor));
    session.services.extensions = Arc::new(builder.build());
    let turn_store = ExtensionData::new(turn_context.sub_id.clone());
    let mut state = PlanModeStreamState::new(/*unfinished_plan_id*/ None);
    let mut last_agent_message = AssistantMessages::default();
    let item = assistant_output_text("original assistant text");

    let step_context = StepContext::for_test(Arc::new(turn_context));
    let handled = handle_assistant_item_done_in_plan_mode(
        &session,
        &step_context,
        &turn_store,
        &item,
        &mut state,
        /*previously_active_item*/ None,
        &mut last_agent_message,
        /*moderation*/ None,
    )
    .await;

    assert!(handled);
    assert_eq!(
        last_agent_message.trailing_commentary.as_deref(),
        Some("plan contributed assistant text")
    );
    assert_eq!(last_agent_message.final_answer, None);
}

/// A model retry can reuse an unfinished plan. A later completion must use its own ID.
#[tokio::test]
async fn plan_attempts_only_reuse_unfinished_item_ids() {
    let (session, turn, events) = crate::session::tests::make_session_and_context_with_rx().await;
    let mut first = PlanModeStreamState::new(/*unfinished_plan_id*/ None).plan_item_state;
    let first_id = first.item_id.clone();
    first.start(&session, &turn).await;
    first.push_delta(&session, &turn, "Partial").await;

    let mut retry = PlanModeStreamState::new(first.unfinished_id()).plan_item_state;
    retry.start(&session, &turn).await;
    retry.push_delta(&session, &turn, "Plan A").await;
    retry
        .complete_with_text(&session, &turn, "Plan A".into())
        .await;
    retry
        .complete_with_text(&session, &turn, "Repeated A".into())
        .await;

    let mut next = PlanModeStreamState::new(retry.unfinished_id()).plan_item_state;
    next.start(&session, &turn).await;
    next.push_delta(&session, &turn, "Plan B").await;
    next.complete_with_text(&session, &turn, "Plan B".into())
        .await;

    let mut observed = Vec::new();
    while let Ok(event) = events.try_recv() {
        match event.msg {
            EventMsg::ItemStarted(ItemStartedEvent {
                item: TurnItem::Plan(plan),
                ..
            }) => {
                observed.push(("start", plan.id, plan.text));
            }
            EventMsg::PlanDelta(event) => observed.push(("delta", event.item_id, event.delta)),
            EventMsg::ItemCompleted(ItemCompletedEvent {
                item: TurnItem::Plan(plan),
                ..
            }) => {
                observed.push(("complete", plan.id, plan.text));
            }
            _ => {}
        }
    }
    let next_id = next.item_id;
    assert_eq!(Uuid::parse_str(&first_id).unwrap().get_version_num(), 7);
    assert_ne!(first_id, next_id);
    assert_eq!(
        observed,
        vec![
            ("start", first_id.clone(), String::new()),
            ("delta", first_id.clone(), "Partial".into()),
            ("start", first_id.clone(), String::new()),
            ("delta", first_id.clone(), "Plan A".into()),
            ("complete", first_id, "Plan A".into()),
            ("start", next_id.clone(), String::new()),
            ("delta", next_id.clone(), "Plan B".into()),
            ("complete", next_id, "Plan B".into()),
        ],
    );
}

#[test]
fn realtime_user_verification_notice_excludes_request_payload() {
    let event = EventMsg::ElicitationRequest(codex_protocol::approvals::ElicitationRequestEvent {
        turn_id: None,
        server_name: "private-server-name".to_string(),
        environment_id: None,
        id: codex_protocol::mcp::RequestId::String("private-request-id".to_string()),
        request: codex_protocol::approvals::ElicitationRequest::UserVerification {
            meta: None,
            title: "private-title".to_string(),
            description: "private-description".to_string(),
            challenge: "private-challenge".to_string(),
        },
    });
    assert_eq!(
        realtime_text_for_event(&event),
        Some(RealtimeEventText::Handoff(
            "<user_verification_notice>User verification is required. Please respond in the app.</user_verification_notice>".to_string(),
            None,
        )),
    );
}
