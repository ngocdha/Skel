use crate::context::UserGoalUpdate;
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use crate::Prompt;
use crate::client::ModelClientSession;
use crate::client::SamplingOptions;
use crate::client_common::ResponseEvent;
use crate::client_common::SamplingEvent;
use crate::compact_extras::Extras;
use crate::compact_extras::SHORT_MESSAGE_MAX_TOKENS;
use crate::compact_extras::extra_tokens;
use crate::compact_extras::mark_older_summary;
use crate::compact_pending_input::is_retained_pending_mail;
use crate::compact_remote_v2::retained_client_items;
use crate::compact_shrink::FallbackPassInstalled;
use crate::compact_shrink::MaskedView;
use crate::compact_shrink::OverflowRecovery;
use crate::compact_shrink::ShrinkLimits;
use crate::compact_shrink::context_full_error;
use crate::compact_shrink::cut_to_fit;
use crate::compact_shrink::estimate_view;
use crate::compact_shrink::masked_view;
use crate::compact_shrink::summary_failure_masks;
use crate::context::BaseInstructionsFragment;
use crate::context::CompactionSummary;
use crate::context::ContextualUserFragment;
use crate::context::world_state::ActiveInputContext;
use crate::context::world_state::WorldState;
use crate::context::world_state::WorldStateSnapshot;
use crate::context::world_state::split_prefix_updates;
use crate::context_manager::ContextManager;
use crate::context_manager::updates::merge_world_state_updates;
use crate::hook_runtime::PostCompactHookOutcome;
use crate::hook_runtime::PreCompactHookOutcome;
use crate::hook_runtime::run_post_compact_hooks;
use crate::hook_runtime::run_pre_compact_hooks;
use crate::responses_metadata::CodexResponsesMetadata;
use crate::responses_metadata::CompactionTurnMetadata;
use crate::responses_retry::ResponsesStreamRequest;
use crate::responses_retry::ResponsesStreamRetryState;
use crate::responses_retry::handle_response_stream_error;
use crate::responses_retry::terminal_error_event;
use crate::session::FileAudioDurations;
use crate::session::RequestEffortUsage;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn::get_last_assistant_message_from_turn;
use crate::session::turn_context::TurnContext;
use crate::state::AutoCompactWindowIds;
use codex_analytics::CodexCompactionEvent;
use codex_analytics::CompactionImplementation;
use codex_analytics::CompactionPhase;
use codex_analytics::CompactionReason;
use codex_analytics::CompactionStatus;
use codex_analytics::CompactionStrategy;
use codex_analytics::CompactionTrigger;
use codex_analytics::now_unix_seconds;
use codex_async_utils::OrCancelExt;
use codex_context_fragments::AnnotatedContent;
use codex_context_fragments::set_annotated_content;
use codex_context_fragments::truncate_annotated_text;
use codex_history::CodexHarnessMetadata;
use codex_history::ResponseItemEnvelope;
use codex_protocol::ResponseItemId;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::Result as CodexResult;
use codex_protocol::items::ContextCompactionItem;
use codex_protocol::items::ContextCompactionKind;
use codex_protocol::items::TurnItem;
use codex_protocol::models::AgentMessageInputContent;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ContentItemKind;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
use codex_rollout_trace::InferenceTraceContext;
use codex_user_input::LocalImagePreparation;
use codex_user_input::ResolvedUserInput;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::recut_lines_head_tail;
use tracing::error;
use tracing::warn;

use codex_prompts::SHORT_SUMMARIZATION_PROMPT;
pub use codex_prompts::SUMMARIZATION_PROMPT;
pub use codex_prompts::SUMMARY_PREFIX;
const COMPACT_USER_MESSAGE_MAX_TOKENS: usize = 20_000;

/// Thread-local policy that preserves inherited context without changing model or skill budgets.
/// Insert into `StartThreadOptions::thread_extension_init` to disable automatic compaction.
pub struct AutoCompactionDisabled;

/// Metadata for a new compaction checkpoint, kept separate from its replacement history.
///
/// `Session::replace_compacted_history` assigns missing item IDs before constructing the persisted
/// `CompactedItem`, ensuring the live and persisted histories remain identical.
pub(crate) struct CompactedHistoryMetadata {
    pub(crate) input_goal_ids: HashSet<ResponseItemId>,
    pub(crate) message: String,
    pub(crate) window_number: u64,
    pub(crate) window_ids: AutoCompactWindowIds,
    pub(crate) compaction_response_id: Option<String>,
    pub(crate) compaction_model_hash: Option<String>,
    pub(crate) reviewer_compaction_hash: Option<String>,
}

/// Renders the window prefix and ordinary context with their comparison baseline.
pub(crate) async fn build_compaction_replacement_history(
    sess: &Session,
    step_context: &StepContext,
    world_state: &WorldState,
    compacted_history: Vec<ResponseItemEnvelope>,
) -> (Vec<ResponseItemEnvelope>, WorldStateSnapshot) {
    let (prefix, context, snapshot) =
        render_compaction_context(sess, step_context, world_state).await;
    (
        assemble_compaction_history(compacted_history, prefix, context),
        snapshot,
    )
}

/// The window prefix and the ordinary context of a replacement, for
/// [`assemble_compaction_history`], and their comparison baseline.
pub(crate) async fn render_compaction_context(
    sess: &Session,
    step_context: &StepContext,
    world_state: &WorldState,
) -> (Vec<ResponseItem>, Vec<ResponseItem>, WorldStateSnapshot) {
    let (updates, snapshot) = sess
        .build_initial_context_with_world_state(step_context, world_state)
        .await;
    let (prefix, context) = split_prefix_updates(updates);
    (prefix, merge_world_state_updates(context), snapshot)
}

pub(crate) fn assemble_compaction_history(
    compacted_history: Vec<ResponseItemEnvelope>,
    prefix: Vec<ResponseItem>,
    context: Vec<ResponseItem>,
) -> Vec<ResponseItemEnvelope> {
    let history = insert_initial_context_before_last_real_user_or_summary(
        compacted_history,
        context.into_iter().map(ResponseItemEnvelope::new).collect(),
    );
    prefix
        .into_iter()
        .map(ResponseItemEnvelope::new)
        .chain(history)
        .collect()
}

/// What an automatic pass asks for its summary with. After an overflow there is
/// one summary request, and the length of its prompt can decide whether it fits.
/// The profile's own prompt goes before both.
fn automatic_prompt(configured: Option<&str>, after_overflow: bool) -> &str {
    configured.unwrap_or(match after_overflow {
        true => SHORT_SUMMARIZATION_PROMPT,
        false => SUMMARIZATION_PROMPT,
    })
}

pub(crate) async fn run_inline_auto_compact_task(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    replacement_step_context: Arc<StepContext>,
    world_state: Arc<WorldState>,
    reason: CompactionReason,
    phase: CompactionPhase,
) -> CodexResult<bool> {
    let turn = &step_context.turn;
    let after_overflow = turn.extension_data.get::<OverflowRecovery>().is_some();
    let prompt = automatic_prompt(turn.config.compact_prompt.as_deref(), after_overflow);
    let input = vec![ResolvedUserInput::text(prompt.to_string())];

    run_compact_task_inner(
        sess,
        step_context,
        replacement_step_context,
        input,
        world_state,
        CompactionTurnMetadata::new(
            CompactionTrigger::Auto,
            reason,
            CompactionImplementation::Responses,
            phase,
        ),
    )
    .await
}

pub(crate) async fn run_compact_task(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    world_state: Arc<WorldState>,
    input: Vec<ResolvedUserInput>,
) -> CodexResult<()> {
    run_compact_task_inner(
        sess.clone(),
        Arc::clone(&step_context),
        step_context,
        input,
        world_state,
        CompactionTurnMetadata::new(
            CompactionTrigger::Manual,
            CompactionReason::UserRequested,
            CompactionImplementation::Responses,
            CompactionPhase::StandaloneTurn,
        ),
    )
    .await?;
    Ok(())
}

async fn run_compact_task_inner(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    replacement_step_context: Arc<StepContext>,
    input: Vec<ResolvedUserInput>,
    world_state: Arc<WorldState>,
    compaction_metadata: CompactionTurnMetadata,
) -> CodexResult<bool> {
    let turn_context = Arc::clone(&step_context.turn);
    let trigger = compaction_metadata.trigger();
    let reason = compaction_metadata.reason();
    let phase = compaction_metadata.phase();
    let attempt = CompactionAnalyticsAttempt::begin(
        sess.as_ref(),
        turn_context.as_ref(),
        trigger,
        reason,
        CompactionImplementation::Responses,
        phase,
    )
    .await;
    let pre_compact_outcome = run_pre_compact_hooks(&sess, &turn_context, trigger).await;
    match pre_compact_outcome {
        PreCompactHookOutcome::Continue => {}
        PreCompactHookOutcome::Stopped => {
            let error = CodexErr::TurnAborted;
            attempt
                .track(
                    sess.as_ref(),
                    CompactionStatus::Interrupted,
                    Some(&error),
                    CompactionAnalyticsDetails::default(),
                )
                .await;
            return Err(error);
        }
    }
    let result = run_compact_task_inner_impl(
        Arc::clone(&sess),
        step_context,
        replacement_step_context,
        input,
        world_state,
        compaction_metadata,
    )
    .await;
    let status = compaction_status_from_result(&result);
    let codex_error = result.as_ref().err();
    if result.is_ok() {
        let post_compact_outcome = run_post_compact_hooks(&sess, &turn_context, trigger).await;
        if let PostCompactHookOutcome::Stopped = post_compact_outcome {
            attempt
                .track(
                    sess.as_ref(),
                    status,
                    codex_error,
                    CompactionAnalyticsDetails::default(),
                )
                .await;
            return Err(CodexErr::TurnAborted);
        }
    }
    attempt
        .track(
            sess.as_ref(),
            status,
            codex_error,
            CompactionAnalyticsDetails::default(),
        )
        .await;
    // Keep an installed checkpoint and its analytics. An inline stop hands control
    // back to the root if the deadline permits its final answer.
    let result = sess.finish_compaction(&turn_context, phase, result.map(|_| true));
    if let Err(err) = &result
        && !matches!(phase, CompactionPhase::PostTurn)
        && !matches!(err.details(), CodexErrorDetails::Interrupted)
        && !crate::tasks::ends_turn_as_interrupted(err)
    {
        sess.track_turn_codex_error(turn_context.as_ref(), err);
        // Pre-turn failures are reported after preserving the incoming prompt.
        if !matches!(phase, CompactionPhase::PreTurn) {
            let event = EventMsg::Error(terminal_error_event(
                &turn_context,
                err,
                /*message_prefix*/ None,
            ));
            sess.send_event(&turn_context, event).await;
        }
    }
    result
}

async fn run_compact_task_inner_impl(
    sess: Arc<Session>,
    step_context: Arc<StepContext>,
    replacement_step_context: Arc<StepContext>,
    input: Vec<ResolvedUserInput>,
    world_state: Arc<WorldState>,
    compaction_metadata: CompactionTurnMetadata,
) -> CodexResult<String> {
    let turn_context = Arc::clone(&step_context.turn);
    let stale_meter = crate::checkpoint::stale_meter_trigger(&step_context);
    // Skel's automatic fallback on stateless routes always shrinks the request.
    let shrink_trigger = (turn_context.provider.info().is_stateless()
        && matches!(compaction_metadata.trigger(), CompactionTrigger::Auto))
    .then(|| {
        replacement_step_context
            .turn
            .model_info()
            .auto_compact_token_limit()
    })
    .flatten();
    let shrink = match shrink_trigger {
        Some(trigger) => {
            let current = sess.clone_history().await;
            let estimate = estimate_view(
                current.annotated_items(),
                &sess.get_base_instructions().await,
                &current.file_audio_durations,
            );
            ShrinkLimits::for_request(trigger, sess.get_total_token_usage().await, estimate)
        }
        None => None,
    };
    let mut request = crate::hook_runtime::sampling::SamplingRequest::new(
        codex_hooks::SamplingKind::ForegroundCompaction,
    );
    let mut history = sess.clone_history().await;
    // Pre-turn and mid-turn summaries reach history before the checkpoint is
    // built. Refuse an uncompactable journal before asking for one.
    check_tool_journal_compactable(history.annotated_items())?;
    let compaction_item = TurnItem::ContextCompaction(ContextCompactionItem::new());
    let defer_start = sess.defer_compaction_start(&turn_context, compaction_metadata.phase());
    if !defer_start {
        sess.emit_turn_item_started(&turn_context, &compaction_item)
            .await;
    }
    let (initial_input_for_turn, _) =
        ResolvedUserInput::into_message(&input, LocalImagePreparation::Process);

    let input_goal_ids = UserGoalUpdate::message_ids(history.raw_items());
    history.record_items(
        &[initial_input_for_turn.into()],
        turn_context.model_info().truncation_policy.into(),
    );
    let mut fallback_instructions = sess.get_prompt_base_instructions().await;
    if let Some(text) = history
        .raw_items()
        .find_map(BaseInstructionsFragment::text_from_item)
    {
        fallback_instructions.text = text.to_owned();
    } else if history.has_tool_declarations() {
        // An incremental window has no recorded base item when its instructions are empty.
        fallback_instructions.text.clear();
    }

    let mut retry_state = ResponsesStreamRetryState::default();
    let mut audio_retries = 0;
    let budget_audio =
        crate::compact_audio::applies(&turn_context, &turn_context.model_info().input_modalities);
    // Reuse one client session so turn-scoped state (sticky routing and websocket incremental
    // request tracking) survives retries within this compact turn.
    let mut client_session = sess.services.model_client.new_session();
    // A fallback summary started by the trigger declares the step's tools.
    // Without them its prefix differs from every other request and misses
    // the provider's cache, as live DeepSeek runs showed. A tool call in the
    // reply is still rejected, and the pass then moves to masking. After an
    // overflow the catalog is left out to make room.
    let after_overflow = turn_context
        .extension_data
        .get::<OverflowRecovery>()
        .is_some();
    // Only an ordinary automatic pass may keep more than the rules ask for. A
    // pass after an overflow has no sure size to hold it to, and under
    // `skel_from_step` the model chooses what stays.
    let extras = shrink_trigger
        .filter(|_| {
            shrink.is_some() && !after_overflow && !crate::checkpoint::numbers_steps(&step_context)
        })
        .map(Extras::new);
    let fallback_tools = if shrink.is_some() && !after_overflow {
        let incremental = sess
            .current_window_uses_incremental_tools(&step_context)
            .await;
        Some(crate::session::turn::prompt_tools(
            &step_context,
            incremental,
        ))
    } else {
        None
    };
    let summary_result = loop {
        // Clone is required because of the loop
        let mut turn_input = history
            .clone()
            .for_prompt_annotated(
                &turn_context.model_info().input_modalities,
                sess.services.image_store.as_ref(),
            )
            .await;
        if budget_audio {
            crate::compact_audio::trim_request(&mut turn_input, &history.file_audio_durations);
        }
        let (mut turn_input, mut metadata): (Vec<_>, Vec<_>) = turn_input
            .into_iter()
            .map(|entry| (entry.item, entry.metadata))
            .unzip();
        sess.services
            .executed_tool_calls
            .attach_to_compaction_prompt(&mut turn_input);
        let turn_input_len = turn_input.len();
        let base_instructions = if turn_input
            .iter()
            .any(|item| BaseInstructionsFragment::text_from_item(item).is_some())
        {
            BaseInstructions {
                text: String::new(),
                provenance: None,
            }
        } else {
            fallback_instructions.clone()
        };
        let mut prompt = Prompt {
            input: turn_input,
            base_instructions,
            prompt_cache_ttl: turn_context.prompt_cache_ttl,
            cyber_access_program: turn_context.cyber_access_program,
            ..Default::default()
        };
        if let Some(tools) = &fallback_tools {
            prompt.tools = Arc::clone(tools);
            prompt.parallel_tool_calls = true;
        }
        let responses_metadata = sess
            .compaction_responses_metadata(&step_context, compaction_metadata)
            .await;
        let mut prompt = Arc::new(prompt);
        let attempt_result = loop {
            let result = drain_to_completed(
                &mut request,
                &sess,
                &step_context,
                &mut client_session,
                &responses_metadata,
                &prompt,
                compaction_metadata.phase(),
            )
            .await;
            if budget_audio
                && let Err(error) = &result
                && crate::compact_audio::retry_compaction(
                    error.details(),
                    &mut audio_retries,
                    turn_context.history_sequence_at_start,
                    &mut Arc::make_mut(&mut prompt).input,
                    &mut metadata,
                )
            {
                client_session.discard_websocket_continuation("audio_retry");
                continue;
            }
            break result;
        };

        match attempt_result {
            Ok(response) => {
                break Ok(response);
            }
            Err(e) if matches!(e.details(), CodexErrorDetails::ContextWindowExceeded) => {
                // A stateless recovery has one summary attempt. Repeatedly
                // removing the prefix can split a batch or lose the task.
                if turn_context.provider.info().is_stateless() {
                    break Err(e);
                }
                if turn_input_len > 1 {
                    // Trim from the beginning to preserve cache (prefix-based) and keep recent messages intact.
                    error!(
                        "Context window exceeded while compacting; removing oldest history item. Error: {e}"
                    );
                    history.remove_first_item();
                    retry_state = ResponsesStreamRetryState::default();
                    continue;
                }
                sess.set_total_tokens_full(turn_context.as_ref()).await;
                return Err(e);
            }
            Err(e) => {
                let retry = handle_response_stream_error(
                    &mut retry_state,
                    e,
                    &mut client_session,
                    &sess,
                    &step_context,
                    ResponsesStreamRequest::LocalCompaction(compaction_metadata.phase()),
                )
                .or_cancel(&step_context.turn_cancellation)
                .await?;
                if let Err(e) = retry {
                    break Err(e);
                }
            }
        }
    };
    // A failed or invalid summary falls through to masking on the fallback.
    let compaction_response = match summary_result {
        Ok(response) => Some(response),
        Err(e) if shrink.is_some() && summary_failure_masks(&e) => {
            warn!("Fallback summary failed; masking older tool results instead. Error: {e}");
            None
        }
        Err(e) => return Err(e),
    };
    let Some(compaction_response) = compaction_response else {
        let (limits, trigger) = shrink
            .zip(shrink_trigger)
            .ok_or_else(|| CodexErr::Fatal("masking requires fallback limits".to_string()))?;
        // After an overflow the step is tried once more, whatever the pass
        // freed, and a second overflow ends the turn. There is no server count
        // to hold the pass to either, only the size of the window.
        let limits = if after_overflow {
            limits.with_stop_of(trigger)
        } else {
            limits
        };
        return install_masked_view(
            &sess,
            &turn_context,
            &replacement_step_context,
            limits,
            /*must_free*/ !after_overflow,
            stale_meter,
            extras.is_some(),
            input_goal_ids,
            compaction_metadata.phase(),
            defer_start,
            compaction_item,
        )
        .await;
    };

    let history_snapshot = sess.clone_history().await;
    let summary_suffix = if matches!(compaction_metadata.phase(), CompactionPhase::PostTurn) {
        get_last_assistant_message_from_turn(compaction_response.output.iter())
            .filter(|summary| !summary.trim().is_empty())
            .ok_or_else(|| {
                CodexErr::Stream(
                    "Post-turn compaction completed without an assistant summary".to_string(),
                )
            })?
    } else {
        get_last_assistant_message_from_turn(history_snapshot.raw_items()).unwrap_or_default()
    };
    let summary_text = format!("{SUMMARY_PREFIX}\n{summary_suffix}");

    // Use the final compactor input, so an overflow retry cannot restore discarded input.
    let pending_sequence =
        crate::compact_pending_input::pending_mail_sequence(history.annotated_items());
    // Pending mail shares one budget with the messages the view keeps, so an
    // extra could push one of those out.
    let extras = extras.filter(|_| pending_sequence.is_none());
    let build = |extras: Option<Extras>| -> CodexResult<Vec<ResponseItemEnvelope>> {
        let mut new_history = build_summary_view(&history_snapshot, &summary_text, extras)?;
        if let Some(summary_item) = new_history.last_mut() {
            // This replacement history skips `record_conversation_items`; only the appended summary
            // belongs to this compaction turn.
            summary_item.set_turn_id_if_missing(&turn_context.sub_id);
        }
        let Some(first) = pending_sequence else {
            return Ok(new_history);
        };
        let summary = new_history
            .pop()
            .ok_or_else(|| CodexErr::Fatal("local compaction summary is missing".to_string()))?;
        // A client may also have explicitly retained this mail. Use the final
        // compactor input for pending mail so each delivery appears once.
        new_history.retain(|item| !is_retained_pending_mail(item, first));
        new_history.extend(
            history
                .annotated_items()
                .iter()
                .filter(|envelope| is_retained_pending_mail(envelope, first))
                .cloned(),
        );
        new_history.sort_by_key(|envelope| {
            envelope
                .metadata
                .as_ref()
                .and_then(|metadata| metadata.history_sequence)
        });
        new_history = crate::compact_remote_v2::truncate_retained_messages_for_remote_compaction(
            &ActiveInputContext::from_history(&history_snapshot),
            new_history,
            COMPACT_USER_MESSAGE_MAX_TOKENS,
            &history.file_audio_durations,
        );
        Ok(crate::compact_pending_input::insert_summary(
            new_history,
            summary,
            pending_sequence,
        ))
    };
    let rendered = world_state.render_full_with_host_roster().await;
    let (window_number, window_ids) = sess.advance_auto_compact_window().await;
    let (updates, world_state_baseline) = sess
        .assemble_initial_context(&replacement_step_context, rendered)
        .await;
    let (prefix, context) = split_prefix_updates(updates);
    let context = merge_world_state_updates(context);
    let limits = shrink.zip(shrink_trigger).map(|(limits, trigger)| {
        // The summary already replaced the history. What the server counts
        // beyond the estimate may now be fixed content, such as the tool
        // declarations, so only the estimate itself can end the turn here.
        limits.with_stop_of(trigger)
    });
    let base_instructions = sess.get_base_instructions().await;
    let finished = fit_summary_view(
        history_snapshot.annotated_items(),
        |extras| {
            Ok(assemble_compaction_history(
                build(extras)?,
                prefix.clone(),
                context.clone(),
            ))
        },
        extras,
        limits,
        stale_meter,
        &base_instructions,
        &history_snapshot.file_audio_durations,
    )?;
    let Some((new_history, cut)) = finished else {
        return Err(stop_context_full(&sess, &turn_context).await);
    };
    let compaction_item = match limits {
        Some(_) => fallback_step(compaction_item, Some(ContextCompactionKind::Summary), cut),
        None => compaction_item,
    };
    if defer_start {
        sess.emit_turn_item_started(&turn_context, &compaction_item)
            .await;
    }
    sess.replace_compacted_history(
        new_history,
        replacement_step_context.to_turn_context_item(),
        world_state_baseline,
        /*rejected_audio_file_ids*/ Default::default(),
        CompactedHistoryMetadata {
            input_goal_ids,
            message: summary_text,
            window_number,
            window_ids,
            compaction_response_id: Some(compaction_response.response_id),
            compaction_model_hash: turn_context.model_info().comp_hash.clone(),
            reviewer_compaction_hash: None,
        },
    )
    .await?;
    sess.recompute_token_usage(&replacement_step_context.turn)
        .await;
    if shrink.is_some() {
        mark_pass_installed(&replacement_step_context, compaction_metadata.phase());
    }

    sess.emit_turn_item_completed(&turn_context, compaction_item)
        .await;
    Ok(summary_suffix)
}

/// The view a summary pass installs in place of `current`, and whether its
/// newest results were cut. `None` if it is too big to install.
///
/// With `extras`, a view that holds them all is used if it is under the mark
/// as it is and could be resumed. Otherwise the pass goes on without any, so an
/// extra can neither end a pass, nor cut a result, nor bring the next pass
/// closer. `stale_meter` is the trigger in the readings to drop.
fn fit_summary_view(
    current: &[ResponseItemEnvelope],
    build: impl Fn(Option<Extras>) -> CodexResult<Vec<ResponseItemEnvelope>>,
    extras: Option<Extras>,
    limits: Option<ShrinkLimits>,
    stale_meter: Option<i64>,
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> CodexResult<Option<(Vec<ResponseItemEnvelope>, bool)>> {
    let build = |extras: Option<Extras>| -> CodexResult<Vec<ResponseItemEnvelope>> {
        let mut view = build(extras)?;
        if let Some(trigger) = stale_meter {
            crate::checkpoint::strip_stale_meters(&mut view, /*start*/ 0, trigger);
        }
        Ok(view)
    };
    if extras.is_some()
        && let Some(limits) = limits
        && let Ok(view) = build(extras)
        && estimate_view(&view, base_instructions, audio_durations) <= limits.mark
        && codex_history::ToolJournalScan::check_replacement(current, &view).is_ok()
    {
        return Ok(Some((view, false)));
    }
    let mut view = build(/*extras*/ None)?;
    let cut = match limits {
        Some(limits) => {
            cut_to_fit(&mut view, limits, base_instructions, audio_durations).or_else(|| {
                cut_summary_to_fit(&mut view, limits, base_instructions, audio_durations)
                    .then_some(true)
            })
        }
        None => Some(false),
    };
    Ok(cut.map(|cut| (view, cut)))
}

/// What is left of a summary that is cut to fit, at the least. Under this the
/// cut would leave too little to continue from, and the turn ends as before.
const CUT_SUMMARY_MIN_BYTES: usize = 1_024;

/// Tokens freed beyond the overshoot, for the marker that the cut itself adds.
const CUT_SUMMARY_MARGIN_TOKENS: usize = 48;

/// Cut the new summary of `view`, head and tail, if that alone brings the view
/// under 90% of the trigger. Returns whether the view now fits.
///
/// Beside user messages that nearly fill a small window, a longer summary can
/// put the view a few hundred tokens over, and the turn would end with a good
/// summary in hand. A shorter summary is worth more than none.
fn cut_summary_to_fit(
    view: &mut [ResponseItemEnvelope],
    limits: ShrinkLimits,
    base_instructions: &BaseInstructions,
    audio_durations: &FileAudioDurations,
) -> bool {
    let estimate = estimate_view(view, base_instructions, audio_durations);
    let Some(over) = usize::try_from(estimate.saturating_sub(limits.stop))
        .ok()
        .filter(|over| *over > 0)
    else {
        return estimate <= limits.stop;
    };
    let Some(position) = view
        .iter()
        .rposition(|envelope| is_summary_item(&envelope.item))
    else {
        return false;
    };
    let ResponseItem::Message { content, .. } = &mut view[position].item else {
        return false;
    };
    let Some(ContentItem::InputText { text }) = content.first_mut() else {
        return false;
    };
    let Some(summary) = text
        .strip_prefix(SUMMARY_PREFIX)
        .and_then(|rest| rest.strip_prefix('\n'))
    else {
        return false;
    };
    // Four bytes a token, as the estimate counts them.
    let freed = over
        .saturating_add(CUT_SUMMARY_MARGIN_TOKENS)
        .saturating_mul(4);
    let keep = summary.len().saturating_sub(freed);
    if keep < CUT_SUMMARY_MIN_BYTES {
        return false;
    }
    *text = format!("{SUMMARY_PREFIX}\n{}", recut_lines_head_tail(summary, keep));
    estimate_view(view, base_instructions, audio_durations) <= limits.stop
}

/// End a pass that has no view to install.
async fn stop_context_full(sess: &Session, turn_context: &TurnContext) -> CodexErr {
    error!("Fallback pass could not shrink the request");
    sess.set_total_tokens_full(turn_context).await;
    context_full_error()
}

/// Say on the compaction item which step of the fallback pass built the view,
/// for clients that count them.
fn fallback_step(item: TurnItem, kind: Option<ContextCompactionKind>, cut: bool) -> TurnItem {
    match item {
        TurnItem::ContextCompaction(item) => {
            TurnItem::ContextCompaction(ContextCompactionItem { kind, cut, ..item })
        }
        other => other,
    }
}

/// Record that a pass replaced the view ahead of the next model step, so an
/// overflow on that step ends the turn. A post-turn pass has no next step.
fn mark_pass_installed(replacement_step_context: &StepContext, phase: CompactionPhase) {
    if !matches!(phase, CompactionPhase::PostTurn) {
        replacement_step_context
            .turn
            .extension_data
            .insert(FallbackPassInstalled);
    }
}

/// Install the current history with older tool results masked, after the
/// summary request failed or returned no valid summary. The view keeps every
/// call and message in place, so it keeps the current context baseline.
#[allow(clippy::too_many_arguments)]
async fn install_masked_view(
    sess: &Arc<Session>,
    turn_context: &Arc<TurnContext>,
    replacement_step_context: &Arc<StepContext>,
    limits: ShrinkLimits,
    must_free: bool,
    stale_meter: Option<i64>,
    extras: bool,
    input_goal_ids: HashSet<ResponseItemId>,
    phase: CompactionPhase,
    defer_start: bool,
    compaction_item: TurnItem,
) -> CodexResult<String> {
    let snapshot = sess.clone_history().await;
    let base_instructions = sess.get_base_instructions().await;
    let Some(MaskedView {
        items: view,
        masked,
        cut,
    }) = masked_view(
        snapshot.annotated_items(),
        limits,
        must_free,
        stale_meter,
        extras,
        &base_instructions,
        &snapshot.file_audio_durations,
    )
    else {
        return Err(stop_context_full(sess, turn_context).await);
    };
    let message = format!("Older tool results masked: {masked}.");
    // A pass that found nothing to mask and only cut is not a masking pass.
    let kind = (masked > 0).then_some(ContextCompactionKind::Masked);
    let compaction_item = fallback_step(compaction_item, kind, cut);
    let (window_number, window_ids) = sess.advance_auto_compact_window().await;
    if defer_start {
        sess.emit_turn_item_started(turn_context, &compaction_item)
            .await;
    }
    sess.replace_compacted_history(
        view,
        replacement_step_context.to_turn_context_item(),
        snapshot.world_state_baseline().cloned().unwrap_or_default(),
        /*rejected_audio_file_ids*/ Default::default(),
        CompactedHistoryMetadata {
            input_goal_ids,
            message: message.clone(),
            window_number,
            window_ids,
            compaction_response_id: None,
            compaction_model_hash: turn_context.model_info().comp_hash.clone(),
            reviewer_compaction_hash: None,
        },
    )
    .await?;
    sess.recompute_token_usage(&replacement_step_context.turn)
        .await;
    mark_pass_installed(replacement_step_context, phase);
    sess.emit_turn_item_completed(turn_context, compaction_item)
        .await;
    Ok(message)
}

pub(crate) struct CompactionAnalyticsAttempt {
    thread_id: String,
    turn_id: String,
    trigger: CompactionTrigger,
    reason: CompactionReason,
    implementation: CompactionImplementation,
    phase: CompactionPhase,
    active_context_tokens_before: i64,
    started_at: u64,
    start_instant: Instant,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CompactionAnalyticsDetails {
    pub(crate) active_context_tokens_before: Option<i64>,
    pub(crate) retained_image_count: Option<usize>,
    pub(crate) compaction_summary_tokens: Option<i64>,
    pub(crate) cached_input_tokens: Option<i64>,
    pub(crate) cache_write_input_tokens: Option<i64>,
}

impl CompactionAnalyticsAttempt {
    pub(crate) async fn begin(
        sess: &Session,
        turn_context: &TurnContext,
        trigger: CompactionTrigger,
        reason: CompactionReason,
        implementation: CompactionImplementation,
        phase: CompactionPhase,
    ) -> Self {
        let active_context_tokens_before = sess.get_total_token_usage().await;
        Self {
            thread_id: sess.thread_id.to_string(),
            turn_id: turn_context.sub_id.clone(),
            trigger,
            reason,
            implementation,
            phase,
            active_context_tokens_before,
            started_at: now_unix_seconds(),
            start_instant: Instant::now(),
        }
    }

    pub(crate) async fn track(
        self,
        sess: &Session,
        status: CompactionStatus,
        codex_error: Option<&CodexErr>,
        details: CompactionAnalyticsDetails,
    ) {
        let CompactionAnalyticsDetails {
            active_context_tokens_before,
            retained_image_count,
            compaction_summary_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
        } = details;
        let active_context_tokens_before =
            active_context_tokens_before.unwrap_or(self.active_context_tokens_before);
        let active_context_tokens_after = sess.get_total_token_usage().await;
        sess.services
            .analytics_events_client
            .track_compaction(CodexCompactionEvent {
                thread_id: self.thread_id,
                turn_id: self.turn_id,
                trigger: self.trigger,
                reason: self.reason,
                implementation: self.implementation,
                phase: self.phase,
                strategy: CompactionStrategy::Memento,
                status,
                codex_error_kind: codex_error.map(Into::into),
                codex_error_http_status_code: codex_error
                    .and_then(CodexErr::http_status_code_value),
                usage_limit_window_minutes: codex_error.and_then(|error| match error.details() {
                    CodexErrorDetails::UsageLimitReached(error) => error.limit_window_minutes,
                    _ => None,
                }),
                active_context_tokens_before,
                active_context_tokens_after,
                retained_image_count,
                compaction_summary_tokens,
                cached_input_tokens,
                cache_write_input_tokens,
                started_at: self.started_at,
                completed_at: now_unix_seconds(),
                duration_ms: Some(
                    u64::try_from(self.start_instant.elapsed().as_millis()).unwrap_or(u64::MAX),
                ),
            });
    }
}

pub(crate) fn compaction_status_from_result<T>(result: &CodexResult<T>) -> CompactionStatus {
    match result {
        Ok(_) => CompactionStatus::Completed,
        Err(err)
            if matches!(
                err.details(),
                CodexErrorDetails::Interrupted | CodexErrorDetails::SessionBudgetExceeded
            ) || crate::tasks::ends_turn_as_interrupted(err) =>
        {
            CompactionStatus::Interrupted
        }
        Err(_) => CompactionStatus::Failed,
    }
}

pub fn content_items_to_text(content: &[ContentItem]) -> Option<String> {
    let mut pieces = Vec::new();
    for item in content {
        match item {
            ContentItem::InputText { text } | ContentItem::OutputText { text, .. } => {
                if !text.is_empty() {
                    pieces.push(text.as_str());
                }
            }
            ContentItem::InputImage { .. } | ContentItem::InputAudio { .. } => {}
        }
    }
    if pieces.is_empty() {
        None
    } else {
        Some(pieces.join("\n"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompactedUserMessage<'a> {
    // Flattened text is only for budgeting and recognizing summaries. The
    // output is built from original parts, never reconstructed from this text.
    // Borrow from the history snapshot until selected output is materialized.
    message: String,
    original: &'a ResponseItem,
    harness_metadata: Option<&'a CodexHarnessMetadata>,
}

#[cfg(test)]
pub(crate) fn collect_user_messages(items: &[ResponseItem]) -> Vec<CompactedUserMessage<'_>> {
    items
        .iter()
        .filter_map(|item| compacted_user_message(item, /*harness_metadata*/ None))
        .collect()
}

fn annotated_user_messages(
    items: &[ResponseItemEnvelope],
) -> impl DoubleEndedIterator<Item = (usize, CompactedUserMessage<'_>)> {
    items.iter().enumerate().filter_map(|(position, envelope)| {
        let message = compacted_user_message(&envelope.item, envelope.metadata.as_ref())?;
        Some((position, message))
    })
}

fn compacted_user_message<'a>(
    item: &'a ResponseItem,
    harness_metadata: Option<&'a CodexHarnessMetadata>,
) -> Option<CompactedUserMessage<'a>> {
    let Some(TurnItem::UserMessage(user)) = crate::event_mapping::parse_turn_item(item) else {
        return None;
    };
    let message = user.message();
    if is_summary_message(&message) {
        return None;
    }
    Some(CompactedUserMessage {
        message,
        original: item,
        harness_metadata,
    })
}

pub(crate) fn is_summary_message(message: &str) -> bool {
    message.starts_with(format!("{SUMMARY_PREFIX}\n").as_str())
}

pub(crate) fn is_real_user_or_agent_message(item: &ResponseItem) -> bool {
    if let ResponseItem::AgentMessage { content, .. } = item {
        return !matches!(
            content.first(),
            Some(AgentMessageInputContent::InputText { text })
                if text.starts_with("Message Type: FINAL_ANSWER\n")
        );
    }
    matches!(item, ResponseItem::Message { role, .. } if role == "user")
        && matches!(
            crate::event_mapping::parse_turn_item(item),
            Some(TurnItem::UserMessage(user)) if !is_summary_message(&user.message())
        )
}

/// Inserts canonical initial context into compacted replacement history at the
/// model-expected boundary.
///
/// Placement rules:
/// - Prefer immediately before the last real user, agent message, or retained standalone output.
/// - If no real user messages remain, insert before the compaction summary so
///   the summary stays last.
/// - If there are no user messages, insert before the last compaction item so
///   that item remains last (remote compaction may return only compaction items).
/// - If there are no user messages or compaction items, append the context.
pub(crate) fn insert_initial_context_before_last_real_user_or_summary(
    mut compacted_history: Vec<ResponseItemEnvelope>,
    initial_context: Vec<ResponseItemEnvelope>,
) -> Vec<ResponseItemEnvelope> {
    let mut last_user_or_summary_index = None;
    let mut last_real_user_index = None;
    for (i, item) in compacted_history.iter().enumerate().rev() {
        if crate::compact_retained_tool_outputs::is_retained_tool_output(item)
            || is_real_user_or_agent_message(&item.item)
        {
            last_real_user_index = Some(i);
            break;
        }
        // Compaction summaries are encoded as user messages, so track both:
        // the last real user message (preferred insertion point) and the last
        // user-message-like item (fallback summary insertion point).
        if matches!(
            crate::event_mapping::parse_turn_item(&item.item),
            Some(TurnItem::UserMessage(_))
        ) {
            last_user_or_summary_index.get_or_insert(i);
        }
    }
    let last_compaction_index = compacted_history
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, item)| {
            matches!(
                &item.item,
                ResponseItem::Compaction { .. } | ResponseItem::ContextCompaction { .. }
            )
            .then_some(i)
        });
    let insertion_index = last_real_user_index
        .or(last_user_or_summary_index)
        .or(last_compaction_index);

    // Re-inject canonical context from the current session since we stripped it
    // from the pre-compaction history. Prefer placing it before the last real
    // user message; if there is no real user message left, place it before the
    // summary or compaction item so the compaction item remains last.
    if let Some(insertion_index) = insertion_index {
        compacted_history.splice(insertion_index..insertion_index, initial_context);
    } else {
        compacted_history.extend(initial_context);
    }

    compacted_history
}

/// The view of a compaction saved without one. A resume builds it again from
/// what was recorded, so its rules must not change.
pub(crate) fn build_compacted_history(
    history: &ContextManager,
    summary_text: &str,
) -> CodexResult<Vec<ResponseItemEnvelope>> {
    build_summary_view(history, summary_text, /*extras*/ None)
}

/// The view a summary goes into, before the instructions are rendered again.
/// With `extras`, it also keeps the newest step in which something ran when the
/// latest did nothing.
fn build_summary_view(
    history: &ContextManager,
    summary_text: &str,
    extras: Option<Extras>,
) -> CodexResult<Vec<ResponseItemEnvelope>> {
    build_compacted_history_with_limit(
        &ActiveInputContext::from_history(history),
        history.annotated_items(),
        summary_text,
        COMPACT_USER_MESSAGE_MAX_TOKENS,
        extras,
        &history.file_audio_durations,
    )
}

pub(crate) fn retain_latest_tool_group(
    items: &[ResponseItemEnvelope],
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) -> CodexResult<()> {
    retain_latest_step(items, selected, /*with_reasoning*/ false)
}

/// The latest journaled step for a view Skel builds itself, with the
/// reasoning the model sent with it. Native remote compaction keeps its own
/// rules and calls [`retain_latest_tool_group`].
fn retain_latest_step(
    items: &[ResponseItemEnvelope],
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
    with_reasoning: bool,
) -> CodexResult<()> {
    // A summary can omit a diff or a failing check. Carry the last journaled
    // step verbatim, in source order, without creating new execution records.
    let group = codex_history::ToolJournalEntry::latest_group(items).map_err(|reason| {
        CodexErr::Fatal(format!("cannot safely compact tool journal: {reason}"))
    })?;
    if !group.is_empty() {
        retain_tool_group(items, &group, selected);
        if with_reasoning {
            retain_step_reasoning(items, &group, selected);
        }
        // The ordinary rolling user budget favors recent constraints. Keep
        // the original task even when later messages fill that budget.
        if let Some((pos, _)) = annotated_user_messages(items).next() {
            selected.insert(pos, items[pos].clone());
        }
    }
    Ok(())
}

/// Keep the journaled step before the latest one. When a `checkpoint` call is
/// the latest step, this is the patch or failing test its summary describes,
/// and the call must not displace it. With extras the fallback does the same for
/// a latest step that did nothing.
fn retain_tool_group_before_latest(
    items: &[ResponseItemEnvelope],
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) -> CodexResult<()> {
    let group = checkpoint_step_before_latest(items)?;
    retain_tool_group(items, &group, selected);
    retain_step_reasoning(items, &group, selected);
    Ok(())
}

/// Keep the reasoning the model sent with a kept step, which is recorded just
/// before the step's first call, with any text in between.
///
/// A provider that asks for reasoning to be sent back with tool calls is
/// then sent a kept step the way an ordinary thread sends it. DeepSeek counted
/// the reasoning of a call that came back without it while the turn was open
/// and not afterwards, so the prompt it built changed at that call and a cold
/// resume missed its cache from there. The text in between is not kept: it
/// is the model's commentary, which the summary replaces.
fn retain_step_reasoning(
    items: &[ResponseItemEnvelope],
    group: &[usize],
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) {
    let Some(&first) = group.first() else {
        return;
    };
    for position in (0..first).rev() {
        match &items[position].item {
            ResponseItem::Reasoning { .. } => {
                selected.insert(position, items[position].clone());
            }
            ResponseItem::Message { role, .. } if role == "assistant" => {}
            _ => break,
        }
    }
}

/// The step a checkpoint view keeps beside the call's own: the newest before
/// it in which something ran. A rejected `checkpoint` call and a refused
/// group are complete steps too. Keeping one of those would drop the work
/// the summary describes on the model's second attempt, and would keep a
/// summary that was rejected for its size.
pub(crate) fn checkpoint_step_before_latest(
    items: &[ResponseItemEnvelope],
) -> CodexResult<Vec<usize>> {
    codex_history::ToolJournalEntry::group_before_latest_skipping(items, |group| {
        crate::checkpoint::step_did_nothing(items, group)
    })
    .map_err(|reason| CodexErr::Fatal(format!("cannot safely compact tool journal: {reason}")))
}

/// The newest step in which something ran, if the latest step did nothing.
/// The fallback keeps it too if it can: a rejected `checkpoint` call or a refused
/// group should not displace the patch or failing test before it. Empty if the latest
/// step did something or nothing did.
pub(crate) fn idle_step_work(items: &[ResponseItemEnvelope]) -> CodexResult<Vec<usize>> {
    let latest = codex_history::ToolJournalEntry::latest_group(items).map_err(|reason| {
        CodexErr::Fatal(format!("cannot safely compact tool journal: {reason}"))
    })?;
    if crate::checkpoint::step_did_nothing(items, &latest) {
        checkpoint_step_before_latest(items)
    } else {
        Ok(Vec::new())
    }
}

/// The records of the journaled step `group` as a view keeps them: with the
/// message its calls came in and the reasoning sent with it.
fn step_records(
    items: &[ResponseItemEnvelope],
    group: &[usize],
) -> BTreeMap<usize, ResponseItemEnvelope> {
    let mut records = BTreeMap::new();
    retain_tool_group(items, group, &mut records);
    retain_step_reasoning(items, group, &mut records);
    records
}

/// Add `records` to `selected` if those not in it yet fit in `room`, which
/// they then use up.
fn retain_if_room(
    records: BTreeMap<usize, ResponseItemEnvelope>,
    room: &mut usize,
    audio_durations: &FileAudioDurations,
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) -> bool {
    let tokens = records
        .iter()
        .filter(|(position, _)| !selected.contains_key(position))
        .map(|(_, envelope)| extra_tokens(&envelope.item, audio_durations))
        .fold(0, usize::saturating_add);
    let Some(left) = room.checked_sub(tokens) else {
        return false;
    };
    *room = left;
    for (position, envelope) in records {
        selected.entry(position).or_insert(envelope);
    }
    true
}

/// Keep earlier summaries as written, newest first, until one does not fit in
/// `room`. What only one of them holds would otherwise live as long as every
/// later summary repeats it. Each says that it is an older record.
///
/// They are the summary items of a fallback and the accepted `checkpoint` calls
/// before the latest step, whose summary is the call's argument.
fn retain_earlier_summaries(
    items: &[ResponseItemEnvelope],
    mut room: usize,
    audio_durations: &FileAudioDurations,
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) {
    let mut earlier: Vec<Vec<usize>> = codex_history::ToolJournalEntry::groups_newest_first(items)
        .skip(1)
        .filter(|group| crate::checkpoint::is_accepted_step(items, group))
        .collect();
    let summaries = items.iter().enumerate();
    earlier.extend(
        summaries
            .filter(|(_, envelope)| is_summary_item(&envelope.item))
            .map(|(position, _)| vec![position]),
    );
    earlier.sort_unstable();
    for positions in earlier.into_iter().rev() {
        let is_step = positions.len() > 1;
        let mut records = match is_step {
            true => step_records(items, &positions),
            false => positions
                .iter()
                .map(|&position| (position, items[position].clone()))
                .collect(),
        };
        // Marked first, so that the mark counts too.
        for position in &positions {
            // The ordinary rules may keep the step already.
            let records = match selected.contains_key(position) {
                true => &mut *selected,
                false => &mut records,
            };
            if let Some(envelope) = records.get_mut(position) {
                match is_step {
                    true => crate::checkpoint::mark_older_checkpoint(&mut envelope.item),
                    false => mark_older_summary(&mut envelope.item),
                }
            }
        }
        if !retain_if_room(records, &mut room, audio_durations, selected) {
            break;
        }
    }
}

fn retain_tool_group(
    items: &[ResponseItemEnvelope],
    group: &[usize],
    selected: &mut BTreeMap<usize, ResponseItemEnvelope>,
) {
    let Some(&first) = group.first() else {
        return;
    };
    if first > 0 && crate::client::is_chat_group_message(&items[first - 1].item, &items[first].item)
    {
        selected.insert(first - 1, items[first - 1].clone());
    }
    for &pos in group {
        selected.insert(pos, items[pos].clone());
    }
}

/// Run the journal checks of [`retain_latest_tool_group`] and
/// `Session::replace_compacted_history` on the current history alone.
fn check_tool_journal_compactable(items: &[ResponseItemEnvelope]) -> CodexResult<()> {
    let mut selected = BTreeMap::new();
    retain_latest_tool_group(items, &mut selected)?;
    let retained = selected.into_values().collect::<Vec<_>>();
    codex_history::ToolJournalScan::check_replacement(items, &retained)
        .map_err(|reason| CodexErr::Fatal(format!("cannot safely replace tool journal: {reason}")))
}

fn build_compacted_history_with_limit(
    active: &ActiveInputContext<'_>,
    items: &[ResponseItemEnvelope],
    summary_text: &str,
    max_tokens: usize,
    extras: Option<Extras>,
    audio_durations: &FileAudioDurations,
) -> CodexResult<Vec<ResponseItemEnvelope>> {
    // An injected user message can qualify under both budgets. Its position
    // identifies the occurrence even if another message has the same client ID.
    let mut selected = retained_client_items(
        items,
        audio_durations,
        ResponseItemEnvelope::is_always_retained,
        /*window_features*/ None,
    );
    retain_latest_step(items, &mut selected, /*with_reasoning*/ true)?;
    if let Some(extras) = extras {
        if !idle_step_work(items)?.is_empty() {
            retain_tool_group_before_latest(items, &mut selected)?;
        }
        retain_earlier_summaries(items, extras.summaries, audio_durations, &mut selected);
    }
    let selected = select_user_messages_and_active(active, items, selected, max_tokens, extras);
    let mut history: Vec<_> = selected.into_values().collect();

    let summary_text = if summary_text.is_empty() {
        "(no summary available)".to_string()
    } else {
        summary_text.to_string()
    };

    history.push(ResponseItemEnvelope::new(ContextualUserFragment::into(
        CompactionSummary::new(summary_text),
    )));

    Ok(history)
}

/// Build the view a `checkpoint` call asks for, before the instructions are
/// rendered again.
///
/// Items before `start` stay as recorded. From `start` on, the inherited
/// compaction rules choose what stays: pinned items, the original task, the
/// newest user messages within the 20,000-token budget and the active input
/// context. Two journaled steps also stay whole: the latest, which is the
/// `checkpoint` call and its result, and the one before it, which the call
/// must not displace. Each keeps the reasoning the model sent with it. The
/// summary is the call's own argument, so no summary item is added.
///
/// With `start` at 0 the caller renders the instructions again from the
/// current state, as compaction does. A later start keeps them as recorded,
/// and nothing renders them again. So context recorded from `start` on stays
/// too, such as a settings change: the comparison baseline already counts it
/// as delivered, and dropping it would leave the model without it. So does a
/// fallback's summary: it stands after the step that the fallback kept, and it
/// is all that is left of the steps before that one, which the call leaves
/// alone.
///
/// `items` is `history` plus the result the `checkpoint` call is about to
/// return, tagged as its journal outcome. The handler runs before that result
/// is recorded, and a step without its result is refused as unfinished.
///
/// `extras` are kept besides all this. They have no meaning with a later start.
///
/// The view is given by the position of each record in `items`.
pub(crate) fn build_checkpoint_history(
    history: &ContextManager,
    items: &[ResponseItemEnvelope],
    start: usize,
    extras: Option<Extras>,
) -> CodexResult<BTreeMap<usize, ResponseItemEnvelope>> {
    build_checkpoint_history_with_limit(
        &ActiveInputContext::from_history(history),
        items,
        start,
        COMPACT_USER_MESSAGE_MAX_TOKENS,
        extras,
        &history.file_audio_durations,
    )
}

fn build_checkpoint_history_with_limit(
    active: &ActiveInputContext<'_>,
    items: &[ResponseItemEnvelope],
    start: usize,
    max_tokens: usize,
    extras: Option<Extras>,
    audio_durations: &FileAudioDurations,
) -> CodexResult<BTreeMap<usize, ResponseItemEnvelope>> {
    if start > items.len() {
        return Err(CodexErr::Fatal(format!(
            "checkpoint start {start} is past the end of a {}-item history",
            items.len()
        )));
    }
    if codex_history::ToolJournalEntry::splits_group(items, start) {
        return Err(CodexErr::Fatal(
            "checkpoint start falls inside a tool step".to_string(),
        ));
    }
    // Selecting the kept prefix first stops the rules below from rewriting it
    // or charging its user messages to the budget.
    let mut selected: BTreeMap<_, _> = items[..start].iter().cloned().enumerate().collect();
    for (position, item) in retained_client_items(
        items,
        audio_durations,
        ResponseItemEnvelope::is_always_retained,
        /*window_features*/ None,
    ) {
        selected.entry(position).or_insert(item);
    }
    if start > 0 {
        for (position, envelope) in items.iter().enumerate().skip(start) {
            if is_recorded_context(&envelope.item) || is_summary_item(&envelope.item) {
                selected.entry(position).or_insert_with(|| envelope.clone());
            }
        }
    }
    retain_latest_step(items, &mut selected, /*with_reasoning*/ true)?;
    retain_tool_group_before_latest(items, &mut selected)?;
    if let Some(extras) = extras {
        retain_earlier_summaries(items, extras.summaries, audio_durations, &mut selected);
    }
    Ok(select_user_messages_and_active(
        active, items, selected, max_tokens, extras,
    ))
}

/// Whether `item` is the summary that a compaction put in place of what it dropped.
pub(crate) fn is_summary_item(item: &ResponseItem) -> bool {
    matches!(item, ResponseItem::Message { role, content, .. } if role == "user"
        && content_items_to_text(content).is_some_and(|text| is_summary_message(&text)))
}

/// Context the harness rendered into history: a message that neither the
/// model nor the user wrote and that is no summary, or a tool list.
fn is_recorded_context(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::Message { role, .. } if role == "assistant" => false,
        ResponseItem::Message { .. } => !matches!(
            crate::event_mapping::parse_turn_item(item),
            Some(TurnItem::UserMessage(_))
        ),
        ResponseItem::AdditionalTools { .. } => true,
        _ => false,
    }
}

/// Add the newest user messages within `max_tokens`, newest first, and the
/// active input context to `selected`, then return the selection by position.
/// Messages already selected are kept as they are and cost nothing.
///
/// Of the messages this drops, `extras` keeps the newest as they are, up to the
/// first that is long, holds more than text or does not fit: one long paste
/// would otherwise take every earlier rule and correction with it. They never
/// take room from the messages chosen before them.
fn select_user_messages_and_active(
    active: &ActiveInputContext<'_>,
    items: &[ResponseItemEnvelope],
    mut selected: BTreeMap<usize, ResponseItemEnvelope>,
    max_tokens: usize,
    extras: Option<Extras>,
) -> BTreeMap<usize, ResponseItemEnvelope> {
    if max_tokens > 0 {
        let mut remaining = max_tokens;
        for (position, message) in annotated_user_messages(items).rev() {
            if remaining == 0 {
                break;
            }
            let tokens = approx_token_count(&message.message);
            let ResponseItem::Message {
                id,
                content,
                internal_chat_message_metadata_passthrough,
                ..
            } = message.original
            else {
                continue;
            };
            // A user already selected by retained_client_items is explicitly pinned.
            if selected.contains_key(&position) {
                continue;
            }
            let mut harness_metadata = message.harness_metadata.cloned();
            if let Some(metadata) = &mut harness_metadata {
                metadata.file_audio_transcripts.clear();
                metadata.inline_audio_transcripts.clear();
            }
            let preserve_content = tokens <= remaining
                && content
                    .iter()
                    .all(|part| matches!(part, ContentItem::InputText { .. }));
            let mut item = ResponseItem::Message {
                status: None,
                encrypted_content: None,
                id: id.clone(),
                role: "user".to_owned(),
                content: if preserve_content {
                    content.clone()
                } else {
                    Vec::new()
                },
                phase: None,
                internal_chat_message_metadata_passthrough:
                    internal_chat_message_metadata_passthrough.clone(),
            };
            if !preserve_content {
                // Select text and its annotations by the same source index.
                // Do not clone discarded images/audio or infer their text's source.
                let metadata = internal_chat_message_metadata_passthrough.as_ref();
                let mut parts: Vec<_> = crate::event_mapping::user_input_parts(content)
                    .filter_map(|(index, part)| {
                        let ContentItem::InputText { text } = part else {
                            return None;
                        };
                        let kind = metadata
                            .and_then(|metadata| metadata.content_item_kinds.as_ref())
                            .and_then(|kinds| kinds.get(index))
                            .cloned()
                            .unwrap_or_else(|| ContentItemKind("unknown".to_string()));
                        let source = metadata
                            .and_then(|metadata| metadata.content_item_metadata.as_ref())
                            .and_then(|sources| sources.get(index))
                            .cloned()
                            .unwrap_or_default();
                        Some(AnnotatedContent::text(text, kind, source))
                    })
                    .collect();
                if parts.is_empty() {
                    // Preserve the existing empty-text fallback for media-only input.
                    parts.push(AnnotatedContent::new(
                        ContentItem::InputText {
                            text: String::new(),
                        },
                        ContentItemKind("unknown".to_string()),
                    ));
                }
                set_annotated_content(&mut item, truncate_annotated_text(parts, remaining));
            }
            if tokens > remaining
                && let Some(metadata) = &mut harness_metadata
            {
                metadata.mark_retained_sources_incomplete();
            }
            selected.insert(
                position,
                ResponseItemEnvelope {
                    item,
                    metadata: harness_metadata,
                },
            );
            remaining = remaining.saturating_sub(tokens);
        }
    }
    let mut remaining = extras.map_or(0, |extras| extras.messages);
    for (position, message) in annotated_user_messages(items).rev() {
        let tokens = approx_token_count(&message.message);
        let text_only = matches!(message.original, ResponseItem::Message { content, .. }
            if content.iter().all(|part| matches!(part, ContentItem::InputText { .. })));
        if selected.contains_key(&position) {
            continue;
        }
        // An older message must not outlive a newer one, which may correct it.
        if tokens > SHORT_MESSAGE_MAX_TOKENS || !text_only || tokens > remaining {
            break;
        }
        remaining -= tokens;
        selected.insert(position, items[position].clone());
    }
    active.retain(items, &mut selected);
    selected
}

struct CompactionResponse {
    response_id: String,
    output: Vec<ResponseItem>,
}

fn valid_stateless_summary(output: &[ResponseItem]) -> bool {
    output.iter().all(|item| match item {
        ResponseItem::Message { role, .. } => role == "assistant",
        ResponseItem::Reasoning { .. } => true,
        _ => false,
    }) && get_last_assistant_message_from_turn(output.iter())
        .is_some_and(|text| !text.trim().is_empty())
}

async fn drain_to_completed(
    request: &mut crate::hook_runtime::sampling::SamplingRequest,
    sess: &Arc<Session>,
    step_context: &Arc<StepContext>,
    client_session: &mut ModelClientSession,
    responses_metadata: &CodexResponsesMetadata,
    prompt: &Arc<Prompt>,
    phase: CompactionPhase,
) -> CodexResult<CompactionResponse> {
    let turn_context = step_context.turn.as_ref();
    let mut includes_reasoning = turn_context.model_info().use_responses_lite;
    let cancellation = &step_context.turn_cancellation;
    let mut stream = request
        .open(
            sess,
            step_context,
            &turn_context.model_info().slug,
            cancellation,
            client_session.open_model_response(
                prompt,
                turn_context.model_info(),
                &turn_context.session_telemetry,
                SamplingOptions {
                    reasoning_effort: sess
                        .reasoning_effort_for_request(
                            &turn_context.initial_settings,
                            RequestEffortUsage::Compaction,
                        )
                        .await,
                    reasoning_summary: turn_context.reasoning_summary(),
                    service_tier: turn_context.config.service_tier.clone(),
                    group_checked: false,
                },
                responses_metadata,
                // Rollout tracing currently models remote compaction only; local compaction streams
                // are left untraced until the reducer has a first-class local compaction lifecycle.
                &InferenceTraceContext::disabled(),
            ),
        )
        .or_cancel(cancellation)
        .await??;
    let mut output = Vec::new();
    loop {
        let Some(SamplingEvent { event, hook_output }) = stream.next_for_turn(cancellation).await
        else {
            return Err(CodexErr::Stream(
                "stream closed before response.completed".into(),
            ));
        };
        match event {
            // Keep each attempt isolated until the response completes successfully.
            Ok(ResponseEvent::OutputItemDone(item)) => output.push(item),
            Ok(ResponseEvent::ServerReasoningIncluded(included)) => {
                includes_reasoning = included;
            }
            Ok(ResponseEvent::RateLimits(snapshot)) => {
                sess.update_rate_limits(turn_context, snapshot).await;
            }
            Ok(ResponseEvent::Completed {
                response_id,
                token_usage,
                usage_metadata,
                ..
            }) => {
                // A tool-only or empty answer must never turn an older
                // assistant message into the new summary or poison replay.
                if turn_context.provider.info().is_stateless() && !valid_stateless_summary(&output)
                {
                    return Err(CodexErr::InvalidRequest(
                        "Local compaction requires a text summary without tool calls".into(),
                    ));
                }
                if !matches!(phase, CompactionPhase::PostTurn) {
                    for item in std::mem::take(&mut output) {
                        sess.record_annotated_conversation_items(
                            turn_context,
                            turn_context.model_info(),
                            vec![ResponseItemEnvelope {
                                item,
                                metadata: Some(CodexHarnessMetadata {
                                    compaction_output: true,
                                    ..Default::default()
                                }),
                            }],
                        )
                        .await;
                    }
                }
                sess.record_observed_response_completed(
                    turn_context,
                    /*sampling_settings*/ None,
                    &response_id,
                    token_usage.as_ref(),
                    usage_metadata.as_ref(),
                )
                .await;
                sess.update_token_usage_info(
                    turn_context,
                    crate::client_common::SamplingUsage {
                        provider: token_usage,
                        charge: hook_output,
                    },
                    includes_reasoning,
                )
                .await?;
                return Ok(CompactionResponse {
                    response_id,
                    output,
                });
            }
            Ok(_) => continue,
            Err(e) => {
                if let CodexErrorDetails::ResponseIncomplete(incomplete) = e.details() {
                    sess.record_incomplete_response_usage(
                        turn_context,
                        /*sampling_settings*/ None,
                        incomplete,
                        hook_output,
                    )
                    .await;
                    sess.send_token_count_event(turn_context).await;
                }
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
#[path = "compact_tests.rs"]
mod tests;
