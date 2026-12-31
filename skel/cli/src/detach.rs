//! `--detachable`: a session that outlives its terminal.
//!
//! The process the person starts becomes the terminal alone. It starts itself again as the
//! session's own process, in a session of its own where a closed terminal cannot reach it, and
//! shows what that one draws. Each of these processes runs one session, and ends with it.
//!
//! Terminals that come back find it by a socket. The socket is in the folder that every sandbox
//! hides from the commands it runs (`codex_uds`), and only the same user can open that. A command
//! without a sandbox has the person's own rights, and this keeps nothing from it.

use std::io;
use std::io::Read;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::fd::FromRawFd;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;
use std::time::UNIX_EPOCH;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use codex_core_api::ThreadId;
use codex_uds::prepare_shared_daemon_socket_directory;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use skel_tui::Claim;
use skel_tui::Entrance;
use skel_tui::Last;
use skel_tui::Left;
use skel_tui::Visitor;
use skel_tui::WIRE;
use tokio::sync::mpsc;

use crate::Exit;
use crate::config;
use crate::config::Confirmed;
use crate::terminal::Signals;
use crate::terminal::Stop;

/// The hidden first argument of the session's own process.
pub const HOST: &str = "--host";
/// What the session's own process ends with when another one has the session at this moment. That
/// one may be about to end, or to open it to visitors.
pub const AGAIN: u8 = 75;
/// How long either side waits for a word of the other's before they know each other.
const ANSWERS: Duration = Duration::from_secs(5);
/// How long a session may take to end: Core gets ten seconds, and the turn before it three.
const ENDS: Duration = Duration::from_secs(20);
/// The longest first word taken. The prompt of a resume is in it.
const WORD: usize = 16 << 20;

/// `PATH` as the person's shell has it, before this process puts its helpers first.
static PATH: Mutex<Option<std::ffi::OsString>> = Mutex::new(None);
/// The first terminal, of the session's own process.
static FIRST: Mutex<Option<UnixStream>> = Mutex::new(None);

/// Runs before any thread. The session's own process gets its first terminal as its input, which
/// no command may inherit.
pub fn prepare() -> anyhow::Result<()> {
    *lock(&PATH) = std::env::var_os("PATH");
    if std::env::args_os().nth(1).as_deref() != Some(HOST.as_ref()) {
        let comes = |word: std::ffi::OsString| word.as_encoded_bytes().starts_with(b"--visitor=");
        if std::env::args_os().any(comes) {
            crate::terminal::interrupts_end_this();
        }
        return Ok(());
    }
    let null = std::fs::File::open("/dev/null").context("open /dev/null")?;
    // SAFETY: each call takes descriptors that are open, and the new one is owned here alone.
    let stream = unsafe {
        let own = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3);
        ensure!(own >= 0, "no terminal was handed over");
        ensure!(libc::dup2(null.as_raw_fd(), 0) == 0, "let go of the input");
        UnixStream::from(OwnedFd::from_raw_fd(own))
    };
    stream
        .local_addr()
        .context("--host is only for Skel itself")?;
    *lock(&FIRST) = Some(stream);
    Ok(())
}

fn lock<T>(of: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    of.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `PATH` as the person's shell has it.
pub fn path() -> Option<std::ffi::OsString> {
    lock(&PATH).clone()
}

/// Whether this process is a session's own, which has no terminal itself.
pub fn is_host() -> bool {
    lock(&FIRST).is_some()
}

/// The first word on a connection. Both say it in this form whatever their versions are, so that
/// one can always tell the other what is wrong, and stop it.
#[derive(Debug, Serialize, Deserialize)]
struct Hello {
    wire: u32,
    version: String,
    want: Want,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "want", rename_all = "snake_case")]
enum Want {
    Attach(Visit),
    Stop,
    Status,
}

/// How a terminal comes to a session.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Visit {
    pub profile: String,
    /// Another terminal loses the session to this one.
    pub take_over: bool,
    /// Who comes over SSH, and takes the place of their own earlier connection.
    pub visitor: Option<Visitor>,
    /// Said for the person as they come in.
    pub prompt: Option<String>,
    /// What they confirmed of their account. An earlier Skel does not say, which counts as nothing.
    #[serde(default)]
    pub confirmed: Confirmed,
    /// What the person calls this machine when they come over SSH. Only their terminal's side needs
    /// it.
    #[serde(skip)]
    pub via: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Reply {
    wire: u32,
    version: String,
    thread: String,
    profile: String,
    cwd: PathBuf,
    /// Whether a terminal shows it, and when one last came or went, in seconds since 1970. What was
    /// added after the first version has to be left out by one that does not know it.
    #[serde(default)]
    attached: bool,
    #[serde(default)]
    used: u64,
    #[serde(default)]
    provider: Option<String>,
    answer: Answer,
}

impl Reply {
    /// The provider of the session that runs, whatever its profile says by now. An earlier Skel
    /// does not tell it, but took Claude and ChatGPT only from profiles of these names.
    fn provider(&self) -> &str {
        match (&self.provider, self.profile.as_str()) {
            (Some(own), _) => own,
            (None, "claude") => config::CLAUDE,
            (None, "chatgpt") => config::CHATGPT,
            (None, _) => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Welcome,
    /// Another terminal has the session.
    Busy,
    /// The two cannot talk any further.
    OtherWire,
    OtherProfile,
    /// The session ends now. The connection closes when it has.
    Ending,
    /// In answer to [`Want::Status`].
    Runs,
    /// The visitor is in another container than the session, or in a sandbox.
    Refused,
}

/// What the session's own process says on its first terminal's connection, once.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Ready {
    /// It runs, and the connection goes on as that of a terminal.
    Started(String),
    /// The session asked for runs in another process already.
    Elsewhere(String),
}

fn say(to: &mut impl Write, word: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(word)?;
    line.push(b'\n');
    to.write_all(&line)
}

/// One line, and not a byte of what follows it.
fn hear<T: for<'a> Deserialize<'a>>(from: &mut impl Read) -> io::Result<T> {
    let mut line = vec![];
    let mut byte = [0];
    while line.len() < WORD {
        from.read_exact(&mut byte)?;
        if byte == *b"\n" {
            return Ok(serde_json::from_slice(&line)?);
        }
        line.extend(byte);
    }
    Err(io::Error::other("the first word is too long"))
}

/// The sockets of one Skel home.
struct Sockets {
    folder: PathBuf,
    /// The folder is the user's, not the home's, and two homes can hold the same session.
    prefix: String,
}

impl Sockets {
    fn new(home: &Path) -> anyhow::Result<Self> {
        let home = home.canonicalize().context("resolve the Skel home")?;
        let digest = Sha256::digest(home.as_os_str().as_encoded_bytes());
        let folder = prepare_shared_daemon_socket_directory()
            .context("prepare the folder for the session's socket")?;
        Ok(Self {
            folder,
            prefix: format!("skel-{}-", &format!("{digest:x}")[..8]),
        })
    }

    fn of(&self, thread: &ThreadId) -> PathBuf {
        self.folder.join(format!("{}{thread}.sock", self.prefix))
    }

    fn all(&self) -> io::Result<Vec<ThreadId>> {
        let names = std::fs::read_dir(&self.folder)?
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok());
        let ids = names.filter_map(|name| {
            let id = name.strip_prefix(&self.prefix)?.strip_suffix(".sock")?;
            ThreadId::from_string(id).ok()
        });
        Ok(ids.collect())
    }

    /// Whether what is at the name of this session is a socket of this user's that nobody listens
    /// at. Only a refusal says so.
    fn stale(&self, thread: &ThreadId) -> bool {
        let path = self.of(thread);
        let own = std::fs::symlink_metadata(&path).is_ok_and(|file| {
            // SAFETY: it only reads this process's user.
            file.file_type().is_socket() && file.uid() == unsafe { libc::geteuid() }
        });
        own && UnixStream::connect(&path)
            .is_err_and(|err| err.kind() == io::ErrorKind::ConnectionRefused)
    }

    /// Asks the session's process. `None` when there is none.
    fn ask(&self, thread: &ThreadId, want: Want) -> anyhow::Result<Option<(UnixStream, Reply)>> {
        let mut stream = match UnixStream::connect(self.of(thread)) {
            Ok(stream) => stream,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err).context(format!("could not reach session {thread}")),
        };
        // macOS refuses it once the other side has closed, which the read then says.
        let _ = stream.set_read_timeout(Some(ANSWERS));
        let hello = Hello {
            wire: WIRE,
            version: env!("CARGO_PKG_VERSION").into(),
            want,
        };
        // It can end between the two, which is as if it had not been there.
        if say(&mut stream, &hello).is_err() {
            return Ok(None);
        }
        let reply: Reply = match hear(&mut stream) {
            Ok(reply) => reply,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err).context(format!("session {thread} is not responding")),
        };
        ensure!(
            reply.thread == thread.to_string(),
            "another session answered for {thread}"
        );
        ensure!(
            reply.answer != Answer::Refused,
            "session {thread} is running, but this command is in another container or in a \
             sandbox"
        );
        // As above: most answers are the last word on their connection.
        let _ = stream.set_read_timeout(None);
        Ok(Some((stream, reply)))
    }

    /// Asks to be shown the session. The answer says whether it is; `None` when it does not run.
    fn join(&self, thread: &ThreadId, visit: Visit) -> anyhow::Result<Option<(UnixStream, Reply)>> {
        // Another terminal could lose the session to a visit that is refused here. One that starts
        // only after this look was not looked at, so it is not joined either.
        let Some((stream, own)) = self.ask(thread, Want::Status)? else {
            return Ok(None);
        };
        // What it would only say to the visit. With another profile a confirmation would not help,
        // so nobody is asked for one.
        let refusal = match &own {
            own if own.wire != WIRE => Some(Answer::OtherWire),
            own if own.profile != visit.profile => Some(Answer::OtherProfile),
            _ => None,
        };
        if let Some(answer) = refusal {
            return Ok(Some((stream, Reply { answer, ..own })));
        }
        // The session's process checks it too. Here the person is told what is missing.
        visit.confirmed.fits(own.provider())?;
        let Some((stream, reply)) = self.ask(thread, Want::Attach(visit))? else {
            return Ok(None);
        };
        if reply.answer == Answer::Ending {
            ended(thread, stream)?;
            return Ok(None);
        }
        Ok(Some((stream, reply)))
    }
}

/// Whether the session runs in a process of its own.
pub async fn runs(home: &Path, thread: ThreadId) -> anyhow::Result<bool> {
    // Without the folder no session runs. Core's own lock still keeps two from one session.
    let Ok(sockets) = Sockets::new(home) else {
        return Ok(false);
    };
    let asked = tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        match sockets.ask(&thread, Want::Status)? {
            Some((stream, reply)) if reply.answer == Answer::Ending => {
                ended(&thread, stream)?;
                Ok(false)
            }
            asked => Ok(asked.is_some()),
        }
    });
    asked.await?
}

/// A session that runs in a process of its own.
#[derive(Clone, Debug)]
pub struct Runs {
    pub thread: ThreadId,
    pub profile: String,
    pub provider: String,
    pub cwd: PathBuf,
    /// Whether a terminal shows it, and when one last came or went, in seconds since 1970.
    pub attached: bool,
    pub used: u64,
}

/// All that run, whatever their folder, and those whose process gives no answer.
pub async fn running(home: &Path) -> anyhow::Result<(Vec<Runs>, Vec<ThreadId>)> {
    let Ok(sockets) = Sockets::new(home) else {
        return Ok((vec![], vec![]));
    };
    let asked = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let threads = sockets.all()?;
        // All at once: each that hangs takes as long as an answer may.
        let replies: Vec<_> = std::thread::scope(|scope| {
            let sockets = &sockets;
            let ask = |thread| scope.spawn(move || sockets.ask(thread, Want::Status));
            let mut asked = vec![];
            asked.extend(threads.iter().map(ask));
            asked.into_iter().map(|asked| asked.join().ok()).collect()
        });
        let (mut runs, mut silent) = (vec![], vec![]);
        for (thread, reply) in threads.into_iter().zip(replies) {
            match reply {
                Some(Ok(Some((_, reply)))) if reply.answer == Answer::Runs => runs.push(Runs {
                    thread,
                    provider: reply.provider().to_string(),
                    profile: reply.profile,
                    cwd: reply.cwd,
                    attached: reply.attached,
                    used: reply.used,
                }),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => silent.push(thread),
            }
        }
        Ok((runs, silent))
    });
    asked.await?
}

/// The sessions of this home whose socket is there and whose process is not, each with the socket.
pub fn stale(home: &Path) -> anyhow::Result<Vec<(ThreadId, PathBuf)>> {
    let Ok(sockets) = Sockets::new(home) else {
        return Ok(vec![]);
    };
    let mut threads = sockets.all()?;
    threads.retain(|thread| sockets.stale(thread));
    Ok(threads
        .into_iter()
        .map(|thread| (thread, sockets.of(&thread)))
        .collect())
}

/// Removes such a socket. A new process of the session puts its own there under the same lock, so
/// it is looked at once more.
pub fn remove_stale(home: &Path, thread: &ThreadId) -> anyhow::Result<()> {
    let sockets = Sockets::new(home)?;
    let _names = names(&sockets.folder).context("another process holds the folder")?;
    ensure!(sockets.stale(thread), "a process is using it again");
    Ok(std::fs::remove_file(sockets.of(thread))?)
}

/// The sessions with this folder and profile that run without a terminal, and when each last had
/// one, in seconds since 1970.
pub async fn left(home: &Path, cwd: &Path, profile: &str) -> anyhow::Result<Vec<(ThreadId, u64)>> {
    let (mut runs, _) = running(home).await?;
    runs.retain(|own| own.cwd == cwd && own.profile == profile && !own.attached);
    Ok(runs.into_iter().map(|own| (own.thread, own.used)).collect())
}

/// Waits for the end of a session that said that it comes.
fn ended(thread: &ThreadId, mut stream: UnixStream) -> anyhow::Result<()> {
    ensure!(
        closes(&mut stream),
        "session {thread} did not end within {} seconds",
        ENDS.as_secs()
    );
    Ok(())
}

/// Waits until the other side of `stream` has closed it, for as long as a session may take to end.
fn closes(stream: &mut UnixStream) -> bool {
    let deadline = Instant::now() + ENDS;
    let mut rest = [0; 256];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        // It fails only where the other side has closed, and then the read waits for nothing.
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut rest) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return err.kind() == io::ErrorKind::ConnectionReset,
        }
    }
}

/// Shows the session in this terminal if it runs in a process of its own; whether it did.
pub async fn attach(home: &Path, thread: ThreadId, visit: Visit) -> anyhow::Result<bool> {
    let Ok(sockets) = Sockets::new(home) else {
        return Ok(false);
    };
    let profile = visit.profile.clone();
    let via = visit.via.clone();
    let asked = tokio::task::spawn_blocking(move || sockets.join(&thread, visit));
    let Some((stream, reply)) = asked.await?? else {
        return Ok(false);
    };
    match reply.answer {
        Answer::Welcome => {}
        Answer::Busy => bail!(
            "session {thread} is open in another terminal; to move it here, add --take-over after resume"
        ),
        Answer::OtherProfile => bail!(
            "session {thread} is running with --profile {}, not {profile}",
            reply.profile
        ),
        Answer::OtherWire | Answer::Ending | Answer::Runs | Answer::Refused => bail!(
            "session {thread} is running in Skel {}, which this Skel {} cannot show. It keeps running. \
             Open it with that version, or end it with `skel stop {thread}` and resume it here",
            reply.version,
            env!("CARGO_PKG_VERSION")
        ),
    }
    show(home, &thread, stream, via).await?;
    Ok(true)
}

/// Gives this process's terminal to the session at the other end of `stream`.
async fn show(
    home: &Path,
    thread: &ThreadId,
    stream: UnixStream,
    via: Option<String>,
) -> anyhow::Result<()> {
    // The session is there, so what fails from here on is no refusal to begin.
    crate::began();
    let mut signals = Signals::new()?;
    let (done, ended) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("skel-terminal".into())
        .spawn(move || {
            let _ = done.send(skel_tui::attach(stream, via.as_deref()));
        })?;
    let left = tokio::select! {
        left = ended => left.context("the terminal's thread ended")?,
        // The session goes on. Only this terminal leaves it.
        stop = signals.recv() => {
            skel_tui::restore();
            return Err(stop.into_error());
        }
    };
    match left.context("could not start the terminal interface")? {
        Left::Over { code: 0, .. } | Left::Detached => Ok(()),
        Left::Over { code, error } => Err(Exit { code, error }.into()),
        Left::Taken => bail!("the session is open in another terminal now"),
        Left::Vanished => bail!(
            "the session's process ended unexpectedly. Its last output is in {}. `skel resume` \
             continues from what was saved, and asks first if a command was cut off",
            log(home, thread).display()
        ),
    }
}

/// Ends the session's process, as Ctrl-C does an ordinary one. Without `thread`, that of the one
/// session that runs in `folder`.
pub async fn stop(home: &Path, thread: Option<ThreadId>, folder: &Path) -> anyhow::Result<()> {
    let sockets = Sockets::new(home)?;
    let folder = folder.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let thread = match thread {
            Some(thread) => thread,
            None => here(&sockets, &folder)?,
        };
        let Some((stream, _)) = sockets.ask(&thread, Want::Stop)? else {
            bail!("session {thread} is not running in the background");
        };
        ended(&thread, stream)?;
        println!("Stopped session {thread}");
        Ok(())
    })
    .await?
}

/// The one session that runs in `folder`.
fn here(sockets: &Sockets, folder: &Path) -> anyhow::Result<ThreadId> {
    let folder = folder
        .canonicalize()
        .with_context(|| format!("resolve {}", folder.display()))?;
    let mut found = vec![];
    let mut elsewhere = 0;
    for thread in sockets.all()? {
        match sockets.ask(&thread, Want::Status) {
            Ok(Some((_, reply))) if reply.cwd == folder => found.push(thread),
            Ok(Some(_)) => elsewhere += 1,
            // One that does not answer is not a reason to leave the others running.
            Ok(None) | Err(_) => {}
        }
    }
    match found.as_slice() {
        [one] => Ok(*one),
        [] => {
            bail!(
                "no session of this folder is running in the background ({elsewhere} in other folders)"
            )
        }
        more => {
            let ids: Vec<String> = more.iter().map(ToString::to_string).collect();
            bail!(
                "several sessions of this folder are running in the background; name one: {}",
                ids.join(", ")
            )
        }
    }
}

/// Starts the session's own process with this one's arguments, and shows it here. `settled` are
/// those that the command line did not have.
pub async fn launch(
    home: &Path,
    exe: Option<PathBuf>,
    visit: Visit,
    settled: &[String],
) -> anyhow::Result<()> {
    let exe = exe.context("cannot tell where this Skel is")?;
    let (mut mine, theirs) = UnixStream::pair()?;
    let mut host = std::process::Command::new(exe);
    host.arg0("skel")
        .arg(HOST)
        .args(settled)
        .args(std::env::args_os().skip(1))
        .stdin(OwnedFd::from(theirs))
        .stdout(std::process::Stdio::null());
    // Until the session runs, what goes wrong is said here.
    match path() {
        Some(path) => host.env("PATH", path),
        None => host.env_remove("PATH"),
    };
    // SAFETY: `setsid` is async-signal-safe.
    unsafe {
        host.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    let mut child = host
        .spawn()
        .context("could not start the session's own process")?;
    // Else this process would keep the other end open.
    drop(host);
    let first = tokio::task::spawn_blocking(move || match hear::<Ready>(&mut mine) {
        Ok(ready) => {
            if matches!(ready, Ready::Elsewhere(_)) {
                // It has nothing left to do.
                let _ = child.wait();
            }
            Ok((ready, mine))
        }
        // It said what was wrong itself.
        Err(_) => Err(child.wait()),
    });
    let (ready, stream) = match first.await? {
        Ok(ready) => ready,
        Err(status) => {
            let code = status.ok().and_then(|status| status.code()).unwrap_or(1);
            let code = u8::try_from(code).unwrap_or(1);
            return Err(Exit { code, error: None }.into());
        }
    };
    match ready {
        Ready::Started(thread) => {
            let thread = ThreadId::from_string(&thread)?;
            show(home, &thread, stream, visit.via).await
        }
        Ready::Elsewhere(thread) => {
            let thread = ThreadId::from_string(&thread)?;
            if attach(home, thread, visit).await? {
                return Ok(());
            }
            // It has just ended, and is there to be resumed now.
            let code = AGAIN;
            Err(Exit { code, error: None }.into())
        }
    }
}

/// Tells the first terminal that the session it asked for runs in another process.
pub fn elsewhere(thread: &ThreadId) -> anyhow::Result<()> {
    let mut first = lock(&FIRST).take().context("no terminal waits")?;
    say(&mut first, &Ready::Elsewhere(thread.to_string()))?;
    Ok(())
}

fn log(home: &Path, thread: &ThreadId) -> PathBuf {
    home.join("detached").join(format!("{thread}.log"))
}

/// Keeps the names in `folder` as they are while it lives: one process looks whose a file is and
/// removes it, and the next one of the same session puts its own there. `None` when another process
/// holds them for too long, such as one that is stopped.
fn names(folder: &Path) -> Option<std::fs::File> {
    let folder = std::fs::File::open(folder).ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while folder.try_lock().is_err() {
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Some(folder)
}

/// Removes the file at `path` if it is the one with this inode.
fn remove_own(path: &Path, inode: u64) {
    let Some(_names) = path.parent().and_then(names) else {
        return;
    };
    if std::fs::symlink_metadata(path).is_ok_and(|file| file.ino() == inode) {
        let _ = std::fs::remove_file(path);
    }
}

/// A new file for the log. The process that had the session before may still be about to remove its
/// own, which it can tell from this one.
fn new_log(path: &Path) -> anyhow::Result<std::fs::File> {
    let _names = path.parent().and_then(names);
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => {
            return Err(err).context(format!("remove {}", path.display()));
        }
        _ => {}
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("open {}", path.display()))
}

/// A session's own process, as the others see it.
pub struct Host {
    first: Option<UnixStream>,
    provider: String,
    log: PathBuf,
    /// Where the error output goes once the session runs.
    file: std::fs::File,
    entrance: Option<Entrance>,
    socket: Option<Socket>,
    /// Those who asked it to stop. Each waits until its connection closes.
    pub stops: mpsc::UnboundedReceiver<UnixStream>,
    stopped: mpsc::UnboundedSender<UnixStream>,
    waiting: Vec<UnixStream>,
}

/// The file of the socket. It goes with this, unless a later process has put its own there.
struct Socket {
    path: PathBuf,
    inode: u64,
    accepts: tokio::task::JoinHandle<()>,
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.accepts.abort();
        remove_own(&self.path, self.inode);
    }
}

impl Host {
    pub fn new(home: &Path, thread: &ThreadId, provider: String) -> anyhow::Result<Self> {
        let first = lock(&FIRST).take().context("no terminal waits")?;
        let log = log(home, thread);
        std::fs::create_dir_all(home.join("detached"))?;
        let file = new_log(&log)?;
        let (stopped, stops) = mpsc::unbounded_channel();
        Ok(Self {
            first: Some(first),
            provider,
            log,
            file,
            entrance: None,
            socket: None,
            stops,
            stopped,
            waiting: vec![],
        })
    }

    /// Opens the session to its first terminal, and to those that come later.
    pub fn open(
        &mut self,
        home: &Path,
        session: &skel_tui::Session,
        visitor: Option<Visitor>,
        entrance: Entrance,
    ) -> anyhow::Result<()> {
        let provider = self.provider.clone();
        let mut first = self.first.take().context("no terminal waits")?;
        if let Some(visitor) = &visitor {
            ensure!(
                !crate::ssh::came_too_late(home, visitor),
                "the session was opened over a later connection"
            );
            crate::ssh::remember_let_in(home, visitor);
        }
        // Before anyone else can come.
        let claim = entrance.claim(visitor, false);
        // Core holds the session's lock, so no other process runs it: what is left is stale.
        let thread = ThreadId::from_string(&session.thread_id)?;
        let sockets = Sockets::new(home)?;
        let path = sockets.of(&thread);
        let names = names(&sockets.folder);
        match std::fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => {
                return Err(err).context(format!("remove {}", path.display()));
            }
            _ => {}
        }
        let listener = tokio::net::UnixListener::bind(&path)
            .with_context(|| format!("listen at {}", path.display()))?;
        let inode = std::fs::symlink_metadata(&path)?.ino();
        drop(names);
        let porter = Porter {
            reply: Reply {
                wire: WIRE,
                version: env!("CARGO_PKG_VERSION").into(),
                thread: session.thread_id.clone(),
                profile: session.profile.clone(),
                cwd: session.cwd.clone(),
                attached: false,
                used: 0,
                provider: Some(provider),
                answer: Answer::Runs,
            },
            entrance: entrance.clone(),
            home: home.to_path_buf(),
            stopped: self.stopped.clone(),
        };
        self.socket = Some(Socket {
            path,
            inode,
            accepts: tokio::spawn(porter.accept(listener)),
        });
        self.entrance = Some(entrance.clone());
        // The session runs. From here on nothing of this process is seen but what it draws, and
        // its descriptor would keep the person's terminal from closing.
        // SAFETY: both descriptors are open.
        let moved = unsafe { libc::dup2(self.file.as_raw_fd(), 2) };
        ensure!(moved == 2, "move the error output");
        let Claim::Yes(number) = claim else {
            return Ok(());
        };
        if say(&mut first, &Ready::Started(session.thread_id.clone())).is_ok() {
            entrance.attach(first, number, None)?;
        } else if entrance.give_up(number) {
            // The person left while the session started, and nobody took it over meanwhile.
            return Err(Stop::CtrlC.into_error());
        }
        Ok(())
    }

    /// Someone asked for the end. They hear when it has come.
    pub fn stop(&mut self, stream: UnixStream) -> Stop {
        self.waiting.push(stream);
        Stop::Signal("skel stop")
    }

    /// The session is saved and its commands are stopped. The terminal that showed it is told how
    /// it went, and whoever waited for the end can go on.
    /// `whole` says that nothing went wrong on the way out.
    pub fn over(self, last: Option<Last>, code: u8, error: Option<String>, whole: bool) {
        // The session's lock is free now, so a new process can take the name.
        drop(self.socket);
        if let Some(last) = last {
            last.over(code, error);
        }
        // A terminal ends its side once it has heard. One that is stuck is not waited for long.
        let deadline = Instant::now() + ANSWERS;
        while self.entrance.as_ref().is_some_and(Entrance::occupied) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Someone asked for these ends, and was told. Before the session opened nothing went there.
        if (whole && matches!(code, 0 | 130) || self.entrance.is_none())
            && let Ok(own) = self.file.metadata()
        {
            remove_own(&self.log, own.ino());
        }
        drop(self.waiting);
    }
}

/// Answers those who come to the socket.
#[derive(Clone)]
struct Porter {
    reply: Reply,
    entrance: Entrance,
    home: PathBuf,
    stopped: mpsc::UnboundedSender<UnixStream>,
}

impl Porter {
    async fn accept(self, listener: tokio::net::UnixListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                // Too many open files, most likely. It passes.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            };
            let Some(trusted) = trusted(&stream) else {
                continue;
            };
            let own = self.clone();
            // A visitor that says nothing keeps no other one waiting. Where no thread can be had
            // the visitor goes, and the door stays.
            let _ = std::thread::Builder::new()
                .name("skel-visitor".into())
                .spawn(move || {
                    let Ok(stream) = stream.into_std() else {
                        return;
                    };
                    let _ = own.greet(stream, trusted);
                });
        }
    }

    fn greet(self, mut stream: UnixStream, trusted: bool) -> io::Result<()> {
        stream.set_nonblocking(false)?;
        let _ = stream.set_read_timeout(Some(ANSWERS));
        let _ = stream.set_write_timeout(Some(ANSWERS));
        let hello: Hello = hear(&mut stream)?;
        let used = self
            .entrance
            .used()
            .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let answer = |answer| Reply {
            answer,
            attached: self.entrance.attached(),
            used: used.map_or(0, |at| at.as_secs()),
            ..self.reply.clone()
        };
        if !trusted {
            let nothing = Reply {
                profile: String::new(),
                cwd: PathBuf::new(),
                ..answer(Answer::Refused)
            };
            return say(&mut stream, &nothing);
        }
        let visit = match hello.want {
            Want::Status if self.entrance.closed() => return ending(stream, &answer),
            Want::Status => return say(&mut stream, &answer(Answer::Runs)),
            Want::Stop => {
                say(&mut stream, &answer(Answer::Ending))?;
                let _ = self.stopped.send(stream);
                return Ok(());
            }
            Want::Attach(_) if hello.wire != WIRE => {
                return say(&mut stream, &answer(Answer::OtherWire));
            }
            Want::Attach(visit) => visit,
        };
        if visit.profile != self.reply.profile {
            return say(&mut stream, &answer(Answer::OtherProfile));
        }
        // Whoever asks can be an earlier Skel, which does not know that this session needs it. That
        // one shows no more of this answer than the version.
        if visit.confirmed.fits(self.reply.provider()).is_err() {
            let mut refusal = answer(Answer::OtherWire);
            refusal.version += " (newer than this one: the session needs its --verified option, \
                                which this one does not pass on)";
            return say(&mut stream, &refusal);
        }
        let visitor = visit.visitor;
        // An earlier process of the session may have let them in already.
        let late = |own: &Visitor| crate::ssh::came_too_late(&self.home, own);
        if visitor.as_ref().is_some_and(late) {
            return say(&mut stream, &answer(Answer::Busy));
        }
        let again = |own: &Visitor| crate::ssh::was_let_in(&self.home, &own.name);
        let take_over = visit.take_over && !visitor.as_ref().is_some_and(again);
        match self.entrance.claim(visitor.clone(), take_over) {
            Claim::Yes(number) => {
                if let Some(visitor) = &visitor {
                    crate::ssh::remember_let_in(&self.home, visitor);
                }
                let welcomed = say(&mut stream, &answer(Answer::Welcome));
                // They fail where the visitor has left already.
                let _ = stream.set_read_timeout(None);
                let _ = stream.set_write_timeout(None);
                // Also when it left already: it holds the place until its connection is read out.
                self.entrance
                    .attach(stream, number, visit.prompt.filter(|_| welcomed.is_ok()))
            }
            Claim::Busy => say(&mut stream, &answer(Answer::Busy)),
            Claim::Closed => ending(stream, &answer),
        }
    }
}

/// Tells a visitor that the session ends. The connection closes with the process, once the session
/// is saved.
fn ending(mut stream: UnixStream, answer: &dyn Fn(Answer) -> Reply) -> io::Result<()> {
    say(&mut stream, &answer(Answer::Ending))?;
    std::mem::forget(stream);
    Ok(())
}

/// Whether the process at the other end is in no sandbox of ours; `None` when it is not the same
/// user's. The folder already keeps both out. This holds where a command finds another way to the
/// socket.
///
/// It is no wall for a command that may use Unix sockets, by the user's setting or on macOS with the
/// network: a service that starts programs for it, such as systemd or tmux, gives it the rights of
/// one without a sandbox.
fn trusted(stream: &tokio::net::UnixStream) -> Option<bool> {
    let peer = stream.peer_cred().ok()?;
    // SAFETY: it only reads this process's user.
    if peer.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        // A sandboxed command has namespaces of its own.
        let same = |pid: i32, space: &str| {
            let of = |who: &str| std::fs::read_link(format!("/proc/{who}/ns/{space}")).ok();
            let own = of("self");
            own.is_some() && own == of(&pid.to_string())
        };
        let pid = peer.pid();
        Some(pid.is_some_and(|pid| same(pid, "user") && same(pid, "pid")))
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::c_char;
        use std::ffi::c_int;
        unsafe extern "C" {
            // Not in a header of the system's, but there since its first sandbox.
            fn sandbox_check(pid: c_int, operation: *const c_char, kind: c_int, ...) -> c_int;
        }
        // Without an operation it says whether the process is in a sandbox at all, or gone.
        // SAFETY: it takes no operation, and so reads nothing of ours.
        let boxed = |pid: c_int| unsafe { sandbox_check(pid, std::ptr::null(), 0) } != 0;
        // Where all of Skel is in one, a visitor in it is no command's.
        // SAFETY: it only reads the number of this process.
        let own = || boxed(unsafe { libc::getpid() });
        Some(peer.pid().is_some_and(|pid| !boxed(pid) || own()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_session_tells_its_provider_and_an_earlier_one_by_its_name() {
        let reply = |profile: &str, provider: Option<&str>| {
            let mut own = serde_json::json!({
                "wire": WIRE, "version": "1", "thread": "t", "profile": profile, "cwd": "/",
                "answer": "runs",
            });
            if let Some(provider) = provider {
                own["provider"] = provider.into();
            }
            serde_json::from_value::<Reply>(own).unwrap()
        };
        let credits = Confirmed {
            credits: true,
            account: false,
        };
        for (profile, provider, needs) in [
            ("opus", Some("claude_code"), true),
            ("claude", None, true),
            // The name of a profile that names something else.
            ("claude", Some("llama"), false),
            ("opus", None, false),
        ] {
            let own = reply(profile, provider);
            assert_eq!(credits.fits(own.provider()).is_ok(), needs, "{own:?}");
            let nothing = Confirmed::default().fits(own.provider());
            assert_eq!(nothing.is_ok(), !needs, "{own:?}");
        }
        assert_eq!(reply("chatgpt", None).provider(), config::CHATGPT);
    }

    /// A session that runs, with its socket in a folder of its own.
    struct Running {
        ui: skel_tui::Ui,
        porter: Porter,
        sockets: Sockets,
        thread: ThreadId,
        _folder: tempfile::TempDir,
    }

    impl Running {
        fn new(profile: &str, provider: &str) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let thread = ThreadId::new();
            let session = skel_tui::Session {
                cwd: folder.path().into(),
                ..Default::default()
            };
            let ui = skel_tui::host(session, |_| {}).unwrap();
            let porter = Porter {
                reply: Reply {
                    wire: WIRE,
                    version: "2".into(),
                    thread: thread.to_string(),
                    profile: profile.into(),
                    cwd: folder.path().into(),
                    attached: false,
                    used: 0,
                    provider: Some(provider.into()),
                    answer: Answer::Runs,
                },
                entrance: ui.entrance(),
                home: folder.path().into(),
                stopped: mpsc::unbounded_channel().0,
            };
            // A name without a prefix: macOS takes 103 bytes for the whole path, and its folder for
            // temporary files is long.
            let sockets = Sockets {
                folder: folder.path().into(),
                prefix: String::new(),
            };
            Self {
                ui,
                porter,
                sockets,
                thread,
                _folder: folder,
            }
        }

        /// The session's answer to this first word, whatever a terminal's side checks itself.
        fn hears(&self, want: serde_json::Value) -> (UnixStream, Reply) {
            let (mut mine, theirs) = UnixStream::pair().unwrap();
            let hello = serde_json::json!({"wire": WIRE, "version": "1", "want": want});
            say(&mut mine, &hello).unwrap();
            self.porter.clone().greet(theirs, true).unwrap();
            let reply = hear(&mut mine).unwrap();
            (mine, reply)
        }

        /// Lets this many come to its socket, one after the other.
        fn opens(&self, visits: usize) -> std::thread::JoinHandle<()> {
            let listener =
                std::os::unix::net::UnixListener::bind(self.sockets.of(&self.thread)).unwrap();
            let porter = self.porter.clone();
            std::thread::spawn(move || {
                for _ in 0..visits {
                    let (stream, _) = listener.accept().unwrap();
                    porter.clone().greet(stream, true).unwrap();
                }
            })
        }
    }

    const NEITHER: Confirmed = Confirmed {
        credits: false,
        account: false,
    };
    const CREDITS: Confirmed = Confirmed {
        credits: true,
        account: false,
    };
    const ACCOUNT: Confirmed = Confirmed {
        credits: false,
        account: true,
    };

    #[test]
    fn a_session_itself_refuses_a_terminal_without_its_confirmation() {
        // As an earlier Skel says it.
        let earlier = serde_json::json!({
            "want": "attach", "profile": "own", "take_over": true, "visitor": null, "prompt": null,
        });
        let says = |confirmed| {
            serde_json::to_value(Want::Attach(Visit {
                profile: "own".into(),
                take_over: true,
                confirmed,
                ..Default::default()
            }))
            .unwrap()
        };
        for (provider, needs) in [(config::CLAUDE, CREDITS), (config::CHATGPT, ACCOUNT)] {
            let session = Running::new("own", provider);
            let entrance = session.ui.entrance();
            let other = if needs == CREDITS { ACCOUNT } else { CREDITS };
            for want in [earlier.clone(), says(NEITHER), says(other)] {
                let (_stream, reply) = session.hears(want);
                assert_eq!(reply.answer, Answer::OtherWire, "{provider}");
                assert!(reply.version.contains("--verified"), "{}", reply.version);
                assert!(!entrance.attached(), "it has the session");
            }
            let (_stream, reply) = session.hears(says(needs));
            assert_eq!(reply.answer, Answer::Welcome, "{provider}");
            assert!(entrance.attached());
        }
        // No other session needs one, so an earlier Skel comes in as ever.
        let session = Running::new("own", "llama");
        let (_stream, reply) = session.hears(earlier);
        assert_eq!(reply.answer, Answer::Welcome);
    }

    #[test]
    fn a_terminal_joins_with_what_the_session_needs() {
        for (provider, confirmed) in [
            (config::CLAUDE, CREDITS),
            (config::CHATGPT, ACCOUNT),
            ("llama", NEITHER),
        ] {
            let session = Running::new("own", provider);
            let visits = session.opens(2);
            let visit = Visit {
                profile: "own".into(),
                confirmed,
                ..Default::default()
            };
            let joined = session.sockets.join(&session.thread, visit).unwrap();
            let (_stream, reply) = joined.expect("it runs");
            assert_eq!(reply.answer, Answer::Welcome, "{provider}");
            visits.join().unwrap();
        }
    }

    #[test]
    fn a_terminal_does_not_join_a_session_that_it_could_not_look_at() {
        let session = Running::new("own", "llama");
        let path = session.sockets.of(&session.thread);
        let listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        // It was not there for the first look, and is for whatever comes next.
        let first = std::thread::spawn(move || {
            drop(listener.accept().unwrap());
            listener
        });
        let visit = Visit {
            profile: "own".into(),
            ..Default::default()
        };
        let joined = session.sockets.join(&session.thread, visit).unwrap();
        assert!(joined.is_none(), "it joined");
        let listener = first.join().unwrap();
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "it came a second time");
    }

    #[test]
    fn a_process_removes_only_its_own_log() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("session.log");
        let inode = |file: &std::fs::File| file.metadata().unwrap().ino();
        let ends = new_log(&path).unwrap();
        let next = new_log(&path).unwrap();
        remove_own(&path, inode(&ends));
        assert!(path.exists(), "it removed its successor's log");
        remove_own(&path, inode(&next));
        assert!(!path.exists());
    }

    #[test]
    fn only_a_socket_that_nobody_listens_at_is_stale() {
        let folder = tempfile::tempdir().unwrap();
        let sockets = Sockets {
            folder: folder.path().into(),
            prefix: String::new(),
        };
        let bind = |thread| std::os::unix::net::UnixListener::bind(sockets.of(thread)).unwrap();
        let [live, ended, file, link, none] = [(); 5].map(|()| ThreadId::new());
        let _listener = bind(&live);
        drop(bind(&ended));
        std::fs::write(sockets.of(&file), "").unwrap();
        std::os::unix::fs::symlink(sockets.of(&ended), sockets.of(&link)).unwrap();
        for (thread, stale) in [
            (live, false),
            (ended, true),
            (file, false),
            (link, false),
            (none, false),
        ] {
            assert_eq!(sockets.stale(&thread), stale);
        }
    }

    #[test]
    fn names_stay_while_another_process_looks_at_them() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("session.sock");
        std::fs::write(&path, "").unwrap();
        let inode = path.metadata().unwrap().ino();
        let held = names(folder.path()).unwrap();
        let removes = std::thread::spawn({
            let path = path.clone();
            move || remove_own(&path, inode)
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(path.exists(), "it was removed while the names were held");
        drop(held);
        removes.join().unwrap();
        assert!(!path.exists());
    }
}
