//! Leaves out of a request what an empty answer left in the history: a thought that led to nothing,
//! and a message without words. A server can refuse either, and then refuses every later request of
//! the session too. OpenAI's wants the item that a thought led to right after it. The saved history
//! keeps both, and on Chat no such thought is sent anyway.
use codex_protocol::models::ContentItem;
use codex_protocol::models::ResponseItem;

pub(super) fn leave_out(input: &mut Vec<ResponseItem>) {
    let of_an_answer = |at: Option<usize>| {
        at.and_then(|at| input.get(at))
            .is_some_and(|item| !is_empty(item) && is_from_the_model(item))
    };
    let mut keep = vec![true; input.len()];
    let mut end = 0;
    for run in input.chunk_by(|one, next| is_empty(one) == is_empty(next)) {
        let begin = end;
        end += run.len();
        // Beside words or a call it is a part of their answer.
        if is_empty(&run[0]) && !of_an_answer(begin.checked_sub(1)) && !of_an_answer(Some(end)) {
            keep[begin..end].fill(false);
        }
    }
    let mut keep = keep.into_iter();
    input.retain(|_| keep.next().unwrap_or(true));
}

/// A thought, or a message of the model's without words.
fn is_empty(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::Reasoning { .. } => true,
        ResponseItem::Message {
            role,
            content,
            encrypted_content: None,
            ..
        } => {
            role == "assistant"
                && content.iter().all(|part| {
                    matches!(part, ContentItem::OutputText { text, .. } if text.trim().is_empty())
                })
        }
        _ => false,
    }
}

fn is_from_the_model(item: &ResponseItem) -> bool {
    match item {
        ResponseItem::Message { role, .. } => role == "assistant",
        ResponseItem::FunctionCallOutput { .. }
        | ResponseItem::CustomToolCallOutput { .. }
        | ResponseItem::ToolSearchOutput { .. }
        | ResponseItem::AdditionalTools { .. }
        | ResponseItem::ConfigurationUpdate { .. }
        | ResponseItem::Compaction { .. }
        | ResponseItem::CompactionTrigger { .. }
        | ResponseItem::ContextCompaction { .. } => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::Value;
    use serde_json::json;

    fn item(kind: &str) -> ResponseItem {
        let message = |role: &str, kind: &str, text: &str| {
            let part = json!({"type": kind, "text": text});
            json!({"type": "message", "role": role, "content": [part]})
        };
        let value: Value = match kind {
            "thought" => json!({"type": "reasoning", "summary": [], "encrypted_content": "x"}),
            "blank" => message("assistant", "output_text", " \n"),
            "bare" => json!({"type": "message", "role": "assistant", "content": []}),
            "words" => message("assistant", "output_text", "Done."),
            "user" => message("user", "input_text", ""),
            "note" => message("developer", "input_text", "n"),
            "call" => {
                json!({"type": "function_call", "name": "read", "call_id": "c", "arguments": "{}"})
            }
            "result" => json!({"type": "function_call_output", "call_id": "c", "output": "ok"}),
            other => panic!("{other}"),
        };
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn only_what_led_to_nothing_is_left_out() {
        for (history, sent) in [
            ("user thought", "user"),
            ("user thought note", "user note"),
            (
                "user thought blank note thought words",
                "user note thought words",
            ),
            (
                "user call result thought note bare user",
                "user call result note user",
            ),
            ("thought", ""),
            // A part of an answer, before or after its words and calls.
            ("user thought words user", "user thought words user"),
            (
                "user thought blank call result",
                "user thought blank call result",
            ),
            ("user words thought user", "user words thought user"),
            ("user call thought result", "user call thought result"),
            ("user note", "user note"),
            ("", ""),
        ] {
            let items = |names: &str| -> Vec<_> { names.split_whitespace().map(item).collect() };
            let mut input = items(history);
            leave_out(&mut input);
            assert_eq!(input, items(sent), "{history}");
        }
    }
}
