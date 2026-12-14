//! Direct tool groups. The enclosing session supplies the thread key. Each step
//! has one ordered run of intents followed by the same number of results.
use std::collections::HashMap;
use std::collections::HashSet;

use codex_protocol::models::ResponseItem;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;

use crate::ResponseItemEnvelope;
use crate::RolloutItem;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ToolJournalEntry {
    version: u8,
    turn: String,
    step: String,
    index: usize,
    count: usize,
    call_id: String,
    digest: String,
    outcome: bool,
}

impl ToolJournalEntry {
    /// Find the last complete step in the active window. Do not infer a batch
    /// from adjacent call IDs, which can be reused by a later model step.
    pub fn latest_group(items: &[ResponseItemEnvelope]) -> Vec<usize> {
        let mut records = items.iter().enumerate().rev().filter_map(|(pos, item)| {
            Some((pos, item.metadata.as_ref()?.tool_journal.as_deref()?))
        });
        let Some((last, end)) = records.next() else {
            return Vec::new();
        };
        let mut positions = vec![last];
        for (pos, entry) in records {
            if entry.turn != end.turn || entry.step != end.step {
                break;
            }
            positions.push(pos);
        }
        positions.reverse();
        let mut scan = ToolJournalScan::default();
        if positions
            .iter()
            .any(|&pos| scan.observe_item(&items[pos]).is_err())
            || scan.finish().is_err()
        {
            return Vec::new();
        }
        positions
    }

    pub fn group<'a>(
        turn: &str,
        step: &str,
        items: impl ExactSizeIterator<Item = &'a ResponseItem>,
    ) -> Result<Vec<Self>, &'static str> {
        let count = items.len();
        let mut ids = HashSet::new();
        items
            .enumerate()
            .map(|(index, item)| {
                let (call_id, digest) = identity(item)?;
                if call_id.trim().is_empty() || !ids.insert(call_id) {
                    return Err("missing or duplicate tool call ID in model step");
                }
                Ok(Self {
                    version: 1,
                    turn: turn.to_owned(),
                    step: step.to_owned(),
                    index,
                    count,
                    call_id: call_id.to_owned(),
                    digest,
                    outcome: false,
                })
            })
            .collect()
    }

    pub fn into_outcome(mut self, item: &ResponseItem) -> Result<Self, &'static str> {
        let id = match item {
            ResponseItem::FunctionCallOutput {
                call_id: Some(id), ..
            }
            | ResponseItem::CustomToolCallOutput { call_id: id, .. }
            | ResponseItem::ToolSearchOutput {
                call_id: Some(id), ..
            } => id,
            _ => return Err("expected a paired tool result"),
        };
        if id != &self.call_id || self.outcome {
            return Err("tool result does not match the pending call");
        }
        self.outcome = true;
        Ok(self)
    }
}

fn identity(item: &ResponseItem) -> Result<(&str, String), &'static str> {
    let (id, bytes) = match item {
        ResponseItem::FunctionCall {
            call_id,
            namespace,
            name,
            arguments,
            encrypted_function_args,
            ..
        } => {
            let mut args: serde_json::Value =
                serde_json::from_str(arguments).map_err(|_| "invalid JSON tool arguments")?;
            if !args.is_object() {
                return Err("expected a tool argument object");
            }
            args.sort_all_objects();
            (
                call_id,
                serde_json::to_vec(&("function", namespace, name, args, encrypted_function_args)),
            )
        }
        ResponseItem::CustomToolCall {
            call_id,
            namespace,
            name,
            input,
            ..
        } => (
            call_id,
            serde_json::to_vec(&("custom", namespace, name, input)),
        ),
        ResponseItem::ToolSearchCall {
            call_id: Some(id),
            arguments,
            execution,
            ..
        } if execution == "client" => {
            let mut args = arguments.clone();
            args.sort_all_objects();
            (id, serde_json::to_vec(&("tool_search", args)))
        }
        _ => return Err("expected a direct tool call"),
    };
    let digest = Sha256::digest(bytes.map_err(|_| "cannot encode tool arguments")?);
    Ok((id, format!("{digest:x}")))
}

/// Scan the canonical records, including the prefix hidden by compaction.
/// Replacement histories are snapshots, not new executions.
#[derive(Default)]
pub struct ToolJournalScan {
    steps: HashMap<(String, String), [u8; 32]>,
    group: Vec<ToolJournalEntry>,
    call_ids: HashSet<String>,
    results: usize,
}

impl ToolJournalScan {
    pub fn observe(&mut self, item: &RolloutItem) -> Result<(), &'static str> {
        match item {
            RolloutItem::ResponseItem(envelope) => self.observe_item(envelope),
            RolloutItem::Compacted(checkpoint) => {
                // Verify each replayed group against its original durable
                // intents. A checkpoint cannot establish a missing outcome.
                let mut replay = Self::default();
                for envelope in checkpoint.replacement_history.iter().flatten() {
                    replay.observe_item(envelope)?;
                }
                for (key, digest) in &replay.steps {
                    if self.steps.get(key) != Some(digest) {
                        return Err("compacted tool group differs from the original journal");
                    }
                }
                replay.finish()
            }
            _ => Ok(()),
        }
    }

    fn observe_item(&mut self, envelope: &ResponseItemEnvelope) -> Result<(), &'static str> {
        let Some(entry) = envelope
            .metadata
            .as_ref()
            .and_then(|m| m.tool_journal.as_deref())
        else {
            return Ok(());
        };
        if entry.version != 1
            || entry.index >= entry.count
            || entry.turn.is_empty()
            || entry.step.is_empty()
        {
            return Err("invalid tool journal version or group boundary");
        }
        if entry.outcome {
            let Some(intent) = self.group.get(self.results) else {
                return Err("unexpected tool outcome");
            };
            if self.group.len() != intent.count
                || &intent.clone().into_outcome(&envelope.item)? != entry
            {
                return Err("tool outcome does not match its group");
            }
            self.results += 1;
            if self.results == self.group.len() {
                let key = (entry.turn.clone(), entry.step.clone());
                let intents =
                    serde_json::to_vec(&self.group).map_err(|_| "cannot encode tool group")?;
                self.steps.insert(key, Sha256::digest(intents).into());
                self.group.clear();
                self.call_ids.clear();
                self.results = 0;
            }
        } else {
            let (id, digest) = identity(&envelope.item)?;
            if id.trim().is_empty() || entry.call_id != id || entry.digest != digest {
                return Err("tool call ID or argument digest changed");
            }
            if self.results != 0
                || entry.index != self.group.len()
                || self.group.first().is_some_and(|prior| {
                    prior.turn != entry.turn
                        || prior.step != entry.step
                        || prior.count != entry.count
                })
                || !self.call_ids.insert(entry.call_id.clone())
            {
                return Err("inconsistent tool call group");
            }
            if entry.index == 0
                && self
                    .steps
                    .contains_key(&(entry.turn.clone(), entry.step.clone()))
            {
                return Err("duplicate tool step in rollout");
            }
            self.group.push(entry.clone());
        }
        Ok(())
    }

    pub fn finish(self) -> Result<(), &'static str> {
        if self.group.is_empty() {
            Ok(())
        } else {
            Err(
                "uncertain tool outcome: inspect the working tree and resolve outstanding changes before starting a new thread",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(id: &str, arguments: &str) -> ResponseItem {
        serde_json::from_value(json!({
            "type":"function_call", "call_id": id, "name": "exec_command", "arguments":arguments
        }))
        .unwrap()
    }

    fn record(item: ResponseItem, entry: ToolJournalEntry) -> RolloutItem {
        let mut e = ResponseItemEnvelope::new(item);
        e.metadata.get_or_insert_default().tool_journal = Some(Box::new(entry));
        let wire = serde_json::to_string(&RolloutItem::ResponseItem(e)).unwrap();
        serde_json::from_str(&wire).unwrap()
    }

    #[test]
    fn canonical_arguments_and_group_validation() {
        let first = call("a", r#"{"cmd":"true","login":false}"#);
        let reordered = call("a", r#"{ "login": false, "cmd":"true" }"#);
        let group =
            |item: &ResponseItem| ToolJournalEntry::group("turn", "step", [item].into_iter());
        assert_eq!(group(&first), group(&reordered));
        assert!(group(&call("a", "null")).is_err());
        assert!(group(&call("", "{}")).is_err());
        assert!(ToolJournalEntry::group("turn", "step", [&first, &reordered].into_iter()).is_err());
        let entry = group(&first).unwrap().remove(0);
        let changed = record(call("a", r#"{"cmd":"false"}"#), entry);
        assert!(ToolJournalScan::default().observe(&changed).is_err());
    }

    #[test]
    fn checkpoint_replays_only_whole_groups_from_the_same_rollout() {
        let pair = |args: &str, step: &str| {
            let call = call("a", args);
            let entry = ToolJournalEntry::group("turn", step, [&call].into_iter())
                .unwrap()
                .remove(0);
            let output = serde_json::from_value(json!({
                "type":"function_call_output", "call_id":"a", "output":"done"
            }))
            .unwrap();
            let outcome = entry.clone().into_outcome(&output).unwrap();
            [record(call, entry), record(output, outcome)]
        };
        let envelopes = |records: &[RolloutItem]| {
            records
                .iter()
                .map(|r| {
                    let RolloutItem::ResponseItem(e) = r else {
                        unreachable!()
                    };
                    e.clone()
                })
                .collect::<Vec<_>>()
        };
        let checkpoint = |records: &[RolloutItem]| {
            let mut item: crate::CompactedItem =
                serde_json::from_value(json!({"message":"summary"})).unwrap();
            item.replacement_history = Some(envelopes(records));
            let wire = serde_json::to_string(&RolloutItem::Compacted(Box::new(item))).unwrap();
            serde_json::from_str(&wire).unwrap()
        };
        let records = pair("{}", "first");
        let second = pair(r#"{"x":1}"#, "second");
        let mut scan = ToolJournalScan::default();
        for item in records.iter().chain(&second) {
            scan.observe(item).unwrap();
        }
        let mut history = envelopes(&records);
        history.extend(envelopes(&second));
        assert_eq!(ToolJournalEntry::latest_group(&history), vec![2, 3]);
        assert!(ToolJournalEntry::latest_group(&history[..3]).is_empty());
        scan.observe(&checkpoint(&second)).unwrap();
        scan.observe(&checkpoint(&second)).unwrap();
        assert!(scan.observe(&checkpoint(&records[..1])).is_err());
        assert!(scan.observe(&checkpoint(&pair("{}", "second"))).is_err());
        assert!(scan.observe(&checkpoint(&pair("{}", "unknown"))).is_err());
        scan.finish().unwrap();
    }

    #[test]
    fn require_whole_group_and_ordered_results() {
        let a = call("a", "{}");
        let b = call("b", "{}");
        let entries = ToolJournalEntry::group("turn", "step", [&a, &b].into_iter()).unwrap();
        let result = |index: usize, id: &str| {
            let item = serde_json::from_value(json!({
                "type":"function_call_output", "call_id":id, "output":"done"
            }))
            .unwrap();
            let outcome = entries[index].clone().into_outcome(&item).unwrap();
            record(item, outcome)
        };
        let items = [
            record(a, entries[0].clone()),
            record(b, entries[1].clone()),
            result(0, "a"),
            result(1, "b"),
        ];
        for end in 1..=4 {
            let mut scan = ToolJournalScan::default();
            for item in &items[..end] {
                scan.observe(item).unwrap();
            }
            assert_eq!(scan.finish().is_ok(), end == 4);
        }
        let mut scan = ToolJournalScan::default();
        scan.observe(&items[0]).unwrap();
        assert!(scan.observe(&items[2]).is_err());
        scan.observe(&items[1]).unwrap();
        assert!(scan.observe(&items[3]).is_err());
        scan.observe(&items[2]).unwrap();
        scan.observe(&items[3]).unwrap();
        assert!(scan.observe(&items[0]).is_err());
    }
}
