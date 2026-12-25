//! Skel's terminal interface. It knows the engine only through [`Event`] and [`Request`]: the
//! caller sends what happened and is called with what the person wants.
//!
//! The screen, the composer, the file mentions and the pacing of a streamed answer are forked
//! from the interface of [Localix CLI](https://github.com/localixai/localix-cli) at `e3b60d9`
//! (MIT). The framed header, editor and two-row footer follow
//! [pi-open-tui](https://github.com/OldSuns/pi-open-tui) at `6b52d27` (MIT). See the `NOTICE`.
//!
//! One thread owns the terminal. Finished blocks go into the terminal's own scrollback once, and
//! only a small live area at the bottom is redrawn. Everything drawn is a function of the state,
//! a width and a moment, so the tests read it without a terminal.

mod answer;
mod app;
mod approval;
mod attention;
mod cells;
mod clipboard;
mod composer;
mod footer;
mod git;
mod header;
#[cfg(feature = "headless")]
pub mod headless;
mod help;
mod keys;
mod live;
mod logo;
mod markdown;
mod mend;
mod mention;
mod motion;
mod pace;
mod printable;
mod relay;
mod screen;
mod style;
mod terminal;
mod text;
mod thought;
mod tool;
mod ui;
mod wire;
mod within;
mod wrap;

pub use printable::printable;
#[cfg(unix)]
pub use relay::Left;
#[cfg(unix)]
pub use relay::attach;
pub use terminal::lend;
pub use terminal::recover;
pub use terminal::restore;
pub use ui::Claim;
pub use ui::Entrance;
pub use ui::Last;
pub use ui::Ui;
pub use ui::Visitor;
pub use ui::host;
pub use ui::start;
pub use wire::WIRE;

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// What the interface is told about the session as it opens.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub version: String,
    pub profile: String,
    pub model: String,
    pub effort: Option<String>,
    /// Where requests go: `api.deepseek.com`, `this device · 127.0.0.1:8001`.
    pub route: String,
    pub sandbox: String,
    pub approvals: String,
    pub cwd: PathBuf,
    /// The shell that started Skel is in another folder, so a resume has to name this one.
    pub elsewhere: bool,
    /// The host that the person reached this machine by, with `skel --ssh`.
    pub via: Option<String>,
    pub thread_id: String,
    /// The tokens at which older context is replaced, which the model's own meter counts against.
    pub limit: Option<u64>,
    /// The share of the limit, in percent, from which the model is asked to checkpoint.
    pub cue: Option<u8>,
    /// What a resumed session used before.
    pub usage: Usage,
    /// The session goes on from an earlier run.
    pub resumed: bool,
    /// What was said earlier in it, oldest first.
    pub earlier: Vec<Said>,
    /// Warnings to show once.
    pub notes: Vec<String>,
    /// Whether anything moves.
    pub motion: bool,
    pub theme: Theme,
    /// The prompt given on the command line.
    pub prompt: Option<String>,
    /// When the person is alerted, and how.
    pub alerts: Alerts,
    /// The session can go on without a terminal.
    pub detachable: bool,
    /// How many messages from before the last turn a terminal that comes later shows again.
    pub keep: usize,
}

impl Session {
    /// The command that resumes the session from the folder Skel was started in.
    pub(crate) fn resume(&self) -> String {
        let (profile, id) = (&self.profile, &self.thread_id);
        if let Some(host) = &self.via {
            // From another machine the session brings its folder itself.
            let host = quoted(host);
            return format!("skel --ssh {host} --profile {profile} resume {id}");
        }
        let command = |cd: &str| format!("skel resume --profile {profile}{cd} {id}");
        if !self.elsewhere {
            return command("");
        }
        // A name that a terminal cannot show as it is would be another one once copied.
        match self.cwd.to_str().filter(|cwd| printable(cwd) == *cwd) {
            Some(cwd) if !cwd.contains(['\n', '\t']) => command(&format!(" --cd {}", quoted(cwd))),
            _ => format!("{} (from the session's folder)", command("")),
        }
    }

    /// The command that ends the session while it runs without a terminal.
    pub(crate) fn stop(&self) -> String {
        let id = &self.thread_id;
        match &self.via {
            Some(host) => format!("skel --ssh {} stop {id}", quoted(host)),
            None => format!("skel stop {id}"),
        }
    }
}

/// `word` as a shell reads it back whole.
pub fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The colours that the interface draws in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    /// Skel's own, for the background that the terminal says it has.
    #[default]
    Auto,
    /// The same for a dark background, or a light one, whatever the terminal says.
    Dark,
    Light,
    /// The terminal's own sixteen colours, and no backgrounds.
    Terminal,
}

/// When a person who looks elsewhere is alerted, and how. By default never.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Alerts {
    /// When an approval waits.
    pub asked: bool,
    /// When a turn finished or failed, but not when the person stopped it.
    pub ended: bool,
    /// Also while the window has the focus, or does not say.
    pub always: bool,
    /// What the terminal is sent; without one, what it is known to show.
    pub way: Option<Way>,
    /// The terminal is sent nothing, and the caller alone is told, by [`Request::Alert`].
    pub silent: bool,
}

/// What makes a terminal alert the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Way {
    /// A desktop notification by OSC 9.
    Osc9,
    /// The same by OSC 777.
    Osc777,
    Bell,
}

/// What the person is alerted to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    /// An approval waits.
    Asked,
    Finished,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Person(String),
    Model(String),
}

/// What happened in the session.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TurnStarted,
    /// More of the model's reasoning.
    Thinking(String),
    /// More of the answer being written.
    Text(String),
    /// An answer, whole. It ends the one being written.
    Answer(String),
    /// A call began. The same `id` ends it.
    Started {
        id: String,
        tool: Tool,
    },
    /// More of what a running command printed.
    Output {
        id: String,
        text: String,
    },
    /// The call returned, and its command goes on in the background.
    Background {
        id: String,
    },
    Finished {
        id: String,
        finish: Finish,
    },
    /// The running turn read what the person said to it.
    Heard(String),
    /// What the person said was not taken, and why. It goes back to the composer.
    Refused {
        text: String,
        why: String,
    },
    Usage(Usage),
    Compacting,
    Compacted(Compacted),
    /// The request failed and is sent again.
    Retrying(String),
    Ask(Ask),
    /// The approval no longer waits for an answer.
    Withdrawn {
        id: u64,
    },
    Note(String),
    Error(String),
    TurnEnded {
        end: End,
        /// What the person said to the turn and it did not read. It goes back to the composer.
        unread: Vec<String>,
    },
    /// The session is over. The interface gives the terminal back.
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Stopped,
    Failed,
}

/// How older context was replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compacted {
    /// By the summary the model wrote in a `checkpoint` call.
    Checkpoint,
    /// By a summary Skel asked for.
    Summary,
    /// Older tool results were left out.
    Masked,
}

/// What a call does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Run {
        command: String,
    },
    Read {
        path: String,
        offset: Option<u64>,
        limit: Option<u64>,
    },
    Patch {
        changes: Vec<Change>,
    },
    Other {
        name: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Change {
    pub path: PathBuf,
    pub moved_to: Option<PathBuf>,
    pub edit: Edit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Edit {
    /// A new file's text.
    Added(String),
    /// A deleted file's text.
    Removed(String),
    /// A unified diff.
    Changed(String),
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finish {
    Ran {
        code: i32,
        output: String,
        millis: u64,
    },
    /// The lines or the image a read returned.
    Read(String),
    Patched,
    Done(String),
    Failed(String),
    Declined,
    /// The turn ended first. What it had printed.
    Stopped(String),
}

/// Tokens, for the whole session and in the context now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub context: u64,
}

/// Something the person has to allow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ask {
    pub id: u64,
    pub title: String,
    pub subject: Subject,
    /// Everything else the request says, each under its name.
    pub facts: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Command(String),
    Changes(Vec<Change>),
    /// The facts say it all.
    Facts,
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// The next prompt, or words for the turn running.
    Say(String),
    Interrupt,
    Compact,
    Answer {
        id: u64,
        allow: bool,
        /// What the person said beside a no.
        why: Option<String>,
    },
    /// The person looks elsewhere and was alerted. The caller may do so in ways of its own.
    Alert(Alert),
    /// No terminal shows the session and nothing in it waits for one, or that is over. Only a
    /// session that can detach says it.
    Resting(bool),
    Quit,
    /// The terminal is gone, which is not the person leaving.
    Lost,
}
