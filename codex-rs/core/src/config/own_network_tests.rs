use codex_protocol::permissions::NetworkSandboxPolicy;
use pretty_assertions::assert_eq;

use super::*;

fn login() -> Login {
    Login::github("gho_abcdefghijklmnopqrstuvwxyz0123456789").unwrap()
}

fn with(own: &OwnNetwork, network: NetworkSandboxPolicy) -> NetworkProxyConfig {
    let (files, _) = PermissionProfile::workspace_write().to_runtime_permissions();
    let profile = PermissionProfile::from_runtime_permissions(&files, network);
    let mut config = NetworkProxyConfig::default();
    own.add_to(&mut config, &profile);
    config
}

#[test]
fn it_gives_no_network_to_a_session_without_one() {
    let own = OwnNetwork {
        sites: Some(vec!["a.example".into()]),
        login: Some(login()),
    };
    let off = with(&own, NetworkSandboxPolicy::Restricted);
    assert_eq!(off, NetworkProxyConfig::default());
    for profile in [
        PermissionProfile::Disabled,
        PermissionProfile::External {
            network: NetworkSandboxPolicy::Enabled,
        },
    ] {
        let mut config = NetworkProxyConfig::default();
        own.add_to(&mut config, &profile);
        assert_eq!(config, NetworkProxyConfig::default());
    }
    let none = with(&OwnNetwork::default(), NetworkSandboxPolicy::Enabled);
    assert_eq!(none, NetworkProxyConfig::default());
}

#[test]
fn listed_sites_are_the_only_ones_and_none_is_at_a_private_address() {
    let sites = |own: &[&str]| Some(own.iter().map(ToString::to_string).collect());
    let mut own = OwnNetwork {
        sites: sites(&["a.example"]),
        login: None,
    };
    let config = with(&own, NetworkSandboxPolicy::Enabled);
    assert!(config.enabled && !config.mitm);
    assert_eq!(config, own.config());
    assert_eq!(
        config.allowed_domains(),
        Some(vec!["a.example".to_string()])
    );
    assert_eq!(config.allow_local_binding, Some(false));
    assert_eq!(config.loopback_of_its_own, cfg!(target_os = "linux"));

    // The login brings its own hosts, and only them.
    own.login = Some(login());
    let config = with(&own, NetworkSandboxPolicy::Enabled);
    let hosts = [
        "a.example",
        "api.github.com",
        "github.com",
        "uploads.github.com",
    ];
    assert_eq!(
        config.allowed_domains(),
        Some(hosts.map(String::from).into())
    );
    assert!(config.mitm && config.login.is_some());

    // This device is one to list too, and is then reached through the proxy.
    own.sites = sites(&["localhost"]);
    assert!(!with(&own, NetworkSandboxPolicy::Enabled).loopback_of_its_own);

    // No site at all is not every site.
    own = OwnNetwork {
        sites: Some(vec![]),
        login: None,
    };
    let config = with(&own, NetworkSandboxPolicy::Enabled);
    assert_eq!((config.enabled, config.allowed_domains()), (true, None));

    // What the user set of the proxy before stays with a login.
    own = OwnNetwork {
        sites: None,
        login: Some(login()),
    };
    let mut config = NetworkProxyConfig {
        enabled: true,
        ..Default::default()
    };
    config.set_allowed_domains(vec!["b.example".to_string()]);
    own.set(&mut config);
    let hosts = [
        "b.example",
        "api.github.com",
        "github.com",
        "uploads.github.com",
    ];
    assert_eq!(
        config.allowed_domains(),
        Some(hosts.map(String::from).into())
    );
    assert_eq!(config.allow_local_binding, None);

    // With a login alone, all of them.
    own = OwnNetwork {
        sites: None,
        login: Some(login()),
    };
    let config = with(&own, NetworkSandboxPolicy::Enabled);
    assert_eq!(config.allowed_domains(), Some(vec!["*".to_string()]));
    assert_eq!(config.allow_local_binding, Some(true));
    assert_eq!(config.loopback_of_its_own, cfg!(target_os = "linux"));
}
