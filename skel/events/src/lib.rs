//! What passes between Skel's engine and an interface: the session as it opens, what happens in
//! it, and what the person wants. The terminal interface takes these within one process. The
//! desktop window takes them as lines of JSON, by the protocol in [`window`].

pub mod attention;
pub mod commit;
pub mod files;
pub mod git;
mod lossy;
pub mod palette;
pub mod past;
mod printable;
pub mod terms;
pub mod window;
pub mod within;

pub use printable::one_row;
pub use printable::printable;
pub use printable::unprintable;

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

/// What a session says at its start if the size of its context is a guess. The window offers to set it
/// instead.
pub const GUESSED: &str = "the size of this model's context window is a guess: set model_context_window in the profile to the server's value";

/// What the interface is told about the session as it opens.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub version: String,
    pub profile: String,
    pub model: String,
    pub effort: Option<String>,
    /// The efforts that the person can choose from while the session runs, the least first, each
    /// with what the model's catalog says of it.
    pub efforts: Vec<(String, String)>,
    /// Where requests go: `api.deepseek.com`, `127.0.0.1:8001 · this machine`,
    /// `192.168.1.20:8080 · your network, not encrypted`.
    pub route: String,
    pub sandbox: String,
    pub approvals: String,
    /// Commands can use the network.
    pub network: bool,
    /// They can use Unix sockets, such as Docker's.
    pub sockets: bool,
    /// The folders that commands may write; `None` is everywhere.
    #[serde(serialize_with = "lossy::some_paths")]
    pub writable: Option<Vec<PathBuf>>,
    /// What a policy of its own kind lets the person be asked for.
    pub asked_for: Vec<String>,
    /// The session is read-only now: `sandbox`, `approvals` and `network` say what that leaves,
    /// and the profile allows more once the person turns it off.
    #[serde(default)]
    pub read_only: bool,
    /// The features that are on and that not every session has.
    pub features: Vec<String>,
    /// The files whose instructions the model has.
    #[serde(serialize_with = "lossy::paths")]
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
    /// The server is the person's own, on another machine of their network.
    #[serde(default)]
    pub nearby: bool,
    /// What is sent to that machine is not encrypted.
    #[serde(default)]
    pub plain: bool,
    /// Whether the model can be shown images by naming a file, where that is known.
    pub images: Option<bool>,
    /// A folder for pictures of the person's that commands can read and none can write. It is there for
    /// as long as the session is.
    #[serde(default, serialize_with = "lossy::some_path")]
    pub pictures: Option<PathBuf>,
    /// The skills that the person approved, each with what it says of itself.
    #[serde(default)]
    pub skills: Vec<(String, String)>,
    /// The file that the session is saved in.
    #[serde(serialize_with = "lossy::some_path")]
    pub file: Option<PathBuf>,
    #[serde(serialize_with = "lossy::path")]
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
    /// What the person writes may be kept on this computer.
    #[serde(default)]
    pub keeps: bool,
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
    /// `/new` can begin another session in this one's place, and `/sessions` can go on with one.
    pub renews: bool,
    /// The session's files are on this machine, so `/diff` can compare them.
    #[serde(default)]
    pub compares: bool,
    /// What the person has to confirm again on the command line to come back, as the options say it.
    pub confirms: Option<String>,
    /// It has Codex's prompt and tools, which it keeps only with the option that asked for them.
    pub codex_defaults: bool,
    /// How many messages from before the last turn a terminal that comes later shows again.
    pub keep: usize,
}

/// What the session may do from the next turn on, as [`Session`] says it of the first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub read_only: bool,
    pub sandbox: String,
    pub approvals: String,
    pub network: bool,
    #[serde(serialize_with = "lossy::some_paths")]
    pub writable: Option<Vec<PathBuf>>,
    pub asked_for: Vec<String>,
    /// As read-only is turned on: the commands that still run and were started with more than it
    /// allows, each after the `id` of its call. A terminal asks what becomes of them.
    #[serde(default)]
    pub wider: Vec<(String, String)>,
}

impl Session {
    /// Takes what the session may do now.
    pub fn may(&mut self, now: Permissions) {
        self.read_only = now.read_only;
        self.sandbox = now.sandbox;
        self.approvals = now.approvals;
        self.network = now.network;
        self.writable = now.writable;
        self.asked_for = now.asked_for;
    }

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
    pub fn resume(&self) -> String {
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
    pub fn begin(&self) -> String {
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
    pub fn stop(&self) -> String {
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alert {
    /// An approval waits.
    Asked,
    Finished,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    Person(String),
    Model(String),
}

/// Another saved session of the same folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    /// Its name, or what was asked first.
    pub asked: String,
    pub profile: String,
    /// How long ago it was used, in seconds.
    pub ago: u64,
    /// It goes on in the background.
    pub runs: bool,
    /// It has Codex's prompt and tools, which the command line has to ask for.
    pub codex: bool,
    /// Why this session cannot give way to it.
    pub blocked: Option<String>,
}

/// What happened in the session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The person approved another skill, and these are all that the session has now.
    Skills(Vec<(String, String)>),
    /// What the person said was not taken, and why. It goes back to the composer.
    Refused {
        text: String,
        why: String,
    },
    Usage(Usage),
    /// What the context holds now. It comes before the usage that it belongs to, and before the failure
    /// of a request that did not fit.
    Parts(Parts),
    /// How much of the person's plan is used, where the answer came with that.
    Limits(past::Limits),
    Compacting,
    Compacted {
        how: Compacted,
        /// What the model wrote in the older context's place, where the engine passes it on.
        summary: Option<String>,
    },
    /// The request failed and is sent again.
    Retrying(Retry),
    Ask(Ask),
    /// The approval no longer waits for an answer.
    Withdrawn {
        id: u64,
    },
    Note(String),
    /// The model thinks this hard from the next turn on.
    Effort(String),
    /// What the session may do from the next turn on: read-only was turned on or off.
    Permissions(Permissions),
    /// How the folder differs, as [`Request::Compare`] asked. Only a terminal is told so.
    Compared(Box<window::Compared>),
    /// The other sessions of the folder, the last used first, as [`Request::Sessions`] asked.
    Sessions(Vec<Kept>),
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Piece {
    /// The model was asked, and this is about its answer from here on.
    Sent,
    /// A server of the person's own says how far it is with reading what it was sent.
    Reading(Reading),
    Thinking(String),
    Text(String),
    /// It begins to write a call of this tool.
    Call(String),
    /// It is whole, or nothing more of it will come.
    Over,
}

/// How much of a request the server has read, in tokens. What it had from before counts as read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reading {
    pub total: u64,
    pub cached: u64,
    pub read: u64,
    /// How long it has read, in milliseconds.
    pub millis: u64,
}

impl Reading {
    /// What the session does meanwhile, as "Reading 45% · about 12s left". Nothing where it is
    /// about to be done, since the words would only flash by.
    pub fn says(&self) -> Option<String> {
        // What came at once says nothing of how long the rest takes.
        let (own, rest) = (
            self.read.checked_sub(self.cached)?,
            self.total.checked_sub(self.read)?,
        );
        if rest == 0 || self.total == 0 {
            return None;
        }
        let share = (u128::from(self.read) * 100 / u128::from(self.total)) as u64;
        let said = format!("Reading {share}%");
        if own == 0 || self.millis < 500 {
            return Some(said);
        }
        let left = u128::from(self.millis) * u128::from(rest) / u128::from(own) / 1000;
        Some(match u64::try_from(left).unwrap_or(u64::MAX) {
            0 => said,
            left => format!("{said} · about {} left", clock(left)),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Done,
    Stopped,
    Failed,
}

/// Why a request to the model failed, as far as that says what to do next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// The session is at a ceiling the person set, so the request was not sent.
    Ceiling,
    /// Its own words say all there is.
    #[default]
    Other,
}

/// A request that failed and is sent again: what is waited for, for how long, and which try it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retry {
    pub cause: Cause,
    /// The server's own words for what failed, or the engine's.
    pub why: String,
    /// How long until the request is sent again, in milliseconds, where the engine says.
    pub wait_ms: Option<u64>,
    /// Which retry of the step this is, counted from one, and how many it may have.
    pub attempt: Option<u64>,
    pub limit: Option<u64>,
}

impl Retry {
    /// What the session does meanwhile, in a word or two.
    pub fn doing(left: Option<std::time::Duration>) -> &'static str {
        match left {
            Some(left) if !left.is_zero() => "Waiting",
            _ => "Retrying",
        }
    }

    /// What is waited for, as "api.deepseek.com is busy". `route` is [`Session::route`], which
    /// begins with the host.
    pub fn what(&self, route: &str) -> String {
        let host = one_row(route.split(" · ").next().unwrap_or_default());
        match self.cause {
            Cause::Busy => format!("{host} is busy"),
            Cause::NoAnswer => format!("No answer from {host}"),
            Cause::Broke => format!("{host} failed while answering"),
            _ => match one_row(self.why.trim()) {
                why if why.is_empty() => format!("The request to {host} failed"),
                why => why,
            },
        }
    }

    /// When it is sent again and which try that is, as "retrying in 28s (1/4)". `left` is
    /// what remains of the wait: none once it is over, or where the engine did not say.
    pub fn when(&self, left: Option<std::time::Duration>) -> String {
        // A second that has begun is still to wait.
        let seconds = left.map_or(0, |left| left.as_millis().div_ceil(1000) as u64);
        let mut when = match seconds {
            0 => "retrying".to_string(),
            seconds => format!("retrying in {}", clock(seconds)),
        };
        match (self.attempt, self.limit) {
            (Some(attempt), Some(limit)) => when.push_str(&format!(" ({attempt}/{limit})")),
            (Some(attempt), None) => when.push_str(&format!(" ({attempt})")),
            (None, _) => {}
        }
        when
    }
}

/// A span of time as it is read: `42s`, `3m 07s`, `1h 02m`.
pub fn clock(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!("{}h {:02}m", seconds / 3_600, seconds / 60 % 60),
    }
}

/// How older context was replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Change {
    #[serde(serialize_with = "lossy::path")]
    pub path: PathBuf,
    #[serde(serialize_with = "lossy::some_path")]
    pub moved_to: Option<PathBuf>,
    pub edit: Edit,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edit {
    /// A new file's text.
    Added(String),
    /// A deleted file's text.
    Removed(String),
    /// A unified diff.
    Changed(String),
}

/// How a call ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// The part of the output that was reasoning, where the server says so.
    pub thinking: u64,
    pub context: u64,
}

/// What fills the context, in tokens. No server tells this, so each is an estimate from the length of the
/// text, and together they are not [`Usage::context`], which was counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Parts {
    /// Skel's own, those of the files that the session follows, and what it says of the folder.
    pub instructions: u64,
    /// How to use Skel's tools, and those of MCP servers.
    pub tools: u64,
    pub mcp: u64,
    pub messages: u64,
    /// The calls of tools with what they returned.
    pub results: u64,
}

impl Parts {
    /// Each with its name.
    pub fn named(&self) -> [(&'static str, u64); 5] {
        [
            ("Instructions", self.instructions),
            ("Tools", self.tools),
            ("MCP tools", self.mcp),
            ("Messages", self.messages),
            ("Commands and files", self.results),
        ]
    }

    /// What takes most of a full context, and what helps. Nothing where nothing is known.
    pub fn fullest(&self) -> Option<String> {
        let all = self.named();
        let sum: u64 = all.iter().map(|(_, tokens)| tokens).sum();
        let (name, most) = all.into_iter().max_by_key(|(_, tokens)| *tokens)?;
        if most == 0 {
            return None;
        }
        let share = (u128::from(most) * 100 / u128::from(sum)) as u64;
        let (what, helps) = match name {
            "Instructions" => (
                "The instructions take",
                "Shorten your instruction files, such as AGENTS.md.",
            ),
            "Tools" => (
                "The descriptions of Skel's own tools take",
                "The model needs a larger context window.",
            ),
            "MCP tools" => (
                "The descriptions of the MCP tools take",
                "Use fewer MCP servers for this work.",
            ),
            "Messages" => ("The messages take", "Send shorter messages."),
            _ => (
                "Command output and the files that were read take",
                "Ask for only part of a long file or output.",
            ),
        };
        Some(format!(
            "{what} the most room, an estimated {share}%. {helps}"
        ))
    }
}

/// Something the person has to allow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    pub id: u64,
    pub title: String,
    pub subject: Subject,
    /// Everything else the request says, each under its name.
    pub facts: Vec<(String, String)>,
    /// What a yes can hold for until the session ends, as in "a yes for this command".
    /// `None` where it is for this once only.
    pub lasting: Option<String>,
}

impl Ask {
    /// Whether it is about an extension, and not about what a turn does. It goes on waiting when a
    /// turn ends, and nobody is there to be told what to do instead.
    pub fn of_extension(&self) -> bool {
        matches!(self.subject, Subject::Extension { .. })
    }

    /// Whether a digit only marks an answer, for Enter to take. The model can have the person asked one
    /// thing after the other right before such a question. Whoever allows each of them with the same
    /// key must not let an extension out of the sandbox with the last one.
    pub fn takes_enter(&self) -> bool {
        matches!(self.subject, Subject::Extension { wide: true, .. })
    }

    /// The person's answer to it.
    pub fn answer(&self, allow: bool, lasting: bool, why: Option<String>) -> Request {
        let id = self.id;
        match &self.subject {
            Subject::Extension { digest, .. } => Request::Extension {
                id,
                digest: digest.clone(),
                allow,
            },
            _ => Request::Answer {
                id,
                allow,
                lasting,
                why,
            },
        }
    }

    /// Where it goes among those that `wait`, the first of which is on the screen. What a turn asks
    /// comes before every question about an extension, which holds nobody up.
    pub fn place<'a>(&self, wait: impl Iterator<Item = &'a Self>) -> usize {
        let last = self.of_extension();
        wait.take_while(|own| last || !own.of_extension()).count()
    }

    /// What a yes is called that is not [`Self::lasting`]: it says how long it holds.
    pub fn yes(&self) -> &'static str {
        match self.subject {
            Subject::Command(_) | Subject::Call(_) | Subject::Changes(_) => "Yes, just this once",
            // Only a request for permissions says all in its facts, and it asks for the turn.
            Subject::Facts => "Yes, for this turn",
            Subject::Extension { .. } => "Yes, until it changes",
        }
    }

    /// What a no is called.
    pub fn no(&self) -> &'static str {
        match self.subject {
            // The next session asks again.
            Subject::Extension { .. } => "No, not now",
            Subject::Command(_) | Subject::Call(_) | Subject::Changes(_) | Subject::Facts => "No",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subject {
    Command(String),
    /// A tool of an MCP server would be called with these arguments, as JSON on more than one row.
    Call(String),
    Changes(Vec<Change>),
    /// The facts say it all.
    Facts,
    /// Something that a person added to Skel would be loaded. The facts say what it may do.
    Extension {
        /// It names all of the extension, as it is shown here.
        digest: String,
        /// Its files, or what is new in them since the last yes.
        changes: Vec<Change>,
        /// It may leave the sandbox or use the network. See [`Ask::takes_enter`].
        wide: bool,
    },
}

/// What the person wants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    /// The next prompt, or words for the turn running.
    Say(String),
    Interrupt,
    Compact,
    /// The command in the background that the call with this `id` began ends.
    Stop(String),
    /// The model thinks this hard from the next turn on.
    Effort(String),
    /// From the next turn on the session is read-only, or as its profile says again.
    ReadOnly(bool),
    Answer {
        id: u64,
        allow: bool,
        /// The yes holds until the session ends.
        lasting: bool,
        /// What the person said beside a no.
        why: Option<String>,
    },
    /// The answer to a question about an extension. It names what was shown, so it is a yes to that
    /// and to nothing else, and no answer about a turn can be one.
    Extension {
        id: u64,
        digest: String,
        allow: bool,
    },
    /// The person looks elsewhere and was alerted. The caller may do so in ways of its own.
    Alert(Alert),
    /// No terminal shows the session and nothing in it waits for one, or that is over. Only a
    /// session that can detach says it.
    Resting(bool),
    /// The person leaves this session, and another one begins in its place.
    Anew,
    /// The same, with this saved session in its place. The caller looks at it first: if it cannot be
    /// opened, this one goes on, with an [`Event::Sessions`] and the reason as an [`Event::Warning`].
    /// Without one the person wants to stay after all.
    Instead(Option<String>),
    /// How the folder differs from the commit that the session began at.
    Compare,
    /// The other sessions of the folder.
    Sessions,
    Quit,
    /// The terminal is gone, which is not the person leaving.
    Lost,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_context_says_what_filled_it() {
        assert_eq!(Parts::default().fullest(), None);
        let parts = Parts {
            instructions: 1_000,
            tools: 1_000,
            mcp: 6_000,
            messages: 1_000,
            results: 1_000,
        };
        let said = parts.fullest().unwrap();
        assert!(
            said.starts_with("The descriptions of the MCP tools take"),
            "{said}"
        );
        assert!(said.contains("estimated 60%"), "{said}");
        let parts = Parts {
            results: u64::MAX / 8,
            ..parts
        };
        assert!(parts.fullest().unwrap().contains("Command output"));
    }

    #[test]
    fn a_retry_says_what_is_waited_for_and_for_how_long() {
        use std::time::Duration;
        let busy = Retry {
            cause: Cause::Busy,
            why: "unexpected status 503 Service Unavailable".into(),
            wait_ms: Some(28_000),
            attempt: Some(1),
            limit: Some(4),
        };
        let left = |millis| Some(Duration::from_millis(millis));
        assert_eq!(busy.what("api.deepseek.com"), "api.deepseek.com is busy");
        assert_eq!(
            busy.what("127.0.0.1:1 · this machine"),
            "127.0.0.1:1 is busy"
        );
        assert_eq!(busy.when(left(28_000)), "retrying in 28s (1/4)");
        // A second that has begun still counts, and minutes are read as minutes.
        assert_eq!(busy.when(left(27_001)), "retrying in 28s (1/4)");
        assert_eq!(busy.when(left(1)), "retrying in 1s (1/4)");
        assert_eq!(busy.when(left(300_000)), "retrying in 5m 00s (1/4)");
        // The wait is over, or nobody said how long it is.
        assert_eq!(busy.when(left(0)), "retrying (1/4)");
        assert_eq!(busy.when(None), "retrying (1/4)");
        assert_eq!(Retry::doing(left(1)), "Waiting");
        assert_eq!(Retry::doing(left(0)), "Retrying");
        assert_eq!(Retry::doing(None), "Retrying");
        let bare = Retry::default();
        assert_eq!(bare.when(None), "retrying");
        assert_eq!(bare.what("h"), "The request to h failed");
        let own = |cause, why: &str| {
            let why = why.into();
            Retry {
                cause,
                why,
                ..bare.clone()
            }
            .what("127.0.0.1:8080")
        };
        assert_eq!(
            own(Cause::NoAnswer, "refused"),
            "No answer from 127.0.0.1:8080"
        );
        assert_eq!(
            own(Cause::Broke, "500"),
            "127.0.0.1:8080 failed while answering"
        );
        // Whatever else broke has only the server's words, on one row and without controls.
        assert_eq!(
            own(Cause::Other, " stream closed\n\u{1b}[2Jearly "),
            "stream closed \\u{1b}[2Jearly"
        );
        assert_eq!(clock(59), "59s");
        assert_eq!(clock(61), "1m 01s");
        assert_eq!(clock(3_725), "1h 02m");
    }

    #[test]
    fn a_long_prompt_says_how_far_it_is_read_and_how_long_that_takes_yet() {
        let says = |total, cached, read, millis| {
            Reading {
                total,
                cached,
                read,
                millis,
            }
            .says()
        };
        let own = |text: &str| Some(text.to_string());
        assert_eq!(says(20_000, 0, 0, 0), own("Reading 0%"));
        assert_eq!(
            says(20_000, 0, 5_000, 4_000),
            own("Reading 25% · about 12s left")
        );
        // Only what it read itself tells how fast it is.
        assert_eq!(
            says(20_000, 10_000, 15_000, 5_000),
            own("Reading 75% · about 5s left")
        );
        assert_eq!(says(20_000, 10_000, 10_000, 5_000), own("Reading 50%"));
        assert_eq!(says(20_000, 0, 19_999, 5_000), own("Reading 99%"));
        // It is done, or the numbers make no sense.
        assert_eq!(says(20_000, 0, 20_000, 9_000), None);
        assert_eq!(says(0, 0, 0, 0), None);
        assert_eq!(says(10, 5, 3, 1), None);
        assert_eq!(says(10, 0, 30, 1), None);
        assert!(says(u64::MAX, 0, 1, u64::MAX).is_some());
    }

    #[test]
    fn a_retry_without_its_newer_fields_still_reads() {
        let read: Retry = serde_json::from_str(r#"{"why":"reset"}"#).unwrap();
        let why = "reset".into();
        assert_eq!(
            read,
            Retry {
                why,
                ..Retry::default()
            }
        );
        let said = serde_json::to_string(&Event::Retrying(Retry {
            cause: Cause::Busy,
            wait_ms: Some(1500),
            attempt: Some(1),
            limit: Some(4),
            ..read
        }));
        assert_eq!(
            said.unwrap(),
            r#"{"retrying":{"cause":"busy","why":"reset","wait_ms":1500,"attempt":1,"limit":4}}"#
        );
    }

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

    /// What is written comes back as it was.
    fn returns<T>(all: impl IntoIterator<Item = T>)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        for own in all {
            let text = serde_json::to_string(&own).unwrap();
            assert!(!text.contains('\n'), "{text}");
            assert_eq!(serde_json::from_str::<T>(&text).unwrap(), own, "{text}");
        }
    }

    #[test]
    fn everything_that_happens_survives_json() {
        let id = || "call 1".to_string();
        let changes = || {
            let change = |edit, moved_to: Option<&str>| Change {
                path: "/w/a b.rs".into(),
                moved_to: moved_to.map(Into::into),
                edit,
            };
            vec![
                change(Edit::Added("x\n".into()), None),
                change(Edit::Removed(String::new()), None),
                change(Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into()), Some("/w/c")),
            ]
        };
        let tools = [
            Tool::Run {
                command: "printf 'a\nb'".into(),
            },
            Tool::Read {
                path: "a".into(),
                offset: Some(u64::MAX),
                limit: None,
            },
            Tool::Patch { changes: changes() },
            Tool::Other {
                name: "n".into(),
                detail: "d".into(),
            },
        ];
        let finishes = [
            Finish::Ran {
                code: -1,
                output: "\u{1b}[31m\0".into(),
                millis: 3,
            },
            Finish::Read("r".into()),
            Finish::Patched,
            Finish::Done("d".into()),
            Finish::Failed("f".into()),
            Finish::Declined(None),
            Finish::Declined(Some("no".into())),
            Finish::Stopped(String::new()),
            Finish::Ended,
        ];
        let pieces = [
            Piece::Sent,
            Piece::Reading(Reading {
                total: 4,
                cached: 1,
                read: 2,
                millis: 3,
            }),
            Piece::Thinking("t".into()),
            Piece::Text("t".into()),
            Piece::Call("read".into()),
            Piece::Over,
        ];
        let ask = |subject, lasting: Option<&str>| {
            Event::Ask(Ask {
                id: u64::MAX,
                title: "Run this command?".into(),
                subject,
                facts: vec![("reason".into(), "because".into())],
                lasting: lasting.map(Into::into),
            })
        };
        let mut events = vec![
            Event::TurnStarted,
            Event::CompactStarted,
            Event::Thinking("t".into()),
            Event::Text("t".into()),
            Event::Answer("a".into()),
            Event::Output {
                id: id(),
                text: "o".into(),
            },
            Event::Background { id: id() },
            Event::Heard("h".into()),
            Event::Refused {
                text: "t".into(),
                why: "w".into(),
            },
            Event::Usage(Usage {
                input: 1,
                cached: 2,
                output: 3,
                thinking: 4,
                context: 5,
            }),
            Event::Parts(Parts {
                instructions: 1,
                tools: 2,
                mcp: 3,
                messages: 4,
                results: 5,
            }),
            Event::Compacting,
            Event::Retrying(Retry {
                cause: Cause::Busy,
                why: "r".into(),
                wait_ms: Some(1500),
                attempt: Some(1),
                limit: Some(4),
            }),
            Event::Retrying(Retry::default()),
            ask(Subject::Command("ls".into()), Some("this command")),
            ask(Subject::Call("{}".into()), Some("this tool")),
            ask(Subject::Changes(changes()), None),
            ask(Subject::Facts, None),
            ask(
                Subject::Extension {
                    digest: "d".into(),
                    changes: changes(),
                    wide: true,
                },
                None,
            ),
            Event::Withdrawn { id: 1 },
            Event::Note("n".into()),
            Event::Effort("high".into()),
            Event::Permissions(Permissions {
                read_only: true,
                sandbox: "read-only".into(),
                approvals: "never".into(),
                network: false,
                writable: Some(vec!["/w".into()]),
                asked_for: vec!["permissions".into()],
                wider: vec![("call 1".into(), "serve".into())],
            }),
            Event::Warning("w".into()),
            Event::Quit,
        ];
        events.extend(pieces.map(Event::Preview));
        events.extend(finishes.map(|finish| Event::Finished { id: id(), finish }));
        for tool in tools {
            events.push(Event::LeftBehind {
                id: id(),
                tool: tool.clone(),
            });
            events.push(Event::Started { id: id(), tool });
        }
        events.extend(
            [
                Cause::NoAnswer,
                Cause::Key,
                Cause::Model,
                Cause::Spent,
                Cause::Busy,
                Cause::Broke,
                Cause::Full,
                Cause::Ceiling,
                Cause::Other,
            ]
            .map(|cause| Event::Error {
                text: "e".into(),
                cause,
            }),
        );
        events.extend(
            [
                Compacted::Checkpoint,
                Compacted::Summary,
                Compacted::Masked,
                Compacted::Shortened,
            ]
            .map(|how| Event::Compacted { how, summary: None }),
        );
        events.extend(
            [End::Done, End::Stopped, End::Failed].map(|end| Event::TurnEnded {
                end,
                unread: vec!["u".into()],
            }),
        );
        returns(events);
    }

    #[test]
    fn every_request_and_session_survives_json() {
        returns([
            Request::Say("a\nb".into()),
            Request::Interrupt,
            Request::Compact,
            Request::Stop("call 1".into()),
            Request::Effort("low".into()),
            Request::ReadOnly(true),
            Request::Answer {
                id: 3,
                allow: false,
                lasting: false,
                why: Some("not that".into()),
            },
            Request::Extension {
                id: u64::MAX,
                digest: "d".into(),
                allow: true,
            },
            Request::Alert(Alert::Asked),
            Request::Alert(Alert::Finished),
            Request::Alert(Alert::Failed),
            Request::Resting(true),
            Request::Anew,
            Request::Instead(Some("s".into())),
            Request::Compare,
            Request::Sessions,
            Request::Quit,
            Request::Lost,
        ]);
        let full = Session {
            version: "1".into(),
            efforts: vec![("low".into(), "quick".into())],
            writable: Some(vec!["/w".into()]),
            instructions: vec!["/w/AGENTS.md".into()],
            file: Some("/h/s.jsonl".into()),
            cwd: "/w".into(),
            limit: Some(1),
            cue: Some(85),
            earlier: vec![Said::Person("p".into()), Said::Model("m".into())],
            theme: Theme::Light,
            alerts: Alerts {
                asked: true,
                way: Some(Way::Osc777),
                ..Alerts::default()
            },
            ..Session::default()
        };
        returns([Session::default(), full]);
    }

    #[test]
    fn a_yes_says_how_long_it_holds() {
        let of = |subject| Ask {
            id: 1,
            title: String::new(),
            subject,
            facts: vec![],
            lasting: None,
        };
        for (subject, yes) in [
            (Subject::Command("ls".into()), "Yes, just this once"),
            (Subject::Changes(vec![]), "Yes, just this once"),
            (Subject::Facts, "Yes, for this turn"),
        ] {
            let ask = of(subject);
            assert_eq!((ask.yes(), ask.no()), (yes, "No"));
            assert!(!ask.of_extension() && !ask.takes_enter());
            assert!(matches!(
                ask.answer(true, false, None),
                Request::Answer { id: 1, .. }
            ));
        }
        let ask = of(Subject::Extension {
            digest: "d".into(),
            changes: vec![],
            wide: false,
        });
        assert_eq!(ask.yes(), "Yes, until it changes");
        assert_eq!(ask.no(), "No, not now");
        assert!(ask.of_extension());
        let answer = Request::Extension {
            id: 1,
            digest: "d".into(),
            allow: true,
        };
        assert_eq!(ask.answer(true, false, None), answer);
    }

    #[test]
    fn what_a_turn_asks_goes_before_what_is_asked_about_an_extension() {
        let own = |subject| Ask {
            id: 1,
            title: String::new(),
            subject,
            facts: vec![],
            lasting: None,
        };
        let turn = own(Subject::Command("ls".into()));
        let extension = own(Subject::Extension {
            digest: "d".into(),
            changes: vec![],
            wide: false,
        });
        let (t, e) = (&turn, &extension);
        for (wait, of_turn, of_extension) in [
            (vec![], 0, 0),
            (vec![e], 0, 1),
            (vec![t], 1, 1),
            (vec![t, t, e, e], 2, 4),
        ] {
            assert_eq!(turn.place(wait.iter().copied()), of_turn);
            assert_eq!(extension.place(wait.iter().copied()), of_extension);
        }
    }

    #[test]
    fn a_detached_terminal_still_reads_how_it_alerts() {
        // `skel-tui` sends this one between processes of two builds, so its words cannot change.
        let ways = [Way::Osc9, Way::Osc777, Way::Bell];
        assert_eq!(
            serde_json::to_string(&ways).unwrap(),
            r#"["Osc9","Osc777","Bell"]"#
        );
    }

    #[test]
    fn a_signal_after_a_stop_is_the_stop() {
        let ran = |code| Finish::Ran {
            code,
            output: "o".into(),
            millis: 1,
        };
        for code in [-1, 129, 143] {
            assert_eq!(ran(code).stopped(), Finish::Stopped("o".into()), "{code}");
        }
        for code in [0, 1, 128] {
            assert_eq!(ran(code).stopped(), ran(code), "{code}");
        }
        assert_eq!(Finish::Patched.stopped(), Finish::Patched);
    }

    #[test]
    fn a_word_is_quoted_only_where_a_shell_needs_it() {
        for plain in ["a", "/w/a-b_c.rs", "user@host:1", "50%"] {
            assert_eq!(quoted(plain), plain);
        }
        assert_eq!(quoted(""), "''");
        assert_eq!(quoted("a b"), "'a b'");
        assert_eq!(quoted("it's $HOME"), "'it'\\''s $HOME'");
        assert_eq!(named("p"), "--profile p");
        assert_eq!(named("-p"), "--profile=-p");
    }
}
