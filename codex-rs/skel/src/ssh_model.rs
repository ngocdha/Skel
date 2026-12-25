//! A Stateright model of connections that are lost and made again: what the processes on the other
//! machine do, in every order.
//!
//! The steps are written out by hand from `main.rs` and `detach.rs`, so this checks the plan and
//! not the code. The fixture with a stand-in for `ssh` runs the code. Each step here is one thing
//! that a process does with what others see: the session's file, its lock and its socket.
//!
//! The session is one whose ID the person's side chose. How a bare `resume` finds the same one
//! again (`ssh::chosen`), and that a visit gives up after half a minute, are left to the fixture.

use stateright::Checker;
use stateright::Model;
use stateright::Property;

/// The process that a connection starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Visit {
    /// It looks for the session's socket.
    Knocks,
    /// It waits for the process it started, by number.
    Starts(usize),
    /// It shows the session of this process.
    Shows(usize),
    /// It ended, or lost the session to a later one.
    Gone,
}

/// A process of the session's own. It outlives the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Host {
    /// It looked whether the session was saved, before it had the lock.
    Looked {
        saved: bool,
    },
    /// It has the lock, and starts a session or goes on with the saved one.
    Locked {
        resumes: bool,
    },
    /// Its socket is there.
    Runs {
        resumes: bool,
    },
    /// Another process had the lock, or had saved the session meanwhile.
    Again,
    Over,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
struct State {
    /// The connections, oldest first. The person is at the last one.
    visits: Vec<Visit>,
    /// The last one is lost.
    lost: bool,
    hosts: Vec<Host>,
    lock: Option<usize>,
    /// The latest visit each process let in.
    latest: Vec<Option<usize>>,
    /// The process that began the session's file.
    file: Option<usize>,
    said: bool,
    /// The prompt reached this many sessions.
    heard: u8,
    /// A second file for the same session.
    twice: bool,
    /// An earlier connection took the session from the person's.
    robbed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Connect,
    /// The connection is lost. The other machine may notice, which ends its process there.
    Lose {
        noticed: bool,
    },
    /// The other machine notices later on.
    Notice(usize),
    Knock(usize),
    /// The visit hears of the process it started.
    Hear(usize),
    Lock(usize),
    /// It looks again now that nobody else can save the session.
    LookAgain(usize),
    /// It opens its socket and tells the visit that started it, if that is still there.
    Open(usize),
    /// The person's one prompt.
    Say,
    /// Nobody is there and nothing is left to do.
    Rest(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The file is looked for only before the lock is taken.
    LooksOnce,
    /// Each process starts whether or not another one has the lock.
    NoLock,
    /// Any connection of the visitor takes the session from the one before it.
    LastComes,
}

struct Machine {
    losses: usize,
    fault: Option<Fault>,
}

const ONE: &str = "one process at a time has the session";
const FILE: &str = "the session has one file";
const PROMPT: &str = "a prompt is sent once";
const WHOLE: &str = "a process that shows the session shows what was said";
const KEPT: &str = "the person's connection keeps the session";
const BACK: &str = "a connection made again finds the session running";
const RESUMED: &str = "a connection made again resumes a session that ended";
const RACED: &str = "a process finds that another one was faster";

fn running(state: &State) -> impl Iterator<Item = usize> + '_ {
    let hosts = state.hosts.iter().enumerate();
    hosts
        .filter(|(_, host)| matches!(host, Host::Runs { .. }))
        .map(|(at, _)| at)
}

impl Machine {
    /// The visit comes to the process, which lets in only one, and none that is older than the
    /// last.
    fn enter(&self, state: &mut State, visit: usize, host: usize) {
        let late = state.latest[host].is_some_and(|latest| latest > visit);
        if late && self.fault != Some(Fault::LastComes) {
            state.visits[visit] = Visit::Gone;
            return;
        }
        let person = state.visits.len() - 1;
        for other in 0..state.visits.len() {
            if other != visit && state.visits[other] == Visit::Shows(host) {
                state.visits[other] = Visit::Gone;
                state.robbed |= other == person && !state.lost;
            }
        }
        state.latest[host] = Some(visit);
        state.visits[visit] = Visit::Shows(host);
    }
}

impl Model for Machine {
    type State = State;
    type Action = Action;

    fn init_states(&self) -> Vec<State> {
        vec![State {
            lost: true,
            ..State::default()
        }]
    }

    fn actions(&self, state: &State, actions: &mut Vec<Action>) {
        if state.lost {
            if state.visits.len() <= self.losses {
                actions.push(Action::Connect);
            }
        } else {
            if state.visits.len() <= self.losses {
                actions.push(Action::Lose { noticed: true });
                actions.push(Action::Lose { noticed: false });
            }
            if !state.said && matches!(state.visits.last(), Some(Visit::Shows(_))) {
                actions.push(Action::Say);
            }
        }
        for (at, visit) in state.visits.iter().enumerate() {
            match visit {
                Visit::Knocks => actions.push(Action::Knock(at)),
                Visit::Starts(_) => actions.push(Action::Hear(at)),
                Visit::Shows(_) | Visit::Gone => {}
            }
            if *visit != Visit::Gone && (state.lost || at + 1 < state.visits.len()) {
                actions.push(Action::Notice(at));
            }
        }
        for (at, host) in state.hosts.iter().enumerate() {
            match host {
                Host::Looked { .. } => actions.push(Action::Lock(at)),
                Host::Locked { resumes: false } => actions.push(Action::LookAgain(at)),
                Host::Locked { resumes: true } => actions.push(Action::Open(at)),
                Host::Runs { .. } if !state.visits.contains(&Visit::Shows(at)) => {
                    actions.push(Action::Rest(at));
                }
                _ => {}
            }
        }
    }

    fn next_state(&self, last: &State, action: Action) -> Option<State> {
        let mut state = last.clone();
        match action {
            Action::Connect => {
                state.visits.push(Visit::Knocks);
                state.lost = false;
            }
            Action::Lose { noticed } => {
                state.lost = true;
                if noticed {
                    *state.visits.last_mut()? = Visit::Gone;
                }
            }
            Action::Notice(at) => state.visits[at] = Visit::Gone,
            Action::Knock(at) => {
                let found = running(&state).next();
                if let Some(host) = found {
                    self.enter(&mut state, at, host);
                } else {
                    let saved = state.file.is_some();
                    state.hosts.push(Host::Looked { saved });
                    state.latest.push(None);
                    state.visits[at] = Visit::Starts(state.hosts.len() - 1);
                }
            }
            Action::Hear(at) => {
                let Visit::Starts(host) = state.visits[at] else {
                    return None;
                };
                match state.hosts[host] {
                    Host::Again | Host::Over => state.visits[at] = Visit::Knocks,
                    _ => return None,
                }
            }
            Action::Lock(at) => {
                let Host::Looked { saved } = state.hosts[at] else {
                    return None;
                };
                let free = state.lock.is_none() || self.fault == Some(Fault::NoLock);
                state.hosts[at] = if free {
                    state.lock = Some(at);
                    Host::Locked { resumes: saved }
                } else {
                    Host::Again
                };
            }
            Action::LookAgain(at) => {
                if state.file.is_none() || self.fault == Some(Fault::LooksOnce) {
                    return self.next_state(last, Action::Open(at));
                }
                state.lock = None;
                state.hosts[at] = Host::Again;
            }
            Action::Open(at) => {
                let Host::Locked { resumes } = state.hosts[at] else {
                    return None;
                };
                let visit = state.visits.iter().position(|v| *v == Visit::Starts(at));
                if let Some(visit) = visit {
                    state.hosts[at] = Host::Runs { resumes };
                    self.enter(&mut state, visit, at);
                } else {
                    // Whoever wanted it left before it was ready.
                    state.lock = state.lock.filter(|holder| *holder != at);
                    state.hosts[at] = Host::Over;
                }
            }
            Action::Say => {
                let Some(Visit::Shows(at)) = state.visits.last().copied() else {
                    return None;
                };
                state.said = true;
                state.heard += 1;
                match (state.hosts[at], state.file) {
                    (Host::Runs { resumes: false }, None) => state.file = Some(at),
                    (Host::Runs { resumes: false }, Some(own)) if own != at => state.twice = true,
                    _ => {}
                }
            }
            Action::Rest(at) => {
                state.lock = state.lock.filter(|holder| *holder != at);
                state.hosts[at] = Host::Over;
            }
        }
        // A visit that is told `Again` starts one more. That ends once the one that has the lock
        // goes on, so a few are enough.
        (state.hosts.len() <= self.losses + 3).then_some(state)
    }

    fn properties(&self) -> Vec<Property<Self>> {
        vec![
            Property::always(ONE, |_, state: &State| running(state).count() < 2),
            Property::always(FILE, |_, state: &State| !state.twice),
            Property::always(PROMPT, |_, state: &State| {
                state.heard == u8::from(state.said)
            }),
            Property::always(WHOLE, |_, state: &State| {
                state.visits.iter().all(|visit| match visit {
                    Visit::Shows(at) => match state.hosts[*at] {
                        Host::Runs { resumes: true } => state.file.is_some(),
                        Host::Runs { resumes: false } => state.file.is_none_or(|own| own == *at),
                        _ => true,
                    },
                    _ => true,
                })
            }),
            Property::always(KEPT, |_, state: &State| !state.robbed),
            Property::sometimes(BACK, |_, state: &State| {
                let shown = state.visits.last().copied();
                state.visits.len() > 1 && state.said && shown == state.file.map(Visit::Shows)
            }),
            Property::sometimes(RESUMED, |_, state: &State| {
                matches!(state.visits.last(), Some(Visit::Shows(at))
                    if state.hosts[*at] == Host::Runs { resumes: true })
            }),
            Property::sometimes(RACED, |_, state: &State| state.hosts.contains(&Host::Again)),
        ]
    }
}

fn run(losses: usize, fault: Option<Fault>) -> impl Checker<Machine> {
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let model = Machine { losses, fault }.checker().threads(threads);
    let checker = model.spawn_bfs().join();
    println!("{} unique states", checker.unique_state_count());
    checker
}

#[test]
fn no_order_of_lost_connections_starts_a_second_session() {
    run(2, None).assert_properties();
}

#[test]
fn each_part_of_the_plan_is_needed() {
    for (fault, property) in [
        (Fault::NoLock, ONE),
        (Fault::LooksOnce, WHOLE),
        (Fault::LastComes, KEPT),
    ] {
        let found = run(2, Some(fault)).discovery(property).is_some();
        assert!(found, "{fault:?} did not break \"{property}\"");
    }
}
