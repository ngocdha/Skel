//! What commands reach of the network, and the login that they use there without seeing it: `sites` and
//! `commands_may_use` under `[skel]`. Both narrow or serve a network that the profile gives, and neither
//! gives one. Core's proxy does the work, see `own_network.rs` there.

use anyhow::Context as _;
use anyhow::bail;
use anyhow::ensure;
use codex_core::config::OwnNetwork;
use codex_core_api::Config;
use codex_network_proxy::Login;
use codex_protocol::models::PermissionProfile;

/// Gives a session what the user's own files say. A project's say nothing here.
pub(crate) async fn apply(config: &mut Config) -> anyhow::Result<()> {
    let own = crate::config::own_settings(config)?;
    let sites = own.sites.as_deref().map(checked).transpose()?;
    let uses = own.commands_may_use.unwrap_or_default();
    if sites.is_none() && uses.is_empty() {
        return Ok(());
    }
    let profile = config.permissions.effective_permission_profile();
    let why = match &profile {
        PermissionProfile::Managed { network, .. } if network.is_enabled() => None,
        PermissionProfile::Managed { .. } => Some(
            "this profile gives commands no network access. To allow it, set sandbox_mode = \
             \"workspace-write\", and network_access = true under [sandbox_workspace_write]",
        ),
        _ => Some("Skel does not sandbox commands with this profile, so they can reach every site"),
    };
    if let Some(why) = why {
        let names = [
            sites.is_some().then_some("sites"),
            (!uses.is_empty()).then_some("commands_may_use"),
        ];
        let names: Vec<_> = names.into_iter().flatten().collect();
        let names = names.join(" and ");
        let warning = format!("[skel] {names}: no effect, because {why}");
        config.startup_warnings.push(warning);
        return Ok(());
    }
    if cfg!(target_os = "macos") && sites.is_some() {
        config.startup_warnings.push(
            "[skel] sites: on macOS, commands also cannot open or reach local ports, not even those of \
             a server that they start"
                .into(),
        );
    }
    if cfg!(target_os = "macos") && !uses.is_empty() {
        config.startup_warnings.push(
            "[skel] commands_may_use: on macOS, gh will probably reject the proxy's certificate. Git \
             over HTTPS should accept it"
                .into(),
        );
    }
    let mut login = None;
    // There is one service so far.
    if !uses.is_empty() {
        match github(&profile, config).await {
            Ok(own) => login = Some(own),
            Err(err) => config.startup_warnings.push(format!(
                "[skel] commands_may_use: commands cannot use your GitHub login: {err:#}"
            )),
        }
    }
    config
        .set_own_network(OwnNetwork { sites, login })
        .context("[skel] sites")
}

/// The hosts that commands of the session can reach at the most, sorted. `None` where nothing limits
/// them: no list, no network that a list could limit, or no sandbox that Skel makes.
pub(crate) fn sites(config: &Config) -> anyhow::Result<Option<Vec<String>>> {
    let profile = config.permissions.effective_permission_profile();
    if !matches!(&profile, PermissionProfile::Managed { network, .. } if network.is_enabled()) {
        return Ok(None);
    }
    let own = crate::config::own_settings(config)?.sites;
    let mut sites = own.as_deref().map(checked).transpose()?;
    if let Some(sites) = &mut sites {
        sites.sort();
        sites.dedup();
    }
    Ok(sites)
}

/// The hosts as the proxy takes them.
pub(crate) fn checked(sites: &[String]) -> anyhow::Result<Vec<String>> {
    let checked = sites.iter().map(|own| {
        let site = own.trim();
        ensure!(
            !site.is_empty() && !site.contains(['/', '@', ' ']),
            "[skel] sites: {own:?} is not a host name. Write only the host, such as example.com, or \
             *.example.com for all of its subdomains"
        );
        ensure!(
            site.trim_matches('*').contains(|c: char| c.is_ascii_alphanumeric()),
            "[skel] sites: {own:?} would allow every site. To allow all of them, remove sites"
        );
        codex_network_proxy::canonical_allow_pattern(site)
            .with_context(|| format!("[skel] sites: {own:?}"))
    });
    checked.collect()
}

/// The person's login at github.com, as `gh` has it. It is often in a keyring, which only `gh` finds.
#[cfg(unix)]
async fn github(commands: &PermissionProfile, config: &Config) -> anyhow::Result<Login> {
    use std::process::Stdio;
    use std::time::Duration;

    /// A keyring can ask for its password, and then nobody may see that.
    const PATIENCE: Duration = Duration::from_secs(10);

    // It runs outside the sandbox, so it is no program that a command could have put there.
    let (gh, search) = crate::mcp::serve::program(commands, &config.cwd, "gh")
        .context("could not find gh in a PATH folder that commands cannot write to")?;
    let mut command = std::process::Command::new(gh);
    command
        .args(["auth", "token", "--hostname", "github.com"])
        .env("PATH", search)
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    crate::alert::hide_credentials(&mut command);
    let mut command = tokio::process::Command::from(command);
    let ran = tokio::time::timeout(PATIENCE, command.kill_on_drop(true).output());
    let ran = ran.await.context("gh did not answer")?;
    let ran = ran.context("could not start gh")?;
    ensure!(
        ran.status.success(),
        "gh is not signed in. Run gh auth login"
    );
    let token = String::from_utf8(ran.stdout).ok();
    let Some(token) = token else {
        bail!("gh returned no token");
    };
    Login::github(token.trim())
}

#[cfg(not(unix))]
async fn github(_: &PermissionProfile, _: &Config) -> anyhow::Result<Login> {
    bail!("this is not supported on this system")
}

#[cfg(test)]
#[path = "network_tests.rs"]
mod tests;
