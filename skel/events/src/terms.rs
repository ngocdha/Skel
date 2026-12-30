//! What a session may do, in plain words, the same in every interface. The profile's own words are
//! for whoever writes one.

use crate::one_row;

/// What commands may write, briefly and at length.
pub fn writes(sandbox: &str, approvals: &str) -> (String, String) {
    let (short, long) = match sandbox {
        // Every change is asked about, in this folder too.
        "workspace-write" if approvals == "untrusted" => {
            ("edits this folder", "this folder, once you allow it")
        }
        "danger-full-access" if approvals == "untrusted" => {
            ("full access", "anything you can, once you allow it")
        }
        "read-only" => ("reads only", "nothing, it only reads"),
        "workspace-write" => ("edits this folder", "this folder, without asking"),
        "danger-full-access" => ("full access", "anything you can, without asking"),
        "external-sandbox" => ("sandboxed elsewhere", "what the sandbox around it allows"),
        own => return (one_row(own), one_row(own)),
    };
    (short.into(), long.into())
}

/// When the person is asked, briefly and at length. Where nothing keeps a command in, there is no
/// more to ask for, and only one that looks dangerous is asked about.
pub fn asks(approvals: &str, sandbox: &str) -> (String, String) {
    let open = matches!(sandbox, "danger-full-access" | "external-sandbox");
    let (short, long) = match approvals {
        "on-request" if open => (
            "asks if dangerous",
            "only before a command that looks dangerous",
        ),
        "on-request" => ("asks for other approvals", "before it does more than that"),
        "never" => ("never asks", "never; what is not allowed fails"),
        "untrusted" => ("asks before edits", "before each edit and most commands"),
        "granular" => ("asks for some things", "for some things only"),
        own => return (one_row(own), one_row(own)),
    };
    (short.into(), long.into())
}

/// Where a server of the person's own is when it is not on this device, briefly and at length.
/// `plain` says that what is sent there is not encrypted. It is never called the device.
pub fn nearby(plain: bool) -> (&'static str, &'static str) {
    match plain {
        true => (
            "your network, not encrypted",
            "another machine on your network, and plain HTTP is not encrypted",
        ),
        false => ("your network", "another machine on your network"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_on_the_network_is_never_called_the_device() {
        for plain in [false, true] {
            let (short, long) = nearby(plain);
            for words in [short, long] {
                assert!(words.contains("your network"), "{words}");
                assert!(!words.contains("device"), "{words}");
                assert_eq!(words.contains("not encrypted"), plain, "{words}");
            }
        }
    }

    #[test]
    fn a_word_that_is_not_known_is_shown_and_not_explained() {
        let (own, long) = writes("new\u{202e}-kind", "never");
        assert_eq!(
            (own.as_str(), long.as_str()),
            ("new\\u{202e}-kind", "new\\u{202e}-kind")
        );
        assert_eq!(asks("sometimes", "read-only").0, "sometimes");
        assert_eq!(
            asks("on-request", "external-sandbox").0,
            "asks if dangerous"
        );
        assert_eq!(
            asks("on-request", "read-only").0,
            "asks for other approvals"
        );
    }
}
