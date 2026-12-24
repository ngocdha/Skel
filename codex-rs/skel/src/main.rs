mod chatgpt;
mod claude;
mod config;
mod counters;
mod prompt;
mod read;
mod route;
mod terminal;
mod tools;
mod tui;

use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use anyhow::ensure;
use clap::Parser;
use clap::Subcommand;
use clap::ValueEnum;
use codex_config::ProfileV2Name;
use codex_core::config::BackgroundLifetime;
use codex_core_api::Arg0DispatchPaths;
use codex_core_api::AuthManager;
use codex_core_api::CodexAppsToolsCache;
use codex_core_api::CodexHomeUserInstructionsProvider;
use codex_core_api::Config;
use codex_core_api::EnvironmentManager;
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
use codex_protocol::openai_models::ToolMode;
use codex_protocol::protocol::TruncationPolicy;
use codex_thread_store::LoadThreadHistoryParams;
use codex_thread_store::ReadThreadParams;
use terminal::Outcome;
use terminal::Signals;
use terminal::Terminal;
use tokio::time::timeout;

#[derive(Parser)]
#[command(version, about = "Run a local coding session using a named profile")]
struct Args {
    /// Load NAME.config.toml from SKEL_HOME (default ~/.skel).
    #[arg(long, global = true, value_name = "NAME")]
    profile: Option<ProfileV2Name>,
    /// Use DIR for project configuration and tools. Resume requires the original directory.
    #[arg(short = 'C', long, global = true, value_name = "DIR")]
    cd: Option<PathBuf>,
    /// Attest for this run that Team usage credits and paid overage are disabled.
    #[arg(long, global = true)]
    verified_team_credits_disabled: bool,
    /// Confirm included-only spending controls for this active ChatGPT login label.
    #[arg(long, global = true, value_name = "LABEL")]
    verified_chatgpt_account: Option<String>,
    /// Write versioned JSON lines. Disables interactive approvals.
    #[arg(long, global = true)]
    json: bool,
    /// Use the plain line prompt instead of the terminal interface. It is also
    /// used when TERM is unset or `dumb`, or a standard stream is not a terminal.
    #[arg(long, global = true)]
    plain: bool,
    /// At exit, stop the processes commands left in the background (session),
    /// or leave unsandboxed ones running (detached, unattended runs only).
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
    /// Run one unattended turn and emit JSONL. Reads stdin if PROMPT is omitted.
    Exec {
        #[arg(long)]
        ephemeral: bool,
        prompt: Option<String>,
    },
    /// Continue an existing thread in its original working directory.
    Resume {
        /// Allow this profile to receive a legacy transcript with no recorded route.
        #[arg(long)]
        confirm_legacy_route: bool,
        #[arg(value_parser = ThreadId::from_string)]
        thread_id: ThreadId,
        prompt: Option<String>,
    },
}

fn main() -> ExitCode {
    // Let the runtime and the arg0 alias guard drop before returning the status.
    match arg0_dispatch_with_setup(config::isolate_home, run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let outcome = err.downcast_ref::<Outcome>();
            // A bare outcome was already reported. A denial can carry a failure.
            if outcome.is_none() || err.source().is_some() {
                // The text can come from a server, as in a failed request.
                terminal::complain(&format!("skel: {err:#}"));
            }
            match outcome {
                Some(Outcome::Denied) => ExitCode::from(3),
                Some(Outcome::Cancelled) => ExitCode::from(130),
                None => ExitCode::FAILURE,
            }
        }
    }
}

async fn run(paths: Arg0DispatchPaths) -> anyhow::Result<()> {
    let args = Args::parse();
    let profile = args.profile.context("--profile NAME is required")?;
    let _ = set_default_originator("skel".to_string());
    let batch = args.json
        || matches!(args.command, Some(Command::Exec { .. }))
        || !std::io::stdin().is_terminal();
    let background = background_lifetime(args.background, batch)?;
    let (resume, prompt, ephemeral, confirm_legacy_route) = match args.command {
        Some(Command::Exec { prompt, ephemeral }) => (None, prompt, ephemeral, false),
        Some(Command::Resume {
            thread_id,
            prompt,
            confirm_legacy_route,
        }) => (Some(thread_id), prompt, false, confirm_legacy_route),
        None => (None, None, false, false),
        Some(Command::Chatgpt(command)) => {
            ensure!(
                profile.to_string() == "chatgpt"
                    && !args.verified_team_credits_disabled
                    && args.verified_chatgpt_account.is_none()
                    && !args.json
                    && args.cd.is_none(),
                "use skel --profile chatgpt login [status|verify] or logout"
            );
            return chatgpt::run(command).await;
        }
    };
    let chatgpt = profile.to_string() == "chatgpt";
    ensure!(
        chatgpt == args.verified_chatgpt_account.is_some()
            && (!profile.eq_ignore_ascii_case("chatgpt") || chatgpt),
        "ChatGPT subscription-only billing requires --profile chatgpt --verified-chatgpt-account LABEL after checking https://chatgpt.com/settings/usage"
    );
    ensure!(
        !(chatgpt && confirm_legacy_route),
        "ChatGPT requires a recorded subscription route for resume"
    );
    let claude = profile.to_string() == "claude";
    ensure!(
        claude == args.verified_team_credits_disabled
            && (!profile.eq_ignore_ascii_case("claude") || claude),
        "only --profile claude requires --verified-team-credits-disabled after current seat verification"
    );
    ensure!(
        !(claude && confirm_legacy_route),
        "Claude Code requires a recorded Team route for resume"
    );
    let mut config = config::load(
        find_codex_home()?,
        profile.clone(),
        paths,
        ephemeral,
        args.cd,
    )
    .await?;
    prompt::apply(&mut config, batch);
    config.background_lifetime = background;
    let subscription = match args.verified_chatgpt_account {
        Some(label) => {
            let source = chatgpt::authorize(&mut config, &label).await?;
            eprintln!(
                "Using ChatGPT plan for {label} with verified settings. Manage usage at https://chatgpt.com/settings/usage"
            );
            Some(source)
        }
        None => None,
    };
    let temperature = config.responses_temperature;
    let ui = Terminal {
        batch,
        keep_background: background == BackgroundLifetime::Detached,
    };
    // Closing the terminal or stopping Skel must still shut the thread down,
    // so the processes its commands left running are stopped too. Listen
    // before the thread starts, so a signal during startup is not lost.
    let mut signals = Signals::new()?;
    let resumed = resume.is_some();
    let interface = !batch && !args.plain && tui::available();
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
    let described = interface.then(|| tui::describe(&config, &profile.to_string()));
    let skel_tools = config.features.enabled(Feature::SkelTools);
    if !interface {
        for warning in &config.startup_warnings {
            eprintln!("warning: {warning}");
        }
    }
    let codex_home = config.codex_home.to_path_buf();
    let (
        manager,
        NewThread {
            thread_id, thread, ..
        },
        truncation,
        limit,
    ) = start(config, &profile, resume, confirm_legacy_route, subscription).await?;
    let _saved_output_guard = SavedOutputGuard::new(codex_home, thread_id);
    let result = match described {
        Some(described) => {
            let session = skel_tui::Session {
                thread_id: thread_id.to_string(),
                limit,
                prompt,
                ..described
            };
            tui::session(&thread, session, resumed, &mut signals).await
        }
        None => {
            ui.session(
                &thread,
                thread_id,
                prompt.unwrap_or_default(),
                temperature,
                truncation,
                skel_tools,
                &mut signals,
            )
            .await
        }
    };
    let shutdown = timeout(Duration::from_secs(10), async {
        let result = thread.shutdown_and_wait().await;
        manager.remove_thread(&thread_id).await;
        result
    })
    .await
    .context("thread shutdown timed out")
    .and_then(|result| result.context("shut down thread"));
    drop(_saved_output_guard);
    settle(result, shutdown)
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
                "warning: another Skel session holds thread {thread_id}; \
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

async fn start(
    mut config: Config,
    profile: &ProfileV2Name,
    resume: Option<ThreadId>,
    confirm_legacy_route: bool,
    subscription: Option<String>,
) -> anyhow::Result<(ThreadManager, NewThread, TruncationPolicy, Option<u64>)> {
    ensure!(
        !config.codex_home.join("environments.toml").exists(),
        "configured remote environments are unsupported"
    );
    let prepared = EnvironmentManager::prepare_from_env().await?;
    ensure!(
        !prepared.default_environment_is_remote(),
        "local execution is required"
    );
    let paths = ExecServerRuntimeOptions::from_optional_paths(
        config.codex_self_exe.clone(),
        config.codex_linux_sandbox_exe.clone(),
    )?;
    let environments = Arc::new(prepared.build(Some(paths), config.http_client_factory())?);
    let auth = if config.model_provider_id == codex_core_api::OPENAI_PROVIDER_ID {
        AuthManager::shared_from_config(&config, false).await?
    } else {
        AuthManager::shared_from_config_with_auth_modes(&config, false, Vec::new()).await?
    };
    ensure!(
        config.model_provider_id != codex_core_api::OPENAI_PROVIDER_ID
            || auth.auth_cached().is_some(),
        "no OpenAI credential found; the openai provider needs auth.json in the Skel home"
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
        "{model} requires Code Mode; select a direct-tool model"
    );
    if config.model_provider.is_stateless() {
        ensure!(
            !info.use_responses_lite,
            "stateless routes do not support Responses Lite"
        );
        ensure!(
            config.model_context_window.is_none()
                || config.model_context_window == info.context_window,
            "model_context_window exceeds the model limit"
        );
        config.model_context_window = info.context_window;
        // Check the route-specific credential only after validating
        // the model and before starting the session or any integrations.
        config.model_provider.api_key()?;
    }
    let mut route = route::identity(&config, profile, &info, &auth)?;
    if let Some(source) = subscription {
        route.credential_source = source;
    }
    let mut extensions = ExtensionRegistryBuilder::<Config>::new();
    if config.model_provider_id == "claude_code" {
        let adapter = claude::Adapter::open(&mut route)?;
        extensions.model_request_contributor(Arc::new(adapter));
    }
    let earlier = route::earlier(&config, &info, &auth, &route)?;
    let db = init_state_db(&config).await;
    let store = ThreadStoreBuilder::from_config(&config, db.clone())
        .with_session_route(route, earlier, confirm_legacy_route)
        .build();
    let history = if let Some(thread_id) = resume {
        let saved = store
            .read_thread(ReadThreadParams {
                thread_id,
                include_archived: false,
                include_history: false,
            })
            .await?;
        ensure!(
            saved.cwd == config.cwd.as_path(),
            "resume from the original project directory or specify it with --cd"
        );
        ensure!(
            saved.model_provider == config.model_provider_id
                && saved
                    .model
                    .as_ref()
                    .is_none_or(|m| Some(m) == config.model.as_ref()),
            "resume requires the original provider and model"
        );
        let history = store
            .load_latest_model_context(LoadThreadHistoryParams {
                thread_id,
                include_archived: false,
            })
            .await?;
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
    extensions.tool_contributor(Arc::new(read::ReadTool {
        skel_tools: config.features.enabled(Feature::SkelTools),
        images: read::accepts_images(
            &info,
            config.model_provider.wire_api,
            config.model_provider.is_device(),
        ),
    }));
    let manager = ThreadManager::new(
        &config,
        startup,
        CodexAppsToolsCache::default(),
        SessionSource::Exec,
        environments,
        Arc::new(extensions.build_with_tool_policy(Some(tools::policy()))),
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
            manager
                .resume_thread_with_history(config, history, auth, None, Default::default())
                .await?
        }
        None => {
            manager
                .start_thread(StartThreadOptions::new(config))
                .await?
        }
    };
    // Core's own meter counts against this limit too.
    let limit = info
        .auto_compact_token_limit()
        .and_then(|limit| u64::try_from(limit).ok());
    let truncation = info.truncation_policy.into();
    Ok((manager, thread, truncation, limit))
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
            Err(anyhow::anyhow!("thread shutdown timed out")),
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

    #[test]
    fn background_parses_after_the_subcommand_and_defaults_to_session() {
        let args = Args::try_parse_from(["skel", "exec", "--background", "detached", "hi"])
            .expect("parse");
        assert_eq!(args.background, Background::Detached);
        let args = Args::try_parse_from(["skel", "--profile", "p"]).expect("parse");
        assert_eq!(args.background, Background::Session);
        assert!(Args::try_parse_from(["skel", "--background", "forever"]).is_err());
    }
}
