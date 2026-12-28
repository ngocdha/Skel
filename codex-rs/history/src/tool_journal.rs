//! Direct tool groups. The enclosing session supplies the thread key. Each step
//! has one ordered run of intents followed by the same number of results.
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ResponseItem;
use codex_protocol::protocol::EventMsg;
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
    /// The result was written by the resume after a crash, in place of the one that was lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after_crash: Option<AfterCrash>,
}

/// What a resume can say of a call that has no result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AfterCrash {
    /// It may have run in whole, in part or not at all.
    Unknown,
    /// It never began, or it could change nothing.
    NothingDone,
}

impl ToolJournalEntry {
    /// The provider assigns call IDs. A step without one unique ID per call is
    /// a malformed response: its results could not be paired, so no call runs.
    pub const MISSING_OR_DUPLICATE_CALL_ID: &'static str =
        "missing or duplicate tool call ID in model step";

    /// What was called: the same for the same tool with the same arguments.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// Find the last complete step in the active window. Do not infer a batch
    /// from adjacent call IDs, which can be reused by a later model step.
    /// Only an unjournaled window has no group. An invalid group must stop compaction.
    pub fn latest_group(items: &[ResponseItemEnvelope]) -> Result<Vec<usize>, &'static str> {
        Self::last_group_before(items, items.len())
    }

    /// Find the complete step before the latest one, by the same rules as
    /// [`Self::latest_group`]. A `checkpoint` call is the latest group when it
    /// is installed, so this is the work the call summarizes. A window with
    /// fewer than two journaled steps has no such group.
    pub fn group_before_latest(items: &[ResponseItemEnvelope]) -> Result<Vec<usize>, &'static str> {
        Self::group_before_latest_skipping(items, |_| false)
    }

    /// The newest complete step before the latest one that `skip` does not
    /// pass over. A `checkpoint` call that was rejected is a complete step
    /// too. Without the skip, a second attempt would keep the rejected call
    /// and drop the work its summary describes.
    pub fn group_before_latest_skipping(
        items: &[ResponseItemEnvelope],
        skip: impl Fn(&[usize]) -> bool,
    ) -> Result<Vec<usize>, &'static str> {
        let Some(&(mut end)) = Self::latest_group(items)?.first() else {
            return Ok(Vec::new());
        };
        loop {
            let group = Self::last_group_before(items, end)?;
            match group.first() {
                Some(&first) if skip(&group) => end = first,
                _ => return Ok(group),
            }
        }
    }

    /// Every complete step, newest first, as the positions of its records. It
    /// ends at the first damaged one, which nothing before is told apart from.
    pub fn groups_newest_first(
        items: &[ResponseItemEnvelope],
    ) -> impl Iterator<Item = Vec<usize>> + '_ {
        let mut end = items.len();
        std::iter::from_fn(move || {
            let group = Self::last_group_before(items, end).ok()?;
            end = *group.first()?;
            Some(group)
        })
    }

    /// The recorded result of a call, if `items` is the history a view was
    /// built from, then `built_len` items long, plus exactly `result`: the
    /// same call ID, name, output and journal outcome, and nothing after it.
    /// The view a `checkpoint` call built may be installed only then.
    ///
    /// The length alone is not enough. Another item can take the result's
    /// place, and the step digest covers the calls and not the text of their
    /// results, so a result recorded with other text carries the same tag.
    /// The caller must compare and replace under one lock.
    pub fn recorded_result<'a>(
        items: &'a [ResponseItemEnvelope],
        built_len: usize,
        result: &ResponseItemEnvelope,
    ) -> Option<&'a ResponseItemEnvelope> {
        if items.len() != built_len.checked_add(1)? {
            return None;
        }
        let recorded = items.last()?;
        let journal = |envelope: &'a ResponseItemEnvelope| {
            envelope.metadata.as_ref()?.tool_journal.as_deref()
        };
        let outcome = journal(recorded).filter(|entry| entry.outcome)?;
        let built = result.metadata.as_ref()?.tool_journal.as_deref()?;
        let same = match (&recorded.item, &result.item) {
            (
                ResponseItem::FunctionCallOutput {
                    call_id,
                    name,
                    output,
                    ..
                },
                ResponseItem::FunctionCallOutput {
                    call_id: built_call_id,
                    name: built_name,
                    output: built_output,
                    ..
                },
            ) => call_id == built_call_id && name == built_name && output == built_output,
            _ => false,
        };
        (same && outcome == built).then_some(recorded)
    }

    /// Record what each journaled result of a view says, as the view is about to be stored. A
    /// result can bring a digest from an earlier view and be masked since, so each is made anew.
    pub fn seal_results(view: &mut [ResponseItemEnvelope]) {
        for envelope in view {
            let digest = result_digest(&envelope.item);
            if let Some(metadata) = &mut envelope.metadata {
                metadata.installed_result_digest = metadata
                    .tool_journal
                    .as_ref()
                    .filter(|entry| entry.outcome)
                    .and(digest);
            }
        }
    }

    /// Whether a replacement starting at `at` would keep part of a journaled
    /// step and replace the rest. Only the step's own records count, so a
    /// boundary between two steps is never a split.
    pub fn splits_group(items: &[ResponseItemEnvelope], at: usize) -> bool {
        let entry = |item: &ResponseItemEnvelope| {
            item.metadata
                .as_ref()
                .and_then(|metadata| metadata.tool_journal.as_deref())
                .map(|entry| (entry.turn.clone(), entry.step.clone()))
        };
        let at = at.min(items.len());
        let before = items[..at].iter().rev().find_map(entry);
        let after = items[at..].iter().find_map(entry);
        before.is_some() && before == after
    }

    /// The number for the next journaled step: one past the highest in
    /// `items`, and 1 when no step has a number.
    ///
    /// Every view keeps the latest step, so the highest number is always in
    /// the history, and a number is never given to two steps of one history.
    /// A step lost in a crash never reached the model, so its number is free.
    pub fn next_step_number(items: &[ResponseItemEnvelope]) -> u32 {
        items
            .iter()
            .filter_map(Self::step_number)
            .max()
            .map_or(1, |highest| highest.saturating_add(1))
    }

    /// Where the step numbered `number` starts: the position of its first
    /// record. `None` when no step in `items` has the number, which is the
    /// case for a step an earlier view replaced, or when the number's records
    /// are not one step.
    ///
    /// The number is the one recorded with the step, never its place in
    /// `items`: a view that drops steps leaves the numbers of the rest alone.
    pub fn numbered_step(items: &[ResponseItemEnvelope], number: u32) -> Option<usize> {
        fn step(envelope: &ResponseItemEnvelope) -> Option<(&str, &str)> {
            let entry = envelope.metadata.as_ref()?.tool_journal.as_deref()?;
            Some((entry.turn.as_str(), entry.step.as_str()))
        }
        let mut numbered = items
            .iter()
            .enumerate()
            .filter(|(_, envelope)| Self::step_number(envelope) == Some(number));
        let (first, envelope) = numbered.next()?;
        let key = step(envelope)?;
        numbered
            .all(|(_, envelope)| step(envelope) == Some(key))
            .then_some(first)
    }

    /// The step number recorded with a journal record.
    fn step_number(envelope: &ResponseItemEnvelope) -> Option<u32> {
        let metadata = envelope.metadata.as_ref()?;
        metadata.tool_journal.as_ref()?;
        metadata.step_number
    }

    fn last_group_before(
        items: &[ResponseItemEnvelope],
        end: usize,
    ) -> Result<Vec<usize>, &'static str> {
        let items = &items[..end.min(items.len())];
        let mut records = items.iter().enumerate().rev().filter_map(|(pos, item)| {
            Some((pos, item.metadata.as_ref()?.tool_journal.as_deref()?))
        });
        let Some((last, end)) = records.next() else {
            return Ok(Vec::new());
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
        for &pos in &positions {
            scan.observe_item(&items[pos])?;
        }
        scan.finish()?;
        Ok(positions)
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
                    return Err(Self::MISSING_OR_DUPLICATE_CALL_ID);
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
                    after_crash: None,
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

/// What a call asks for: the same for the same tool with the same arguments, whatever its ID.
/// It is the digest that the journal records, for a thread that keeps no journal.
pub fn tool_call_digest(item: &ResponseItem) -> Result<String, &'static str> {
    identity(item).map(|(_, digest)| digest)
}

/// What a tool result says, with its kind and call ID. `None` for anything else.
fn result_digest(item: &ResponseItem) -> Option<String> {
    let (kind, id, output) = match item {
        ResponseItem::FunctionCallOutput {
            call_id, output, ..
        } => ("function", call_id.as_deref()?, output),
        ResponseItem::CustomToolCallOutput {
            call_id, output, ..
        } => ("custom", call_id.as_str(), output),
        _ => return None,
    };
    let bytes = serde_json::to_vec(&(kind, id, output)).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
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
            let args = serde_json::from_str::<serde_json::Value>(arguments)
                .ok()
                .filter(serde_json::Value::is_object);
            match args {
                Some(mut args) => {
                    args.sort_all_objects();
                    (
                        call_id,
                        serde_json::to_vec(&(
                            "function",
                            namespace,
                            name,
                            args,
                            encrypted_function_args,
                        )),
                    )
                }
                // Journal the raw text so the group is still recorded. The
                // group check or the handler then answers the model.
                None => (
                    call_id,
                    serde_json::to_vec(&(
                        "function_text",
                        namespace,
                        name,
                        arguments,
                        encrypted_function_args,
                    )),
                ),
            }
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
    latest_step: Option<(String, String)>,
    group: Vec<ToolJournalEntry>,
    /// The records of `group`, for [`Self::lost_results`].
    calls: Vec<ResponseItemEnvelope>,
    call_ids: HashSet<String>,
    results: usize,
    /// The call that a resume had to call unknown, until something is said after it.
    unknown: Option<ResponseItem>,
    /// A resume wrote a result of `group` already, and with it which call may have run.
    recovering: bool,
    /// The commands that still ran by the last word on them, by the ID that `wait_command` names
    /// them with.
    running: BTreeMap<String, Running>,
    /// The latest turn has no end.
    in_turn: bool,
}

#[derive(Debug)]
struct Running {
    command: ResponseItem,
    /// The latest turn started it or waited for it.
    in_turn: bool,
}

impl ToolJournalScan {
    pub fn observe(&mut self, item: &RolloutItem) -> Result<(), &'static str> {
        match item {
            RolloutItem::EventMsg { event, .. } => {
                match event {
                    EventMsg::TurnStarted(_) => {
                        self.in_turn = true;
                        for command in self.running.values_mut() {
                            command.in_turn = false;
                        }
                    }
                    EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_) => self.in_turn = false,
                    _ => {}
                }
                Ok(())
            }
            RolloutItem::ResponseItem(envelope) => {
                if matches!(&envelope.item, ResponseItem::Message { role, .. } if role == "user") {
                    self.unknown = None;
                }
                self.observe_item(envelope)
            }
            RolloutItem::Compacted(checkpoint) => {
                let view = checkpoint
                    .replacement_history
                    .as_deref()
                    .unwrap_or_default();
                self.check_checkpoint(view)?;
                // Only a stored view is compared. One that is about to be installed can hold
                // digests of an earlier view.
                let changed = view.iter().any(|envelope| {
                    let sealed = envelope
                        .metadata
                        .as_ref()
                        .and_then(|metadata| metadata.installed_result_digest.as_ref());
                    sealed.is_some() && sealed != result_digest(&envelope.item).as_ref()
                });
                if changed {
                    return Err("compacted tool result changed after it was stored");
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Apply the cold-resume rules before `replacement` is installed over
    /// `current`, so a session never writes a checkpoint it cannot resume.
    pub fn check_replacement(
        current: &[ResponseItemEnvelope],
        replacement: &[ResponseItemEnvelope],
    ) -> Result<(), &'static str> {
        let mut scan = Self::default();
        for envelope in current {
            scan.observe_item(envelope)?;
        }
        scan.check_checkpoint(replacement)
    }

    fn check_checkpoint<'a>(
        &self,
        replacement: impl IntoIterator<Item = &'a ResponseItemEnvelope>,
    ) -> Result<(), &'static str> {
        // Verify each replayed group against its original durable
        // intents. A checkpoint cannot establish a missing outcome.
        self.finish()?;
        let mut replay = Self::default();
        for envelope in replacement {
            replay.observe_item(envelope)?;
        }
        for (key, digest) in &replay.steps {
            if self.steps.get(key) != Some(digest) {
                return Err("compacted tool group differs from the original journal");
            }
        }
        replay.finish()?;
        // A checkpoint with no tags is legacy only before the first
        // journaled step. An older valid group cannot stand in for it.
        if replay.latest_step != self.latest_step {
            return Err("compaction checkpoint is missing the latest tool journal group");
        }
        Ok(())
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
            // A group that was not written whole never began, and only a resume can answer it.
            let whole = self.group.len() == intent.count;
            let expected = Self::entry_with(intent, &envelope.item, entry.after_crash)?;
            if &expected != entry || !whole && entry.after_crash != Some(AfterCrash::NothingDone) {
                return Err("tool outcome does not match its group");
            }
            let call = self.calls.get(self.results).map(|call| call.item.clone());
            match entry.after_crash {
                Some(AfterCrash::Unknown) => self.unknown = call,
                Some(AfterCrash::NothingDone) => {}
                None => self.keep_running(call, &envelope.item),
            }
            self.results += 1;
            self.recovering = entry.after_crash.is_some() && self.results != self.group.len();
            if self.results == self.group.len() {
                let key = (entry.turn.clone(), entry.step.clone());
                let intents =
                    serde_json::to_vec(&self.group).map_err(|_| "cannot encode tool group")?;
                self.steps
                    .insert(key.clone(), Sha256::digest(intents).into());
                self.latest_step = Some(key);
                self.group.clear();
                self.calls.clear();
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
            self.calls.push(envelope.clone());
        }
        Ok(())
    }

    pub fn finish(&self) -> Result<(), &'static str> {
        if self.group.is_empty() {
            Ok(())
        } else {
            Err(
                "uncertain tool outcome: inspect the working tree and resolve outstanding changes before starting a new thread",
            )
        }
    }
}

impl ToolJournalScan {
    /// What a resume has to record, in order, for the calls of a step that a crash cut short: their
    /// results are lost, and none of them is run again.
    ///
    /// Each result is on disk before the next call that can change something begins, so of those only
    /// the first without a result can have run. The others began at most beside it, which only calls
    /// that change nothing do. A step whose calls were not all written never began.
    pub fn lost_results(&self) -> Result<Vec<ResponseItemEnvelope>, &'static str> {
        let cut_off = self.pending_cut_off().is_some();
        let lost = self.calls.iter().zip(&self.group).skip(self.results);
        lost.enumerate()
            .map(|(at, (call, intent))| {
                let after = match cut_off && at == 0 {
                    true => AfterCrash::Unknown,
                    false => AfterCrash::NothingDone,
                };
                let item = lost_result(&call.item, after)?;
                let entry = Self::entry_with(intent, &item, Some(after))?;
                let mut result = ResponseItemEnvelope::new(item);
                let metadata = result.metadata.get_or_insert_default();
                metadata.tool_journal = Some(Box::new(entry));
                metadata.step_number = call.metadata.as_ref().and_then(|own| own.step_number);
                metadata.not_run = after == AfterCrash::NothingDone;
                Ok(result)
            })
            .collect()
    }

    /// What a crash cut off, if nothing was said since: whoever goes on should look at what it did
    /// first. A resume that recorded it as unknown does not change this. A command that went on
    /// behind a turn is cut off with the turn, though its call has a result.
    pub fn cut_off(&self) -> Option<CutOff> {
        let lost = self.pending_cut_off().or(self.unknown.as_ref());
        // A wait is for a command, and that is what was cut off.
        let lost = lost.map(|call| match waited_for(call) {
            Some(id) => self.running.get(&id).map_or(call, |own| &own.command),
            None => call,
        });
        let running = self
            .running
            .values()
            .filter(|own| self.in_turn && own.in_turn);
        let mut calls: Vec<ResponseItem> = lost.into_iter().cloned().collect();
        for own in running {
            if !calls.contains(&own.command) {
                calls.push(own.command.clone());
            }
        }
        (!calls.is_empty()).then_some(CutOff(calls))
    }

    fn pending_cut_off(&self) -> Option<&ResponseItem> {
        let whole = self.group.first()?.count == self.group.len();
        let first = &self.calls.get(self.results)?.item;
        (whole && !self.recovering && !changes_nothing(first)).then_some(first)
    }

    /// Takes from the result of a call which commands still run.
    fn keep_running(&mut self, call: Option<ResponseItem>, result: &ResponseItem) {
        let Some(call) = call else {
            return;
        };
        let waited = waited_for(&call);
        match (still_runs(result), waited) {
            (Some(id), Some(waited)) if id == waited => {
                if let Some(own) = self.running.get_mut(&id) {
                    own.in_turn = true;
                }
            }
            (Some(id), None) => {
                let (command, in_turn) = (call, true);
                self.running.insert(id, Running { command, in_turn });
            }
            (_, Some(waited)) => drop(self.running.remove(&waited)),
            (None, None) => {}
        }
    }

    fn entry_with(
        intent: &ToolJournalEntry,
        result: &ResponseItem,
        after_crash: Option<AfterCrash>,
    ) -> Result<ToolJournalEntry, &'static str> {
        let entry = intent.clone().into_outcome(result)?;
        Ok(ToolJournalEntry {
            after_crash,
            ..entry
        })
    }
}

/// Whether a call can be asked for again without a thought for what a first one did. A `checkpoint`
/// replaces the history only after its result is recorded.
fn changes_nothing(call: &ResponseItem) -> bool {
    match call {
        ResponseItem::FunctionCall {
            name,
            namespace: None,
            ..
        } => matches!(
            name.as_str(),
            // A permission holds for its turn, which is over.
            "read" | "read_skill" | "checkpoint" | "request_permissions"
        ),
        ResponseItem::ToolSearchCall { .. } => true,
        _ => false,
    }
}

/// The result of a call whose own is lost, as the model gets it.
fn lost_result(call: &ResponseItem, after: AfterCrash) -> Result<ResponseItem, &'static str> {
    let text = match after {
        AfterCrash::NothingDone => NOTHING_DONE.to_owned(),
        AfterCrash::Unknown if is_patch(call) => format!("{UNKNOWN}{READ_FILES}"),
        AfterCrash::Unknown if is_of_server(call) => format!("{UNKNOWN}{ASK_FIRST}"),
        AfterCrash::Unknown => format!("{UNKNOWN}{LOOK_FIRST}"),
    };
    let output = FunctionCallOutputPayload::from_text(text);
    Ok(match call {
        ResponseItem::FunctionCall { call_id, .. } => ResponseItem::FunctionCallOutput {
            id: None,
            call_id: Some(call_id.clone()),
            name: None,
            namespace: None,
            output,
            internal_chat_message_metadata_passthrough: None,
        },
        ResponseItem::CustomToolCall { call_id, .. } => ResponseItem::CustomToolCallOutput {
            id: None,
            call_id: call_id.clone(),
            name: None,
            output,
            internal_chat_message_metadata_passthrough: None,
        },
        // Its result has no room for words. It found nothing.
        ResponseItem::ToolSearchCall {
            call_id, execution, ..
        } => ResponseItem::ToolSearchOutput {
            id: None,
            call_id: call_id.clone(),
            status: "incomplete".to_owned(),
            execution: execution.clone(),
            tools: Vec::new(),
            internal_chat_message_metadata_passthrough: None,
        },
        _ => return Err("expected a direct tool call"),
    })
}

const NOTHING_DONE: &str = "not finished: Skel ended before this call had a result. It changed \
     nothing. Send it again if it is still needed.";
const UNKNOWN: &str = "outcome unknown: Skel ended while this call ran, and its result is lost. It \
     may have run in whole, in part or not at all, and Skel does not run it again.";
const READ_FILES: &str = " Read the files it names before you patch them again.";
const LOOK_FIRST: &str = " Check what it changed before you repeat any of it.";
const ASK_FIRST: &str = " Find out what it did, there and here, before you call it again.";

/// The ID of the command that a call waits for or writes to.
fn waited_for(call: &ResponseItem) -> Option<String> {
    let ResponseItem::FunctionCall {
        name, arguments, ..
    } = call
    else {
        return None;
    };
    if !matches!(name.as_str(), "wait_command" | "write_stdin") {
        return None;
    }
    let args: serde_json::Value = serde_json::from_str(arguments).ok()?;
    match args.get("session_id")? {
        serde_json::Value::String(id) => Some(id.clone()),
        id => Some(id.to_string()),
    }
}

/// The ID of the command that goes on after this result, by the header above its output.
fn still_runs(result: &ResponseItem) -> Option<String> {
    let ResponseItem::FunctionCallOutput { output, .. } = result else {
        return None;
    };
    let text = output.body.to_text()?;
    let (header, _) = text.split_once("\nOutput:")?;
    let mut lines = header.lines();
    let id = lines.find_map(|line| line.strip_prefix("Process running with session ID "))?;
    Some(id.trim().to_owned())
}

/// What a crash cut off, for a person: at least one call.
#[derive(Clone, Debug)]
pub struct CutOff(Vec<ResponseItem>);

impl CutOff {
    pub fn is_patch(&self) -> bool {
        self.0.iter().any(is_patch)
    }

    /// Whether it was a tool of an MCP server, and no command.
    pub fn is_of_server(&self) -> bool {
        self.0.iter().all(is_of_server)
    }

    /// The whole commands and the files of a patch, as the model wrote them, each on lines of its
    /// own.
    pub fn what(&self) -> String {
        let calls = self.0.iter().map(|call| match call {
            ResponseItem::FunctionCall {
                name, arguments, ..
            } if name == "exec_command" => {
                let args = serde_json::from_str::<serde_json::Value>(arguments).ok();
                let command = args.and_then(|own| Some(own.get("cmd")?.as_str()?.to_owned()));
                command.unwrap_or_else(|| describe_call(call))
            }
            ResponseItem::FunctionCall {
                name, arguments, ..
            } if is_of_server(call) => format!("{name} {arguments}"),
            ResponseItem::CustomToolCall { input, .. } if is_patch(call) => {
                let files = std::iter::once(PATCH_TOOL).chain(patched_files(input));
                files.collect::<Vec<_>>().join("\n")
            }
            _ => describe_call(call),
        });
        calls.collect::<Vec<_>>().join("\n")
    }
}

/// In one short line that is safe to print, whatever the calls hold.
impl std::fmt::Display for CutOff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let calls: Vec<_> = self.0.iter().map(describe_call).collect();
        f.write_str(&listed(&calls, MAX_CALLS))
    }
}

/// Whether `call` is one of a tool of an MCP server, by the names that they alone have.
fn is_of_server(call: &ResponseItem) -> bool {
    matches!(call, ResponseItem::FunctionCall { name, .. } if name.starts_with("mcp__"))
}

fn is_patch(call: &ResponseItem) -> bool {
    matches!(call, ResponseItem::CustomToolCall { name, .. } if name == PATCH_TOOL)
}

const PATCH_TOOL: &str = "apply_patch";
const MAX_CALLS: usize = 3;
const MAX_FILES: usize = 5;
const MAX_NAME_CHARS: usize = 60;

/// The tool of a call and, for a patch, its files: `apply_patch (src/a.rs, src/b.rs)`.
fn describe_call(item: &ResponseItem) -> String {
    match item {
        ResponseItem::CustomToolCall { name, input, .. } if name == PATCH_TOOL => {
            let files: Vec<_> = patched_files(input)
                .map(|file| printable(file, /*keep_end*/ true))
                .collect();
            if files.is_empty() {
                PATCH_TOOL.to_owned()
            } else {
                format!("{PATCH_TOOL} ({})", listed(&files, MAX_FILES))
            }
        }
        ResponseItem::FunctionCall { name, .. } | ResponseItem::CustomToolCall { name, .. } => {
            printable(name, /*keep_end*/ false)
        }
        _ => "a tool search".to_owned(),
    }
}

/// The paths that the file lines of a patch name, as they are written there.
fn patched_files(patch: &str) -> impl Iterator<Item = &str> {
    const FILE_LINES: [&str; 4] = [
        "*** Add File: ",
        "*** Delete File: ",
        "*** Update File: ",
        "*** Move to: ",
    ];
    patch.lines().filter_map(|line| {
        let line = line.trim();
        FILE_LINES.iter().find_map(|start| line.strip_prefix(start))
    })
}

/// A name from a model, made safe for a terminal and short. A path keeps its end, which has the
/// file's name.
fn printable(name: &str, keep_end: bool) -> String {
    // Escape sequences, line breaks, and the marks that change the direction of text.
    let unsafe_to_print = |c: char| {
        c.is_control()
            || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    };
    let safe: Vec<char> = name
        .chars()
        .map(|c| if unsafe_to_print(c) { '?' } else { c })
        .collect();
    let cut = safe.len().saturating_sub(MAX_NAME_CHARS);
    match (cut, keep_end) {
        (0, _) => safe.into_iter().collect(),
        (_, true) => std::iter::once('…')
            .chain(safe[cut..].iter().copied())
            .collect(),
        (_, false) => safe[..MAX_NAME_CHARS]
            .iter()
            .copied()
            .chain(['…'])
            .collect(),
    }
}

fn listed(names: &[String], most: usize) -> String {
    let mut list = names[..names.len().min(most)].join(", ");
    if names.len() > most {
        list.push_str(&format!(" and {} more", names.len() - most));
    }
    list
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

    fn patch_call(id: &str, patch: &str) -> ResponseItem {
        serde_json::from_value(json!({
            "type":"custom_tool_call", "call_id": id, "name": "apply_patch", "input": patch
        }))
        .unwrap()
    }

    fn output(kind: &str, id: &str) -> ResponseItem {
        serde_json::from_value(json!({"type": kind, "call_id": id, "output": "done"})).unwrap()
    }

    fn scan_of(records: &[RolloutItem]) -> ToolJournalScan {
        let mut scan = ToolJournalScan::default();
        for item in records {
            scan.observe(item).unwrap();
        }
        scan
    }

    /// The calls as one step, each recorded with the number 7.
    fn step(calls: &[ResponseItem]) -> Vec<RolloutItem> {
        let entries = ToolJournalEntry::group("turn", "step", calls.iter()).unwrap();
        let records = calls.iter().cloned().zip(entries).map(|(call, entry)| {
            let RolloutItem::ResponseItem(mut envelope) = record(call, entry) else {
                unreachable!()
            };
            envelope.metadata.get_or_insert_default().step_number = Some(7);
            RolloutItem::ResponseItem(envelope)
        });
        records.collect()
    }

    /// What a resume records, as it reads back, with what each result says.
    fn recovered(records: &[RolloutItem]) -> (Vec<RolloutItem>, Vec<String>) {
        let lost = scan_of(records).lost_results().unwrap();
        let said = lost.iter().map(|own| match &own.item {
            ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } => output.to_string(),
            other => format!("{other:?}"),
        });
        let said = said.collect();
        let records = lost.into_iter().map(|own| {
            let wire = serde_json::to_string(&RolloutItem::ResponseItem(own)).unwrap();
            serde_json::from_str(&wire).unwrap()
        });
        (records.collect(), said)
    }

    fn user(text: &str) -> RolloutItem {
        let item = json!({"type":"message", "role":"user",
            "content":[{"type":"input_text","text":text}]});
        RolloutItem::ResponseItem(ResponseItemEnvelope::new(
            serde_json::from_value(item).unwrap(),
        ))
    }

    #[test]
    fn only_the_first_call_without_a_result_may_have_run() {
        let read = |id: &str| {
            let mut call = call(id, r#"{"path":"a"}"#);
            let ResponseItem::FunctionCall { name, .. } = &mut call else {
                unreachable!()
            };
            *name = "read".to_owned();
            call
        };
        let patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n-a\n+b\n*** End Patch";
        let calls = [
            read("r"),
            call("a", r#"{"cmd":"make"}"#),
            patch_call("p", patch),
            read("s"),
        ];
        let mut records = step(&calls);
        let outputs = [
            output("function_call_output", "r"),
            output("function_call_output", "a"),
            output("custom_tool_call_output", "p"),
            output("function_call_output", "s"),
        ];
        let entries = ToolJournalEntry::group("turn", "step", calls.iter()).unwrap();
        let cut_off = [None, Some("make"), Some("apply_patch\na.rs"), None];
        for (done, cut_off) in cut_off.into_iter().enumerate() {
            let scan = scan_of(&records);
            assert!(scan.finish().is_err());
            assert_eq!(scan.cut_off().map(|own| own.what()).as_deref(), cut_off);
            let (lost, said) = recovered(&records);
            assert_eq!(lost.len(), 4 - done);
            for (at, said) in said.iter().enumerate() {
                let unknown = at == 0 && cut_off.is_some();
                assert_eq!(said.starts_with("outcome unknown: "), unknown, "{said}");
                assert_eq!(said.starts_with("not finished: "), !unknown, "{said}");
                assert_eq!(said.contains("Read the files"), unknown && done == 2);
            }
            for (at, item) in lost.iter().enumerate() {
                let RolloutItem::ResponseItem(own) = item else {
                    unreachable!()
                };
                let metadata = own.metadata.as_ref().unwrap();
                assert_eq!(metadata.step_number, Some(7));
                assert_eq!(metadata.not_run, at != 0 || cut_off.is_none());
            }
            // The step is whole then, and stays the one that the resume found.
            let whole = [records.clone(), lost].concat();
            let after = scan_of(&whole);
            assert_eq!(after.finish(), Ok(()));
            assert!(after.lost_results().unwrap().is_empty());
            assert_eq!(after.cut_off().map(|own| own.what()).as_deref(), cut_off);
            let history = envelopes(&whole);
            assert_eq!(
                ToolJournalEntry::latest_group(&history),
                Ok((0..8).collect())
            );
            assert_eq!(
                ToolJournalScan::check_replacement(&history, &history),
                Ok(())
            );
            // Whoever says something has gone on.
            assert!(
                scan_of(&[whole, vec![user("go on")]].concat())
                    .cut_off()
                    .is_none()
            );

            let outcome = entries[done].clone().into_outcome(&outputs[done]).unwrap();
            records.push(record(outputs[done].clone(), outcome));
        }
        let scan = scan_of(&records);
        assert_eq!(scan.finish(), Ok(()));
        assert!(scan.cut_off().is_none() && scan.lost_results().unwrap().is_empty());
    }

    #[test]
    fn a_resume_that_stopped_halfway_does_not_blame_the_next_call() {
        let first = |name: &str| {
            let mut call = call("a", r#"{"cmd":"1"}"#);
            let ResponseItem::FunctionCall { name: own, .. } = &mut call else {
                unreachable!()
            };
            *own = name.to_owned();
            call
        };
        let others = ["b", "c"].map(|id| call(id, r#"{"cmd":"2"}"#));
        for (name, cut_off) in [
            ("exec_command", Some("1")),
            ("read", None),
            ("read_skill", None),
        ] {
            let records = step(&[&[first(name)], &others[..]].concat());
            let (lost, said) = recovered(&records);
            for wrote in 0..=lost.len() {
                let again = [records.clone(), lost[..wrote].to_vec()].concat();
                assert_eq!(recovered(&again).1, said[wrote..], "{name} {wrote}");
                let cut = scan_of(&again).cut_off().map(|own| own.what());
                assert_eq!(cut.as_deref(), cut_off, "{name} {wrote}");
            }
        }
    }

    fn turn(event: serde_json::Value) -> RolloutItem {
        RolloutItem::EventMsg(serde_json::from_value(event).unwrap())
    }

    #[test]
    fn a_command_that_went_on_behind_the_turn_is_cut_off_with_it() {
        let began = || turn(json!({"type": "task_started", "turn_id": "t"}));
        let ended = || turn(json!({"type": "task_complete", "turn_id": "t"}));
        let mut steps = 0;
        let mut did = |name: &str, arguments: &str, header: Option<&str>| {
            steps += 1;
            let mut call = call("a", arguments);
            let ResponseItem::FunctionCall { name: own, .. } = &mut call else {
                unreachable!()
            };
            *own = name.to_owned();
            let entry = ToolJournalEntry::group("t", &steps.to_string(), [&call].into_iter());
            let entry = entry.unwrap().remove(0);
            let mut records = vec![record(call, entry.clone())];
            if let Some(header) = header {
                // What a command prints is no word on it.
                let text = format!(
                    "Chunk ID: c\nWall time: 1.0 seconds\n{header}\nOutput:\n\
                     Process running with session ID 9\n"
                );
                let result = serde_json::from_value(json!({
                    "type": "function_call_output", "call_id": "a", "output": text
                }));
                let result: ResponseItem = result.unwrap();
                let outcome = entry.into_outcome(&result).unwrap();
                records.push(record(result, outcome));
            }
            records
        };
        let runs = Some("Process running with session ID 7");
        let exits = Some("Process exited with code 0");
        let make = did("exec_command", r#"{"cmd":"make all"}"#, runs);
        let serve = did(
            "exec_command",
            r#"{"cmd":"serve"}"#,
            Some("Process running with session ID 8"),
        );
        let done = did("exec_command", r#"{"cmd":"ls"}"#, exits);
        let left = did(
            "exec_command",
            r#"{"cmd":"x &"}"#,
            Some(
                "Process exited with code 0\nBackground processes still running with session ID 5",
            ),
        );
        let waits = did("wait_command", r#"{"session_id":7}"#, runs);
        let over = did("wait_command", r#"{"session_id":"7"}"#, exits);
        let lost_wait = did("wait_command", r#"{"session_id":7}"#, None);
        let lost_read = did("read", "{}", None);
        let cut =
            |parts: &[&[RolloutItem]]| scan_of(&parts.concat()).cut_off().map(|own| own.what());
        let (began, ended) = (&[began()][..], &[ended()][..]);
        let (make, serve) = (&make[..], &serve[..]);
        let make_all = Some("make all".to_owned());
        assert_eq!(cut(&[began, make]), make_all);
        assert_eq!(cut(&[began, make, &done, &left, &waits]), make_all);
        assert_eq!(cut(&[began, make, &lost_read]), make_all);
        assert_eq!(
            cut(&[began, make, serve]),
            Some("make all\nserve".to_owned())
        );
        // A wait is named by its command, whichever turn began that.
        assert_eq!(cut(&[began, make, &lost_wait]), make_all);
        assert_eq!(cut(&[began, make, ended, began, &lost_wait]), make_all);
        assert_eq!(cut(&[began, make, ended, began, &waits]), make_all);
        assert_eq!(cut(&[began, &lost_wait]), Some("wait_command".to_owned()));
        // It ended, its turn did, or something was said since.
        assert_eq!(cut(&[began, make, &over]), None);
        assert_eq!(cut(&[began, &done, &left]), None);
        assert_eq!(cut(&[began, make, ended]), None);
        assert_eq!(cut(&[began, make, began, &[user("go on")]]), None);
    }

    #[test]
    fn a_step_that_was_not_written_whole_never_began() {
        let calls = [call("a", r#"{"cmd":"1"}"#), call("b", r#"{"cmd":"2"}"#)];
        let torn = step(&calls)[..1].to_vec();
        assert!(scan_of(&torn).cut_off().is_none());
        let (lost, said) = recovered(&torn);
        assert_eq!(said, [NOTHING_DONE]);
        let whole = [torn.clone(), lost].concat();
        assert_eq!(scan_of(&whole).finish(), Ok(()));
        assert_eq!(
            ToolJournalEntry::latest_group(&envelopes(&whole)),
            Ok(vec![0, 1])
        );

        // No other result can close such a step, not even one that calls it unknown.
        let intent = ToolJournalEntry::group("turn", "step", calls.iter())
            .unwrap()
            .remove(0);
        let done = output("function_call_output", "a");
        for after in [None, Some(AfterCrash::Unknown)] {
            let entry = ToolJournalScan::entry_with(&intent, &done, after).unwrap();
            assert_eq!(
                scan_of(&torn).observe(&record(done.clone(), entry)),
                Err("tool outcome does not match its group")
            );
        }
    }

    #[test]
    fn an_ordinary_record_reads_and_writes_as_before() {
        let records = pair("{}", "step");
        let wire = serde_json::to_string(&records[1]).unwrap();
        assert!(!wire.contains("after_crash"), "{wire}");
    }

    #[test]
    fn a_cut_off_call_of_a_server_is_named_whole_and_never_harmless() {
        // Its own name for the tool can be that of one of Skel's which changes nothing.
        for name in ["mcp__docs__read", "mcp__docs__read_skill"] {
            let of_server: ResponseItem = serde_json::from_value(json!({
                "type": "function_call", "call_id": "a", "name": name,
                "arguments": r#"{"path":"a"}"#,
            }))
            .unwrap();
            let calls = step(&[of_server, call("b", r#"{"cmd":"ls"}"#)]);
            let cut_off = scan_of(&calls).cut_off().unwrap();
            assert!(cut_off.is_of_server() && !cut_off.is_patch());
            assert_eq!(cut_off.what(), format!(r#"{name} {{"path":"a"}}"#));
            assert_eq!(cut_off.to_string(), name);
            let (_, said) = recovered(&calls);
            assert_eq!(said, [format!("{UNKNOWN}{ASK_FIRST}"), NOTHING_DONE.into()]);
        }
        let command = step(&[call("b", r#"{"cmd":"ls"}"#)]);
        assert!(!scan_of(&command).cut_off().unwrap().is_of_server());
    }

    #[test]
    fn a_cut_off_call_is_named_in_a_short_safe_line() {
        let patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n\
                     *** Update File: old.rs\n*** Move to: new.rs\n@@\n-a\n+b\n\
                     *** Add File: notes/\u{1b}[31mred\u{202e}.md\n+*** Add File: not a file\n\
                     *** Delete File: gone.rs\n*** End Patch";
        let named = |call: ResponseItem| scan_of(&step(&[call])).cut_off().unwrap().to_string();
        assert_eq!(named(call("a", r#"{"cmd":"make"}"#)), "exec_command");
        assert_eq!(
            named(patch_call("b", patch)),
            "apply_patch (src/a.rs, old.rs, new.rs, notes/?[31mred?.md, gone.rs)"
        );
        let long = "d/".repeat(100);
        let patch: String = (0..9)
            .map(|file| format!("*** Add File: {long}file{file}.rs\n+x\n"))
            .collect();
        // For whoever is asked, all of them are there and whole.
        let whole = scan_of(&step(&[patch_call("p", &patch)]))
            .cut_off()
            .unwrap()
            .what();
        assert_eq!(whole.lines().count(), 10);
        assert!(whole.ends_with(&format!("\n{long}file8.rs")));
        let text = named(patch_call("p", &patch));
        let tail = &long[long.len() - 52..];
        assert!(text.starts_with(&format!("apply_patch (…{tail}file0.rs, ")));
        assert!(text.ends_with(&format!("…{tail}file4.rs and 4 more)")));
        let mut call = call("a", "{}");
        let ResponseItem::FunctionCall { name, .. } = &mut call else {
            unreachable!()
        };
        *name = "tool_".repeat(100);
        let text = named(call);
        assert!(
            text.ends_with("tool_…") && text.chars().count() < 70,
            "{text}"
        );
    }

    #[test]
    fn canonical_arguments_and_group_validation() {
        let first = call("a", r#"{"cmd":"true","login":false}"#);
        let reordered = call("a", r#"{ "login": false, "cmd":"true" }"#);
        let group =
            |item: &ResponseItem| ToolJournalEntry::group("turn", "step", [item].into_iter());
        assert_eq!(group(&first), group(&reordered));
        let bad_id = Err(ToolJournalEntry::MISSING_OR_DUPLICATE_CALL_ID);
        assert_eq!(group(&call("", "{}")), bad_id);
        assert_eq!(group(&call(" ", "{}")), bad_id);
        assert_eq!(
            ToolJournalEntry::group("turn", "step", [&first, &reordered].into_iter()),
            bad_id
        );
        let entry = group(&first).unwrap().remove(0);
        // A thread without a journal names a call by the same digest, whatever its ID.
        assert_eq!(tool_call_digest(&first).as_deref(), Ok(entry.digest()));
        assert_eq!(
            tool_call_digest(&call("b", r#"{"login":false,"cmd":"true"}"#)).as_deref(),
            Ok(entry.digest())
        );
        assert_ne!(
            tool_call_digest(&call("a", r#"{"cmd":"false"}"#)).as_deref(),
            Ok(entry.digest())
        );
        let changed = record(call("a", r#"{"cmd":"false"}"#), entry);
        assert!(ToolJournalScan::default().observe(&changed).is_err());
    }

    #[test]
    fn invalid_arguments_are_journaled_by_their_text() {
        // The group must still be recorded so each call can be refused.
        for arguments in ["", "null", "[]", r#"{"cmd":"tr"#] {
            let mut records = pair(arguments, "step");
            let mut scan = ToolJournalScan::default();
            for item in &records {
                scan.observe(item).unwrap();
            }
            scan.finish().unwrap();

            let RolloutItem::ResponseItem(intent) = &mut records[0] else {
                unreachable!()
            };
            let ResponseItem::FunctionCall { arguments, .. } = &mut intent.item else {
                unreachable!()
            };
            arguments.push(' ');
            assert_eq!(
                ToolJournalScan::default().observe(&records[0]),
                Err("tool call ID or argument digest changed")
            );
        }
        let valid = call("a", "{}");
        let text = call("a", r#""{}""#);
        let group = |item: &ResponseItem| {
            ToolJournalEntry::group("turn", "step", [item].into_iter()).unwrap()
        };
        assert_ne!(group(&valid), group(&text));
    }

    fn pair(args: &str, step: &str) -> [RolloutItem; 2] {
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
    }

    fn envelopes(records: &[RolloutItem]) -> Vec<ResponseItemEnvelope> {
        records
            .iter()
            .map(|r| {
                let RolloutItem::ResponseItem(e) = r else {
                    unreachable!()
                };
                e.clone()
            })
            .collect()
    }

    fn checkpoint(records: &[RolloutItem]) -> RolloutItem {
        let mut item: crate::CompactedItem =
            serde_json::from_value(json!({"message":"summary"})).unwrap();
        item.replacement_history = Some(envelopes(records));
        let wire = serde_json::to_string(&RolloutItem::Compacted(Box::new(item))).unwrap();
        serde_json::from_str(&wire).unwrap()
    }

    #[test]
    fn checkpoint_replays_only_whole_groups_from_the_same_rollout() {
        let records = pair("{}", "first");
        let second = pair(r#"{"x":1}"#, "second");
        let mut scan = ToolJournalScan::default();
        for item in records.iter().chain(&second) {
            scan.observe(item).unwrap();
        }
        let mut history = envelopes(&records);
        history.extend(envelopes(&second));
        assert_eq!(ToolJournalEntry::latest_group(&history), Ok(vec![2, 3]));
        assert!(ToolJournalEntry::latest_group(&history[..3]).is_err());
        scan.observe(&checkpoint(&second)).unwrap();
        scan.observe(&checkpoint(&second)).unwrap();
        assert!(scan.observe(&checkpoint(&records[..1])).is_err());
        assert!(scan.observe(&checkpoint(&pair("{}", "second"))).is_err());
        assert!(scan.observe(&checkpoint(&pair("{}", "unknown"))).is_err());
        scan.finish().unwrap();
    }

    #[test]
    fn a_stored_result_is_compared_with_what_was_installed() {
        const CHANGED: Result<(), &str> = Err("compacted tool result changed after it was stored");
        let records = pair("{}", "step");
        let say = |view: &mut [ResponseItemEnvelope], output: serde_json::Value| {
            let ResponseItem::FunctionCallOutput { output: said, .. } = &mut view[1].item else {
                unreachable!()
            };
            *said = serde_json::from_value(output).unwrap();
        };
        let stored = |view: &[ResponseItemEnvelope]| {
            let items: Vec<_> = view
                .iter()
                .cloned()
                .map(RolloutItem::ResponseItem)
                .collect();
            let mut scan = ToolJournalScan::default();
            for item in &records {
                scan.observe(item).unwrap();
            }
            scan.observe(&checkpoint(&items))
        };
        // Whatever a result holds reads back as it was installed, masked results too.
        for output in [
            json!("[result masked]"),
            json!("caf\u{e9} \u{1f980}\n\u{0}"),
            json!([
                {"type": "input_text", "text": "a"},
                {"type": "input_image", "image_url": "data:image/png;base64,AA==", "detail": "high"},
                {"type": "input_image", "file_id": "file"},
                {"type": "input_audio", "audio_url": "data:audio/wav;base64,AA=="},
                {"type": "encrypted_content", "encrypted_content": "x"},
            ]),
        ] {
            let mut view = envelopes(&records);
            say(&mut view, output);
            ToolJournalEntry::seal_results(&mut view);
            assert_eq!(stored(&view), Ok(()));
            say(&mut view, json!("RESULT_DIFFERENT"));
            assert_eq!(stored(&view), CHANGED);

            // A later pass may mask what an earlier view was stored with.
            let history = envelopes(&records);
            assert_eq!(ToolJournalScan::check_replacement(&history, &view), Ok(()));
            ToolJournalEntry::seal_results(&mut view);
            assert_eq!(stored(&view), Ok(()));
        }
        // A view of an older version has no digest, and a call never gets one.
        let mut view = envelopes(&records);
        assert_eq!(stored(&view), Ok(()));
        ToolJournalEntry::seal_results(&mut view);
        let sealed = |at: usize| {
            view[at]
                .metadata
                .as_ref()
                .unwrap()
                .installed_result_digest
                .is_some()
        };
        assert_eq!([sealed(0), sealed(1)], [false, true]);
    }

    #[test]
    fn group_before_latest_skips_unjournaled_items_and_needs_two_steps() {
        let user = || {
            ResponseItemEnvelope::new(
                serde_json::from_value(json!({
                    "type":"message", "role":"user",
                    "content":[{"type":"input_text","text":"note"}]
                }))
                .unwrap(),
            )
        };
        let first = envelopes(&pair("{}", "first"));
        let second = envelopes(&pair(r#"{"x":1}"#, "second"));
        let third = envelopes(&pair(r#"{"x":2}"#, "third"));
        let history = [
            vec![user()],
            first.clone(),
            vec![user()],
            second.clone(),
            vec![user()],
            third,
        ]
        .concat();
        assert_eq!(ToolJournalEntry::latest_group(&history), Ok(vec![7, 8]));
        assert_eq!(
            ToolJournalEntry::group_before_latest(&history),
            Ok(vec![4, 5])
        );
        assert_eq!(
            ToolJournalEntry::group_before_latest(&history[..6]),
            Ok(vec![1, 2])
        );
        assert_eq!(
            ToolJournalEntry::group_before_latest(&history[..3]),
            Ok(vec![])
        );
        assert_eq!(ToolJournalEntry::group_before_latest(&[user()]), Ok(vec![]));

        // An incomplete earlier step is refused like an incomplete latest one.
        let broken = [first[..1].to_vec(), second].concat();
        assert!(ToolJournalEntry::group_before_latest(&broken).is_err());
    }

    #[test]
    fn the_step_before_the_latest_can_pass_over_steps() {
        let first = envelopes(&pair("{}", "first"));
        let second = envelopes(&pair(r#"{"x":1}"#, "second"));
        let third = envelopes(&pair(r#"{"x":2}"#, "third"));
        let fourth = envelopes(&pair(r#"{"x":3}"#, "fourth"));
        let history = [first.clone(), second, third, fourth].concat();
        let before = |skipped: &[usize]| {
            ToolJournalEntry::group_before_latest_skipping(&history, |group| {
                skipped.contains(&group[0])
            })
        };
        assert_eq!(before(&[]), Ok(vec![4, 5]));
        assert_eq!(before(&[4]), Ok(vec![2, 3]));
        assert_eq!(before(&[4, 2]), Ok(vec![0, 1]));
        // Every earlier step is passed over, so there is none.
        assert_eq!(before(&[4, 2, 0]), Ok(vec![]));
        // The latest step itself is never offered to the skip.
        assert_eq!(before(&[6]), Ok(vec![4, 5]));

        // A step that is passed over must still be complete.
        let broken = [first[..1].to_vec(), history[2..].to_vec()].concat();
        assert!(
            ToolJournalEntry::group_before_latest_skipping(&broken, |group| group[0] != 0).is_err()
        );
    }

    #[test]
    fn a_view_installs_only_over_its_history_plus_its_own_result() {
        let user = || {
            ResponseItemEnvelope::new(
                serde_json::from_value(json!({
                    "type":"message", "role":"user",
                    "content":[{"type":"input_text","text":"note"}]
                }))
                .unwrap(),
            )
        };
        let [call, result] = envelopes(&pair("{}", "step")).try_into().unwrap();
        let built = vec![user(), call.clone()];
        let installable = |history: &[ResponseItemEnvelope]| {
            ToolJournalEntry::recorded_result(history, built.len(), &result).cloned()
        };
        let with = |last: ResponseItemEnvelope| [built.clone(), vec![last]].concat();

        // Exactly the result. The recorded item is returned, not the copy.
        let mut recorded = result.clone();
        recorded.metadata.get_or_insert_default().history_sequence = Some(7);
        assert_eq!(installable(&with(recorded.clone())), Some(recorded));

        // The result is not recorded yet.
        assert_eq!(installable(&built), None);
        // Another item took its place, so the length alone would pass.
        assert_eq!(installable(&with(user())), None);
        // Another item followed it.
        assert_eq!(
            installable(&[with(result.clone()), vec![user()]].concat()),
            None
        );

        // The same tag on other text, which the step digest does not cover.
        let mut rewritten = result.clone();
        let ResponseItem::FunctionCallOutput { output, .. } = &mut rewritten.item else {
            unreachable!()
        };
        output.body = codex_protocol::models::FunctionCallOutputBody::Text("other".into());
        assert_eq!(installable(&with(rewritten)), None);

        // The same text with no tag, with the call's tag, or from another step.
        let mut untagged = result.clone();
        untagged.metadata = None;
        assert_eq!(installable(&with(untagged)), None);
        let mut intent = result.clone();
        intent.metadata = call.metadata;
        assert_eq!(installable(&with(intent)), None);
        let [_, foreign] = envelopes(&pair("{}", "another step")).try_into().unwrap();
        assert_eq!(installable(&with(foreign)), None);

        // A result that the handler never tagged cannot be matched at all.
        let mut copy = result.clone();
        copy.metadata = None;
        assert_eq!(
            ToolJournalEntry::recorded_result(&with(result.clone()), built.len(), &copy),
            None
        );
        assert_eq!(
            ToolJournalEntry::recorded_result(&with(result.clone()), usize::MAX, &result),
            None
        );
    }

    /// One journaled step with `number` on both of its records, read back
    /// from its rollout lines.
    fn numbered(step: &str, number: u32) -> Vec<ResponseItemEnvelope> {
        let [call, result] = pair(&json!({ "step": step }).to_string(), step);
        let stamp = |record: RolloutItem| {
            let RolloutItem::ResponseItem(mut envelope) = record else {
                unreachable!()
            };
            envelope.metadata.get_or_insert_default().step_number = Some(number);
            record_line(envelope)
        };
        vec![stamp(call), stamp(result)]
    }

    fn record_line(envelope: ResponseItemEnvelope) -> ResponseItemEnvelope {
        let wire = serde_json::to_string(&RolloutItem::ResponseItem(envelope)).unwrap();
        let RolloutItem::ResponseItem(envelope) = serde_json::from_str(&wire).unwrap() else {
            unreachable!()
        };
        envelope
    }

    #[test]
    fn a_step_is_found_by_its_recorded_number_and_never_by_its_place() {
        let unnumbered = envelopes(&pair("{}", "legacy"));
        assert_eq!(ToolJournalEntry::next_step_number(&unnumbered), 1);
        assert_eq!(ToolJournalEntry::numbered_step(&unnumbered, 1), None);

        let history = [
            unnumbered,
            numbered("one", 1),
            numbered("two", 2),
            numbered("three", 3),
        ]
        .concat();
        assert_eq!(ToolJournalEntry::next_step_number(&history), 4);
        assert_eq!(ToolJournalEntry::numbered_step(&history, 1), Some(2));
        assert_eq!(ToolJournalEntry::numbered_step(&history, 3), Some(6));
        assert_eq!(ToolJournalEntry::numbered_step(&history, 0), None);
        assert_eq!(ToolJournalEntry::numbered_step(&history, 4), None);

        // A view that dropped step 2 leaves the other numbers alone, and the
        // next step still takes a number no kept step has.
        let view = [numbered("one", 1), numbered("three", 3)].concat();
        assert_eq!(ToolJournalEntry::numbered_step(&view, 3), Some(2));
        assert_eq!(ToolJournalEntry::numbered_step(&view, 2), None);
        assert_eq!(ToolJournalEntry::next_step_number(&view), 4);

        // A number without a journal record names nothing.
        let mut untagged = numbered("one", 1);
        for envelope in &mut untagged {
            envelope.metadata.get_or_insert_default().tool_journal = None;
        }
        assert_eq!(ToolJournalEntry::numbered_step(&untagged, 1), None);
        assert_eq!(ToolJournalEntry::next_step_number(&untagged), 1);

        // Two steps with one number name nothing either.
        let repeated = [numbered("one", 1), numbered("two", 1)].concat();
        assert_eq!(ToolJournalEntry::numbered_step(&repeated, 1), None);
    }

    #[test]
    fn a_start_point_inside_a_step_splits_it() {
        let first = envelopes(&pair("{}", "first"));
        let second = envelopes(&pair(r#"{"x":1}"#, "second"));
        let history = [first, second].concat();
        let splits: Vec<_> = (0..=history.len() + 1)
            .map(|at| ToolJournalEntry::splits_group(&history, at))
            .collect();
        assert_eq!(splits, [false, true, false, true, false, false]);
        assert!(!ToolJournalEntry::splits_group(&[], 0));
    }

    #[test]
    fn checkpoint_without_journal_metadata_is_only_valid_before_the_first_group() {
        let mut scan = ToolJournalScan::default();
        for item in pair("{}", "one") {
            scan.observe(&item).unwrap();
        }
        let changed = checkpoint(&pair(r#"{"cmd":"changed"}"#, "one"));
        assert_eq!(
            scan.observe(&changed),
            Err("compacted tool group differs from the original journal")
        );

        // Removing the entire sidecar must not let the changed call pass.
        let mut wire = serde_json::to_value(changed).unwrap();
        let payload = wire["payload"].as_object_mut().unwrap();
        payload.remove("replacement_history_metadata").unwrap();
        let unmarked = serde_json::from_value(wire).unwrap();
        let mut legacy = ToolJournalScan::default();
        legacy.observe(&unmarked).unwrap();
        legacy.finish().unwrap();
        assert_eq!(
            scan.observe(&unmarked),
            Err("compaction checkpoint is missing the latest tool journal group")
        );
    }

    #[test]
    fn every_checkpoint_must_end_with_the_latest_canonical_step() {
        // The two steps have identical calls, arguments and outcomes.
        let first = pair("{}", "first");
        let second = pair("{}", "second");
        let mut scan = ToolJournalScan::default();
        scan.observe(&checkpoint(&[])).unwrap();
        for item in &first {
            scan.observe(item).unwrap();
        }
        scan.observe(&checkpoint(&first)).unwrap();
        for item in &second {
            scan.observe(item).unwrap();
        }
        let both = [first.clone(), second.clone()].concat();
        scan.observe(&checkpoint(&both)).unwrap();
        scan.observe(&checkpoint(&second)).unwrap();

        let summary_only = RolloutItem::Compacted(Box::new(
            serde_json::from_value(json!({"message":"summary"})).unwrap(),
        ));
        for missing in [
            summary_only,
            checkpoint(&[]),
            checkpoint(&first),
            checkpoint(&[second, first].concat()),
        ] {
            assert_eq!(
                scan.observe(&missing),
                Err("compaction checkpoint is missing the latest tool journal group")
            );
        }
    }

    #[test]
    fn a_replacement_is_checked_by_the_resume_rules_before_it_is_installed() {
        let first = envelopes(&pair("{}", "first"));
        let second = envelopes(&pair("{}", "second"));
        let both = [first.clone(), second.clone()].concat();
        let check = ToolJournalScan::check_replacement;
        check(&[], &[]).unwrap();
        check(&both, &both).unwrap();
        check(&both, &second).unwrap();
        for missing in [&[][..], &first] {
            assert_eq!(
                check(&both, missing),
                Err("compaction checkpoint is missing the latest tool journal group")
            );
        }
        // Neither side may hide a call that has no recorded outcome.
        assert!(check(&both[..3], &first).is_err());
        assert!(check(&both, &both[..3]).is_err());
        let open_tail = [&second[..], &first[..1]].concat();
        assert!(check(&both, &open_tail).is_err());
    }

    #[test]
    fn reject_changed_name_call_id_or_outcome_digest() {
        let item = call("a", "{}");
        let entry = ToolJournalEntry::group("turn", "one", [&item].into_iter())
            .unwrap()
            .remove(0);
        let mut renamed = item.clone();
        let ResponseItem::FunctionCall { name, .. } = &mut renamed else {
            unreachable!()
        };
        *name = "other".into();
        for changed in [renamed, call("b", "{}")] {
            assert_eq!(
                ToolJournalScan::default().observe(&record(changed, entry.clone())),
                Err("tool call ID or argument digest changed")
            );
        }
        let mut scan = ToolJournalScan::default();
        scan.observe(&record(item, entry.clone())).unwrap();
        let output = serde_json::from_value(json!({
            "type":"function_call_output", "call_id":"a", "output":"done"
        }))
        .unwrap();
        let mut outcome = entry.into_outcome(&output).unwrap();
        outcome.digest = "changed".into();
        assert_eq!(
            scan.observe(&record(output, outcome)),
            Err("tool outcome does not match its group")
        );
    }

    #[test]
    fn reject_invalid_version_and_boundaries() {
        let item = call("id", "{}");
        let entry = ToolJournalEntry::group("turn", "step", [&item].into_iter())
            .unwrap()
            .remove(0);
        for invalid in [
            ToolJournalEntry {
                version: 2,
                ..entry.clone()
            },
            ToolJournalEntry {
                turn: String::new(),
                ..entry.clone()
            },
            ToolJournalEntry {
                step: String::new(),
                ..entry.clone()
            },
            ToolJournalEntry {
                index: 1,
                ..entry.clone()
            },
            ToolJournalEntry { count: 0, ..entry },
        ] {
            assert_eq!(
                ToolJournalScan::default().observe(&record(item.clone(), invalid)),
                Err("invalid tool journal version or group boundary")
            );
        }
    }

    #[test]
    fn reject_reused_step_even_with_a_self_consistent_new_digest() {
        let mut scan = ToolJournalScan::default();
        for item in pair("{}", "same") {
            scan.observe(&item).unwrap();
        }
        assert_eq!(
            scan.observe(&pair(r#"{"cmd":"different"}"#, "same")[0]),
            Err("duplicate tool step in rollout")
        );
    }

    #[test]
    fn invalid_latest_group_stops_compaction_and_cannot_be_repaired_by_a_checkpoint() {
        let first = pair("{}", "one");
        let second = pair("{}", "two");
        let mut history = envelopes(&first);
        history.extend(envelopes(&second));
        let ResponseItem::FunctionCallOutput { call_id, .. } = &mut history[3].item else {
            unreachable!()
        };
        *call_id = Some("wrong".into());
        assert_eq!(
            ToolJournalEntry::latest_group(&history),
            Err("tool result does not match the pending call")
        );
        assert_eq!(ToolJournalEntry::latest_group(&[]), Ok(Vec::new()));

        let mut scan = ToolJournalScan::default();
        for record in first.iter().chain(&second[..1]) {
            scan.observe(record).unwrap();
        }
        for replacement in [checkpoint(&[]), checkpoint(&first), checkpoint(&second)] {
            assert!(
                scan.observe(&replacement)
                    .unwrap_err()
                    .contains("uncertain tool outcome")
            );
        }
        assert!(scan.observe_item(&history[3]).is_err());
        assert!(scan.finish().is_err());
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

    #[test]
    fn a_step_takes_only_its_own_calls_in_order() {
        let (a, b) = (call("a", "{}"), call("b", "{}"));
        let step = |turn: &str, step: &str| {
            ToolJournalEntry::group(turn, step, [&a, &b].into_iter()).unwrap()
        };
        let ours = step("turn", "one");
        let after_first = |second: RolloutItem| {
            let mut scan = ToolJournalScan::default();
            scan.observe(&record(a.clone(), ours[0].clone())).unwrap();
            scan.observe(&second)
        };
        after_first(record(b.clone(), ours[1].clone())).unwrap();
        let longer = ToolJournalEntry {
            count: 3,
            ..ours[1].clone()
        };
        let same_id = ToolJournalEntry {
            index: 1,
            ..ours[0].clone()
        };
        for wrong in [
            after_first(record(b.clone(), step("turn", "two").remove(1))),
            after_first(record(b.clone(), step("other", "one").remove(1))),
            after_first(record(b.clone(), longer)),
            after_first(record(a.clone(), same_id)),
            // The second call without the first.
            ToolJournalScan::default().observe(&record(b.clone(), ours[1].clone())),
        ] {
            assert_eq!(wrong, Err("inconsistent tool call group"));
        }
    }

    #[test]
    fn custom_and_client_search_calls_are_journaled_too() {
        let item =
            |value: serde_json::Value| -> ResponseItem { serde_json::from_value(value).unwrap() };
        let group =
            |call: &ResponseItem| ToolJournalEntry::group("turn", "step", [call].into_iter());
        let custom = item(
            json!({"type":"custom_tool_call","call_id":"a","name":"apply_patch","input":"diff"}),
        );
        let done = item(json!({"type":"custom_tool_call_output","call_id":"a","output":"done"}));
        group(&custom)
            .unwrap()
            .remove(0)
            .into_outcome(&done)
            .unwrap();
        let search = |execution: &str| {
            item(
                json!({"type":"tool_search_call","call_id":"a","execution":execution,"arguments":{}}),
            )
        };
        assert!(group(&search("client")).is_ok());
        assert_eq!(group(&search("server")), Err("expected a direct tool call"));
        let from = |namespace: &str| {
            item(
                json!({"type":"function_call","call_id":"a","namespace":namespace,"name":"read","arguments":"{}"}),
            )
        };
        assert_ne!(group(&from("one")), group(&from("two")));
    }

    #[test]
    fn a_view_is_not_installed_over_an_item_that_came_before_the_result() {
        let [call, result] = envelopes(&pair("{}", "step")).try_into().unwrap();
        let note = ResponseItemEnvelope::new(
            serde_json::from_value(json!({"type":"message","role":"user","content":[]})).unwrap(),
        );
        let late = [call.clone(), note, result.clone()];
        assert_eq!(ToolJournalEntry::recorded_result(&late, 1, &result), None);
        let mut named = result.clone();
        let ResponseItem::FunctionCallOutput { name, .. } = &mut named.item else {
            unreachable!()
        };
        *name = Some("other".into());
        assert_eq!(
            ToolJournalEntry::recorded_result(&[call, named], 1, &result),
            None
        );
    }

    /// Two items the unit tests never put between journal records: a message
    /// inside a step, and one between two steps.
    #[test]
    fn steps_are_found_across_a_message() {
        let note = ResponseItemEnvelope::new(
            serde_json::from_value(json!({"type":"message","role":"user","content":[]})).unwrap(),
        );
        let [one, two, three] = [
            ("{}", "one"),
            (r#"{"x":1}"#, "two"),
            (r#"{"x":2}"#, "three"),
        ]
        .map(|(args, step)| envelopes(&pair(args, step)));
        let items = [
            vec![one[0].clone(), note.clone(), one[1].clone(), note],
            two,
            three,
        ]
        .concat();
        assert_eq!(ToolJournalEntry::latest_group(&items[..3]), Ok(vec![0, 2]));
        // The step before the latest did nothing and follows the message.
        assert_eq!(
            ToolJournalEntry::group_before_latest_skipping(&items, |group| group == [4, 5]),
            Ok(vec![0, 2])
        );
        // A message right after a boundary inside a step does not hide it.
        assert!(ToolJournalEntry::splits_group(&items, 1));
        // A view may not bring a step the journal never recorded.
        let foreign = envelopes(&pair(r#"{"x":9}"#, "foreign"));
        let view = [foreign, items[6..].to_vec()].concat();
        assert!(ToolJournalScan::check_replacement(&items, &view).is_err());
    }
}
