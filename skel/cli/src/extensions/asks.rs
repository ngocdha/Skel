//! The questions about extensions that a session begins with, for an interface that shows each one
//! whole. Panels are not among them: the window asks about those beside its sessions.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use skel_events::Event;

use super::Approved;
use super::Extensions;
use super::Kind;

/// The skills and MCP servers that wait for a yes. One is asked about at a time, first the skills and
/// then the servers, each kind by name, and no turn waits for it. The next question comes with a yes.
/// A no ends those of its kind for this session, and of no other.
pub struct Asks {
    extensions: Extensions,
    now: Mutex<Now>,
}

struct Now {
    waiting: VecDeque<(Kind, String)>,
    /// The question that waits for an answer, by its number, and what it is about.
    asked: Option<(u64, Kind, String)>,
}

impl Asks {
    pub fn new(home: &Path, skills: &[String], servers: &[String]) -> Self {
        let named = |kind, names: &[String]| names.iter().map(|own| (kind, own.clone())).collect();
        let mut waiting: VecDeque<_> = named(Kind::Skill, skills);
        waiting.extend::<VecDeque<_>>(named(Kind::Mcp, servers));
        Self {
            extensions: Extensions::of(home),
            now: Mutex::new(Now {
                waiting,
                asked: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next question, and before it what cannot be asked about any more. Nothing while one waits
    /// for its answer.
    pub fn next(&self) -> Vec<Event> {
        let mut told = vec![];
        loop {
            let mut now = self.lock();
            let next = match now.asked {
                Some(_) => None,
                None => now.waiting.pop_front(),
            };
            drop(now);
            let Some((kind, name)) = next else {
                return told;
            };
            match self.extensions.ask(kind, &name) {
                Ok(ask) => {
                    self.lock().asked = Some((ask.id, kind, name));
                    told.push(Event::Ask(ask));
                    return told;
                }
                // Its folder changed since, or the person approved it elsewhere.
                Err(why) => told.push(Event::Warning(not_loaded(kind, &name, &why))),
            }
        }
    }

    /// Takes the person's answer to the question `id`, which showed them `digest`. Returns what they
    /// said yes to, or why it is not kept. Nothing for a no, or if the question is about something
    /// else or over.
    pub fn answer(&self, id: u64, digest: &str, allow: bool) -> Option<Result<Approved, Event>> {
        let asked = self.lock().asked.take_if(|(own, ..)| *own == id);
        let (_, kind, name) = asked?;
        let kept = match allow {
            true => Some(self.extensions.answer(id, digest)),
            false => {
                self.extensions.forget(id);
                None
            }
        };
        if !matches!(kept, Some(Ok(_))) {
            self.lock().waiting.retain(|(own, _)| *own != kind);
        }
        kept.map(|own| own.map_err(|why| Event::Warning(not_loaded(kind, &name, &why))))
    }
}

/// What the person is told of a yes to `own` that came once the model was asked something. What it is
/// offered stays as it began, so that each request starts like the one before it.
pub fn for_later(own: &Approved) -> Event {
    let (kind, name) = (own.kind().called(), own.name());
    let later = "for the sessions that begin after this";
    Event::Note(format!("the {kind} {name} is approved, {later}"))
}

/// The same of an extension that a session does not get.
pub fn not_loaded(kind: Kind, name: &str, why: &anyhow::Error) -> String {
    format!("the {} {name} is not loaded: {why:#}", kind.called())
}

#[cfg(test)]
#[cfg(unix)]
#[path = "asks_tests.rs"]
mod tests;
