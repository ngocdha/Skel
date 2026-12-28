use std::net::ToSocketAddrs;

/// The test support answers these lookups in the place of the system.
#[test]
fn tests_reach_no_other_host() {
    for host in ["chatgpt.com", "api.openai.com", "example.com"] {
        assert!((host, 443).to_socket_addrs().is_err(), "{host} was found");
    }
    for host in ["localhost", "127.0.0.1"] {
        let found: Vec<_> = (host, 443).to_socket_addrs().unwrap().collect();
        assert!(!found.is_empty(), "{host}");
        assert!(found.iter().all(|own| own.ip().is_loopback()), "{found:?}");
    }
}
