//! Decides whether a Responses stream is a complete answer that may be acted on.
//! The inherited decoder skips what it cannot read and treats an interruption as
//! a request to continue. Skel releases tool calls and installs summaries only
//! after this check has seen every output item and a consistent terminal event.
use super::responses::ResponsesEventError;
use super::responses::ResponsesStreamEvent;
use super::responses::incomplete_error;
use super::responses::process_responses_event;
use crate::common::ResponseEvent;
use codex_protocol::models::ResponseItem;
use serde_json::Value;
use std::collections::BTreeMap;
use std::collections::HashMap;

/// One response's progress. A fault is held until the terminal event so that its
/// token usage is still reported. The stream can never complete after a fault.
#[derive(Default)]
pub(crate) struct OutputCheck {
    strict: bool,
    created: bool,
    response_id: Option<String>,
    /// Announced calls not yet finished, by call ID: their type and count.
    open_calls: HashMap<String, (String, usize)>,
    finished_calls: BTreeMap<String, String>,
    fault: Option<&'static str>,
}

impl OutputCheck {
    pub(crate) fn new(strict: bool) -> Self {
        Self {
            strict,
            ..Default::default()
        }
    }

    pub(crate) fn is_strict(&self) -> bool {
        self.strict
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
                // A restarted upstream would splice two generations together.
                if std::mem::replace(&mut self.created, true) {
                    self.fail("second response.created");
                }
                self.response_id = text(event.response.as_ref(), "id").map(str::to_owned);
                false
            }
            "response.output_item.added" => {
                if let Some(kind) = call_kind(event.item.as_ref()) {
                    match text(event.item.as_ref(), "call_id") {
                        Some(id) => {
                            let entry = self
                                .open_calls
                                .entry(id.to_owned())
                                .or_insert_with(|| (kind.to_owned(), 0));
                            entry.1 += 1;
                            if entry.0 != kind {
                                self.fail("tool call changed type");
                            }
                        }
                        None => self.fail("unreadable output item"),
                    }
                }
                false
            }
            "response.output_item.done" => {
                let item = event.item.as_ref();
                if let Some(kind) = call_kind(item)
                    && let Some(id) = text(item, "call_id")
                {
                    // Compatible servers may finish a call they never announced.
                    if let Some((announced, count)) = self.open_calls.get_mut(id) {
                        let changed = announced != kind;
                        *count -= 1;
                        if *count == 0 {
                            self.open_calls.remove(id);
                        }
                        if changed {
                            self.fail("tool call changed type");
                        }
                    }
                    if self
                        .finished_calls
                        .insert(id.to_owned(), kind.to_owned())
                        .is_some()
                    {
                        self.fail("duplicate tool call");
                    }
                }
                if text(item, "status").is_some_and(|status| status != "completed") {
                    self.fail("unfinished output item");
                }
                let kind = text(item, "type").unwrap_or_default();
                // Skel dispatches only function and custom tool calls. Running
                // those while dropping another kind would run part of a group.
                if kind == "local_shell_call" {
                    self.fail("unsupported tool call");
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
        let unknown_call = item_done
            && text(event.item.as_ref(), "type").is_some_and(|kind| kind.ends_with("_call"));
        let decoded = process_responses_event(event)?;
        if unknown_call
            && matches!(
                &decoded,
                Some(ResponseEvent::OutputItemDone(ResponseItem::Other))
            )
        {
            self.fail("unsupported tool call");
        }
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
            if response.is_none() {
                self.fail("completion without a response");
            }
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
            if !self.open_calls.is_empty() {
                self.fail("unfinished tool call");
            }
            // Compatible servers may omit the final output or leave it empty.
            if let Some(output) = response
                .and_then(|response| response.get("output"))
                .and_then(Value::as_array)
                .filter(|output| !output.is_empty())
            {
                let mut listed = BTreeMap::new();
                for item in output {
                    if let Some(kind) = call_kind(Some(item)) {
                        if text(Some(item), "status").is_some_and(|status| status != "completed") {
                            self.fail("unfinished output item");
                            continue;
                        }
                        match text(Some(item), "call_id") {
                            Some(id) => {
                                if listed.insert(id.to_owned(), kind.to_owned()).is_some() {
                                    self.fail("final output differs from the stream");
                                }
                            }
                            None => self.fail("final output differs from the stream"),
                        }
                    } else if let Some(reason) = other_call_fault(item) {
                        self.fail(reason);
                    }
                }
                if listed != self.finished_calls {
                    self.fail("final output differs from the stream");
                }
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

/// Applies the stream's rule for a call Skel does not dispatch to an item of
/// the final output, so both checks accept and refuse the same items: a
/// `local_shell_call`, or a `*_call` that decodes to no known item, is
/// unsupported, and one that does not decode at all is unreadable.
fn other_call_fault(item: &Value) -> Option<&'static str> {
    let kind = text(Some(item), "type")?;
    if kind == "local_shell_call" {
        return Some("unsupported tool call");
    }
    if !kind.ends_with("_call") {
        return None;
    }
    match serde_json::from_value::<ResponseItem>(item.clone()) {
        Ok(ResponseItem::Other) => Some("unsupported tool call"),
        Ok(_) => None,
        Err(_) => Some("unreadable output item"),
    }
}

fn call_kind(item: Option<&Value>) -> Option<&str> {
    text(item, "type").filter(|kind| matches!(*kind, "function_call" | "custom_tool_call"))
}

#[cfg(test)]
#[path = "output_check_tests.rs"]
mod tests;
