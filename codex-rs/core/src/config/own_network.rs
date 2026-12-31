//! What Skel's own settings say of the network of commands: which sites they reach, and a login that
//! they use without seeing it. Skel hands it to Core for a session. No settings file is read for it here,
//! since a project's would be among them.

use codex_network_proxy::Login;
use codex_network_proxy::NetworkProxyConfig;
use codex_protocol::models::PermissionProfile;

/// Both need the proxy, which only a session has whose commands have the network. Neither gives it to them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnNetwork {
    /// The only hosts that commands reach, as patterns. `None` is all of them.
    pub sites: Option<Vec<String>>,
    pub login: Option<Login>,
}

impl OwnNetwork {
    /// Whether it asks for the proxy.
    pub(crate) fn is_set(&self) -> bool {
        self.sites.is_some() || self.login.is_some()
    }

    /// The proxy of a program that has no other network than this.
    pub fn config(&self) -> NetworkProxyConfig {
        let mut config = NetworkProxyConfig::default();
        self.set(&mut config);
        config
    }

    /// Adds it to what a session with this profile has of the proxy otherwise.
    pub(super) fn add_to(&self, config: &mut NetworkProxyConfig, profile: &PermissionProfile) {
        let has_network = match profile {
            PermissionProfile::Managed { network, .. } => network.is_enabled(),
            // No sandbox of Skel's holds commands to the proxy.
            PermissionProfile::External { .. } | PermissionProfile::Disabled => false,
        };
        if self.is_set() && has_network {
            self.set(config);
        }
    }

    fn set(&self, config: &mut NetworkProxyConfig) {
        let was_on = std::mem::replace(&mut config.enabled, true);
        config.set_login(self.login.clone());
        // A command and a server that it starts talk to each other without the proxy. On Linux each command
        // has a loopback of its own, so this leads to nothing else there.
        let own_loopback = cfg!(target_os = "linux");
        let is_local = |site: &String| matches!(site.as_str(), "localhost" | "127.0.0.1" | "::1");
        match &self.sites {
            Some(sites) => {
                // Who lists this device means its own services, which only the proxy reaches. Any other site
                // that turns out to be at a private address is refused.
                config.loopback_of_its_own = own_loopback && !sites.iter().any(is_local);
                config.allow_local_binding = Some(false);
                let mut sites = sites.clone();
                sites.extend(self.login.iter().flat_map(Login::hosts));
                config.set_allowed_domains(sites);
            }
            None if !was_on => {
                // Its local network it reaches as before, through the proxy.
                config.loopback_of_its_own = own_loopback;
                config.allow_local_binding = Some(true);
                config.set_allowed_domains(vec!["*".to_owned()]);
            }
            // The user's own list of the proxy stays, and a login is of no use without its hosts.
            None => {
                if let Some(mut listed) = config.allowed_domains() {
                    listed.extend(self.login.iter().flat_map(Login::hosts));
                    config.set_allowed_domains(listed);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "own_network_tests.rs"]
mod tests;
