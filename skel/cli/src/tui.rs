//! Drives the terminal interface from a thread: Core's events become the interface's, and what
//! the person wants becomes operations. The interface itself is the `skel-tui` crate.

mod bridge;
#[cfg(test)]
mod model;
mod stood;

use std::io::IsTerminal;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Context;
use codex_config::ConfigLayerSource;
use codex_config::config_toml::SkelTheme;
use codex_config::types::NotificationCondition;
use codex_config::types::NotificationMethod;
use codex_config::types::Notifications;
use codex_config::types::TuiNotificationSettings;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::CodexThread;
use codex_core_api::Config;
use codex_core_api::ContextParts;
use codex_core_api::EventMsg;
use codex_core_api::Feature;
use codex_core_api::Op;
use codex_core_api::ThreadId;
use codex_core_api::ThreadSettingsOverrides;
use codex_core_api::TurnInputRequest;
use codex_core_api::UserInput;
use codex_history::RolloutItem;
use codex_model_provider_info::WireApi;
use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::TurnItem;
use codex_protocol::openai_models::CatalogModel;
use codex_protocol::openai_models::ModelOrigin;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::request_permissions::PermissionGrantScope;
use codex_protocol::request_permissions::RequestPermissionsResponse;
use codex_rollout::RolloutRecorder;
use futures::FutureExt;
use skel_events::Kept;
use skel_events::window::Compared;
use skel_tui::Alerts;
use skel_tui::Cause;
use skel_tui::Event;
use skel_tui::Last;
use skel_tui::Parts;
use skel_tui::Permissions;
use skel_tui::Request;
use skel_tui::Said;
use skel_tui::Session;
use skel_tui::Theme;
use skel_tui::Ui;
use skel_tui::Visitor;
use skel_tui::Way;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use self::bridge::Bridge;
use self::bridge::Step;
pub use self::bridge::changes;
pub use self::bridge::command_text;
use self::bridge::tokens;
use crate::awake::Awake;
use crate::budget::Asked;
use crate::budget::Budget;
use crate::config::Settings;
use crate::counters::Counters;
use crate::cut_off::CutOff;
use crate::detach::Host;
use crate::effort::Chosen;
use crate::extensions::Approved;
use crate::extensions::Asks;
use crate::extensions::Kind;
use crate::extensions::not_loaded;
use crate::mcp;
use crate::mcp::Servers;
use crate::preview::Previews;
use crate::read_only::ReadOnly;
use crate::recall::Recall;
use crate::sessions;
use crate::sessions::Gives;
use crate::skills::Skills;
use crate::terminal::Signals;
use crate::terminal::Stop;
use crate::terminal::interrupt;

/// The share of the compaction limit from which Core's meter line asks for a checkpoint
/// (`CUE_PERCENT`, which Core keeps private).
const CUE: u8 = 85;

/// Whether the interface can be drawn here. Without a `TERM` that says what the
/// terminal can do, the plain prompt is used, as with `--plain`.
pub fn available() -> bool {
    let term = std::env::var("TERM").unwrap_or_default();
    std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && !matches!(term.as_str(), "" | "dumb")
}

/// What a model's entry in the catalog says that only the start of a thread resolves.
#[derive(Clone, Debug, Default)]
pub struct Model {
    /// The tokens at which older context is replaced.
    pub limit: Option<u64>,
    pub window: Option<u64>,
    /// Nobody said how large the window is.
    pub assumed: bool,
    pub effort: Option<String>,
    /// The efforts to choose from, the least first, each with what the catalog says of it.
    pub efforts: Vec<(String, String)>,
    /// Whether it can be shown images.
    pub images: bool,
    /// How the session comes back other than the profile says.
    pub left: Option<String>,
    /// The other version of Claude Code that the session began under.
    pub began: Option<String>,
    /// The machine that commands and files are on, if it is not this one.
    pub away: Option<String>,
    /// How the skills differ from those that the session had, for the person.
    pub skills: Option<String>,
}

impl Model {
    /// To be called before a start puts the window it resolved into `config`.
    pub fn of(info: &CatalogModel, config: &Config) -> Self {
        let tokens = |count: Option<i64>| count.and_then(|count| u64::try_from(count).ok());
        let own = config.model_reasoning_effort.as_ref();
        let effort = own.or(info.default_reasoning_level.as_ref());
        let efforts = efforts(info, config);
        let effort = effort
            .filter(|_| own.is_some() || !efforts.is_empty())
            .map(ToString::to_string);
        // Claude Code and Antigravity are told one in any case.
        let effort = effort.or_else(|| {
            takes_plan_efforts(config).then(|| codex_claude_code::protocol::EFFORT.to_owned())
        });
        Self {
            limit: tokens(info.auto_compact_token_limit()),
            window: tokens(info.resolved_context_window()),
            assumed: info.origin == ModelOrigin::Synthetic && config.model_context_window.is_none(),
            // A model that takes none has none, whatever its entry says.
            effort,
            efforts,
            images: false,
            left: None,
            began: None,
            away: None,
            skills: None,
        }
    }
}

fn takes_plan_efforts(config: &Config) -> bool {
    [crate::config::CLAUDE, crate::config::ANTIGRAVITY].contains(&config.model_provider_id.as_str())
}

/// The efforts there are to choose from. Claude Code takes its own as an argument. A Chat server may
/// refuse the field, so there the profile has to name one.
fn efforts(info: &CatalogModel, config: &Config) -> Vec<(String, String)> {
    if takes_plan_efforts(config) {
        return plan_efforts();
    }
    if config.model_provider.wire_api != WireApi::Responses
        && config.model_reasoning_effort.is_none()
    {
        return vec![];
    }
    let mut levels = info.supported_reasoning_levels.clone();
    if levels.is_empty() && config.model_provider_id == crate::config::CHATGPT {
        // That profile's own entry leaves them out.
        let listed = codex_models_manager::bundled_models_response().ok();
        let own = listed.and_then(|all| all.models.into_iter().find(|m| m.slug == info.slug));
        levels = own
            .map(|model| model.supported_reasoning_levels)
            .unwrap_or_default();
    }
    offered(levels, config.model_reasoning_effort.as_ref())
}

/// What a session in Claude Code or Antigravity may ask for. A change starts another process, which has no prompt
/// cache.
pub fn plan_efforts() -> Vec<(String, String)> {
    let said = |effort: &str| match effort {
        "low" => "quick, with little thinking",
        "medium" => "Skel's default",
        _ => "more thinking, and uses more of your plan",
    };
    let all = codex_claude_code::protocol::EFFORTS.iter();
    all.map(|effort| ((*effort).to_owned(), said(effort).to_owned()))
        .collect()
}

/// `levels` as they are offered, with the profile's `own` among them.
pub fn offered(
    mut levels: Vec<ReasoningEffortPreset>,
    own: Option<&ReasoningEffort>,
) -> Vec<(String, String)> {
    // These two are ways to run several agents, which Skel does not.
    levels.retain(|level| {
        !matches!(
            level.effort,
            ReasoningEffort::Ultra | ReasoningEffort::Persistent
        )
    });
    let levels = levels.into_iter();
    let mut out: Vec<(String, String)> = levels
        .map(|level| (level.effort.to_string(), level.description))
        .collect();
    if let Some(own) = own {
        // The catalog does not have the model, but the profile names an effort, so its server takes
        // them.
        if out.is_empty() {
            out = ["low", "medium", "high"]
                .map(|own| (own.into(), String::new()))
                .to_vec();
        }
        // The person's own can always be chosen again.
        let own = own.to_string();
        if !out.iter().any(|(effort, _)| *effort == own) {
            out.insert(0, (own, "set in the profile".into()));
        }
    }
    out
}

/// The project's own settings, where they were left out because it is not trusted, and why.
fn unread(config: &Config) -> Option<String> {
    let mut layers = config.config_layer_stack.all_layers_low_to_high();
    layers.find_map(|layer| match (&layer.name, &layer.disabled_reason) {
        (ConfigLayerSource::Project { dot_codex_folder }, Some(why)) => {
            let folder = dot_codex_folder.display();
            // The loader's words also promise hooks and rules, which Skel takes from no project.
            let own = why.split_once(", add ").map_or(why.as_str(), |(_, own)| own);
            let own = own.split_once(" as a trusted project in ");
            Some(match own {
                Some((project, file)) => format!(
                    "{folder} is ignored because this project is not trusted. To use its \
                     config.toml, add this to {}:\n[projects.{project:?}]\ntrust_level = \"trusted\"",
                    file.trim_end_matches('.')
                ),
                None => format!("{folder} is ignored: you marked this project as untrusted"),
            })
        }
        _ => None,
    })
}

/// How many files in Skel's home have rules for commands.
fn rules(config: &Config) -> usize {
    let files = std::fs::read_dir(config.codex_home.join("rules"));
    let files = files.into_iter().flatten().flatten();
    let rules = files.filter(|file| file.path().extension().is_some_and(|ext| ext == "rules"));
    rules.count()
}

/// What a policy of its own kind lets the person be asked for.
fn asked_for(policy: AskForApproval) -> Vec<String> {
    match policy {
        AskForApproval::Granular(own) => [
            (own.sandbox_approval, "commands outside the sandbox"),
            (own.rules, "commands your rules ask about"),
            (own.request_permissions, "more permissions"),
        ]
        .into_iter()
        .filter(|(asks, _)| *asks)
        .map(|(_, what)| what.to_string())
        .collect(),
        _ => vec![],
    }
}

/// What the session may do from its next turn on, as its thread has it now.
async fn permissions(thread: &CodexThread, mode: &ReadOnly, cwd: &Path) -> Permissions {
    let settings = thread.config_snapshot().await;
    let profile = &settings.permission_profile;
    let files = profile.file_system_sandbox_policy();
    Permissions {
        read_only: mode.is_on(),
        sandbox: settings.sandbox_policy().to_string(),
        approvals: settings.approval_policy.to_string(),
        network: profile.network_sandbox_policy().is_enabled(),
        writable: (!files.has_full_disk_write_access()).then(|| {
            let roots = files.get_writable_roots_with_cwd(cwd).into_iter();
            roots.map(|root| root.root.into_path_buf()).collect()
        }),
        asked_for: asked_for(settings.approval_policy),
        wider: vec![],
    }
}

/// What the interface shows of `config`, before the thread takes it.
pub(crate) fn describe(config: &Config, profile: &str, recall: &Recall) -> Session {
    let provider = &config.model_provider;
    let host = provider
        .base_url
        .as_deref()
        .and_then(|url| url::Url::parse(url).ok())
        .and_then(|url| {
            let host = url.host_str()?.to_string();
            Some(
                url.port()
                    .map_or(host.clone(), |port| format!("{host}:{port}")),
            )
        });
    let place = host.unwrap_or_else(|| config.model_provider_id.clone());
    // Its address names no server: Claude Code sends, with the login it keeps itself.
    let place = match config.model_provider_id.as_str() {
        crate::config::CLAUDE => "Anthropic · Claude Code's login".to_string(),
        crate::config::ANTIGRAVITY => "Google · Antigravity's login".to_string(),
        _ => place,
    };
    // A server on the person's network is theirs, and is not on this device.
    let nearby = crate::config::nearby(provider);
    let route = match (provider.is_device(), nearby) {
        (true, _) => format!("{place} · this machine"),
        (false, Some(plain)) => format!("{place} · {}", skel_events::terms::nearby(plain).0),
        (false, None) => place,
    };
    let unread = unread(config);
    let mut notes = config.startup_warnings.clone();
    // Someone who marked the project as untrusted knows it.
    if config.active_project.trust_level.is_none() {
        notes.extend(unread.clone());
    }
    let asked_for = asked_for(*config.permissions.approval_policy.get());
    let features = crate::config::OPTIONAL.iter();
    let features = features.filter(|feature| config.features.enabled(**feature));
    Session {
        version: match env!("CARGO_PKG_VERSION") {
            "0.0.0" => "development build".to_string(),
            version => version.to_string(),
        },
        profile: profile.to_string(),
        model: config.model.clone().unwrap_or_default(),
        effort: config
            .model_reasoning_effort
            .as_ref()
            .map(ToString::to_string),
        route,
        approvals: config.permissions.approval_policy.get().to_string(),
        cwd: config.cwd.to_path_buf(),
        elsewhere: std::env::current_dir().ok().as_deref() != Some(config.cwd.as_path()),
        cue: config
            .features
            .enabled(Feature::SkelCheckpoint)
            .then_some(CUE),
        notes,
        unread,
        asked_for,
        features: features.map(|feature| feature.key().to_string()).collect(),
        rules: rules(config),
        temperature: config.responses_temperature.map(|own| own.to_string()),
        key: provider.env_key.clone(),
        // One login serves every profile with this provider.
        login: (config.model_provider_id == crate::config::CHATGPT)
            .then(|| "skel --profile chatgpt login".to_string()),
        device: provider.is_device(),
        nearby: nearby.is_some(),
        plain: nearby == Some(true),
        motion: config.animations,
        alerts: alerts(&config.tui_notifications),
        recalled: recall.earlier(),
        keeps: recall.keeps(),
        ..Session::default()
    }
}

/// When the inherited `[tui]` settings want the person alerted. A list names the kinds as the
/// stock interface does. With `notifications = false` the terminal is left alone, and only the
/// user's own command still hears of it.
fn alerts(settings: &TuiNotificationSettings) -> Alerts {
    let kind = |name: &str| match &settings.notifications {
        Notifications::Enabled(_) => true,
        Notifications::Custom(kinds) => kinds.iter().any(|kind| kind == name),
    };
    Alerts {
        asked: kind("approval-requested"),
        ended: kind("agent-turn-complete"),
        always: settings.condition == NotificationCondition::Always,
        way: match settings.method {
            NotificationMethod::Auto => None,
            NotificationMethod::Osc9 => Some(Way::Osc9),
            NotificationMethod::Osc777 => Some(Way::Osc777),
            NotificationMethod::Bel => Some(Way::Bell),
        },
        silent: settings.notifications == Notifications::Enabled(false),
    }
}

/// The last messages of a resumed session, as they were said, and how many there are before them. What the model
/// is given as a user can also be context that no one typed, so this reads the
/// items Core recorded for people.
fn earlier(history: &[RolloutItem], most: usize) -> (Vec<Said>, usize) {
    let said = history.iter().filter_map(|item| match item {
        RolloutItem::EventMsg {
            event: EventMsg::ItemCompleted(e),
            ..
        } => match &e.item {
            TurnItem::UserMessage(item) => Some(Said::Person(item.message())),
            TurnItem::AgentMessage(item) => {
                let text = item.content.iter().map(|part| match part {
                    AgentMessageContent::Text { text } => text.as_str(),
                });
                Some(Said::Model(text.collect()))
            }
            _ => None,
        },
        _ => None,
    });
    let mut said: Vec<Said> = said.collect();
    let before = said.len().saturating_sub(most);
    (said.split_off(before), before)
}

/// Where a session is shown.
pub enum Place<'a> {
    Terminal,
    /// In whichever terminal comes to this process, the first with the visitor.
    Host(&'a mut Host, Option<Visitor>, PathBuf),
    Window(crate::Front),
}

/// The interface that shows the session.
enum Shown {
    Terminal(Ui),
    Window(crate::Front),
}

impl Shown {
    fn send(&self, event: Event) {
        match self {
            Self::Terminal(ui) => ui.send(event),
            #[cfg(unix)]
            Self::Window(window) => window.send(event),
            #[cfg(not(unix))]
            Self::Window(window) => match *window {},
        }
    }

    /// Lets no terminal in any more, whether `anyway` or only if none is there. A window is the
    /// only one its session ever has.
    fn close(&self, anyway: bool) -> bool {
        match self {
            Self::Terminal(ui) => ui.entrance().close(anyway),
            Self::Window(_) => anyway,
        }
    }

    fn finish(self) -> Option<Last> {
        match self {
            Self::Terminal(ui) => Some(ui.finish()),
            Self::Window(_) => None,
        }
    }
}

/// How a session that went well ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Over {
    Left,
    /// The person wants another one in its place.
    Anew,
    /// They want this saved one in its place.
    Instead(Kept),
}

/// What holds the session back: read-only, its ceilings, and what a crash cut off. And what the person
/// approved for it: the skills, some of which can wait for a yes, and its MCP servers, whose calls are
/// asked about. Last the ceilings as the command line set them, which a session in this one's place
/// has too.
type Guards = (
    ReadOnly,
    Option<Arc<Budget>>,
    Option<CutOff>,
    Arc<Skills>,
    Servers,
    Asked,
);

/// Runs the session until the person leaves.
pub async fn session(
    thread: &Arc<CodexThread>,
    mut session: Session,
    previews: Previews,
    (own, chosen, recall): (Settings, Chosen, Recall),
    guards: Guards,
    signals: &mut Signals,
    place: Place<'_>,
) -> (anyhow::Result<Over>, Option<Last>) {
    match prepared(thread, &mut session, &own, (&guards.0, &guards.1)).await {
        Ok(()) => {
            run(
                thread,
                session,
                previews,
                (own, chosen, recall),
                guards,
                signals,
                place,
            )
            .await
        }
        Err(err) => (Err(err), None),
    }
}

/// Fills in what only the thread knows.
async fn prepared(
    thread: &Arc<CodexThread>,
    session: &mut Session,
    own: &Settings,
    (mode, budget): (&ReadOnly, &Option<Arc<Budget>>),
) -> anyhow::Result<()> {
    session.theme = match own.theme {
        SkelTheme::Auto => Theme::Auto,
        SkelTheme::Dark => Theme::Dark,
        SkelTheme::Light => Theme::Light,
        SkelTheme::Terminal => Theme::Terminal,
    };
    // As the thread has it: a session that began read-only shows that, and not its profile.
    let may = permissions(thread, mode, &session.cwd).await;
    session.may(may);
    session.sockets = own.unix_sockets;
    session.notes.extend(
        budget
            .as_ref()
            .and_then(|budget| budget.told())
            .map(|told| {
                format!("this session {told}; after that, Skel sends nothing more to the model")
            }),
    );
    let sources = thread.instruction_sources().await.into_iter();
    session.instructions = sources
        .map(|source| match source.to_abs_path() {
            Ok(path) => path.into_path_buf(),
            Err(_) => PathBuf::from(source.inferred_native_path_string()),
        })
        .collect();
    session.file = thread.rollout_path();
    if let Some(usage) = thread.token_usage_info().await {
        session.usage = tokens(&usage);
    }
    if session.resumed {
        // The store pages a long thread, so its whole history is only in the file.
        let path = thread.rollout_path().context("the session has no file");
        let items = match path {
            Ok(path) => RolloutRecorder::load_rollout_items(&path)
                .await
                .map(|(items, ..)| items)
                .map_err(anyhow::Error::from),
            Err(err) => Err(err),
        };
        match items {
            Ok(items) => (session.earlier, session.before) = earlier(&items, own.earlier),
            Err(err) => session
                .notes
                .push(format!("could not show the earlier messages: {err:#}")),
        }
    }
    Ok(())
}

/// How often it is looked at what still runs: by a session that nobody watches, and by one in which
/// a command left something behind.
const DONE: Duration = Duration::from_secs(1);

/// How long is waited for commands that were told to stop. On this machine each is killed after two
/// seconds.
const ENDS: Duration = Duration::from_secs(5);

async fn run(
    thread: &Arc<CodexThread>,
    session: Session,
    mut previews: Previews,
    (own, chosen, recall): (Settings, Chosen, Recall),
    (mode, budget, cut_off, skills, servers, asked_for): Guards,
    signals: &mut Signals,
    place: Place<'_>,
) -> (anyhow::Result<Over>, Option<Last>) {
    let folder = session.cwd.clone();
    // What `/diff` copies for Git is hidden from the commands that start after this.
    #[cfg(unix)]
    if session.compares && matches!(place, Place::Terminal | Place::Host(..)) {
        crate::worktree::brought::prepare(&thread.config().await.codex_home);
    }
    let this = This {
        thread: session.thread_id.clone(),
        profile: session.profile.clone(),
    };
    let session_detaches = matches!(place, Place::Host(..));
    let (requests, mut asked) = mpsc::unbounded_channel();
    let send = move |request| {
        let _ = requests.send(request);
    };
    let started = |ui: std::io::Result<Ui>| {
        ui.map(Shown::Terminal)
            .context("start the terminal interface")
    };
    let (ui, mut host) = match place {
        Place::Terminal => (started(skel_tui::start(session, send)), None),
        Place::Host(host, visitor, home) => {
            let known = session.clone();
            let ui = skel_tui::host(session, send);
            let opened = ui.as_ref().map_or(Ok(()), |ui| {
                host.open(&home, &known, visitor, ui.entrance())
            });
            if let (Ok(_), Err(err)) = (&ui, opened) {
                return (Err(err), None);
            }
            (started(ui), Some(host))
        }
        #[cfg(unix)]
        Place::Window(mut window) => {
            window.open(session, budget.clone(), send);
            (Ok(Shown::Window(window)), None)
        }
        #[cfg(not(unix))]
        Place::Window(window) => match window {},
    };
    let ui = match ui {
        Ok(ui) => ui,
        Err(err) => return (Err(err), None),
    };
    let mut bridge = Bridge::default();
    let settings = thread.config_snapshot().await;
    let files = settings.permission_profile.file_system_sandbox_policy();
    bridge.denies_reads = files.has_denied_read_restrictions();
    bridge.cwd = folder.to_string_lossy().into_owned();
    bridge.budget = budget;
    bridge.servers = servers;
    if let Some(cut_off) = cut_off {
        bridge.cut_off(&cut_off);
    }
    // Nothing on the screen waits, and there is no screen.
    let mut resting = false;
    let mut looks = tokio::time::interval(DONE);
    looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut alerts = vec![];
    // What was told to stop, each with whether it is gone.
    let mut ending = vec![];
    let mut rested = false;
    let mut awake = Awake::new(own.awake);
    // The question of a session that was cut off is there before anything comes.
    let mut begun = perform(
        &mut bridge,
        thread,
        &ui,
        &chosen,
        (&mode, &folder),
        &mut ending,
    )
    .await;
    // Those about extensions come after it. No turn waits for them.
    let home = &thread.config().await.codex_home;
    let asks = Arc::new(Asks::new(home, &skills.waiting, &bridge.servers.waiting));
    ask_next(&asks, &ui).await;
    // What was looked up for the person beside the session, which does not wait for it.
    let (looked_up, mut found) = mpsc::unbounded_channel();
    // The session that is to take the place of this one, while it is looked at.
    let mut wanted: Option<String> = None;
    // Set once nobody waits for the comparison that runs, which ends Git.
    let mut comparing = Arc::<AtomicBool>::default();
    let result = loop {
        if let Err(err) = std::mem::replace(&mut begun, Ok(())) {
            break Err(err);
        }
        if bridge.stays_cut_off() {
            break Ok(Over::Left);
        }
        let stops = async {
            match &mut host {
                Some(host) => host.stops.recv().await,
                None => std::future::pending().await,
            }
        };
        let step = tokio::select! {
            stop = signals.recv() => match stop {
                // A terminal that hangs up is not this process's own.
                Stop::Signal("SIGHUP") if session_detaches => continue,
                stop => break Err(stop.into_error()),
            },
            Some(stream) = stops => {
                let stop = host.as_mut().map(|host| host.stop(stream));
                break Err(stop.unwrap_or(Stop::CtrlC).into_error());
            }
            // A command that was left running keeps the session, which would end it.
            _ = looks.tick(), if resting && !bridge.running() || bridge.watches() => {
                let runs = still_run(thread).await;
                let done = resting && !bridge.running() && runs.is_empty();
                if done && ui.close(false) {
                    rested = true;
                    break Ok(Over::Left);
                }
                bridge.still_run(&runs);
                Ok(())
            }
            request = asked.recv() => match request {
                None | Some(Request::Quit) => break Ok(Over::Left),
                Some(Request::Anew) => break Ok(Over::Anew),
                // Looked at again, since it can have been opened elsewhere by now.
                Some(Request::Instead(id)) => {
                    wanted.clone_from(&id);
                    if id.is_some() {
                        let (home, folder, this) = (home.clone(), folder.clone(), this.clone());
                        let (mode, looked_up) = (mode.clone(), looked_up.clone());
                        tokio::spawn(async move {
                            let found = others(&home, &folder, &this, (&mode, asked_for)).await;
                            let _ = looked_up.send(Found::Again(found));
                        });
                    }
                    Ok(())
                }
                Some(Request::Compare) => {
                    // The one before is of no use any more.
                    comparing.store(true, Ordering::Relaxed);
                    comparing = Arc::default();
                    let (home, folder) = (home.to_path_buf(), folder.clone());
                    let (file, looked_up) = (thread.rollout_path(), looked_up.clone());
                    let stop = Arc::clone(&comparing);
                    tokio::spawn(async move {
                        let told = compared(home, folder, file, Arc::clone(&stop)).await;
                        if !stop.load(Ordering::Relaxed) {
                            let _ = looked_up.send(Found::Tell(Event::Compared(Box::new(told))));
                        }
                    });
                    Ok(())
                }
                Some(Request::Sessions) => {
                    let (home, folder, this) = (home.clone(), folder.clone(), this.clone());
                    let (mode, looked_up) = (mode.clone(), looked_up.clone());
                    tokio::spawn(async move {
                        let found = others(&home, &folder, &this, (&mode, asked_for)).await;
                        let told = found.map_or_else(
                            |err| {
                                let why = format!("could not list the other sessions: {err:#}");
                                Event::Warning(why)
                            },
                            Event::Sessions,
                        );
                        let _ = looked_up.send(Found::Tell(told));
                    });
                    Ok(())
                }
                // Its signal comes too, before or after.
                Some(Request::Lost) => break Err(Stop::Signal("SIGHUP").into_error()),
                Some(Request::Alert(alert)) => {
                    if let Some(command) = &own.alert {
                        alerts.extend(command.run(alert, &folder));
                    }
                    Ok(())
                }
                Some(Request::Resting(rests)) => {
                    resting = rests;
                    Ok(())
                }
                // What they say next has to come after it.
                Some(Request::Extension { id, digest, allow }) => {
                    let own = Arc::clone(&asks);
                    let yes = on_disk(move || own.answer(id, &digest, allow)).await;
                    let told = match yes.flatten() {
                        Some(Ok(own)) if own.kind() == Kind::Skill => {
                            let skills = Arc::clone(&skills);
                            on_disk(move || {
                                let told = skills.take(own);
                                vec![told, Event::Skills(skills.listed())]
                            })
                            .await
                        }
                        Some(Ok(own)) => Some(take_server(thread, &mut bridge.servers, &own).await),
                        Some(Err(why)) => Some(vec![why]),
                        None => None,
                    };
                    told.into_iter().flatten().for_each(|event| ui.send(event));
                    ask_next(&asks, &ui).await;
                    Ok(())
                }
                Some(request) => {
                    // Whatever they ask of this session, it is this one they want.
                    wanted = None;
                    if let Request::Say(text) = &request {
                        recall.keep(text);
                    }
                    bridge.request(request);
                    Ok(())
                }
            },
            Some(event) = found.recv() => {
                let all = match event {
                    Found::Tell(event) => {
                        ui.send(event);
                        None
                    }
                    Found::Again(all) => Some(all),
                };
                // Unless they thought better of it meanwhile.
                if let (Some(all), Some(id)) = (all, wanted.take()) {
                    let why = match all.map(|all| chosen_of(all, &id)) {
                        _ if bridge.running() => "Skel is working".into(),
                        Ok(Ok(own)) => break Ok(Over::Instead(own)),
                        Ok(Err((why, all))) => {
                            ui.send(Event::Sessions(all));
                            why
                        }
                        Err(err) => format!("{err:#}"),
                    };
                    ui.send(Event::Warning(format!("still in this session: {why}")));
                }
                Ok(())
            }
            event = thread.next_event() => match event {
                Ok(event) => bridge.event(event),
                Err(err) => Err(err.into()),
            },
            Some(coming) = previews.next() => {
                // What Core said before this was sent is there by now, and comes first.
                let mut told = Ok(());
                while told.is_ok()
                    && let Some(event) = thread.next_event().now_or_never()
                {
                    told = event.map_err(Into::into).and_then(|event| bridge.event(event));
                }
                if let Some(piece) = previews.counts(coming) {
                    bridge.preview(piece);
                }
                told
            }
        };
        awake.keep(bridge.running() && !bridge.asks());
        if bridge.unsure() {
            bridge.still_run(&still_run(thread).await);
        }
        // What came before an error is still shown.
        let done = perform(
            &mut bridge,
            thread,
            &ui,
            &chosen,
            (&mode, &folder),
            &mut ending,
        )
        .await;
        if let Err(err) = step.and(done) {
            break Err(err);
        }
    };
    comparing.store(true, Ordering::Relaxed);
    // Those who come now wait for the end, and then go on from what is saved.
    ui.close(true);
    let running = bridge.running();
    // The run is over, so every command goes with it, as after Ctrl-C at the plain prompt.
    // After a signal they go first: the person's editor can have the terminal, and giving it
    // back waits for that to end.
    let mut ui = Some(ui);
    let mut last = None;
    if result.is_ok() {
        last = ui.take().and_then(Shown::finish);
    }
    interrupt(thread, running, false, &mut Counters::default()).await;
    let last = last.or_else(|| ui.take().and_then(Shown::finish));
    if rested {
        // Nobody is there to see that it ended but for these.
        for alert in alerts {
            let _ = alert.await;
        }
    }
    (result, last)
}

/// What was looked up beside the session.
enum Found {
    Tell(Event),
    /// The other sessions, for one that the person chose.
    Again(anyhow::Result<Vec<Kept>>),
}

/// What another session has to know of this one to take its place.
#[derive(Clone)]
struct This {
    thread: String,
    profile: String,
}

/// The other sessions of `folder`.
async fn others(
    home: &AbsolutePathBuf,
    folder: &Path,
    this: &This,
    (mode, asked): (&ReadOnly, Asked),
) -> anyhow::Result<Vec<Kept>> {
    const WAIT: Duration = Duration::from_secs(10);
    let gives = Gives {
        home,
        folder,
        thread: ThreadId::from_string(&this.thread)?,
        profile: &this.profile,
        held: mode.is_on() || asked != Asked::default(),
        spends: asked.spend.is_some(),
    };
    let found = tokio::time::timeout(WAIT, sessions::beside(&gives)).await;
    found.context("it took too long")?
}

/// The session `id` of `all`, if it can be opened, or why not and all of them.
fn chosen_of(all: Vec<Kept>, id: &str) -> Result<Kept, (String, Vec<Kept>)> {
    let own = all.iter().find(|own| own.id == id).cloned();
    match own {
        Some(Kept {
            blocked: Some(why), ..
        }) => Err((why, all)),
        Some(own) => Ok(own),
        None => Err(("the other one is no longer there".into(), all)),
    }
}

#[cfg(unix)]
async fn compared(
    home: PathBuf,
    folder: PathBuf,
    file: Option<PathBuf>,
    stop: Arc<AtomicBool>,
) -> Compared {
    crate::worktree::review::since_it_began(home, folder, file, stop).await
}

#[cfg(not(unix))]
async fn compared(_: PathBuf, _: PathBuf, _: Option<PathBuf>, _: Arc<AtomicBool>) -> Compared {
    Compared::default()
}

/// Asks the person about the next extension that waits.
async fn ask_next(asks: &Arc<Asks>, ui: &Shown) {
    let asks = Arc::clone(asks);
    let told = on_disk(move || asks.next()).await.unwrap_or_default();
    told.into_iter().for_each(|event| ui.send(event));
}

/// Does what reads files, or writes them too, on a thread for that.
async fn on_disk<T: Send + 'static>(what: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(what).await.ok()
}

/// Starts a server that the person approved just now, if the session still takes one. Returns what
/// there is to tell them.
async fn take_server(thread: &CodexThread, servers: &mut Servers, server: &Approved) -> Vec<Event> {
    let (settings, told) = servers.take(server);
    if let Some(settings) = settings
        && let Err(why) = mcp::start(thread, server.name(), settings).await
    {
        let why = not_loaded(server.kind(), server.name(), &why);
        return vec![Event::Warning(why)];
    }
    told
}

/// The processes that Core lists: commands that run, and those that ended while something they
/// started still does.
async fn still_run(thread: &CodexThread) -> Vec<i32> {
    let listed = thread.list_background_terminals().await.into_iter();
    listed
        .filter_map(|own| own.process_id.parse().ok())
        .collect()
}

/// Those of them that were started with more than read-only allows, or nobody knows with what, each
/// with its command.
async fn wider(thread: &CodexThread) -> Vec<(i32, String)> {
    let listed = thread.list_background_terminals().await.into_iter();
    let wider = listed.filter(|own| !own.read_only);
    wider
        .filter_map(|own| Some((own.process_id.parse().ok()?, own.command)))
        .collect()
}

/// Waits for what was told to stop. Whether all of it is gone.
async fn stopped(ending: &mut Vec<JoinHandle<bool>>) -> bool {
    let all = futures::future::join_all(ending.drain(..));
    let all = tokio::time::timeout(ENDS, all).await;
    all.is_ok_and(|all| all.into_iter().all(|gone| gone.unwrap_or(false)))
}

/// The turns after this have `effort`, or what Core makes of it. A running one goes on with its own.
async fn set_effort(thread: &Arc<CodexThread>, effort: &str) -> anyhow::Result<String> {
    let wanted = effort.parse::<ReasoningEffort>();
    let wanted = wanted.map_err(|err| anyhow::anyhow!("{err}"))?;
    let settings = ThreadSettingsOverrides {
        effort: Some(Some(wanted)),
        ..ThreadSettingsOverrides::default()
    };
    thread.update_thread_settings(settings).await?;
    let now = thread.config_snapshot().await.reasoning_effort;
    Ok(now.map_or_else(|| effort.to_string(), |now| now.to_string()))
}

fn parts_of(own: ContextParts) -> Parts {
    let ContextParts {
        instructions,
        tools,
        mcp_tools: mcp,
        messages,
        results,
    } = own;
    Parts {
        instructions,
        tools,
        mcp,
        messages,
        results,
    }
}

/// Does what the bridge says is to be done, in order.
async fn perform(
    bridge: &mut Bridge,
    thread: &Arc<CodexThread>,
    ui: &Shown,
    chosen: &Chosen,
    (mode, folder): (&ReadOnly, &Path),
    ending: &mut Vec<JoinHandle<bool>>,
) -> anyhow::Result<()> {
    while let Some(step) = bridge.steps.pop_front() {
        match step {
            Step::Show(event) => {
                let counts = match &event {
                    Event::Usage(_) => true,
                    Event::Error { cause, .. } => *cause == Cause::Full,
                    _ => false,
                };
                if counts && let Some(parts) = thread.context_parts().await {
                    ui.send(Event::Parts(parts_of(parts)));
                }
                ui.send(event);
            }
            Step::Say(text) => {
                // Until it is gone, a read-only turn could still act through what was told to stop.
                if mode.is_on() && !bridge.running() && !stopped(ending).await {
                    let why = "a command that was told to stop still runs";
                    bridge.said(text, Err(why.into()));
                    continue;
                }
                let input = TurnInputRequest::user_input(vec![UserInput::Text {
                    text: text.clone(),
                    text_elements: vec![],
                }]);
                let outcome = thread.start_or_steer_turn(input).await;
                bridge.said(text, outcome.map_err(|err| format!("{err:#}")));
            }
            Step::Interrupt => {
                thread.submit(Op::Interrupt).await?;
            }
            Step::Compact => {
                let turn = thread.submit(Op::Compact).await?;
                bridge.compacts(turn);
            }
            Step::Command {
                id,
                turn_id,
                decision,
            } => {
                let turn_id = Some(turn_id);
                let op = Op::ExecApproval {
                    id,
                    turn_id,
                    decision,
                };
                thread.submit(op).await?;
            }
            Step::Patch { id, decision } => {
                thread.submit(Op::PatchApproval { id, decision }).await?;
            }
            Step::Call {
                asked,
                allow,
                lasting,
                why,
            } => {
                let answer = crate::mcp::answer(&asked, allow, lasting, why.as_deref());
                thread.submit(answer).await?;
            }
            Step::Permissions { request, allow } => {
                // Without a reply the request no longer waits.
                if let Some(reply) = thread.permissions_reply(&request).await {
                    let permissions = if allow {
                        request.permissions
                    } else {
                        Default::default()
                    };
                    reply
                        .send(RequestPermissionsResponse {
                            permissions,
                            scope: PermissionGrantScope::Turn,
                            strict_auto_review: false,
                        })
                        .await?;
                }
            }
            Step::Stop(process) => {
                // It gets a moment to clean up, and only what has to come after it waits for that.
                let thread = Arc::clone(thread);
                // Only a read-only session asks what became of each.
                if !mode.is_on() {
                    ending.retain(|stop| !stop.is_finished());
                }
                ending.push(tokio::spawn(async move {
                    thread.terminate_background_terminal(process).await;
                    !still_run(&thread).await.contains(&process)
                }));
            }
            Step::Effort(effort) => ui.send(match set_effort(thread, &effort).await {
                Ok(now) => {
                    chosen.keep(&now).await;
                    Event::Effort(now)
                }
                Err(err) => {
                    // The interface shows what it asked for until it is told.
                    ui.send(Event::Warning(format!(
                        "could not change the effort: {err:#}"
                    )));
                    let now = thread.config_snapshot().await.reasoning_effort;
                    Event::Effort(now.map(|now| now.to_string()).unwrap_or_default())
                }
            }),
            Step::ReadOnly(on) => {
                // A turn keeps the permissions it began with, so one that runs would go on
                // writing under a sign that says it cannot.
                let changed = match bridge.running() {
                    true => Err(anyhow::anyhow!("a turn is running; stop it first")),
                    false => mode.set(thread, on).await,
                };
                let on = on && changed.is_ok();
                if let Err(err) = changed {
                    let stays = if mode.is_on() { "on" } else { "off" };
                    ui.send(Event::Warning(format!(
                        "read-only is still {stays}: {err:#}"
                    )));
                }
                let mut may = permissions(thread, mode, folder).await;
                if on {
                    // What ends by itself in a moment is not worth a question.
                    stopped(ending).await;
                    may.wider = bridge.named_calls(wider(thread).await);
                }
                // The interface shows what it asked for until it is told.
                ui.send(Event::Permissions(may));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn what_was_told_to_stop_is_waited_for_but_not_without_end() {
        let gone = |is: bool| tokio::spawn(async move { is });
        let slow = || {
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                true
            })
        };
        let begun = tokio::time::Instant::now();
        assert!(stopped(&mut vec![]).await);
        assert!(stopped(&mut vec![gone(true), slow()]).await);
        assert_eq!(begun.elapsed(), Duration::from_secs(2));
        // One that could not be stopped, and one that nobody says anything of. Each is told once.
        let mut ending = vec![gone(false), gone(true)];
        assert!(!stopped(&mut ending).await);
        assert!(stopped(&mut ending).await);
        let begun = tokio::time::Instant::now();
        assert!(!stopped(&mut vec![tokio::spawn(std::future::pending())]).await);
        assert_eq!(begun.elapsed(), ENDS);
    }

    #[test]
    fn the_efforts_offered_are_the_models_and_the_profiles() {
        let all = codex_models_manager::bundled_models_response().expect("the catalog");
        let of = |slug: &str| {
            let model = all.models.iter().find(|model| model.slug == slug);
            model.expect(slug).supported_reasoning_levels.clone()
        };
        let names = |levels, own: Option<ReasoningEffort>| -> Vec<String> {
            let offered = offered(levels, own.as_ref()).into_iter();
            offered.map(|(effort, _)| effort).collect()
        };
        assert_eq!(
            names(of("deepseek-flash"), None),
            ["none", "low", "high", "max"]
        );
        let agents = ReasoningEffortPreset {
            effort: ReasoningEffort::Ultra,
            description: String::new(),
        };
        let mut levels = of("deepseek-flash");
        levels.push(agents);
        assert!(!names(levels, None).contains(&"ultra".to_string()));
        // What the profile says can be chosen again, also where the catalog leaves it out.
        let own = names(of("deepseek-flash"), Some(ReasoningEffort::Medium));
        assert_eq!(own, ["medium", "none", "low", "high", "max"]);
        let claude = plan_efforts().into_iter().map(|(effort, _)| effort);
        assert_eq!(claude.collect::<Vec<_>>(), ["low", "medium", "high"]);
        // An unknown model has levels only where the profile says that its server takes one.
        assert!(names(vec![], None).is_empty());
        let own = names(vec![], Some(ReasoningEffort::High));
        assert_eq!(own, ["low", "medium", "high"]);
    }

    #[test]
    fn the_inherited_settings_say_when_and_how_to_alert() -> anyhow::Result<()> {
        let of = |settings: serde_json::Value| -> anyhow::Result<Alerts> {
            Ok(alerts(&serde_json::from_value(settings)?))
        };
        let on = Alerts {
            asked: true,
            ended: true,
            ..Alerts::default()
        };
        let kinds = |kinds: &[&str]| json!({ "notifications": kinds });
        for (settings, expected) in [
            (json!({}), on),
            (json!({"notifications": true}), on),
            (
                json!({"notifications": false}),
                Alerts { silent: true, ..on },
            ),
            (kinds(&[]), Alerts::default()),
            (
                kinds(&["approval-requested"]),
                Alerts { ended: false, ..on },
            ),
            (
                kinds(&["agent-turn-complete", "other"]),
                Alerts { asked: false, ..on },
            ),
            (
                json!({"notification_condition": "always"}),
                Alerts { always: true, ..on },
            ),
            (json!({"notification_condition": "unfocused"}), on),
            (json!({"notification_method": "auto"}), on),
        ] {
            assert_eq!(of(settings.clone())?, expected, "{settings}");
        }
        for (method, way) in [
            ("osc9", Way::Osc9),
            ("osc777", Way::Osc777),
            ("bel", Way::Bell),
        ] {
            let settings = json!({"notification_method": method});
            assert_eq!(of(settings)?.way, Some(way), "{method}");
        }
        Ok(())
    }
}
