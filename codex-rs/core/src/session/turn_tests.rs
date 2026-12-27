use super::*;
use crate::context::AudioTranscriber;
use crate::context::AudioTranscriptProvider;
use crate::session::UserInputMetadata;
use crate::session::tests::make_session_and_context;
use codex_extension_api::ExtensionData;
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

/// Notes how many calls run at once. A `read` waits for another one to be running too.
struct Meeting {
    name: &'static str,
    running: Arc<std::sync::atomic::AtomicUsize>,
    pair: Arc<tokio::sync::Barrier>,
}

impl codex_tools::ToolExecutor for Meeting {
    fn tool_name(&self) -> codex_tools::ToolName {
        codex_tools::ToolName::plain(self.name)
    }

    fn spec(&self) -> codex_tools::ToolSpec {
        codex_tools::ToolSpec::Function(codex_tools::ResponsesApiTool {
            name: self.name.into(),
            description: String::new(),
            strict: false,
            defer_loading: None,
            parameters: codex_tools::JsonSchema::object(Default::default(), None, None),
            output_schema: None,
        })
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn handle<'a>(
        &'a self,
        call: codex_tools::ToolCall<'a>,
    ) -> codex_tools::ToolExecutorFuture<'a> {
        Box::pin(async move {
            let others = self.running.fetch_add(1, Ordering::AcqRel);
            if self.name == "read" {
                self.pair.wait().await;
                // The first of a pair ends last.
                if call.call_id.ends_with('1') {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } else {
                assert_eq!(others, 0, "{} ran beside another call", call.call_id);
                tokio::time::sleep(Duration::from_millis(20)).await;
                assert_eq!(self.running.load(Ordering::Acquire), 1, "{}", call.call_id);
            }
            self.running.fetch_sub(1, Ordering::AcqRel);
            let told = serde_json::json!(call.call_id.to_string());
            Ok(Box::new(codex_tools::JsonToolOutput::new(told))
                as Box<dyn codex_tools::ToolOutput>)
        })
    }
}

#[tokio::test]
async fn only_calls_that_change_nothing_run_side_by_side_and_results_keep_their_order() {
    let (mut session, turn) = make_session_and_context().await;
    crate::session::tests::attach_thread_persistence(&mut session).await;
    let session = Arc::new(session);
    let turn = Arc::new(turn);
    let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pair = Arc::new(tokio::sync::Barrier::new(2));
    let tools = ["read", "edit"].map(|name| {
        Arc::new(Meeting {
            name,
            running: Arc::clone(&running),
            pair: Arc::clone(&pair),
        }) as Arc<dyn codex_tools::ToolExecutor>
    });
    let step = StepContext::for_test(Arc::clone(&turn));
    let router = crate::tools::router::tests::test_tool_router(&step, Vec::new(), tools, &[]);
    let step = step.with_tool_router_for_test(Arc::new(router));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let runtime = ToolCallRuntime::new(Arc::clone(&session), Arc::clone(&step), Default::default());
    let calls = [
        ("read", "a1"),
        ("read", "a2"),
        ("edit", "b"),
        ("edit", "c"),
        ("read", "d1"),
        ("read", "d2"),
    ];
    let items = calls
        .iter()
        .map(|(name, id)| {
            let item: ResponseItem = serde_json::from_value(serde_json::json!({
                "type":"function_call", "name":name, "call_id":id, "arguments":"{}"
            }))
            .unwrap();
            let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
            let ctx = HandleOutputCtx {
                sess: Arc::clone(&session),
                step_context: Arc::clone(&step),
                turn_store: Arc::new(ExtensionData::new(step.turn.sub_id.clone())),
                tool_runtime: runtime.clone(),
                cancellation_token: cancel.child_token(),
            };
            (ctx, DeferredItem::Call(item, call))
        })
        .collect();
    let group = run_journaled_group(&session, &step, &pending, items, false, &cancel);
    tokio::time::timeout(Duration::from_secs(20), group)
        .await
        .expect("each read has another one beside it")
        .unwrap();
    let history = session.clone_history().await;
    let answered = history
        .raw_items()
        .filter_map(|item| match item {
            ResponseItem::FunctionCallOutput {
                call_id: Some(id),
                output,
                ..
            } => {
                assert!(output.to_string().contains(id), "{output:?}");
                Some(id.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(answered, calls.map(|(_, id)| id.to_owned()));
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

/// Answers the same each time, however often it runs.
struct Same(Arc<std::sync::atomic::AtomicUsize>, &'static str);

impl codex_tools::ToolExecutor for Same {
    fn tool_name(&self) -> codex_tools::ToolName {
        codex_tools::ToolName::plain(self.1)
    }

    fn spec(&self) -> codex_tools::ToolSpec {
        codex_tools::ToolSpec::Function(codex_tools::ResponsesApiTool {
            name: self.1.into(),
            description: String::new(),
            strict: false,
            defer_loading: None,
            parameters: codex_tools::JsonSchema::object(Default::default(), None, None),
            output_schema: None,
        })
    }

    fn check_arguments(
        &self,
        payload: &codex_tools::ToolPayload,
    ) -> Result<(), codex_tools::FunctionCallError> {
        match payload {
            codex_tools::ToolPayload::Function { arguments } if arguments.contains("wrong") => Err(
                codex_tools::FunctionCallError::RespondToModel("wrong arguments".into()),
            ),
            _ => Ok(()),
        }
    }

    fn handle<'a>(&'a self, _: codex_tools::ToolCall<'a>) -> codex_tools::ToolExecutorFuture<'a> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(codex_tools::JsonToolOutput::new("same".into()))
                as Box<dyn codex_tools::ToolOutput>)
        })
    }
}

/// Makes a call of `tool` in a step of its own, `times` times. What each came back with, and
/// whether the turn ended.
async fn repeated(
    tool: &'static str,
    arguments: &str,
    times: usize,
) -> (Vec<String>, Option<String>, usize) {
    stepped(tool, &vec![Some(arguments); times]).await
}

/// The same with the arguments of each step's call. `None` is an answer without a call.
async fn stepped(
    tool: &'static str,
    steps: &[Option<&str>],
) -> (Vec<String>, Option<String>, usize) {
    let (mut session, turn) = make_session_and_context().await;
    crate::session::tests::attach_thread_persistence(&mut session).await;
    let session = Arc::new(session);
    let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let own = Arc::new(Same(Arc::clone(&ran), tool)) as Arc<dyn codex_tools::ToolExecutor>;
    let step = StepContext::for_test(Arc::new(turn));
    let router = crate::tools::router::tests::test_tool_router(&step, Vec::new(), [own], &[]);
    let step = step.with_tool_router_for_test(Arc::new(router));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let mut ended = None;
    for (index, arguments) in steps.iter().enumerate() {
        let Some(arguments) = arguments else {
            let guard = repeat_guard_of(&step.turn);
            guard.lock().unwrap().went_on();
            continue;
        };
        let item: ResponseItem = serde_json::from_value(serde_json::json!({
            "type":"function_call", "name":tool, "call_id":format!("call-{index}"), "arguments":arguments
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
        if let Err(err) =
            run_journaled_group(&session, &step, &pending, items, false, &cancel).await
        {
            ended = Some(err.to_string());
            break;
        }
    }
    assert!(!pending.0.load(Ordering::Acquire));
    let history = session.clone_history().await;
    codex_history::ToolJournalEntry::latest_group(history.annotated_items()).unwrap();
    let answers = history.raw_items().filter_map(|item| match item {
        ResponseItem::FunctionCallOutput { output, .. } => Some(output.to_string()),
        _ => None,
    });
    (answers.collect(), ended, ran.load(Ordering::Acquire))
}

#[tokio::test]
async fn a_model_that_repeats_itself_is_warned_then_refused_then_stopped() {
    let (answers, ended, ran) = repeated("edit", "{}", 20).await;
    let told = answers.iter().map(|answer| {
        match (
            answer.contains("Do not repeat it"),
            answer.starts_with("not run"),
        ) {
            (false, false) => '.',
            (true, _) => 'w',
            (_, true) => 'r',
        }
    });
    assert_eq!(told.collect::<String>(), "..wwwrrr");
    assert_eq!(ran, 5);
    assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED));

    // Waiting for a command takes as long as it takes.
    let (answers, ended, ran) = repeated("wait_command", "{}", 20).await;
    assert_eq!((answers.len(), ended, ran), (20, None, 20));

    // A wrong call waits for nothing, whichever tool it names. It never runs.
    for tool in ["edit", "wait_command"] {
        let (answers, ended, ran) = repeated(tool, r#"{"wrong":1}"#, 20).await;
        assert_eq!((answers.len(), ran), (8, 0), "{tool}");
        assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED), "{tool}");
    }
}

/// Each wrong call is another one, so the guard against repetitions does not see a loop.
#[tokio::test]
async fn a_model_that_makes_a_different_wrong_call_each_step_is_stopped() {
    let wrong: Vec<_> = (0..20).map(|n| format!(r#"{{"wrong":{n}}}"#)).collect();
    let wrong: Vec<_> = wrong.iter().map(|own| Some(own.as_str())).collect();
    let (answers, ended, ran) = stepped("edit", &wrong).await;
    assert_eq!((answers.len(), ran), (8, 0));
    assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED_WRONG));
    assert!(answers.iter().all(|own| own.contains("wrong arguments")));

    // A call that runs, or an answer without a call, starts the count again.
    for (between, runs) in [(Some("{}"), 1), (None, 0)] {
        let steps = [&wrong[..7], &[between], &wrong[7..14]].concat();
        let (answers, ended, ran) = stepped("edit", &steps).await;
        assert_eq!((answers.len(), ended, ran), (14 + runs, None, runs));
        let steps = [&steps[..], &wrong[14..]].concat();
        let (answers, ended, ran) = stepped("edit", &steps).await;
        assert_eq!((answers.len(), ran), (15 + runs, runs));
        assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED_WRONG));
    }
}

/// Only until the disk has room again: the calls that could not be saved never ran.
#[tokio::test]
async fn calls_that_could_not_be_saved_are_not_run_and_do_not_block_the_session() {
    let (mut session, turn) = make_session_and_context().await;
    let (sender, events) = async_channel::unbounded();
    session.tx_event = sender;
    let rollout = crate::session::tests::open_thread_persistence(&mut session).await;
    let session = Arc::new(session);
    // Another call seems to be running, so an `edit` that runs panics.
    let edit = Arc::new(Meeting {
        name: "edit",
        running: Arc::new(std::sync::atomic::AtomicUsize::new(1)),
        pair: Arc::new(tokio::sync::Barrier::new(2)),
    }) as Arc<dyn codex_tools::ToolExecutor>;
    let step = StepContext::for_test(Arc::new(turn));
    let router = crate::tools::router::tests::test_tool_router(&step, Vec::new(), [edit], &[]);
    let step = step.with_tool_router_for_test(Arc::new(router));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let group = |ids: [&str; 2]| {
        ids.map(|id| {
            let item: ResponseItem = serde_json::from_value(serde_json::json!({
                "type":"function_call", "name":"edit", "call_id":id, "arguments":"{}"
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
        .into_iter()
        .collect::<Vec<_>>()
    };
    let warnings = || {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event.msg {
                EventMsg::Warning(warning) => Some(warning.message),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // A file where the folder of the session belongs: nothing can be written.
    let folder = rollout.parent().unwrap();
    std::fs::create_dir_all(folder.parent().unwrap()).unwrap();
    std::fs::write(folder, "").unwrap();
    warnings();
    for ids in [["a", "b"], ["c", "d"]] {
        let err = run_journaled_group(&session, &step, &pending, group(ids), false, &cancel)
            .await
            .unwrap_err();
        assert!(
            matches!(err.details(), CodexErrorDetails::Fatal(message)
                if message.contains("tool journal write failed")),
            "{err:?}"
        );
        assert!(!pending.0.load(Ordering::Acquire));
    }
    let told = warnings();
    assert!(
        matches!(&told[..], [warning] if warning.contains("This session cannot be saved")),
        "{told:?}"
    );

    std::fs::remove_file(folder).unwrap();
    session.flush_rollout().await.unwrap();
    assert_eq!(
        warnings(),
        ["This session is saved again, with nothing missing."]
    );

    // What is on disk is what a resume accepts: every call has its answer.
    let (items, _, damaged) = codex_rollout::RolloutRecorder::load_rollout_items(&rollout)
        .await
        .unwrap();
    assert_eq!(damaged, 0);
    let mut scan = codex_history::ToolJournalScan::default();
    let mut answers = Vec::new();
    for item in &items {
        scan.observe(item).unwrap();
        if let codex_history::RolloutItem::ResponseItem(envelope) = item
            && let ResponseItem::FunctionCallOutput {
                call_id: Some(id),
                output,
                ..
            } = &envelope.item
        {
            assert!(output.to_string().contains(NOT_SAVED), "{output:?}");
            assert!(envelope.metadata.as_ref().is_some_and(|m| m.not_run));
            answers.push(id.clone());
        }
    }
    scan.finish().unwrap();
    assert_eq!(answers, ["a", "b", "c", "d"]);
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
