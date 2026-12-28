//! Read-only mode: `--read-only`, and shift+tab or `/read-only` in the terminal interface.
//!
//! While it is on, commands have nowhere to write and no network, nothing is asked and so
//! nothing can be approved, no rule lets a command out of its sandbox, and the model is offered
//! neither `apply_patch` nor a way to ask for more. A model that was only asked to look can then
//! change nothing, whatever it tries.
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
use codex_core_api::ThreadSettingsOverrides;
use codex_protocol::models::PermissionProfile;

/// The mode of one session, and what its profile allows without it.
#[derive(Clone, Debug)]
pub(crate) struct ReadOnly {
    on: Arc<AtomicBool>,
    profile: PermissionProfile,
    approvals: AskForApproval,
}

/// `own` with nothing to write and no network. What it keeps commands from reading stays so.
fn narrowed(own: &PermissionProfile) -> anyhow::Result<PermissionProfile> {
    own.intersect_with_read_only().context(
        "read-only needs a sandbox that Skel makes itself, and this profile leaves it to another program",
    )
}

impl ReadOnly {
    /// The mode for a session with these settings, off. `config` is as the profile says.
    pub(crate) fn of(config: &Config) -> Self {
        Self {
            on: Arc::default(),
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
        self.on.load(Ordering::Relaxed)
    }

    /// What says to each request and each `read` whether the mode is on.
    pub(crate) fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.on)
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

    fn mark(&self, on: bool) {
        self.on.store(on, Ordering::Relaxed);
        codex_sandboxing::confine(on);
    }
}

#[cfg(test)]
#[path = "read_only_tests.rs"]
mod tests;
