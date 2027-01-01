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

/// A tool for the guard against loops. `count` answers with a number that goes up, and every
/// other one the same each time. `look` takes a while, so that a later call ends before it.
/// Arguments with `bad` are rejected.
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

    fn handle<'a>(
        &'a self,
        call: codex_tools::ToolCall<'a>,
    ) -> codex_tools::ToolExecutorFuture<'a> {
        Box::pin(async move {
            if call.function_arguments()?.contains("bad") {
                return Err(FunctionCallError::RespondToModel("rejected".into()));
            }
            let ran = self.0.fetch_add(1, Ordering::AcqRel);
            if self.1 == "look" {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
            let answer = match self.1 {
                "count" => format!("count {ran}"),
                tool => format!("{tool} same"),
            };
            Ok(Box::new(codex_tools::JsonToolOutput::new(answer.into()))
                as Box<dyn codex_tools::ToolOutput>)
        })
    }
}

/// Runs `steps`, each the calls of one answer of the model by tool and arguments, with
/// `skel_repeat_guard` as `guarded` says. `journal` is whether the session is saved, so that
/// the calls of a step run as a group. Without one each call starts as it arrives. What each
/// call came back with, whether the turn ended, and how many calls ran. A step without a call is
/// an answer.
async fn stepped(
    journal: bool,
    guarded: bool,
    steps: &[&[(&'static str, &str)]],
) -> (Vec<String>, Option<String>, usize) {
    // The inherited tests run without the guard, as they run without Skel's tools.
    let (mut session, turn, _events) =
        crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
            codex_login::CodexAuth::from_api_key("Test API Key"),
            Vec::new(),
            move |config| {
                let features = &mut config.features;
                features
                    .set_enabled(Feature::SkelRepeatGuard, guarded)
                    .unwrap();
            },
        )
        .await;
    if journal {
        let session = Arc::get_mut(&mut session).unwrap();
        crate::session::tests::attach_thread_persistence(session).await;
    }
    let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let tools = [
        "edit",
        "look",
        "count",
        "wait_command",
        "checkpoint",
        "apply_patch",
    ]
    .map(|tool| Arc::new(Same(Arc::clone(&ran), tool)) as Arc<dyn codex_tools::ToolExecutor>);
    let step = StepContext::for_test(turn);
    let router = crate::tools::router::tests::test_tool_router(&step, Vec::new(), tools, &[]);
    let step = step.with_tool_router_for_test(Arc::new(router));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let mut ended = None;
    for (index, calls) in steps.iter().enumerate() {
        if calls.is_empty() {
            TurnGuard::of(&step.turn).went_on();
            continue;
        }
        let calls = calls.iter().enumerate().map(|(nth, (tool, arguments))| {
            let item: ResponseItem = serde_json::from_value(serde_json::json!({
                "type":"function_call", "name":tool, "call_id":format!("call-{index}-{nth}"),
                "arguments":arguments
            }))
            .unwrap();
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
            (ctx, item)
        });
        let stopped = if journal {
            let items = calls
                .map(|(ctx, item)| {
                    let call = step.tool_router.build_tool_call(&item).unwrap().unwrap();
                    (ctx, DeferredItem::Call(item, call))
                })
                .collect();
            run_journaled_group(&session, &step, &pending, items, false, &cancel)
                .await
                .err()
                .map(|err| err.to_string())
        } else {
            // As the turn does it: each call starts when its item is complete, and the
            // answers are recorded once the model's answer has ended.
            let mut in_flight = FuturesOrdered::new();
            for (mut ctx, item) in calls {
                let output = handle_output_item_done(&mut ctx, item, None, None)
                    .await
                    .unwrap();
                let (watched, tool) = (output.watched, output.tool_future.unwrap());
                in_flight.push_back(async move { (watched, tool.await) });
            }
            let results = in_flight.len();
            drain_in_flight(
                &mut in_flight,
                results,
                Arc::clone(&session),
                &step,
                &cancel,
            )
            .await
            .then(|| repeat_guard::STOPPED.to_owned())
        };
        if stopped.is_some() {
            ended = stopped;
            break;
        }
    }
    assert!(!pending.0.load(Ordering::Acquire));
    let history = session.clone_history().await;
    if journal {
        codex_history::ToolJournalEntry::latest_group(history.annotated_items()).unwrap();
    }
    let answers = history.raw_items().filter_map(|item| match item {
        ResponseItem::FunctionCallOutput { output, .. } => Some(output.to_string()),
        _ => None,
    });
    (answers.collect(), ended, ran.load(Ordering::Acquire))
}

/// Makes a call of `tool` in a step of its own, `times` times.
async fn repeated(
    tool: &'static str,
    times: usize,
    journal: bool,
    guarded: bool,
) -> (Vec<String>, Option<String>, usize) {
    stepped(journal, guarded, &vec![&[(tool, "{}")][..]; times]).await
}

/// What the guard did with each call: nothing, `w`arned or `r`efused.
fn told(answers: &[String]) -> String {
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
    told.collect()
}

/// With a journal, as a saved session has it, and without one, as `--ephemeral` runs.
#[tokio::test]
async fn a_model_that_repeats_itself_is_warned_then_refused_then_stopped() {
    for journal in [true, false] {
        let (answers, ended, ran) = repeated("edit", 20, journal, true).await;
        assert_eq!(told(&answers), "..wwwrrr", "{journal}");
        assert_eq!(ran, 5, "{journal}");
        assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED), "{journal}");

        // Waiting for a command takes as long as it takes.
        let (answers, ended, ran) = repeated("wait_command", 20, journal, true).await;
        assert_eq!((answers.len(), ended, ran), (20, None, 20), "{journal}");

        // Another result each time is no loop.
        let (answers, ended, ran) = repeated("count", 20, journal, true).await;
        assert_eq!((told(&answers), ended, ran), (".".repeat(20), None, 20));
    }
}

/// A call that failed before it waited is no wait, whatever its name or its command.
#[tokio::test]
async fn a_wait_that_fails_again_and_again_is_a_loop() {
    // The real tool, which does not take these arguments.
    let rejected = r#"{"cmd":"sleep 0","yield_time_ms":"bad"}"#;
    for journal in [true, false] {
        for call in [("wait_command", r#"{"bad":1}"#), ("exec_command", rejected)] {
            let (answers, ended, ran) = stepped(journal, true, &[&[call][..]; 20]).await;
            assert_eq!(told(&answers), "..wwwrrr", "{journal} {call:?}");
            assert_eq!((ran, ended.as_deref()), (0, Some(repeat_guard::STOPPED)));
        }
    }
}

/// A poll with its wait in a call of its own, in the same step or in another one.
#[tokio::test]
async fn polling_with_a_separate_wait_is_no_loop() {
    let poll = ("edit", "{}");
    let wait = ("wait_command", "{}");
    let failed = ("wait_command", r#"{"bad":1}"#);
    for journal in [true, false] {
        let apart: [&[(&str, &str)]; 2] = [&[poll], &[wait]];
        let together: [&[(&str, &str)]; 2] = [&[poll, wait], &[poll, wait]];
        for steps in [apart, together] {
            let steps = steps.repeat(10);
            let calls: usize = steps.iter().map(|step| step.len()).sum();
            let (answers, ended, ran) = stepped(journal, true, &steps).await;
            assert_eq!((told(&answers), ended), (".".repeat(calls), None));
            assert_eq!(ran, calls, "{journal}");
        }
        // A wait that failed did not wait, so it is part of the loop.
        let steps: [&[(&str, &str)]; 2] = [&[poll], &[failed]];
        let (answers, ended, ran) = stepped(journal, true, &steps.repeat(10)).await;
        assert_eq!(told(&answers), ".....wwwwwrrr", "{journal}");
        assert_eq!((ran, ended.as_deref()), (5, Some(repeat_guard::STOPPED)));
    }
}

#[tokio::test]
async fn skel_repeat_guard_turns_the_guard_off() {
    for journal in [true, false] {
        let (answers, ended, ran) = repeated("edit", 20, journal, false).await;
        assert_eq!(told(&answers), ".".repeat(20), "{journal}");
        assert_eq!((ended, ran), (None, 20), "{journal}");
    }
}

/// Without a journal the calls of one answer run at the same time. Each answer still goes with
/// its own call, in the order of the calls.
#[tokio::test]
async fn calls_that_run_at_the_same_time_keep_their_answers_and_their_order() {
    // `look` ends after the `edit` that was called after it.
    let round: &[(&str, &str)] = &[("look", "{}"), ("edit", "{}")];
    let (answers, ended, ran) = stepped(false, true, &[round; 9]).await;
    // The third round is the first to repeat: the warning is on the answer that completes it.
    assert_eq!(told(&answers), ".....wwwwwrrrrrr");
    for (index, answer) in answers[..10].iter().enumerate() {
        let tool = ["look same", "edit same"][index % 2];
        assert!(answer.contains(tool), "{index}: {answer}");
    }
    assert_eq!(ran, 10);
    assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED));

    // A call that says something else each time breaks the round, wherever it stands.
    let round: &[(&str, &str)] = &[("count", "{}"), ("edit", "{}")];
    let (answers, ended, ran) = stepped(false, true, &[round; 9]).await;
    assert_eq!((told(&answers), ended, ran), (".".repeat(18), None, 18));

    // The same call several times in one answer: those that have started run, since none
    // of them has its answer yet. The next answer of the model is refused as a whole.
    let thrice: &[(&str, &str)] = &[("edit", "{}"); 3];
    let (answers, ended, ran) = stepped(false, true, &[thrice; 9]).await;
    assert_eq!(told(&answers), "..wwwwrrrrrrrrr");
    assert_eq!((ran, ended.as_deref()), (6, Some(repeat_guard::STOPPED)));
    // With a journal the calls run one after the other, so the sixth is the first refused.
    let (answers, ended, ran) = stepped(true, true, &[thrice; 9]).await;
    assert_eq!(told(&answers), "..wwwrrrrrrrrrr");
    assert_eq!((ran, ended.as_deref()), (5, Some(repeat_guard::STOPPED)));

    // A call that the check of its step turned down waits for nothing, whichever tool it names.
    // It never runs.
    for tool in ["edit", "wait_command", "checkpoint"] {
        let wrong: &[(&str, &str)] = &[(tool, r#"{"wrong":1}"#)];
        let (answers, ended, ran) = stepped(true, true, &[wrong; 20]).await;
        assert_eq!((told(&answers).as_str(), ran), ("..wwwrrr", 0), "{tool}");
        assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED), "{tool}");
    }
}

/// Each wrong call is another one, so the guard against repetitions does not see a loop.
#[tokio::test]
async fn a_model_that_makes_a_different_wrong_call_each_step_is_stopped() {
    let wrong: Vec<_> = (0..20).map(|n| format!(r#"{{"wrong":{n}}}"#)).collect();
    let wrong: Vec<_> = wrong.iter().map(|own| [("edit", own.as_str())]).collect();
    let wrong: Vec<&[_]> = wrong.iter().map(|own| &own[..]).collect();
    let (answers, ended, ran) = stepped(true, true, &wrong).await;
    assert_eq!((answers.len(), ran), (8, 0));
    assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED_WRONG));
    assert!(answers.iter().all(|own| own.contains("wrong arguments")));

    // A call that runs, or an answer without a call, starts the count again.
    let call: &[(&str, &str)] = &[("edit", "{}")];
    for (between, runs) in [(call, 1), (&[][..], 0)] {
        let steps = [&wrong[..7], &[between], &wrong[7..14]].concat();
        let (answers, ended, ran) = stepped(true, true, &steps).await;
        assert_eq!((answers.len(), ended, ran), (14 + runs, None, runs));
        let steps = [&steps[..], &wrong[14..]].concat();
        let (answers, ended, ran) = stepped(true, true, &steps).await;
        assert_eq!((answers.len(), ran), (15 + runs, runs));
        assert_eq!(ended.as_deref(), Some(repeat_guard::STOPPED_WRONG));
    }

    // `skel_repeat_guard = false` turns this off too.
    let (answers, ended, ran) = stepped(true, false, &wrong).await;
    assert_eq!((answers.len(), ended, ran), (20, None, 0));
}

/// A check after a patch is for the patched files. Without them it is not run, and the model is told.
#[tokio::test]
async fn what_follows_a_failed_patch_in_the_same_answer_is_not_run() {
    let (patch, bad) = (("apply_patch", "{}"), ("apply_patch", r#"{"bad":1}"#));
    let (edit, count) = (("edit", "{}"), ("count", "{}"));
    let (failed, skipped) = ("rejected", AFTER_FAILED_PATCH);
    /// The calls of an answer, and what becomes of each.
    type Step<'a> = (&'a [(&'static str, &'static str)], &'a [&'static str]);
    let steps: [Step; 5] = [
        (&[patch, count], &["apply_patch same", "count 1"]),
        (&[bad, count, edit], &[failed, skipped, skipped]),
        (&[edit, bad, count], &["edit same", failed, skipped]),
        // The next answer of the model is another matter, and so is a call of any other tool.
        (&[("edit", r#"{"bad":1}"#), count], &[failed, "count 3"]),
        (&[bad, patch, count], &[failed, skipped, skipped]),
    ];
    let (calls, expected): (Vec<_>, Vec<_>) = steps.into_iter().unzip();
    let (answers, ended, ran) = stepped(true, true, &calls).await;
    let expected = expected.concat();
    assert_eq!(answers.len(), expected.len());
    for (answer, expected) in answers.iter().zip(expected) {
        assert!(answer.contains(expected), "{expected}: {answer}");
    }
    assert_eq!((ended, ran), (None, 4));
}

/// The same with the real tools, as a resumed session reads it.
#[tokio::test]
async fn a_check_does_not_run_on_files_that_its_patch_did_not_change() {
    let (mut session, turn, _events) =
        crate::session::tests::make_session_and_context_with_auth_and_config_and_rx(
            codex_login::CodexAuth::from_api_key("Test API Key"),
            Vec::new(),
            |config| config.declare_apply_patch = true,
        )
        .await;
    let own = Arc::get_mut(&mut session).unwrap();
    let rollout = crate::session::tests::open_thread_persistence(own).await;
    let folder = tempfile::tempdir().unwrap();
    let (file, mark) = (folder.path().join("a.txt"), folder.path().join("ran"));
    std::fs::write(&file, "one\n").unwrap();
    let step = StepContext::for_test(turn);
    let router = crate::tools::router::tests::test_tool_router(&step, Vec::new(), [], &[]);
    let step = step.with_tool_router_for_test(Arc::new(router));
    let pending = PendingToolGroup::default();
    let cancel = CancellationToken::new();
    let patch = format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n-two\n+three\n*** End Patch",
        file.display()
    );
    let check = serde_json::json!({"cmd": format!("touch {}", mark.display())}).to_string();
    let items = [
        serde_json::json!({
            "type":"custom_tool_call", "name":"apply_patch", "call_id":"patch", "input":patch
        }),
        serde_json::json!({
            "type":"function_call", "name":"exec_command", "call_id":"check", "arguments":check
        }),
    ]
    .map(|item| {
        let item: ResponseItem = serde_json::from_value(item).unwrap();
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
    .collect();
    run_journaled_group(&session, &step, &pending, items, false, &cancel)
        .await
        .unwrap();
    assert!(!mark.exists());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "one\n");

    session.flush_rollout().await.unwrap();
    let (items, _, _) = codex_rollout::RolloutRecorder::load_rollout_items(&rollout)
        .await
        .unwrap();
    let mut scan = codex_history::ToolJournalScan::default();
    let mut answers = Vec::new();
    for item in &items {
        scan.observe(item).unwrap();
        if let codex_history::RolloutItem::ResponseItem(envelope) = item
            && let ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } = &envelope.item
        {
            let not_run = envelope.metadata.as_ref().is_some_and(|own| own.not_run);
            answers.push((not_run, output.to_string()));
        }
    }
    // Every call has its answer, and only the check is marked as one that did nothing.
    scan.finish().unwrap();
    let [(false, patch), (true, check)] = &answers[..] else {
        panic!("{answers:?}");
    };
    assert!(patch.contains("Failed to find expected lines"), "{patch}");
    assert!(check.contains(AFTER_FAILED_PATCH), "{check}");
}

/// The model did nothing wrong with them, so only the patch counts.
#[tokio::test]
async fn calls_after_a_failed_patch_are_neither_repeated_nor_wrong() {
    // The same patch each time, with a check behind it, is the loop of that patch alone.
    let step: &[(&str, &str)] = &[("apply_patch", r#"{"bad":1}"#), ("count", "{}")];
    let (answers, ended, ran) = stepped(true, true, &[step; 20]).await;
    let (patches, checks): (Vec<_>, Vec<_>) = answers
        .chunks(2)
        .map(|own| (own[0].clone(), &own[1]))
        .unzip();
    assert_eq!(told(&patches), "..wwwrrr");
    assert!(checks.iter().all(|own| own.contains(AFTER_FAILED_PATCH)));
    assert_eq!((ended.as_deref(), ran), (Some(repeat_guard::STOPPED), 0));

    // Another patch each time is no loop, and no step without a call that ran.
    let bad: Vec<_> = (0..20).map(|n| format!(r#"{{"bad":{n}}}"#)).collect();
    let steps: Vec<_> = bad
        .iter()
        .map(|own| [("apply_patch", own.as_str()), ("edit", "{}")])
        .collect();
    let steps: Vec<&[_]> = steps.iter().map(|own| &own[..]).collect();
    let (answers, ended, ran) = stepped(true, true, &steps).await;
    assert_eq!((answers.len(), ended, ran), (40, None, 0));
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
