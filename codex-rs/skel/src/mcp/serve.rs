//! The process between Skel and an MCP server. Skel starts itself as this for each start of a
//! server, and not the server: the approval is looked at once more, what a command of the session
//! could have written is refused, and the server gets its sandbox. Then this waits beside it. So a
//! server that starts again is the approved one again, and none outlives its session, whatever
//! became of Skel.
//!
//! What it prints goes to the person if the server does not start.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io::PipeReader;
use std::io::Read as _;
use std::io::Write as _;
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::ExitStatus;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context as _;
use anyhow::bail;
use anyhow::ensure;
use codex_core_api::AbsolutePathBuf;
use codex_protocol::models::PermissionProfile;
use codex_protocol::models::SandboxEnforcement;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_sandboxing::SandboxCommand;
use codex_sandboxing::SandboxExecutables;
use codex_sandboxing::SandboxManager;
use codex_sandboxing::SandboxNetwork;
use codex_sandboxing::SandboxSelection;
use codex_sandboxing::SandboxTransformRequest;
use codex_sandboxing::SandboxType;
use codex_sandboxing::SandboxablePreference;
use codex_utils_path_uri::PathUri;
use serde::Deserialize;
use serde::Serialize;

use crate::Exit;
use crate::extensions::Approved;
use crate::extensions::Extensions;
use crate::extensions::Kind;
use crate::extensions::Right;

/// The word on the command line that makes Skel this process.
pub(super) const WORD: &str = "mcp-server";

/// How often it is looked whether the person took the approval back.
const LOOKS: Duration = Duration::from_secs(2);
/// How long a server may take to end once its input ended, and then after it was told to.
const FINISHES: Duration = Duration::from_millis(500);
const ENDS: Duration = Duration::from_secs(2);
/// A script that starts another one, and so on.
const MOST_SCRIPTS: usize = 5;

/// Which server is started, and for which session.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    pub(super) name: String,
    /// What the session began with. It gets no other version, not even one approved since.
    pub(super) digest: String,
    /// What the session's commands may do, and the folder they do it in.
    pub(super) commands: PermissionProfile,
    pub(super) cwd: AbsolutePathBuf,
    /// What puts the session's commands into their sandbox, on Linux.
    pub(super) sandbox: Option<PathBuf>,
    pub(super) legacy_landlock: bool,
}

/// Starts the server that `launch` names, and comes back once it has ended.
pub(crate) fn run(home: &Path, launch: &str) -> anyhow::Result<()> {
    let launch: Launch = serde_json::from_str(launch).context("only Skel itself starts this")?;
    let extensions = Extensions::of(home);
    let own = extensions.again(Kind::Mcp, &launch.name, &launch.digest)?;
    let folder = extensions.unpack(&own)?;
    let temporary = Temporary::new(home, &launch.name).context("make its temporary folder")?;
    let command = command(&own, folder, &launch, &temporary.path)?;
    let status = attend(command, || extensions.holds(&own), &temporary)?;
    // A signal has no code of its own. A shell says it this way.
    let code = status.code().or(status.signal().map(|signal| 128 + signal));
    let code = code.and_then(|code| u8::try_from(code).ok());
    match code.unwrap_or(crate::FAILED) {
        0 => Ok(()),
        code => Err(Exit { code, error: None }.into()),
    }
}

/// The folder for the temporary files of one server. It lies in the Skel home, so no command of any
/// session writes there, whatever else it was granted. It goes when the server ends.
struct Temporary {
    path: PathBuf,
    /// The folder itself, which says that it is in use.
    _lock: File,
}

impl Temporary {
    fn new(home: &Path, name: &str) -> anyhow::Result<Self> {
        let all = home.join("tmp/mcp");
        std::fs::create_dir_all(&all)?;
        let all = all.canonicalize()?;
        // Whoever was killed left its own behind.
        for left in std::fs::read_dir(&all)?.flatten() {
            if left.file_type().is_ok_and(|own| own.is_dir())
                && let Ok(own) = File::open(left.path())
                && own.try_lock().is_ok()
            {
                let _ = std::fs::remove_dir_all(left.path());
            }
        }
        for _ in 0..10 {
            let own = tempfile::Builder::new()
                .prefix(&format!("{name}-"))
                .permissions(std::fs::Permissions::from_mode(0o700))
                .tempdir_in(&all)?;
            // Another one that starts now can take it for one that was left behind.
            let Ok(lock) = File::open(own.path()) else {
                continue;
            };
            if lock.try_lock().is_ok() && own.path().is_dir() {
                let path = own.keep();
                return Ok(Self { path, _lock: lock });
            }
        }
        bail!("others took it away")
    }

    fn remove(&self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        self.remove();
    }
}

/// What the person allowed this server.
#[derive(Default)]
struct Allowed<'a> {
    network: bool,
    unsandboxed: bool,
    variables: Vec<&'a str>,
}

impl<'a> Allowed<'a> {
    fn of(own: &'a Approved) -> Self {
        let mut allowed = Self::default();
        for right in own.rights() {
            // A right that is new has to be seen to here.
            match right {
                Right::Network => allowed.network = true,
                Right::Unsandboxed => allowed.unsandboxed = true,
                Right::Variable(name) => allowed.variables.push(name),
                Right::Run(_) | Right::Tool(_) => {}
                // It is a panel's.
                Right::Session => {}
            }
        }
        allowed
    }
}

/// The command that starts `own` in `folder`, with all that holds it.
fn command(
    own: &Approved,
    folder: PathBuf,
    launch: &Launch,
    temporary: &Path,
) -> anyhow::Result<Command> {
    let allowed = Allowed::of(own);
    let (program, arguments) = own
        .program(&folder)
        .context("its extension.toml names no program. That is: may = [\"run PROGRAM\"]")?;
    let variables = allowed.variables.iter();
    let variables: Vec<_> = variables.map(|own| (*own).to_string().into()).collect();
    let mut environment = codex_mcp::create_env_for_mcp_server(None, &variables)?;
    let place = Place {
        folder: &folder,
        user: environment.get(OsStr::new("HOME")).map(PathBuf::from),
        commands: launch.commands.file_system_sandbox_policy(),
        cwd: launch.cwd.as_path(),
    };
    // As the person's shell has it, less where a command of the session could put a program.
    let search = place.search(&crate::detach::path().unwrap_or_default());
    environment.insert("PATH".into(), search.clone());
    // Commands write in the one of the session.
    environment.insert("TMPDIR".into(), temporary.into());
    let words = std::iter::once(program.as_os_str().to_owned());
    let words: Vec<_> = words.chain(arguments.iter().map(OsString::from)).collect();
    place.check(&words, &search, MOST_SCRIPTS)?;
    // The home can have a link in the place of a folder.
    ensure!(
        place.changed(temporary).is_none(),
        "commands of this session can write in its temporary folder {}",
        temporary.display()
    );

    if allowed.unsandboxed {
        let mut command = Command::new(&program);
        command
            .args(arguments)
            .current_dir(&folder)
            .env_clear()
            .envs(environment);
        return Ok(command);
    }
    let files = match &launch.commands {
        PermissionProfile::External { .. } => bail!(
            "this session leaves its sandbox to another program, and so Skel has none for a server. \
             Only one with the right `unsandboxed` starts here"
        ),
        // It is told to have a sandbox, whatever the session's commands have.
        own if own
            .file_system_sandbox_policy()
            .has_full_disk_write_access() =>
        {
            PermissionProfile::workspace_write().file_system_sandbox_policy()
        }
        own => own.file_system_sandbox_policy(),
    };
    // It is in the Skel home, which every sandbox keeps from what runs in it.
    codex_sandboxing::let_write(temporary.to_path_buf());
    let needs = [&folder, &program].map(AbsolutePathBuf::from_absolute_path);
    let needs = needs.into_iter().collect::<Result<Vec<_>, _>>()?;
    let files = files.with_additional_readable_roots(launch.cwd.as_path(), &needs);
    let network = match allowed.network {
        true => NetworkSandboxPolicy::Enabled,
        false => NetworkSandboxPolicy::Restricted,
    };
    let permissions = PermissionProfile::from_runtime_permissions_with_enforcement(
        SandboxEnforcement::Managed,
        &files,
        network,
    );
    let text = |own: (OsString, OsString)| {
        let (name, value) = own;
        // What is not text the sandbox could not hand on.
        Some((name.into_string().ok()?, value.into_string().ok()?))
    };
    let project = PathUri::from_abs_path(&launch.cwd);
    SandboxManager::new()
        .transform(SandboxTransformRequest {
            command: SandboxCommand {
                program: program.into(),
                args: arguments.to_vec(),
                cwd: PathUri::from_abs_path(&needs[0]),
                env: environment.into_iter().filter_map(text).collect(),
                managed_network: None,
                additional_permissions: None,
            },
            permissions: &permissions,
            workspace_roots: Some(std::slice::from_ref(&project)),
            // It gets a sandbox or does not start.
            selection: SandboxSelection::Platform {
                preference: SandboxablePreference::Require,
                windows_sandbox: SandboxType::None,
            },
            network: SandboxNetwork::default(),
            sandbox_policy_cwd: &project,
            executables: SandboxExecutables::Launcher(launch.sandbox.as_deref()),
            use_legacy_landlock: launch.legacy_landlock,
            windows_sandbox_level: Default::default(),
        })?
        .into_direct_command()
        .context("make its sandbox")
}

/// What commands of the session may write, which must be nothing of a server.
struct Place<'a> {
    /// The approved copy, where the server starts.
    folder: &'a Path,
    /// What `~` is to a program that knows the sign.
    user: Option<PathBuf>,
    commands: FileSystemSandboxPolicy,
    cwd: &'a Path,
}

impl Place<'_> {
    /// Where a command could change what `path` leads to.
    fn changed(&self, path: &Path) -> Option<PathBuf> {
        // Such a command can approve a server as well. There is nothing left to keep from it.
        if self.commands.has_full_disk_write_access() {
            return None;
        }
        codex_sandboxing::changed_by_commands(&self.commands, self.cwd, path)
    }

    /// The folders of `search` where no command could put a program. One that is not a whole path
    /// goes too: it leads elsewhere once the server changes its folder.
    fn search(&self, search: &OsStr) -> OsString {
        let folders = std::env::split_paths(search);
        let kept = folders.filter(|own| own.is_absolute() && self.changed(own).is_none());
        std::env::join_paths(kept).unwrap_or_default()
    }

    /// Fails if one of `words`, a program and its arguments, leads to where a command could change
    /// it: that would be another server than the approved one. A program such as `env` or `sh` looks
    /// a bare name up in `search`. That and what a script names on its first line are looked at in the
    /// same way.
    fn check(&self, words: &[OsString], search: &OsStr, scripts: usize) -> anyhow::Result<()> {
        ensure!(
            scripts > 0,
            "its program is a script of a script of a script"
        );
        for word in words {
            for path in self.paths(word) {
                if let Some(place) = self.changed(&path) {
                    bail!(
                        "{} leads to {}, where commands of this session can write. Put what the \
                         server needs into its extension, or where they cannot",
                        word.to_string_lossy(),
                        place.display()
                    );
                }
            }
        }
        let [program, arguments @ ..] = words else {
            return Ok(());
        };
        let program = self.folder.join(program);
        ensure!(
            program.is_file(),
            "there is no program {}",
            program.display()
        );
        let bare = |word: &&OsString| Path::new(word).components().count() == 1;
        let found = |word: &OsString| {
            let mut folders = std::env::split_paths(search);
            let own =
                folders.find_map(|folder| Some(folder.join(word)).filter(|own| own.is_file()));
            own.map(PathBuf::into_os_string)
        };
        for program in arguments.iter().filter(bare).filter_map(found) {
            self.check(&[program], search, scripts - 1)?;
        }
        if program.file_name() == Some("env".as_ref()) {
            // It would say that there is none, and not why.
            let option = |word: &&OsString| {
                let word = word.as_encoded_bytes();
                word.starts_with(b"-") || word.contains(&b'=')
            };
            let name = arguments.iter().find(|word| !option(word));
            if let Some(name) = name.filter(bare).filter(|name| found(name).is_none()) {
                bail!(
                    "there is no {} in the folders of PATH where commands of this session cannot \
                     write",
                    name.to_string_lossy()
                );
            }
        }
        match first_line(&program) {
            Some(words) => self.check(&words, search, scripts - 1),
            None => Ok(()),
        }
    }

    /// Every path that `word` could name: it or a part of it, as in `--config=/a/b`, `-I/a/b`, `@/a/b`
    /// or a list. Each part goes to the next sign and also to the end, as a folder can have such a
    /// sign in its name.
    fn paths(&self, word: &OsStr) -> Vec<PathBuf> {
        const SIGNS: [char; 4] = ['=', ':', ',', ';'];
        let Some(word) = word.to_str() else {
            return vec![self.folder.join(word)];
        };
        let starts = word.match_indices(SIGNS).map(|(at, _)| at + 1);
        let mut paths = vec![];
        for rest in std::iter::once(0).chain(starts).map(|at| &word[at..]) {
            for part in [rest.split(SIGNS).next().unwrap_or(rest), rest] {
                let option = part.starts_with('-').then(|| part.find('/')).flatten();
                let option = option.map(|at| &part[at..]);
                let named = [Some(part), option, part.strip_prefix('@')];
                let named = named.into_iter().flatten().filter(|own| !own.is_empty());
                paths.extend(named.map(|own| self.whole(own)));
            }
        }
        paths
    }

    /// Where `path` leads from the folder in which the server starts.
    fn whole(&self, path: &str) -> PathBuf {
        match (path.strip_prefix('~'), &self.user) {
            (Some(rest), Some(user)) if rest.is_empty() || rest.starts_with('/') => {
                user.join(rest.trim_start_matches('/'))
            }
            _ => self.folder.join(path),
        }
    }
}

/// The program and the argument that the first line of a script names.
fn first_line(program: &Path) -> Option<Vec<OsString>> {
    let mut start = vec![];
    let file = std::fs::File::open(program).ok()?;
    // The system reads no more of it either.
    file.take(256).read_to_end(&mut start).ok()?;
    let line = start
        .strip_prefix(b"#!")?
        .split(|byte| *byte == b'\n')
        .next()?;
    let line = String::from_utf8_lossy(line);
    let words: Vec<_> = line.split_ascii_whitespace().map(OsString::from).collect();
    (!words.is_empty()).then_some(words)
}

/// Runs `command` until it ends. It has to end when Skel closes its input or is gone, and when
/// `holds` says no.
fn attend(
    mut command: Command,
    holds: impl Fn() -> bool,
    temporary: &Temporary,
) -> anyhow::Result<ExitStatus> {
    // Skel tells the whole group to end, this process too, which has to see that the server does.
    let handler: extern "C" fn(libc::c_int) = nothing;
    // SAFETY: the handler does nothing, and a program that is started does not inherit it.
    unsafe { libc::signal(libc::SIGTERM, handler as libc::sighandler_t) };
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;

        let me = std::process::id();
        let dies_too = move || {
            // SAFETY: they only take and give numbers.
            unsafe {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                // It may be gone already.
                if u32::try_from(libc::getppid()) != Ok(me) {
                    libc::_exit(libc::EXIT_FAILURE);
                }
            }
            Ok(())
        };
        // SAFETY: it does nothing that a forked process may not. The signal comes with the end of
        // the thread that started the server, and this one stays until that ended.
        unsafe { command.pre_exec(dies_too) };
    }
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .with_context(|| format!("start {program}"))?;
    // From now on the server alone writes there, so Skel reads the end once it is over.
    let null = std::fs::File::open("/dev/null")?;
    // SAFETY: both are open, and nothing here holds on to the one that is replaced.
    unsafe { libc::dup2(null.as_raw_fd(), libc::STDOUT_FILENO) };

    let pid = child.id();
    let (ended, mut end) = std::io::pipe()?;
    let waiter = std::thread::spawn(move || {
        let status = child.wait();
        let _ = end.write_all(b".");
        status
    });
    let grace = loop {
        match wait(&ended, true, LOOKS) {
            Wake::Ended => break None,
            // Most servers end by themselves once their input does.
            Wake::Alone => break Some(FINISHES),
            Wake::Late if holds() => {}
            Wake::Late => {
                eprintln!("skel: it is no longer approved, so it was ended");
                break Some(Duration::ZERO);
            }
        }
    };
    if let Some(grace) = grace
        && !matches!(wait(&ended, false, grace), Wake::Ended)
    {
        tell(pid, libc::SIGTERM);
        if !matches!(wait(&ended, false, ENDS), Wake::Ended) {
            // The whole group again, and so the end of this process too.
            temporary.remove();
            tell(pid, libc::SIGKILL);
        }
    } else {
        // What it left behind has nothing to do here any more.
        tell(pid, libc::SIGTERM);
    }
    let status = waiter.join().ok().context("wait for the server")?;
    Ok(status?)
}

extern "C" fn nothing(_signal: libc::c_int) {}

/// Sends `signal` to the server and to all that it started, as far as that stayed in its group.
fn tell(server: u32, signal: libc::c_int) {
    // SAFETY: they only take and give numbers. A process that is gone and was waited for is in no
    // group, and the number of this one's own group cannot be another's.
    unsafe {
        let leads = u32::try_from(libc::getpgrp()) == Ok(std::process::id());
        match i32::try_from(server) {
            // Skel starts this in a group of its own. Whoever else does would be hit too.
            _ if leads => libc::kill(0, signal),
            Ok(server) => libc::kill(server, signal),
            Err(_) => 0,
        };
    }
}

enum Wake {
    /// The server did.
    Ended,
    /// Its input did, and with it perhaps Skel.
    Alone,
    Late,
}

/// Waits for the end of the server, which writes to `ended`, for that of its `input` if that is
/// asked for, or for as long as `most`.
fn wait(ended: &PipeReader, input: bool, most: Duration) -> Wake {
    let until = Instant::now() + most;
    let on = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // Nothing is read from the input here. That it ended is told without asking.
    let input = if input { libc::STDIN_FILENO } else { -1 };
    let mut both = [on(ended.as_raw_fd(), libc::POLLIN), on(input, 0)];
    loop {
        let left = until.saturating_duration_since(Instant::now());
        let left = i32::try_from(left.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: it writes to the two that it is given.
        let told = unsafe { libc::poll(both.as_mut_ptr(), 2, left) };
        match (told, both) {
            (1.., [ended, _]) if ended.revents != 0 => return Wake::Ended,
            (1.., _) => return Wake::Alone,
            (0, _) => return Wake::Late,
            // A signal came, such as the one to end.
            _ => {}
        }
    }
}

#[cfg(test)]
#[path = "serve_tests.rs"]
mod tests;
