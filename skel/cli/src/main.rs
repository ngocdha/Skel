//! Entry point for the `skel` CLI binary.
//!
//! Coordinates CLI subcommands (`exec`, `resume`, `sessions`, `init`, `doctor`, `extensions`,
//! `stop`, `--window`, `--host`, `--ssh`), session setup, profile/route validation, tool
//! registration, crash-recovery checks, and interactive (TUI / plain) or unattended execution.

mod alert;
#[cfg(unix)]
mod antigravity;
mod awake;
mod budget;
mod chatgpt;
mod claude;
mod config;
mod counters;
mod cut_off;
#[cfg_attr(not(unix), path = "detach_other.rs")]
mod detach;
mod doctor;
mod effort;
mod export;
mod extensions;
mod failure;
mod hygiene;
mod init;
#[cfg(unix)]
mod key_file;
mod mcp;
mod models;
mod network;
#[cfg(unix)]
mod panels;
mod preview;
mod profile;
mod prompt;
mod prune;
mod read;
mod read_only;
mod recall;
mod route;
mod servers;
#[cfg(unix)]
mod services;
mod sessions;
mod skills;
#[cfg(unix)]
mod spending;
#[cfg(unix)]
mod ssh;
mod terminal;
mod tools;
mod tui;
#[cfg(unix)]
mod window;
mod worktree;

use std::io::IsTerminal;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;
use codex_config::ProfileV2Name;
use codex_core::config::ApprovalGuidance;
use codex_core::config::BackgroundLifetime;
use codex_core_api::Arg0DispatchPaths;
use codex_core_api::AuthManager;
use codex_core_api::CodexAppsToolsCache;
use codex_core_api::CodexHomeUserInstructionsProvider;
use codex_core_api::Config;
use codex_core_api::EnvironmentManager;
use codex_core_api::EventMsg;
use codex_core_api::ExecServerRuntimeOptions;
use codex_core_api::ExtensionRegistryBuilder;
use codex_core_api::Feature;
use codex_core_api::InitialHistory;
use codex_core_api::ModelCatalogSettings;
use codex_core_api::NewThread;
use codex_core_api::SessionSource;
use codex_core_api::StartThreadOptions;
use codex_core_api::ThreadId;
use codex_core_api::ThreadManager;
use codex_core_api::ThreadStoreBuilder;
use codex_core_api::arg0_dispatch_with_setup;
use codex_core_api::build_startup_models;
use codex_core_api::find_codex_home;
use codex_core_api::init_state_db;
use codex_core_api::local_agent_graph_store_from_state_db;
use codex_core_api::passthrough_image_store;
use codex_core_api::resolve_installation_id;
use codex_core_api::set_default_originator;
use codex_history::ResumedHistory;
use codex_history::RolloutItem;
use codex_http_client::HttpClientFactory;
use codex_http_client::OutboundProxyPolicy;
use codex_protocol::openai_models::ToolMode;
use codex_protocol::protocol::SessionRoute;
use codex_protocol::protocol::TruncationPolicy;
use codex_thread_store::ListThreadsParams;
use codex_thread_store::LoadThreadHistoryParams;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::SortDirection;
use codex_thread_store::ThreadSortKey;
use codex_thread_store::ThreadStore;
use skel_events::window::Confirms;
use terminal::Outcome;
use terminal::Signals;
use terminal::Terminal;
use tokio::time::timeout;
use uuid::Uuid;

#[derive(Parser)]
#[command(version, about = "A coding agent for your terminal")]
struct Args {
    /// Use the profile in NAME.config.toml in the Skel home (SKEL_HOME, or ~/.skel). Without
    /// this option, a resumed session keeps its profile. A new one uses `default_profile` under
    /// `[skel]` in config.toml, or else the only profile, if its server is on this machine or
    /// your network.
    #[arg(long, global = true, value_name = "NAME")]
    profile: Option<ProfileV2Name>,
    /// Work in DIR, and use its project settings. To resume a session, name the folder it
    /// started in.
    #[arg(short = 'C', long, global = true, value_name = "DIR")]
    cd: Option<PathBuf>,
    /// Work in the Git worktree that has BRANCH checked out. If there is none, Skel creates
    /// it beside the Skel home, and the branch too if it is new. The worktree stays until you
    /// delete it, or until `skel sessions prune --apply` finds that nothing needs it.
    #[arg(long, global = true, value_name = "BRANCH")]
    worktree: Option<String>,
    /// The model that the person picked in the desktop window for a new session.
    #[arg(skip)]
    picked: Option<String>,
    /// The new session of the desktop window goes on from a part of another one.
    #[arg(skip)]
    fork: Option<Fork>,
    /// Confirm, for this run, that usage credits and paid overage are off for your Claude plan.
    /// Check this yourself: Skel also asks Claude Code before each turn, but often gets no answer,
    /// and then sends the message anyway.
    #[arg(long, global = true, alias = "verified-team-credits-disabled")]
    verified_credits_disabled: bool,
    /// Confirm, for this run, that the ChatGPT account signed in as LABEL can only spend what
    /// its plan includes.
    #[arg(long, global = true, value_name = "LABEL")]
    verified_chatgpt_account: Option<String>,
    /// What this Skel is to be instead if it cannot begin, as a JSON list of arguments: the session
    /// that `/sessions` left for this one.
    #[arg(long, hide = true)]
    or_else: Option<String>,
    /// Use Codex's prompt and tools instead of Skel's own. A session keeps the ones it
    /// started with, so resume it with the same option.
    #[arg(long, global = true)]
    codex_defaults: bool,
    /// Allow no edits, network access or approvals in this run, whatever the profile allows. The
    /// model gets no tool that edits files, and none from MCP servers.
    #[arg(long, global = true)]
    read_only: bool,
    /// Stop after sending the model COUNT requests in this run, retries included.
    #[arg(long, global = true, value_name = "COUNT")]
    max_requests: Option<u64>,
    /// Stop once the session has used this many tokens, input and output together, earlier runs
    /// included.
    #[arg(long, global = true, value_name = "TOKENS")]
    max_tokens: Option<u64>,
    /// Stop once the session has cost this many US dollars, earlier runs included. The profile
    /// has to name the model's price under `[skel.price]`.
    #[arg(long, global = true, value_name = "USD")]
    max_spend: Option<f64>,
    /// Print JSON lines instead of only the answer. The run is unattended, as with `exec`.
    #[arg(long, global = true)]
    json: bool,
    /// Use a plain line prompt instead of the terminal interface. Skel also does this when TERM
    /// is unset or `dumb`, or stdout or stderr is not a terminal. With piped stdin it runs one
    /// unattended turn instead.
    #[arg(long, global = true)]
    plain: bool,
    /// Let the session keep running without this terminal. Detach with ctrl+q, or by closing the
    /// terminal. `skel resume` returns to the session, and `skel stop` ends it.
    #[arg(long, global = true)]
    detachable: bool,
    /// Run the session on HOST, and reconnect if the connection is lost. HOST is any name that
    /// `ssh` accepts. It needs its own Skel and profile, and --cd names a folder there.
    #[arg(long, global = true, value_name = "HOST")]
    ssh: Option<String>,
    /// Who comes over SSH: the same one again takes the session back from its own
    /// connection that was lost.
    #[arg(long, global = true, hide = true)]
    visitor: Option<Uuid>,
    /// Which of that one's connections this is.
    #[arg(long, global = true, hide = true, default_value_t)]
    visit: u32,
    /// The session that visitor wants, which is started if there is none.
    #[arg(long, global = true, hide = true, value_parser = ThreadId::from_string)]
    session_id: Option<ThreadId>,
    /// The session that `resume` alone goes on with, where that also gave the profile.
    #[arg(long, hide = true, value_parser = ThreadId::from_string)]
    latest: Option<ThreadId>,
    /// The host this machine was reached by.
    #[arg(long, global = true, hide = true)]
    via: Option<String>,
    /// The session's own process, which the one in the terminal starts.
    #[arg(long, hide = true)]
    host: bool,
    /// The engine of a desktop window, which starts it. What a session needs comes from there.
    #[arg(long, hide = true, exclusive = true)]
    window: bool,
    /// What happens at exit to servers that commands left running. `session` stops them.
    /// `detached` keeps those without a sandbox, and on macOS sandboxed ones too. It works only in
    /// unattended runs.
    #[arg(
        long,
        global = true,
        value_enum,
        default_value_t,
        value_name = "LIFETIME"
    )]
    background: Background,
    #[command(subcommand)]
    command: Option<Command>,
}

/// What the person confirmed of their account for this run, as the options say it: to come back they
/// have to confirm it again.
pub(crate) fn confirms(credits_disabled: bool, chatgpt: Option<&str>) -> Option<String> {
    if credits_disabled {
        return Some("--verified-credits-disabled".into());
    }
    let label = skel_tui::quoted(chatgpt?);
    Some(format!("--verified-chatgpt-account {label}"))
}

/// What happens at exit to processes that commands left running in the background.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
enum Background {
    #[default]
    Session,
    Detached,
}

/// Map `--background` to the core setting. Only an unattended run may leave
/// processes running after Skel exits.
fn background_lifetime(background: Background, batch: bool) -> anyhow::Result<BackgroundLifetime> {
    match background {
        Background::Session => Ok(BackgroundLifetime::Session),
        Background::Detached => {
            ensure!(
                batch,
                "--background detached needs an unattended run: use exec, --json or piped stdin"
            );
            Ok(BackgroundLifetime::Detached)
        }
    }
}

#[derive(Subcommand)]
enum Command {
    #[command(flatten)]
    Chatgpt(chatgpt::Command),
    /// Run one task without asking you anything, and print the answer, or JSON lines with --json.
    Exec {
        /// Do not save the session, so it cannot be resumed. It gets no MCP servers.
        #[arg(long)]
        ephemeral: bool,
        /// The task. Without it, Skel reads the task from stdin.
        prompt: Option<String>,
    },
    /// Stop a background session and the commands it runs.
    Stop {
        /// The session's ID. Without it, Skel stops the one running in this folder.
        #[arg(value_parser = ThreadId::from_string)]
        thread_id: Option<ThreadId>,
    },
    /// Write a profile for a model server that is running on this machine or your network. It is
    /// called `local` unless you set --profile. Uses no tokens and contacts no hosted service.
    Init {
        /// The server's address, on this machine or your network. Without it, Skel looks for a
        /// server on this machine.
        #[arg(long, value_name = "URL")]
        url: Option<String>,
        /// The model's ID on the server.
        #[arg(long, value_name = "ID")]
        model: Option<String>,
        /// Replace an existing profile, and keep a copy of the old one beside it.
        #[arg(long)]
        force: bool,
    },
    /// Check the settings, the sandbox, the model servers and how keys are stored. Uses no tokens
    /// and contacts no hosted service. Exits with 1 if a check fails.
    Doctor,
    /// List this folder's saved sessions, last used first, and show which are running. Also
    /// prunes old sessions and exports one.
    #[command(args_conflicts_with_subcommands = true)]
    Sessions {
        #[command(flatten)]
        which: sessions::Which,
        #[command(subcommand)]
        command: Option<sessions::Command>,
    },
    /// List, approve, revoke or import extensions. Approving needs a terminal, and an extension
    /// that changes has to be approved again.
    Extensions {
        #[command(subcommand)]
        command: Option<extensions::Command>,
    },
    /// Continue a saved session in the folder it started in, or return to a background session.
    Resume {
        /// Take over a session that is open in another terminal.
        #[arg(long)]
        take_over: bool,
        /// Send an old session, whose record names no provider, to the provider of the profile
        /// that --profile names.
        #[arg(long, requires = "thread_id")]
        confirm_legacy_route: bool,
        /// Confirm that you checked what a command, a patch or an MCP tool did before a crash cut
        /// it off, and continue. Only for runs without the terminal interface, which asks you.
        #[arg(long, requires = "thread_id")]
        confirm_cut_off: bool,
        /// The session's ID. Without it, Skel resumes the last session in this folder, unattended
        /// runs included. With --profile, it has to have the same provider and model too.
        #[arg(value_parser = ThreadId::from_string)]
        thread_id: Option<ThreadId>,
        /// A message to send right away. It needs THREAD_ID before it.
        prompt: Option<String>,
    },
    /// Run commands and serve files here for Skel on another machine, over stdin and stdout.
    /// That machine starts it, for example through ssh, from its environments.toml.
    ExecServer,
    /// Start an MCP server for a session, which alone knows what LAUNCH has to say.
    #[cfg(unix)]
    #[command(hide = true)]
    McpServer { launch: String },
}

fn main() -> ExitCode {
    // glibc gives threads up to eight heaps a core, and each keeps what it once used.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it sets a number inside the allocator, before there is a second thread.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
    // It only passes lines on, so it needs nothing of what comes next.
    #[cfg(unix)]
    if let [_, own, socket] = &std::env::args_os().collect::<Vec<_>>()[..]
        && own == codex_antigravity::bridge::ARGUMENT
    {
        let done = codex_antigravity::bridge::run(std::path::Path::new(socket));
        return ExitCode::from(u8::from(done.is_err()));
    }
    // Let the runtime and the arg0 alias guard drop before returning the status.
    let setup = || {
        // The system takes the name of a process from what was started, which can be /proc/self/exe.
        #[cfg(target_os = "linux")]
        // SAFETY: it copies the name, which ends with a zero.
        unsafe {
            libc::prctl(libc::PR_SET_NAME, c"skel".as_ptr());
        }
        detach::prepare()?;
        #[cfg(unix)]
        window::prepare()?;
        config::isolate_home()
    };
    match arg0_dispatch_with_setup(setup, run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            #[cfg(unix)]
            let err = match err.downcast::<Anew>() {
                Ok(anew) => anew.begin(),
                Err(err) => err,
            };
            let Exit { code, error } = Exit::of(&err);
            if let Some(error) = error {
                // The text can come from a server, as in a failed request.
                terminal::complain(&format!("skel: {error}"));
            }
            ExitCode::from(code)
        }
    }
}

/// Set once this process does what it was asked: its session's thread runs, or a command that
/// starts none has its arguments. What fails before that sent nothing to a model.
static BEGAN: AtomicBool = AtomicBool::new(false);

fn began() {
    BEGAN.store(true, Ordering::Relaxed);
}

/// The run failed: the model, a request or Skel itself, once it had begun.
const FAILED: u8 = 1;
/// The run did not begin: the arguments, the settings or a policy refused it. Clap ends with the
/// same status for arguments it cannot read.
const REFUSED: u8 = 2;
/// An approval or an answer was needed that nobody gave.
const BLOCKED: u8 = 3;
/// A ceiling on requests, tokens or spending stopped the run.
const LIMITED: u8 = 4;
/// Stopped from outside, as a shell says it of Ctrl-C.
const CANCELLED: u8 = 130;

/// How a run that did not go well ends: its status, and what is said of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Exit {
    code: u8,
    error: Option<String>,
}

impl Exit {
    fn of(err: &anyhow::Error) -> Self {
        Self::after(err, BEGAN.load(Ordering::Relaxed))
    }

    /// `began` says whether the run had begun when it failed.
    fn after(err: &anyhow::Error, began: bool) -> Self {
        // The session's own process said so already.
        if let Some(exit) = err.downcast_ref::<Self>() {
            return exit.clone();
        }
        let outcome = err.downcast_ref::<Outcome>();
        // A bare outcome was already reported. A denial can carry a failure.
        let told = outcome.is_none() || err.source().is_some();
        let error = match outcome {
            // Why it stopped is the whole of it.
            Some(Outcome::Limited) => err.to_string(),
            _ => format!("{err:#}"),
        };
        Self {
            code: match outcome {
                Some(Outcome::Denied) => BLOCKED,
                Some(Outcome::Cancelled) => CANCELLED,
                Some(Outcome::Limited) => LIMITED,
                None if began => FAILED,
                None => REFUSED,
            },
            error: told.then_some(error),
        }
    }
}

impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.error.as_deref().unwrap_or("the session failed"))
    }
}

impl std::error::Error for Exit {}

/// `/new`: the session ended in good order, and this process becomes that of another one. Nothing of
/// the first is left to be made twice that way.
#[cfg(unix)]
#[derive(Debug)]
struct Anew {
    exe: PathBuf,
    words: Vec<std::ffi::OsString>,
}

#[cfg(unix)]
impl std::fmt::Display for Anew {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("begin another session")
    }
}

#[cfg(unix)]
impl std::error::Error for Anew {}

#[cfg(unix)]
impl Anew {
    /// Comes back only when it failed.
    fn begin(self) -> anyhow::Error {
        use std::os::unix::process::CommandExt;
        let mut own = std::process::Command::new(&self.exe);
        own.arg0("skel").args(&self.words);
        // As the person's shell has it, without this process's helpers.
        match detach::path() {
            Some(path) => own.env("PATH", path),
            None => own.env_remove("PATH"),
        };
        anyhow::Error::from(own.exec()).context(format!("start {}", self.exe.display()))
    }
}

/// The session that was to take the place of another one was refused with `err`. That one comes back
/// then, and the person reads why. What ended later, or was stopped, has ended.
#[cfg(unix)]
fn go_back(
    err: anyhow::Error,
    back: &str,
    folder: Option<PathBuf>,
    exe: Option<PathBuf>,
) -> anyhow::Error {
    let Exit { code, error } = Exit::of(&err);
    let words: Result<Vec<std::ffi::OsString>, _> = serde_json::from_str::<Vec<String>>(back)
        .map(|words| words.into_iter().map(Into::into).collect());
    let (true, Ok(mut words), Some(exe)) = (code == REFUSED, words, exe) else {
        return err;
    };
    if err.is::<Anew>() {
        return err;
    }
    if let Some(error) = error {
        terminal::complain(&format!("skel: {error}"));
    }
    terminal::complain("Skel goes back to the session before.");
    if let Some(folder) = folder {
        words.splice(0..0, ["--cd".into(), folder.into()]);
    }
    Anew { exe, words }.into()
}

async fn run(paths: Arg0DispatchPaths) -> anyhow::Result<()> {
    let args = Args::parse();
    #[cfg(unix)]
    if window::is_engine() {
        ensure!(
            args.window && args.command.is_none(),
            "--window takes nothing else"
        );
        return window::serve(paths).await;
    }
    ensure!(!args.window, "--window is only for skel-desktop");
    let (back, folder) = (args.or_else.clone(), args.cd.clone());
    let exe = config::itself(&paths);
    let done = session(args, paths, None).await;
    match (done, back) {
        #[cfg(unix)]
        (Err(err), Some(back)) => Err(go_back(err, &back, folder, exe)),
        (done, _) => done,
    }
}

/// The desktop window in the place of a terminal.
#[cfg(unix)]
type Front = window::Front;
/// There is none on this system.
#[cfg(not(unix))]
type Front = std::convert::Infallible;

/// Does what `args` say, for the window if there is one.
async fn session(
    args: Args,
    paths: Arg0DispatchPaths,
    mut window: Option<Front>,
) -> anyhow::Result<()> {
    let host = detach::is_host();
    ensure!(args.host == host, "--host is only for Skel itself");
    if let Some(Command::Stop { thread_id }) = args.command {
        ensure!(
            args.worktree.is_none(),
            "skel stop does not take --worktree. Give it a session's ID, or --cd for the folder it runs in"
        );
        began();
        #[cfg(unix)]
        if let Some(host) = args.ssh {
            return ssh::stop(&host, thread_id, args.cd).await;
        }
        let folder = args.cd.unwrap_or_else(|| ".".into());
        return detach::stop(&find_codex_home()?, thread_id, &folder).await;
    }
    if let Some(Command::Init { url, model, force }) = args.command {
        ensure!(
            args.ssh.is_none()
                && args.cd.is_none()
                && args.worktree.is_none()
                && !args.json
                && !args.read_only,
            "skel init takes only --profile, --url, --model and --force"
        );
        began();
        let wanted = init::Wanted {
            profile: args.profile,
            url,
            model,
            force,
        };
        return init::run(&find_codex_home()?, wanted).await;
    }
    if let Some(Command::Doctor) = args.command {
        ensure!(
            args.ssh.is_none() && args.cd.is_none() && args.worktree.is_none() && !args.json,
            "skel doctor takes only --profile. To check another machine, run it there"
        );
        began();
        return match doctor::run(&find_codex_home()?, args.profile).await? {
            true => Ok(()),
            // Each failure was said already.
            false => Err(Exit {
                code: FAILED,
                error: None,
            }
            .into()),
        };
    }
    if let Some(Command::Extensions { command }) = args.command {
        ensure!(
            args.ssh.is_none()
                && args.cd.is_none()
                && args.worktree.is_none()
                && args.profile.is_none()
                && !args.json
                && !args.read_only,
            "skel extensions takes none of these options: extensions apply to every folder and \
             profile. To manage another machine's extensions, run it there"
        );
        began();
        return extensions::run(&find_codex_home()?, command);
    }
    if let Some(Command::Sessions { which, command }) = args.command {
        let sessions::Which { all, most, find } = match command {
            None => which,
            Some(sessions::Command::List(which)) => which,
            Some(sessions::Command::Here(command)) => {
                ensure!(
                    args.ssh.is_none(),
                    "skel sessions prune and export work only on this machine. For another one, run \
                     them there with ssh HOST skel sessions …"
                );
                ensure!(
                    args.worktree.is_none()
                        && args.profile.is_none()
                        && !args.json
                        && !args.detachable
                        && !args.read_only,
                    "skel sessions prune and export take only their own options and --cd"
                );
                began();
                let folder = args.cd.unwrap_or_else(|| ".".into());
                return command.run(&find_codex_home()?, &folder).await;
            }
        };
        ensure!(
            args.worktree.is_none() && !args.json && !args.detachable,
            "skel sessions takes only --all, --most, --find, --profile, --cd and --ssh"
        );
        sessions::wanted(most, find.as_deref())?;
        began();
        let profile = args.profile.map(|profile| profile.to_string());
        #[cfg(unix)]
        if let Some(host) = args.ssh {
            return ssh::sessions(&host, all, most, find, profile, args.cd).await;
        }
        let folder = args.cd.unwrap_or_else(|| ".".into());
        let folder = (!all).then_some(folder.as_path());
        return sessions::list(
            &find_codex_home()?,
            folder,
            profile,
            most,
            find.as_deref(),
            args.via.as_deref(),
        )
        .await;
    }
    #[cfg(unix)]
    if let Some(Command::McpServer { launch }) = args.command {
        let helper = paths.codex_linux_sandbox_exe;
        return mcp::serve::run(&find_codex_home()?, &launch, helper.as_deref());
    }
    if let Some(Command::ExecServer) = args.command {
        ensure!(
            args.profile.is_none() && args.ssh.is_none() && args.cd.is_none() && !args.read_only,
            "skel exec-server takes no options: the Skel that connects to it sets the folder and the sandbox"
        );
        let options = ExecServerRuntimeOptions::from_optional_paths(
            paths.codex_self_exe,
            paths.codex_linux_sandbox_exe,
        )?;
        let http = HttpClientFactory::new(OutboundProxyPolicy::ReqwestDefault);
        began();
        return codex_exec_server::run_main("stdio", options, http)
            .await
            .map_err(|err| anyhow::anyhow!("{err}"));
    }
    let asked = budget::Asked {
        requests: args.max_requests,
        tokens: args.max_tokens,
        spend: args.max_spend,
    };
    #[cfg(unix)]
    if let Some(host) = args.ssh {
        let (resume, confirm_legacy_route, take_over) = match args.command {
            None => (ssh::Resume::No, false, false),
            Some(Command::Resume {
                prompt: None,
                thread_id,
                confirm_legacy_route,
                confirm_cut_off: false,
                take_over,
            }) => {
                let resume = thread_id.map_or(ssh::Resume::Latest, ssh::Resume::Thread);
                (resume, confirm_legacy_route, take_over)
            }
            Some(Command::Resume {
                confirm_cut_off: true,
                ..
            }) => bail!(
                "{} is not needed with --ssh: Skel asks you once the session is open",
                cut_off::CONFIRM
            ),
            Some(Command::Resume { .. }) => bail!(
                "with --ssh, type the prompt once the session is open: after a reconnect, Skel could send it twice"
            ),
            Some(_) => {
                bail!(
                    "--ssh works only with the terminal interface. For other commands, run ssh {host} skel …"
                )
            }
        };
        ensure!(
            !args.json && !args.plain && args.background == Background::Session && tui::available(),
            "--ssh needs the terminal interface"
        );
        return ssh::run(ssh::Remote {
            host,
            // The profiles are the other machine's. Without a name its Skel takes one as this one
            // would here, and shows which.
            profile: args.profile.map(|profile| profile.to_string()),
            cd: args.cd,
            worktree: args.worktree,
            codex_defaults: args.codex_defaults,
            read_only: args.read_only,
            ceilings: asked,
            team_credits_disabled: args.verified_credits_disabled,
            chatgpt_account: args.verified_chatgpt_account,
            resume,
            confirm_legacy_route,
            take_over,
        })
        .await;
    }
    #[cfg(not(unix))]
    ensure!(args.ssh.is_none(), "--ssh is not supported on this system");
    let home = find_codex_home()?;
    let unnamed = args.profile.is_none();
    let mut latest = args.latest;
    let known = match args.profile.clone() {
        Some(profile) => profile::Known {
            named: Some(profile),
            ..Default::default()
        },
        None => {
            // Such a session does not say where it went before.
            ensure!(
                !matches!(
                    args.command,
                    Some(Command::Resume {
                        confirm_legacy_route: true,
                        ..
                    })
                ),
                "--confirm-legacy-route needs --profile NAME, to say which provider may receive the session"
            );
            let record = on_record(&home, &args).await?;
            latest = record.as_ref().map(|(thread_id, _)| *thread_id);
            let recorded = record.and_then(|(thread_id, profile)| Some((thread_id, profile?)));
            let default = config::default_profile(&home).await?;
            let there = config::profile_names(&home);
            // A session that runs can be come back to even when its profile's file has a mistake
            // by now, so the file is read only where nothing else names a profile.
            let recalled = recorded
                .as_ref()
                .is_some_and(|(_, name)| there.iter().any(|own| own.as_str() == name));
            let on_device = match there.as_slice() {
                [only] if default.is_none() && !recalled => config::on_device(&home, only)
                    .await
                    .with_context(|| format!("profile {only}"))?,
                _ => false,
            };
            profile::Known {
                named: None,
                recorded,
                default,
                there,
                on_device,
            }
        }
    };
    let took = profile::choose(known, &home)?;
    // Said once to whoever named none. The session's own process is given the name, and a
    // connection that is made again comes to a session that shows it.
    if args.visit <= 1
        && let Some(told) = took.told(&home)
    {
        eprintln!("{told}");
    }
    let profile = took.profile;
    let _ = set_default_originator("skel".to_string());
    // The session's own process has no terminal. The one that started it has. A run that nobody
    // attends is one turn, and `--json` alone says what its stdout carries.
    let batch = !host
        && window.is_none()
        && (args.json
            || matches!(args.command, Some(Command::Exec { .. }))
            || !std::io::stdin().is_terminal());
    let interface = host || window.is_some() || !batch && !args.plain && tui::available();
    ensure!(
        interface || !args.detachable,
        "--detachable needs the terminal interface"
    );
    let background = background_lifetime(args.background, batch)?;
    let mut take_over = false;
    let mut confirm_cut_off = false;
    let (mut resume, prompt, ephemeral, confirm_legacy_route) = match args.command {
        Some(Command::Exec { prompt, ephemeral }) => (None, prompt, ephemeral, false),
        Some(Command::Resume {
            thread_id,
            prompt,
            confirm_legacy_route,
            confirm_cut_off: looked,
            take_over: anyway,
        }) => {
            take_over = anyway;
            confirm_cut_off = looked;
            ensure!(
                !(looked && interface),
                "{} is only for runs without the terminal interface, which asks you once the session is open",
                cut_off::CONFIRM
            );
            // Only the interface shows which session it is before the prompt for it is written.
            ensure!(
                thread_id.is_some() || interface,
                "without the terminal interface, resume needs the session's ID"
            );
            let resume = thread_id.map_or(Resume::Latest(latest), Resume::Thread);
            (Some(resume), prompt, false, confirm_legacy_route)
        }
        None => (
            None,
            None,
            args.fork.as_ref().is_some_and(|own| own.aside),
            false,
        ),
        Some(
            Command::Stop { .. }
            | Command::Init { .. }
            | Command::Doctor
            | Command::Sessions { .. }
            | Command::Extensions { .. }
            | Command::ExecServer,
        ) => unreachable!("it was done above"),
        #[cfg(unix)]
        Some(Command::McpServer { .. }) => unreachable!("it was done above"),
        Some(Command::Chatgpt(command)) => {
            // One login serves every ChatGPT profile, and needs none to be there: Skel itself says
            // `--profile chatgpt` for it, a session that renews its token included.
            let own = profile.to_string() == config::CHATGPT
                || config::provider(&find_codex_home()?, &profile)
                    .await
                    .is_ok_and(|provider| provider == config::CHATGPT);
            ensure!(
                own && !args.verified_credits_disabled
                    && args.verified_chatgpt_account.is_none()
                    && !args.json
                    && !args.detachable
                    && !args.read_only
                    && args.cd.is_none()
                    && args.worktree.is_none(),
                "use skel --profile chatgpt login [status|verify] or logout"
            );
            began();
            return chatgpt::run(command).await;
        }
    };
    ensure!(
        prompt.as_ref().is_none_or(|text| !text.trim().is_empty()),
        "empty prompt"
    );
    // However the profile was come by, only the command line says this of its account.
    let confirmed = config::Confirmed {
        credits: args.verified_credits_disabled,
        account: args.verified_chatgpt_account.is_some(),
    };
    // Before anything starts. A session that runs already tells its provider itself, so there this
    // is not asked: its profile can have been changed since.
    let mut fits = may_start(&home, &profile, confirmed, confirm_legacy_route).await;
    let visit = detach::Visit {
        profile: profile.to_string(),
        take_over,
        visitor: args.visitor.map(|visitor| skel_tui::Visitor {
            name: visitor.to_string(),
            visit: args.visit,
        }),
        prompt: prompt.clone(),
        confirmed,
        via: args.via.clone(),
    };
    // A visitor's session is the same one each time, whatever became of it. When they named none,
    // an earlier connection of theirs may have chosen it.
    let chosen = || match (resume, args.visitor) {
        #[cfg(unix)]
        (Some(Resume::Latest(_)), Some(visitor)) => ssh::chosen(&home, visitor, None),
        _ => Ok(None),
    };
    // The first connection finds what is there. On a later one another process of the same visitor
    // can have the session at this moment.
    let returns = args.visitor.is_some() && args.visit > 1;
    if interface && !host && window.is_none() {
        let named = match resume {
            Some(Resume::Thread(thread_id)) => Some(thread_id),
            _ => args.session_id,
        };
        // What the command line did not say was settled here, and is not settled twice.
        let mut settled = vec![];
        if unnamed {
            settled.push(format!("--profile={profile}"));
        }
        if let Some(Resume::Latest(Some(thread_id))) = resume {
            settled.push(format!("--latest={thread_id}"));
        }
        let deadline = Instant::now() + TAKES;
        let mut waits = false;
        loop {
            // Looked up each time: that earlier connection may still be about to choose.
            let named = named.or(chosen()?);
            if let Some(thread_id) = named
                && detach::attach(&home, thread_id, visit.clone()).await?
            {
                return Ok(());
            }
            fits?;
            fits = Ok(());
            if !args.detachable {
                break;
            }
            let exe = config::itself(&paths);
            let shown = detach::launch(&home, exe, visit.clone(), &settled).await;
            let again = shown
                .as_ref()
                .is_err_and(|err| Exit::of(err).code == detach::AGAIN);
            if !again {
                return shown;
            }
            ensure!(
                Instant::now() < deadline,
                "{} is still open in another process, or its worktree is still being created",
                named.map_or("the session".into(), |thread_id| format!(
                    "session {thread_id}"
                ))
            );
            if !std::mem::replace(&mut waits, true) {
                eprintln!("Waiting for another process to release the session");
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    fits?;
    // The first request names the system. On Linux finding it out runs other programs, so that is
    // done beside the rest of the start.
    drop(tokio::task::spawn_blocking(
        codex_login::default_client::get_codex_user_agent,
    ));
    let earlier = chosen()?;
    let wanted = args.session_id.or(earlier);
    let (mut cd, mut worktree) = (args.cd, args.worktree);
    if let Some(thread_id) = wanted {
        match saved_folder(&home, thread_id).await? {
            Some(folder) => {
                // It has its folder, whatever branch is checked out there by now. A folder that the
                // person names for a session of theirs is first compared, as without a visitor.
                if args.visit > 1 || (cd.is_none() && worktree.is_none()) {
                    (cd, worktree) = (Some(folder), None);
                }
                resume = Some(Resume::Thread(thread_id));
            }
            // It ended with nothing said in it, so there is nothing to go on from.
            None if earlier.is_some() => resume = None,
            None => ensure!(resume.is_none(), "no saved session {thread_id}"),
        }
    }
    let cd = match worktree {
        Some(branch) => {
            // A mistyped profile must not leave a worktree behind.
            config::has_profile(&home, &profile)?;
            let from = cd.unwrap_or_else(|| ".".into());
            // A saved session has its folder already.
            let open = |create| worktree::open(&branch, &from, home.as_path(), create);
            // The process of a connection that was lost can be about to make the same one.
            let folder = open(resume.is_none()).or_else(|err| match open(false) {
                Ok(folder) => Ok(folder),
                Err(now) if returns && format!("{now:#}").contains("is being made") => Err(again()),
                Err(_) => Err(err),
            });
            Some(folder?)
        }
        None => cd,
    };
    // Until the session is saved nothing else says that its worktree is needed. After `/new` and with
    // `--cd` it is in one too.
    let here = cd.as_deref().unwrap_or(Path::new("."));
    let _works_there = worktree::spare::hold(home.as_path(), here)?;
    let exe = config::itself(&paths);
    let picked = match &resume {
        // It keeps the one that it began with.
        Some(Resume::Thread(thread_id)) => models::picked(&home, *thread_id),
        _ => match &args.fork {
            Some(fork) => models::picked(&home, fork.from),
            None => args.picked,
        },
    };
    let mut config = config::load_with(
        home,
        profile.clone(),
        paths,
        ephemeral,
        cd,
        picked.as_deref(),
    )
    .await?;
    // The file can have changed since it was looked at, and this is what the session runs with.
    confirmed.fits(&config.model_provider_id)?;
    let provider = config.model_provider_id.clone();
    #[cfg(unix)]
    if let Some(window) = &mut window {
        window.uses(&provider);
    }
    if args.codex_defaults {
        config::use_codex_defaults(&mut config)?;
    }
    network::apply(&mut config).await?;
    let folder = config.cwd.to_path_buf();
    let settings = config::settings(&config)?;
    // The profile says what the session may do at the most. The mode narrows this run alone.
    let mode = read_only::ReadOnly::of(&config);
    let (ceilings, price) = config::ceilings(&config)?;
    let budget = budget::Budget::new(asked.or(ceilings), price)?;
    // Before the thread starts, and with it the first command.
    if settings.unix_sockets {
        codex_sandboxing::allow_unix_sockets();
    }
    prompt::apply(&mut config, batch);
    // Whoever is there sees what is waited for, and can try again later.
    config.outlasts_busy_server &= batch;
    let (skills, of_skills) = match settings.skills {
        true => skills::Skills::look(&config.codex_home),
        false => (skills::Skills::none(&config.codex_home), vec![]),
    };
    let skills = Arc::new(skills);
    config.background_lifetime = background;
    let confirms = confirms(
        args.verified_credits_disabled,
        args.verified_chatgpt_account.as_deref(),
    );
    let account = args.verified_chatgpt_account.clone();
    let subscription = match args.verified_chatgpt_account {
        Some(label) => {
            let source = chatgpt::authorize(&mut config, &label).await?;
            eprintln!(
                "Using the ChatGPT plan of {label}, with the settings you confirmed. See your usage at https://chatgpt.com/settings/usage"
            );
            Some(source)
        }
        None => None,
    };
    let temperature = config.responses_temperature;
    let nearby = config::nearby(&config.model_provider);
    let ui = Terminal {
        unattended: batch,
        json: args.json,
        budget: budget.clone(),
        keep_background: background == BackgroundLifetime::Detached,
    };
    // Closing the terminal or stopping Skel must still shut the thread down,
    // so the processes its commands left running are stopped too. Listen
    // before the thread starts, so a signal during startup is not lost.
    let mut signals = Signals::new()?;
    // One that goes on from another shows what was said there, unless it is beside it.
    let resumed = resume.is_some() || args.fork.as_ref().is_some_and(|own| !own.aside);
    let prompt = match prompt {
        Some(text) => Some(text),
        // The interface has a composer of its own.
        None if interface => None,
        None => Some(
            ui.read_prompt(&mut signals)
                .await?
                .context("no prompt on stdin")?,
        ),
    };
    ensure!(
        prompt.as_ref().is_none_or(|text| !text.trim().is_empty()),
        "empty prompt"
    );
    config
        .startup_warnings
        .extend(config::context_there(&config).await);
    let recall = recall::Recall::of(&config);
    let described = interface.then(|| tui::describe(&config, &profile.to_string(), &recall));
    let own_effort = config.model_reasoning_effort.clone();
    let skel_tools = config.features.enabled(Feature::SkelTools);
    // Taken, since Core would say each of them again as the first turn begins.
    for warning in std::mem::take(&mut config.startup_warnings) {
        if !interface {
            eprintln!("warning: {}", skel_events::printable(&warning));
        }
    }
    if !interface {
        for line in &of_skills {
            eprintln!("{}", skel_events::printable(line));
        }
    }
    // It starts a process, so it goes beside the start.
    let sandbox = tokio::task::spawn_blocking({
        let permissions = match args.read_only {
            true => mode.permissions()?,
            false => config.permissions.effective_permission_profile(),
        };
        let cwd = config.cwd.to_path_buf();
        move || codex_sandboxing::system_bwrap_warning(&permissions, &cwd)
    });
    let codex_home = config.codex_home.to_path_buf();
    // Where cut output is kept for the model to read, a picture of the person's can be too.
    let reads_output = config
        .permissions
        .file_system_sandbox_policy()
        .can_read_local_path_with_cwd(&codex_home.join(SAVED_OUTPUT), config.cwd.as_path());
    let source = effort::Source {
        home: config.codex_home.clone(),
        profile: profile.clone(),
        cwd: folder.clone(),
    };
    // The plain prompt asks too, where somebody is there to answer.
    let attended = interface || !batch && std::io::stderr().is_terminal();
    // Only the interface shows a response before it is whole.
    let (watcher, previews) = preview::channel();
    let starting = start(
        config,
        &profile,
        (resume, args.fork.as_ref()),
        interface.then_some(watcher),
        subscription,
        (wanted, args.visitor, take_over, confirm_legacy_route),
        Guards {
            mode: mode.clone(),
            read_only: args.read_only,
            attended,
            goes_on: attended || confirm_cut_off,
            budget: budget.clone(),
            skills: Arc::clone(&skills),
        },
    );
    let started = match &mut window {
        None => starting.await,
        // Nobody would see a session whose window is gone by now.
        #[cfg(unix)]
        Some(window) => tokio::select! {
            started = starting => started,
            () = window.gone() => return Err(terminal::Stop::Signal("SIGHUP").into_error()),
        },
        #[cfg(not(unix))]
        Some(window) => match *window {},
    };
    let (
        manager,
        NewThread {
            thread_id, thread, ..
        },
        truncation,
        model,
        mut servers,
    ) = match started.map_err(|err| match (taken(&err), returns) {
        (true, true) => again(),
        (true, false) => {
            err.context("the session is open elsewhere; close it there first, then resume it here")
        }
        _ => err,
    })? {
        Started::Here(started) => *started,
        Started::Elsewhere(thread_id) if host => return detach::elsewhere(&thread_id),
        Started::Elsewhere(thread_id) if window.is_some() => {
            bail!("session {thread_id} is open elsewhere; close it there first")
        }
        Started::Elsewhere(thread_id) => {
            let shown = detach::attach(&codex_home, thread_id, visit).await?;
            ensure!(shown, "session {thread_id} has just ended; resume it again");
            return Ok(());
        }
    };
    began();
    // Tokens and money count for the whole session, so for what it used before this run too.
    if let (true, Some(budget)) = (resumed, &budget)
        && let Some(usage) = thread.token_usage_info().await
    {
        budget.began_with(&usage.total_token_usage);
    }
    let _saved_output_guard = SavedOutputGuard::new(codex_home.clone(), thread_id);
    // The interface knows when a turn runs. Without one there is nothing else to do.
    let mut awake = awake::Awake::new(settings.awake && !interface);
    awake.keep(batch);
    let mut host = match host {
        true => Some(detach::Host::new(&codex_home, &thread_id, provider)?),
        false => None,
    };
    let mut last = None;
    let mut over = tui::Over::Left;
    let sandbox = sandbox.await.ok().flatten();
    if !interface && let Some(warning) = &sandbox {
        eprintln!("warning: {warning}");
    }
    let notes = std::mem::take(&mut servers.notes);
    if !interface {
        for note in &notes {
            eprintln!("{note}");
        }
    }
    let cut_off = match (resumed, thread.rollout_path()) {
        (true, Some(path)) if !confirm_cut_off => cut_off::CutOff::in_file(&path).await,
        _ => Ok(None),
    };
    let result = match (cut_off, described) {
        // It could not be told whether to ask, so nothing goes on.
        (Err(err), _) => Err(err.context("read the session's file")),
        (Ok(cut_off), Some(mut described)) => {
            described.notes.extend(sandbox);
            described.notes.extend(notes);
            if model.assumed {
                described.notes.push(skel_events::GUESSED.into());
            }
            described
                .notes
                .extend(model.began.as_deref().map(other_version));
            described.notes.extend(of_skills);
            described.notes.extend(model.skills);
            if let Some(place) = &model.away {
                described.notes.push(format!(
                    "commands and files are on {place}, not on this machine"
                ));
            }
            let session = skel_tui::Session {
                thread_id: thread_id.to_string(),
                limit: model.limit,
                window: model.window,
                assumed: model.assumed,
                effort: model.effort,
                efforts: model.efforts,
                images: Some(model.images),
                pictures: (reads_output && model.away.is_none())
                    .then(|| codex_core_api::skel_output_dir(&codex_home, &thread_id)),
                skills: skills.listed(),
                left: model.left,
                prompt,
                resumed,
                detachable: host.is_some(),
                renews: cfg!(unix)
                    && host.is_none()
                    && window.is_none()
                    && args.via.is_none()
                    && confirms.is_none(),
                compares: cfg!(unix) && model.away.is_none(),
                confirms,
                codex_defaults: args.codex_defaults,
                account,
                via: args.via,
                keep: settings.earlier,
                ..described
            };
            let keeps = !ephemeral && (!resumed || args.fork.is_some());
            if let Some(model) = picked.as_deref().filter(|_| keeps) {
                models::keep(&codex_home, thread_id, model)
                    .context("keep which model was picked")?;
            }
            if let Some(fork) = args.fork.as_ref().filter(|own| !own.aside) {
                effort::copy(&codex_home, fork.from, thread_id);
            }
            let chosen =
                effort::Chosen::new(&codex_home, thread_id, own_effort.as_ref()).read_from(source);
            #[cfg(unix)]
            if let Some(window) = &mut window {
                window.works_away(model.away.is_some());
            }
            let place = match (host.as_mut(), window) {
                (Some(host), _) => tui::Place::Host(host, visit.visitor, codex_home),
                (None, Some(window)) => tui::Place::Window(window),
                (None, None) => tui::Place::Terminal,
            };
            let (result, terminal) = tui::session(
                &thread,
                session,
                previews,
                (settings, chosen, recall),
                (
                    mode.clone(),
                    budget.clone(),
                    cut_off,
                    skills,
                    servers,
                    asked,
                ),
                &mut signals,
                place,
            )
            .await;
            last = terminal;
            result.map(|own| over = own)
        }
        (Ok(cut_off), None) => {
            ui.session(
                &thread,
                thread_id,
                cut_off,
                prompt.unwrap_or_default(),
                profile.as_str(),
                temperature,
                nearby.map(|plain| skel_events::terms::nearby(plain).1),
                truncation,
                skel_tools,
                model.away.is_none().then_some(sandbox.is_none()),
                mode.is_on(),
                servers,
                &mut signals,
            )
            .await
        }
    };
    // With its first message it gets a file, and only then is there something to come back to.
    let saved = thread.rollout_path().is_some_and(|file| file.exists());
    let shutdown = timeout(Duration::from_secs(10), async {
        let result = thread.shutdown_and_wait().await;
        manager.remove_thread(&thread_id).await;
        result
    })
    .await
    .context("shutting down the session timed out")
    .and_then(|result| result.context("shut down the session"));
    drop(_saved_output_guard);
    let whole = shutdown.is_ok();
    let result = settle(result, shutdown);
    if let Some(host) = host {
        let ok = Exit {
            code: 0,
            error: None,
        };
        let exit = result.as_ref().err().map_or(ok, Exit::of);
        host.over(last, exit.code, exit.error, whole);
    }
    #[cfg(unix)]
    if over != tui::Over::Left && result.is_ok() {
        // What holds this session holds the next one too: read-only, and the ceilings it was given.
        let words = |profile: &str, codex: bool, resume: Option<String>| -> Vec<String> {
            // In one word, for a name that begins with a dash.
            let mut words = vec![format!("--profile={profile}")];
            words.extend(codex.then(|| "--codex-defaults".into()));
            words.extend(mode.is_on().then(|| "--read-only".into()));
            words.extend(asked.options());
            words.extend(resume.into_iter().flat_map(|id| ["resume".into(), id]));
            words
        };
        let own = |resume| words(profile.as_str(), args.codex_defaults, resume);
        // The folder is the session's own, a worktree's too. Nothing else of it goes on.
        let mut all: Vec<std::ffi::OsString> = vec!["--cd".into(), folder.into()];
        let next = match over {
            tui::Over::Instead(next) => {
                // Only the next one can tell whether its settings are still those it began with.
                let back = serde_json::to_string(&own(saved.then(|| thread_id.to_string())))?;
                all.extend(["--or-else".into(), back.into()]);
                words(&next.profile, next.codex, Some(next.id))
            }
            _ => own(None),
        };
        all.extend(next.into_iter().map(Into::into));
        let words = all;
        let exe = exe.context("cannot tell where this Skel is")?;
        return Err(Anew { exe, words }.into());
    }
    #[cfg(not(unix))]
    let _ = (over, folder, exe, saved);
    result
}

/// Cut command output saved for this session is only for the model to read
/// during it. Any leftover directory from an earlier crashed run on the same
/// thread is cleared on startup, and dropping the guard removes this session's
/// directory on exit or panic unwind. A running session holds a lock beside
/// its directory, so startup also clears directories that crashed sessions of
/// other threads left behind, and never those of a live session.
struct SavedOutputGuard {
    codex_home: std::path::PathBuf,
    thread_id: ThreadId,
    lock: Option<codex_core_api::SkelOutputLock>,
}

impl SavedOutputGuard {
    fn new(codex_home: std::path::PathBuf, thread_id: ThreadId) -> Self {
        // Another startup's stale-output sweep holds a thread's lock only
        // briefly. Wait it out, so a session does not run unlocked and have
        // its live output cleared by the next startup.
        let mut lock = None;
        for attempt in 0..LOCK_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(LOCK_RETRY);
            }
            lock = codex_core_api::acquire_skel_output_lock(&codex_home, &thread_id);
            if lock.is_some() {
                break;
            }
        }
        if lock.is_none() {
            eprintln!(
                "warning: another process has session {thread_id} open; \
                 its saved command output may be removed while this one runs"
            );
        }
        if lock.is_some() {
            remove_saved_output(&codex_home, &thread_id);
            remove_stale_saved_output(&codex_home, &thread_id);
        }
        Self {
            codex_home,
            thread_id,
            lock,
        }
    }
}

impl Drop for SavedOutputGuard {
    fn drop(&mut self) {
        if self.lock.is_some() {
            remove_saved_output(&self.codex_home, &self.thread_id);
        }
        // Dropping the lock unlinks the lock file while still holding it.
        self.lock.take();
    }
}

/// How often and how long a starting session tries for its output lock.
const LOCK_ATTEMPTS: u32 = 20;
const LOCK_RETRY: Duration = Duration::from_millis(25);

/// The folder Core saves cut output under, one folder per thread.
const SAVED_OUTPUT: &str = "skel-output";

/// Removes saved output of other threads whose lock no session holds.
fn remove_stale_saved_output(codex_home: &std::path::Path, own: &ThreadId) {
    let base = codex_home.join(SAVED_OUTPUT);
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    let threads = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let name = name.strip_suffix(".lock").unwrap_or(&name).to_owned();
            ThreadId::from_string(&name).ok()
        })
        .filter(|thread| thread != own)
        .collect::<std::collections::HashSet<_>>();
    for thread in threads {
        // A live session holds its lock. Leave its output alone.
        let Some(_lock) = codex_core_api::acquire_skel_output_lock(codex_home, &thread) else {
            continue;
        };
        remove_saved_output(codex_home, &thread);
    }
}

fn remove_saved_output(codex_home: &std::path::Path, thread_id: &ThreadId) {
    if let Err(err) = codex_core_api::remove_skel_output_dir(codex_home, thread_id) {
        let dir = codex_core_api::skel_output_dir(codex_home, thread_id);
        terminal::complain(&format!(
            "warning: could not remove {}: {err}",
            dir.display()
        ));
    }
}

/// The session's result decides the exit status. A shutdown failure after a
/// failed, denied or cancelled turn is only reported.
fn settle(result: anyhow::Result<()>, shutdown: anyhow::Result<()>) -> anyhow::Result<()> {
    match (result, shutdown) {
        (Err(err), Err(shutdown)) => {
            terminal::complain(&format!("skel: {shutdown:#}"));
            Err(err)
        }
        (result, shutdown) => result.and(shutdown),
    }
}

/// Fails unless a session of `profile` may begin with what was confirmed for it.
async fn may_start(
    home: &codex_core_api::AbsolutePathBuf,
    profile: &ProfileV2Name,
    confirmed: config::Confirmed,
    confirm_legacy_route: bool,
) -> anyhow::Result<()> {
    let provider = config::provider(home, profile).await?;
    confirmed.fits(&provider)?;
    ensure!(
        !confirm_legacy_route || config::confirms(&provider) == Confirms::Nothing,
        "--confirm-legacy-route does not work with a Claude or ChatGPT plan"
    );
    Ok(())
}

/// Which saved session to go on with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resume {
    Thread(ThreadId),
    /// The one that last started a turn with this folder, provider and model. Where the session
    /// also gave the profile, it is that one, so that no other comes in its place.
    Latest(Option<ThreadId>),
}

/// The session [`Resume::Latest`] names. Only the choice is made here: whether it may be resumed
/// is checked as for one that was named, and an older one is never taken in its place. When its last
/// turn began comes with it, in seconds since 1970.
async fn latest(store: &dyn ThreadStore, config: &Config) -> anyhow::Result<(ThreadId, u64)> {
    let mut cursor = None;
    loop {
        let page = store
            .list_threads(ListThreadsParams {
                included_thread_ids: None,
                page_size: 20,
                cursor,
                // When a turn last began. Leaving a session open changes the other times.
                sort_key: ThreadSortKey::RecencyAt,
                sort_direction: SortDirection::Desc,
                allowed_sources: vec![SessionSource::Exec],
                model_providers: Some(vec![config.model_provider_id.clone()]),
                cwd_filters: Some(vec![config.cwd.to_path_buf()]),
                section: None,
                project_id: None,
                archived: false,
                search_term: None,
                relation_filter: None,
                // The files are read too: a row the database lost must not bring back an older
                // session.
                use_state_db_only: false,
            })
            .await?;
        for saved in page.items {
            let model = match saved.model {
                Some(model) => Some(model),
                // Without the database only the file says it.
                None => {
                    let params = LoadThreadHistoryParams {
                        thread_id: saved.thread_id,
                        include_archived: false,
                    };
                    let meta = store.read_session_meta(params).await?;
                    meta.route.map(|route| route.model)
                }
            };
            // One that does not say counts, as it does when it is named.
            if model.is_none() || model == config.model {
                let used = u64::try_from(saved.recency_at.timestamp()).unwrap_or_default();
                return Ok((saved.thread_id, used));
            }
        }
        cursor = page.next_cursor;
        ensure!(
            cursor.is_some(),
            "no saved session for this folder, provider and model"
        );
    }
}

/// How long a visitor's session may take to come out of another process's hands.
const TAKES: Duration = Duration::from_secs(30);

/// The end of a session's process that should be tried again.
fn again() -> anyhow::Error {
    let code = detach::AGAIN;
    Exit { code, error: None }.into()
}

/// Whether a session did not start because another process has it.
fn taken(err: &anyhow::Error) -> bool {
    format!("{err:#}").contains("already has an active writer")
}

/// Whether the process that has the session lets terminals in. One that still starts has the session
/// a moment before it does.
async fn opens(home: &Path, thread_id: ThreadId) -> anyhow::Result<bool> {
    const STARTS: Duration = Duration::from_secs(3);
    let deadline = Instant::now() + STARTS;
    loop {
        if detach::runs(home, thread_id).await? {
            return Ok(true);
        }
        if Instant::now() > deadline {
            return Ok(false);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The session that the command line goes on with and the profile on its record, if any, for a run
/// that names no profile: the session it names, the one this visitor chose before, or for
/// `skel resume` alone the one that was last used in the folder.
async fn on_record(
    home: &codex_core_api::AbsolutePathBuf,
    args: &Args,
) -> anyhow::Result<Option<(ThreadId, Option<String>)>> {
    let resume = match &args.command {
        Some(Command::Resume { thread_id, .. }) => Some(*thread_id),
        _ => None,
    };
    let named = resume.flatten();
    let thread = named.or(args.session_id);
    #[cfg(unix)]
    let thread = match (thread, resume, args.visitor) {
        (None, Some(_), Some(visitor)) => ssh::chosen(home, visitor, None)?,
        _ => thread,
    };
    if let Some(thread_id) = thread {
        let profile = sessions::recorded(home, thread_id).await?;
        // Which profile to name is of no use for a session that is not there.
        ensure!(
            profile.is_some() || named.is_none() || saved_folder(home, thread_id).await?.is_some(),
            "no saved session {thread_id}"
        );
        return Ok(Some((thread_id, profile)));
    }
    if resume.is_none() {
        return Ok(None);
    }
    let from = args.cd.clone().unwrap_or_else(|| ".".into());
    let folder = match &args.worktree {
        Some(branch) => worktree::open(branch, &from, home, false)?,
        None => from
            .canonicalize()
            .with_context(|| format!("resolve --cd {}", from.display()))?,
    };
    let last = sessions::last(home, &folder).await?;
    Ok(Some(last.context("no saved session for this folder")?))
}

/// The folder of a saved session, if there is one with this ID.
async fn saved_folder(home: &Path, thread_id: ThreadId) -> anyhow::Result<Option<PathBuf>> {
    let id = thread_id.to_string();
    if let Some(path) = codex_rollout::find_thread_path_by_id_str(home, &id, None).await? {
        let meta = codex_rollout::read_session_meta_line(&path).await?;
        return Ok(Some(meta.meta.cwd));
    }
    let archived = codex_rollout::find_archived_thread_path_by_id_str(home, &id, None).await?;
    ensure!(archived.is_none(), "session {thread_id} is archived");
    Ok(None)
}

/// Said once as a session is resumed that `began` under another version of Claude Code.
fn other_version(began: &str) -> String {
    let now = codex_claude_code::protocol::VERSION;
    format!("this session started with Claude Code {began} and continues with {now}")
}

/// What keeps a session within what the person asked for, and the skills that they approved.
struct Guards {
    mode: read_only::ReadOnly,
    /// The session begins in the mode.
    read_only: bool,
    /// Somebody is there who can be asked.
    attended: bool,
    /// A session that a crash cut off may be opened: the person is asked there, or has said so.
    goes_on: bool,
    budget: Option<Arc<budget::Budget>>,
    skills: Arc<skills::Skills>,
}

/// A thread that runs, how its tool output is cut, and what there is to say of its model and of its
/// MCP servers.
type Running = (
    ThreadManager,
    NewThread,
    TruncationPolicy,
    tui::Model,
    mcp::Servers,
);

/// What a start came to.
enum Started {
    Here(Box<Running>),
    /// The latest session runs in the background already.
    Elsewhere(ThreadId),
}

/// Where a new session goes on from: another one, which stays as it is.
#[derive(Clone, Debug)]
struct Fork {
    from: ThreadId,
    /// The turn that it goes back to before. Without it, all of the turns that are over come along.
    before: Option<String>,
    /// It is only beside that one, and nothing of it is saved.
    aside: bool,
}

/// What a session takes along from another one: all of the turns that are over, or those before the one
/// that is named.
async fn forked(
    home: &Path,
    config: &Config,
    fork: &Fork,
    may_go_on: impl Fn(&SessionRoute) -> bool,
) -> anyhow::Result<InitialHistory> {
    let id = fork.from.to_string();
    let path = codex_rollout::find_thread_path_by_id_str(home, &id, None).await?;
    let path = path.with_context(|| format!("no saved session {id}"))?;
    let meta = codex_rollout::read_session_meta_line(&path).await?.meta;
    ensure!(
        meta.cwd == config.cwd.as_path(),
        "session {id} belongs to {}",
        meta.cwd.display()
    );
    ensure!(
        meta.route.as_deref().is_some_and(may_go_on),
        "the profile's provider or settings have changed since session {id} started, so Skel sends nothing from it"
    );
    let (items, ..) = codex_rollout::RolloutRecorder::load_rollout_items(&path).await?;
    let mut items = match &fork.before {
        Some(turn) => codex_core::truncate_rollout_before_turn_id(items, turn)?,
        None => finished(items),
    };
    prompt::forget_custom(&mut items);
    Ok(InitialHistory::Resumed(ResumedHistory {
        conversation_id: fork.from,
        history: Arc::new(items),
        history_revision: None,
        rollout_path: None,
    }))
}

/// `items` without a turn that is not over: what its calls did is not known yet.
fn finished(mut items: Vec<RolloutItem>) -> Vec<RolloutItem> {
    let mut open = None;
    for (at, item) in items.iter().enumerate() {
        if let RolloutItem::EventMsg { event, .. } = item {
            match event {
                EventMsg::TurnStarted(_) => open = open.or(Some(at)),
                EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_) => open = None,
                _ => {}
            }
        }
    }
    items.truncate(open.unwrap_or(items.len()));
    items
}

async fn start(
    mut config: Config,
    profile: &ProfileV2Name,
    (resume, fork): (Option<Resume>, Option<&Fork>),
    watcher: Option<preview::Watcher>,
    subscription: Option<String>,
    (wanted, visitor, take_over, confirm_legacy_route): (
        Option<ThreadId>,
        Option<Uuid>,
        bool,
        bool,
    ),
    guards: Guards,
) -> anyhow::Result<Started> {
    let interface = watcher.is_some();
    let home = config.codex_home.to_path_buf();
    // Commands and files are this machine's unless the home or the environment names another. A
    // session works in one place, as its tools name none.
    let prepared = EnvironmentManager::prepare_from_codex_home(&config.codex_home)
        .await?
        .with_default_only();
    let away = prepared.default_environment_is_remote();
    if !away {
        prompt::tell_missing(&mut config);
    }
    // Its path, which a sandbox can be told to show.
    let exe = std::env::current_exe().ok();
    #[cfg(target_os = "macos")]
    let exe = exe.map(|exe| codex_sandboxing::linux::itself(&exe).to_path_buf());
    let paths =
        ExecServerRuntimeOptions::from_optional_paths(exe, config.codex_linux_sandbox_exe.clone())?;
    let environments = Arc::new(prepared.build(Some(paths), config.http_client_factory())?);
    let auth = if config.model_provider_id == codex_core_api::OPENAI_PROVIDER_ID {
        AuthManager::shared_from_config(&config, false).await?
    } else {
        AuthManager::shared_from_config_with_auth_modes(&config, false, Vec::new()).await?
    };
    ensure!(
        config.model_provider_id != codex_core_api::OPENAI_PROVIDER_ID
            || auth.auth_cached().is_some(),
        "no OpenAI login found; the openai provider needs auth.json in the Skel home"
    );
    let startup = build_startup_models(
        &config,
        Arc::clone(&auth),
        resolve_installation_id(&config.codex_home).await?,
        Arc::new(ModelCatalogSettings::disk(config.codex_home.to_path_buf())),
    );
    let model = config.model.as_deref().context("missing model")?;
    let info = startup
        .models_manager()
        .get_model_info(model, &config.to_models_manager_config())
        .await;
    ensure!(
        !matches!(
            info.tool_mode,
            Some(ToolMode::CodeModeOnly | ToolMode::CodeMode)
        ),
        "{model} requires Codex's Code Mode, which Skel does not have; choose another model"
    );
    // Before the window that it resolves goes into the settings.
    let mut model = tui::Model::of(&info, &config);
    model.away = environments
        .default_environment_id()
        .filter(|_| away)
        .map(str::to_owned);
    if config.model_provider.is_stateless() {
        ensure!(
            !info.use_responses_lite,
            "Skel cannot use this model with this provider: it needs Responses Lite"
        );
        ensure!(
            config.model_context_window.is_none()
                || config.model_context_window == info.context_window,
            "model_context_window is higher than the {} tokens that {} supports",
            info.max_context_window.unwrap_or_default(),
            info.slug
        );
        // A guessed window stays out of the settings, where it would read as one that the
        // profile states: tool output follows only a window that is known.
        if !model.assumed {
            config.model_context_window = info.context_window;
        }
        // Check the route-specific credential only after validating
        // the model and before starting the session or any integrations.
        config.model_provider.api_key()?;
    }
    let mut route = route::identity(
        &config,
        profile,
        &info,
        &auth,
        environments.default_environment_id(),
    )?;
    if let Some(source) = subscription {
        route.credential_source = source;
    }
    let mut extensions = ExtensionRegistryBuilder::<Config>::new();
    if config.model_provider_id == config::CLAUDE {
        let adapter = claude::Adapter::open(&mut route, config.cwd.as_path())?;
        extensions.model_request_contributor(Arc::new(adapter));
    }
    #[cfg(unix)]
    if config.model_provider_id == config::ANTIGRAVITY {
        // The file that this process runs, as another program can name it, also after an update.
        let own = match cfg!(target_os = "linux") {
            true => Some(format!("/proc/{}/exe", std::process::id()).into()),
            false => config.codex_self_exe.clone(),
        };
        let own = own.context("could not find the program of Skel itself")?;
        let adapter = antigravity::Adapter::open(&mut route, own, &config.codex_home)?;
        extensions.model_request_contributor(Arc::new(adapter));
    }
    if let Some(watcher) = watcher {
        extensions.model_request_contributor(Arc::new(watcher));
    }
    if let Some(budget) = guards.budget {
        extensions.model_request_contributor(budget);
    }
    let earlier = route::earlier(&config, &info, &auth, &route)?;
    let (now, own_route) = (route.clone(), route.clone());
    let check = Arc::new(move |saved: &SessionRoute| route::resumes(saved, &now, &earlier));
    let forked = match fork {
        Some(fork) => Some(
            forked(&home, &config, fork, |saved| {
                // The words of a session go only to where that one may go on.
                *saved == route || check(saved).is_ok()
            })
            .await?,
        ),
        None => None,
    };
    if let Some(fork) = fork
        && let Some(own) =
            effort::Chosen::new(&home, fork.from, config.model_reasoning_effort.as_ref()).effort()
        && model.efforts.iter().any(|(effort, _)| *effort == own)
        && let Ok(effort) = own.parse()
    {
        config.model_reasoning_effort = Some(effort);
        model.effort = Some(own);
    }
    // What the profile says is on record by now. A read may run beside other calls only where
    // the profile itself lets commands write nothing: the mode can be turned off again.
    let beside_others = config::is_read_only(&config);
    let files = config.permissions.file_system_sandbox_policy();
    let held = !files.has_full_disk_write_access();
    let about = mcp::About {
        attended: guards.attended,
        read_only: guards.read_only,
        recorded: !config.ephemeral,
        away,
    };
    let servers = mcp::Servers::load(&mut config, about)?;
    if guards.read_only {
        guards.mode.begin(&mut config)?;
    }
    config.approval_guidance = match guards.attended {
        true if config.features.enabled(Feature::SkelPrompt) => ApprovalGuidance::Skel,
        true => ApprovalGuidance::Stock,
        false => ApprovalGuidance::Unattended,
    };
    let db = init_state_db(&config).await;
    let mut store = ThreadStoreBuilder::from_config(&config, db.clone())
        .with_session_route(route, check, confirm_legacy_route)
        // Skel reads a session from its file, never from that copy.
        .without_history_copy();
    if guards.goes_on {
        store = store.going_on_after_cut_off();
    }
    let store = store.build();
    let resume = match resume {
        Some(Resume::Latest(found)) => {
            let thread_id = match found {
                Some(thread_id) => thread_id,
                None => {
                    // One that was left with only a draft in it is in no file.
                    let mut draft: Option<(ThreadId, u64)> = None;
                    if interface {
                        let name = profile.to_string();
                        for (thread_id, used) in
                            detach::left(&home, config.cwd.as_path(), &name).await?
                        {
                            if draft.is_none_or(|(_, latest)| used >= latest)
                                && saved_folder(&home, thread_id).await?.is_none()
                            {
                                draft = Some((thread_id, used));
                            }
                        }
                    }
                    match (latest(store.as_ref(), &config).await, draft) {
                        (Ok((_, used)), Some((thread_id, left))) if left >= used => thread_id,
                        (Ok((thread_id, _)), _) | (Err(_), Some((thread_id, _))) => thread_id,
                        (Err(err), None) => return Err(err),
                    }
                }
            };
            #[cfg(unix)]
            let thread_id = match visitor {
                Some(visitor) => ssh::chosen(&home, visitor, Some(thread_id))?.unwrap_or(thread_id),
                None => thread_id,
            };
            #[cfg(not(unix))]
            let _ = visitor;
            if interface && detach::runs(&config.codex_home, thread_id).await? {
                return Ok(Started::Elsewhere(thread_id));
            }
            Some((thread_id, true))
        }
        Some(Resume::Thread(thread_id)) => Some((thread_id, false)),
        None => None,
    };
    let chosen = resume.and_then(|(thread_id, chosen)| chosen.then_some(thread_id));
    // Whoever named no session has to be told which one could not be resumed.
    let which = |err: anyhow::Error| match chosen {
        Some(thread_id) => err.context(format!("resume the latest session, {thread_id}")),
        None => err,
    };
    let resumed = resume.map(|(thread_id, _)| thread_id);
    let history = if let Some((thread_id, _)) = resume {
        let saved = store
            .read_thread(ReadThreadParams {
                thread_id,
                include_archived: false,
                include_history: false,
            })
            .await
            .map_err(
                |err| match format!("{err:#}").contains("no rollout found") {
                    true => anyhow::anyhow!("no saved session {thread_id}"),
                    false => which(err.into()),
                },
            )?;
        if saved.cwd != config.cwd.as_path() {
            let folder = skel_tui::quoted(&saved.cwd.to_string_lossy());
            return Err(which(anyhow::anyhow!(
                "session {thread_id} belongs to {folder}: resume it from there, or add --cd {folder}"
            )));
        }
        route::same_model(
            (&saved.model_provider, &config.model_provider_id),
            (saved.model.as_deref(), config.model.as_deref()),
        )
        .map_err(|refusal| which(anyhow::anyhow!(refusal)))?;
        // Only the interface can change the effort, so there the session comes back with the one that
        // was chosen in it.
        let own = config.model_reasoning_effort.clone();
        let chosen = effort::Chosen::new(&home, thread_id, own.as_ref()).effort();
        if interface
            && let Some(chosen) = chosen
            && model.efforts.iter().any(|(effort, _)| *effort == chosen)
            && let Ok(effort) = chosen.parse()
        {
            config.model_reasoning_effort = Some(effort);
            let own = own.map_or_else(|| "sets none".into(), |own| format!("sets {own}"));
            model.left = Some(format!(
                "effort {chosen}, which you chose; the profile {own}"
            ));
            model.effort = Some(chosen);
        }
        let mut history = store
            .load_latest_model_context(LoadThreadHistoryParams {
                thread_id,
                include_archived: false,
            })
            .await
            .map_err(|err| which(err.into()))?;
        // The route fits by now. What it says of the version is only for the person.
        if let Some(path) = &saved.rollout_path {
            let meta = codex_rollout::read_session_meta_line(path).await?;
            let began = meta.meta.route.as_deref().and_then(route::claude_code);
            model.began = began
                .filter(|version| *version != codex_claude_code::protocol::VERSION)
                .map(Into::into);
            if !interface && let Some(began) = &model.began {
                eprintln!("{}", other_version(began));
            }
            let more = meta.meta.route.as_deref();
            if let Some(more) = more.and_then(|saved| route::more_sites(saved, &own_route)) {
                config.startup_warnings.push(format!(
                    "commands can now also reach {more}, which `sites` did not list when this \
                     session started"
                ));
            }
        }
        model.skills = guards.skills.unlike(&history.items);
        if !interface && let Some(unlike) = &model.skills {
            eprintln!("{}", skel_events::printable(unlike));
        }
        prompt::forget_custom(&mut history.items);
        Some(InitialHistory::Resumed(ResumedHistory {
            conversation_id: thread_id,
            history: Arc::new(history.items),
            history_revision: history.revision,
            rollout_path: saved.rollout_path,
        }))
    } else {
        None
    };
    // The model and its wire are fixed for the session.
    let images = read::accepts_images(
        &info,
        config.model_images,
        [config::CLAUDE, config::ANTIGRAVITY].contains(&config.model_provider_id.as_str()),
        config.model_provider.is_self_hosted(),
    );
    let skel_tools = config.features.enabled(Feature::SkelTools);
    model.images = images && skel_tools;
    let page = read::page_bytes(info.truncation_policy.into());
    extensions.tool_contributor(Arc::new(read::ReadTool {
        skel_tools,
        page,
        images,
        beside_others,
    }));
    let offered = Arc::clone(&servers.offered);
    let notice = read_only::Notice::new(guards.mode.clone(), &config, Arc::clone(&offered));
    extensions.prompt_contributor(Arc::new(notice));
    let policy = tools::policy(guards.mode, offered, guards.attended);
    // Also without skills: a session that goes on may have had some.
    let skills = Arc::new(skills::ReadSkill::new(guards.skills, page, held));
    extensions.tool_contributor(Arc::clone(&skills) as _);
    extensions.prompt_contributor(skills);
    let manager = ThreadManager::new(
        &config,
        startup,
        CodexAppsToolsCache::default(),
        SessionSource::Exec,
        environments,
        Arc::new(extensions.build_with_tool_policy(Some(policy))),
        Arc::new(CodexHomeUserInstructionsProvider::new(
            config.codex_home.clone(),
        )),
        None,
        passthrough_image_store(),
        store,
        local_agent_graph_store_from_state_db(db.as_ref()),
        None,
        None,
    );
    let thread = match history {
        Some(history) => {
            let resuming =
                manager.resume_thread_with_history(config, history, auth, None, Default::default());
            let resumed_thread = resuming.await.map_err(|err| {
                let cut_off = format!("{err:#}").contains("uncertain tool outcome");
                let err = which(err.into());
                match cut_off {
                    true => anyhow::anyhow!("{err:#}. Then add {}", cut_off::CONFIRM),
                    false => err,
                }
            });
            match resumed_thread {
                Err(err) if interface && take_over && taken(&err) => match resumed {
                    Some(thread_id) if opens(&home, thread_id).await? => {
                        return Ok(Started::Elsewhere(thread_id));
                    }
                    _ => return Err(err),
                },
                resumed => resumed?,
            }
        }
        None => {
            let mut options = StartThreadOptions::new(config);
            options.reserved_thread_id = wanted;
            let started = match forked {
                Some(history) => {
                    let snapshot = codex_core_api::ForkSnapshot::Interrupted;
                    manager
                        .fork_thread_from_history(snapshot, options, history)
                        .await?
                }
                None => manager.start_thread(options).await?,
            };
            // Core looks for no file with the ID. This process has the session's lock only now, so
            // the one before it may have saved something since the look above.
            if let Some(thread_id) = wanted
                && saved_folder(&home, thread_id).await?.is_some()
            {
                started.thread.shutdown_and_wait().await?;
                return Err(again());
            }
            started
        }
    };
    let truncation = info.truncation_policy.into();
    let started = (manager, thread, truncation, model, servers);
    Ok(Started::Here(Box::new(started)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_output_is_removed_with_the_session() {
        let home = tempfile::tempdir().unwrap();
        let thread_id = ThreadId::new();
        let dir = codex_core_api::skel_output_dir(home.path(), &thread_id);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("call.txt"), "x").unwrap();
        let guard = SavedOutputGuard::new(home.path().to_path_buf(), thread_id);
        // Any leftover saved output from an earlier crashed run is cleared on startup.
        assert!(!dir.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("call-2.txt"), "y").unwrap();
        drop(guard);
        assert!(!dir.exists());
        // A session that saved nothing has nothing to remove.
        remove_saved_output(home.path(), &thread_id);
    }

    #[cfg(unix)]
    #[test]
    fn startup_clears_saved_output_that_no_live_session_holds() {
        use std::os::unix::fs::DirBuilderExt;
        let home = tempfile::tempdir().unwrap();
        let make = |thread: &ThreadId| {
            let dir = codex_core_api::skel_output_dir(home.path(), thread);
            assert_eq!(dir.parent(), Some(home.path().join(SAVED_OUTPUT).as_path()));
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .unwrap();
            std::fs::write(dir.join("call.txt"), "secret").unwrap();
            dir
        };
        let lock_path = |thread: &ThreadId| {
            home.path()
                .join(SAVED_OUTPUT)
                .join(format!("{thread}.lock"))
        };
        // A crashed run left output and possibly its lock file.
        let crashed = ThreadId::new();
        let crashed_dir = make(&crashed);
        let crashed_lock = lock_path(&crashed);
        std::fs::write(&crashed_lock, "").unwrap();
        // A live session in another process holds its lock.
        let live = ThreadId::new();
        let live_lock = SavedOutputGuard::new(home.path().to_path_buf(), live);
        let live_dir_check = make(&live);
        // A second guard for the same live thread must leave its output intact.
        let duplicate = SavedOutputGuard::new(home.path().to_path_buf(), live);
        assert!(duplicate.lock.is_none());
        assert!(live_dir_check.join("call.txt").exists());
        drop(duplicate);
        assert!(live_dir_check.join("call.txt").exists());
        // Anything that is not a thread's folder stays.
        let other = home.path().join(SAVED_OUTPUT).join("notes");
        std::fs::create_dir(&other).unwrap();

        let guard = SavedOutputGuard::new(home.path().to_path_buf(), ThreadId::new());
        assert!(!crashed_dir.exists());
        assert!(!crashed_lock.exists());
        assert!(live_dir_check.join("call.txt").exists());
        assert!(other.exists());
        drop(guard);
        drop(live_lock);
        assert!(!live_dir_check.exists());
        assert!(!lock_path(&live).exists());
    }

    #[cfg(unix)]
    #[test]
    fn saved_output_removal_does_not_follow_parent_symlink() {
        let home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let thread_id = ThreadId::new();
        let victim = outside.path().join(thread_id.to_string());
        std::fs::create_dir_all(&victim).unwrap();
        std::fs::write(victim.join("keep.txt"), "keep").unwrap();
        std::os::unix::fs::symlink(outside.path(), home.path().join("skel-output")).unwrap();
        remove_saved_output(home.path(), &thread_id);
        assert!(victim.join("keep.txt").exists());
    }

    #[test]
    fn the_exit_status_says_how_far_the_run_came() {
        let code = |err: anyhow::Error, began| Exit::after(&err, began).code;
        // Before the run began nothing was sent, and the same failure after it is the run's own.
        assert_eq!(code(anyhow::anyhow!("no such profile"), false), REFUSED);
        assert_eq!(code(anyhow::anyhow!("the server broke"), true), FAILED);
        // What a run came to says more than when.
        for began in [false, true] {
            assert_eq!(code(Outcome::Denied.into(), began), BLOCKED);
            assert_eq!(code(Outcome::Cancelled.into(), began), CANCELLED);
            assert_eq!(code(Outcome::Limited.into(), began), LIMITED);
            let failed_later = anyhow::anyhow!("the server broke").context(Outcome::Denied);
            assert_eq!(code(failed_later, began), BLOCKED);
            // The session's own process said its status, and this one only passes it on.
            let passed = Exit {
                code: FAILED,
                error: None,
            };
            assert_eq!(code(passed.into(), began), FAILED);
        }
        assert_eq!(
            [FAILED, REFUSED, BLOCKED, LIMITED, CANCELLED],
            [1, 2, 3, 4, 130]
        );

        // A ceiling is told in its own words, without the name of the outcome after them.
        let limited = anyhow::Error::new(Outcome::Limited).context("reached its limit: 3 requests");
        let exit = Exit::after(&limited, true);
        assert_eq!(exit.error.as_deref(), Some("reached its limit: 3 requests"));
        // A bare outcome was reported where it happened.
        assert_eq!(Exit::after(&Outcome::Cancelled.into(), true).error, None);
    }

    #[test]
    fn the_ceilings_and_read_only_parse_before_and_after_the_command() {
        let args = Args::try_parse_from([
            "skel",
            "--max-requests",
            "40",
            "exec",
            "--read-only",
            "--max-spend",
            "1.50",
            "--max-tokens=900000",
            "look",
        ])
        .expect("parse");
        assert!(args.read_only && !args.json);
        assert_eq!(
            (args.max_requests, args.max_tokens, args.max_spend),
            (Some(40), Some(900_000), Some(1.5))
        );
        assert!(Args::try_parse_from(["skel", "--max-requests", "-1"]).is_err());
        assert!(Args::try_parse_from(["skel", "--max-spend", "a lot"]).is_err());
    }

    #[test]
    fn detached_background_needs_an_unattended_run() {
        let err = background_lifetime(Background::Detached, /*batch*/ false)
            .expect_err("an interactive run must not detach");
        assert!(
            err.to_string()
                .contains("--background detached needs an unattended run"),
            "{err}"
        );
        assert_eq!(
            background_lifetime(Background::Detached, /*batch*/ true).ok(),
            Some(BackgroundLifetime::Detached)
        );
        for batch in [false, true] {
            assert_eq!(
                background_lifetime(Background::Session, batch).ok(),
                Some(BackgroundLifetime::Session)
            );
        }
    }

    #[test]
    fn a_shutdown_failure_keeps_the_turn_outcome() {
        let denied = settle(
            Err(Outcome::Denied.into()),
            Err(anyhow::anyhow!("shutting down the session timed out")),
        )
        .expect_err("denied");
        assert!(matches!(
            denied.downcast_ref::<Outcome>(),
            Some(Outcome::Denied)
        ));
        let failed = settle(Ok(()), Err(anyhow::anyhow!("shut down thread")))
            .expect_err("a shutdown failure after a completed turn fails the run");
        assert_eq!(failed.to_string(), "shut down thread");
        assert!(settle(Ok(()), Ok(())).is_ok());
    }

    #[tokio::test]
    async fn a_profile_of_any_name_begins_only_with_what_its_provider_needs() -> anyhow::Result<()>
    {
        let folder = tempfile::tempdir()?;
        let home = codex_core_api::AbsolutePathBuf::from_absolute_path(folder.path())?;
        let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text);
        let claude = include_str!("../../../docs/skel/claude.config.toml");
        let chatgpt = include_str!("../../../docs/skel/chatgpt.config.toml");
        let device = "model = 'm'\nmodel_provider = 'llama'\n[model_providers.llama]\n\
                      name = 'l'\nbase_url = 'http://127.0.0.1:1/v1'\n";
        for name in ["claude", "Claude", "opus"] {
            write(&format!("{name}.config.toml"), claude)?;
        }
        for name in ["chatgpt", "plan"] {
            write(&format!("{name}.config.toml"), chatgpt)?;
        }
        // Neither the name of the other route nor a comment with it makes a profile one.
        write(
            "claude-like.config.toml",
            &format!("# claude_code\n{device}"),
        )?;
        write("broken.config.toml", "model = [")?;
        let begins = async |name: &str, credits, account, legacy| {
            let confirmed = config::Confirmed { credits, account };
            may_start(&home, &name.parse().unwrap(), confirmed, legacy).await
        };
        for (name, credits, account) in [
            ("claude", true, false),
            ("Claude", true, false),
            ("opus", true, false),
            ("chatgpt", false, true),
            ("plan", false, true),
            ("claude-like", false, false),
        ] {
            for given in [(false, false), (true, false), (false, true), (true, true)] {
                let began = begins(name, given.0, given.1, false).await;
                assert_eq!(
                    began.is_ok(),
                    given == (credits, account),
                    "{name} {given:?}"
                );
            }
            let legacy = begins(name, credits, account, true).await;
            assert_eq!(legacy.is_ok(), !credits && !account, "{name}");
        }
        let said = begins("opus", false, false, false).await.unwrap_err();
        assert!(
            said.to_string().contains("--verified-credits-disabled"),
            "{said}"
        );
        for (name, why) in [
            ("gone", "missing profile"),
            ("broken", "broken.config.toml"),
        ] {
            let said = begins(name, false, false, false).await.unwrap_err();
            assert!(format!("{said:#}").contains(why), "{name}: {said:#}");
        }
        // The home's own file can name the provider for a profile that does not.
        write("config.toml", "model_provider = \"claude_code\"\n")?;
        write("bare.config.toml", "model = \"claude-haiku-5-5\"\n")?;
        assert!(begins("bare", false, false, false).await.is_err());
        assert!(begins("bare", true, false, false).await.is_ok());
        Ok(())
    }

    #[test]
    fn background_parses_after_the_subcommand_and_defaults_to_session() {
        let args = Args::try_parse_from(["skel", "exec", "--background", "detached", "hi"])
            .expect("parse");
        assert_eq!(args.background, Background::Detached);
        let args = Args::try_parse_from(["skel", "--profile", "p"]).expect("parse");
        assert_eq!(args.background, Background::Session);
        assert!(Args::try_parse_from(["skel", "--background", "forever"]).is_err());
    }

    #[test]
    fn a_resume_without_an_id_takes_nothing_else_for_one() {
        let parse = |rest: &[&str]| Args::try_parse_from([&["skel", "resume"], rest].concat());
        let id = "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04";
        for (rest, named) in [
            (&[][..], false),
            (&["--profile", "p"], false),
            (&[id], true),
        ] {
            let Ok(Args {
                command: Some(Command::Resume { thread_id, .. }),
                ..
            }) = parse(rest)
            else {
                panic!("{rest:?}");
            };
            assert_eq!(thread_id.is_some(), named, "{rest:?}");
        }
        // A prompt, an ID cut short, and a consent that names no session.
        for rest in [&["fix it"][..], &[&id[..20]], &["--confirm-legacy-route"]] {
            assert!(parse(rest).is_err(), "{rest:?}");
        }
    }
}
