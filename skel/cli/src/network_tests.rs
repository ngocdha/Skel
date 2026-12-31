use super::checked;

#[test]
fn a_site_is_a_host_or_all_below_one() {
    let all = |own: &[&str]| {
        let own: Vec<String> = own.iter().map(ToString::to_string).collect();
        checked(&own)
    };
    let own = all(&["Example.com ", "*.crates.io", "localhost", "127.0.0.1"]).unwrap();
    assert_eq!(
        own,
        ["example.com", "*.crates.io", "localhost", "127.0.0.1"]
    );
    // No site at all is a list too.
    assert!(all(&[]).unwrap().is_empty());
    for (wrong, why) in [
        ("https://example.com", "is no host"),
        ("example.com/a", "is no host"),
        ("me@example.com", "is no host"),
        ("", "is no host"),
        ("*", "is every site"),
        ("**", "is every site"),
        ("*.*", "is every site"),
    ] {
        let said = format!("{:#}", all(&[wrong]).unwrap_err());
        assert!(said.contains(why), "{wrong}: {said}");
    }
}
