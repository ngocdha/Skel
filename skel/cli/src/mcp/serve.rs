//! The process between Skel and an MCP server. Skel starts itself as this for each start of a
//! server, and not the server: the approval is looked at once more, what a command of the session
//! could have written is refused, and the server gets its sandbox. Then this waits beside it. So a
//! server that starts again is the approved one again, and none outlives its session, whatever
//! became of Skel.
//!
//! What it prints goes to the person if the server does not start.

use std::ffi::CStr;
use std::ffi::CString;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::fs::TryLockError;
use std::io::PipeReader;
use std::io::Write as _;
use std::os::fd::AsRawFd;
use std::os::fd::OwnedFd;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt as _;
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
use codex_core::config::OwnNetwork;
use codex_core_api::AbsolutePathBuf;
use codex_network_proxy::LocalBindingPolicy;
use codex_network_proxy::ManagedProxyLaunch;
use codex_network_proxy::ManagedProxyRouting;
use codex_network_proxy::NetworkProxy;
use codex_network_proxy::NetworkProxyHandle;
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
use crate::extensions::named;
use crate::extensions::named::Place;

/// The word on the command line that makes Skel this process.
pub(super) const WORD: &str = "mcp-server";

/// How often it is looked whether the person took the approval back.
const LOOKS: Duration = Duration::from_secs(2);
/// How long a server may take to end once its input ended, and then after it was told to. Skel kills the
/// whole group, this process too, 2 seconds after it told it to end (`PROCESS_GROUP_TERM_GRACE_PERIOD`
/// in `codex-rmcp-client`). So both together leave time to remove the server's folder before that.
const FINISHES: Duration = Duration::from_millis(500);
const ENDS: Duration = Duration::from_secs(1);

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
    pub(super) legacy_landlock: bool,
}

/// Starts the server that `launch` names, and comes back once it has ended. `helper` is this program
/// as what makes a sandbox on Linux. It is this process's own and not the session's, since a process
/// goes by the file that it runs itself, and not by what is at some path by now.
pub(crate) fn run(home: &Path, launch: &str, helper: Option<&Path>) -> anyhow::Result<()> {
    let launch: Launch = serde_json::from_str(launch).context("only Skel itself starts this")?;
    let extensions = Extensions::of(home);
    let own = extensions.again(Kind::Mcp, &launch.name, &launch.digest)?;
    let folder = extensions.unpack(&own)?;
    let temporary =
        Temporary::new(home, &launch.name).context("could not make its temporary folder")?;
    // It has to be there as long as the server is.
    let proxy = Proxy::of(&Allowed::of(&own))?;
    let command = command(
        &own,
        folder,
        &launch,
        &temporary.path,
        helper,
        proxy.as_ref(),
    )?;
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
        let mut own = std::fs::DirBuilder::new();
        own.recursive(true).mode(0o700).create(&all)?;
        let all = all.canonicalize()?;
        // Whoever was killed left its own behind.
        for left in std::fs::read_dir(&all)?.flatten() {
            if left.file_type().is_ok_and(|own| own.is_dir()) {
                // Its server can have shut it. Nobody but this process and its like writes beside it.
                let mode = std::fs::Permissions::from_mode(0o700);
                let _ = std::fs::set_permissions(left.path(), mode);
                if File::open(left.path()).is_ok_and(|own| own.try_lock().is_ok()) {
                    remove(&left.path());
                }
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
            // Not every file system has a lock for a folder. There none is taken away either.
            let taken = matches!(lock.try_lock(), Err(TryLockError::WouldBlock));
            if !taken && own.path().is_dir() {
                let path = own.keep();
                return Ok(Self { path, _lock: lock });
            }
        }
        bail!("other servers kept removing it")
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        remove(&self.path);
    }
}

/// Removes `folder` with all that a server made there. What it started can still run, so this follows
/// no link that comes in the way.
fn remove(folder: &Path) {
    if std::fs::remove_dir_all(folder).is_err()
        && let Ok(name) = CString::new(folder.as_os_str().as_bytes())
    {
        unlock(libc::AT_FDCWD, &name);
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Lets this user into the folder `name` of the open folder `above`, and into those below it. A program
/// can shut one that it made, also for itself.
fn unlock(above: RawFd, name: &CStr) {
    // SAFETY: the names are strings of C, the folder stays open until it is closed here, and an entry is
    // done with before the next one is asked for. It can be shorter than its type, so nothing refers to
    // all of it.
    unsafe {
        libc::fchmodat(above, name.as_ptr(), 0o700, libc::AT_SYMLINK_NOFOLLOW);
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let folder = libc::openat(above, name.as_ptr(), flags);
        if folder < 0 {
            return;
        }
        let entries = libc::fdopendir(folder);
        if entries.is_null() {
            libc::close(folder);
            return;
        }
        loop {
            let entry = libc::readdir(entries);
            if entry.is_null() {
                break;
            }
            let name = CStr::from_ptr((&raw const (*entry).d_name).cast());
            let is_folder = (&raw const (*entry).d_type).read() == libc::DT_DIR;
            if is_folder && name != c"." && name != c".." {
                unlock(folder, name);
            }
        }
        libc::closedir(entries);
    }
}

/// What the person allowed this server.
#[derive(Default)]
struct Allowed<'a> {
    words: &'a [String],
    network: bool,
    /// The hosts that it reaches without the whole network.
    sites: Vec<String>,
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
                Right::Site(host) => allowed.sites.push(host.clone()),
                Right::Unsandboxed => allowed.unsandboxed = true,
                Right::Variable(name) => allowed.variables.push(name),
                Right::Run(words) => allowed.words = words,
                // Core offers no other tool. The last one is a panel's.
                Right::Tool(_) | Right::Session => {}
            }
        }
        allowed
    }
}

/// The only way out of a server that has no more than single hosts. It runs in this process.
struct Proxy {
    own: NetworkProxy,
    _handle: NetworkProxyHandle,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Proxy {
    /// `None` if the server gets the whole network, or none of it.
    fn of(allowed: &Allowed<'_>) -> anyhow::Result<Option<Self>> {
        if allowed.unsandboxed || allowed.network || allowed.sites.is_empty() {
            return Ok(None);
        }
        let config = OwnNetwork {
            sites: Some(allowed.sites.clone()),
            login: None,
        }
        .config();
        // This process can be in a runtime already, where nothing may wait for another one.
        let started = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?;
            let started = runtime.block_on(async {
                let launch = ManagedProxyLaunch::local(
                    config,
                    Default::default(),
                    Default::default(),
                    LocalBindingPolicy::DefaultFalse,
                )?;
                let routing = ManagedProxyRouting::DedicatedListeners;
                NetworkProxy::start_managed(launch, routing, None, None).await
            });
            let (own, handle) = started?;
            anyhow::Ok(Self {
                own,
                _handle: handle,
                runtime: Some(runtime),
            })
        });
        let started = started.join().ok().context("could not start its proxy")?;
        Ok(Some(started.context("could not start its proxy")?))
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

/// The command that starts `own` in `folder`, with all that holds it.
fn command(
    own: &Approved,
    folder: PathBuf,
    launch: &Launch,
    temporary: &Path,
    helper: Option<&Path>,
    proxy: Option<&Proxy>,
) -> anyhow::Result<Command> {
    let allowed = Allowed::of(own);
    let (program, arguments) = own
        .program(&folder)
        .context("its extension.toml has no \"run PROGRAM\" line")?;
    let variables = allowed.variables.iter();
    let variables: Vec<_> = variables.map(|own| (*own).to_string().into()).collect();
    let mut environment = codex_mcp::create_env_for_mcp_server(None, &variables)?;
    let place = Place {
        folder: &folder,
        user: environment.get(OsStr::new("HOME")).map(PathBuf::from),
        search: search(&launch.commands, &launch.cwd),
        every: false,
    };
    environment.insert("PATH".into(), place.search.clone());
    // Commands write in the one of the session.
    environment.insert("TMPDIR".into(), temporary.into());
    let words: Vec<_> = allowed.words.iter().map(OsString::from).collect();
    let writes = Writes::of(&launch.commands, &launch.cwd);
    writes.check(&words, &place)?;
    // The home can have a link in the place of a folder.
    ensure!(
        writes.changed(temporary).is_none(),
        "this session's commands can write in its temporary folder {}",
        temporary.display()
    );
    // A command of another session can write there, or one of this session by another name of the file.
    if let Some(news) = named::news(own.elsewhere(), &place.elsewhere(&words)?) {
        bail!(
            "{news} since you approved this server. Check it, and then approve the server again: skel \
             extensions approve mcp/{}",
            launch.name
        );
    }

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
            "this session leaves the sandbox to another program, so Skel has none for a server. Only \
             a server with the permission `unsandboxed` can start here"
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
            // It has no network then, but for the way to the proxy.
            network: SandboxNetwork::new(proxy.is_some(), proxy.map(|own| &own.own), None),
            sandbox_policy_cwd: &project,
            executables: SandboxExecutables::Launcher(helper),
            use_legacy_landlock: launch.legacy_landlock,
            windows_sandbox_level: Default::default(),
        })?
        .into_direct_command()
        .context("could not make its sandbox")
}

/// The `PATH` of a server in a session with these `commands`: as the person's shell has it, less where
/// one of them could put a program.
pub(super) fn search(commands: &PermissionProfile, cwd: &Path) -> OsString {
    let given = crate::detach::path().unwrap_or_default();
    Writes::of(commands, cwd).search(&given)
}

/// The program `name` in the person's `PATH`, less where a command of a session with these `commands` could
/// have put or changed it, and that `PATH`.
pub(crate) fn program(
    commands: &PermissionProfile,
    cwd: &Path,
    name: &str,
) -> Option<(PathBuf, OsString)> {
    let search = search(commands, cwd);
    let mut there = std::env::split_paths(&search).map(|folder| folder.join(name));
    let own = there.find(|own| own.is_file())?;
    let safe = Writes::of(commands, cwd).changed(&own).is_none();
    safe.then_some((own, search))
}

/// What commands of the session may write, which must be nothing of a server.
struct Writes<'a> {
    commands: FileSystemSandboxPolicy,
    cwd: &'a Path,
}

impl<'a> Writes<'a> {
    fn of(commands: &PermissionProfile, cwd: &'a Path) -> Self {
        let commands = commands.file_system_sandbox_policy();
        Self { commands, cwd }
    }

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

    /// Fails if a program or argument of `words` leads to where a command could change it. If the
    /// program is a script, so can its first line, and that of the interpreter there.
    fn check(&self, words: &[OsString], place: &Place<'_>) -> anyhow::Result<()> {
        for own in place.names(words)? {
            if let Some(at) = self.changed(&own.path) {
                bail!(
                    "{} leads to {}, where this session's commands can write. Put what the server \
                     needs into its extension, or where they cannot write",
                    own.word.to_string_lossy(),
                    at.display()
                );
            }
        }
        let Some(program) = words.first() else {
            return Ok(());
        };
        let there = place.folder.join(program);
        ensure!(
            there.is_file(),
            "could not find the program {}",
            there.display()
        );
        if let Some(name) = place.missing(program) {
            bail!(
                "could not find {} in PATH. Skel leaves out the folders where this session's commands \
                 can write",
                name.to_string_lossy()
            );
        }
        Ok(())
    }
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
    let input = end_of_input().context("could not watch its input")?;
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .with_context(|| format!("could not start {program}"))?;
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
        match wait(&ended, Some(&input), LOOKS) {
            Wake::Ended => break None,
            // Most servers end by themselves once their input does.
            Wake::Alone => break Some(FINISHES),
            Wake::Late if holds() => {}
            Wake::Late => {
                eprintln!("skel: this version is no longer approved, so Skel stopped it");
                break Some(Duration::ZERO);
            }
        }
    };
    if let Some(grace) = grace
        && !matches!(wait(&ended, None, grace), Wake::Ended)
    {
        tell(pid, libc::SIGTERM);
        if !matches!(wait(&ended, None, ENDS), Wake::Ended) {
            // The whole group again, and so the end of this process too.
            remove(&temporary.path);
            tell(pid, libc::SIGKILL);
        }
    } else {
        // What it left behind has nothing to do here any more.
        tell(pid, libc::SIGTERM);
    }
    let status = waiter
        .join()
        .ok()
        .context("could not wait for the server")?;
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

/// What `poll` has to be asked for about [`end_of_input`]. That a pipe ended it tells on Linux without
/// being asked.
const TELLS: libc::c_short = if cfg!(target_os = "macos") {
    libc::POLLIN
} else {
    0
};

/// What tells `poll` that the input of this process ended. Nothing is read from it here.
#[cfg(not(target_os = "macos"))]
fn end_of_input() -> std::io::Result<OwnedFd> {
    use std::os::fd::AsFd as _;
    std::io::stdin().as_fd().try_clone_to_owned()
}

/// On macOS `poll` does not wake for the end of a pipe while something in it waits to be read. A queue
/// of events does, and can be polled. It is told to wait for more than ever comes, or for the end.
#[cfg(target_os = "macos")]
fn end_of_input() -> std::io::Result<OwnedFd> {
    use std::os::fd::FromRawFd as _;
    // SAFETY: the queue is new and nobody else's, and the event lives through the call that reads it.
    unsafe {
        let queue = libc::kqueue();
        if queue == -1 {
            return Err(std::io::Error::last_os_error());
        }
        let queue = OwnedFd::from_raw_fd(queue);
        let mut event: libc::kevent = std::mem::zeroed();
        event.ident = libc::STDIN_FILENO as libc::uintptr_t;
        event.filter = libc::EVFILT_READ;
        event.flags = libc::EV_ADD;
        event.fflags = libc::NOTE_LOWAT;
        event.data = libc::c_int::MAX as libc::intptr_t;
        let null = std::ptr::null;
        let none = std::ptr::null_mut();
        if libc::kevent(queue.as_raw_fd(), &event, 1, none, 0, null()) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(queue)
    }
}

/// Waits for the end of the server, which writes to `ended`, for that of its `input` if that is
/// asked for, or for as long as `most`.
fn wait(ended: &PipeReader, input: Option<&OwnedFd>, most: Duration) -> Wake {
    let until = Instant::now() + most;
    let on = |fd, events| libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    let input = input.map_or(-1, AsRawFd::as_raw_fd);
    let mut both = [on(ended.as_raw_fd(), libc::POLLIN), on(input, TELLS)];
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
