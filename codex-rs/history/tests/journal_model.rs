//! A Stateright model of one Skel thread and its tool journal.
//!
//! The recovery fixtures test the crash points someone listed. This model tries
//! every order of the same actions within a small bound. The records, their
//! JSON form, the group lookups, the resume scan and the comparison that lets a
//! view be installed are the real ones. The rest of the turn loop is modeled by
//! hand, so the fixtures still prove that the code matches it.
//!
//! What the model takes from the code:
//! - Every record is appended to the rollout in order. Only an append that holds
//!   a journal record is synced before the thread goes on, so a crash can lose
//!   any unsynced tail, and part of a batch.
//! - A resume records a result for each call that a crash left without one, in the code's own
//!   words, `ToolJournalScan::lost_results`, and syncs what it accepts before it takes a turn.
//! - The whole step is durable before its first call runs, and each result is
//!   durable before the next call runs.
//!
//! Where the model differs from the code:
//! - A user message can be recorded at any point, even inside a step. Skel queues
//!   most input while a turn runs, so this tries more orders than it can reach.
//! - The install compares and replaces the history in one action. The code must
//!   do both under one lock for the model to speak for it. The comparison is the
//!   code's own, `ToolJournalEntry::recorded_result`.
//! - A group that holds `checkpoint` and another call is refused by a rule the
//!   model writes out. The model cannot see the code miss that rule, and the code
//!   once did. `a_checkpoint_beside_another_call_is_contained` drops the rule to
//!   show what the journal still guarantees then.
//! - An interrupt has no action of its own. Calls that have not started are
//!   answered as aborted, and a turn that ends before the install leaves what a
//!   crash and a resume leave.
//! - Extras, which a view holds only if there is room, are a choice of the
//!   action that builds it, since there are no sizes. With them a view also
//!   keeps every earlier accepted checkpoint, and a fallback the work before a
//!   latest step that did nothing. Without them it holds what the ordinary
//!   rules keep. Core's compaction tests cover the choice.
//! - Damaged and retried lines are left to the thread store's own tests, and
//!   masked results to Core's compaction tests.
//!
//! `from_step`, under Skel's `skel_from_step` setting:
//! - Every step has a number, taken from the code's own
//!   `ToolJournalEntry::next_step_number` and stamped on its records.
//! - A `checkpoint` call may name one. The step is found by the code's own
//!   `numbered_step`, and the code's `splits_group` checks where it starts.
//!   Everything before it stays as recorded, and the rules above choose what
//!   stays from it on.
//! - The model has no text or reasoning sent with a step, so a step starts at
//!   its first call. Core's session tests cover the walk back over those.
//! - It has no token budget either. A view that keeps too much is a rejection
//!   in the code, and a rejection is already one of the outcomes here.

// The helpers are handed to iterators over `&Item` as they are.
#![allow(clippy::trivially_copy_pass_by_ref)]
#![allow(clippy::expect_used)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::rc::Rc;

use codex_history::CompactedItem;
use codex_history::ResponseItemEnvelope;
use codex_history::RolloutItem;
use codex_history::ToolJournalEntry;
use codex_history::ToolJournalScan;
use codex_protocol::models::ResponseItem;
use serde_json::json;
use stateright::Checker;
use stateright::HasDiscoveries;
use stateright::Model;
use stateright::Property;

/// How far one run of the checker goes.
#[derive(Clone, Copy, Debug)]
struct Bound {
    steps: u8,
    crashes: u8,
    user_messages: u8,
    fallbacks: u8,
    /// Whether the model sends steps of two calls, and `checkpoint` beside
    /// another call.
    groups: bool,
    /// Whether a `checkpoint` call may name a step.
    from_step: bool,
}

impl Bound {
    /// Every kind of step, within two steps.
    const WIDE: Self = Self {
        steps: 2,
        crashes: 2,
        user_messages: 2,
        fallbacks: 1,
        groups: true,
        from_step: true,
    };
    /// Five steps of one call each. A view that keeps earlier steps needs
    /// four: one to keep, one to replace, the one before the call and the
    /// call. A second such view over the first needs a fifth.
    const DEEP: Self = Self {
        steps: 5,
        crashes: 0,
        user_messages: 1,
        fallbacks: 0,
        groups: false,
        from_step: true,
    };
}

const MAX_TASKS: usize = 10;

const RUNS_ONCE: &str = "no side effect runs twice";
const HAS_RESULTS: &str = "no finished step lacks a result";
const VIEW_PASSES: &str = "every view passes the resume rules";
const KEEPS_NEWEST: &str = "a view keeps exactly the newest steps";
const KEEPS_USER: &str = "no user message is lost";
const NOT_STALE: &str = "no candidate is installed after other growth";
const REBUILDS: &str = "a cold resume rebuilds the live view";
const CAN_RESUME: &str = "a thread between steps can always resume";
const NEVER_REFUSED: &str = "a crash never keeps a thread from going on";
const ONLY_FIRST: &str = "only the first lost result of a step is unknown";
const DURABLE: &str = "a thread between steps has its journal on disk";
const INSTALLED: &str = "a checkpoint is installed";
const DROPPED: &str = "a stale candidate is dropped";
const RESUMED_VIEW: &str = "a thread resumes from a checkpoint";
const WENT_ON: &str = "a step comes after one whose outcome is unknown";
const BEGAN_ANEW: &str = "a call that did nothing before a crash is asked for again";
const BESIDE: &str = "a checkpoint that ran last beside another call is installed";
const KEEPS_EARLIER: &str = "a view from a step keeps what came before it as recorded";
const UNIQUE_NUMBERS: &str = "no two steps of a history share a number";
const FROM_INSTALLED: &str = "a checkpoint from a named step is installed";
const KEPT_STEPS: &str = "a checkpoint from a step keeps earlier steps";
const STACKED: &str = "a checkpoint from a step is installed over an earlier checkpoint";
const WRITE_AHEAD: &str = "a call runs only when every journal record before it is durable";
const KEPT_SUMMARIES: &str = "a view keeps an earlier checkpoint besides the ordinary steps";
const UNKNOWN_STEP: &str = "a checkpoint that names a step no longer there is rejected";

/// The calls of one model step. A task is one side effect the model wants done
/// once. It asks again for a task until the rollout holds that task's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Step {
    One {
        task: u8,
    },
    Two {
        task: u8,
    },
    /// `checkpoint` alone, from the start of the history or from the step
    /// with this number.
    Checkpoint {
        from: Option<u8>,
    },
    /// `checkpoint` beside a call for `task`. The group is refused and nothing
    /// runs, unless the loop has lost that rule.
    Mixed {
        task: u8,
        checkpoint_last: bool,
    },
}

impl Step {
    fn calls(self) -> u8 {
        match self {
            Step::One { .. } | Step::Checkpoint { .. } => 1,
            Step::Two { .. } | Step::Mixed { .. } => 2,
        }
    }

    /// Whether the call at `index` is a `checkpoint` call.
    fn is_checkpoint(self, index: u8) -> bool {
        match self {
            Step::One { .. } | Step::Two { .. } => false,
            Step::Checkpoint { .. } => true,
            Step::Mixed {
                checkpoint_last, ..
            } => (index == 1) == checkpoint_last,
        }
    }

    /// Call IDs repeat from step to step, as a provider may repeat them.
    fn call(self, index: u8) -> ResponseItem {
        let (name, arguments) = match self {
            Step::Checkpoint { from: Some(from) } => {
                ("checkpoint", json!({"summary": "s", "from_step": from}))
            }
            _ if self.is_checkpoint(index) => ("checkpoint", json!({"summary": "s"})),
            Step::One { task } | Step::Two { task } => {
                ("exec_command", json!({"task": task + index}))
            }
            Step::Mixed { task, .. } => ("exec_command", json!({"task": task, "beside": true})),
            Step::Checkpoint { .. } => unreachable!("its only call is a checkpoint"),
        };
        serde_json::from_value(json!({
            "type": "function_call",
            "call_id": format!("call-{index}"),
            "name": name,
            "arguments": arguments.to_string(),
        }))
        .expect("function call")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Output {
    Done,
    GroupRefused,
    Accepted,
    /// The accepted result, recorded with different text.
    AcceptedRewritten,
    /// Nothing older than the kept steps exists to replace, or the step the
    /// call names is not in the history.
    Rejected,
    /// Written by a resume: the call may have run.
    Unknown,
    /// Written by a resume: the call did nothing.
    NothingDone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    User(u8),
    Summary,
    /// `id` stands for the step's random ID. `number` is what the meter
    /// shows and `from_step` names.
    Call {
        id: u8,
        number: u8,
        step: Step,
        index: u8,
    },
    Result {
        id: u8,
        number: u8,
        step: Step,
        index: u8,
        output: Output,
    },
}

impl Item {
    /// The checker asks for the same few items millions of times.
    fn envelope(self) -> ResponseItemEnvelope {
        thread_local! {
            static BUILT: RefCell<HashMap<Item, ResponseItemEnvelope>> = RefCell::default();
        }
        if let Some(built) = BUILT.with_borrow(|built| built.get(&self).cloned()) {
            return built;
        }
        // A result that a resume wrote is made from other items, so nothing is borrowed here.
        let built = self.build();
        BUILT.with_borrow_mut(|all| all.insert(self, built.clone()));
        built
    }

    fn build(self) -> ResponseItemEnvelope {
        let message = |role: &str, text: String| {
            let part = if role == "user" {
                "input_text"
            } else {
                "output_text"
            };
            serde_json::from_value(json!({
                "type": "message", "role": role, "content": [{"type": part, "text": text}],
            }))
            .expect("message")
        };
        if let Item::Result {
            id,
            number,
            step,
            index,
            output: output @ (Output::Unknown | Output::NothingDone),
        } = self
        {
            return lost_result(id, number, step, index, output);
        }
        let (item, entry) = match self {
            Item::User(number) => (message("user", format!("message {number}")), None),
            Item::Summary => (message("assistant", "summary".to_string()), None),
            Item::Call {
                id, step, index, ..
            } => (step.call(index), Some(intent(id, step, index))),
            Item::Result {
                id,
                step,
                index,
                output,
                ..
            } => {
                let item: ResponseItem = serde_json::from_value(json!({
                    "type": "function_call_output",
                    "call_id": format!("call-{index}"),
                    "output": format!("{output:?}"),
                }))
                .expect("function call output");
                let outcome = intent(id, step, index)
                    .into_outcome(&item)
                    .expect("paired result");
                (item, Some(outcome))
            }
        };
        let mut envelope = ResponseItemEnvelope::new(item);
        // A live item always has metadata, since history stamps its sequence. An
        // item without any would read back from a view with empty metadata.
        let metadata = envelope.metadata.get_or_insert_default();
        metadata.tool_journal = entry.map(Box::new);
        metadata.step_number = step_number(&self).map(u32::from);
        envelope
    }
}

/// The result that the code itself gives the call at `index`. It says of a call that it did nothing
/// where the step was not written whole, where an earlier call has no result either, and of a
/// `checkpoint`.
fn lost_result(id: u8, number: u8, step: Step, index: u8, output: Output) -> ResponseItemEnvelope {
    let call = |index| Item::Call {
        id,
        number,
        step,
        index,
    };
    let done = |index| Item::Result {
        id,
        number,
        step,
        index,
        output: Output::Done,
    };
    let whole = (0..step.calls()).map(call);
    let after_others = whole
        .clone()
        .chain((0..index).map(done))
        .collect::<Vec<_>>();
    let first = whole.collect::<Vec<_>>();
    let torn = (0..=index).map(call).collect::<Vec<_>>();
    let ways = [
        (after_others, 0),
        (first, usize::from(index)),
        (torn, usize::from(index)),
    ];
    let results = ways.iter().filter_map(|(items, at)| {
        let records: Vec<_> = items.iter().copied().map(Record::Item).collect();
        scan(&records)
            .ok()?
            .lost_results()
            .ok()?
            .into_iter()
            .nth(*at)
    });
    results
        .into_iter()
        .find(|result| told(result) == output)
        .expect("the code says this of no such call")
}

/// What a result that a resume wrote says of its call.
fn told(result: &ResponseItemEnvelope) -> Output {
    match result.metadata.as_ref().is_some_and(|own| own.not_run) {
        true => Output::NothingDone,
        false => Output::Unknown,
    }
}

fn intent(id: u8, step: Step, index: u8) -> ToolJournalEntry {
    let calls: Vec<_> = (0..step.calls()).map(|index| step.call(index)).collect();
    ToolJournalEntry::group("turn", &format!("step-{id}"), calls.iter())
        .expect("valid group")
        .remove(usize::from(index))
}

fn envelopes(items: &[Item]) -> Vec<ResponseItemEnvelope> {
    items.iter().map(|item| item.envelope()).collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Record {
    Item(Item),
    View {
        items: Vec<Item>,
        checkpoint: bool,
        /// The step a checkpoint named, if it named one.
        from: Option<u8>,
        extras: bool,
    },
}

/// The record as a new process reads it back.
fn read_back(record: &Record) -> Rc<RolloutItem> {
    thread_local! {
        static READ: RefCell<HashMap<Record, Rc<RolloutItem>>> = RefCell::default();
    }
    if let Some(item) = READ.with_borrow(|read| read.get(record).cloned()) {
        return item;
    }
    let item = Rc::new(write_and_read(record));
    READ.with_borrow_mut(|read| read.insert(record.clone(), Rc::clone(&item)));
    item
}

fn write_and_read(record: &Record) -> RolloutItem {
    let item = match record {
        Record::Item(item) => RolloutItem::ResponseItem(item.envelope()),
        Record::View { items, .. } => {
            let mut view: CompactedItem =
                serde_json::from_value(json!({"message": ""})).expect("compacted item");
            view.replacement_history = Some(envelopes(items));
            RolloutItem::Compacted(Box::new(view))
        }
    };
    let line = serde_json::to_string(&item).expect("rollout line");
    serde_json::from_str(&line).expect("readable rollout line")
}

fn scan(rollout: &[Record]) -> Result<ToolJournalScan, &'static str> {
    let mut scan = ToolJournalScan::default();
    for record in rollout {
        scan.observe(&read_back(record))?;
    }
    Ok(scan)
}

/// The results that a resume records for the last step of `rollout`.
fn lost_items(rollout: &[Record]) -> Result<Vec<Item>, &'static str> {
    let lost = scan(rollout)?.lost_results()?;
    let last = rollout.iter().rev().find_map(|record| match record {
        Record::Item(Item::Call {
            id, number, step, ..
        }) => Some((*id, *number, *step)),
        _ => None,
    });
    let Some((id, number, step)) = last.filter(|_| !lost.is_empty()) else {
        return Ok(vec![]);
    };
    let is_result = |record: &&Record| matches!(record, Record::Item(Item::Result { id: own, .. }) if *own == id);
    let recorded = rollout.iter().filter(is_result).count();
    let lost = lost.into_iter().enumerate().map(|(at, envelope)| {
        let item = Item::Result {
            id,
            number,
            step,
            index: u8::try_from(recorded + at).expect("few calls"),
            output: told(&envelope),
        };
        assert_eq!(item.envelope(), envelope);
        item
    });
    Ok(lost.collect())
}

/// The newest installed view and everything recorded after it.
fn replay(rollout: &[Record]) -> Vec<Item> {
    let mut history = Vec::new();
    for record in rollout {
        match record {
            Record::Item(item) => history.push(*item),
            Record::View { items, .. } => history.clone_from(items),
        }
    }
    history
}

/// The same replay over the lines read back, as a new process sees them.
fn replay_lines(rollout: &[Record]) -> Vec<ResponseItemEnvelope> {
    let mut history = Vec::new();
    for record in rollout {
        match &*read_back(record) {
            RolloutItem::ResponseItem(envelope) => history.push(envelope.clone()),
            RolloutItem::Compacted(view) => {
                history.clone_from(view.replacement_history.as_ref().expect("stored view"));
            }
            other => unreachable!("unexpected record {other:?}"),
        }
    }
    history
}

/// A result that says its call did nothing: a rejected `checkpoint`, a call
/// of a refused group, or one that a crash came before.
fn did_nothing(item: &Item) -> bool {
    matches!(
        item,
        Item::Result {
            output: Output::Rejected | Output::GroupRefused | Output::NothingDone,
            ..
        }
    )
}

/// Whether the step at the positions `group` did nothing.
fn nothing_ran(items: &[Item], group: &[usize]) -> bool {
    let mut results = group
        .iter()
        .map(|&position| &items[position])
        .filter(|item| matches!(item, Item::Result { .. }));
    results.all(did_nothing)
}

/// Whether an item is the result of an accepted `checkpoint`.
fn is_accepted(item: &Item) -> bool {
    matches!(
        item,
        Item::Result {
            output: Output::Accepted | Output::AcceptedRewritten,
            ..
        }
    )
}

/// The positions of the last `steps` whole steps. A checkpoint keeps two: its
/// own, and the newest before it that did something, so that a second attempt
/// after a rejection still keeps the work its summary describes. A fallback
/// keeps one, and with extras the same two when the latest step did nothing.
/// With `extras`, every accepted checkpoint before the latest step stays too.
fn kept_positions(
    items: &[Item],
    steps: usize,
    pass_over: bool,
    extras: bool,
) -> Result<BTreeSet<usize>, &'static str> {
    let history = envelopes(items);
    let mut keep = BTreeSet::new();
    if steps > 0 {
        keep.extend(ToolJournalEntry::latest_group(&history)?);
    }
    if steps > 1 {
        keep.extend(ToolJournalEntry::group_before_latest_skipping(
            &history,
            |group| pass_over && nothing_ran(items, group),
        )?);
    }
    if extras {
        keep.extend(
            ToolJournalEntry::groups_newest_first(&history)
                .skip(1)
                .filter(|group| group.iter().any(|&position| is_accepted(&items[position])))
                .flatten(),
        );
    }
    Ok(keep)
}

/// Everything before `start` as recorded, and from there on the user messages
/// and the last `steps` whole steps, in source order.
fn retained(
    items: &[Item],
    start: usize,
    steps: usize,
    pass_over: bool,
    extras: bool,
) -> Result<Vec<Item>, &'static str> {
    let keep = kept_positions(items, steps, pass_over, extras)?;
    Ok(items
        .iter()
        .enumerate()
        .filter(|(position, item)| {
            *position < start || matches!(item, Item::User(_)) || keep.contains(position)
        })
        .map(|(_, item)| *item)
        .collect())
}

/// Whether a checkpoint over `items` replaces anything from `start` on:
/// something the model wrote or a tool returned before the steps it keeps. A
/// step that did nothing between the two kept steps does not count.
fn replaces_something(items: &[Item], start: usize, pass_over: bool) -> Result<bool, &'static str> {
    let first = kept_positions(items, 2, pass_over, /*extras*/ false)?
        .first()
        .copied()
        .unwrap_or(0);
    Ok(items[start.min(first)..first]
        .iter()
        .any(|item| !matches!(item, Item::User(_))))
}

fn step_id(item: &Item) -> Option<u8> {
    match item {
        Item::Call { id, .. } | Item::Result { id, .. } => Some(*id),
        Item::User(_) | Item::Summary => None,
    }
}

fn step_number(item: &Item) -> Option<u8> {
    match item {
        Item::Call { number, .. } | Item::Result { number, .. } => Some(*number),
        Item::User(_) | Item::Summary => None,
    }
}

/// Where the step numbered `number` starts, found by hand and not by the
/// journal, so that the journal's own lookup is checked against it.
fn start_of(items: &[Item], number: u8) -> Option<usize> {
    items
        .iter()
        .position(|item| step_number(item) == Some(number))
}

/// Every call and result, in order.
fn all_steps(items: &[Item]) -> Vec<Item> {
    let is_step = |item: &&Item| step_id(item).is_some();
    items.iter().filter(is_step).copied().collect()
}

/// The calls and results a view over `items` must keep, found by ID and not by
/// the journal, so that the journal's own lookup is checked against it. Every
/// view keeps the newest step. A checkpoint also keeps the newest step before
/// it that did something, and one that named a step keeps every step before
/// that one. With extras a fallback keeps that step if the newest did nothing,
/// and every view keeps the accepted checkpoints before the newest step.
fn steps_to_keep(items: &[Item], checkpoint: bool, from: Option<u8>, extras: bool) -> Vec<Item> {
    let start = from.and_then(|number| start_of(items, number)).unwrap_or(0);
    let ids: BTreeSet<_> = items.iter().filter_map(step_id).collect();
    let of = |id: u8| items.iter().filter(move |item| step_id(item) == Some(id));
    let mut newest = ids.into_iter().rev();
    let did_something = |id: &u8| {
        !of(*id)
            .filter(|item| matches!(item, Item::Result { .. }))
            .all(did_nothing)
    };
    let latest = newest.next();
    let mut keep: BTreeSet<_> = latest.into_iter().collect();
    if checkpoint || (extras && !latest.as_ref().is_some_and(did_something)) {
        keep.extend(newest.find(did_something));
    }
    if extras {
        keep.extend(
            items
                .iter()
                .filter(|item| is_accepted(item))
                .filter_map(step_id),
        );
    }
    items
        .iter()
        .enumerate()
        .filter(|(position, item)| {
            step_id(item).is_some_and(|id| *position < start || keep.contains(&id))
        })
        .map(|(_, item)| *item)
        .collect()
}

/// Each installed view of a checkpoint that named a step: the history it
/// replaced, the number it named and its place in the rollout.
fn from_views(state: &State) -> impl Iterator<Item = (Vec<Item>, u8, usize)> + '_ {
    state
        .rollout
        .iter()
        .enumerate()
        .filter_map(|(position, record)| match record {
            Record::View {
                from: Some(number), ..
            } => Some((replay(&state.rollout[..position]), *number, position)),
            _ => None,
        })
}

/// Whether a step comes after a result that a resume wrote with this output.
fn went_on_after(state: &State, output: Output) -> bool {
    let is_lost = |record: &Record| matches!(record, Record::Item(Item::Result { output: own, .. }) if *own == output);
    let lost = state.rollout.iter().position(is_lost);
    lost.is_some_and(|lost| {
        let mut later = state.rollout[lost..].iter();
        later.any(|record| matches!(record, Record::Item(Item::Call { .. })))
    })
}

/// A step whose calls or results are still being recorded.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Group {
    id: u8,
    number: u8,
    step: Step,
    /// The next call to run or record.
    index: u8,
    /// Whether the last journal append is known to be on disk.
    acknowledged: bool,
    /// The result of that call, once it has run and before it is recorded.
    output: Option<Output>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Candidate {
    view: Vec<Item>,
    /// The step the call named, if it named one.
    from: Option<u8>,
    extras: bool,
    built_at: usize,
    result: Item,
    /// Set by the actions that make the candidate stale, and never read by the
    /// install, so that the property does not repeat the install's own check.
    stale: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Session {
    Live {
        history: Vec<Item>,
        group: Option<Group>,
        candidate: Option<Candidate>,
    },
    Down,
    Refused {
        reason: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct State {
    session: Session,
    rollout: Vec<Record>,
    /// How many records a crash cannot lose.
    synced: usize,
    /// How often each task's side effect happened.
    effects: [u8; MAX_TASKS],
    steps: u8,
    crashes: u8,
    user_messages: u8,
    fallbacks: u8,
    // What happened, for the properties only.
    /// The journal refused to build or install a view.
    refused_view: bool,
    stale_install: bool,
    dropped: bool,
    resumed_view: bool,
    /// A call named a step that an earlier view had replaced.
    unknown_step: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    One,
    Two,
    Checkpoint {
        from: Option<u8>,
    },
    Mixed,
    /// The same group with `checkpoint` as its last call. A refused group is the
    /// same either way, so only a loop that runs the group asks for it.
    MixedLast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// The model answers with calls, and the whole step is appended.
    Begin(Request),
    /// The pending journal append is synced, with everything before it.
    Sync,
    /// Run the next call. Its side effect happens here. A `checkpoint` builds its
    /// view, with extras or without.
    Run {
        extras: bool,
    },
    /// Append the result of the call that ran.
    RecordResult {
        rewritten: bool,
    },
    /// Close the step, then install or drop its candidate.
    Finish,
    UserMessage,
    Fallback {
        extras: bool,
    },
    /// The process dies and the last `lost` unsynced records go with it.
    Crash {
        lost: usize,
    },
    Resume,
    /// The process dies while it writes the results of a resume, after `wrote` of them.
    ResumeCut {
        wrote: usize,
    },
}

/// A deliberate bug in the modeled turn loop. Each must break its property, or
/// the property proves nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bug {
    RunBeforeSync,
    ResumeWithoutScan,
    /// The resume says of a call that may have run that it did nothing.
    ResumeDeniesEffects,
    ResumeWithoutSync,
    FinishBeforeLastResult,
    InstallWithoutCheck,
    InstallOnLengthAlone,
    FallbackDropsLatestStep,
    /// A fallback keeps the step before the latest even when the latest did
    /// something.
    FallbackKeepsTwoSteps,
    /// A fallback with extras keeps the latest step alone even when it did
    /// nothing, and drops the work before it.
    FallbackKeepsOnlyIdleStep,
    /// A view with extras drops an earlier accepted checkpoint, which holds the
    /// only copy of its summary.
    ExtrasDropSummaries,
    InstallWithoutRecord,
    ReuseStepId,
    /// The bug the recovery fixtures found on 22 December 2026: the group is
    /// not refused, so `checkpoint` runs beside another call.
    MixedNotRefused,
    /// The bug a review found the same day: a checkpoint keeps the step before
    /// it even when that step did nothing, such as its own rejected first
    /// attempt, and drops the work its summary describes.
    KeepsStepThatDidNothing,
    /// The replacement starts one record into the step the call names, and
    /// nothing checks where it starts.
    FromStepInsideStep,
    /// The call names a step and the view is built from the start of the
    /// history all the same.
    FromStepDropsEarlier,
    /// The number is read as a place: the fifth step of the history, where
    /// the call means the step that was shown as step 5. The two differ once
    /// a view has dropped a step.
    FromStepByPlace,
    /// A step is numbered by counting the steps in the history, so a number
    /// comes back after a view drops a step.
    NumbersByCount,
}

struct Thread {
    bug: Option<Bug>,
    bound: Bound,
}

impl Thread {
    fn has(&self, bug: Bug) -> bool {
        self.bug == Some(bug)
    }

    fn is_finished(&self, group: &Group) -> bool {
        let early = u8::from(self.has(Bug::FinishBeforeLastResult));
        group.output.is_none() && group.index + early >= group.step.calls()
    }

    fn install(
        &self,
        state: &mut State,
        view: Vec<Item>,
        checkpoint: bool,
        from: Option<u8>,
        extras: bool,
    ) {
        let Session::Live { history, .. } = &mut state.session else {
            unreachable!("only a live thread installs a view");
        };
        if ToolJournalScan::check_replacement(&envelopes(history), &envelopes(&view)).is_err() {
            state.refused_view = true;
            return;
        }
        history.clone_from(&view);
        if !self.has(Bug::InstallWithoutRecord) {
            state.rollout.push(Record::View {
                items: view,
                checkpoint,
                from,
                extras,
            });
        }
    }

    /// The number the next step gets.
    fn next_number(&self, history: &[Item]) -> u8 {
        if self.has(Bug::NumbersByCount) {
            let steps: BTreeSet<_> = history.iter().filter_map(step_id).collect();
            return u8::try_from(steps.len() + 1).expect("few steps");
        }
        // The code's own numbering, on the records it reads.
        u8::try_from(ToolJournalEntry::next_step_number(&envelopes(history))).expect("few steps")
    }

    /// Where a checkpoint that names the step `number` starts replacing, or
    /// `None` if the call is rejected for the step it names.
    fn start_from(&self, expected: &[Item], number: u8) -> Option<usize> {
        let history = envelopes(expected);
        let start = if self.has(Bug::FromStepByPlace) {
            let mut ids = Vec::new();
            for id in expected.iter().filter_map(step_id) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            let id = *ids.get(usize::from(number).checked_sub(1)?)?;
            expected.iter().position(|item| step_id(item) == Some(id))
        } else {
            // The code's own lookup, by the number recorded with the step.
            ToolJournalEntry::numbered_step(&history, u32::from(number))
        }?;
        if self.has(Bug::FromStepInsideStep) {
            return Some(start + 1);
        }
        // The builder refuses a start inside a step, and the call is rejected.
        (!ToolJournalEntry::splits_group(&history, start)).then_some(start)
    }

    /// What the `checkpoint` handler builds over `expected`, which is the
    /// history plus the result it is about to return: the view and whether it
    /// holds extras, or `None` when the call is rejected. The call is judged
    /// without extras, and a view that replaces nothing with them has none.
    fn checkpoint_view(
        &self,
        expected: &[Item],
        from: Option<u8>,
        extras: bool,
    ) -> Result<Option<(Vec<Item>, bool)>, &'static str> {
        let start = match from {
            None => 0,
            Some(number) => match self.start_from(expected, number) {
                Some(start) => start,
                None => return Ok(None),
            },
        };
        let pass_over = !self.has(Bug::KeepsStepThatDidNothing);
        if !replaces_something(expected, start, pass_over)? {
            return Ok(None);
        }
        let start = if self.has(Bug::FromStepDropsEarlier) {
            0
        } else {
            start
        };
        if extras {
            let kept = !self.has(Bug::ExtrasDropSummaries);
            let view = retained(expected, start, 2, pass_over, kept)?;
            if view.len() < expected.len() {
                return Ok(Some((view, true)));
            }
        }
        let view = retained(expected, start, 2, pass_over, /*extras*/ false)?;
        Ok(Some((view, false)))
    }
}

impl State {
    /// Whether the thread is live and between two steps.
    fn is_between_steps(&self) -> bool {
        matches!(self.session, Session::Live { group: None, .. })
    }

    /// The first task without a recorded result. The model asks for it next. What became of one whose
    /// outcome is unknown is for the person to find out.
    fn next_task(&self) -> u8 {
        let done = self.rollout.iter().filter(|record| {
            matches!(
                record,
                Record::Item(Item::Result {
                    output: Output::Done | Output::Unknown,
                    step: Step::One { .. } | Step::Two { .. } | Step::Mixed { .. },
                    ..
                })
            )
        });
        u8::try_from(done.count()).expect("few tasks")
    }

    /// Append an item to the rollout and to the live history.
    fn record(&mut self, item: Item) {
        let Session::Live { history, .. } = &mut self.session else {
            unreachable!("only a live thread records");
        };
        history.push(item);
        self.rollout.push(Record::Item(item));
    }
}

impl Model for Thread {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        let task = Item::User(0);
        vec![State {
            session: Session::Live {
                history: vec![task],
                group: None,
                candidate: None,
            },
            rollout: vec![Record::Item(task)],
            synced: 0,
            effects: [0; MAX_TASKS],
            steps: 0,
            crashes: 0,
            user_messages: 1,
            fallbacks: 0,
            refused_view: false,
            stale_install: false,
            dropped: false,
            resumed_view: false,
            unknown_step: false,
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        let unsynced = state.rollout.len() - state.synced;
        match &state.session {
            Session::Live { history, group, .. } => {
                match group {
                    None => {
                        if state.steps < self.bound.steps {
                            let mut requests =
                                vec![Request::One, Request::Checkpoint { from: None }];
                            if self.bound.groups {
                                requests.extend([Request::Two, Request::Mixed]);
                                if self.has(Bug::MixedNotRefused) {
                                    requests.push(Request::MixedLast);
                                }
                            }
                            if self.bound.from_step {
                                // Every number the model has been shown, in
                                // or out of the history, and one it never was.
                                let shown = self.next_number(history);
                                requests.extend(
                                    (0..shown).map(|from| Request::Checkpoint { from: Some(from) }),
                                );
                            }
                            actions.extend(requests.into_iter().map(Action::Begin));
                        }
                        let has_step = history.iter().any(|i| matches!(i, Item::Call { .. }));
                        if state.fallbacks < self.bound.fallbacks && has_step {
                            actions.extend([false, true].map(|extras| Action::Fallback { extras }));
                        }
                    }
                    Some(group) => {
                        if !group.acknowledged {
                            actions.push(Action::Sync);
                        }
                        if group.output.is_some() {
                            actions.push(Action::RecordResult { rewritten: false });
                            if group.output == Some(Output::Accepted) {
                                actions.push(Action::RecordResult { rewritten: true });
                            }
                        } else if group.acknowledged || self.has(Bug::RunBeforeSync) {
                            if group.index < group.step.calls() {
                                actions.push(Action::Run { extras: false });
                                let builds = Step::Checkpoint { from: None };
                                if group.step == builds {
                                    actions.push(Action::Run { extras: true });
                                }
                            }
                            if self.is_finished(group) {
                                actions.push(Action::Finish);
                            }
                        }
                    }
                }
                if state.user_messages < self.bound.user_messages {
                    actions.push(Action::UserMessage);
                }
                if state.crashes < self.bound.crashes {
                    actions.extend((0..=unsynced).map(|lost| Action::Crash { lost }));
                }
            }
            Session::Down => {
                actions.push(Action::Resume);
                if self.bug.is_none() && state.crashes < self.bound.crashes {
                    let lost = lost_items(&state.rollout).map_or(0, |lost| lost.len());
                    actions.extend((1..=lost).map(|wrote| Action::ResumeCut { wrote }));
                }
            }
            Session::Refused { .. } => {}
        }
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut state = last.clone();
        match action {
            Action::Begin(request) => {
                let task = state.next_task();
                let step = match request {
                    Request::One => Step::One { task },
                    Request::Two => Step::Two { task },
                    Request::Checkpoint { from } => Step::Checkpoint { from },
                    Request::Mixed | Request::MixedLast => Step::Mixed {
                        task,
                        checkpoint_last: request == Request::MixedLast,
                    },
                };
                // Real steps have random IDs, so a lost step's ID never returns.
                let id = if self.has(Bug::ReuseStepId) {
                    0
                } else {
                    state.steps
                };
                state.steps += 1;
                let Session::Live { history, .. } = &state.session else {
                    return None;
                };
                let number = self.next_number(history);
                for index in 0..step.calls() {
                    state.record(Item::Call {
                        id,
                        number,
                        step,
                        index,
                    });
                }
                if let Session::Live { group, .. } = &mut state.session {
                    *group = Some(Group {
                        id,
                        number,
                        step,
                        index: 0,
                        acknowledged: false,
                        output: None,
                    });
                }
            }
            Action::Sync => {
                state.synced = state.rollout.len();
                if let Session::Live {
                    group: Some(group), ..
                } = &mut state.session
                {
                    group.acknowledged = true;
                }
            }
            Action::Run { extras } => {
                let Session::Live {
                    history,
                    group: Some(group),
                    candidate,
                } = &mut state.session
                else {
                    return None;
                };
                let refused =
                    matches!(group.step, Step::Mixed { .. }) && !self.has(Bug::MixedNotRefused);
                group.output = Some(if refused {
                    Output::GroupRefused
                } else if group.step.is_checkpoint(group.index) {
                    // The handler sees its call in history and adds the
                    // result it is about to return.
                    let result = Item::Result {
                        id: group.id,
                        number: group.number,
                        step: group.step,
                        index: group.index,
                        output: Output::Accepted,
                    };
                    let mut expected = history.clone();
                    expected.push(result);
                    let from = match group.step {
                        Step::Checkpoint { from } => from,
                        _ => None,
                    };
                    // For the property only: the call names a step that was
                    // shown and that a view has since replaced.
                    state.unknown_step |= from.is_some_and(|number| {
                        number > 0 && number < group.number && start_of(&expected, number).is_none()
                    });
                    match self.checkpoint_view(&expected, from, extras) {
                        Ok(Some((view, extras))) => {
                            *candidate = Some(Candidate {
                                view,
                                from,
                                extras,
                                built_at: history.len(),
                                result,
                                stale: false,
                            });
                            Output::Accepted
                        }
                        Ok(None) => Output::Rejected,
                        Err(_) => {
                            state.refused_view = true;
                            Output::Rejected
                        }
                    }
                } else {
                    let task = match group.step {
                        Step::One { task } | Step::Two { task } => task + group.index,
                        Step::Mixed { task, .. } => task,
                        Step::Checkpoint { .. } => unreachable!("its only call is a checkpoint"),
                    };
                    state.effects[usize::from(task)] += 1;
                    Output::Done
                });
            }
            Action::RecordResult { rewritten } => {
                let Session::Live {
                    group: Some(group),
                    candidate,
                    ..
                } = &mut state.session
                else {
                    return None;
                };
                let mut output = group.output.take()?;
                if rewritten {
                    output = Output::AcceptedRewritten;
                    candidate.as_mut()?.stale = true;
                }
                let result = Item::Result {
                    id: group.id,
                    number: group.number,
                    step: group.step,
                    index: group.index,
                    output,
                };
                group.index += 1;
                group.acknowledged = false;
                state.record(result);
            }
            Action::Finish => {
                let Session::Live {
                    history,
                    group,
                    candidate,
                } = &mut state.session
                else {
                    return None;
                };
                *group = None;
                if let Some(candidate) = candidate.take() {
                    let grew_by_one = history.len() == candidate.built_at + 1;
                    // The code's own comparison, on the records it compares.
                    let grew_by_result = ToolJournalEntry::recorded_result(
                        &envelopes(history),
                        candidate.built_at,
                        &candidate.result.envelope(),
                    )
                    .is_some();
                    if grew_by_result
                        || self.has(Bug::InstallWithoutCheck)
                        || (grew_by_one && self.has(Bug::InstallOnLengthAlone))
                    {
                        state.stale_install |= candidate.stale;
                        self.install(
                            &mut state,
                            candidate.view,
                            /*checkpoint*/ true,
                            candidate.from,
                            candidate.extras,
                        );
                    } else {
                        state.dropped = true;
                    }
                }
            }
            Action::UserMessage => {
                if let Session::Live {
                    candidate: Some(candidate),
                    ..
                } = &mut state.session
                {
                    candidate.stale = true;
                }
                state.record(Item::User(state.user_messages));
                state.user_messages += 1;
            }
            Action::Fallback { extras } => {
                let Session::Live { history, .. } = &state.session else {
                    return None;
                };
                let view = ToolJournalEntry::latest_group(&envelopes(history)).and_then(|latest| {
                    let steps = match self.bug {
                        Some(Bug::FallbackDropsLatestStep) => 0,
                        Some(Bug::FallbackKeepsTwoSteps) => 2,
                        Some(Bug::FallbackKeepsOnlyIdleStep) => 1,
                        _ if extras && nothing_ran(history, &latest) => 2,
                        _ => 1,
                    };
                    retained(
                        history, /*start*/ 0, steps, /*pass_over*/ true, extras,
                    )
                });
                state.fallbacks += 1;
                match view {
                    Ok(mut view) => {
                        view.push(Item::Summary);
                        self.install(
                            &mut state, view, /*checkpoint*/ false, /*from*/ None, extras,
                        );
                    }
                    Err(_) => state.refused_view = true,
                }
            }
            Action::Crash { lost } => {
                state.rollout.truncate(state.rollout.len() - lost);
                state.crashes += 1;
                state.session = Session::Down;
            }
            Action::ResumeCut { wrote } => {
                let lost = lost_items(&state.rollout).ok()?;
                state
                    .rollout
                    .extend(lost.into_iter().take(wrote).map(Record::Item));
                state.crashes += 1;
            }
            Action::Resume => {
                let lost = match self.has(Bug::ResumeWithoutScan) {
                    true => Ok(vec![]),
                    false => lost_items(&state.rollout),
                };
                state.session = match lost {
                    Err(reason) => Session::Refused { reason },
                    Ok(mut lost) => {
                        if self.has(Bug::ResumeDeniesEffects) {
                            for item in &mut lost {
                                if let Item::Result { output, step, .. } = item {
                                    *output = Output::NothingDone;
                                    // Two calls, so that the code has such a result to give.
                                    if !matches!(step, Step::Two { .. }) {
                                        return None;
                                    }
                                }
                            }
                        }
                        state.rollout.extend(lost.into_iter().map(Record::Item));
                        let newest_view = state.rollout.iter().rev().find_map(|r| match r {
                            Record::View { checkpoint, .. } => Some(*checkpoint),
                            Record::Item(_) => None,
                        });
                        state.resumed_view |= newest_view == Some(true);
                        // The last process may have been killed before it
                        // synced a result. Without this sync a power loss could
                        // take back the end of a step this one has accepted.
                        if !self.has(Bug::ResumeWithoutSync) {
                            state.synced = state.rollout.len();
                        }
                        Session::Live {
                            history: replay(&state.rollout),
                            group: None,
                            candidate: None,
                        }
                    }
                };
            }
        }
        Some(state)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        let mut properties = vec![
            Property::always(RUNS_ONCE, |_, state: &State| {
                state.effects.iter().all(|&count| count <= 1)
            }),
            // The rule the crashes test. A call that has run and not been recorded
            // leaves nothing unsynced that the journal needs.
            Property::always(WRITE_AHEAD, |_, state: &State| {
                let ran = matches!(
                    &state.session,
                    Session::Live { group: Some(group), .. } if group.output.is_some()
                );
                let is_journal = |record: &Record| matches!(record, Record::Item(item) if step_id(item).is_some());
                !ran || !state.rollout[state.synced..].iter().any(is_journal)
            }),
            Property::always(HAS_RESULTS, |_, state: &State| {
                let Session::Live { history, group, .. } = &state.session else {
                    return true;
                };
                let open = group.as_ref().map(|group| group.id);
                history.iter().enumerate().all(|(position, item)| {
                    let Item::Call { id, index, .. } = *item else {
                        return true;
                    };
                    open == Some(id)
                        || history[position..].iter().any(|later| {
                            matches!(later, Item::Result { id: i, index: n, .. }
                                if (*i, *n) == (id, index))
                        })
                })
            }),
            Property::always(VIEW_PASSES, |_, state: &State| !state.refused_view),
            Property::always(KEEPS_NEWEST, |_, state: &State| {
                state.rollout.iter().enumerate().all(|(position, record)| {
                    let Record::View {
                        items,
                        checkpoint,
                        from,
                        extras,
                    } = record
                    else {
                        return true;
                    };
                    let replaced = replay(&state.rollout[..position]);
                    all_steps(items) == steps_to_keep(&replaced, *checkpoint, *from, *extras)
                })
            }),
            // The reason for `from_step`: a request built from the view
            // starts with the same items as the one before it.
            Property::always(KEEPS_EARLIER, |_, state: &State| {
                state.rollout.iter().enumerate().all(|(position, record)| {
                    let Record::View {
                        items,
                        from: Some(number),
                        ..
                    } = record
                    else {
                        return true;
                    };
                    let replaced = replay(&state.rollout[..position]);
                    start_of(&replaced, *number)
                        .is_some_and(|start| items.get(..start) == replaced.get(..start))
                })
            }),
            Property::always(UNIQUE_NUMBERS, |_, state: &State| {
                let Session::Live { history, .. } = &state.session else {
                    return true;
                };
                let steps: BTreeSet<_> = history
                    .iter()
                    .filter_map(|item| Some((step_number(item)?, step_id(item)?)))
                    .collect();
                let numbers: BTreeSet<_> = steps.iter().map(|(number, _)| number).collect();
                numbers.len() == steps.len()
            }),
            Property::always(KEEPS_USER, |_, state: &State| {
                let Session::Live { history, .. } = &state.session else {
                    return true;
                };
                let recorded = state.rollout.iter().filter_map(|record| match record {
                    Record::Item(item) => Some(item),
                    Record::View { .. } => None,
                });
                let is_user = |item: &&Item| matches!(item, Item::User(_));
                history.iter().filter(is_user).eq(recorded.filter(is_user))
            }),
            Property::always(NOT_STALE, |_, state: &State| !state.stale_install),
            Property::always(REBUILDS, |_, state: &State| match &state.session {
                Session::Live { history, .. } => replay_lines(&state.rollout) == envelopes(history),
                _ => true,
            }),
            Property::always(CAN_RESUME, |_, state: &State| {
                let whole = |scan: ToolJournalScan| scan.finish().is_ok();
                !state.is_between_steps() || scan(&state.rollout).is_ok_and(whole)
            }),
            Property::always(NEVER_REFUSED, |_, state: &State| {
                !matches!(state.session, Session::Refused { .. })
            }),
            Property::always(DURABLE, |_, state: &State| {
                let is_journal = |record: &Record| matches!(record, Record::Item(item) if step_id(item).is_some());
                !state.is_between_steps() || !state.rollout[state.synced..].iter().any(is_journal)
            }),
            Property::always(ONLY_FIRST, |_, state: &State| {
                let results: Vec<_> = state
                    .rollout
                    .iter()
                    .filter_map(|record| match record {
                        Record::Item(Item::Result { id, output, .. }) => Some((*id, *output)),
                        _ => None,
                    })
                    .collect();
                results.iter().enumerate().all(|(at, (id, output))| {
                    *output != Output::Unknown
                        || !results[..at].iter().any(|(own, before)| {
                            own == id && matches!(before, Output::Unknown | Output::NothingDone)
                        })
                })
            }),
            Property::sometimes(INSTALLED, |_, state: &State| {
                state.rollout.iter().any(|record| {
                    matches!(
                        record,
                        Record::View {
                            checkpoint: true,
                            from: None,
                            ..
                        }
                    )
                })
            }),
            Property::sometimes(DROPPED, |_, state: &State| state.dropped),
        ];
        if self.bound.crashes > 0 {
            properties.push(Property::sometimes(RESUMED_VIEW, |_, state: &State| {
                state.resumed_view
            }));
            properties.push(Property::sometimes(WENT_ON, |_, state: &State| {
                went_on_after(state, Output::Unknown)
            }));
            properties.push(Property::sometimes(BEGAN_ANEW, |_, state: &State| {
                went_on_after(state, Output::NothingDone)
            }));
        }
        if self.bound.from_step {
            properties.push(Property::sometimes(FROM_INSTALLED, |_, state: &State| {
                state
                    .rollout
                    .iter()
                    .any(|record| matches!(record, Record::View { from: Some(_), .. }))
            }));
        }
        if self.bound.from_step && self.bound.steps >= 5 {
            // These need more steps than the wide bound has.
            properties.push(Property::sometimes(KEPT_STEPS, |_, state: &State| {
                from_views(state).any(|(replaced, number, _)| {
                    let start = start_of(&replaced, number).unwrap_or(0);
                    replaced[..start].iter().any(|item| step_id(item).is_some())
                })
            }));
            properties.push(Property::sometimes(STACKED, |_, state: &State| {
                from_views(state).any(|(_, _, position)| {
                    state.rollout[..position].iter().any(|record| {
                        matches!(
                            record,
                            Record::View {
                                checkpoint: true,
                                ..
                            }
                        )
                    })
                })
            }));
            properties.push(Property::sometimes(KEPT_SUMMARIES, |_, state: &State| {
                state.rollout.iter().any(|record| {
                    let Record::View {
                        items,
                        extras: true,
                        ..
                    } = record
                    else {
                        return false;
                    };
                    let ids: BTreeSet<_> = items.iter().filter_map(step_id).collect();
                    ids.len() > 2 && items.iter().filter(|item| is_accepted(item)).count() > 1
                })
            }));
            properties.push(Property::sometimes(UNKNOWN_STEP, |_, state: &State| {
                state.unknown_step
            }));
        }
        if self.has(Bug::MixedNotRefused) {
            // Reachable only when the group runs, so the correct loop does
            // not list it.
            properties.push(Property::sometimes(BESIDE, |_, state: &State| {
                state.rollout.iter().any(|record| match record {
                    Record::View {
                        items,
                        checkpoint: true,
                        ..
                    } => items.iter().any(|item| {
                        matches!(
                            item,
                            Item::Call {
                                step: Step::Mixed { .. },
                                ..
                            }
                        )
                    }),
                    _ => false,
                })
            }));
        }
        properties
    }
}

#[test]
fn every_interleaving_keeps_the_journal_resumable() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let checker = Thread {
        bug: None,
        bound: Bound::WIDE,
    }
    .checker()
    .threads(threads)
    // Stop at the first failure: the path to it is then close to the shortest.
    .finish_when(HasDiscoveries::AnyFailures)
    .spawn_bfs()
    .join();
    println!(
        "{} states, {} unique, depth {}",
        checker.state_count(),
        checker.unique_state_count(),
        checker.max_depth()
    );
    checker.assert_properties();
}

/// The wide bound has too few steps for a view that keeps earlier steps, or
/// for a second checkpoint over one. This one has five steps of one call.
#[test]
fn a_checkpoint_from_a_step_keeps_what_came_before_it() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let checker = Thread {
        bug: None,
        bound: Bound::DEEP,
    }
    .checker()
    .threads(threads)
    // Stop at the first failure: the path to it is then close to the shortest.
    .finish_when(HasDiscoveries::AnyFailures)
    .spawn_bfs()
    .join();
    println!(
        "{} states, {} unique, depth {}",
        checker.state_count(),
        checker.unique_state_count(),
        checker.max_depth()
    );
    checker.assert_properties();
}

/// A third step after a resume, a fallback or a late message. The wide bound
/// stops at two steps and the deep one has none of the three.
#[test]
fn a_third_step_sees_what_a_resume_or_a_fallback_left() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let resumed = Bound {
        steps: 3,
        user_messages: 1,
        groups: false,
        ..Bound::WIDE
    };
    let late_message = Bound {
        steps: 3,
        crashes: 0,
        groups: false,
        ..Bound::WIDE
    };
    for bound in [resumed, late_message] {
        let checker = Thread { bug: None, bound }
            .checker()
            .threads(threads)
            .finish_when(HasDiscoveries::AnyFailures)
            .spawn_bfs()
            .join();
        println!("{} unique", checker.unique_state_count());
        checker.assert_properties();
    }
}

#[test]
fn each_property_catches_its_bug() {
    let (wide, deep) = (Bound::WIDE, Bound::DEEP);
    for (bug, property, bound) in [
        (Bug::RunBeforeSync, RUNS_ONCE, wide),
        (Bug::RunBeforeSync, WRITE_AHEAD, wide),
        (Bug::ResumeWithoutScan, RUNS_ONCE, wide),
        (Bug::ResumeWithoutScan, HAS_RESULTS, wide),
        (Bug::ResumeDeniesEffects, RUNS_ONCE, wide),
        (Bug::ResumeWithoutSync, DURABLE, wide),
        (Bug::FinishBeforeLastResult, HAS_RESULTS, wide),
        (Bug::FinishBeforeLastResult, CAN_RESUME, wide),
        (Bug::FallbackDropsLatestStep, VIEW_PASSES, wide),
        (Bug::FallbackKeepsTwoSteps, KEEPS_NEWEST, wide),
        (Bug::FallbackKeepsOnlyIdleStep, KEEPS_NEWEST, wide),
        (Bug::ExtrasDropSummaries, KEEPS_NEWEST, deep),
        (Bug::InstallWithoutCheck, NOT_STALE, wide),
        (Bug::InstallWithoutCheck, KEEPS_USER, wide),
        (Bug::InstallOnLengthAlone, NOT_STALE, wide),
        (Bug::InstallWithoutRecord, REBUILDS, wide),
        (Bug::ReuseStepId, NEVER_REFUSED, wide),
        (Bug::MixedNotRefused, VIEW_PASSES, wide),
        (Bug::KeepsStepThatDidNothing, KEEPS_NEWEST, deep),
        (Bug::FromStepInsideStep, VIEW_PASSES, wide),
        (Bug::NumbersByCount, UNIQUE_NUMBERS, deep),
        (Bug::FromStepDropsEarlier, KEEPS_EARLIER, deep),
        (Bug::FromStepDropsEarlier, KEEPS_NEWEST, deep),
        (Bug::FromStepByPlace, KEEPS_EARLIER, deep),
        (Bug::FromStepByPlace, KEEPS_NEWEST, deep),
    ] {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let checker = Thread {
            bug: Some(bug),
            bound,
        }
        .checker()
        .threads(threads)
        .finish_when(HasDiscoveries::AnyOf(BTreeSet::from([property])))
        .spawn_bfs()
        .join();
        let path = checker
            .discovery(property)
            .unwrap_or_else(|| panic!("{bug:?} did not break \"{property}\""));
        println!("{bug:?} breaks \"{property}\": {:?}", path.into_actions());
    }
}

/// The code once failed to refuse a group that held `checkpoint` and another
/// call. One fixture run showed the journal refusing the view. This asks the
/// same of every order of calls, crashes and resumes, and of both positions of
/// the `checkpoint` call.
#[test]
fn a_checkpoint_beside_another_call_is_contained() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    // A group that holds `checkpoint` and another call names no step.
    let checker = Thread {
        bug: Some(Bug::MixedNotRefused),
        bound: Bound {
            crashes: 1,
            from_step: false,
            ..Bound::WIDE
        },
    }
    .checker()
    .threads(threads)
    .spawn_bfs()
    .join();
    println!(
        "{} states, {} unique, depth {}",
        checker.state_count(),
        checker.unique_state_count(),
        checker.max_depth()
    );
    // With `checkpoint` first its step has no result for the other call yet,
    // and the journal refuses to build the view. Nothing else goes wrong.
    let path = checker
        .discovery(VIEW_PASSES)
        .expect("the journal refuses a view over an unfinished step");
    println!("refused: {:?}", path.into_actions());
    for property in [
        RUNS_ONCE,
        WRITE_AHEAD,
        HAS_RESULTS,
        KEEPS_NEWEST,
        KEEPS_EARLIER,
        UNIQUE_NUMBERS,
        KEEPS_USER,
        NOT_STALE,
        REBUILDS,
        CAN_RESUME,
        NEVER_REFUSED,
        DURABLE,
    ] {
        if let Some(path) = checker.discovery(property) {
            panic!("\"{property}\" fails: {:?}", path.into_actions());
        }
    }
    // With `checkpoint` last the step is whole. The view is installed and
    // keeps the other call's result as recorded.
    for property in [BESIDE, INSTALLED, DROPPED, RESUMED_VIEW, WENT_ON] {
        assert!(
            checker.discovery(property).is_some(),
            "\"{property}\" was never reached"
        );
    }
}
