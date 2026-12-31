//! The panels beside a session. Each is a script that the person approved. It is given one value,
//! which is all that it may see, and returns lines, which the window draws in ways of its own. So a
//! panel has no say in where it is or how it looks, and nothing of it can be pressed.
//!
//! No script runs in the window, which does not even have the engine for one. Each run is a process
//! of its own, `skel-panel`: one for each new value and at most one a second. One that hangs or fails
//! holds up nobody, and is taken out. Between two runs there is nothing of a panel but its lines, and
//! so nothing that would have to be unloaded.

mod wire;

use std::io;
use std::io::Read as _;
use std::io::Write as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Child;
use std::process::Stdio;
use std::sync::mpsc;

use rune::Tx;
use serde::Deserialize;
use serde_json::Value;
use skel_events::one_row;
use skel_events::window;

use crate::engine::Wake;
use crate::panel::wire::Input;
use crate::panel::wire::MOST_SAID;
use crate::panel::wire::Outcome;
use crate::program::Program;

/// From the start of one run to that of the next, in seconds.
const BETWEEN: f64 = 1.0;
/// The most lines that a panel has.
const MOST_LINES: usize = 40;

/// The program that runs the scripts, as it is now. It is installed beside this one.
pub fn program() -> Program {
    let own = std::env::current_exe().unwrap_or_default();
    Program::now(own.with_file_name("skel-panel"))
}

/// A line of a panel, in the words that a script returns it in, as `{ title: "Tokens" }`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    Title(String),
    Text(String),
    /// A name, and a value at the other end of the row.
    Row(String, String),
    /// A share of a whole, from 0 to 1.
    Bar(f32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    On,
    /// The person switched it off.
    Off,
    /// It failed, and why. It does not run again before the person switches it on.
    Out(String),
}

pub struct Panel {
    pub name: String,
    script: String,
    sees: Value,
    pub state: State,
    /// What it returned last.
    pub lines: Vec<Line>,
    run: Option<Run>,
    /// It has yet to run with what it sees now.
    stale: bool,
    /// When it may run again.
    next: f64,
}

impl Panel {
    pub fn new(own: window::Panel, on: bool) -> Self {
        Self {
            name: own.name,
            script: own.script,
            sees: own.sees,
            state: if on { State::On } else { State::Off },
            lines: vec![],
            run: None,
            stale: true,
            next: 0.0,
        }
    }

    /// It sees this from now on. A value that it had no time for is left out.
    pub fn sees(&mut self, value: Value) {
        self.stale |= self.sees != value;
        self.sees = value;
    }

    /// The process that runs it now.
    #[cfg(test)]
    pub fn process(&self) -> Option<u32> {
        self.run.as_ref().map(|run| run.process.id())
    }

    /// Off, or on again. Either way nothing is left of what ran before.
    pub fn switch(&mut self) {
        self.state = match self.state {
            State::On => State::Off,
            State::Off | State::Out(_) => State::On,
        };
        self.run = None;
        self.lines.clear();
        self.stale = true;
    }

    /// Takes what came of a run, and begins the next one if it is time and the panel is `shown`.
    /// Whether it has to be drawn again.
    pub fn poll(
        &mut self,
        now: f64,
        shown: bool,
        (program, wake): (&Program, &Wake),
        tx: &mut Tx,
    ) -> bool {
        let over = self.run.as_mut().and_then(Run::over);
        let changed = over.is_some();
        if let Some(outcome) = over {
            self.run = None;
            self.took(outcome);
        }
        if self.state != State::On || !shown || !self.stale || self.run.is_some() {
            return changed;
        }
        if now < self.next {
            tx.wake_at(self.next);
            return changed;
        }
        self.stale = false;
        self.next = now + BETWEEN;
        let input = Input {
            script: self.script.clone(),
            sees: self.sees.clone(),
        };
        match Run::start(program, &input, wake.clone()) {
            Ok(run) => self.run = Some(run),
            Err(err) => {
                // It is beside this one, and the column has no room for its folder.
                self.took(Err(format!("couldn't start skel-panel: {err}")));
            }
        }
        changed || self.run.is_none()
    }

    fn took(&mut self, outcome: Result<Vec<Line>, String>) {
        (self.lines, self.state) = match outcome {
            Ok(lines) => (lines, State::On),
            // The words can be the script's own.
            Err(why) => (vec![], State::Out(one_row(&why))),
        };
    }
}

/// One run of a script. Its process ends with this.
struct Run {
    process: Child,
    said: mpsc::Receiver<Vec<u8>>,
}

impl Run {
    fn start(program: &Program, input: &Input, wake: Wake) -> io::Result<Self> {
        let input = serde_json::to_vec(input)?;
        let mut process = program
            .command()?
            // Keys, for one, are none of its business.
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (to, from) = (process.stdin.take(), process.stdout.take());
        let (says, said) = mpsc::channel();
        let own = Self { process, said };
        let named = std::thread::Builder::new().name("skel-panel".into());
        named.spawn(move || {
            if let Some(mut to) = to {
                let _ = to.write_all(&input);
            }
            let mut out = vec![];
            if let Some(from) = from {
                // What the script returned is within its limit, or the script failed.
                let _ = from.take(2 * MOST_SAID as u64).read_to_end(&mut out);
            }
            let _ = says.send(out);
            wake();
        })?;
        Ok(own)
    }

    /// What came of it, once it is over.
    fn over(&mut self) -> Option<Result<Vec<Line>, String>> {
        let said = self.said.try_recv().ok()?;
        if let Ok(outcome) = serde_json::from_slice::<Outcome>(&said) {
            return Some(outcome.and_then(lines));
        }
        // It ended without a word. If it did not, it does now, and is not waited for.
        let _ = self.process.kill();
        let status = self.process.wait().ok();
        let why = match status.and_then(|own| own.signal()) {
            Some(libc::SIGALRM | libc::SIGKILL | libc::SIGXCPU) => "it took too long",
            // How Rust ends a program that gets no more memory, and what stands for that on a Mac.
            Some(libc::SIGABRT | libc::SIGUSR1) => "it used too much memory",
            _ => "its process stopped without an answer",
        };
        Some(Err(why.into()))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// What a script returned, as lines and nothing else.
fn lines(said: Value) -> Result<Vec<Line>, String> {
    let Value::Array(all) = said else {
        return Err("it didn't return a list of lines".into());
    };
    if all.len() > MOST_LINES {
        return Err(format!("it returned more than {MOST_LINES} lines"));
    }
    let all = all.into_iter().enumerate();
    all.map(|(at, own)| {
        serde_json::from_value(own).map_err(|err| format!("entry {} of its list: {err}", at + 1))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_script_returns_lines_and_nothing_else() {
        let own = json!([{"title": "T"}, {"text": "t"}, {"row": ["a", "b"]}, {"bar": 0.5}]);
        let all = [
            Line::Title("T".into()),
            Line::Text("t".into()),
            Line::Row("a".into(), "b".into()),
            Line::Bar(0.5),
        ];
        assert_eq!(lines(own), Ok(all.to_vec()));
        assert_eq!(lines(json!([])), Ok(vec![]));
        for (said, why) in [
            (json!(null), "it didn't return a list"),
            (json!({"text": "t"}), "it didn't return a list"),
            (json!("text"), "it didn't return a list"),
            (json!([{"text": "t"}, "text"]), "entry 2 of its list"),
            // No key of a line is left out in silence, and no other one is known.
            (json!([{"button": "Yes"}]), "unknown variant `button`"),
            (json!([{"text": "t", "color": "red"}]), "a single key"),
            (json!([{"text": {"color": "red"}}]), "expected a string"),
            (json!([{"row": ["a", 5]}]), "expected a string"),
            (json!([{"row": ["a", "b", "c"]}]), "entry 1 of its list"),
            (json!([{"bar": null}]), "entry 1 of its list"),
            (json!([[]]), "entry 1 of its list"),
            (json!(vec![json!({"text": ""}); 41]), "more than 40 lines"),
        ] {
            let told = lines(said.clone()).unwrap_err();
            assert!(told.contains(why), "{said}: {told}");
        }
    }
}
