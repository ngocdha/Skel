//! Settles completed responses and releases output according to the configured processing mode.

use crate::client_common::ChargePosting;
use crate::client_common::ResponseEvent;
use crate::client_common::SamplingEvent;
use crate::client_common::SamplingOutput;
use crate::client_common::sampling_output;
use crate::hook_runtime::sampling::SamplingAttempt;
use codex_api::ApiError;
use codex_hooks::ModelRequestHookEvent;
use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::ResponseIncompleteError;
use codex_protocol::error::Result;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc;

/// Held events that are not joined: items, their headers and status. Not one per token.
const MAX_HELD_EVENTS: usize = 65_535;
/// Text of all held deltas together. A whole answer is far below it. The old limit of 65,535
/// events of 400 bytes each took 26 MB to hold a quarter of a megabyte of text.
const MAX_HELD_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// The events of a response that wait for its end, in the order they came. A delta that
/// continues the event before it is joined onto that one, so a long answer is a few events.
pub(super) struct Held {
    events: Vec<ResponseEvent>,
    /// Bytes of delta text in `events`.
    text_bytes: usize,
    max_events: usize,
    max_text_bytes: usize,
}

impl Default for Held {
    fn default() -> Self {
        Self::with_limits(MAX_HELD_EVENTS, MAX_HELD_TEXT_BYTES)
    }
}

impl Held {
    pub(super) fn with_limits(max_events: usize, max_text_bytes: usize) -> Self {
        Self {
            events: Vec::new(),
            text_bytes: 0,
            max_events,
            max_text_bytes,
        }
    }

    /// Whether `event` can be held within both limits.
    pub(super) fn has_room(&self, event: &ResponseEvent) -> bool {
        let text = delta_text(event).map_or(0, str::len);
        if self.text_bytes.saturating_add(text) > self.max_text_bytes {
            return false;
        }
        self.events.len() < self.max_events
            || self.events.last().is_some_and(|last| joins(last, event))
    }

    pub(super) fn push(&mut self, event: ResponseEvent) {
        self.text_bytes += delta_text(&event).map_or(0, str::len);
        let rest = match self.events.last_mut() {
            Some(last) => join(last, event),
            None => Some(event),
        };
        self.events.extend(rest);
    }

    pub(super) fn take(&mut self) -> Vec<ResponseEvent> {
        self.text_bytes = 0;
        std::mem::take(&mut self.events)
    }
}

fn delta_text(event: &ResponseEvent) -> Option<&str> {
    match event {
        ResponseEvent::OutputTextDelta(delta)
        | ResponseEvent::ToolCallInputDelta { delta, .. }
        | ResponseEvent::ReasoningSummaryDelta { delta, .. }
        | ResponseEvent::ReasoningContentDelta { delta, .. } => Some(delta),
        _ => None,
    }
}

/// Whether `next` continues the text of `last`: the same kind of delta for the same part of the
/// same item. Text deltas name no item; an item's own events stand between those of two items.
fn joins(last: &ResponseEvent, next: &ResponseEvent) -> bool {
    match (last, next) {
        (ResponseEvent::OutputTextDelta(_), ResponseEvent::OutputTextDelta(_)) => true,
        (
            ResponseEvent::ReasoningContentDelta {
                content_index: last,
                ..
            },
            ResponseEvent::ReasoningContentDelta {
                content_index: next,
                ..
            },
        ) => last == next,
        (
            ResponseEvent::ReasoningSummaryDelta {
                summary_index: last,
                ..
            },
            ResponseEvent::ReasoningSummaryDelta {
                summary_index: next,
                ..
            },
        ) => last == next,
        (
            ResponseEvent::ToolCallInputDelta {
                item_id: last,
                call_id: last_call,
                ..
            },
            ResponseEvent::ToolCallInputDelta {
                item_id: next,
                call_id: next_call,
                ..
            },
        ) => last == next && last_call == next_call,
        _ => false,
    }
}

/// Append `next` to `last` when it continues it. Otherwise give `next` back unchanged.
pub(super) fn join(last: &mut ResponseEvent, next: ResponseEvent) -> Option<ResponseEvent> {
    if !joins(last, &next) {
        return Some(next);
    }
    let (ResponseEvent::OutputTextDelta(text)
    | ResponseEvent::ToolCallInputDelta { delta: text, .. }
    | ResponseEvent::ReasoningSummaryDelta { delta: text, .. }
    | ResponseEvent::ReasoningContentDelta { delta: text, .. }) = last
    else {
        return Some(next);
    };
    text.push_str(delta_text(&next).unwrap_or_default());
    None
}

/// What a response that cannot be held ends as. The same request would give the same answer, so
/// this is an incomplete response, which is not sent again, and not a broken stream, which is.
pub(super) fn too_large() -> ApiError {
    ApiError::ResponseIncomplete(Box::new(ResponseIncompleteError {
        reason: format!(
            "the response is too large to hold until it completes (over {} MiB of streamed \
             text, or {MAX_HELD_EVENTS} events); nothing of it was used",
            MAX_HELD_TEXT_BYTES / (1024 * 1024)
        ),
        response_id: None,
        partial_output: Vec::new(),
        // The response did not complete, so it reported no usage.
        token_usage: None,
    }))
}

#[derive(Default)]
pub(super) struct ResponseDelivery {
    attempt: Option<SamplingAttempt>,
    held: Held,
    wait_for_output: bool,
    pub(super) settlement_started: Arc<AtomicBool>,
    settlement: Option<(
        Arc<crate::session::session::Session>,
        Arc<crate::session::turn_context::TurnContext>,
    )>,
}

impl ResponseDelivery {
    pub(super) fn new(
        attempt: &mut Option<SamplingAttempt>,
        settlement: Option<(
            Arc<crate::session::session::Session>,
            Arc<crate::session::turn_context::TurnContext>,
        )>,
        wait_for_output: bool,
    ) -> Self {
        Self {
            attempt: attempt.take(),
            held: Held::default(),
            wait_for_output,
            settlement_started: Default::default(),
            settlement,
        }
    }

    pub(super) fn would_overflow(
        &self,
        event: &std::result::Result<ResponseEvent, ApiError>,
    ) -> bool {
        event
            .as_ref()
            .is_ok_and(|item| self.holds(item) && !self.held.has_room(item))
    }

    fn holds(&self, item: &ResponseEvent) -> bool {
        if self.wait_for_output && matches!(sampling_output(item), SamplingOutput::Provisional) {
            return true;
        }
        !matches!(
            item,
            ResponseEvent::Completed { .. } | ResponseEvent::SafetyBuffering(_)
        ) && self.settlement.as_ref().is_some_and(|(_, turn)| {
            turn.config.response_process_mode
                == codex_config::config_toml::ResponseProcessMode::AfterCompleteResponse
        })
    }

    /// Return false when the turn has stopped receiving this attempt's output.
    pub(super) async fn send_or_hold(
        &mut self,
        event: Result<ResponseEvent>,
        tx: &mpsc::Sender<SamplingEvent>,
    ) -> bool {
        let passthrough =
            self.attempt.is_none() && self.settlement.is_none() && !self.wait_for_output;
        if passthrough {
            return tx.send(event.into()).await.is_ok();
        }
        let report = match &event {
            Ok(ResponseEvent::Completed {
                response_id,
                token_usage,
                ..
            }) => ModelRequestHookEvent::completed(response_id, token_usage.as_ref()),
            Err(error) => ModelRequestHookEvent::failed(error),
            Ok(item) if self.holds(item) => {
                if let Ok(item) = event {
                    self.held.push(item);
                }
                return true;
            }
            Ok(item) => {
                if self.wait_for_output && matches!(sampling_output(item), SamplingOutput::Accepted)
                {
                    self.wait_for_output = false;
                    if !self.release_held(tx).await {
                        return false;
                    }
                }
                return tx.send(event.into()).await.is_ok();
            }
        };
        let hooks = self.attempt.as_mut().and_then(|attempt| {
            let owner = attempt.owner_cancellation.clone();
            attempt.start_post_hooks(report).map(|hooks| (owner, hooks))
        });
        let hook_output = if let Some((owner, hooks)) = hooks {
            tokio::select! {
                biased;
                () = tx.closed() => return false,
                () = owner.cancelled() => return false,
                output = hooks => output,
            }
        } else {
            Default::default()
        };
        self.attempt = None;
        let terminal = SamplingEvent {
            event,
            hook_output: crate::client_common::SamplingCharge {
                hooks: hook_output,
                ..Default::default()
            },
        };
        let released = self.release(terminal, tx).await;
        match released {
            Ok(delivered) => delivered,
            Err(error) => tx.send(Err(error).into()).await.is_ok(),
        }
    }

    async fn release(
        &mut self,
        mut terminal: SamplingEvent,
        tx: &mpsc::Sender<SamplingEvent>,
    ) -> Result<bool> {
        if self.settlement.is_some()
            && matches!(terminal.event, Ok(ResponseEvent::Completed { .. }))
        {
            self.settlement_started.store(true, Ordering::Release);
        }
        if let Some((session, turn)) = &self.settlement
            && let Ok(ResponseEvent::Completed { token_usage, .. }) = &terminal.event
        {
            let mut usage = crate::client_common::SamplingUsage {
                provider: token_usage.clone(),
                charge: std::mem::take(&mut terminal.hook_output),
            };
            usage.charge.posting = match session
                .record_rollout_budget_usage(&turn.sub_id, &usage)
                .await
            {
                Ok(()) => ChargePosting::Posted,
                Err(error)
                    if matches!(error.details(), CodexErrorDetails::SessionBudgetExceeded) =>
                {
                    ChargePosting::PostedTurnExhausted
                }
                Err(error) => return Err(error),
            };
            terminal.hook_output = usage.charge;
        }
        if terminal.event.is_ok() && !self.release_held(tx).await {
            return Ok(false);
        }
        Ok(tx.send(terminal).await.is_ok())
    }

    async fn release_held(&mut self, tx: &mpsc::Sender<SamplingEvent>) -> bool {
        for item in self.held.take() {
            if tx.send(Ok(item).into()).await.is_err() {
                return false;
            }
        }
        true
    }

    pub(super) async fn finish_eof(&mut self, tx: &mpsc::Sender<SamplingEvent>) {
        let Some(mut attempt) = self.attempt.take() else {
            return;
        };
        let owner = attempt.owner_cancellation.clone();
        if let Some(hooks) = attempt.start_post_hooks(ModelRequestHookEvent::failed(
            &CodexErr::Stream("stream closed before response.completed".into()),
        )) {
            tokio::select! {
                biased;
                () = tx.closed() => {}
                () = owner.cancelled() => {}
                _ = hooks => {}
            }
        }
    }
}

#[cfg(test)]
#[path = "response_delivery_tests.rs"]
mod tests;
