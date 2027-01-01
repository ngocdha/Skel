//! Shared retry and transport fallback decisions for Responses requests.
//! Required compaction shares sampling's retry policy. Optional post-turn work stays bounded.
//! Content-filter guidance is recorded for sampling requests before retry decisions.
//! Server advice controls timing without extending configured retry limits.
//! Skel's validated routes also wait out a busy server that gave no advice, on a slower schedule.

use std::time::Duration;

use crate::client::ModelClientSession;
use crate::context::ContentFilterGuidance;
use crate::context::ContextualUserFragment;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::util::backoff;
use chrono::DateTime;
use chrono::DurationRound;
use chrono::TimeDelta;
use chrono::Utc;
use codex_analytics::CompactionPhase;
use codex_client::RetryOperation;
use codex_config::config_toml::ResponseProcessMode;
use codex_features::Feature;
use codex_http_client::RetryAfter;
use codex_model_provider_info::WireApi;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrKind;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::CodexErrorSubreason;
use codex_protocol::error::IncompleteKind;
use codex_protocol::error::status_words;
use codex_protocol::protocol::ErrorEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::StreamErrorEvent;
use codex_protocol::protocol::WarningEvent;
use http::StatusCode;
use rand::Rng;
use tokio::time::Instant;
use tracing::warn;

const LONG_RETRY_WAIT: Duration = Duration::from_secs(10);
const INITIAL_CONNECTION_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_CONNECTION_RETRY_DELAY: Duration = Duration::from_secs(60);
const MAX_POST_TURN_REMOTE_COMPACTION_RETRIES: u64 = 2;
/// How often one step asks again for an answer on Chat that broke off. What came of each is paid for.
const MAX_BROKEN_ANSWERS: u64 = 3;
/// The first wait for a busy server that gave no delay, on Skel's validated routes. Each later
/// wait is twice the one before.
const BUSY_FIRST_WAIT: Duration = Duration::from_secs(1);
/// The longest of those waits.
const BUSY_MAX_WAIT: Duration = Duration::from_secs(30);
/// How often a busy server is asked again where [`Config::outlasts_busy_server`] is set. With those
/// waits this takes about two minutes, and the four retries of any other route take 15 seconds.
///
/// [`Config::outlasts_busy_server`]: crate::config::Config::outlasts_busy_server
const OUTLASTING_RETRIES: u64 = 8;
/// After so much waiting in a step only the usual number of retries is left, as where the server
/// asks for a minute each time.
const OUTLASTING_WAIT: Duration = Duration::from_secs(2 * 60);
/// How much shorter or longer a wait is by chance.
const BUSY_JITTER: std::ops::Range<f64> = 0.9..1.1;
/// The longest wait a server may ask for on Skel's validated routes. A `Retry-After` beyond it
/// is not slept: the turn ends at once and says when to try again. Five minutes still covers a
/// rate-limit window that resets every minute, and an hour's wait should not look like work.
pub(crate) const MAX_SERVER_WAIT: Duration = Duration::from_secs(5 * 60);

/// How often a step's request had been sent again when one of Skel's routes gave it up. The
/// turn keeps this for the words of its error.
pub(crate) struct Retried(pub(crate) u64);

#[derive(Debug, Clone, Copy)]
pub(crate) enum ResponsesStreamRequest {
    Sampling,
    LocalCompaction(CompactionPhase),
    RemoteCompactionV2(CompactionPhase),
}

pub(crate) fn terminal_error_event(
    turn_context: &TurnContext,
    err: &CodexErr,
    message_prefix: Option<String>,
) -> ErrorEvent {
    if turn_context.provider.info().has_validated_route() {
        return validated_route_error_event(turn_context, err, message_prefix);
    }
    let mut error_event = err.to_error_event(message_prefix);
    if let CodexErrorDetails::RetryLimit(limit) = err.details()
        && limit.status == StatusCode::TOO_MANY_REQUESTS
    {
        // This message is replayed on resume, so keep the deadline independent of display time.
        if let Some(retry_at) = retry_time(err) {
            error_event.message.push_str(&try_again_at(retry_at));
        } else {
            error_event.message.push_str(RETRY_LATER);
        }
    }
    error_event
}

const RETRY_LATER: &str =
    ". Try again later. If this keeps happening, check your provider's rate limits.";

/// When the server said to come back, if that is still ahead, to the second above it.
fn retry_time(err: &CodexErr) -> Option<DateTime<Utc>> {
    let delay = err.server_retry_delay().filter(|delay| !delay.is_zero())?;
    let delay = TimeDelta::from_std(delay).ok()?;
    let deadline = Utc::now().checked_add_signed(delay)?;
    deadline.duration_round_up(TimeDelta::seconds(1)).ok()
}

fn try_again_at(retry_at: DateTime<Utc>) -> String {
    format!(
        ". Try again at {}.",
        retry_at.format("%Y-%m-%d %H:%M:%S UTC")
    )
}

/// The error that ends a turn on one of Skel's routes. A 429 is said as the status it is, with
/// how often the request was sent again: "exceeded retry limit" is false where nothing was. Any
/// busy server that named a time has it passed on.
fn validated_route_error_event(
    turn_context: &TurnContext,
    err: &CodexErr,
    message_prefix: Option<String>,
) -> ErrorEvent {
    let mut error_event = err.to_error_event(/*message_prefix*/ None);
    let too_many = matches!(
        err.details(),
        CodexErrorDetails::RetryLimit(limit) if limit.status == StatusCode::TOO_MANY_REQUESTS
    );
    if too_many {
        let retried = turn_context.extension_data.get::<Retried>();
        let after = match retried.map_or(0, |retried| retried.0) {
            0 => String::new(),
            1 => " after 1 retry".to_string(),
            retries => format!(" after {retries} retries"),
        };
        error_event.message = format!("{}{after}", said(err));
    }
    if let Some(prefix) = message_prefix {
        error_event.message = format!("{prefix}: {}", error_event.message);
    }
    // A refusal is final whenever the server says to come back.
    let can_wait = !is_refused(err) && err.retry_delay(/*retry_count*/ 1).is_some();
    if can_wait && let Some(retry_at) = retry_time(err) {
        error_event.message.push_str(&try_again_at(retry_at));
        error_event.retry_at = Some(retry_at.timestamp());
    } else if too_many {
        error_event.message.push_str(RETRY_LATER);
    } else if let CodexErrorDetails::UsageLimitReached(limit) = err.details() {
        // Its own words name the time already.
        error_event.retry_at = limit.resets_at.map(|resets_at| resets_at.timestamp());
    }
    error_event
}

/// An error in words, for a route of Skel's.
fn said(err: &CodexErr) -> String {
    match err.details() {
        CodexErrorDetails::RetryLimit(limit) if limit.status == StatusCode::TOO_MANY_REQUESTS => {
            let id = limit.request_id.as_ref();
            let id = id.map(|id| format!(", request id: {id}"));
            format!(
                "the server answered {}{}",
                status_words(limit.status),
                id.unwrap_or_default()
            )
        }
        CodexErrorDetails::ResponseIncomplete(cut) if is_broken(err) => {
            let why = cut.reason.trim_start_matches("Chat Completions: ");
            format!("the answer broke off: {why}")
        }
        _ => err.to_string(),
    }
}

/// An answer on Chat whose stream broke, and that another request can get whole.
fn is_broken(err: &CodexErr) -> bool {
    matches!(err.details(), CodexErrorDetails::ResponseIncomplete(cut) if cut.kind == IncompleteKind::Broken)
}

/// A new generation cannot repair a terminal provider response or settle the
/// previous attempt's bill. Preserve these outcomes across transport retries,
/// same-turn steering, and compaction's fallback to another model.
pub(crate) fn is_terminal_sampling_outcome(error: &CodexErr) -> bool {
    if is_broken(error) {
        return false;
    }
    matches!(
        error.details(),
        CodexErrorDetails::ResponseIncomplete(_)
            | CodexErrorDetails::UsageAccountingFailed(_)
            | CodexErrorDetails::SessionBudgetExceeded
            | CodexErrorDetails::APISpendLimitExceeded(_)
            | CodexErrorDetails::GatewaySpendLimitExceeded { .. }
            | CodexErrorDetails::InferenceHookDenied { .. }
    )
}

pub(crate) struct ResponsesStreamRetryState {
    retries: u64,
    /// Those of them that followed an answer on Chat which broke off.
    broken_answers: u64,
    /// The retries after a busy server that is outlasted, and how long they waited. They have a limit
    /// of their own, so that a connection that breaks once it answers again can still be mended.
    busy_retries: u64,
    busy_waited: Duration,
    connection_retries: u64,
    connection_retry_delay: Duration,
}

impl Default for ResponsesStreamRetryState {
    fn default() -> Self {
        Self {
            retries: 0,
            broken_answers: 0,
            busy_retries: 0,
            busy_waited: Duration::ZERO,
            connection_retries: 0,
            connection_retry_delay: INITIAL_CONNECTION_RETRY_DELAY,
        }
    }
}

/// Server retry advice retained after stream retries are exhausted. The turn ID
/// prevents a reused Guardian session from applying advice from an earlier review.
pub(crate) struct ExhaustedResponseRetry {
    pub(crate) turn_id: String,
    pub(crate) retry_at: Option<tokio::time::Instant>,
}

/// Returns `Ok(())` when the caller should retry the request loop, or the original error when
/// it is terminal or the retry budget is exhausted.
#[tracing::instrument(level = "trace", skip_all, fields(request = ?request))]
pub(crate) async fn handle_response_stream_error(
    retry_state: &mut ResponsesStreamRetryState,
    err: CodexErr,
    client_session: &mut ModelClientSession,
    sess: &Session,
    step_context: &StepContext,
    request: ResponsesStreamRequest,
) -> Result<(), CodexErr> {
    let turn_context = &step_context.turn;
    let provider = turn_context.provider.info();
    let chat = provider.wire_api == WireApi::Chat;
    // Skel marks the routes it validated at startup. Provider-specific auth
    // recovery has already run. Reopening with identical credentials cannot
    // fix a terminal rejection. Leave the stock retry policy unchanged.
    let validated = provider.has_validated_route();
    if validated && is_refused(&err) {
        return Err(err);
    }
    // Waiting does not refill a balance. Say so in place of a rate limit.
    if validated && err.subreason() == Some(CodexErrorSubreason::BalanceExhausted) {
        return Err(CodexErr::QuotaExceeded);
    }
    // An answer that broke off is asked for again only if nothing came of it. Core
    // gets one from Skel's routes once it is whole, so no call of it has started and
    // no part of it is in the history. A summary is never used before its end.
    let broken = is_broken(&err);
    let used_as_it_comes = matches!(request, ResponsesStreamRequest::Sampling)
        && turn_context.config.response_process_mode == ResponseProcessMode::Streaming;
    if broken && used_as_it_comes {
        return Err(err);
    }
    // Other Chat stream failures are terminal after opening, but for a rate limit or
    // an overload that came before any output, which the decoder gives as a
    // `RateLimitExceeded`. Only retry that and transient opening errors, with no
    // Responses guidance or transport switching. `Stream` is an opening error here:
    // the server closed a kept connection just as the request went out on it.
    if chat
        && !broken
        && !matches!(
            err.details(),
            CodexErrorDetails::ConnectionFailed(_)
                | CodexErrorDetails::Stream(_)
                | CodexErrorDetails::Timeout
                | CodexErrorDetails::RequestTimeout
                | CodexErrorDetails::ServerOverloaded
                | CodexErrorDetails::PolicyCapacityUnavailable
                | CodexErrorDetails::RateLimitExceeded(_)
                | CodexErrorDetails::InternalServerError
        )
        && !matches!(err.http_status_code_value(), Some(408 | 429 | 500..=599))
    {
        return Err(err);
    }
    if matches!(request, ResponsesStreamRequest::Sampling)
        && matches!(err.details(), CodexErrorDetails::ContentFilter)
    {
        let model_info = &step_context.settings.model_info;
        let guidance = ContentFilterGuidance {
            text: codex_prompts::ResolvedModelMessages::from_model(model_info)
                .content_filter_guidance()
                .to_string(),
        };
        sess.record_conversation_items(
            turn_context,
            model_info,
            &[ContextualUserFragment::into(guidance)],
        )
        .await;
    }
    let (operation, phase) = match request {
        ResponsesStreamRequest::Sampling => (RetryOperation::Sampling, None),
        ResponsesStreamRequest::LocalCompaction(phase) => {
            (RetryOperation::LocalCompaction, Some(phase))
        }
        ResponsesStreamRequest::RemoteCompactionV2(phase) => {
            (RetryOperation::RemoteCompactionV2, Some(phase))
        }
    };
    let outlasts = validated && turn_context.config.outlasts_busy_server && says_it_is_busy(&err);
    let retries = match outlasts {
        true => retry_state.busy_retries,
        false => retry_state.retries,
    };
    let retry_count = retries.saturating_add(1);
    let mut retry_after = err.retry_after();
    let delay = if validated {
        // `Retry-After: 0` or a date that has passed does not say when a server is ready again. Nor
        // does one that is to be outlasted and names a second each time: Skel's own wait is longer.
        let least = match outlasts {
            true => busy_delay_with(retry_count, BUSY_JITTER.start),
            false => Duration::ZERO,
        };
        retry_after = retry_after.filter(|advice| advice.remaining_delay() > least);
        validated_route_delay(&err, retry_after, retry_count)
    } else {
        err.retry_delay(retry_count)
    };
    let Some(delay) = delay else {
        if validated {
            turn_context.extension_data.insert(Retried(retries));
        }
        return Err(err);
    };

    let post_turn = matches!(phase, Some(CompactionPhase::PostTurn));
    if !chat
        && turn_context
            .config
            .features
            .enabled(Feature::UnboundedConnectionRetries)
        && !post_turn
        && matches!(err.details(), CodexErrorDetails::ConnectionFailed(_))
        && !turn_context.session_source.is_internal()
        && !turn_context.provider.info().is_amazon_bedrock()
    {
        let retry_delay = retry_state.connection_retry_delay;
        warn!(
            turn_id = %turn_context.sub_id,
            error = %err,
            ?retry_delay,
            "stream connection failed; waiting to retry"
        );
        sess.notify_stream_error(turn_context, "Reconnecting... waiting for network", err)
            .await;
        retry_state.connection_retries = retry_state.connection_retries.saturating_add(1);
        codex_client::record_retry!(retry_state.connection_retries, retry_delay, operation);
        tokio::time::sleep(retry_delay).await;
        retry_state.connection_retry_delay = retry_delay
            .saturating_mul(2)
            .min(MAX_CONNECTION_RETRY_DELAY);
        return Ok(());
    }

    let mut max_retries = turn_context.provider.info().stream_max_retries();
    if post_turn && matches!(request, ResponsesStreamRequest::RemoteCompactionV2(_)) {
        max_retries = max_retries.min(MAX_POST_TURN_REMOTE_COMPACTION_RETRIES);
    }
    if broken {
        let left = MAX_BROKEN_ANSWERS.saturating_sub(retry_state.broken_answers);
        max_retries = max_retries.min(retries.saturating_add(left));
    }
    // It may be the WebSocket that is refused, so that is left no later than without outlasting.
    let websocket_retries = max_retries;
    if outlasts && retry_state.busy_waited < OUTLASTING_WAIT {
        max_retries = max_retries.max(OUTLASTING_RETRIES);
    }
    let requires_http_fallback = !chat && err.requires_http_fallback();
    let switched = !chat
        && (requires_http_fallback || retries >= websocket_retries)
        && client_session.try_switch_fallback_transport(&turn_context.session_telemetry, &err);
    if switched {
        // Changing transport must not bypass the server's retry deadline, a short one included.
        if let Some(retry_after) = err.retry_after() {
            tokio::time::sleep_until(retry_after.deadline()).await;
        }
        sess.send_event(
            turn_context,
            EventMsg::Warning(WarningEvent {
                message: format!("Falling back from WebSockets to HTTPS transport. {err:#}"),
            }),
        )
        .await;
    }
    // Another request can already have switched this session to HTTP.
    if switched || requires_http_fallback {
        retry_state.retries = 0;
        return Ok(());
    }

    if retries < max_retries {
        match outlasts {
            true => retry_state.busy_retries = retry_count,
            false => retry_state.retries = retry_count,
        }
        retry_state.broken_answers += u64::from(broken);
        log_retry(request, turn_context, &err, retry_count, max_retries, delay);

        // Keep quick reconnects quiet. Explain long server-directed waits before sleeping.
        let first_websocket_retry =
            retry_count == 1 && sess.services.model_client.responses_websocket_enabled();
        let long_first_wait =
            first_websocket_retry && should_report_first_websocket_retry(&err, delay);
        if validated {
            // Skel sorts the retry by the error itself, and reads no limit into a 429.
            sess.send_event(
                turn_context,
                EventMsg::StreamError(StreamErrorEvent {
                    message: format!("Reconnecting... {retry_count}/{max_retries}"),
                    codex_error_info: Some(err.to_codex_protocol_error()),
                    additional_details: Some(said(&err)),
                    // What is left of the server's wait, or the local one that starts now.
                    retry_delay_ms: Some(
                        retry_after
                            .map_or(delay, RetryAfter::remaining_delay)
                            .as_millis() as u64,
                    ),
                    retry_attempt: Some(retry_count),
                    retry_limit: Some(max_retries),
                }),
            )
            .await;
        } else if long_first_wait && matches!(err.details(), CodexErrorDetails::ServerOverloaded) {
            // The normal disconnect notice retains HTTP 429, but loses typed overloads.
            sess.send_event(
                turn_context,
                EventMsg::StreamError(StreamErrorEvent {
                    message: format!("Reconnecting... {retry_count}/{max_retries}"),
                    codex_error_info: Some(err.to_codex_protocol_error()),
                    additional_details: Some(err.to_string()),
                    retry_delay_ms: None,
                    retry_attempt: None,
                    retry_limit: None,
                }),
            )
            .await;
        } else if !first_websocket_retry || long_first_wait || cfg!(debug_assertions) {
            sess.notify_stream_error(
                turn_context,
                format!("Reconnecting... {retry_count}/{max_retries}"),
                err,
            )
            .await;
        }
        // Use one clock sample so local backoff telemetry retains the selected delay.
        let now = Instant::now();
        let retry_at = retry_after.map(RetryAfter::deadline).unwrap_or(now + delay);
        let delay = retry_at.saturating_duration_since(now);
        if outlasts {
            retry_state.busy_waited += delay;
        }
        codex_client::record_retry!(retry_count, delay, operation);
        tokio::time::sleep_until(retry_at).await;
        return Ok(());
    }

    if validated {
        turn_context.extension_data.insert(Retried(retries));
    }
    sess.services
        .thread_extension_data
        .insert(ExhaustedResponseRetry {
            turn_id: turn_context.sub_id.clone(),
            retry_at: retry_after.map(RetryAfter::deadline),
        });
    Err(err)
}

/// How long one of Skel's validated routes waits before it sends the request again, or `None`
/// to end the turn. Stock Codex ends a 429 or an overload that comes without advice, because
/// with OpenAI that usually means a quota. Another company's server, or one on this device, is
/// usually just busy, so here these wait and try again. The caller's retry limit still bounds it.
///
/// The stock backoff starts at 200 ms, which suits a dropped stream and outlasts no overload. A
/// busy server that gave no delay gets the slower [`busy_delay`]. Other errors keep the stock one.
///
/// A server may ask for at most [`MAX_SERVER_WAIT`]. A longer wait ends the turn. `advice` is
/// what it asked for, if that is still ahead: without a wait the retries would be gone at once.
fn validated_route_delay(
    err: &CodexErr,
    advice: Option<RetryAfter>,
    retry_count: u64,
) -> Option<Duration> {
    if advice.is_none() && is_busy(err) {
        return Some(busy_delay(retry_count));
    }
    let delay = err.retry_delay(retry_count)?;
    match advice {
        Some(_) => (delay <= MAX_SERVER_WAIT).then_some(delay),
        None => Some(backoff(retry_count)),
    }
}

/// The server refused the request, and would refuse the same one again.
fn is_refused(err: &CodexErr) -> bool {
    matches!(
        err.http_status_code_value(),
        Some(400 | 401 | 402 | 403 | 404 | 422)
    )
}

/// About 1, 2, 4, 8, 16 and then 30 seconds for the first and later retries, each up to a tenth
/// shorter or longer, so that sessions that failed together do not all come back together.
fn busy_delay(retry_count: u64) -> Duration {
    busy_delay_with(retry_count, rand::rng().random_range(BUSY_JITTER))
}

fn busy_delay_with(retry_count: u64, jitter: f64) -> Duration {
    let doublings = retry_count.saturating_sub(1).min(16) as u32;
    let wait = BUSY_FIRST_WAIT.saturating_mul(1 << doublings);
    wait.min(BUSY_MAX_WAIT).mul_f64(jitter).min(BUSY_MAX_WAIT)
}

/// A server that has too much to do or was asked too often: waiting can help. Quota, spend
/// limit, key and request errors are other variants, and stay final.
fn is_busy(err: &CodexErr) -> bool {
    let busy =
        |status: StatusCode| status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
    match err.details() {
        CodexErrorDetails::ServerOverloaded
        | CodexErrorDetails::PolicyCapacityUnavailable
        | CodexErrorDetails::RateLimitExceeded(_)
        | CodexErrorDetails::InternalServerError => true,
        CodexErrorDetails::RetryLimit(limit) => busy(limit.status),
        CodexErrorDetails::UnexpectedStatus(response) => busy(response.status),
        _ => false,
    }
}

/// A server that says itself that it has too much to do, which can take it minutes. Another 5xx may
/// well mean that it fails at this very request.
fn says_it_is_busy(err: &CodexErr) -> bool {
    matches!(
        err.details(),
        CodexErrorDetails::ServerOverloaded
            | CodexErrorDetails::PolicyCapacityUnavailable
            | CodexErrorDetails::RateLimitExceeded(_)
    ) || matches!(err.http_status_code_value(), Some(429 | 503 | 529))
}

fn should_report_first_websocket_retry(err: &CodexErr, delay: Duration) -> bool {
    err.retry_after().is_some()
        && delay >= LONG_RETRY_WAIT
        && match err.details() {
            CodexErrorDetails::ServerOverloaded => true,
            CodexErrorDetails::RetryLimit(limit) => limit.status == StatusCode::TOO_MANY_REQUESTS,
            _ => false,
        }
}

fn log_retry(
    request: ResponsesStreamRequest,
    turn_context: &TurnContext,
    err: &CodexErr,
    retries: u64,
    max_retries: u64,
    delay: Duration,
) {
    let error_kind: &'static str = CodexErrKind::from(err).into();
    warn!(
        turn_id = %turn_context.sub_id,
        ?request,
        retries,
        max_retries,
        ?delay,
        error_kind,
        http_status_code = err.http_status_code_value(),
        "retrying response stream"
    );
}

#[cfg(test)]
#[path = "responses_retry_tests.rs"]
mod tests;
