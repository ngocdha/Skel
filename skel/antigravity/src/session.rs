//! One `agy` process that serves a conversation with Skel's prompt and tools.
//!
//! `flow.rs` decides, and this file runs the process in a private folder, with a socket for the
//! tools. How `agy` is spoken to is partly learned from T3 Code (MIT, Copyright (c) 2026 T3 Tools
//! Inc.), see NOTICE.
use crate::bridge;
pub use crate::flow::CUT_OFF;
pub use crate::flow::EMPTY;
pub use crate::flow::FAILED;
pub use crate::flow::FILTERED;
pub use crate::flow::FOREIGN;
use crate::flow::Flow;
pub use crate::flow::Limit;
pub use crate::flow::NO_EFFORT;
pub use crate::flow::NO_MODEL;
pub use crate::flow::OVERLOADED;
use crate::flow::Out;
pub use crate::flow::SIGNED_OUT;
pub use crate::flow::Step;
pub use crate::flow::TIER;
pub use crate::flow::TOO_LONG;
pub use crate::flow::Usage;
pub use crate::flow::VERIFY;
pub use crate::flow::VERSION;
pub use crate::flow::WRONG;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use codex_claude_code::arguments::Check;
use codex_claude_code::process;
use codex_claude_code::process::Group;
use codex_claude_code::protocol::unique_json;
use codex_claude_code::session::Piece;
use codex_claude_code::session::Request;
use serde_json::Value;
use serde_json::json;
use std::collections::BTreeMap;
use std::collections::VecDeque;
use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;
use tempfile::TempDir;

const MAX_LINE: u64 = 8 * 1024 * 1024;
/// It unpacks its own files into an empty home first.
const OPEN_LIMIT: Duration = Duration::from_secs(60);
/// `agy` gives a silent request up after five minutes and asks again.
const IDLE_LIMIT: Duration = Duration::from_secs(360);
const EXIT_LIMIT: Duration = Duration::from_secs(1);
const QUOTA_LIMIT: Duration = Duration::from_secs(20);
/// How long `agy` has to be silent before a call counts as later than its words.
const SETTLE: Duration = Duration::from_millis(50);
/// The longest wait for that.
const SETTLE_LIMIT: Duration = Duration::from_millis(500);

/// How to start `agy`, and what it is given.
#[derive(Clone, Debug)]
pub struct Program {
    /// `agy` itself.
    pub path: PathBuf,
    /// Skel, which `agy` starts as its tool server with [`bridge::ARGUMENT`].
    pub tools: PathBuf,
    /// Where the private folders go. No command in a sandbox may read or write there.
    pub folders: PathBuf,
}

/// Nobody has installed it where Skel looks.
#[derive(Debug)]
pub struct Missing;

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("agy is not installed")
    }
}

impl std::error::Error for Missing {}

/// Where `agy` is: where Google's installer puts it, or on `PATH`.
pub fn find(home: &Path, path: Option<&std::ffi::OsStr>) -> Result<PathBuf, Missing> {
    let runs = |own: &PathBuf| {
        own.is_absolute()
            && own
                .metadata()
                .is_ok_and(|own| own.is_file() && own.permissions().mode() & 0o111 != 0)
    };
    std::iter::once(home.join(".local/bin/agy"))
        .chain(
            path.into_iter()
                .flat_map(std::env::split_paths)
                .map(|folder| folder.join("agy")),
        )
        .find(runs)
        .ok_or(Missing)
}

/// How much of a plan's window is left.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// From 0 to 1.
    pub left: f64,
    /// As the service writes it, in RFC 3339.
    pub resets_at: Option<String>,
}

/// The windows of the plan that Gemini's models share.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quota {
    pub five_hours: Option<Window>,
    pub week: Option<Window>,
}

/// A home and a folder of `agy`'s own. It finds nothing there but what Skel wrote, and everything
/// that it writes, its copy of the conversation too, goes with them.
struct Place {
    folder: TempDir,
    /// Held for as long as the session is there, so that another one leaves its folder alone.
    _lock: File,
}

const PREFIX: &str = "session-";
const LOCK: &str = "lock";
/// A folder that is younger may be about to get its lock.
const SETTLED: Duration = Duration::from_secs(60);

/// Removes the folders in `all` that sessions left as they were killed. The conversation is in them.
fn sweep(all: &Path) {
    let own = |path: &Path| {
        let entry = path.symlink_metadata().ok()?;
        let age = entry.modified().ok()?.elapsed().ok()?;
        let mine = entry.is_dir() && entry.uid() == nix::unistd::getuid().as_raw();
        (mine && age > SETTLED).then_some(())
    };
    for entry in std::fs::read_dir(all).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with(PREFIX)
            && own(&path).is_some()
            && path.join(LOCK).is_file()
            && let Ok(lock) = File::open(path.join(LOCK))
            && lock.try_lock().is_ok()
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

impl Place {
    fn new(all: &Path) -> Result<Self> {
        let private = std::fs::Permissions::from_mode(0o700);
        std::fs::create_dir_all(all)?;
        std::fs::set_permissions(all, private.clone())?;
        sweep(all);
        let folder = tempfile::Builder::new()
            .prefix(PREFIX)
            .permissions(private)
            .tempdir_in(all)?;
        let lock = File::create(folder.path().join(LOCK))?;
        lock.lock()?;
        let own = Self {
            folder,
            _lock: lock,
        };
        // `agy` can pay with AI credits once the quota is used up, unless this says no.
        let settings = json!({"useG1Credits": false});
        own.write("home/antigravity-cli/settings.json", &settings.to_string())?;
        // `agy` looks for rules and hooks up to the top of a repository, so this is one.
        std::fs::create_dir_all(own.empty().join(".git/objects"))?;
        std::fs::create_dir(own.empty().join(".git/refs"))?;
        own.write("empty/.git/HEAD", "ref: refs/heads/main\n")?;
        Ok(own)
    }

    fn home(&self) -> PathBuf {
        self.folder.path().join("home")
    }

    fn empty(&self) -> PathBuf {
        self.folder.path().join("empty")
    }

    /// What no other session's folder is called.
    fn tag(&self) -> String {
        let name = self.folder.path().file_name().unwrap_or_default();
        name.to_string_lossy().replace(PREFIX, "")
    }

    fn socket(&self) -> PathBuf {
        self.folder.path().join("tools")
    }

    fn write(&self, name: &str, text: &str) -> Result<()> {
        let path = self.folder.path().join(name);
        std::fs::create_dir_all(path.parent().context("no folder")?)?;
        Ok(std::fs::write(path, text)?)
    }
}

/// `agy` with the login that it keeps itself, and nothing else of the person's environment: no
/// key, and no setting that would lead it elsewhere.
fn command(program: &Path, folder: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear().current_dir(folder);
    // The last two lead to the keyring, where it has its login on Linux.
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "TMPDIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
    ] {
        if let Some(own) = std::env::var_os(name) {
            cmd.env(name, own);
        }
    }
    cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
        // Otherwise it replaces itself under a running session.
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1");
    cmd
}

/// What the person's plan has left. No model is asked. It fails if they are signed out.
pub fn quota(program: &Path, stop: &AtomicBool) -> Result<Quota> {
    // Skel may end before it does, so it gets no folder that somebody would have to remove.
    let mut cmd = command(program, Path::new("/"));
    // This one takes no home of Skel's, and reads the person's settings. It starts no agent.
    cmd.args(["--no-server", "usage", "--json"]);
    let (said, _, success) = process::run_to_end(&mut cmd, b"", stop, QUOTA_LIMIT)?;
    if !success {
        // It says so on stderr, which is not read, and has no other failure of its own here.
        bail!(SIGNED_OUT);
    }
    read_quota(&said)
}

fn read_quota(said: &[u8]) -> Result<Quota> {
    let said: Value = serde_json::from_slice(said).context("the quota could not be read")?;
    let groups = said["command"]["data"]["groups"].as_array();
    let windows = groups.context("the quota could not be read")?;
    let windows = windows.iter().flat_map(|own| own["buckets"].as_array());
    let window = |id: &str| {
        let own = windows.clone().flatten().find(|own| own["id"] == id)?;
        Some(Window {
            left: own["remaining_fraction"].as_f64()?,
            resets_at: own["reset_time"].as_str().map(str::to_owned),
        })
    };
    Ok(Quota {
        five_hours: window("gemini-5h"),
        week: window("gemini-weekly"),
    })
}

enum From {
    Agy(Vec<u8>),
    Joined(usize, UnixStream),
    Tools(usize, Vec<u8>),
    Ended,
}

pub struct Session {
    // Dropped in this order: the process ends before its folder goes.
    input: Option<mpsc::Sender<Vec<u8>>>,
    lines: mpsc::Receiver<From>,
    /// What came while words were waited for, oldest first.
    later: VecDeque<From>,
    tools: BTreeMap<usize, (UnixStream, mpsc::Sender<Vec<u8>>)>,
    _group: Group,
    _place: Place,
    flow: Flow,
}

/// Sends the lines of `from` as they come, until it ends or has one that is too long.
fn read(from: impl Read, mut send: impl FnMut(Vec<u8>) -> bool) {
    let mut from = BufReader::new(from);
    loop {
        let mut line = Vec::new();
        match from.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(_) if line.ends_with(b"\n") => {}
            _ => return,
        }
        if !send(line) {
            return;
        }
    }
}

/// The lines of `agy`'s that it wrote before a call that has just come. Words and calls take different
/// ways, and a call can be the faster one. Anything else goes to `later`.
fn said_before(lines: &mpsc::Receiver<From>, later: &mut VecDeque<From>) -> VecDeque<Vec<u8>> {
    let end = Instant::now() + SETTLE_LIMIT;
    let mut said = VecDeque::new();
    while let Some(left) = end.checked_duration_since(Instant::now())
        && let Ok(line) = lines.recv_timeout(left.min(SETTLE))
    {
        match line {
            From::Agy(line) => said.push_back(line),
            other => later.push_back(other),
        }
    }
    said
}

/// Writes what it is sent from a thread of its own, so that who stops reading can't block a stop.
fn writer(mut to: impl Write + Send + 'static) -> mpsc::Sender<Vec<u8>> {
    let (sends, lines) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for line in lines {
            if to.write_all(&line).and_then(|()| to.flush()).is_err() {
                break;
            }
        }
    });
    sends
}

impl Session {
    pub fn open(program: &Program, request: &Request, stop: &AtomicBool) -> Result<Self> {
        ensure!(!stop.load(Ordering::SeqCst), "interrupted");
        let place = Place::new(&program.folders)?;
        // No tools named, and none of its own either. Tools of a server are left.
        let agent = format!(
            "---\nname: {name}\ndescription: Skel\nmainAgent: true\nsubagent: false\nexcludeDefaultComponents: true\ntools: []\n---\n{}\n",
            request.system,
            name = crate::flow::AGENT,
        );
        place.write("empty/.agents/agents/skel.md", &agent)?;
        let eager: serde_json::Map<_, _> = crate::flow::plain(&request.tools)
            .iter()
            .filter_map(|tool| Some((tool["name"].as_str()?.to_owned(), json!({"eager": true}))))
            .collect();
        let servers = json!({"mcpServers": {crate::flow::SERVER: {
            "command": program.tools,
            "args": [bridge::ARGUMENT, place.socket()],
            // A call waits for as long as the person takes to allow it.
            "timeoutSeconds": -1,
            "tools": eager,
        }}});
        place.write("home/config/mcp_config.json", &servers.to_string())?;
        let listener = UnixListener::bind(place.socket())
            .context("the path of the Skel home is too long for a socket")?;

        let mut cmd = command(&program.path, &place.empty());
        cmd.args(["acp", "--disable-telemetry", "--agent", crate::flow::AGENT]);
        cmd.arg("--gemini-dir").arg(place.home());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut group = Group::spawn(&mut cmd)?;
        let stdin = group.child.stdin.take().context("child has no stdin")?;
        let stdout = group.child.stdout.take().context("child has no stdout")?;
        let input = writer(stdin);
        let (incoming, lines) = mpsc::channel();
        let own = incoming.clone();
        std::thread::spawn(move || {
            read(stdout, |line| own.send(From::Agy(line)).is_ok());
            let _ = own.send(From::Ended);
        });
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().flatten().enumerate() {
                let Ok(writes) = stream.try_clone() else {
                    continue;
                };
                // Nobody listens once the session is over, and its end connects to say so.
                if incoming.send(From::Joined(n, writes)).is_err() {
                    return;
                }
                let own = incoming.clone();
                std::thread::spawn(move || {
                    read(stream, |line| own.send(From::Tools(n, line)).is_ok());
                });
            }
        });
        let folder = place.empty();
        let mut session = Self {
            input: Some(input),
            lines,
            later: VecDeque::new(),
            tools: BTreeMap::new(),
            _group: group,
            flow: Flow::new(request, &folder.to_string_lossy(), &place.tag()),
            _place: place,
        };
        session.write()?;
        while !session.flow.idle() {
            session.advance(stop, &|_, _| Ok(()), &mut |_| {})?;
        }
        Ok(session)
    }

    /// Whether the request carries on from what this process already holds.
    pub fn continues(&self, request: &Request) -> bool {
        self.flow.continues(request)
    }

    /// Run until `agy` calls a tool or has answered. After an error the process must be dropped.
    pub fn step(
        &mut self,
        request: &Request,
        stop: &AtomicBool,
        check: Check,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Step> {
        self.flow.begin(request)?;
        self.write()?;
        let mut step = self.flow.called(check)?;
        self.write()?;
        loop {
            if let Some(step) = step {
                return Ok(step);
            }
            step = self.advance(stop, check, on_piece)?;
        }
    }

    fn write(&mut self) -> Result<()> {
        for out in self.flow.take() {
            let (to, line) = match &out {
                Out::Agy(line) => (None, line),
                Out::Tools(to, line) => (Some(to), line),
            };
            let mut line = serde_json::to_vec(line)?;
            line.push(b'\n');
            match to {
                None => {
                    let input = self.input.as_ref();
                    let sent = input.and_then(|input| input.send(line).ok());
                    sent.context("agy stopped")?;
                }
                // One that is gone asks for nothing more.
                Some(to) => {
                    if let Some((_, own)) = self.tools.get(to) {
                        let _ = own.send(line);
                    }
                }
            }
        }
        Ok(())
    }

    fn advance(
        &mut self,
        stop: &AtomicBool,
        check: Check,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Option<Step>> {
        let limit = match self.flow.answering() {
            true => IDLE_LIMIT,
            false => OPEN_LIMIT,
        };
        let end = Instant::now() + limit;
        let line = loop {
            ensure!(!stop.load(Ordering::SeqCst), "interrupted");
            ensure!(Instant::now() < end, "timed out");
            if let Some(line) = self.later.pop_front() {
                break line;
            }
            match self.lines.recv_timeout(Duration::from_millis(25)) {
                Ok(line) => break line,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("agy stopped"),
            }
        };
        let parsed = |line: &[u8]| unique_json(line).ok().context("bad event");
        let step = match line {
            From::Agy(line) => self.flow.receive(&parsed(&line)?, on_piece)?,
            From::Tools(n, line) => {
                let call = parsed(&line)?;
                let mut said = VecDeque::new();
                if call["method"] == "tools/call" && self.flow.answering() {
                    said = said_before(&self.lines, &mut self.later);
                }
                let mut step = None;
                while step.is_none()
                    && let Some(own) = said.pop_front()
                {
                    step = self.flow.receive(&parsed(&own)?, on_piece)?;
                }
                if step.is_some() {
                    // The answer was over without the call, which waits for the next step.
                    self.later.push_front(From::Tools(n, line));
                    for own in said.into_iter().rev() {
                        self.later.push_front(From::Agy(own));
                    }
                    step
                } else {
                    self.flow.serve(n, &call, check)?
                }
            }
            From::Joined(n, stream) => {
                let writes = writer(stream.try_clone()?);
                self.tools.insert(n, (stream, writes));
                None
            }
            From::Ended => bail!("agy stopped"),
        };
        self.write()?;
        Ok(step)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Let it finish a login refresh it may be saving. It exits once its input ends.
        self.input = None;
        let end = Instant::now() + EXIT_LIMIT;
        while let Some(left) = end.checked_duration_since(Instant::now())
            && !matches!(self.lines.recv_timeout(left), Ok(From::Ended) | Err(_))
        {}
        // The thread that waits for connections ends with the next one.
        for (_, (own, _)) in std::mem::take(&mut self.tools) {
            let _ = own.shutdown(std::net::Shutdown::Both);
        }
        let (_, nobody) = mpsc::channel();
        self.lines = nobody;
        let _ = UnixStream::connect(self._place.socket());
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
