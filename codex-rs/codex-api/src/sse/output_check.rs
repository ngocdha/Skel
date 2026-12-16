//! Decides whether a Responses stream is a complete answer that may be acted on.
//! The inherited decoder skips what it cannot read and treats an interruption as
//! a request to continue. Skel releases tool calls and installs summaries only
//! after this check has seen every output item and a consistent terminal event.
use super::responses::ResponsesEventError;
use super::responses::ResponsesStreamEvent;
use super::responses::incomplete_error;
use super::responses::process_responses_event;
use crate::common::ResponseEvent;
use serde_json::Value;

/// One response's progress. A fault is held until the terminal event so that its
/// token usage is still reported. The stream can never complete after a fault.
#[derive(Default)]
pub(crate) struct OutputCheck {
    strict: bool,
    response_id: Option<String>,
    open_calls: usize,
    fault: Option<&'static str>,
}

impl OutputCheck {
    pub(crate) fn new(strict: bool) -> Self {
        Self {
            strict,
            ..Default::default()
        }
    }

    /// Record an event that failed to decode. Only valid JSON naming an event
    /// that cannot carry output or end the response may be skipped.
    pub(crate) fn undecodable(&mut self, data: &str) {
        let skippable = serde_json::from_str::<Value>(data).is_ok_and(|event| {
            event
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| {
                    !matches!(
                        kind,
                        "error"
                            | "response.created"
                            | "response.output_item.added"
                            | "response.output_item.done"
                            | "response.completed"
                            | "response.incomplete"
                            | "response.failed"
                    )
                })
        });
        if self.strict && !skippable {
            self.fail("unreadable stream event");
        }
    }

    pub(crate) fn process(
        &mut self,
        event: ResponsesStreamEvent,
    ) -> Result<Option<ResponseEvent>, ResponsesEventError> {
        if !self.strict {
            return process_responses_event(event);
        }
        let item_done = match event.kind() {
            "response.created" => {
                self.response_id = text(event.response.as_ref(), "id").map(str::to_owned);
                false
            }
            "response.output_item.added" => {
                self.open_calls += usize::from(is_call(event.item.as_ref()));
                false
            }
            "response.output_item.done" => {
                if is_call(event.item.as_ref()) {
                    self.open_calls = self.open_calls.saturating_sub(1);
                }
                if matches!(
                    text(event.item.as_ref(), "status"),
                    Some("incomplete" | "in_progress")
                ) {
                    self.fail("unfinished output item");
                }
                true
            }
            "response.completed" | "response.incomplete" => {
                self.finish(event.kind(), event.response.as_ref())?;
                false
            }
            _ => false,
        };
        let is_error = event.kind() == "error";
        let decoded = process_responses_event(event)?;
        if decoded.is_none() && (item_done || is_error) {
            self.fail(if is_error {
                "unrecognized provider error"
            } else {
                "unreadable output item"
            });
        }
        // Nothing that follows a fault can be used, so keep it out of history.
        Ok(decoded.filter(|_| !item_done || self.fault.is_none()))
    }

    fn finish(&mut self, kind: &str, response: Option<&Value>) -> Result<(), ResponsesEventError> {
        if kind == "response.incomplete" {
            // The decoder already rejects every other reason.
            let details = response.and_then(|response| response.get("incomplete_details"));
            if text(details, "reason") == Some("interrupted") {
                self.fail("interrupted");
            }
        } else {
            // Compatible servers may omit the status and the first event's ID.
            if text(response, "status").is_some_and(|status| status != "completed") {
                self.fail("unfinished response");
            }
            if let (Some(created), Some(completed)) =
                (self.response_id.as_deref(), text(response, "id"))
                && created != completed
            {
                self.fail("response ID changed");
            }
            if self.open_calls > 0 {
                self.fail("unfinished tool call");
            }
        }
        match self.fault {
            Some(reason) => Err(ResponsesEventError::Api(incomplete_error(response, reason))),
            None => Ok(()),
        }
    }

    fn fail(&mut self, reason: &'static str) {
        self.fault.get_or_insert(reason);
    }
}

fn text<'a>(value: Option<&'a Value>, key: &str) -> Option<&'a str> {
    value?.get(key)?.as_str()
}

fn is_call(item: Option<&Value>) -> bool {
    matches!(
        text(item, "type"),
        Some("function_call" | "custom_tool_call")
    )
}

#[cfg(test)]
#[path = "output_check_tests.rs"]
mod tests;
