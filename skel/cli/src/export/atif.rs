//! A session as a trajectory in ATIF, the format in which Harbor's benchmarks keep what an agent did:
//! <https://www.harborframework.com/docs/agents/trajectory-format>.
//!
//! It is made from the record, so it is there for a run that was cut off too. An answer of the model
//! is one step, with its thought, its text, its calls and their results.

use std::path::Path;

use anyhow::ensure;
use codex_protocol::models::ContentItem;
use codex_protocol::models::ReasoningItemContent;
use codex_protocol::models::ReasoningItemReasoningSummary;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::SessionMetaLine;
use codex_protocol::protocol::TokenUsage;
use codex_rollout::RolloutItem;
use serde_json::Value;
use serde_json::json;

/// The trajectory of the session on record in `file`.
pub async fn read(file: &Path, meta: &SessionMetaLine) -> anyhow::Result<String> {
    let mut lines = codex_rollout::open_rollout_line_reader(file).await?;
    let mut run = Run::default();
    if let Some(base) = &meta.meta.base_instructions {
        run.say("system", &meta.meta.timestamp, &base.text);
    }
    while let Some(line) = lines.next_line().await? {
        if let Ok(line) = codex_rollout::parse_rollout_line(&line) {
            run.take(&line.timestamp, line.item);
        }
    }
    let version = &meta.meta.cli_version;
    let whole = run.finish(&meta.meta.id.to_string(), version)?;
    Ok(format!("{}\n", serde_json::to_string_pretty(&whole)?))
}

/// One answer of the model.
#[derive(Default)]
struct Answer {
    timestamp: String,
    model: Option<String>,
    effort: Option<String>,
    thought: Vec<String>,
    text: Vec<String>,
    /// The ID, the name and the arguments of each call.
    calls: Vec<(String, String, Value)>,
    results: Vec<(String, String)>,
    usage: Option<TokenUsage>,
}

enum Step {
    /// Who said it, when and what.
    Said(&'static str, String, String),
    Answer(Answer),
}

#[derive(Default)]
struct Run {
    steps: Vec<Step>,
    /// Whether the last step is an answer that can still get more.
    open: bool,
    /// The step of the tool journal that the calls of the open answer belong to.
    journal: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    total: TokenUsage,
}

impl Run {
    fn say(&mut self, who: &'static str, when: &str, text: &str) {
        self.open = false;
        if !text.trim().is_empty() {
            self.steps
                .push(Step::Said(who, when.to_owned(), text.to_owned()));
        }
    }

    /// The open answer, or a new one if there is none or `new` says that it is over.
    fn answer(&mut self, when: &str, new: impl Fn(&Answer) -> bool) -> &mut Answer {
        let goes_on =
            self.open && matches!(self.steps.last(), Some(Step::Answer(last)) if !new(last));
        if !goes_on {
            self.open = true;
            self.journal = None;
            self.steps.push(Step::Answer(Answer {
                timestamp: when.to_owned(),
                model: self.model.clone(),
                effort: self.effort.clone(),
                ..Answer::default()
            }));
        }
        match self.steps.last_mut() {
            Some(Step::Answer(last)) => last,
            _ => unreachable!("an answer was just added"),
        }
    }

    fn take(&mut self, when: &str, item: RolloutItem) {
        // An answer's usage is on record after its thought and its text, and before its calls.
        let counted = |last: &Answer| last.usage.is_some() || !last.calls.is_empty();
        match item {
            RolloutItem::TurnContext(turn) => {
                self.model = Some(turn.model);
                self.effort = turn.effort.map(|effort| effort.to_string());
            }
            RolloutItem::TokenUsageRecord(record) => {
                self.total.add_assign(&record.usage);
                self.answer(when, |last| last.usage.is_some()).usage = Some(record.usage);
            }
            RolloutItem::Compacted(own) => {
                let text = format!("Context compacted. Summary:\n{}", own.message);
                self.say("system", when, &text);
            }
            RolloutItem::ResponseItem(envelope) => {
                let entry = envelope.metadata.and_then(|own| own.tool_journal);
                let entry = entry.and_then(|own| serde_json::to_value(own).ok());
                let step = entry.and_then(|own| own["step"].as_str().map(str::to_owned));
                match envelope.item {
                    ResponseItem::Message { role, content, .. } => {
                        let text = content.iter().map(|part| match part {
                            ContentItem::InputText { text }
                            | ContentItem::OutputText { text, .. } => text.as_str(),
                            _ => "[not text]",
                        });
                        let text = text.collect::<Vec<_>>().join("\n");
                        match role.as_str() {
                            "assistant" => self.answer(when, counted).text.push(text),
                            "user" => self.say("user", when, &text),
                            _ => self.say("system", when, &text),
                        }
                    }
                    ResponseItem::Reasoning {
                        summary, content, ..
                    } => {
                        let summary = summary
                            .into_iter()
                            .map(|ReasoningItemReasoningSummary::SummaryText { text }| text);
                        let content = content.into_iter().flatten().map(|part| match part {
                            ReasoningItemContent::ReasoningText { text }
                            | ReasoningItemContent::Text { text } => text,
                        });
                        let whole = summary.chain(content);
                        self.answer(when, counted).thought.extend(whole);
                    }
                    ResponseItem::FunctionCall {
                        call_id,
                        name,
                        arguments,
                        ..
                    } => {
                        let arguments = match serde_json::from_str(&arguments) {
                            Ok(Value::Object(fields)) => Value::Object(fields),
                            _ => json!({ "arguments": arguments }),
                        };
                        self.call(when, step, (call_id, name, arguments));
                    }
                    ResponseItem::CustomToolCall {
                        call_id,
                        name,
                        input,
                        ..
                    } => {
                        let field = if name == "apply_patch" {
                            "patch"
                        } else {
                            "input"
                        };
                        self.call(when, step, (call_id, name, json!({ field: input })));
                    }
                    ResponseItem::FunctionCallOutput {
                        call_id: Some(call_id),
                        output,
                        ..
                    }
                    | ResponseItem::CustomToolCallOutput {
                        call_id, output, ..
                    } => {
                        let text = output.body.to_text().unwrap_or_default();
                        self.result(call_id, text);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn call(&mut self, when: &str, step: Option<String>, call: (String, String, Value)) {
        let other = step.is_some() && self.journal.is_some() && step != self.journal;
        let answer = self.answer(when, |_| other);
        answer.calls.push(call);
        self.journal = step;
    }

    /// A result goes to the newest answer with its call: servers may use an ID again.
    fn result(&mut self, id: String, text: String) {
        let mut answers = self.steps.iter_mut().rev().filter_map(|step| match step {
            Step::Answer(own) => Some(own),
            Step::Said(..) => None,
        });
        let own = |own: &&mut Answer| own.calls.iter().any(|(call, ..)| *call == id);
        if let Some(answer) = answers.find(own) {
            answer.results.push((id, text));
        }
    }

    fn finish(self, session: &str, version: &str) -> anyhow::Result<Value> {
        let mut steps = Vec::new();
        for step in self.steps {
            let mut step = match step {
                Step::Said(who, when, text) => {
                    json!({"timestamp": when, "source": who, "message": text})
                }
                // A request for a summary, or one that broke, left nothing but its usage.
                Step::Answer(own)
                    if own.thought.is_empty() && own.text.is_empty() && own.calls.is_empty() =>
                {
                    continue;
                }
                Step::Answer(own) => answer(own),
            };
            step["step_id"] = json!(steps.len() + 1);
            steps.push(step);
        }
        ensure!(!steps.is_empty(), "nothing was said in this session");
        let mut agent = json!({"name": "skel", "version": version});
        if let Some(model) = self.model {
            agent["model_name"] = model.into();
        }
        Ok(json!({
            "schema_version": "ATIF-v1.7",
            "session_id": session,
            "agent": agent,
            "final_metrics": {
                "total_prompt_tokens": self.total.input_tokens,
                "total_completion_tokens": self.total.output_tokens,
                "total_cached_tokens": self.total.cached_input_tokens,
                "total_steps": steps.len(),
            },
            "steps": steps,
        }))
    }
}

fn answer(own: Answer) -> Value {
    let mut step = json!({
        "timestamp": own.timestamp,
        "source": "agent",
        "message": own.text.join("\n"),
    });
    if let Some(model) = own.model {
        step["model_name"] = model.into();
    }
    if let Some(effort) = own.effort {
        step["reasoning_effort"] = effort.into();
    }
    if !own.thought.is_empty() {
        step["reasoning_content"] = own.thought.join("\n").into();
    }
    if !own.calls.is_empty() {
        let calls = own.calls.into_iter().map(|(id, name, arguments)| {
            json!({"tool_call_id": id, "function_name": name, "arguments": arguments})
        });
        step["tool_calls"] = calls.collect();
    }
    if !own.results.is_empty() {
        let results = own
            .results
            .into_iter()
            .map(|(id, text)| json!({"source_call_id": id, "content": text}));
        step["observation"] = json!({ "results": results.collect::<Vec<_>>() });
    }
    if let Some(usage) = own.usage {
        step["llm_call_count"] = 1.into();
        step["metrics"] = json!({
            "prompt_tokens": usage.input_tokens,
            "completion_tokens": usage.output_tokens,
            "cached_tokens": usage.cached_input_tokens,
        });
    }
    step
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The trajectory of these records.
    fn told(records: &[Value]) -> Value {
        let mut run = Run::default();
        for record in records {
            let line = json!({"timestamp": "2026-12-31T00:00:00Z", "type": "response_item",
                "payload": record});
            let line = codex_rollout::parse_rollout_line(&line.to_string()).unwrap();
            run.take(&line.timestamp, line.item);
        }
        run.finish("s", "1.0.0").unwrap()
    }

    fn call(id: &str) -> Value {
        json!({"type": "function_call", "call_id": id, "name": "read", "arguments": "{\"path\":\"a\"}"})
    }

    fn result(id: &str, text: &str) -> Value {
        json!({"type": "function_call_output", "call_id": id, "output": text})
    }

    #[test]
    fn results_that_come_before_the_next_call_stay_in_one_step() {
        let text = |text: &str| {
            json!({"type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": text}]})
        };
        let whole = told(&[
            text("Looking."),
            call("a"),
            result("a", "1"),
            call("b"),
            result("b", "2"),
            text("Done."),
        ]);
        let steps = whole["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(
            steps[0]["observation"]["results"],
            json!([{"source_call_id": "a", "content": "1"}, {"source_call_id": "b", "content": "2"}])
        );
        assert_eq!(
            (&steps[1]["message"], &steps[1]["step_id"]),
            (&json!("Done."), &json!(2))
        );
    }

    #[test]
    fn a_result_goes_to_the_newest_call_with_its_id() {
        let user = json!({"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "Go on"}]});
        let whole = told(&[
            call("a"),
            result("a", "1"),
            user,
            call("a"),
            result("a", "2"),
        ]);
        let of = |at: usize| whole["steps"][at]["observation"]["results"][0]["content"].clone();
        assert_eq!((of(0), of(2)), (json!("1"), json!("2")));
    }

    #[test]
    fn arguments_that_are_no_object_are_kept_as_text() {
        let mut broken = call("a");
        broken["arguments"] = "[1".into();
        let whole = told(&[broken]);
        let call = &whole["steps"][0]["tool_calls"][0];
        assert_eq!(call["arguments"], json!({"arguments": "[1"}));
    }
}
