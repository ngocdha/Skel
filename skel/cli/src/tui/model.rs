//! A Stateright model of a session: the person, the interface, the bridge and Core.
//!
//! The pseudo-terminal checks try the orders someone thought of. This model tries every order in
//! which keys, requests, operations and events can meet, within a small bound. The interface
//! (`skel_tui::headless`) and the [`Bridge`] are the real ones, and Core's events are its real
//! types. Core itself is written out by hand below, so the fixtures still prove that it behaves
//! as modeled.
//!
//! What the model takes from Core:
//! - Operations are taken one at a time, in order. A message is one too, and the bridge does
//!   nothing else until it knows what became of it.
//! - A message joins the turn that runs. It starts one when none does, and a turn that only
//!   compacts refuses it. Core can also refuse one for a reason of its own.
//! - A message cuts short the answer being written, and the turn reads it at once. A call that
//!   answer still makes does not run.
//! - A call can return while its command goes on. After a message it does so soon.
//! - A turn gives up its place before it says that it is complete. A message in between starts
//!   the next turn, whose events can come before that end.
//! - A stop cancels the turn, says so, and drops what the turn has not read. The command it was
//!   waiting for goes on, unless Core was still starting it.
//! - A turn can fail before it records the message that began it, and says nothing of that message.
//! - The end of a command and the result of the call that ran it come in either order.
//! - Every request to reach a host has an ID of its own, also for the same host.
//! - Something of a response can be seen before Core has it (`preview.rs`). When that is taken, all
//!   that Core said before it was sent has been taken too, and nothing is taken of one that is over.
//!
//! Where the model differs from Core:
//! - What Core says in one go is one action, such as the start of a turn and its first message.
//! - A step has one call. Reads and checkpoints are left out: they wait for
//!   nothing. So are patches, requests for permissions and the tools of MCP servers, whose cards do
//!   wait.
//! - A stop that cuts off a call is cooperative or forced, and nothing comes in between.
//! - A yes that lasts, a stop from `/ps` and `/effort` are left out.
//!
//! And from the interface:
//! - A key is taken at once. One that waits in the queue acts as if its request had waited, which
//!   the model does try. Whether a card takes a key early is checked by the clock of the card.
//! - Nothing is drawn. The pseudo-terminal checks cover that.
//! - A session that can detach is left and come back to, and the keys of a terminal that is gone
//!   reach nothing. That they are told apart is a test of the interface's own loop.
#![allow(clippy::expect_used)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::VecDeque;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;

use codex_core_api::EventMsg;
use codex_core_api::TurnInputSubmission;
use codex_protocol::protocol::Event as CoreEvent;
use codex_protocol::protocol::NonSteerableTurnKind;
use codex_protocol::protocol::ReviewDecision;
use codex_protocol::turn_input::NotSubmittedReason;
use serde_json::json;
use skel_tui::Event;
use skel_tui::Piece;
use skel_tui::Request;
use skel_tui::Session;
use skel_tui::Tool;
use skel_tui::Usage;
use skel_tui::headless::Headless;
use skel_tui::headless::Key;
use stateright::Checker;
use stateright::Expectation;
use stateright::HasDiscoveries;
use stateright::Model;
use stateright::Property;

use super::bridge::Bridge;
use super::bridge::Step;

/// How far one run of the checker goes.
#[derive(Clone, Copy, Debug)]
struct Bound {
    /// What the person says, in order. The same words twice are two messages.
    messages: &'static [&'static str],
    /// Messages that may be kept for after the turn instead.
    later: usize,
    stops: u8,
    compactions: u8,
    /// How often Core refuses a message, whatever runs.
    refusals: u8,
    /// How often a turn fails before Core records the message that began it.
    failures: u8,
    /// The calls of all turns.
    calls: u8,
    /// Whether a command can ask first.
    asks: bool,
    /// Whether a command can be left running, and waited for by a later call.
    background: bool,
    /// How often a command asks to reach a host.
    hosts: u8,
    /// Whether every call has the same ID.
    repeats: bool,
    /// How often the terminal goes, for another one to come.
    leaves: u8,
    /// Of how many answers something is seen before they are whole.
    previews: u8,
}

const DELIVERED: &str = "every message is read once or given back";
const NOT_TALKED_OVER: &str = "no message is sent to a turn that only compacts";
const NOTHING_KEPT: &str = "nothing kept for later is forgotten";
const UNREAD: &str = "what is shown as unread is what the turn has not read";
const WORKING: &str = "the interface works exactly while a turn does";
const CARDS: &str = "a card waits exactly while a request does";
const OWN_ANSWER: &str = "an answer reaches only the request it was given to";
const ALLOWED: &str = "nothing runs without the person's yes";
const NOT_HASTY: &str = "no key answers a card before it was looked at";
const STOPPED: &str = "a stop ends what the turn was waiting for";
const SPARED: &str = "a stop leaves other commands running";
const LIVE_ROWS: &str = "the live rows are the commands that run";
const ENDS_ONCE: &str = "each command is shown to end once";
const HONEST_END: &str = "a command that ended by itself is not called stopped";
const HONEST_BACKGROUND: &str = "only a command left running is said to go on";

const WATCHED: &str = "a request is answered only while someone is there";
const NOT_LEFT: &str = "a session that ends by itself leaves nothing undone";
const AGAIN: &str = "what is printed for another terminal is there once";
const SEEN: &str = "every message the turn read is shown to someone";

const COMES: &str = "what comes of an answer is shown only while it comes";
const HONEST_CUT: &str = "only an answer that was cut off is called that, and once";

const RETURNED: &str = "a card is answered in another terminal than it was first shown in";
const ALONE: &str = "a kept message is sent with nobody there";
const RESTS: &str = "a session that someone left comes to its end";
const STEERED: &str = "a running turn reads a message";
const GIVEN_BACK: &str = "a stop gives a message back";
const FAILED: &str = "a turn fails before it reads anything";
const REFUSED: &str = "a refused message comes back";
const LATER: &str = "a message kept for later is sent";
const OVERLAP: &str = "a turn starts before the one before it said it is complete";
const RESULT_FIRST: &str = "a result comes before its command's end";
const LEFT: &str = "a command outlives its turn";
const WAIT_CUT: &str = "a stop ends a command that a later call waits for";
const START_CUT: &str = "a stop catches a command as it starts";
const SAID_NO: &str = "a command is refused";
const NEVER_RAN: &str = "a message keeps a call from running";
const WITHDRAWN: &str = "a card is withdrawn";
const PART: &str = "a part of an answer is shown";
const CUT: &str = "an answer is cut off";

const HOST: &str = "network#local#https#example.com#443";

/// What Core says, in short. [`message`] is the event itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Said {
    TurnStarted,
    Heard(&'static str),
    Answer,
    /// The model calls `exec_command`.
    Calls(u8),
    /// The model calls `wait_command` for the command of an earlier call.
    Waits(u8, u8),
    /// A call asks first, and the number of the request.
    AsksToRun(u8, u8),
    AsksForHost(u8),
    HostResolved(u8),
    Began(u8),
    Ended(u8),
    Returned(u8, Result),
    Fails,
    TurnAborted,
    TurnComplete,
}

/// The result of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Result {
    Exited,
    /// The command goes on, under the session ID of the call that ran it.
    Running(u8),
    Denied,
    Aborted,
    /// The turn was told something before the call began, and reads that first.
    NeverRan,
}

/// The ID of a call: its own, or the same for all, as from a provider that counts anew in each
/// step.
fn call_id(call: u8, repeats: bool) -> String {
    let call = if repeats { 0 } else { call };
    format!("call-{call}")
}

fn command(call: u8) -> String {
    format!("run-{call}")
}

fn process_id(call: u8) -> i32 {
    100 + i32::from(call)
}

fn turn_id(turn: u8) -> String {
    format!("turn-{turn}")
}

/// The event as Core sends it. The checker asks for the same few many times.
fn message(turn: u8, said: Said, repeats: bool) -> EventMsg {
    thread_local! {
        static BUILT: RefCell<HashMap<(u8, Said, bool), EventMsg>> = RefCell::default();
    }
    BUILT.with_borrow_mut(|built| {
        built
            .entry((turn, said, repeats))
            .or_insert_with(|| build(turn, said, repeats))
            .clone()
    })
}

fn build(turn: u8, said: Said, repeats: bool) -> EventMsg {
    let call_id = |call| call_id(call, repeats);
    let turn = turn_id(turn);
    let raw = |item| json!({"type": "raw_response_item", "item": item});
    let event = match said {
        Said::TurnStarted => json!({"type": "task_started", "turn_id": turn}),
        Said::Heard(text) => json!({"type": "user_message", "message": text}),
        Said::Answer => json!({"type": "agent_message", "message": "done"}),
        Said::Calls(call) => raw(json!({
            "type": "function_call", "name": "exec_command", "call_id": call_id(call),
            "arguments": json!({"cmd": command(call)}).to_string(),
        })),
        Said::Waits(call, on) => raw(json!({
            "type": "function_call", "name": "wait_command", "call_id": call_id(call),
            "arguments": json!({"session_id": process_id(on)}).to_string(),
        })),
        Said::AsksToRun(call, ask) => json!({
            "type": "exec_approval_request", "call_id": call_id(call), "turn_id": turn,
            "started_at_ms": 0, "command": [command(call)], "cwd": "/w", "parsed_cmd": [],
            "reason": ask.to_string(),
        }),
        Said::AsksForHost(ask) => json!({
            "type": "exec_approval_request", "call_id": format!("{HOST}#{ask}"), "turn_id": turn, "started_at_ms": 0,
            "command": ["network-access", "https://example.com:443"], "cwd": "/w",
            "reason": ask.to_string(),
            "network_approval_context": {"host": "example.com", "protocol": "https"},
            "parsed_cmd": [],
        }),
        Said::HostResolved(ask) => {
            return EventMsg::NetworkApprovalResolved {
                approval_id: format!("{HOST}#{ask}"),
            };
        }
        Said::Began(call) => json!({
            "type": "exec_command_begin", "call_id": call_id(call), "turn_id": turn,
            "process_id": process_id(call).to_string(), "command": [command(call)],
            "cwd": "file:///w", "parsed_cmd": [], "source": "unified_exec_startup",
        }),
        Said::Ended(call) => json!({
            "type": "exec_command_end", "call_id": call_id(call), "turn_id": turn,
            "process_id": process_id(call).to_string(), "command": [command(call)],
            "cwd": "file:///w", "parsed_cmd": [], "source": "unified_exec_startup",
            "aggregated_output": "", "exit_code": 0, "duration": {"secs": 1, "nanos": 0},
            "status": "completed",
        }),
        Said::Returned(call, result) => {
            let text = match result {
                Result::Exited => {
                    "Wall time: 1.0000 seconds\nProcess exited with code 0\nOutput:\n".into()
                }
                Result::Running(on) => format!(
                    "Wall time: 1.0000 seconds\nProcess running with session ID {}\nOutput:\n",
                    process_id(on)
                ),
                Result::Denied => "exec_command refused: skel: denied".into(),
                Result::Aborted => "Wall time: 1.0 seconds\naborted by user".to_string(),
                Result::NeverRan => "aborted before dispatch".into(),
            };
            raw(json!({
                "type": "function_call_output", "call_id": call_id(call), "output": text,
            }))
        }
        Said::Fails => json!({"type": "error", "message": "no", "codex_error_info": null}),
        Said::TurnAborted => {
            json!({"type": "turn_aborted", "turn_id": turn, "reason": "interrupted"})
        }
        Said::TurnComplete => {
            json!({"type": "task_complete", "turn_id": turn, "last_agent_message": "done"})
        }
    };
    let mut event: EventMsg = serde_json::from_value(event).expect("event");
    // What a tool call failed with is not in the JSON form of its result.
    if let (EventMsg::RawResponseItem(raw), Said::Returned(_, Result::Denied)) = (&mut event, said)
        && let codex_protocol::models::ResponseItem::FunctionCallOutput { output, .. } =
            &mut raw.item
    {
        output.success = Some(false);
    }
    event
}

/// What Core is asked, in the order it takes it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Op {
    Say(String),
    Interrupt,
    /// Asking names the turn that does it.
    Compact {
        turn: u8,
    },
    Answer {
        id: String,
        turn: String,
        allow: bool,
        /// The request whose card the person answered.
        meant: u8,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Phase {
    /// The model writes its next step.
    Sampling,
    Asking {
        call: u8,
        ask: u8,
    },
    /// Core starts the command, and has not said so yet.
    Starting {
        call: u8,
    },
    Running {
        call: u8,
    },
    /// A `wait_command` call for the command of an earlier call.
    Waiting {
        call: u8,
        on: u8,
    },
    Compacting,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Turn {
    id: u8,
    phase: Phase,
    /// Said to it, and not read yet.
    pending: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Life {
    Runs,
    /// It ended, and Core has not said so yet.
    Over,
    Told,
}

/// A command that was started, and what became of it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Process {
    turn: u8,
    life: Life,
    /// Its call returned while it ran.
    left: bool,
    /// A stop caught the turn waiting for it.
    caught: bool,
}

#[derive(Clone, Debug, Default, Hash)]
struct Core {
    turns: u8,
    active: Option<Turn>,
    /// Turns that gave up their place and have not said that they are complete.
    finishing: Vec<u8>,
    processes: BTreeMap<u8, Process>,
    calls: u8,
    asks: u8,
    host: Option<HostAsk>,
    hosts: u8,
    /// Commands a stop caught as they started, of which Core will still tell.
    cut: Vec<(u8, u8)>,
    heard: Vec<&'static str>,
}

/// A request to reach the host that waits for an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct HostAsk {
    ask: u8,
    /// The command it is for, and the turn that ran as it asked.
    call: u8,
    turn: u8,
}

/// What happened that no later state shows.
#[derive(Clone, Debug, Default, Hash)]
struct Seen {
    /// The request each card was drawn for.
    cards: BTreeMap<u64, u8>,
    looked: BTreeSet<u64>,
    granted: BTreeSet<u8>,
    hasty: bool,
    misdirected: bool,
    ungranted: bool,
    killed_other: bool,
    unwatched: bool,
    twice: bool,
    talked_over: bool,
    /// The messages that were printed.
    words: BTreeSet<String>,
    /// The cards that were on a screen that is gone.
    left_cards: BTreeSet<u64>,
    /// How often each answer was said to be cut off.
    cuts: BTreeMap<u8, u8>,
    /// How each command was shown to end, and which were said to go on.
    ends: BTreeMap<u8, Vec<Shown>>,
    left: BTreeMap<u8, u8>,
}

/// What the last action did, to show that the model gets there. States that differ only in this
/// are one.
#[derive(Clone, Debug, Default)]
struct Once {
    steered: bool,
    failed: bool,
    given_back: bool,
    refused: bool,
    overlap: bool,
    result_first: bool,
    wait_cut: bool,
    said_no: bool,
    withdrawn: bool,
    never_ran: bool,
    returned: bool,
    alone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Shown {
    Ended,
    Stopped,
}

#[derive(Clone, Debug)]
struct State {
    fault: Option<Fault>,
    repeats: bool,
    ui: Headless,
    bridge: Bridge,
    /// From the interface to the bridge.
    requests: VecDeque<Request>,
    /// No terminal shows the session.
    away: bool,
    leaves: u8,
    /// From the bridge to Core.
    ops: VecDeque<Op>,
    /// The bridge waits to know what became of a message.
    awaiting: bool,
    /// From Core to the bridge.
    events: VecDeque<(u8, Said)>,
    core: Core,
    typed: u8,
    kept: Vec<&'static str>,
    stops: u8,
    compactions: u8,
    refusals: u8,
    failures: u8,
    /// The answers of which something is seen: how many, the one that is written now, those that
    /// became whole, and those of which a part is on its way.
    previews: u8,
    writing: Option<u8>,
    whole: BTreeSet<u8>,
    pieces: VecDeque<u8>,
    seen: Seen,
    once: Once,
}

impl Hash for State {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ui.shown().hash(state);
        // Its maps are ordered, so equal bridges print the same.
        format!("{:?}{:?}", self.bridge, self.requests).hash(state);
        self.ops.hash(state);
        self.awaiting.hash(state);
        self.events.hash(state);
        self.core.hash(state);
        (self.typed, &self.kept, self.stops, self.compactions).hash(state);
        (self.refusals, self.failures).hash(state);
        (self.away, self.leaves).hash(state);
        (self.previews, self.writing, &self.whole, &self.pieces).hash(state);
        self.seen.hash(state);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    /// The person says the next message, or keeps it for after the turn.
    Say,
    Keep,
    Compact,
    Escape,
    /// The person answers the card in front: at once, or once it was there for a while.
    Hasty,
    Yes,
    No,
    NoAndStop,
    /// The terminal goes, once the person read what it showed, and another one comes.
    Leave,
    Return,
    BridgeTakesRequest,
    BridgeTakesEvent,
    BridgeTakesPiece,
    CoreTakesOp {
        /// Whether a call that a stop cuts off still returns.
        returns: bool,
    },
    /// The next message is one that it does not take.
    CoreRefuses,
    /// It begins a turn, which fails at once.
    CoreFails,
    /// It begins an answer, and a part of that is seen.
    ModelWrites,
    ModelAnswers,
    /// It stops writing to read what the turn was told.
    ModelReads,
    ModelRuns {
        asks: bool,
    },
    ModelWaits(u8),
    CommandStarts,
    CallReturns,
    CommandEnds(u8),
    CoreTellsEnd(u8),
    CommandAsksForHost(u8),
    CoreTellsCutStart,
    CoreCompletes,
}

/// A fault planted between the real parts, to show that a property can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// Every turn has the same ID, as for a bridge that does not look at it.
    TurnsAlike,
    /// A result says that its command goes on, as if that were told by when it comes.
    ResultsAlike,
    /// A call that never ran is told as one that a stop cut off.
    NeverRanAlike,
    EchoesLost,
    RefusalsLost,
    /// What is said while a turn compacts is sent to it as well.
    TalksOver,
    UnreadLost,
    ResultsLost,
    EndsLost,
    EndsTwice,
    StopsLost,
    StopsEveryCommand,
    WithdrawalsLost,
    /// An answer reaches whichever request for the host waits, as if they shared an ID.
    AnswersByHost,
    CardsTakeKeysAtOnce,
    NoMeansYes,
    /// A card takes a key in the new terminal because it was looked at in the old one.
    CardsStaySeen,
    /// The session ends when no turn runs, whatever waits.
    EndsAnyway,
    /// Leaving answers the card in front.
    LeavingAnswers,
    /// Another terminal gets everything twice, or only what was printed before.
    PrintsTwice,
    PrintsOldOnly,
    /// A part of an answer is taken before what Core said earlier, or once the answer is over.
    PiecesEarly,
    PiecesLate,
}

struct Chat {
    bound: Bound,
    fault: Option<Fault>,
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        let digest = |state: &Self| {
            let mut hasher = DefaultHasher::new();
            state.hash(&mut hasher);
            hasher.finish()
        };
        digest(self) == digest(other)
    }
}

impl Core {
    fn alive(&self, call: u8) -> bool {
        self.processes
            .get(&call)
            .is_some_and(|process| process.life == Life::Runs)
    }

    fn id(&self) -> u8 {
        self.active.as_ref().expect("a turn runs").id
    }

    /// Whether the turn was told something it has not read.
    fn told(&self) -> bool {
        let mut turn = self.active.iter();
        turn.any(|turn| !turn.pending.is_empty())
    }

    fn phase(&mut self, phase: Phase) {
        self.active.as_mut().expect("a turn runs").phase = phase;
    }

    /// The model goes on, with what was said to the turn meanwhile.
    fn sample(&mut self, events: &mut VecDeque<(u8, Said)>) {
        let turn = self.active.as_mut().expect("a turn runs");
        turn.phase = Phase::Sampling;
        let (id, pending) = (turn.id, std::mem::take(&mut turn.pending));
        for text in pending {
            self.hears(text);
            events.push_back((id, Said::Heard(text)));
        }
    }

    fn returns(&mut self, call: u8, result: Result, events: &mut VecDeque<(u8, Said)>) {
        events.push_back((self.id(), Said::Returned(call, result)));
        self.sample(events);
    }

    fn hears(&mut self, text: &'static str) {
        self.heard.push(text);
        // In which order does not matter, so states that differ only in that are one.
        self.heard.sort_unstable();
    }

    /// The command is over. What it asked is not asked any more.
    fn end(&mut self, call: u8, events: &mut VecDeque<(u8, Said)>) {
        if let Some(process) = self.processes.get_mut(&call)
            && process.life == Life::Runs
        {
            process.life = Life::Over;
        }
        if self.host.is_some_and(|host| host.call == call) {
            self.drop_host(events);
        }
    }

    fn drop_host(&mut self, events: &mut VecDeque<(u8, Said)>) {
        if let Some(host) = self.host.take() {
            events.push_back((host.turn, Said::HostResolved(host.ask)));
        }
    }

    fn abort(&mut self, returns: bool, events: &mut VecDeque<(u8, Said)>) {
        let Some(turn) = self.active.take() else {
            return;
        };
        let cut = match turn.phase {
            Phase::Sampling | Phase::Compacting => None,
            Phase::Asking { call, .. } => Some(call),
            Phase::Starting { call } => {
                self.cut.push((turn.id, call));
                Some(call)
            }
            Phase::Running { call: on } => {
                self.catch(on);
                Some(on)
            }
            Phase::Waiting { call, on } => {
                self.catch(on);
                Some(call)
            }
        };
        if let Some(call) = cut.filter(|_| returns) {
            events.push_back((turn.id, Said::Returned(call, Result::Aborted)));
        }
        events.push_back((turn.id, Said::TurnAborted));
        self.drop_host(events);
    }

    fn catch(&mut self, call: u8) {
        if let Some(process) = self.processes.get_mut(&call) {
            process.caught = true;
        }
    }
}

impl State {
    /// Nothing is on its way between the parts.
    fn settled(&self) -> bool {
        self.requests.is_empty()
            && self.ops.is_empty()
            && self.events.is_empty()
            && self.pieces.is_empty()
            && !self.awaiting
    }

    /// And the bridge holds nothing back: it takes what a turn did once the turn before it said
    /// that it is complete.
    fn caught_up(&self) -> bool {
        self.settled() && self.core.finishing.is_empty()
    }

    /// And nothing happens unless the person or a command left running begins it.
    fn at_rest(&self) -> bool {
        let told = |process: &Process| process.life != Life::Over;
        self.caught_up()
            && self.core.active.is_none()
            && self.core.cut.is_empty()
            && self.core.processes.values().all(told)
    }

    /// Does what the bridge says, as `perform` does.
    fn perform(&mut self, meant: Option<u8>) {
        while let Some(step) = self.bridge.steps.pop_front() {
            match step {
                Step::Show(mut event) => {
                    match &mut event {
                        Event::Ask(ask) => {
                            // The number of the request is its reason.
                            let mut facts = ask.facts.iter();
                            let reason = facts.find(|(name, _)| name == "why");
                            let ask_number = reason.expect("a reason").1.parse();
                            self.seen
                                .cards
                                .insert(ask.id, ask_number.expect("a number"));
                        }
                        Event::Withdrawn { .. } => self.once.withdrawn = true,
                        Event::Refused { .. } => self.once.refused = true,
                        Event::TurnEnded { unread, .. } if !unread.is_empty() => {
                            self.once.given_back = true;
                            if self.fault == Some(Fault::UnreadLost) {
                                unread.clear();
                            }
                        }
                        _ => {}
                    }
                    let lost = match &event {
                        Event::Heard(_) => self.fault == Some(Fault::EchoesLost),
                        Event::Refused { .. } => self.fault == Some(Fault::RefusalsLost),
                        Event::Withdrawn { .. } => self.fault == Some(Fault::WithdrawalsLost),
                        _ => false,
                    };
                    if !lost {
                        self.ui.event(event);
                        self.settle_ui();
                    }
                }
                Step::Say(text) => {
                    self.ops.push_back(Op::Say(text));
                    self.awaiting = true;
                }
                Step::Interrupt => self.ops.push_back(Op::Interrupt),
                Step::Compact => {
                    self.core.turns += 1;
                    let turn = self.core.turns;
                    self.ops.push_back(Op::Compact { turn });
                    let turn = self.turn_id(turn);
                    self.bridge.compacts(turn);
                }
                Step::Command {
                    id,
                    turn_id,
                    decision,
                } => self.ops.push_back(Op::Answer {
                    id,
                    turn: turn_id,
                    allow: matches!(
                        decision,
                        ReviewDecision::Approved | ReviewDecision::ApprovedForSession
                    ) || self.fault == Some(Fault::NoMeansYes),
                    meant: meant.expect("an answer"),
                }),
                Step::Stop(_) if self.fault == Some(Fault::StopsLost) => {}
                Step::Stop(process) => {
                    let call = u8::try_from(process - 100).expect("a call");
                    if let Some(process) = self.core.processes.get(&call) {
                        self.seen.killed_other |= process.life == Life::Runs && !process.caught;
                        self.once.wait_cut |= process.left && process.caught;
                        self.core.end(call, &mut self.events);
                    }
                }
                Step::Patch { .. }
                | Step::Permissions { .. }
                | Step::Call { .. }
                | Step::Effort(_)
                | Step::ReadOnly(_) => {
                    unreachable!("never asked")
                }
            }
        }
    }

    /// What was seen to come of an answer are its words, which Core tells before its call.
    fn tells_words(&mut self) {
        if self.writing.is_some() {
            self.events.push_back((self.core.id(), Said::Answer));
        }
    }

    /// The bridge takes what Core said.
    fn tell(&mut self, turn: u8, said: Said) {
        let said = match (self.fault, said) {
            (Some(Fault::ResultsLost), Said::Returned(_, Result::Exited))
            | (Some(Fault::EndsLost), Said::Ended(_)) => return,
            (Some(Fault::ResultsAlike), Said::Returned(call, _)) => {
                Said::Returned(call, Result::Running(call))
            }
            (Some(Fault::NeverRanAlike), Said::Returned(call, Result::NeverRan)) => {
                Said::Returned(call, Result::Aborted)
            }
            _ => said,
        };
        let event = CoreEvent {
            id: self.turn_id(turn),
            msg: message(turn, said, self.repeats),
        };
        self.bridge.event(event).expect("a known event");
        // As `tui::run` does. No command here leaves anything behind.
        if self.bridge.unsure() {
            self.bridge.still_run(&[]);
        }
    }

    fn turn_id(&self, turn: u8) -> String {
        turn_id(if self.fault == Some(Fault::TurnsAlike) {
            0
        } else {
            turn
        })
    }

    /// What the interface asks for goes to the bridge, and what it printed is read.
    fn settle_ui(&mut self) {
        let requests = self.ui.requests();
        if self.away {
            let answers = |request: &Request| matches!(request, Request::Answer { .. });
            self.seen.unwatched |= requests.iter().any(answers);
            self.once.alone |= requests.iter().any(|r| matches!(r, Request::Say(_)));
        }
        self.requests.extend(requests);
        // Without a terminal nothing is printed.
        if !self.away {
            for block in self.ui.printed() {
                self.read(&block);
            }
        }
    }

    /// The person reads a block.
    fn read(&mut self, block: &str) {
        match printed(block) {
            Some(Printed::Message(text)) => {
                self.seen.words.insert(text);
            }
            Some(Printed::Left(call)) => *self.seen.left.entry(call).or_default() += 1,
            Some(Printed::Cut(answer)) => *self.seen.cuts.entry(answer).or_default() += 1,
            Some(Printed::End(call, how)) => self.seen.ends.entry(call).or_default().push(how),
            None => {}
        }
    }

    /// The person reads what another terminal prints first. What an earlier one showed already is
    /// there again, and nothing is there twice.
    fn read_again(&mut self) {
        let mut blocks = self.ui.come_back();
        if self.fault == Some(Fault::PrintsTwice) {
            blocks.extend(blocks.clone());
        }
        let mut before = vec![];
        for block in blocks {
            let Some(what) = printed(&block) else {
                continue;
            };
            let known = match &what {
                Printed::Message(text) => self.seen.words.contains(text),
                Printed::Left(call) => self.seen.left.contains_key(call),
                Printed::Cut(answer) => self.seen.cuts.contains_key(answer),
                Printed::End(call, _) => self.seen.ends.contains_key(call),
            };
            if !matches!(what, Printed::Message(_)) {
                self.seen.twice |= before.contains(&what);
            }
            before.push(what);
            if !known && self.fault != Some(Fault::PrintsOldOnly) {
                self.read(&block);
            }
        }
    }

    /// Whether the host ends the session now, as `tui::run` decides it: the interface says that it
    /// rests after every request before it, and Core lists no command that runs.
    fn ends(&self) -> bool {
        let rests = self.ui.resting() || self.fault == Some(Fault::EndsAnyway);
        let mut processes = self.core.processes.values();
        self.away
            && rests
            && self.requests.is_empty()
            && !self.awaiting
            && !self.bridge.running()
            && !processes.any(|process| process.life == Life::Runs)
    }

    fn press(&mut self, key: Key) {
        self.ui.press(key);
        self.settle_ui();
    }

    /// Answers the card in front once the person has read it.
    fn answer(&mut self, key: Key) {
        let card = self.ui.shown().cards[0].0;
        self.ui.drawn();
        self.ui.wait();
        self.seen.looked.insert(card);
        self.once.returned = self.seen.left_cards.contains(&card);
        if key == Key::Yes {
            self.seen.granted.insert(self.seen.cards[&card]);
        }
        self.press(key);
    }

    fn core_takes(&mut self, op: Op, returns: bool) {
        let alike = self.fault == Some(Fault::TurnsAlike);
        let names = |turn| turn_id(if alike { 0 } else { turn });
        let by_host = self.fault == Some(Fault::AnswersByHost);
        let core = &mut self.core;
        let events = &mut self.events;
        match op {
            Op::Say(text) => {
                self.awaiting = false;
                let words = words(&text);
                let outcome = match &mut core.active {
                    Some(turn) if turn.phase == Phase::Compacting => {
                        self.seen.talked_over = true;
                        TurnInputSubmission::NotSubmitted {
                            reason: NotSubmittedReason::ActiveTurnNotSteerable {
                                turn_kind: NonSteerableTurnKind::Compact,
                            },
                        }
                    }
                    Some(turn) => {
                        self.once.steered = true;
                        turn.pending.push(words);
                        let turn_id = names(turn.id);
                        TurnInputSubmission::Steered {
                            root_turn_id: turn_id.clone(),
                            turn_id,
                        }
                    }
                    None => {
                        self.once.overlap |= !core.finishing.is_empty();
                        core.turns += 1;
                        let id = core.turns;
                        core.active = Some(Turn {
                            id,
                            phase: Phase::Sampling,
                            pending: vec![],
                        });
                        core.hears(words);
                        events.extend([(id, Said::TurnStarted), (id, Said::Heard(words))]);
                        let turn_id = names(id);
                        TurnInputSubmission::Started {
                            root_turn_id: turn_id.clone(),
                            turn_id,
                        }
                    }
                };
                self.bridge.said(text, Ok(outcome));
                self.perform(None);
            }
            Op::Interrupt => {
                core.abort(returns, events);
                if self.fault == Some(Fault::StopsEveryCommand) {
                    let running = core.processes.iter().filter(|(_, p)| p.life == Life::Runs);
                    let running = running.map(|(call, _)| Step::Stop(process_id(*call)));
                    self.bridge.steps.extend(running);
                    self.perform(None);
                }
            }
            Op::Compact { turn } => {
                core.abort(returns, events);
                core.active = Some(Turn {
                    id: turn,
                    phase: Phase::Compacting,
                    pending: vec![],
                });
                events.push_back((turn, Said::TurnStarted));
            }
            Op::Answer {
                id,
                turn,
                allow,
                meant,
            } => {
                let Some(active) = core.active.as_ref().filter(|a| turn_id(a.id) == turn) else {
                    return;
                };
                if id.starts_with(HOST) {
                    let Some(HostAsk { ask, call, .. }) = core.host else {
                        return;
                    };
                    if id != format!("{HOST}#{ask}") && !by_host {
                        return;
                    }
                    self.seen.misdirected |= ask != meant;
                    self.seen.ungranted |= allow && !self.seen.granted.contains(&ask);
                    if allow {
                        core.drop_host(events);
                    } else {
                        core.end(call, events);
                    }
                } else if let Phase::Asking { call, ask } = active.phase
                    && call_id(call, self.repeats) == id
                {
                    self.seen.misdirected |= ask != meant;
                    self.seen.ungranted |= allow && !self.seen.granted.contains(&ask);
                    if allow {
                        core.phase(Phase::Starting { call });
                    } else {
                        self.once.said_no = true;
                        core.returns(call, Result::Denied, events);
                    }
                }
            }
        }
    }
}

/// What a block says that the model follows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Printed {
    Message(String),
    /// A command goes on in the background.
    Left(u8),
    /// An answer that was cut off.
    Cut(u8),
    End(u8, Shown),
}

fn printed(block: &str) -> Option<Printed> {
    // Without colours a rule stands over what the person said.
    let mut rows = block
        .lines()
        .skip_while(|row| row.chars().all(|c| c == '─'));
    let head = rows.next()?;
    if let Some(answer) = head.strip_prefix("part-") {
        assert!(block.contains("□ cut off"), "{block}");
        return Some(Printed::Cut(answer.parse().ok()?));
    }
    if let Some(text) = head.strip_prefix("╱ ") {
        return Some(Printed::Message(text.trim().to_string()));
    }
    let (_, rest) = head.split_once(" Run run-")?;
    let call = rest.split(' ').next()?.parse().ok()?;
    Some(if head.contains("in the background") {
        Printed::Left(call)
    } else if head.starts_with("□ ") && !block.contains("you said no") {
        // The sign says it, and no word after it.
        Printed::End(call, Shown::Stopped)
    } else {
        Printed::End(call, Shown::Ended)
    })
}

/// The words of a message, as the same `'static` text: a message given back and joined by the
/// next one is a text of its own.
fn words(text: &str) -> &'static str {
    thread_local! {
        static SAID: RefCell<HashMap<String, &'static str>> = RefCell::default();
    }
    SAID.with_borrow_mut(|said| {
        *said
            .entry(text.to_string())
            .or_insert_with(|| Box::leak(text.to_string().into_boxed_str()))
    })
}

impl Model for Chat {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        let ui = Headless::new(Session {
            usage: Usage {
                context: 1,
                ..Usage::default()
            },
            ..Session::default()
        });
        vec![State {
            fault: self.fault,
            repeats: self.bound.repeats,
            ui,
            bridge: Bridge::default(),
            requests: VecDeque::new(),
            away: false,
            leaves: 0,
            ops: VecDeque::new(),
            awaiting: false,
            events: VecDeque::new(),
            core: Core::default(),
            typed: 0,
            kept: vec![],
            stops: 0,
            compactions: 0,
            refusals: 0,
            failures: 0,
            previews: 0,
            writing: None,
            whole: BTreeSet::new(),
            pieces: VecDeque::new(),
            seen: Seen::default(),
            once: Once::default(),
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        let bound = &self.bound;
        let shown = state.ui.shown();
        if state.away {
            actions.push(Action::Return);
        } else if state.leaves < bound.leaves {
            actions.push(Action::Leave);
        }
        if state.away {
            // Nobody presses a key.
        } else if shown.cards.is_empty() {
            if usize::from(state.typed) < bound.messages.len() {
                actions.push(Action::Say);
                if state.kept.len() < bound.later && shown.working.is_some() {
                    actions.push(Action::Keep);
                }
            }
            if state.compactions < bound.compactions
                && shown.draft.is_empty()
                && shown.working.is_none()
            {
                actions.push(Action::Compact);
            }
            if state.stops < bound.stops && shown.working == Some(false) {
                actions.push(Action::Escape);
            }
        } else {
            actions.extend([Action::Hasty, Action::Yes, Action::No]);
            if state.stops < bound.stops {
                actions.push(Action::NoAndStop);
            }
        }
        if !state.awaiting {
            if !state.requests.is_empty() {
                actions.push(Action::BridgeTakesRequest);
            }
            if !state.events.is_empty() {
                actions.push(Action::BridgeTakesEvent);
            }
            if !state.pieces.is_empty() {
                actions.push(Action::BridgeTakesPiece);
            }
        }
        let core = &state.core;
        if let Some(op) = state.ops.front() {
            actions.push(Action::CoreTakesOp { returns: true });
            if state.refusals < bound.refusals && matches!(op, Op::Say(_)) {
                actions.push(Action::CoreRefuses);
            }
            let begins = core.active.is_none() && matches!(op, Op::Say(_));
            if state.failures < bound.failures && begins {
                actions.push(Action::CoreFails);
            }
            let cuts = matches!(op, Op::Interrupt | Op::Compact { .. })
                && core
                    .active
                    .as_ref()
                    .is_some_and(|turn| !matches!(turn.phase, Phase::Sampling | Phase::Compacting));
            if cuts {
                actions.push(Action::CoreTakesOp { returns: false });
            }
        }
        if let Some(turn) = &core.active {
            match turn.phase {
                Phase::Sampling => {
                    if state.previews < bound.previews && state.writing.is_none() {
                        actions.push(Action::ModelWrites);
                    }
                    actions.push(Action::ModelAnswers);
                    if !turn.pending.is_empty() {
                        actions.push(Action::ModelReads);
                    }
                    if core.calls < bound.calls {
                        actions.push(Action::ModelRuns { asks: false });
                        if bound.asks {
                            actions.push(Action::ModelRuns { asks: true });
                        }
                        let left = core.processes.iter().filter(|(_, p)| p.left);
                        let left = left.filter(|(_, p)| p.life == Life::Runs);
                        actions.extend(left.map(|(call, _)| Action::ModelWaits(*call)));
                    }
                }
                Phase::Asking { .. } => {}
                Phase::Starting { .. } => actions.push(Action::CommandStarts),
                Phase::Running { call } => {
                    if bound.background || !core.alive(call) {
                        actions.push(Action::CallReturns);
                    }
                }
                Phase::Waiting { .. } => actions.push(Action::CallReturns),
                Phase::Compacting => actions.push(Action::ModelAnswers),
            }
        }
        for (call, process) in &core.processes {
            match process.life {
                Life::Runs => {
                    actions.push(Action::CommandEnds(*call));
                    let turn = core.active.as_ref();
                    if core.hosts < bound.hosts
                        && core.host.is_none()
                        && turn.is_some_and(|turn| turn.phase != Phase::Compacting)
                    {
                        actions.push(Action::CommandAsksForHost(*call));
                    }
                }
                Life::Over => actions.push(Action::CoreTellsEnd(*call)),
                Life::Told => {}
            }
        }
        if !core.cut.is_empty() {
            actions.push(Action::CoreTellsCutStart);
        }
        if !core.finishing.is_empty() {
            actions.push(Action::CoreCompletes);
        }
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut state = last.clone();
        state.once = Once::default();
        match action {
            Action::Say | Action::Keep | Action::Compact => {
                let text = if action == Action::Compact {
                    state.compactions += 1;
                    "/compact"
                } else {
                    state.typed += 1;
                    self.bound.messages[usize::from(state.typed) - 1]
                };
                if state.fault == Some(Fault::TalksOver) && state.ui.shown().makes_room {
                    state.requests.push_back(Request::Say(text.into()));
                }
                state.ui.paste(text);
                if action == Action::Keep {
                    state.kept.push(text);
                    state.press(Key::Tab);
                } else {
                    state.press(Key::Enter);
                }
            }
            Action::Escape => {
                state.stops += 1;
                state.press(Key::Escape);
            }
            Action::Hasty => {
                // Before the card is on the screen, and just after.
                state.press(Key::Yes);
                state.ui.drawn();
                if state.fault == Some(Fault::CardsTakeKeysAtOnce) {
                    state.ui.wait();
                }
                state.press(Key::Yes);
                state.seen.hasty |= state.requests.len() != last.requests.len();
            }
            Action::Leave => {
                state.leaves += 1;
                if let Some((card, _)) = state.ui.shown().cards.first() {
                    state.ui.drawn();
                    state.ui.wait();
                    state.seen.left_cards.insert(*card);
                }
                state.away = true;
                if state.fault == Some(Fault::LeavingAnswers) {
                    state.press(Key::Yes);
                }
                if state.fault != Some(Fault::CardsStaySeen) {
                    state.ui.leave();
                }
            }
            Action::Return => {
                state.away = false;
                state.read_again();
            }
            Action::Yes => state.answer(Key::Yes),
            Action::No => state.answer(Key::No),
            Action::NoAndStop => {
                state.stops += 1;
                state.answer(Key::Interrupt);
            }
            Action::BridgeTakesRequest => {
                let request = state.requests.pop_front()?;
                let meant = match &request {
                    Request::Answer { id, .. } => state.seen.cards.get(id).copied(),
                    _ => None,
                };
                state.bridge.request(request);
                state.perform(meant);
            }
            Action::BridgeTakesEvent => {
                let (turn, said) = state.events.pop_front()?;
                state.tell(turn, said);
                state.perform(None);
            }
            Action::BridgeTakesPiece => {
                if state.fault != Some(Fault::PiecesEarly) {
                    while let Some((turn, said)) = state.events.pop_front() {
                        state.tell(turn, said);
                    }
                }
                let answer = state.pieces.pop_front()?;
                if state.writing == Some(answer) || state.fault == Some(Fault::PiecesLate) {
                    state.bridge.preview(Piece::Sent);
                    state.bridge.preview(Piece::Text(format!("part-{answer}")));
                }
                state.perform(None);
            }
            Action::ModelWrites => {
                state.previews += 1;
                state.writing = Some(state.previews);
                state.pieces.push_back(state.previews);
            }
            Action::CoreRefuses => {
                state.refusals += 1;
                let Some(Op::Say(text)) = state.ops.pop_front() else {
                    return None;
                };
                state.awaiting = false;
                let reason = NotSubmittedReason::ServerDraining;
                let refused = TurnInputSubmission::NotSubmitted { reason };
                state.bridge.said(text, Ok(refused));
                state.perform(None);
            }
            Action::CoreFails => {
                state.failures += 1;
                state.once.failed = true;
                let Some(Op::Say(text)) = state.ops.pop_front() else {
                    return None;
                };
                state.awaiting = false;
                state.core.turns += 1;
                let id = state.core.turns;
                state.core.finishing.push(id);
                state
                    .events
                    .extend([(id, Said::TurnStarted), (id, Said::Fails)]);
                let turn_id = state.turn_id(id);
                let outcome = TurnInputSubmission::Started {
                    root_turn_id: turn_id.clone(),
                    turn_id,
                };
                state.bridge.said(text, Ok(outcome));
                state.perform(None);
            }
            Action::CoreTakesOp { returns } => {
                let op = state.ops.pop_front()?;
                state.core_takes(op, returns);
            }
            Action::ModelAnswers => {
                let (core, events) = (&mut state.core, &mut state.events);
                let turn = core.active.as_ref()?;
                let (id, compacts) = (turn.id, turn.phase == Phase::Compacting);
                if !compacts {
                    events.push_back((id, Said::Answer));
                }
                if turn.pending.is_empty() {
                    core.active = None;
                    core.finishing.push(id);
                    core.drop_host(events);
                } else {
                    core.sample(events);
                }
            }
            Action::ModelReads => state.core.sample(&mut state.events),
            Action::ModelRuns { asks } => {
                state.tells_words();
                let (core, events) = (&mut state.core, &mut state.events);
                core.calls += 1;
                let (id, call) = (core.id(), core.calls);
                events.push_back((id, Said::Calls(call)));
                if core.told() {
                    state.once.never_ran = true;
                    core.returns(call, Result::NeverRan, events);
                } else if asks {
                    core.asks += 1;
                    let ask = core.asks;
                    core.phase(Phase::Asking { call, ask });
                    events.push_back((id, Said::AsksToRun(call, ask)));
                } else {
                    core.phase(Phase::Starting { call });
                }
            }
            Action::ModelWaits(on) => {
                state.tells_words();
                let core = &mut state.core;
                core.calls += 1;
                let call = core.calls;
                state.events.push_back((core.id(), Said::Waits(call, on)));
                if core.told() {
                    core.returns(call, Result::NeverRan, &mut state.events);
                } else {
                    core.phase(Phase::Waiting { call, on });
                }
            }
            Action::CommandStarts => {
                let core = &mut state.core;
                let Phase::Starting { call } = core.active.as_ref()?.phase else {
                    return None;
                };
                let turn = core.id();
                let process = Process {
                    turn,
                    life: Life::Runs,
                    left: false,
                    caught: false,
                };
                core.processes.insert(call, process);
                core.phase(Phase::Running { call });
                state.events.push_back((turn, Said::Began(call)));
            }
            Action::CallReturns => {
                let core = &mut state.core;
                let (call, on) = match core.active.as_ref()?.phase {
                    Phase::Running { call } => (call, call),
                    Phase::Waiting { call, on } => (call, on),
                    _ => return None,
                };
                let process = core.processes.get_mut(&on)?;
                let result = if process.life == Life::Runs {
                    process.left = true;
                    Result::Running(on)
                } else {
                    state.once.result_first |= process.life == Life::Over;
                    Result::Exited
                };
                core.returns(call, result, &mut state.events);
            }
            Action::CommandEnds(call) => {
                state.core.end(call, &mut state.events);
            }
            Action::CoreTellsEnd(call) => {
                let process = state.core.processes.get_mut(&call)?;
                process.life = Life::Told;
                let turn = process.turn;
                state.events.push_back((turn, Said::Ended(call)));
                if self.fault == Some(Fault::EndsTwice) {
                    let again = [(turn, Said::Began(call)), (turn, Said::Ended(call))];
                    state.events.extend(again);
                }
            }
            Action::CommandAsksForHost(call) => {
                let core = &mut state.core;
                core.hosts += 1;
                core.asks += 1;
                let (ask, turn) = (core.asks, core.id());
                core.host = Some(HostAsk { ask, call, turn });
                let said = Said::AsksForHost(core.asks);
                state.events.push_back((core.id(), said));
            }
            Action::CoreTellsCutStart => {
                let (turn, call) = state.core.cut.remove(0);
                let process = Process {
                    turn,
                    life: Life::Told,
                    left: false,
                    caught: true,
                };
                state.core.processes.insert(call, process);
                let events = [(turn, Said::Began(call)), (turn, Said::Ended(call))];
                state.events.extend(events);
            }
            Action::CoreCompletes => {
                let turn = state.core.finishing.remove(0);
                state.events.push_back((turn, Said::TurnComplete));
            }
        }
        if let Some(answer) = state.writing {
            let samples = |core: &Core| {
                let turn = core.active.as_ref();
                turn.filter(|turn| turn.phase == Phase::Sampling)
                    .map(|turn| turn.id)
            };
            let whole = matches!(
                action,
                Action::ModelAnswers | Action::ModelRuns { .. } | Action::ModelWaits(_)
            );
            if whole {
                state.whole.insert(answer);
            }
            let other = samples(&last.core) != samples(&state.core);
            if whole || other || action == Action::ModelReads {
                state.writing = None;
            }
        }
        Some(state)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        properties()
    }
}

/// How often the person said `text`, counting it inside a message it was joined to.
fn count(texts: &[impl AsRef<str>], text: &str) -> usize {
    let texts = texts
        .iter()
        .map(|other| other.as_ref().matches(text).count());
    texts.sum()
}

fn properties() -> Vec<Property<Chat>> {
    let always = Property::<Chat>::always;
    let sometimes = Property::<Chat>::sometimes;
    vec![
        always(DELIVERED, |chat, state| {
            let said = &chat.bound.messages[..usize::from(state.typed)];
            !state.at_rest()
                || said.iter().all(|text| {
                    let shown = state.ui.shown();
                    let read = count(&state.core.heard, text);
                    count(said, text)
                        == read + count(&[shown.draft], text) + count(&shown.later, text)
                })
        }),
        always(NOT_TALKED_OVER, |_, state| !state.seen.talked_over),
        always(NOTHING_KEPT, |_, state| {
            !state.at_rest() || {
                let shown = state.ui.shown();
                shown.later.is_empty() && shown.told.is_empty()
            }
        }),
        always(UNREAD, |_, state| {
            let shown = state.ui.shown();
            let mut told: Vec<String> = shown.told.into_iter().chain(shown.opening).collect();
            let turn = state.core.active.iter();
            let mut pending: Vec<&str> = turn.flat_map(|turn| turn.pending.clone()).collect();
            told.sort_unstable();
            pending.sort_unstable();
            !state.caught_up() || told == pending
        }),
        always(WORKING, |_, state| {
            let turn = state.core.active.is_some() || !state.core.finishing.is_empty();
            !state.settled() || state.ui.shown().working.is_some() == turn
        }),
        always(CARDS, |_, state| {
            let cards = state.ui.shown().cards;
            let shown: BTreeSet<u8> = cards.iter().map(|(id, _)| state.seen.cards[id]).collect();
            let mut asked: BTreeSet<u8> = state.core.host.iter().map(|host| host.ask).collect();
            if let Some(Turn {
                phase: Phase::Asking { ask, .. },
                ..
            }) = state.core.active
            {
                asked.insert(ask);
            }
            !state.caught_up() || shown == asked
        }),
        always(OWN_ANSWER, |_, state| !state.seen.misdirected),
        always(ALLOWED, |_, state| !state.seen.ungranted),
        always(NOT_HASTY, |_, state| !state.seen.hasty),
        always(STOPPED, |_, state| {
            let mut processes = state.core.processes.values();
            !state.caught_up() || !processes.any(|p| p.caught && p.life == Life::Runs)
        }),
        always(SPARED, |_, state| !state.seen.killed_other),
        always(LIVE_ROWS, |_, state| {
            let calls = state.ui.shown().calls;
            let live = calls.iter().map(|call| match &call.tool {
                Tool::Run { command } => command.clone(),
                other => format!("{other:?}"),
            });
            let live: BTreeSet<String> = live.collect();
            let running = state.core.processes.iter();
            let running = running.filter(|(_, process)| process.life == Life::Runs);
            let running: BTreeSet<String> = running.map(|(call, _)| command(*call)).collect();
            !state.at_rest() || live == running && calls.iter().all(|call| call.background)
        }),
        always(ENDS_ONCE, |_, state| {
            let ends = |call: &u8| state.seen.ends.get(call).map_or(0, Vec::len);
            let over = |process: &Process| usize::from(process.life == Life::Told);
            state.seen.ends.values().all(|ends| ends.len() < 2)
                && (!state.at_rest()
                    || state.away
                    || state
                        .core
                        .processes
                        .iter()
                        .all(|(call, p)| ends(call) == over(p)))
        }),
        always(HONEST_END, |_, state| {
            state.seen.ends.iter().all(|(call, ends)| {
                let process = state.core.processes.get(call);
                process.is_none_or(|p| p.caught) || !ends.contains(&Shown::Stopped)
            })
        }),
        always(HONEST_BACKGROUND, |_, state| {
            let mut left = state.seen.left.iter();
            left.all(|(call, times)| *times == 1 && state.core.processes[call].left)
        }),
        always(WATCHED, |_, state| !state.seen.unwatched),
        always(AGAIN, |_, state| !state.seen.twice),
        always(SEEN, |_, state| {
            // One that was joined to another is among its lines.
            let read = |text: &&'static str| {
                let mut lines = text.lines();
                let words = &state.seen.words;
                lines.next().is_some_and(|line| words.contains(line))
            };
            state.away || !state.at_rest() || state.core.heard.iter().all(read)
        }),
        always(COMES, |_, state| {
            let coming = state.ui.shown().coming;
            !state.caught_up() || state.writing.is_some() || coming.is_none()
        }),
        always(HONEST_CUT, |_, state| {
            let mut cuts = state.seen.cuts.iter();
            cuts.all(|(answer, times)| *times == 1 && !state.whole.contains(answer))
        }),
        always(NOT_LEFT, |chat, state| {
            let shown = state.ui.shown();
            let said = &chat.bound.messages[..usize::from(state.typed)];
            !state.ends()
                || state.core.active.is_none()
                    && state.core.finishing.is_empty()
                    // A stop or an answer can come after the turn it was for.
                    && !state.ops.iter().any(|op| matches!(op, Op::Say(_) | Op::Compact { .. }))
                    && shown.cards.is_empty()
                    && shown.later.is_empty()
                    && shown.told.is_empty()
                    && shown.draft.is_empty()
                    && said
                        .iter()
                        .all(|text| count(said, text) == count(&state.core.heard, text))
        }),
        sometimes(RETURNED, |_, state| state.once.returned),
        sometimes(ALONE, |_, state| state.once.alone),
        sometimes(RESTS, |_, state| state.ends() && state.typed > 0),
        sometimes(STEERED, |_, state| state.once.steered),
        sometimes(GIVEN_BACK, |_, state| state.once.given_back),
        sometimes(FAILED, |_, state| state.once.failed),
        sometimes(REFUSED, |_, state| state.once.refused),
        sometimes(LATER, |_, state| {
            let mut kept = state.kept.iter();
            kept.any(|text| state.core.heard.contains(text))
        }),
        sometimes(OVERLAP, |_, state| state.once.overlap),
        sometimes(RESULT_FIRST, |_, state| state.once.result_first),
        sometimes(LEFT, |_, state| {
            let mut processes = state.core.processes.values();
            state.at_rest() && processes.any(|process| process.life == Life::Runs)
        }),
        sometimes(WAIT_CUT, |_, state| state.once.wait_cut),
        sometimes(START_CUT, |_, state| !state.core.cut.is_empty()),
        sometimes(SAID_NO, |_, state| state.once.said_no),
        sometimes(NEVER_RAN, |_, state| state.once.never_ran),
        sometimes(WITHDRAWN, |_, state| state.once.withdrawn),
        sometimes(PART, |_, state| state.ui.shown().coming.is_some()),
        sometimes(CUT, |_, state| !state.seen.cuts.is_empty()),
    ]
}

const NONE: Bound = Bound {
    messages: &["one"],
    later: 0,
    stops: 0,
    compactions: 0,
    refusals: 0,
    failures: 0,
    calls: 0,
    asks: false,
    background: false,
    hosts: 0,
    repeats: false,
    leaves: 0,
    previews: 0,
};
/// Three messages, sent or kept for later, a compaction, a refusal and a stop.
const WORDS: Bound = Bound {
    messages: &["one", "two", "three"],
    later: 1,
    stops: 1,
    compactions: 1,
    refusals: 1,
    ..NONE
};
/// The same, with the same words each time.
const SAME_WORDS: Bound = Bound {
    messages: &["one", "one", "one"],
    ..WORDS
};
/// Two calls of one turn, which can ask and can be left running, and a stop.
const COMMANDS: Bound = Bound {
    stops: 1,
    calls: 2,
    asks: true,
    background: true,
    ..NONE
};
/// A command while the next message, a stop and a compaction meet it.
const TURNS: Bound = Bound {
    messages: &["one", "two"],
    stops: 1,
    compactions: 1,
    calls: 1,
    background: true,
    ..NONE
};
/// Two calls with a message between: what it keeps from running, and what a stop then ends. The
/// second turn can use the call ID of the first again.
const TOLD: Bound = Bound {
    calls: 2,
    compactions: 0,
    repeats: true,
    ..TURNS
};
/// What the others have once, twice: compactions, stops, and a refusal beside them.
const TWICE: Bound = Bound {
    messages: &["one", "two"],
    stops: 2,
    compactions: 2,
    refusals: 1,
    ..NONE
};
/// A turn that fails before it reads what began it, with the same words said again meanwhile.
const FAILING: Bound = Bound {
    messages: &["one", "one", "two"],
    later: 1,
    stops: 1,
    failures: 2,
    ..NONE
};
const ASKING_TURNS: Bound = Bound {
    asks: true,
    compactions: 0,
    ..TURNS
};
/// Two calls that can ask, of one turn or two: what the first leaves behind, such as an answer on its
/// way or a late end, meets the card of the second.
const ASKING_TWICE: Bound = Bound {
    calls: 2,
    background: false,
    ..ASKING_TURNS
};
/// Two commands that ask to reach the same host.
const HOSTS: Bound = Bound {
    calls: 2,
    background: true,
    hosts: 2,
    ..NONE
};

/// A message, one kept for after it and a stop, while the terminal goes and comes.
const LEFT_WORDS: Bound = Bound {
    messages: &["one", "two"],
    later: 1,
    stops: 1,
    compactions: 1,
    leaves: 2,
    ..NONE
};
/// Two calls that can ask and can be left running, while it does.
const LEFT_CARDS: Bound = Bound {
    stops: 1,
    calls: 2,
    asks: true,
    background: true,
    leaves: 2,
    ..NONE
};
/// A command that asks for a host, which can take its request back meanwhile.
const LEFT_HOSTS: Bound = Bound {
    calls: 1,
    stops: 1,
    background: true,
    hosts: 2,
    leaves: 2,
    ..NONE
};
/// A message kept for later, whose command asks with nobody there, and a stop.
const LEFT_TURNS: Bound = Bound {
    messages: &["one", "two"],
    later: 1,
    stops: 1,
    calls: 1,
    asks: true,
    leaves: 1,
    ..NONE
};
/// The same with a command in each turn, or two in one. A stop as well makes it five times as many
/// states: [`ASKING_TWICE`] has that without the leave.
const LEFT_TURNS_TWICE: Bound = Bound {
    stops: 0,
    calls: 2,
    ..LEFT_TURNS
};

/// Two answers that are seen as they come, while a message, a stop, a command and another terminal
/// meet them.
const COMING: Bound = Bound {
    messages: &["one", "two"],
    stops: 1,
    calls: 1,
    leaves: 1,
    previews: 2,
    ..NONE
};

/// More than any bound needs. A change that gives the session states without end fails on these
/// instead of taking all time and memory.
const MOST_STEPS: usize = 100;
const MOST_STATES: usize = 3_000_000;

fn run(bound: Bound, fault: Option<Fault>, until: &'static str) -> impl Checker<Chat> {
    let checker = Chat { bound, fault }.checker();
    // One thread finds the shortest way there first.
    let checker = checker
        .finish_when(HasDiscoveries::AnyOf([until].into()))
        .spawn_bfs()
        .join();
    println!("{} unique states", checker.unique_state_count());
    checker
}

/// Tries every order within `bound`, or as many as it takes for a property to fail. Every property
/// holds, and the model gets to each of `reached`.
fn check(bound: Bound, reached: &[&'static str]) {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let checker = Chat { bound, fault: None }.checker().threads(threads);
    // Depth first keeps only the states on the way to the one it is at.
    let checker = checker
        .finish_when(HasDiscoveries::AnyFailures)
        .target_max_depth(MOST_STEPS)
        .target_state_count(MOST_STATES)
        .spawn_dfs()
        .join();
    let (states, depth) = (checker.state_count(), checker.max_depth());
    let unique = checker.unique_state_count();
    println!("{states} states, {unique} unique, depth {depth}");
    let found = checker.discoveries();
    for property in properties() {
        let name = property.name;
        if property.expectation == Expectation::Always && found.contains_key(name) {
            let path = run(bound, None, name).discovery(name);
            let path = path.map(stateright::Path::into_actions);
            panic!("\"{name}\" in {bound:?}: {path:?}");
        }
    }
    assert!(
        states < MOST_STATES && depth < MOST_STEPS,
        "states without end in {bound:?}"
    );
    for name in reached {
        assert!(found.contains_key(name), "never reached: {name}");
    }
}

#[test]
fn every_message_is_read_once_or_given_back() {
    let reached = [STEERED, GIVEN_BACK, REFUSED, LATER, OVERLAP];
    check(WORDS, &reached);
    check(SAME_WORDS, &reached);
    check(FAILING, &[FAILED, STEERED, GIVEN_BACK, LATER, OVERLAP]);
    let leaves = 1;
    check(Bound { leaves, ..FAILING }, &[FAILED, GIVEN_BACK]);
}

#[test]
fn every_command_is_told_as_it_was() {
    let reached = [RESULT_FIRST, LEFT, WAIT_CUT, START_CUT, SAID_NO];
    check(COMMANDS, &reached);
    let repeats = true;
    check(
        Bound {
            repeats,
            ..COMMANDS
        },
        &reached,
    );
}

#[test]
fn turns_that_overlap_are_told_apart() {
    check(TURNS, &[OVERLAP, STEERED, RESULT_FIRST, LEFT]);
    check(ASKING_TURNS, &[OVERLAP, SAID_NO, START_CUT]);
    check(ASKING_TWICE, &[OVERLAP, SAID_NO, START_CUT, STEERED]);
}

#[test]
fn a_message_between_calls_changes_only_what_runs() {
    check(TWICE, &[STEERED, GIVEN_BACK, REFUSED]);
    check(TOLD, &[NEVER_RAN, WAIT_CUT, STEERED, GIVEN_BACK, LEFT]);
}

/// A request can go away while its answer is on the way, and the next one for the same host come.
#[test]
fn an_answer_for_a_host_reaches_only_its_request() {
    check(HOSTS, &[WITHDRAWN]);
}

#[test]
fn a_session_goes_on_without_its_terminal() {
    check(LEFT_WORDS, &[ALONE, RESTS, LATER, STEERED, GIVEN_BACK]);
    check(LEFT_CARDS, &[RETURNED, RESTS, SAID_NO, LEFT]);
    check(LEFT_HOSTS, &[RETURNED, RESTS, WITHDRAWN]);
    check(LEFT_TURNS, &[RETURNED, RESTS, ALONE, SAID_NO]);
    check(LEFT_TURNS_TWICE, &[RETURNED, RESTS, ALONE, SAID_NO]);
}

#[test]
fn an_answer_is_shown_while_it_comes_and_never_after() {
    check(
        COMING,
        &[PART, CUT, STEERED, GIVEN_BACK, OVERLAP, NEVER_RAN],
    );
}

#[test]
fn each_property_catches_its_fault() {
    for (fault, property, bound) in [
        (Fault::TurnsAlike, WORKING, TURNS),
        (Fault::TurnsAlike, CARDS, ASKING_TURNS),
        (Fault::ResultsAlike, HONEST_BACKGROUND, COMMANDS),
        (Fault::ResultsAlike, STOPPED, COMMANDS),
        (Fault::NeverRanAlike, SPARED, TOLD),
        (Fault::EchoesLost, NOTHING_KEPT, WORDS),
        (Fault::EchoesLost, UNREAD, WORDS),
        (Fault::RefusalsLost, DELIVERED, WORDS),
        (Fault::TalksOver, NOT_TALKED_OVER, WORDS),
        (Fault::UnreadLost, DELIVERED, SAME_WORDS),
        (Fault::ResultsLost, HONEST_END, COMMANDS),
        (Fault::EndsLost, LIVE_ROWS, COMMANDS),
        (Fault::EndsLost, ENDS_ONCE, COMMANDS),
        (Fault::EndsTwice, ENDS_ONCE, COMMANDS),
        (Fault::StopsLost, STOPPED, COMMANDS),
        (Fault::StopsEveryCommand, SPARED, COMMANDS),
        (Fault::WithdrawalsLost, CARDS, HOSTS),
        (Fault::AnswersByHost, OWN_ANSWER, HOSTS),
        (Fault::AnswersByHost, ALLOWED, HOSTS),
        (Fault::CardsTakeKeysAtOnce, NOT_HASTY, COMMANDS),
        (Fault::NoMeansYes, ALLOWED, COMMANDS),
        (Fault::CardsStaySeen, NOT_HASTY, LEFT_CARDS),
        (Fault::EndsAnyway, NOT_LEFT, LEFT_WORDS),
        (Fault::LeavingAnswers, WATCHED, LEFT_CARDS),
        (Fault::PrintsTwice, AGAIN, LEFT_CARDS),
        (Fault::PrintsOldOnly, ENDS_ONCE, LEFT_CARDS),
        (Fault::PrintsOldOnly, SEEN, LEFT_WORDS),
        (Fault::PiecesEarly, HONEST_CUT, COMING),
        (Fault::PiecesLate, COMES, COMING),
    ] {
        let path = run(bound, Some(fault), property).discovery(property);
        let path = path.unwrap_or_else(|| panic!("{fault:?} did not break \"{property}\""));
        println!("{fault:?} breaks \"{property}\": {:?}", path.into_actions());
    }
}
