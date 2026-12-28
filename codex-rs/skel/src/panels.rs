//! The panels of the desktop window: which of them the person approved, and what each one sees. The
//! window gets the approved copy. It looks for no panel itself and decides on none.
//!
//! All that Skel uses of `extensions` for a panel is here.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use serde_json::Value;
use serde_json::json;
use skel_events::Event;
use skel_events::Session;
use skel_events::Usage;
use skel_events::one_row;
use skel_events::window::Down;
use skel_events::window::Panel;

use crate::budget::Budget;
use crate::extensions::Approved;
use crate::extensions::Extensions;
use crate::extensions::Kind;
use crate::extensions::Right;

/// The panels of one session.
pub(crate) struct Panels {
    /// It keeps what each question showed.
    extensions: Arc<Extensions>,
    /// The names of those that wait for a yes, by the number of the question.
    asked: BTreeMap<u64, String>,
    /// Those that the window has.
    loaded: Vec<Approved>,
    usage: Usage,
    /// The tokens at which older context is replaced.
    limit: Option<u64>,
    budget: Option<Arc<Budget>>,
}

impl Panels {
    /// Looks at the panels there are, once, for a `session` that is about to be shown. Returns what
    /// the window is told after that: the approved ones, and a question for each that waits.
    pub(crate) fn look(
        home: &Path,
        session: &mut Session,
        budget: Option<Arc<Budget>>,
    ) -> (Self, Vec<Down>) {
        let extensions = Extensions::of(home);
        let found = extensions.look();
        let mut own = Self {
            extensions: Arc::new(extensions),
            asked: BTreeMap::new(),
            loaded: vec![],
            usage: session.usage,
            limit: session.limit,
            budget,
        };
        let approved = found.approved.into_iter();
        let mut told: Vec<Down> = approved.filter_map(|panel| own.load(panel)).collect();
        for waiting in found.waiting {
            if waiting.kind != Kind::Panel {
                continue;
            }
            // It is read again for the question, which is what a yes is for.
            let ask = match waiting.asks {
                true => own.extensions.ask(Kind::Panel, &waiting.name),
                false => Err(anyhow::anyhow!(waiting.why)),
            };
            match ask {
                Ok(ask) => {
                    own.asked.insert(ask.id, waiting.name);
                    told.push(Down::Event(Event::Ask(ask)));
                }
                Err(err) => session.notes.push(not_loaded(&waiting.name, &err)),
            }
        }
        // What is wrong with the folders themselves. Whoever loads another kind can have told it.
        for problem in found.problems {
            if !session.notes.contains(&problem) {
                session.notes.push(problem);
            }
        }
        (own, told)
    }

    /// The person answered the question `id`, which is over with that. Returns the name of the panel
    /// that it was about, if it was about one. A yes goes on to [`Self::approve`].
    pub(crate) fn answered(&mut self, id: u64, allow: bool) -> Option<String> {
        let name = self.asked.remove(&id)?;
        if !allow {
            self.extensions.forget(id);
        }
        Some(name)
    }

    /// Records the yes to the question `id` about the panel `name`, if it names the `digest` that was
    /// shown. That can take a while, so nothing is locked meanwhile. Then `tell` gets what the window
    /// is told.
    pub(crate) fn approve(
        panels: &Mutex<Self>,
        name: &str,
        (id, digest): (u64, &str),
        tell: impl Fn(Down),
    ) {
        let extensions = Arc::clone(&lock(panels).extensions);
        match extensions.answer(id, digest) {
            // Locked until it is told: what the panel sees next comes after it.
            Ok(approved) => drop(lock(panels).load(approved).map(tell)),
            Err(err) => tell(Down::Event(Event::Warning(not_loaded(name, &err)))),
        }
    }

    fn load(&mut self, approved: Approved) -> Option<Down> {
        if approved.kind() != Kind::Panel {
            return None;
        }
        let own = Panel {
            name: approved.name().to_string(),
            // Its folder, which is the same, was refused without one.
            script: approved.script()?.to_string(),
            sees: self.sees(&approved)?,
        };
        self.loaded.push(approved);
        Some(Down::Panel(own))
    }

    /// The session used more. Returns what the window is told: what each panel sees now, or that it is
    /// gone. That is one whose yes was taken back since, or given to another version.
    pub(crate) fn used(&mut self, usage: Usage) -> Vec<Down> {
        self.usage = usage;
        let mut told = vec![];
        for own in std::mem::take(&mut self.loaded) {
            let panel = own.name().to_string();
            if !self.extensions.holds(&own) {
                let why = format!("the panel {panel} is gone: your yes to it no longer counts");
                told.extend([Down::Revoked { panel }, Down::Event(Event::Warning(why))]);
                continue;
            }
            // One that sees nothing has nothing new to see.
            if let Some(value) = self.sees(&own).filter(|value| !value.is_null()) {
                told.push(Down::Sees { panel, value });
            }
            self.loaded.push(own);
        }
        told
    }

    /// All that `panel` may see now. `None` if it has a right that nothing here would keep it to.
    fn sees(&self, panel: &Approved) -> Option<Value> {
        let rights: Vec<_> = panel.rights().iter().collect();
        match rights[..] {
            [] => Some(Value::Null),
            [Right::Session] => Some(self.session()),
            _ => None,
        }
    }

    /// All that the right `session` shows: what the session used, and its limits. `used` and `limits`
    /// have the names that they have in the records of an unattended run.
    fn session(&self) -> Value {
        let own = self.usage;
        let budget = self.budget.as_ref();
        let used = budget.map(|budget| budget.used());
        json!({
            "tokens": {
                "input": own.input,
                "cached": own.cached,
                "output": own.output,
                "thinking": own.thinking,
            },
            "context": { "used": own.context, "limit": self.limit },
            "used": used.unwrap_or_else(|| json!({ "tokens": own.input.saturating_add(own.output) })),
            "limits": budget.and_then(|budget| budget.limits()).unwrap_or_else(|| json!({})),
        })
    }
}

pub(crate) fn lock(panels: &Mutex<Panels>) -> MutexGuard<'_, Panels> {
    panels.lock().unwrap_or_else(PoisonError::into_inner)
}

fn not_loaded(name: &str, why: &anyhow::Error) -> String {
    let why = one_row(&format!("{why:#}"));
    format!("the panel {name} is not loaded: {why}")
}

#[cfg(test)]
#[path = "panels_tests.rs"]
mod tests;
