//! The desktop window's protocol: `skel --window` is the engine, and the window that started it
//! writes to its stdin and reads its stdout. Every message is one line of JSON.
//!
//! Both say [`Hello`] first. The engine then answers [`Up::Look`], [`Up::Check`], [`Up::Search`],
//! [`Up::Add`], [`Up::SignIn`], [`Up::Key`], [`Up::Tidy`] and [`Up::Archived`] until
//! [`Up::Open`] makes it the engine of one session, which it stays until it ends. From then on it
//! takes only [`Up::Do`], [`Up::Compare`], [`Up::Bring`], [`Up::Undo`], [`Up::Commit`], [`Up::Switch`],
//! [`Up::Points`], [`Up::Back`] and [`Up::Restore`], with the [`Run`] that [`Down::Opened`] named.
//!
//! Whatever is not a whole and known line ends the engine, as does the end of its stdin: it then
//! stops what runs and saves the session, as when a terminal is closed. Nothing is guessed at,
//! because a message can be the yes to a command.

use std::io;
use std::io::BufRead;
use std::io::Read as _;
use std::io::Write;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Change;
use crate::Event;
use crate::Request;
use crate::Session;
use crate::commit::Commit;
use crate::commit::Committed;
use crate::commit::Uncommitted;
use crate::lossy;
use crate::past::Back;
use crate::past::Fork;
use crate::past::Point;
use crate::past::Saying;
use crate::past::Spending;

/// The number of this protocol. The two programs are installed together, so with another number
/// they do not talk at all.
pub const WINDOW: u32 = 14;

/// The longest line the engine takes. A prompt can hold a pasted file.
pub const MOST_UP: usize = 16 << 20;
/// The longest line the window takes. A patch can add a large file.
pub const MOST_DOWN: usize = 256 << 20;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hello {
    pub window: u32,
    /// The program's own version, for the person.
    pub version: String,
}

impl Hello {
    pub fn new(version: &str) -> Self {
        Self {
            window: WINDOW,
            version: version.into(),
        }
    }

    /// Why the two cannot talk, for the person.
    pub fn refusal(&self) -> Option<String> {
        (self.window != WINDOW).then(|| {
            format!(
                "skel and skel-desktop are different versions: one uses window protocol {WINDOW}, the other ({}) {}. Install both from the same release",
                crate::printable(&self.version),
                self.window
            )
        })
    }
}

/// Which run of the engine is meant. A number of an approval means nothing without it, since every
/// engine counts from one.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Run(pub String);

/// From the engine to the window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Down {
    Hello(Hello),
    /// The answer to [`Up::Look`].
    Home(Home),
    /// The answer to [`Up::Check`], and to [`Up::SignIn`] and [`Up::Key`] where they worked.
    Standing {
        profile: String,
        standing: Standing,
    },
    /// The answer to [`Up::SignOut`] and [`Up::Forget`] where they worked. How each profile stands now
    /// has to be asked anew: several can have shared what is gone.
    Left {
        profile: String,
        /// What the person still has to do elsewhere, if anything.
        note: Option<String>,
    },
    /// The answer to [`Up::Trees`].
    Trees(Trees),
    /// The answer to [`Up::Clear`]: how many worktrees went and the bytes that this freed, and those
    /// that stayed, each with the reason.
    Cleared {
        gone: usize,
        freed: u64,
        stayed: Vec<(String, String)>,
    },
    /// The answer to [`Up::Size`], and why it was not saved.
    Sized {
        profile: String,
        why: Option<String>,
    },
    /// The answer to [`Up::Models`].
    Models {
        profile: String,
        models: Vec<Model>,
    },
    /// The answer to [`Up::Search`].
    Found(Vec<Server>),
    /// The answer to [`Up::Add`].
    Added(Added),
    /// The person is not signed in, or their key is not saved, and why.
    Refused {
        profile: String,
        why: String,
    },
    /// The answer to [`Up::Tidy`]: nothing was changed if there is a `why`.
    Tidied {
        id: String,
        why: Option<String>,
    },
    /// The answer to [`Up::Archived`].
    Archived {
        sessions: Vec<Listed>,
        more: bool,
    },
    /// The session is there. Nothing was asked of a model yet.
    Opened {
        run: Run,
        session: Box<Session>,
    },
    Event(Event),
    /// The answer to [`Up::Compare`].
    Compared(Compared),
    /// The answer to [`Up::Bring`].
    Brought(Brought),
    /// The answer to [`Up::Undo`]: nothing was changed if there is a `why`.
    Undone {
        why: Option<String>,
    },
    /// The answer to [`Up::Commit`] and [`Up::Switch`].
    Committed(Committed),
    /// The answer to [`Up::Points`], the oldest first.
    Points(Vec<Point>),
    /// The answer to [`Up::Back`].
    Back(Back),
    /// The answer to [`Up::Restore`]: nothing was changed if there is a `why`.
    Restored {
        why: Option<String>,
    },
    /// The answer to [`Up::Find`].
    Saying(Saying),
    /// The answer to [`Up::Spend`].
    Spending(Spending),
    /// The answer to [`Up::Export`]: nothing was written if there is a `why`.
    Exported {
        why: Option<String>,
    },
    /// A panel to run beside the session.
    Panel(Panel),
    /// All that this panel sees now, in the place of what it saw before.
    Sees {
        panel: String,
        value: Value,
    },
    /// The person's yes to this panel no longer counts. It does not run again.
    Revoked {
        panel: String,
    },
    /// The engine is done: the session is saved and what it ran is stopped. Nothing follows.
    Over {
        code: u8,
        error: Option<String>,
    },
}

/// From the window to the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Up {
    Hello(Hello),
    /// What there is to open.
    Look {
        /// The sessions of this folder; without it, of every one.
        #[serde(serialize_with = "lossy::some_path")]
        folder: Option<PathBuf>,
        most: usize,
    },
    /// How the account of a profile stands.
    Check {
        profile: String,
    },
    /// The worktrees that Skel made, and which of them nobody needs.
    Trees,
    /// The person wants these worktrees removed, each at the commit that they were shown.
    Clear {
        trees: Vec<(String, String)>,
    },
    /// Saves how many tokens the model of a profile can take. It is that profile's own `model`, or
    /// nothing is saved.
    Size {
        profile: String,
        model: String,
        tokens: i64,
    },
    /// What a profile can run beside its own model.
    Models {
        profile: String,
    },
    /// Which model servers run on this device, and what they have.
    Search,
    /// The person wants a profile for this model. One that is there is never replaced.
    Add(Add),
    /// Signs in to the account of a profile, in the person's browser. The login stays with the engine.
    /// It is given up when the window closes the pipe.
    SignIn {
        profile: String,
    },
    /// Saves the key that a profile wants.
    Key {
        profile: String,
        key: Secret,
    },
    /// Signs out of the account of a profile. The person was asked about this kind of login and, where
    /// it has one, this label. If the profile has another one now, nothing is done.
    SignOut {
        profile: String,
        login: Confirms,
        label: Option<String>,
    },
    /// Removes the saved key of a profile. The person was asked about this variable, and if the profile
    /// names another one now, nothing is done.
    Forget {
        profile: String,
        key: String,
    },
    /// Something that the person does with a saved session in the list. One that a process has can only
    /// get another name or place.
    Tidy {
        id: String,
        what: Tidy,
    },
    /// The sessions that were archived.
    Archived {
        most: usize,
    },
    Open(Open),
    Do {
        run: Run,
        request: Request,
    },
    /// What differs in the session's folder since the session began.
    Compare {
        run: Run,
    },
    /// The person wants the work of a session's worktree in the checkout that it came from. `digest`
    /// is that of the [`Apart`] they were shown, so it is a yes to that work and to no other.
    Bring {
        run: Run,
        digest: String,
    },
    /// The person wants these changes of a turn undone, all of them to one file and in the order they
    /// were made.
    Undo {
        run: Run,
        changes: Vec<Change>,
    },
    /// The person wants these files in a commit, just as they were shown.
    Commit {
        run: Run,
        commit: Commit,
    },
    /// The person wants the checkout on another branch. `head` is the commit that they were shown it at.
    Switch {
        run: Run,
        head: String,
        branch: String,
    },
    /// The turns that the session can go back to.
    Points {
        run: Run,
    },
    /// What going back to before this turn would do to the files.
    Back {
        run: Run,
        turn: String,
    },
    /// The person wants those files as they were before the turn. `digest` is that of the [`Back`]
    /// they were shown.
    Restore {
        run: Run,
        turn: String,
        digest: String,
    },
    /// The saved sessions in which the person or the model said these words.
    Find {
        words: String,
    },
    /// What the saved sessions used in the last so many days.
    Spend {
        days: u32,
    },
    /// A saved session as Markdown, in a new file that the person named.
    Export {
        session: String,
        #[serde(serialize_with = "lossy::path")]
        file: PathBuf,
    },
}

/// What the person does with a saved session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tidy {
    /// It is called so in the list. Without a word it is called by what was asked first again.
    Rename(String),
    /// It stands before the others, or no more.
    Pin(bool),
    /// It is out of the list, and nothing of it is lost.
    Archive,
    /// An archived one is in the list again.
    Restore,
    /// All of it goes, for good. The person was asked.
    Delete,
}

/// What differs in the session's folder between the commit it began at and now, whoever changed it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compared {
    /// One for each file, by its whole path.
    pub changes: Vec<Change>,
    /// Files that differ and whose lines are not told: they are no text or too large, a repository of
    /// their own, or not to be read.
    #[serde(serialize_with = "lossy::paths")]
    pub untold: Vec<PathBuf>,
    /// Why nothing could be compared, for the person. The rest is empty then.
    pub fault: Option<String>,
    pub git: Option<GitState>,
    /// The session works in a worktree that Skel can bring its work back from.
    pub apart: Option<Apart>,
    /// What of it can be committed.
    #[serde(default)]
    pub uncommitted: Option<Box<Uncommitted>>,
}

/// How a checkout stands, as `git status` counts it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitState {
    /// The branch, or the short commit of a detached head.
    pub head: String,
    pub detached: bool,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub changed: usize,
    pub untracked: usize,
    pub conflicted: usize,
}

/// The work of a session that has a worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Apart {
    /// The checkout that it would go into, and the branch there.
    #[serde(serialize_with = "lossy::path")]
    pub into: PathBuf,
    pub branch: Option<String>,
    /// Names exactly the work that was compared.
    pub digest: String,
    /// How many files a yes to it changes there. They can be others than [`Compared::changes`]: it is
    /// the work of the whole worktree, without what is there already. 0 if nothing is new. If it is
    /// `blocked`, so many would change.
    pub files: usize,
    /// Why it cannot be brought there now, for the person.
    pub blocked: Option<String>,
}

/// What became of an [`Up::Bring`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brought {
    /// The files are changed in that checkout, and nothing is committed there.
    Done {
        #[serde(serialize_with = "lossy::path")]
        into: PathBuf,
        files: usize,
    },
    /// Nothing there was changed.
    Refused { why: String },
}

/// The worktrees that Skel made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trees {
    /// Those that can go without a loss.
    pub spare: Vec<Tree>,
    /// Those that have to stay, each with the reason.
    pub kept: Vec<(String, String)>,
}

/// A worktree that nobody needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub folder: String,
    /// The repository that it is of.
    pub of: String,
    pub branch: Option<String>,
    pub commit: String,
    pub size: u64,
    /// The files and folders in it that Git ignores, which go with it.
    pub ignored: usize,
}

/// A model that a new profile is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Add {
    /// One of a server on this device, as [`Down::Found`] told it.
    Local { base: String, model: String },
    /// A service that the person picked. It gets their code, and most cost money.
    Service(NewProfile),
}

/// A service that a profile can be written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    ClaudeCode,
    Chatgpt,
    Antigravity,
    Deepseek,
    Openrouter,
    /// Any other, or a server of the person's own.
    Other,
}

/// The profile that the window wants for a service. What it does not need is left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewProfile {
    pub service: Service,
    pub name: Option<String>,
    pub url: Option<String>,
    pub model: Option<String>,
    /// It speaks Chat Completions, and not the Responses API.
    pub chat: bool,
    /// It wants a key. A hosted service always does.
    pub key: bool,
}

impl NewProfile {
    /// One of which nothing more has to be said.
    pub fn of(service: Service) -> Self {
        Self {
            service,
            name: None,
            url: None,
            model: None,
            chat: true,
            key: false,
        }
    }
}

/// A key on its way to the engine. What is printed of a message does not show it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// What became of an [`Up::Add`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Added {
    /// The profile is there, and what the person should know of it.
    Profile { name: String, notes: Vec<String> },
    /// Nothing was written.
    Refused { why: String },
}

/// A model server that runs on this device.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    /// The kind of server that usually has this address.
    pub name: String,
    pub base: String,
    /// The models it has: those that are loaded, or all of them where none is.
    pub models: Vec<Offer>,
    /// It wants a key before it says what it has, which nothing here sends.
    pub wants_key: bool,
}

/// A model that a server on this device has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub id: String,
    /// Whether it is in memory. Not every server says.
    pub loaded: Option<bool>,
    /// The tokens that one request can have, where that is known.
    pub context: Option<i64>,
}

/// The session that the window wants.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open {
    pub profile: String,
    #[serde(serialize_with = "lossy::path")]
    pub folder: PathBuf,
    /// The saved session to go on with; without it, a new one.
    pub resume: Option<String>,
    /// A new session has this model of the provider, in the place of the profile's own. It keeps that
    /// when it is resumed.
    #[serde(default)]
    pub model: Option<String>,
    /// A new session works in a Git worktree of its own, on a new branch that is called after these
    /// words.
    #[serde(default)]
    pub worktree: Option<String>,
    /// A new session begins with what this one had.
    #[serde(default)]
    pub fork: Option<Fork>,
    /// It is only beside the one that it goes on from: it is read-only, and nothing of it is saved.
    #[serde(default)]
    pub aside: bool,
    /// The person confirmed for this session that Claude's usage credits and paid overage are off, as
    /// `--verified-credits-disabled` says it.
    pub team_credits_disabled: bool,
    /// The label of the ChatGPT login whose spending controls the person confirmed for this
    /// session, as `--verified-chatgpt-account` says it.
    pub chatgpt_account: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Home {
    pub profiles: Vec<Profile>,
    /// The services that no profile is for yet.
    #[serde(default)]
    pub offers: Vec<Service>,
    pub sessions: Vec<Listed>,
    /// There are older sessions than these.
    pub more: bool,
    /// There are archived ones.
    #[serde(default)]
    pub archived: bool,
}

/// A profile in Skel's home, as far as its file tells without being checked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub model: Option<String>,
    /// What the provider is called.
    pub provider: Option<String>,
    /// The variable that it wants its key in.
    #[serde(default)]
    pub key: Option<String>,
    /// What has to be confirmed before a session opens.
    pub confirms: Confirms,
    /// Why its file cannot be read.
    pub fault: Option<String>,
}

/// A model that a provider has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Its context in tokens, where that is known.
    pub context: Option<i64>,
    /// The efforts it takes, the least first, each with what is said of it.
    pub efforts: Vec<(String, String)>,
    /// The one it begins with.
    pub effort: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confirms {
    #[default]
    Nothing,
    /// That usage credits are off for the Claude plan.
    TeamCredits,
    /// The spending controls of a ChatGPT login, by its label.
    ChatgptAccount,
}

/// A saved session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    /// What was asked first.
    pub asked: String,
    /// What the person called it.
    #[serde(default)]
    pub name: Option<String>,
    /// The person pinned it. It can be older than those that are listed for their age.
    #[serde(default)]
    pub pinned: bool,
    pub profile: Option<String>,
    #[serde(serialize_with = "lossy::path")]
    pub folder: PathBuf,
    /// When it was last used, in seconds since 1970.
    pub used: u64,
    /// Another process has it now, so it cannot be opened here.
    pub busy: bool,
}

/// A panel as the person approved it. The window looks for none itself and decides on none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Panel {
    pub name: String,
    pub script: String,
    /// All that it sees as it begins: nothing, where it may see nothing.
    pub sees: Value,
}

/// How an account stands. It names nobody: which account it is stays with the engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// This profile has no account that can be asked about. A key it wants is missing if one is
    /// named. If it is `saved`, it is in `.env` in the Skel home, and [`Up::Forget`] can remove it.
    None {
        missing: Option<String>,
        saved: bool,
    },
    /// Signed in, as the profile needs it. The checks at the start of a session still count.
    Ready {
        /// The labels the person can confirm, where the profile asks for one.
        labels: Vec<String>,
    },
    /// The person signs in with this command.
    SignedOut { login: String },
    /// A program that the profile needs is not there. The person gets it with this command.
    NotInstalled { why: String, command: String },
    /// Signed in, to an account that this profile does not take.
    WrongAccount { why: String, login: String },
    /// Paid usage is on for the seat.
    CreditsOn { why: String },
    /// It could not be told.
    Unknown { why: String },
}

/// Writes `message` as one line. The caller flushes.
pub fn write(to: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    to.write_all(&line)
}

/// The next message, or `None` where the other side closed the pipe between two of them. A line
/// that is cut off, longer than `most` or not a message is an error, and no part of it is used.
pub fn read<T: DeserializeOwned>(from: &mut impl BufRead, most: usize) -> io::Result<Option<T>> {
    let mut line = vec![];
    // One more than is taken, for the line's end.
    from.take(most as u64 + 1).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err(match line.len() >= most {
            true => io::Error::new(io::ErrorKind::InvalidData, "a line is too long"),
            false => io::ErrorKind::UnexpectedEof.into(),
        });
    }
    Ok(Some(serde_json::from_slice(&line)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Ask;
    use crate::Change;
    use crate::Edit;
    use crate::Subject;

    fn lines(messages: &[impl Serialize]) -> Vec<u8> {
        let mut bytes = vec![];
        for message in messages {
            write(&mut bytes, message).unwrap();
        }
        bytes
    }

    fn answer() -> Up {
        Up::Do {
            run: Run("r".into()),
            request: Request::Answer {
                id: 7,
                allow: true,
                lasting: false,
                why: None,
            },
        }
    }

    #[test]
    fn messages_come_back_whole_and_in_order() {
        let say = |text: &str| Up::Do {
            run: Run("r".into()),
            request: Request::Say(text.into()),
        };
        let ups = [
            Up::Hello(Hello::new("1")),
            Up::Look {
                folder: Some("/w x".into()),
                most: 3,
            },
            // A line's end in a message is not the end of its line.
            say("a\nb\r\n\u{2028}\"\\ ự 🦀"),
            answer(),
        ];
        let bytes = lines(&ups);
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 4);
        let mut from = &bytes[..];
        for up in &ups {
            assert_eq!(read(&mut from, MOST_UP).unwrap().as_ref(), Some(up));
        }
        assert_eq!(read::<Up>(&mut from, MOST_UP).unwrap(), None);
    }

    #[test]
    fn a_yes_that_is_cut_off_anywhere_is_no_message() {
        let whole = lines(&[answer()]);
        for cut in 1..whole.len() {
            assert!(read::<Up>(&mut &whole[..cut], MOST_UP).is_err(), "{cut}");
        }
        // Without its line's end the JSON is complete, and still not taken.
        assert!(serde_json::from_slice::<Up>(&whole[..whole.len() - 1]).is_ok());
    }

    #[test]
    fn a_line_that_is_too_long_is_refused_without_being_read_on() {
        let whole = lines(&[answer()]);
        let most = whole.len() - 1;
        assert!(read::<Up>(&mut &whole[..], most).unwrap().is_some());
        assert!(read::<Up>(&mut &whole[..], most - 1).is_err());
        let endless = &mut io::BufReader::new(io::repeat(b' '));
        let error = read::<Up>(endless, 1000).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn what_is_not_known_is_refused() {
        for line in [
            "\n",
            "{}\n",
            "null\n",
            "\"interrupt\"\n",
            "{\"approve\":1}\n",
            // No run, one field too many, and a number that is none.
            "{\"do\":{\"request\":\"interrupt\"}}\n",
            "{\"do\":{\"run\":\"r\",\"request\":\"interrupt\",\"force\":true}}\n",
            "{\"do\":{\"run\":\"r\",\"request\":{\"answer\":{\"id\":-1,\"allow\":true,\"lasting\":false,\"why\":null}}}}\n",
            // Two messages on one line.
            "{\"check\":{\"profile\":\"a\"}}{\"check\":{\"profile\":\"b\"}}\n",
        ] {
            assert!(read::<Up>(&mut line.as_bytes(), MOST_UP).is_err(), "{line}");
        }
    }

    #[test]
    fn the_words_on_the_wire_stay_as_they_are() {
        let said = |up: &Up| serde_json::to_string(up).unwrap();
        assert_eq!(
            said(&answer()),
            r#"{"do":{"run":"r","request":{"answer":{"id":7,"allow":true,"lasting":false,"why":null}}}}"#
        );
        assert_eq!(
            said(&Up::Hello(Hello::new("0.1"))),
            r#"{"hello":{"window":14,"version":"0.1"}}"#
        );
        let said = |down: &Down| serde_json::to_string(down).unwrap();
        let down = Down::Event(Event::Withdrawn { id: 7 });
        assert_eq!(said(&down), r#"{"event":{"withdrawn":{"id":7}}}"#);
        let panel = Panel {
            name: "p".into(),
            script: "return []".into(),
            sees: Value::Null,
        };
        assert_eq!(
            said(&Down::Panel(panel)),
            r#"{"panel":{"name":"p","script":"return []","sees":null}}"#
        );
        let (panel, value) = ("p".into(), 1.into());
        assert_eq!(
            said(&Down::Sees { panel, value }),
            r#"{"sees":{"panel":"p","value":1}}"#
        );
        let panel = "p".into();
        assert_eq!(
            said(&Down::Revoked { panel }),
            r#"{"revoked":{"panel":"p"}}"#
        );
    }

    #[test]
    fn what_is_said_of_the_work_stays_as_it_is() {
        let said = |up: &Up| serde_json::to_string(up).unwrap();
        let run = || Run("r".into());
        assert_eq!(
            said(&Up::Compare { run: run() }),
            r#"{"compare":{"run":"r"}}"#
        );
        let digest = "d".to_string();
        assert_eq!(
            said(&Up::Bring { run: run(), digest }),
            r#"{"bring":{"run":"r","digest":"d"}}"#
        );
        let change = || Change {
            path: "/w/a".into(),
            moved_to: None,
            edit: Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into()),
        };
        let changes = vec![change()];
        assert_eq!(
            said(&Up::Undo {
                run: run(),
                changes
            }),
            r#"{"undo":{"run":"r","changes":[{"path":"/w/a","moved_to":null,"edit":{"changed":"@@ -1 +1 @@\n-a\n+b\n"}}]}}"#
        );
        let said = |down: Down| {
            let text = serde_json::to_string(&down).unwrap();
            assert_eq!(serde_json::from_str::<Down>(&text).unwrap(), down);
            text
        };
        let compared = Compared {
            changes: vec![change()],
            untold: vec!["/w/b".into()],
            git: Some(GitState::default()),
            apart: Some(Apart {
                into: "/m".into(),
                branch: Some("main".into()),
                digest: "d".into(),
                files: 2,
                blocked: None,
            }),
            ..Compared::default()
        };
        let text = said(Down::Compared(compared));
        let apart =
            r#""apart":{"into":"/m","branch":"main","digest":"d","files":2,"blocked":null}"#;
        assert!(
            text.starts_with(r#"{"compared":{"changes":[{"path":"/w/a","#) && text.contains(apart),
            "{text}"
        );
        assert_eq!(
            said(Down::Brought(Brought::Done {
                into: "/m".into(),
                files: 2
            })),
            r#"{"brought":{"done":{"into":"/m","files":2}}}"#
        );
        let why = "w".to_string();
        assert_eq!(
            said(Down::Brought(Brought::Refused { why })),
            r#"{"brought":{"refused":{"why":"w"}}}"#
        );
        let undone = |why| said(Down::Undone { why });
        assert_eq!(undone(None), r#"{"undone":{"why":null}}"#);
        assert_eq!(undone(Some("w".into())), r#"{"undone":{"why":"w"}}"#);
    }

    #[test]
    fn what_is_done_with_a_saved_session_stays_as_it_is() {
        let tidy = |what| {
            let up = Up::Tidy {
                id: "t".into(),
                what,
            };
            let text = serde_json::to_string(&up).unwrap();
            assert_eq!(serde_json::from_str::<Up>(&text).unwrap(), up);
            text
        };
        assert_eq!(tidy(Tidy::Delete), r#"{"tidy":{"id":"t","what":"delete"}}"#);
        assert_eq!(
            tidy(Tidy::Rename("a".into())),
            r#"{"tidy":{"id":"t","what":{"rename":"a"}}}"#
        );
        // What is not known is no deletion, nor anything else.
        for what in ["\"erase\"", "{\"delete\":1}", "null"] {
            let line = format!("{{\"tidy\":{{\"id\":\"t\",\"what\":{what}}}}}\n");
            assert!(read::<Up>(&mut line.as_bytes(), MOST_UP).is_err(), "{line}");
        }
    }

    #[test]
    fn a_key_is_on_the_wire_and_in_nothing_that_is_printed() {
        let up = Up::Key {
            profile: "p".into(),
            key: Secret("sk-1".into()),
        };
        assert_eq!(
            serde_json::to_string(&up).unwrap(),
            r#"{"key":{"profile":"p","key":"sk-1"}}"#
        );
        assert!(!format!("{up:?}").contains("sk-1"));
    }

    #[test]
    fn another_version_is_refused_in_words() {
        assert_eq!(Hello::new("1").refusal(), None);
        let other = Hello {
            window: WINDOW + 1,
            version: "9\u{202e}".into(),
        };
        let why = other.refusal().unwrap();
        assert!(why.contains("(9\\u{202e})"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_does_not_lose_the_question() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(OsStr::from_bytes(b"/w/\xff.rs"));
        let down = Down::Event(Event::Ask(Ask {
            id: 1,
            title: "Change this file?".into(),
            subject: Subject::Changes(vec![Change {
                path: odd.clone(),
                moved_to: Some(odd.clone()),
                edit: Edit::Added("x".into()),
            }]),
            facts: vec![],
            lasting: None,
        }));
        let bytes = lines(&[down]);
        let Some(Down::Event(Event::Ask(ask))) = read(&mut &bytes[..], MOST_DOWN).unwrap() else {
            panic!("no question");
        };
        let Subject::Changes(changes) = ask.subject else {
            panic!("no changes");
        };
        assert_eq!(changes[0].path, PathBuf::from("/w/\u{fffd}.rs"));
        let session = Session {
            cwd: odd.clone(),
            file: Some(odd.clone()),
            writable: Some(vec![odd.clone()]),
            instructions: vec![odd],
            ..Session::default()
        };
        let session = serde_json::to_value(&session).unwrap();
        assert_eq!(session["writable"][0], "/w/\u{fffd}.rs");
        assert_eq!(session["instructions"][0], session["file"]);
        // Nor what differs, for the name of one file.
        let compared = Compared {
            untold: vec![OsStr::from_bytes(b"/w/\xff.rs").into()],
            apart: Some(Apart {
                into: OsStr::from_bytes(b"/w/\xff.rs").into(),
                ..Apart::default()
            }),
            ..Compared::default()
        };
        let compared = serde_json::to_value(&compared).unwrap();
        assert_eq!(compared["untold"][0], compared["apart"]["into"]);
    }
}
