//! `skel --ssh HOST`: a session on another machine, in this terminal.
//!
//! Everything of it is there: Skel itself, its profiles, its credentials and what it saves. Here
//! only the person's own `ssh` runs. The session is one that can detach, so a lost connection
//! leaves it running, and the next one comes back to it.
//!
//! This side chooses the session's ID before it connects. The same command is then right whatever
//! became of the last one: it shows the session if it runs, resumes it if it was saved and starts
//! it if it was neither. No connection carries a prompt, so none can be sent twice.
//!
//! The waits between two tries, and that only a session which was reached is tried again, follow
//! [herdr](https://github.com/herdrdev/herdr) at `fc0f99a`.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use codex_core_api::ThreadId;
use skel_tui::Visitor;
use tokio::process::Command;
use uuid::Uuid;

use crate::Exit;
use crate::alert::hide_credentials;
use crate::detach;
use crate::terminal::Outcome;
use crate::terminal::Signals;
use crate::terminal::Stop;
use crate::terminal::complain;

/// What `ssh` ends with when it failed itself. Skel never ends with it.
const FAILED: i32 = 255;
const FIRST: Duration = Duration::from_millis(500);
const LONGEST: Duration = Duration::from_secs(120);
/// A connection that held this long makes the next wait short again.
const STEADY: Duration = Duration::from_secs(60);
/// Where `ssh` cannot say that it is past the login, a connection that held this long was.
const PAST_LOGIN: Duration = Duration::from_secs(30);
/// How soon `ssh` ends when it is interrupted.
const AT_ONCE: Duration = Duration::from_secs(2);
/// The variable that names the file by which `ssh` says that it is past the login.
const REACHED: &str = "SKEL_SSH_REACHED";

/// Finds Skel on the other machine and becomes it. A command over SSH gets a short `PATH`, so the
/// folders that `cargo` and the release notes put it in are looked through too. The text has no
/// quote, backslash or `!`, which shells read in different ways. Skel says itself what Ctrl+C means
/// from its start on, and the `trap` does until then: a program that a signal ends has the status of a
/// lost connection for `ssh`. The login shell becomes this one for the same reason. One that waits
/// for it, as dash and zsh can, gets Ctrl+C too and ends by it, whatever Skel ended with.
const FIND: &str = r#"trap "exit 130" INT; for skel in "$(command -v skel)" "$HOME/.local/bin/skel" "$HOME/.cargo/bin/skel" /opt/homebrew/bin/skel /usr/local/bin/skel; do if [ -f "$skel" ] && [ -x "$skel" ]; then exec "$skel" "$@"; fi; done; echo "skel: could not find skel on this machine, in PATH or the usual folders" >&2; exit 127"#;

/// What to run there.
#[derive(Clone, Debug, Default)]
pub struct Remote {
    pub host: String,
    /// Without one the Skel there takes a profile by its own rules.
    pub profile: Option<String>,
    pub cd: Option<PathBuf>,
    pub worktree: Option<String>,
    pub codex_defaults: bool,
    pub read_only: bool,
    pub ceilings: crate::budget::Asked,
    pub team_credits_disabled: bool,
    pub chatgpt_account: Option<String>,
    pub resume: Resume,
    pub confirm_legacy_route: bool,
    pub take_over: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resume {
    /// A new session.
    #[default]
    No,
    Latest,
    Thread(ThreadId),
}

/// A host as the person writes it for `ssh`. One that starts with `-` would be an option.
fn known(host: &str) -> anyhow::Result<()> {
    ensure!(
        !host.is_empty()
            && !host.starts_with('-')
            && !host.chars().any(|c| c.is_whitespace() || c.is_control()),
        "{host:?} is not a valid host name"
    );
    Ok(())
}

/// `word` as one word for the login shell of the other machine. That can be fish, in which a
/// backslash and a quote mean something between quotes too, or csh, which looks for `!` there.
fn quoted(word: &str) -> anyhow::Result<String> {
    ensure!(
        !word.chars().any(char::is_control),
        "{word:?} cannot be sent to another machine, because it contains control characters"
    );
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:,@+".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Ok(word.to_string());
    }
    let mut out = String::new();
    let mut run = String::new();
    let end = |run: &mut String, out: &mut String| {
        if !run.is_empty() {
            out.push_str(&format!("'{run}'"));
            run.clear();
        }
    };
    for c in word.chars() {
        if matches!(c, '\'' | '\\' | '!') {
            end(&mut run, &mut out);
            out.extend(['\\', c]);
        } else {
            run.push(c);
        }
    }
    end(&mut run, &mut out);
    Ok(if out.is_empty() { "''".into() } else { out })
}

impl Remote {
    /// The arguments of the Skel there, for the session `thread` and this visitor. Each value is
    /// one word with its option, so that none is taken for an option itself.
    fn arguments(
        &self,
        thread: ThreadId,
        visitor: Uuid,
        visit: u32,
    ) -> anyhow::Result<Vec<String>> {
        let mut out = vec!["--detachable".to_string()];
        if let Some(profile) = &self.profile {
            out.push(format!("--profile={profile}"));
        }
        out.extend([
            format!("--visitor={visitor}"),
            format!("--visit={visit}"),
            format!("--via={}", self.host),
        ]);
        if let Some(cd) = &self.cd {
            let cd = cd.to_str().context("--cd is not UTF-8")?;
            out.push(format!("--cd={cd}"));
        }
        if let Some(branch) = &self.worktree {
            out.push(format!("--worktree={branch}"));
        }
        if self.codex_defaults {
            out.push("--codex-defaults".into());
        }
        // A Skel over there that is too old for these refuses to start, and nothing runs without
        // what was asked for.
        if self.read_only {
            out.push("--read-only".into());
        }
        out.extend(self.ceilings.options());
        if self.team_credits_disabled {
            // Its first name, which a Skel of any age over there knows.
            out.push("--verified-team-credits-disabled".into());
        }
        if let Some(label) = &self.chatgpt_account {
            out.push(format!("--verified-chatgpt-account={label}"));
        }
        if self.resume != Resume::Latest {
            out.push(format!("--session-id={thread}"));
        }
        if self.resume != Resume::No {
            out.push("resume".into());
            if self.confirm_legacy_route {
                out.push("--confirm-legacy-route".into());
            }
            if self.take_over {
                out.push("--take-over".into());
            }
            if let Resume::Thread(thread) = self.resume {
                out.push(thread.to_string());
            }
        }
        Ok(out)
    }

    fn command(&self, thread: ThreadId, visitor: Uuid, visit: u32) -> anyhow::Result<String> {
        let mut words = vec!["/bin/sh".into(), "-c".into(), FIND.into(), "skel".into()];
        words.extend(self.arguments(thread, visitor, visit)?);
        let words: Vec<String> = words.iter().map(|w| quoted(w)).collect::<Result<_, _>>()?;
        Ok(format!("exec {}", words.join(" ")))
    }

    /// How the person comes back by hand.
    fn again(&self, thread: ThreadId) -> String {
        let mut out = format!("skel --ssh {}", skel_tui::quoted(&self.host));
        if let Some(profile) = &self.profile {
            out.push_str(&format!(" {}", skel_tui::named(profile)));
        }
        let confirms = crate::confirms(self.team_credits_disabled, self.chatgpt_account.as_deref());
        if let Some(confirms) = confirms {
            out.push_str(&format!(" {confirms}"));
        }
        if self.codex_defaults {
            out.push_str(" --codex-defaults");
        }
        if self.read_only {
            out.push_str(" --read-only");
        }
        for option in self.ceilings.options() {
            out.push_str(&format!(" {option}"));
        }
        if self.resume != Resume::Latest {
            return format!("{out} resume {thread}");
        }
        // Only the other machine knows which one it was: the latest of this folder.
        if let Some(cd) = &self.cd {
            out.push_str(&format!(
                " --cd {}",
                skel_tui::quoted(&cd.to_string_lossy())
            ));
        }
        if let Some(branch) = &self.worktree {
            out.push_str(&format!(" --worktree {}", skel_tui::quoted(branch)));
        }
        format!("{out} resume")
    }
}

/// What the person's configuration says of the host, as `ssh -G` prints it: nothing is connected.
#[derive(Debug, Default)]
struct Settings(BTreeMap<String, String>);

impl Settings {
    fn read(text: &str) -> Self {
        let lines = text.lines().filter_map(|line| line.split_once(' '));
        Self(lines.map(|(n, v)| (n.into(), v.into())).collect())
    }

    fn is(&self, name: &str, value: &str) -> bool {
        self.0.get(name).is_some_and(|own| own == value)
    }

    /// Whether a connection that is open already may serve the next one. One without a keepalive
    /// would not notice a dead network, and none can be given to it.
    fn shares(&self) -> bool {
        self.0.get("controlpath").is_some_and(|path| path != "none")
            && !self.is("serveraliveinterval", "0")
    }

    /// Whether `ssh` can say that it is past the login. The person's own command stays.
    fn tells(&self) -> bool {
        self.is("permitlocalcommand", "no")
            || self.is("permitlocalcommand", "yes") && !self.0.contains_key("localcommand")
    }

    /// The options that the person did not set, or that would keep a session from being shown.
    fn options(&self) -> Vec<&'static str> {
        let mut out = vec!["RemoteCommand=none"];
        // Without them a dead network goes unnoticed for hours.
        if self.is("serveraliveinterval", "0") {
            out.extend(["ServerAliveInterval=15", "ServerAliveCountMax=4"]);
            if self.0.get("controlpath").is_some_and(|path| path != "none") {
                out.push("ControlPath=none");
            }
        }
        if self.is("connecttimeout", "none") {
            out.push("ConnectTimeout=20");
        }
        if self.tells() {
            out.push("PermitLocalCommand=yes");
            // The person's shell may be one that reads a `$` in another way.
            out.push(r#"LocalCommand=/bin/sh -c 'touch "$SKEL_SSH_REACHED"'"#);
        }
        for (name, usual, option) in [
            ("sessiontype", "default", "SessionType=default"),
            (
                "forkafterauthentication",
                "no",
                "ForkAfterAuthentication=no",
            ),
            ("stdinnull", "no", "StdinNull=no"),
        ] {
            // An older `ssh` knows none of them, and refuses what it does not know.
            if self.0.contains_key(name) && !self.is(name, usual) {
                out.push(option);
            }
        }
        out
    }
}

/// How long to wait before the try after `failed` ones in a row.
fn wait(failed: u32) -> Duration {
    let doubled = 1 << failed.saturating_sub(1).min(8);
    (FIRST * doubled).min(LONGEST)
}

/// What the end of an `ssh` means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// The Skel there ended with this status.
    Over(u8),
    /// The connection is lost, and the session may go on.
    Lost,
    /// The session was never reached. `ssh` said why.
    Never,
    /// The person stopped it.
    Stopped,
}

fn verdict(status: ExitStatus, reached: bool, interrupted: bool) -> Verdict {
    match status.code() {
        None => Verdict::Stopped,
        Some(FAILED) if interrupted => Verdict::Stopped,
        Some(FAILED) if reached => Verdict::Lost,
        Some(FAILED) => Verdict::Never,
        Some(code) => Verdict::Over(u8::try_from(code).unwrap_or(1)),
    }
}

fn ssh() -> Command {
    let mut ssh = Command::new("ssh");
    // It hands on what the person's configuration asks for, which is not to be these.
    hide_credentials(ssh.as_std_mut());
    if let Some(path) = detach::path() {
        ssh.env("PATH", path);
    }
    ssh
}

/// Whether an open connection is there for `ssh` to share, which then says nothing of a login.
async fn shared(host: &str) -> bool {
    let mut check = ssh();
    check
        .args(["-O", "check", "--", host])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(Duration::from_secs(5), check.status()).await;
    matches!(status, Ok(Ok(status)) if status.success())
}

/// The terminal as the person had it. A connection can end in the middle of anything the other
/// side was drawing.
struct Before(libc::termios);

impl Before {
    fn new() -> anyhow::Result<Self> {
        // SAFETY: a termios is integers, for which all zero is a value, and the call fills it.
        unsafe {
            let mut modes: libc::termios = std::mem::zeroed();
            ensure!(
                libc::tcgetattr(0, &mut modes) == 0,
                "could not read the terminal's modes"
            );
            Ok(Self(modes))
        }
    }

    fn restore(&self) {
        // SAFETY: the modes are those the same terminal gave.
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.0) };
        skel_tui::recover();
    }
}

/// Drops what was typed while nothing showed it: it must not answer what the session asks.
fn forget_typed() {
    // SAFETY: it takes no pointer.
    unsafe { libc::tcflush(0, libc::TCIFLUSH) };
}

/// Whether the person pressed Enter; `Err` when the terminal is gone. Nothing reads the terminal in
/// a thread, which would take the first keys of the next connection.
fn entered() -> Result<bool, Stop> {
    let mut poll = libc::pollfd {
        fd: 0,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `poll` is one valid pollfd that outlives the call.
    let ready = unsafe { libc::poll(&mut poll, 1, 0) } > 0;
    if poll.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        // Its signal comes only to a process that the terminal is the own one of.
        return Err(Stop::Signal("SIGHUP"));
    }
    if ready {
        forget_typed();
    }
    Ok(ready)
}

/// Whether `~^Z` stopped the process with this ID. It stops `ssh` alone, and the shell would not
/// know.
fn paused(pid: u32) -> bool {
    // SAFETY: a siginfo is integers, for which all zero is a value, and the call fills it.
    unsafe {
        let mut info: libc::siginfo_t = std::mem::zeroed();
        let found = libc::waitid(libc::P_PID, pid, &mut info, libc::WSTOPPED | libc::WNOHANG);
        found == 0 && info.si_signo == libc::SIGCHLD
    }
}

pub async fn run(remote: Remote) -> anyhow::Result<()> {
    known(&remote.host)?;
    let visitor = Uuid::new_v4();
    let thread = match remote.resume {
        Resume::Thread(thread) => thread,
        Resume::No | Resume::Latest => ThreadId::new(),
    };
    // Fails before anything is connected.
    remote.command(thread, visitor, 1)?;
    let mut signals = Signals::new()?;
    let before = Before::new()?;
    let scratch = tempfile::Builder::new().prefix("skel-ssh-").tempdir()?;
    let mark = scratch.path().join("reached");
    let settings = tokio::select! {
        settings = settings(&remote.host) => settings?,
        stop = signals.recv() => return Err(stop.into_error()),
    };

    let mut reached = false;
    let mut failed = 0;
    let mut visit = 1;
    loop {
        // `ssh` runs no command of this side over a connection it shares, which is past its login.
        let shared = settings.shares()
            && tokio::select! {
                shared = shared(&remote.host) => shared,
                stop = signals.recv() => return Err(stop.into_error()),
            };
        reached |= shared;
        let _ = std::fs::remove_file(&mark);
        let mut args: Vec<OsString> = vec![];
        for option in settings.options() {
            args.extend(["-o".into(), option.into()]);
        }
        args.extend(["-t".into(), "--".into(), remote.host.clone().into()]);
        args.push(remote.command(thread, visitor, visit)?.into());
        let mut ssh = ssh();
        ssh.args(args).env(REACHED, &mark);
        let began = Instant::now();
        let ended = connection(ssh, &mut signals, &mark, &mut reached).await;
        let lasted = began.elapsed();
        reached |= !settings.tells() && lasted >= PAST_LOGIN;
        // Past the login the other machine's Skel ran, and says itself how it ended.
        if reached {
            crate::began();
        }
        let (status, interrupted) = match ended {
            Ok(ended) => ended,
            Err(err) => {
                before.restore();
                if reached {
                    complain(&format!("Resume: {}", remote.again(thread)));
                }
                return Err(err);
            }
        };
        match verdict(status, reached, interrupted) {
            Verdict::Over(0) => return Ok(()),
            Verdict::Over(code) => {
                if !matches!(code, 1..=4 | 130) {
                    before.restore();
                }
                // Skel ends so when it refuses to begin, and also for an option it does not know.
                if code == 2 {
                    complain(&format!(
                        "skel: if this is about an option, the Skel on {} may be older than this one",
                        remote.host
                    ));
                }
                if visit > 1 {
                    complain(&format!("Resume: {}", remote.again(thread)));
                }
                return Err(Exit { code, error: None }.into());
            }
            Verdict::Never => bail!("could not open a session on {}", remote.host),
            Verdict::Stopped => {
                before.restore();
                if reached {
                    complain(&format!("Resume: {}", remote.again(thread)));
                }
                return Err(Outcome::Cancelled.into());
            }
            Verdict::Lost => before.restore(),
        }
        visit += 1;
        failed = if lasted >= STEADY { 1 } else { failed + 1 };
        if let Err(stop) = pause(&remote.host, wait(failed), &mut signals).await {
            complain(&format!("Resume: {}", remote.again(thread)));
            return Err(stop.into_error());
        }
        forget_typed();
    }
}

/// What `ssh -G` says. An error there is one that every connection would end with.
async fn settings(host: &str) -> anyhow::Result<Settings> {
    let mut ask = ssh();
    ask.args(["-G", "--", host])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let Ok(said) = tokio::time::timeout(Duration::from_secs(10), ask.output()).await else {
        // Something of the person's own takes its time, and may do so for the connection too.
        return Ok(Settings::default());
    };
    let said = said.context("could not start ssh")?;
    ensure!(
        said.status.success(),
        "ssh cannot use {host}: {}",
        String::from_utf8_lossy(&said.stderr).trim()
    );
    Ok(Settings::read(&String::from_utf8_lossy(&said.stdout)))
}

/// Runs one connection to its end, and says whether the person interrupted it. `reached` is set
/// once `ssh` left its `mark`. The file may be gone by the end of a long one.
async fn connection(
    mut ssh: Command,
    signals: &mut Signals,
    mark: &Path,
    reached: &mut bool,
) -> anyhow::Result<(ExitStatus, bool)> {
    let mut child = ssh.spawn().context("could not start ssh")?;
    let pid = child.id();
    let mut interrupted: Option<Instant> = None;
    let mut looks = tokio::time::interval(Duration::from_millis(300));
    loop {
        tokio::select! {
            status = child.wait() => {
                *reached |= mark.exists();
                // One from long ago, such as at the login, did not end this.
                let interrupted = interrupted.is_some_and(|at| at.elapsed() < AT_ONCE);
                return Ok((status?, interrupted));
            }
            stop = signals.recv() => match stop {
                // `ssh` got it too. Once connected Ctrl+C is a key, and goes to the session.
                Stop::CtrlC => interrupted = Some(Instant::now()),
                stop => {
                    if let Some(pid) = pid.and_then(|pid| i32::try_from(pid).ok()) {
                        // SAFETY: the process was not waited for yet, so the ID is still its own.
                        unsafe { libc::kill(pid, libc::SIGTERM) };
                    }
                    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
                    return Err(stop.into_error());
                }
            },
            _ = looks.tick() => {
                *reached = *reached || mark.exists();
                if pid.is_some_and(paused) {
                    // Before that nothing there asked anything of the terminal.
                    let shown = *reached;
                    if shown {
                        skel_tui::lend(true);
                    }
                    // SAFETY: raise only sends this process a signal. The shell continues both.
                    unsafe { libc::raise(libc::SIGSTOP) };
                    if shown {
                        skel_tui::lend(false);
                    }
                }
            }
        }
    }
}

/// Waits for the next try, or until the person wants it now.
async fn pause(host: &str, wait: Duration, signals: &mut Signals) -> Result<(), Stop> {
    let seconds = wait.as_secs_f32();
    complain(&format!(
        "Lost the connection to {host}. The session keeps running there. Retrying in {seconds}s · \
         enter retry now · ctrl+c give up"
    ));
    let until = Instant::now() + wait;
    while Instant::now() < until {
        tokio::select! {
            stop = signals.recv() => return Err(stop),
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
        if entered()? {
            break;
        }
    }
    Ok(())
}

/// Runs the Skel on `host` with `words`, without a terminal. `failed` is what to say when nothing
/// came of it.
async fn there(host: &str, words: Vec<String>, failed: &str) -> anyhow::Result<()> {
    known(host)?;
    let mut all = vec!["/bin/sh".into(), "-c".into(), FIND.into(), "skel".into()];
    all.extend(words);
    let all: Vec<String> = all
        .iter()
        .map(|w: &String| quoted(w))
        .collect::<Result<_, _>>()?;
    let status = ssh()
        .args(["-o", "RemoteCommand=none", "--", host, &all.join(" ")])
        .stdin(Stdio::null())
        .status()
        .await
        .context("could not start ssh")?;
    match status.code().map(u8::try_from) {
        Some(Ok(0)) => Ok(()),
        Some(Ok(code)) if i32::from(code) != FAILED => Err(Exit { code, error: None }.into()),
        _ => bail!("{failed} on {host}"),
    }
}

/// `--cd` as one word.
fn folder(cd: Option<PathBuf>) -> anyhow::Result<Option<String>> {
    let Some(cd) = cd else {
        return Ok(None);
    };
    Ok(Some(format!(
        "--cd={}",
        cd.to_str().context("--cd is not UTF-8")?
    )))
}

/// Ends a session that runs on `host` without a terminal: `skel stop` there.
pub async fn stop(host: &str, thread: Option<ThreadId>, cd: Option<PathBuf>) -> anyhow::Result<()> {
    let mut words: Vec<String> = folder(cd)?.into_iter().collect();
    words.push("stop".into());
    words.extend(thread.map(|thread| thread.to_string()));
    there(host, words, "could not stop a session").await
}

/// Lists the sessions on `host`: `skel sessions` there. With `find`, those that say it.
pub async fn sessions(
    host: &str,
    all: bool,
    most: usize,
    find: Option<String>,
    profile: Option<String>,
    cd: Option<PathBuf>,
) -> anyhow::Result<()> {
    let looks = find.is_some();
    let words = listing(host, all, most, find, profile, cd)?;
    let done = there(host, words, "could not list the sessions").await;
    done.map_err(|err| older(host, looks, err))
}

/// The arguments of `skel sessions` there.
fn listing(
    host: &str,
    all: bool,
    most: usize,
    find: Option<String>,
    profile: Option<String>,
    cd: Option<PathBuf>,
) -> anyhow::Result<Vec<String>> {
    // Without a folder it would list those of the home folder there.
    let all = all || cd.is_none();
    let mut words: Vec<String> = folder(cd)?.into_iter().collect();
    words.extend(profile.map(|profile| format!("--profile={profile}")));
    // So that the commands it prints are for this machine.
    words.push(format!("--via={host}"));
    words.push("sessions".into());
    words.push(format!("--most={most}"));
    if all {
        words.push("--all".into());
    }
    words.extend(find.map(|find| format!("--find={find}")));
    Ok(words)
}

/// What the Skel there ends with when it does not know an option, and with nothing else.
const UNKNOWN: u8 = 2;

/// A Skel from before `--find` refuses it in words that do not say why.
fn older(host: &str, looks: bool, err: anyhow::Error) -> anyhow::Error {
    match err.downcast_ref::<Exit>() {
        Some(Exit { code: UNKNOWN, .. }) if looks => Exit {
            code: UNKNOWN,
            error: Some(format!(
                "the Skel on {host} did not accept --find; it may be older than this one"
            )),
        }
        .into(),
        _ => err,
    }
}

/// Which session the visitor came for when it named none, so that it finds the same one again.
/// The first choice stands, whatever ran on the machine meanwhile.
pub fn chosen(
    home: &Path,
    visitor: Uuid,
    thread: Option<ThreadId>,
) -> anyhow::Result<Option<ThreadId>> {
    use std::io::Write;
    let folder = home.join("detached");
    let path = folder.join(format!("{visitor}.visit"));
    if let Some(thread) = thread {
        std::fs::create_dir_all(&folder)?;
        forget_visits(&folder);
        let mut file = tempfile::NamedTempFile::new_in(&folder)?;
        write!(file, "{thread}")?;
        match file.persist_noclobber(&path) {
            Ok(_) => return Ok(Some(thread)),
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.error).context("could not save which session was chosen"),
        }
    }
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            // The visitor is still around.
            if let Ok(file) = std::fs::File::options().append(true).open(&path) {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            Ok(Some(ThreadId::from_string(&text)?))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).context("could not read which session was chosen"),
    }
}

/// The file that says that this visitor was let in to a session, whichever process had it, and with
/// which of their connections last.
fn let_in(home: &Path, visitor: &str) -> Option<PathBuf> {
    // The name comes over a socket.
    let visitor = Uuid::parse_str(visitor).ok()?;
    Some(home.join("detached").join(format!("{visitor}.in")))
}

/// Whether the visitor was let in to their session before. They may take it from others only once.
pub fn was_let_in(home: &Path, visitor: &str) -> bool {
    let_in(home, visitor).is_some_and(|path| path.exists())
}

/// Whether a later connection of the visitor was let in already. This one was lost then, and nobody
/// is at its other end: it would open the session again after the person left it.
pub fn came_too_late(home: &Path, visitor: &Visitor) -> bool {
    // An earlier Skel wrote no number.
    let last = let_in(home, &visitor.name).and_then(|path| std::fs::read_to_string(path).ok());
    let last = last.and_then(|text| text.parse::<u32>().ok());
    last.is_some_and(|last| visitor.visit < last)
}

/// Remembers that the visitor was let in, for the processes that have the session later.
pub fn remember_let_in(home: &Path, visitor: &Visitor) {
    if let Some(path) = let_in(home, &visitor.name) {
        forget_visits(&home.join("detached"));
        // Without it they could take the session a second time, which is no reason to keep them out.
        let _ = std::fs::write(path, visitor.visit.to_string());
    }
}

/// Removes the choices of visitors that will not come back.
fn forget_visits(folder: &Path) {
    for file in old_visits(folder) {
        let _ = std::fs::remove_file(file);
    }
}

/// The files in `folder` that are about visitors who will not come back.
pub fn old_visits(folder: &Path) -> Vec<PathBuf> {
    const KEPT: Duration = Duration::from_secs(90 * 24 * 60 * 60);
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let old = |file: &std::fs::DirEntry| {
        let path = file.path();
        let visit = path
            .extension()
            .is_some_and(|end| end == "visit" || end == "in");
        let age = file.metadata().and_then(|file| file.modified());
        let age = age.ok().and_then(|at| at.elapsed().ok());
        visit && age.is_some_and(|age| age > KEPT)
    };
    files.filter(old).map(|file| file.path()).collect()
}

#[cfg(test)]
#[path = "ssh_tests.rs"]
mod tests;
