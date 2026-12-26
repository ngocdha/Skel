//! Skel's terminal interface. It knows the engine only through [`Event`] and [`Request`]: the
//! caller sends what happened and is called with what the person wants.
//!
//! The screen, the composer, the file mentions and the pacing of a streamed answer are forked
//! from the interface of [Localix CLI](https://github.com/localixai/localix-cli) at `e3b60d9`
//! (MIT). The header, the composer's borders and the footer began after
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
mod failure;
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
mod pace;
mod panel;
mod preview;
mod printable;
mod relay;
mod saved;
mod screen;
mod status;
#[cfg(feature = "headless")]
pub mod still;
mod style;
mod terminal;
mod terms;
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
pub use saved::Runs;
pub use saved::Saved;
pub use saved::sessions;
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
    /// The efforts that the person can choose from while the session runs, the least first, each
    /// with what the model's catalog says of it.
    pub efforts: Vec<(String, String)>,
    /// Where requests go: `api.deepseek.com`, `this device · 127.0.0.1:8001`.
    pub route: String,
    pub sandbox: String,
    pub approvals: String,
    /// Commands can use the network.
    pub network: bool,
    /// They can use Unix sockets, such as Docker's.
    pub sockets: bool,
    /// The folders that commands may write; `None` is everywhere.
    pub writable: Option<Vec<PathBuf>>,
    /// What a policy of its own kind lets the person be asked for.
    pub asked_for: Vec<String>,
    /// The features that are on and that not every session has.
    pub features: Vec<String>,
    /// The files whose instructions the model has.
    pub instructions: Vec<PathBuf>,
    /// The project's own settings that were not read, and why.
    pub unread: Option<String>,
    /// How many files in Skel's home have rules for commands.
    pub rules: usize,
    /// The sampling temperature that is asked for.
    pub temperature: Option<String>,
    /// The variable that holds the server's key.
    pub key: Option<String>,
    /// The command that signs in, for a route that has a login instead, and the account's label.
    pub login: Option<String>,
    pub account: Option<String>,
    /// The server is on this machine.
    pub device: bool,
    /// Whether the model can be shown images by naming a file, where that is known.
    pub images: Option<bool>,
    /// The file that the session is saved in.
    pub file: Option<PathBuf>,
    pub cwd: PathBuf,
    /// The shell that started Skel is in another folder, so a resume has to name this one.
    pub elsewhere: bool,
    /// The host that the person reached this machine by, with `skel --ssh`.
    pub via: Option<String>,
    pub thread_id: String,
    /// The model's context window, and whether nobody said how large it is.
    pub window: Option<u64>,
    pub assumed: bool,
    /// The tokens at which older context is replaced, which the model's own meter counts against.
    pub limit: Option<u64>,
    /// The share of the limit, in percent, from which the model is asked to checkpoint.
    pub cue: Option<u8>,
    /// What a resumed session used before.
    pub usage: Usage,
    /// The session goes on from an earlier run.
    pub resumed: bool,
    /// What of it is other than the profile says, because it was left so.
    pub left: Option<String>,
    /// How many messages there are before those shown again.
    pub before: usize,
    /// What was said earlier in it, oldest first.
    pub earlier: Vec<Said>,
    /// What the person said in this folder before, in any session, oldest first: the up arrow has it.
    pub recalled: Vec<String>,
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
    /// `/new` can begin another session in this one's place.
    pub renews: bool,
    /// What the person has to confirm again on the command line to come back, as the options say it.
    pub confirms: Option<String>,
    /// It has Codex's prompt and tools, which it keeps only with the option that asked for them.
    pub codex_defaults: bool,
    /// How many messages from before the last turn a terminal that comes later shows again.
    pub keep: usize,
}

impl Session {
    /// What the command line has to say again.
    fn options(&self) -> String {
        let confirms = self.confirms.as_ref().map(|own| format!(" {own}"));
        let codex = if self.codex_defaults {
            " --codex-defaults"
        } else {
            ""
        };
        confirms.unwrap_or_default() + codex
    }

    /// The command that resumes the session from the folder Skel was started in.
    pub(crate) fn resume(&self) -> String {
        let (profile, id) = (named(&self.profile), &self.thread_id);
        let more = self.options();
        if let Some(host) = &self.via {
            // From another machine the session brings its folder itself.
            let host = quoted(host);
            return format!("skel --ssh {host} {profile}{more} resume {id}");
        }
        let detachable = if self.detachable { " --detachable" } else { "" };
        let command = |cd: &str| format!("skel resume {profile}{more}{detachable}{cd} {id}");
        if !self.elsewhere {
            return command("");
        }
        match self.folder() {
            Some(cd) => command(&cd),
            None => format!("{} (from the session's folder)", command("")),
        }
    }

    /// The option that names the session's folder. `None` for a name that a terminal cannot show
    /// as it is: it would be another one once copied, and could drive the terminal.
    fn folder(&self) -> Option<String> {
        let cwd = self.cwd.to_str().filter(|cwd| printable(cwd) == *cwd)?;
        (!cwd.contains(['\n', '\t'])).then(|| format!(" --cd {}", quoted(cwd)))
    }

    /// The command that begins another session like this one, in its folder.
    pub(crate) fn begin(&self) -> String {
        let profile = named(&self.profile);
        let more = self.options();
        let (cd, there) = match self.folder() {
            Some(cd) => (cd, ""),
            None => (String::new(), " (in the session's folder)"),
        };
        if let Some(host) = &self.via {
            return format!("skel --ssh {} {profile}{more}{cd}{there}", quoted(host));
        }
        let detachable = if self.detachable { " --detachable" } else { "" };
        match self.elsewhere {
            true => format!("skel {profile}{more}{detachable}{cd}{there}"),
            false => format!("skel {profile}{more}{detachable}"),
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

/// The option that names `profile`, in one word where the name could pass for an option itself.
pub fn named(profile: &str) -> String {
    let between = if profile.starts_with('-') { "=" } else { " " };
    format!("--profile{between}{profile}")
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
    /// One that only makes room, as `/compact` asked: it reads nothing that is said meanwhile.
    CompactStarted,
    /// Something of a response that is not whole yet. The engine takes one only once it is, and drops
    /// one that never is, so this is shown and not kept. What counts of it is told again, as
    /// [`Event::Thinking`], [`Event::Answer`] and [`Event::Started`], or not at all.
    Preview(Piece),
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
    /// Something that the command of this call started still runs as the command ends. It goes on in
    /// the background until [`Event::Finished`]. This comes before the command's own end, where that
    /// is yet to be told, so that the call stays on the list all the while.
    LeftBehind {
        id: String,
        tool: Tool,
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
    Compacted {
        how: Compacted,
        /// What the model wrote in the older context's place, where the engine passes it on.
        summary: Option<String>,
    },
    /// The request failed and is sent again.
    Retrying(String),
    Ask(Ask),
    /// The approval no longer waits for an answer.
    Withdrawn {
        id: u64,
    },
    Note(String),
    /// The model thinks this hard from the next turn on.
    Effort(String),
    /// Something the person should know of, though nothing failed.
    Warning(String),
    Error {
        text: String,
        cause: Cause,
    },
    TurnEnded {
        end: End,
        /// What the person said to the turn and it did not read. It goes back to the composer.
        unread: Vec<String>,
    },
    /// The session is over. The interface gives the terminal back.
    Quit,
}

/// What comes of a response, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    /// The model was asked, and this is about its answer from here on.
    Sent,
    Thinking(String),
    Text(String),
    /// It begins to write a call of this tool.
    Call(String),
    /// It is whole, or nothing more of it will come.
    Over,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Stopped,
    Failed,
}

/// Why a request to the model failed, as far as that says what to do next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cause {
    /// Nothing answered at the server's address.
    NoAnswer,
    /// The server does not take the key, or the login is over.
    Key,
    /// It has no such model, or nothing at that path.
    Model,
    /// The plan, the quota or the balance is used up.
    Spent,
    /// It has too much to do, or was asked too often.
    Busy,
    /// It failed at the answer itself.
    Broke,
    /// Nothing more could be taken out of the context.
    Full,
    /// Its own words say all there is.
    #[default]
    Other,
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
    /// Nothing older was: the newest tool results were shortened.
    Shortened,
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
    /// The person said no, and maybe what to do instead.
    Declined(Option<String>),
    /// The turn ended first. What it had printed.
    Stopped(String),
    /// What the command left behind no longer runs. Nobody says how it ended.
    Ended,
}

impl Finish {
    /// The same for a command that was asked to stop. An exit that only a signal explains is no
    /// failure of its own then.
    pub fn stopped(self) -> Self {
        match self {
            Self::Ran { code, output, .. } if !(0..=128).contains(&code) => Self::Stopped(output),
            own => own,
        }
    }
}

/// Tokens, for the whole session and in the context now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// The part of the output that was reasoning, where the server says so.
    pub thinking: u64,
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
    /// What a yes can hold for until the session ends, as in "a yes for this same command".
    /// `None` where it is for this once only.
    pub lasting: Option<String>,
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
    /// The command in the background that the call with this `id` began ends.
    Stop(String),
    /// The model thinks this hard from the next turn on.
    Effort(String),
    Answer {
        id: u64,
        allow: bool,
        /// The yes holds until the session ends.
        lasting: bool,
        /// What the person said beside a no.
        why: Option<String>,
    },
    /// The person looks elsewhere and was alerted. The caller may do so in ways of its own.
    Alert(Alert),
    /// No terminal shows the session and nothing in it waits for one, or that is over. Only a
    /// session that can detach says it.
    Resting(bool),
    /// The person leaves this session, and another one begins in its place.
    Anew,
    Quit,
    /// The terminal is gone, which is not the person leaving.
    Lost,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_brings_back_the_same_session() {
        let own = Session {
            profile: "p".into(),
            thread_id: "abc".into(),
            cwd: "/w x".into(),
            ..Session::default()
        };
        assert_eq!(own.resume(), "skel resume --profile p abc");
        assert_eq!(own.begin(), "skel --profile p");
        let sure = Session {
            detachable: true,
            elsewhere: true,
            confirms: Some("--verified-chatgpt-account l".into()),
            ..own.clone()
        };
        let more = "--profile p --verified-chatgpt-account l --detachable --cd '/w x'";
        assert_eq!(sure.resume(), format!("skel resume {more} abc"));
        assert_eq!(sure.begin(), format!("skel {more}"));
        let codex = Session {
            codex_defaults: true,
            ..own.clone()
        };
        let more = "--profile p --codex-defaults";
        assert_eq!(codex.resume(), format!("skel resume {more} abc"));
        assert_eq!(codex.begin(), format!("skel {more}"));
        let there = Session {
            via: Some("box".into()),
            ..sure
        };
        let more = "--profile p --verified-chatgpt-account l";
        assert_eq!(there.resume(), format!("skel --ssh box {more} resume abc"));
        assert_eq!(there.begin(), format!("skel --ssh box {more} --cd '/w x'"));
        let dashed = Session {
            profile: "-p".into(),
            ..own
        };
        assert_eq!(dashed.resume(), "skel resume --profile=-p abc");
    }

    #[test]
    fn a_folder_that_a_terminal_cannot_show_is_not_named() {
        for folder in ["/w\u{1b}]52;c;eA==\u{7}", "/w\nx", "/w\tx", "/w\u{202e}x"] {
            let here = Session {
                profile: "p".into(),
                thread_id: "abc".into(),
                cwd: folder.into(),
                elsewhere: true,
                ..Session::default()
            };
            let there = Session {
                via: Some("box".into()),
                ..here.clone()
            };
            let folder = "(from the session's folder)";
            assert_eq!(
                here.resume(),
                format!("skel resume --profile p abc {folder}")
            );
            let folder = "(in the session's folder)";
            assert_eq!(here.begin(), format!("skel --profile p {folder}"));
            assert_eq!(
                there.begin(),
                format!("skel --ssh box --profile p {folder}")
            );
        }
    }
}
