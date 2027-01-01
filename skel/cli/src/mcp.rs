//! The MCP servers of a session: those that the person approved as extensions, each with the tools
//! that its `extension.toml` names. A session has no others, whatever a settings file says.
//!
//! Core calls the tools, each call after a question. [`serve`] is the process that starts a server.
//! What a person reads of servers and calls is worded here. A server's own words are in some of it,
//! so all of that is on one row and has nothing hidden in it.

#[cfg(unix)]
pub(crate) mod serve;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use anyhow::Context as _;
use codex_config::McpServerConfig;
use codex_core::ConfigRefreshOutcome;
use codex_core_api::AskForApproval;
use codex_core_api::CodexThread;
use codex_core_api::Config;
use codex_core_api::EventMsg;
use codex_core_api::Op;
use codex_mcp::plain_tool_name;
use codex_mcp::unseen;
use codex_protocol::approvals::ElicitationAction;
use codex_protocol::approvals::ElicitationRequest;
use codex_protocol::approvals::ElicitationRequestEvent;
use codex_protocol::mcp::RequestId;
use codex_protocol::mcp_approval_meta as approval;
use codex_protocol::protocol::McpStartupStatus;
use codex_protocol::protocol::McpStartupUpdateEvent;
use codex_tools::ToolName;
use serde_json::Value;
use serde_json::json;
use skel_events::Event;
use skel_events::one_row;

use crate::extensions::Approved;
use crate::extensions::Extensions;
use crate::extensions::Found;
use crate::extensions::Kind;
use crate::extensions::Right;
use crate::extensions::for_later;
use crate::extensions::not_loaded;

/// What Core puts before the ID of a call to name the question about it.
pub(crate) const QUESTION: &str = "mcp_tool_call_approval_";
const REFUSED: &str = "your organization's policy does not allow these MCP servers";
/// The tools that a server also has and that are told by their names. The rest is only counted.
const MOST_NAMES: usize = 20;

/// What a session is, as far as its servers go.
#[derive(Clone, Copy, Debug)]
pub(crate) struct About {
    /// Somebody is there who can be asked.
    pub(crate) attended: bool,
    /// It begins read-only.
    pub(crate) read_only: bool,
    /// Its calls are on record.
    pub(crate) recorded: bool,
    /// Its commands and files are on another machine.
    pub(crate) away: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Server {
    /// The tools that the model is offered, by the server's names for them.
    tools: BTreeSet<String>,
    /// Those that nobody can be asked about in this session.
    kept: BTreeSet<String>,
    unsandboxed: bool,
}

impl Server {
    /// Whether `tool` is `NAME/TOOL` for one of its own.
    fn has(&self, name: &str, tool: &str) -> bool {
        let own = tool
            .strip_prefix(name)
            .and_then(|own| own.strip_prefix('/'));
        own.is_some_and(|own| self.tools.contains(own))
    }
}

/// What the model calls the tools of a session's servers by. No other one of a server is offered. From
/// the first request on it stays as it is, as the start of each request does.
#[derive(Default)]
pub(crate) struct Offered(Mutex<Names>);

#[derive(Debug, Default)]
struct Names {
    tools: BTreeSet<String>,
    /// There was a request.
    begun: bool,
}

impl Offered {
    fn lock(&self) -> MutexGuard<'_, Names> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For a request of the model.
    pub(crate) fn begin(&self) -> Vec<ToolName> {
        let mut own = self.lock();
        own.begun = true;
        own.tools.iter().map(ToolName::plain).collect()
    }

    pub(crate) fn any(&self) -> bool {
        !self.lock().tools.is_empty()
    }

    /// Adds `tool`. Says whether no other one has its name.
    pub(crate) fn add(&self, server: &str, tool: &str) -> bool {
        self.lock().tools.insert(plain_tool_name(server, tool))
    }
}

/// The interface's model tells its states apart by this, on many threads at once. A mutex would say
/// now and then that it is locked.
impl fmt::Debug for Offered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.lock().fmt(f)
    }
}

/// The servers of one session.
#[derive(Clone, Debug, Default)]
pub(crate) struct Servers {
    own: BTreeMap<String, Server>,
    pub(crate) offered: Arc<Offered>,
    /// What the person is told as the session begins.
    pub(crate) notes: Vec<String>,
    /// The names of those that wait for a yes, which an interface asks about.
    pub(crate) waiting: Vec<String>,
    /// What one of these starts with, as the session began, and the tools that are called unasked.
    begun: Option<Arc<(Config, Option<BTreeSet<String>>)>>,
    starting: BTreeSet<String>,
    turn: bool,
}

/// Whether a session with these settings asks before a call.
fn asks(config: &Config) -> bool {
    match config.permissions.approval_policy.get() {
        AskForApproval::OnRequest | AskForApproval::UnlessTrusted => true,
        AskForApproval::Granular(own) => {
            own.allows_rules_approval() && own.allows_mcp_elicitations()
        }
        AskForApproval::Never => false,
    }
}

impl Servers {
    /// Puts the approved servers into `config`, which has none before, and says what is left out.
    /// Where there is none to load, `config` stays as it is.
    pub(crate) fn load(config: &mut Config, about: About) -> anyhow::Result<Self> {
        let found = found(config);
        let mut own = Self::default();
        for waiting in &found.waiting {
            let name = &waiting.name;
            let next = match waiting.asks {
                true => format!(". To review and approve it: skel extensions approve mcp/{name}"),
                false => String::new(),
            };
            own.stays_out(name, &format!("{}{next}", waiting.why));
            // Only an interface asks, and never in a run that nobody attends.
            let asks = waiting.asks && about.attended;
            own.waiting.extend(asks.then(|| name.clone()));
        }
        let approved = found.approved;
        if approved.is_empty() && own.waiting.is_empty() {
            return Ok(own);
        }
        let none = [
            (!about.recorded, "it keeps no record of their calls"),
            (about.read_only, "it started read-only"),
            (about.away, "its commands and files are on another machine"),
        ];
        if let Some((_, why)) = none.iter().find(|(is, _)| *is) {
            own.waiting.clear();
            if !approved.is_empty() {
                let note = format!("this session has no MCP servers, because {why}");
                own.notes.push(note);
            }
            return Ok(own);
        }
        // Where nobody is asked, only what the person's own settings name can be called.
        let named = match about.attended && asks(config) {
            true => None,
            false => Some(crate::config::mcp_unattended(config)?),
        };
        if !own.waiting.is_empty() {
            own.begun = Some(Arc::new((config.clone(), named.clone())));
        }
        let (mut servers, mut unasked) = (HashMap::new(), vec![]);
        for server in &approved {
            let name = server.name();
            match own.add(server, config, named.as_ref()) {
                Ok(Some(settings)) => drop(servers.insert(name.to_string(), settings)),
                Ok(None) => unasked.push(name),
                Err(err) => own.stays_out(name, &format!("{err:#}")),
            }
        }
        if !unasked.is_empty() {
            own.notes.push(nobody_asks(&unasked));
        }
        // One that no server has is mostly a slip.
        let has = |tool: &&String| own.own.iter().any(|(name, own)| own.has(name, tool));
        let slips: Vec<_> = named.iter().flatten().filter(|tool| !has(tool)).collect();
        for tool in slips {
            let tool = row(tool);
            own.notes.push(format!(
                "`mcp_unattended` names {tool}, but no server that starts here has it in its \
                 extension.toml"
            ));
        }
        config.mcp_servers.set(servers).context(REFUSED)?;
        Ok(own)
    }

    fn stays_out(&mut self, name: &str, why: &str) {
        self.notes
            .push(format!("MCP server {name} was not started: {why}"));
    }

    /// The settings that start `server`. `None` if nobody is asked and no setting names a tool of it.
    fn add(
        &mut self,
        server: &Approved,
        config: &Config,
        named: Option<&BTreeSet<String>>,
    ) -> anyhow::Result<Option<McpServerConfig>> {
        let name = server.name();
        let (mut own, mut variables, mut runs) = (Server::default(), vec![], false);
        for right in server.rights() {
            match right {
                Right::Run(_) => runs = true,
                Right::Unsandboxed => own.unsandboxed = true,
                Right::Variable(variable) => variables.push(variable.as_str()),
                Right::Tool(tool) => drop(own.tools.insert(tool.clone())),
                // `serve` sees to the first two. The other is a panel's.
                Right::Network | Right::Site(_) | Right::Session => {}
            }
        }
        if !runs {
            anyhow::bail!("its extension.toml has no \"run PROGRAM\" line");
        }
        if let Some(named) = named {
            let may = |tool: &String| named.contains(&format!("{name}/{tool}"));
            own.kept = own.tools.extract_if(.., |tool| !may(tool)).collect();
            if own.tools.is_empty() {
                return Ok(None);
            }
        }
        // Two tools with one name would be one to the model, and to who is asked.
        let twice = own
            .tools
            .extract_if(.., |tool| !self.offered.add(name, tool));
        for tool in twice.collect::<Vec<_>>() {
            self.notes.push(format!(
                "the tool {tool} of the MCP server {name} is left out: another tool has the same name"
            ));
        }
        for variable in &variables {
            if std::env::var_os(variable).is_none() {
                self.notes.push(format!(
                    "MCP server {name} starts without {variable}, which is not set"
                ));
            }
        }
        let settings = settings(server, &own, &variables, config, named.is_some())?;
        self.own.insert(name.to_string(), own);
        Ok(Some(settings))
    }

    /// Takes a server that the person approved just now. Returns the settings that start it, unless it
    /// is for later, and what there is to tell them.
    pub(crate) fn take(&mut self, server: &Approved) -> (Option<McpServerConfig>, Vec<Event>) {
        // In a turn it could miss the first request, and come with a later one.
        let late = self.turn || self.offered.lock().begun;
        let begun = self.begun.clone().filter(|_| !late);
        let Some((config, named)) = begun.as_deref() else {
            return (None, vec![for_later(server)]);
        };
        let name = server.name();
        let (settings, told) = match self.add(server, config, named.as_ref()) {
            Ok(Some(settings)) => {
                let text = format!("MCP server {name} is starting");
                (Some(settings), Event::Note(text))
            }
            Ok(None) => (None, Event::Note(nobody_asks(&[name]))),
            Err(why) => (None, Event::Warning(not_loaded(Kind::Mcp, name, &why))),
        };
        let notes = std::mem::take(&mut self.notes).into_iter();
        let told = std::iter::once(told).chain(notes.map(Event::Note));
        (settings, told.collect())
    }

    /// What there is to say of `msg`: that a server is waited for, is ready or failed, and which of
    /// its tools are not offered.
    pub(crate) fn told(&mut self, msg: &EventMsg) -> Vec<Event> {
        let waits = |servers: Vec<&String>| {
            let servers: Vec<_> = servers.into_iter().map(|own| row(own)).collect();
            let named = match servers.len() {
                1 => "the MCP server",
                _ => "the MCP servers",
            };
            Event::Note(format!("Waiting for {named} {}", servers.join(", ")))
        };
        match msg {
            EventMsg::TurnStarted(_) => {
                self.turn = true;
                match self.starting.is_empty() {
                    true => vec![],
                    false => vec![waits(self.starting.iter().collect())],
                }
            }
            EventMsg::TurnComplete(_) | EventMsg::TurnAborted(_) => {
                self.turn = false;
                vec![]
            }
            EventMsg::McpStartupUpdate(update) => match update.status {
                McpStartupStatus::Starting => {
                    self.starting.insert(update.server.clone());
                    match self.turn {
                        true => vec![waits(vec![&update.server])],
                        false => vec![],
                    }
                }
                _ => {
                    self.starting.remove(&update.server);
                    self.started(update)
                }
            },
            _ => vec![],
        }
    }

    fn started(&self, update: &McpStartupUpdateEvent) -> Vec<Event> {
        let server = row(&update.server);
        let version = match (&update.status, &update.protocol_version) {
            (McpStartupStatus::Ready, Some(version)) => row(version),
            (McpStartupStatus::Failed { error, .. }, _) => {
                let text = format!("MCP server {server} did not start: {}", row(error));
                return vec![Event::Warning(text)];
            }
            // One that is ready without a version was told of before.
            _ => return vec![],
        };
        let none = Server::default();
        let own = self.own.get(&update.server).unwrap_or(&none);
        let has: BTreeSet<_> = update.tools.iter().map(String::as_str).collect();
        let named: BTreeSet<_> = own.tools.iter().map(String::as_str).collect();
        let kept: BTreeSet<_> = own.kept.iter().map(String::as_str).collect();
        let ready: Vec<_> = named.intersection(&has).copied().collect();
        let mut text = format!("MCP server {server} is ready and speaks MCP {version}");
        text += &match ready.is_empty() {
            true => ". The model may use none of its tools".to_string(),
            false => format!(". The model may use {}", listed(&ready)),
        };
        let also = has.difference(&named).copied();
        let (unasked, unnamed): (Vec<_>, Vec<_>) = also.partition(|tool| kept.contains(tool));
        if !unasked.is_empty() {
            text += &format!(
                ". It cannot use {}, as nobody can be asked here",
                listed(&unasked)
            );
        }
        if !unnamed.is_empty() {
            text += &format!(". Its extension.toml does not list {}", listed(&unnamed));
        }
        let mut told = vec![Event::Note(text)];
        let missing: Vec<_> = named.difference(&has).copied().collect();
        if !missing.is_empty() {
            told.push(Event::Warning(format!(
                "MCP server {server} has no tool {}, which its extension.toml lists",
                listed(&missing)
            )));
        }
        told
    }

    /// The question whether the model may call a tool. `None` for any other, which only a server
    /// could have.
    pub(crate) fn question(&self, asked: &ElicitationRequestEvent) -> Option<Question> {
        // Core's own have a turn. Whatever a server says of itself, it cannot give its own one.
        asked.turn_id.as_ref()?;
        let ElicitationRequest::Form {
            meta: Some(meta), ..
        } = &asked.request
        else {
            return None;
        };
        if meta[approval::APPROVAL_KIND_KEY] != approval::APPROVAL_KIND_MCP_TOOL_CALL {
            return None;
        }
        let server = row(&asked.server_name);
        let tool = row(meta[approval::TOOL_NAME_KEY].as_str()?);
        let arguments = match &meta[approval::TOOL_PARAMS_KEY] {
            Value::Null => json!({}),
            own => own.clone(),
        };
        let own = self.own.get(&asked.server_name);
        let bare = own.is_none_or(|own| own.unsandboxed);
        let facts = bare.then(|| ("runs".to_string(), "outside the sandbox".to_string()));
        let RequestId::String(id) = &asked.id else {
            return None;
        };
        Some(Question {
            call_id: id.strip_prefix(QUESTION)?.to_string(),
            title: format!("Use {tool} from the MCP server {server}?"),
            arguments: unseen::written_out(&format!("{arguments:#}")).into_owned(),
            facts: facts.into_iter().collect(),
            // Core keeps it for this tool as long as the tool says the same of itself.
            lasting: (meta[approval::PERSIST_KEY] == approval::PERSIST_SESSION)
                .then(|| format!("any use of {tool} from {server}")),
        })
    }
}

/// The servers there are, for a session with these settings.
#[cfg(unix)]
fn found(config: &Config) -> Found {
    let commands = config.permissions.effective_permission_profile();
    let search = || serve::search(&commands, &config.cwd);
    Extensions::of(&config.codex_home).look_for_servers(search)
}

#[cfg(not(unix))]
fn found(config: &Config) -> Found {
    Extensions::of(&config.codex_home).look_for(Kind::Mcp)
}

fn nobody_asks(servers: &[&str]) -> String {
    format!(
        "these MCP servers were not started, because nobody can be asked about their calls here and \
         `mcp_unattended` under [skel] names none of their tools: {}",
        servers.join(", ")
    )
}

/// Starts a server in a session that runs, beside those that it has.
pub(crate) async fn start(
    thread: &CodexThread,
    name: &str,
    settings: McpServerConfig,
) -> anyhow::Result<()> {
    loop {
        let now = thread.config().await;
        let mut next = Config::clone(&now);
        let mut servers = next.mcp_servers.get().clone();
        servers.insert(name.to_string(), settings.clone());
        next.mcp_servers.set(servers).context(REFUSED)?;
        match thread.refresh_mcp_config(now, next).await {
            ConfigRefreshOutcome::Published => return Ok(()),
            // Something else of the session's settings changed meanwhile.
            ConfigRefreshOutcome::Stale => {}
            ConfigRefreshOutcome::Rejected => {
                anyhow::bail!("the settings of this session do not allow it")
            }
        }
    }
}

/// What a person is asked before a call, all of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Question {
    pub(crate) call_id: String,
    pub(crate) title: String,
    /// As JSON, on more than one row.
    pub(crate) arguments: String,
    pub(crate) facts: Vec<(String, String)>,
    /// What a yes can hold for until the session ends.
    pub(crate) lasting: Option<String>,
}

impl Question {
    /// The same for the plain prompt.
    pub(crate) fn details(&self) -> String {
        let facts = self.facts.iter();
        let facts = facts.map(|(name, value)| format!("\n{name}: {value}"));
        let facts: String = facts.collect();
        format!("{}\n{}{facts}", self.title, self.arguments)
    }
}

/// The answer to `asked`: whether the call is made, whether that holds until the session ends, and
/// what the model reads beside a no.
pub(crate) fn answer(
    asked: &ElicitationRequestEvent,
    allow: bool,
    lasting: bool,
    why: Option<&str>,
) -> Op {
    let meta = match (allow, lasting) {
        (true, true) => Some(json!({ approval::PERSIST_KEY: approval::PERSIST_SESSION })),
        (true, false) => None,
        (false, _) => why.map(|why| json!({ "reason": why })),
    };
    Op::ResolveElicitation {
        server_name: asked.server_name.clone(),
        request_id: asked.id.clone(),
        decision: match allow {
            true => ElicitationAction::Accept,
            false => ElicitationAction::Decline,
        },
        content: None,
        meta,
    }
}

/// The words of a server or of a call on one row, with a number for whatever does not show. An
/// interface leaves the joiners as they are, which can hold words.
pub(crate) fn row(text: &str) -> String {
    one_row(&unseen::written_out(text))
}

/// Some names in a row, and how many more there are.
fn listed(names: &[&str]) -> String {
    let shown: Vec<_> = names.iter().take(MOST_NAMES).map(|own| row(own)).collect();
    match names.len().saturating_sub(MOST_NAMES) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// The settings that have Core start `server`, through [`serve`].
#[cfg(unix)]
fn settings(
    server: &Approved,
    own: &Server,
    variables: &[&str],
    config: &Config,
    unasked: bool,
) -> anyhow::Result<McpServerConfig> {
    let launch = serve::Launch {
        name: server.name().to_string(),
        digest: server.digest().to_string(),
        commands: config.permissions.effective_permission_profile(),
        cwd: config.cwd.clone(),
        legacy_landlock: config.features.use_legacy_landlock(),
    };
    let text = |path: Option<&std::ffi::OsStr>| {
        let path = path.and_then(std::ffi::OsStr::to_str);
        path.map(str::to_string)
    };
    // On Linux that is the file that this process runs, also if another one took its place on the disk
    // since: an update, or a command of a session that works on Skel itself.
    let skel = config.codex_self_exe.as_ref();
    let mut environment = json!({ "SKEL_HOME": text(Some(config.codex_home.as_os_str())) });
    // As the person's shell has it, without this process's helpers.
    if let Some(path) = text(crate::detach::path().as_deref()) {
        environment["PATH"] = path.into();
    }
    let modes = own.tools.iter().filter(|_| unasked);
    // The person's own settings said yes to these.
    let modes = modes.map(|tool| (tool.clone(), json!({ "approval_mode": "approve" })));
    let settings = json!({
        "command": text(skel.map(|own| own.as_os_str())).context("could not find Skel's own file")?,
        "args": [serve::WORD, serde_json::to_string(&launch).context("could not describe its sandbox")?],
        "env": environment,
        "env_vars": variables,
        "cwd": text(Some(config.codex_home.as_os_str())),
        "enabled_tools": own.tools,
        "tools": modes.collect::<serde_json::Map<_, _>>(),
    });
    Ok(serde_json::from_value(settings)?)
}

/// Nobody can approve a server on such a system.
#[cfg(not(unix))]
fn settings(
    _server: &Approved,
    _own: &Server,
    _variables: &[&str],
    _config: &Config,
    _unasked: bool,
) -> anyhow::Result<McpServerConfig> {
    anyhow::bail!("MCP servers are not supported on this system")
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
