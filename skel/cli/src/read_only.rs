//! Read-only mode: `--read-only`, and shift+tab or `/read-only` in the terminal interface.
//!
//! While it is on, commands have nowhere to write and no network, nothing is asked and so
//! nothing can be approved, no rule lets a command out of its sandbox, and the model has neither
//! `apply_patch`, a tool of an MCP server nor a way to ask for more. A model that was only asked
//! to look can then change nothing, whatever it tries.
//!
//! A session that begins in the mode does not offer these tools. In any other they stay when it is
//! turned on, since they stand at the start of every request: without them the provider would read
//! the whole conversation anew. Core refuses each call instead, by the list of the tools that only
//! read, and the model is told once.
//!
//! The profile still says what the session may do at the most, and that is what the session's
//! record holds. So a session resumes with or without the mode, and turning it off gives back
//! what the profile allows and no more.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use anyhow::Context;
use codex_core_api::AskForApproval;
use codex_core_api::CodexThread;
use codex_core_api::Config;
use codex_core_api::Feature;
use codex_core_api::ThreadSettingsOverrides;
use codex_extension_api::ContextContributor;
use codex_extension_api::ExtensionFuture;
use codex_extension_api::PreviousWorldStateSection;
use codex_extension_api::RenderedWorldStateFragment;
use codex_extension_api::WorldStateContributionInput;
use codex_extension_api::WorldStateSectionContribution;
use codex_extension_api::input_text;
use codex_protocol::models::PermissionProfile;
use serde_json::Value;

use crate::mcp::Offered;

/// The mode of one session, and what its profile allows without it.
#[derive(Clone, Debug)]
pub(crate) struct ReadOnly {
    on: Arc<AtomicBool>,
    /// The session began in the mode, and it was not turned off since.
    begun: Arc<AtomicBool>,
    profile: PermissionProfile,
    approvals: AskForApproval,
}

/// What a request says of the tools that the mode takes away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tools {
    /// The mode is off. They are there.
    Whole,
    /// The session began in it. None of them is.
    Short,
    /// It was turned on. They are there, and a call of one is refused.
    Refused,
}

/// `own` with nothing to write and no network. What it keeps commands from reading stays so.
fn narrowed(own: &PermissionProfile) -> anyhow::Result<PermissionProfile> {
    own.intersect_with_read_only()
        .context("read-only needs Skel's own sandbox, but this profile relies on an external one")
}

impl ReadOnly {
    /// The mode for a session with these settings, off. `config` is as the profile says.
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            on: Arc::default(),
            begun: Arc::default(),
            profile: config.permissions.permission_profile().clone(),
            approvals: *config.permissions.approval_policy.get(),
        }
    }

    /// What the profile lets commands do, which the session has again once the mode is off.
    #[cfg(test)]
    pub(crate) fn profile(&self) -> &PermissionProfile {
        &self.profile
    }

    pub(crate) fn is_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }

    /// For a request, which offers the tools by this, and for a call that is about to start.
    pub(crate) fn tools(&self) -> Tools {
        match (self.is_on(), self.begun.load(Ordering::SeqCst)) {
            (false, _) => Tools::Whole,
            (true, true) => Tools::Short,
            (true, false) => Tools::Refused,
        }
    }

    /// When the profile asks. The tools are offered by this also while the mode is on.
    pub(crate) fn approvals(&self) -> AskForApproval {
        self.approvals
    }

    /// What commands may do while the mode is on.
    pub(crate) fn permissions(&self) -> anyhow::Result<PermissionProfile> {
        narrowed(&self.profile)
    }

    /// Begins the session in the mode: `config` is what its thread starts with.
    pub(crate) fn begin(&self, config: &mut Config) -> anyhow::Result<()> {
        let narrowed = self.permissions()?;
        let permissions = &mut config.permissions;
        permissions.set_permission_profile(narrowed).context(
            "--read-only: your organization's policy does not allow a read-only sandbox",
        )?;
        permissions
            .approval_policy
            .set(AskForApproval::Never)
            .context(
                "--read-only: your organization's policy requires approvals to be asked for",
            )?;
        self.begun.store(true, Ordering::SeqCst);
        self.mark(true);
        Ok(())
    }

    /// Turns the mode on or off for the turns after this one. A turn that runs keeps what it has,
    /// so the interface changes the mode only between turns.
    pub(crate) async fn set(&self, thread: &CodexThread, on: bool) -> anyhow::Result<()> {
        let (profile, approvals) = match on {
            true => (self.permissions()?, AskForApproval::Never),
            false => (self.profile.clone(), self.approvals),
        };
        let was = self.is_on();
        // Whatever is stricter comes first, so that no moment allows more than was asked for.
        if on {
            self.mark(true);
        }
        let settings = ThreadSettingsOverrides {
            permission_profile: Some(profile),
            approval_policy: Some(approvals),
            ..ThreadSettingsOverrides::default()
        };
        if let Err(err) = thread.update_thread_settings(settings).await {
            self.mark(was);
            return Err(err.into());
        }
        self.mark(on);
        Ok(())
    }

    /// The mode without its hold on commands, which counts for the whole process.
    #[cfg(test)]
    pub(crate) fn pretend(&self, tools: Tools) {
        self.begun.store(tools == Tools::Short, Ordering::SeqCst);
        self.on.store(tools != Tools::Whole, Ordering::SeqCst);
    }

    fn mark(&self, on: bool) {
        // First, as a request can offer every tool from here on, and so their calls are refused.
        if !on {
            self.begun.store(false, Ordering::SeqCst);
        }
        self.on.store(on, Ordering::SeqCst);
        codex_sandboxing::confine(on);
    }
}

/// What the model reads in the place of a result, after the name of the tool.
pub(crate) const REFUSAL: &str = "not run, because read-only mode is on. Nothing can be changed \
     until the user turns it off. Leave this call out";

/// The name of Core's record of what the model was told, which it compares when the session goes on.
const SECTION: &str = "skel_read_only";
const OPEN: &str = "<read_only_mode>";
const CLOSE: &str = "</read_only_mode>";
const OFF: &str = "Read-only mode is off. The tools that it refused can be used again, within your \
     current permissions.";

/// Tells the model that tools which it was offered are refused, and when that is over.
pub(crate) struct Notice {
    mode: ReadOnly,
    /// The session offers `request_permissions`.
    asks: bool,
    servers: Arc<Offered>,
}

impl Notice {
    pub(crate) fn new(mode: ReadOnly, config: &Config, servers: Arc<Offered>) -> Self {
        let asks = config.features.enabled(Feature::RequestPermissionsTool);
        Self {
            mode,
            asks,
            servers,
        }
    }

    fn on(&self) -> String {
        let mut refused = vec!["`apply_patch`"];
        if self.asks {
            refused.push("`request_permissions`");
        }
        if self.servers.any() {
            refused.push("every tool whose name begins with `mcp__`");
        }
        let refused = match refused.split_last() {
            Some((last, [])) => format!("{last} is"),
            Some((last, others)) => format!("{} and {last} are", others.join(", ")),
            None => unreachable!("one is always refused"),
        };
        format!(
            "Read-only mode is on: the user wants nothing to be changed for now. {refused} still \
             listed, but every call is refused. Commands have nowhere to write and no network, and \
             nothing can be approved. So look, explain and plan, and do not try to make a change \
             in another way. If something has to be changed, say what. You will be told when the \
             mode is off."
        )
    }

    /// `earlier` is what was on record last. `None` where there is nothing to tell.
    fn section(&self, earlier: Option<&Value>) -> Option<WorldStateSectionContribution> {
        let tools = self.mode.tools();
        let (refuses, is_on) = (tools == Tools::Refused, tools != Tools::Whole);
        if !refuses && earlier.is_none() {
            return None;
        }
        let on = self.on();
        let section = WorldStateSectionContribution::new(SECTION, move |before| {
            // No longer so once older context was replaced, and the words with it.
            let told = matches!(before, PreviousWorldStateSection::Known(Value::Bool(true)));
            let says = match (refuses, told) {
                (true, false) => Some(on.as_str()),
                (false, true) if !is_on => Some(OFF),
                _ => None,
            };
            let says = says.map(|text| {
                let text = input_text(format!("\n{text}\n"));
                RenderedWorldStateFragment::new("developer", (OPEN, CLOSE), text)
            });
            // A session that is resumed in the mode offers no such tool. What it was told of the mode
            // still holds, until it is over.
            let holds = refuses || told && is_on;
            let record = if holds {
                Value::Bool(true)
            } else {
                Value::Null
            };
            (Some(record), says)
        });
        let is_told = |role: &str, text: &str| role == "developer" && text.starts_with(OPEN);
        Some(section.with_retained_fragment_matcher(is_told))
    }
}

impl ContextContributor for Notice {
    fn contribute_world_state<'a>(
        &'a self,
        input: WorldStateContributionInput<'a>,
    ) -> ExtensionFuture<'a, Vec<WorldStateSectionContribution>> {
        let earlier = input.previous_world_state.and_then(|all| all.get(SECTION));
        let section = self.section(earlier);
        Box::pin(std::future::ready(section.into_iter().collect()))
    }
}

#[cfg(test)]
#[path = "read_only_tests.rs"]
mod tests;
