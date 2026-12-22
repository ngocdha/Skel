//! A Stateright model of one Skel thread and its tool journal.
//!
//! The recovery fixtures test the crash points someone listed. This model tries
//! every order of the same actions within a small bound. The records, their
//! JSON form, the group lookups and the resume scan are the real ones. The turn
//! loop is modeled by hand, so the fixtures still prove that the code matches it.
//!
//! What the model takes from the code:
//! - Every record is appended to the rollout in order. Only an append that holds
//!   a journal record is synced before the thread goes on, so a crash can lose
//!   any unsynced tail, and part of a batch.
//! - A resume syncs the records it accepts before it takes a turn.
//! - The whole step is durable before its first call runs, and each result is
//!   durable before the next call runs.
//!
//! Where the model differs from the code:
//! - A user message can be recorded at any point, even inside a step. Skel queues
//!   most input while a turn runs, so this tries more orders than it can reach.
//! - The install compares and replaces the history in one action. The code must
//!   do both under one lock for the model to speak for it.
//! - An interrupt has no action of its own. Calls that have not started are
//!   answered as aborted, and a turn that ends before the install leaves what a
//!   crash and a resume leave.
//! - Damaged and retried lines are left to the thread store's own tests, and
//!   masked results to Core's compaction tests.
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

const MAX_STEPS: u8 = 3;
const MAX_CRASHES: u8 = 2;
const MAX_USER_MESSAGES: u8 = 2;
const MAX_FALLBACKS: u8 = 1;
const MAX_TASKS: usize = 2 * MAX_STEPS as usize;

const RUNS_ONCE: &str = "no side effect runs twice";
const HAS_RESULTS: &str = "no finished step lacks a result";
const VIEW_PASSES: &str = "every view passes the resume rules";
const KEEPS_NEWEST: &str = "a view keeps exactly the newest steps";
const KEEPS_USER: &str = "no user message is lost";
const NOT_STALE: &str = "no candidate is installed after other growth";
const REBUILDS: &str = "a cold resume rebuilds the live view";
const CAN_RESUME: &str = "a thread between steps can always resume";
const REFUSES_ONLY_UNCERTAIN: &str = "resume refuses only a step cut short";
const INSTALLED: &str = "a checkpoint is installed";
const DROPPED: &str = "a stale candidate is dropped";
const RESUMED_VIEW: &str = "a thread resumes from a checkpoint";
const REFUSED: &str = "a resume is refused";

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
    Checkpoint,
    /// `checkpoint` beside another call. The group is refused and nothing runs.
    Mixed,
}

impl Step {
    fn calls(self) -> u8 {
        match self {
            Step::One { .. } | Step::Checkpoint => 1,
            Step::Two { .. } | Step::Mixed => 2,
        }
    }

    /// Call IDs repeat from step to step, as a provider may repeat them.
    fn call(self, index: u8) -> ResponseItem {
        let (name, arguments) = match (self, index) {
            (Step::One { task } | Step::Two { task }, _) => {
                ("exec_command", json!({"task": task + index}))
            }
            (Step::Checkpoint, _) | (Step::Mixed, 0) => ("checkpoint", json!({"summary": "s"})),
            (Step::Mixed, _) => ("exec_command", json!({"refused": true})),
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
    /// Nothing older than the kept steps exists to replace.
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Item {
    User(u8),
    Summary,
    Call {
        id: u8,
        step: Step,
        index: u8,
    },
    Result {
        id: u8,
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
        BUILT.with_borrow_mut(|built| built.entry(self).or_insert_with(|| self.build()).clone())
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
        let (item, entry) = match self {
            Item::User(number) => (message("user", format!("message {number}")), None),
            Item::Summary => (message("assistant", "summary".to_string()), None),
            Item::Call { id, step, index } => (step.call(index), Some(intent(id, step, index))),
            Item::Result {
                id,
                step,
                index,
                output,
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
        envelope.metadata.get_or_insert_default().tool_journal = entry.map(Box::new);
        envelope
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
    View { items: Vec<Item>, checkpoint: bool },
}

/// The record as a new process reads it back.
fn read_back(record: &Record) -> Rc<RolloutItem> {
    thread_local! {
        static READ: RefCell<HashMap<Record, Rc<RolloutItem>>> = RefCell::default();
    }
    READ.with_borrow_mut(|read| {
        if let Some(item) = read.get(record) {
            return Rc::clone(item);
        }
        let item = Rc::new(write_and_read(record));
        read.insert(record.clone(), Rc::clone(&item));
        item
    })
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

fn scan(rollout: &[Record]) -> Result<(), &'static str> {
    let mut scan = ToolJournalScan::default();
    for record in rollout {
        scan.observe(&read_back(record))?;
    }
    scan.finish()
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

/// User messages and the last `steps` whole steps, in source order.
fn retained(items: &[Item], steps: usize) -> Result<Vec<Item>, &'static str> {
    let history = envelopes(items);
    let mut keep = BTreeSet::new();
    if steps > 0 {
        keep.extend(ToolJournalEntry::latest_group(&history)?);
    }
    if steps > 1 {
        keep.extend(ToolJournalEntry::group_before_latest(&history)?);
    }
    Ok(items
        .iter()
        .enumerate()
        .filter(|(position, item)| matches!(item, Item::User(_)) || keep.contains(position))
        .map(|(_, item)| *item)
        .collect())
}

/// The calls and results of the newest `steps` steps, found by ID and not by the
/// journal, so that the journal's own lookup is checked against it.
fn step_items(items: &[Item], steps: usize) -> Vec<Item> {
    let id = |item: &Item| match item {
        Item::Call { id, .. } | Item::Result { id, .. } => Some(*id),
        Item::User(_) | Item::Summary => None,
    };
    let ids: BTreeSet<_> = items.iter().filter_map(id).collect();
    let newest: BTreeSet<_> = ids.into_iter().rev().take(steps).collect();
    items
        .iter()
        .filter(|item| id(item).is_some_and(|id| newest.contains(&id)))
        .copied()
        .collect()
}

/// A step whose calls or results are still being recorded.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Group {
    id: u8,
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
    Down {
        cut_short: bool,
    },
    Refused {
        cut_short: bool,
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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    One,
    Two,
    Checkpoint,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// The model answers with calls, and the whole step is appended.
    Begin(Request),
    /// The pending journal append is synced, with everything before it.
    Sync,
    /// Run the next call. Its side effect happens here.
    Run,
    /// Append the result of the call that ran.
    RecordResult {
        rewritten: bool,
    },
    /// Close the step, then install or drop its candidate.
    Finish,
    UserMessage,
    Fallback,
    /// The process dies and the last `lost` unsynced records go with it.
    Crash {
        lost: usize,
    },
    Resume,
}

/// A deliberate bug in the modeled turn loop. Each must break its property, or
/// the property proves nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bug {
    RunBeforeSync,
    ResumeWithoutScan,
    ResumeWithoutSync,
    FinishBeforeLastResult,
    InstallWithoutCheck,
    InstallOnLengthAlone,
    FallbackDropsLatestStep,
    FallbackKeepsTwoSteps,
    InstallWithoutRecord,
    ReuseStepId,
}

struct Thread {
    bug: Option<Bug>,
}

impl Thread {
    fn has(&self, bug: Bug) -> bool {
        self.bug == Some(bug)
    }

    fn is_finished(&self, group: &Group) -> bool {
        let early = u8::from(self.has(Bug::FinishBeforeLastResult));
        group.output.is_none() && group.index + early >= group.step.calls()
    }

    fn install(&self, state: &mut State, view: Vec<Item>, checkpoint: bool) {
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
            });
        }
    }
}

impl State {
    /// Whether the thread is live and between two steps.
    fn is_between_steps(&self) -> bool {
        matches!(self.session, Session::Live { group: None, .. })
    }

    /// The first task without a recorded result. The model asks for it next.
    fn next_task(&self) -> u8 {
        let done = self.rollout.iter().filter(|record| {
            matches!(
                record,
                Record::Item(Item::Result {
                    output: Output::Done,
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
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        let unsynced = state.rollout.len() - state.synced;
        match &state.session {
            Session::Live { history, group, .. } => {
                match group {
                    None => {
                        if state.steps < MAX_STEPS {
                            actions.extend(
                                [
                                    Request::One,
                                    Request::Two,
                                    Request::Checkpoint,
                                    Request::Mixed,
                                ]
                                .map(Action::Begin),
                            );
                        }
                        let has_step = history.iter().any(|i| matches!(i, Item::Call { .. }));
                        if state.fallbacks < MAX_FALLBACKS && has_step {
                            actions.push(Action::Fallback);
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
                                actions.push(Action::Run);
                            }
                            if self.is_finished(group) {
                                actions.push(Action::Finish);
                            }
                        }
                    }
                }
                if state.user_messages < MAX_USER_MESSAGES {
                    actions.push(Action::UserMessage);
                }
                if state.crashes < MAX_CRASHES {
                    actions.extend((0..=unsynced).map(|lost| Action::Crash { lost }));
                }
            }
            Session::Down { .. } => actions.push(Action::Resume),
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
                    Request::Checkpoint => Step::Checkpoint,
                    Request::Mixed => Step::Mixed,
                };
                // Real steps have random IDs, so a lost step's ID never returns.
                let id = if self.has(Bug::ReuseStepId) {
                    0
                } else {
                    state.steps
                };
                state.steps += 1;
                for index in 0..step.calls() {
                    state.record(Item::Call { id, step, index });
                }
                if let Session::Live { group, .. } = &mut state.session {
                    *group = Some(Group {
                        id,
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
            Action::Run => {
                let Session::Live {
                    history,
                    group: Some(group),
                    candidate,
                } = &mut state.session
                else {
                    return None;
                };
                group.output = Some(match group.step {
                    Step::One { task } | Step::Two { task } => {
                        state.effects[usize::from(task + group.index)] += 1;
                        Output::Done
                    }
                    Step::Mixed => Output::GroupRefused,
                    Step::Checkpoint => {
                        // The handler sees its call in history and adds the
                        // result it is about to return.
                        let result = Item::Result {
                            id: group.id,
                            step: group.step,
                            index: group.index,
                            output: Output::Accepted,
                        };
                        let mut expected = history.clone();
                        expected.push(result);
                        match retained(&expected, 2) {
                            Ok(view) if view.len() < expected.len() => {
                                *candidate = Some(Candidate {
                                    view,
                                    built_at: history.len(),
                                    result,
                                    stale: false,
                                });
                                Output::Accepted
                            }
                            Ok(_) => Output::Rejected,
                            Err(_) => {
                                state.refused_view = true;
                                Output::Rejected
                            }
                        }
                    }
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
                    let grew_by_result = grew_by_one && history.last() == Some(&candidate.result);
                    if grew_by_result
                        || self.has(Bug::InstallWithoutCheck)
                        || (grew_by_one && self.has(Bug::InstallOnLengthAlone))
                    {
                        state.stale_install |= candidate.stale;
                        self.install(&mut state, candidate.view, /*checkpoint*/ true);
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
            Action::Fallback => {
                let Session::Live { history, .. } = &state.session else {
                    return None;
                };
                let steps = match self.bug {
                    Some(Bug::FallbackDropsLatestStep) => 0,
                    Some(Bug::FallbackKeepsTwoSteps) => 2,
                    _ => 1,
                };
                let view = retained(history, steps);
                state.fallbacks += 1;
                match view {
                    Ok(mut view) => {
                        view.insert(0, Item::Summary);
                        self.install(&mut state, view, /*checkpoint*/ false);
                    }
                    Err(_) => state.refused_view = true,
                }
            }
            Action::Crash { lost } => {
                let cut_short = !state.is_between_steps();
                state.rollout.truncate(state.rollout.len() - lost);
                state.crashes += 1;
                state.session = Session::Down { cut_short };
            }
            Action::Resume => {
                let Session::Down { cut_short } = state.session else {
                    return None;
                };
                state.session = match scan(&state.rollout) {
                    Err(reason) if !self.has(Bug::ResumeWithoutScan) => {
                        Session::Refused { cut_short, reason }
                    }
                    _ => {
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
        vec![
            Property::always(RUNS_ONCE, |_, state: &State| {
                state.effects.iter().all(|&count| count <= 1)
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
                    let Record::View { items, checkpoint } = record else {
                        return true;
                    };
                    let steps = if *checkpoint { 2 } else { 1 };
                    let replaced = replay(&state.rollout[..position]);
                    step_items(items, steps) == step_items(items, usize::MAX)
                        && step_items(items, steps) == step_items(&replaced, steps)
                })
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
                !state.is_between_steps() || scan(&state.rollout).is_ok()
            }),
            Property::always(REFUSES_ONLY_UNCERTAIN, |_, state: &State| {
                match state.session {
                    Session::Refused { cut_short, reason } => {
                        cut_short && reason.starts_with("uncertain tool outcome")
                    }
                    _ => true,
                }
            }),
            Property::sometimes(INSTALLED, |_, state: &State| {
                state.rollout.iter().any(|record| {
                    matches!(
                        record,
                        Record::View {
                            checkpoint: true,
                            ..
                        }
                    )
                })
            }),
            Property::sometimes(DROPPED, |_, state: &State| state.dropped),
            Property::sometimes(RESUMED_VIEW, |_, state: &State| state.resumed_view),
            Property::sometimes(REFUSED, |_, state: &State| {
                matches!(state.session, Session::Refused { .. })
            }),
        ]
    }
}

#[test]
fn every_interleaving_keeps_the_journal_resumable() {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let checker = Thread { bug: None }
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
    checker.assert_properties();
}

#[test]
fn each_property_catches_its_bug() {
    for (bug, property) in [
        (Bug::RunBeforeSync, RUNS_ONCE),
        (Bug::ResumeWithoutScan, RUNS_ONCE),
        (Bug::ResumeWithoutScan, HAS_RESULTS),
        (Bug::ResumeWithoutSync, REFUSES_ONLY_UNCERTAIN),
        (Bug::FinishBeforeLastResult, HAS_RESULTS),
        (Bug::FinishBeforeLastResult, CAN_RESUME),
        (Bug::FallbackDropsLatestStep, VIEW_PASSES),
        (Bug::FallbackKeepsTwoSteps, KEEPS_NEWEST),
        (Bug::InstallWithoutCheck, NOT_STALE),
        (Bug::InstallWithoutCheck, KEEPS_USER),
        (Bug::InstallOnLengthAlone, NOT_STALE),
        (Bug::InstallWithoutRecord, REBUILDS),
        (Bug::ReuseStepId, REFUSES_ONLY_UNCERTAIN),
    ] {
        let checker = Thread { bug: Some(bug) }
            .checker()
            .finish_when(HasDiscoveries::AnyOf(BTreeSet::from([property])))
            .spawn_bfs()
            .join();
        let path = checker
            .discovery(property)
            .unwrap_or_else(|| panic!("{bug:?} did not break \"{property}\""));
        println!("{bug:?} breaks \"{property}\": {:?}", path.into_actions());
    }
}
