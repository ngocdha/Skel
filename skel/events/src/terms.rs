//! What a session may do, in plain words, the same in every interface. The profile's own words are
//! for whoever writes one.

use std::path::Path;

use crate::Session;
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

/// The folders that commands may write, by what they are to the session. `temporary` is the folder that
/// `TMPDIR` names for them, without links, and `shown` says how a path is told.
pub fn may_write(
    session: &Session,
    temporary: Option<&Path>,
    shown: impl Fn(&Path) -> String,
) -> String {
    let folders = match &session.writable {
        None => return writes(&session.sandbox, &session.approvals).1,
        Some(folders) if folders.is_empty() => return "nothing, it only reads".into(),
        Some(folders) => folders,
    };
    let passing = |path: &Path| {
        path == Path::new("/tmp") || path == Path::new("/private/tmp") || temporary == Some(path)
    };
    let mut said = vec![];
    if folders.contains(&session.cwd) {
        said.push("this folder".to_string());
    }
    let others = folders
        .iter()
        .filter(|path| **path != session.cwd && !passing(path));
    said.extend(others.map(|path| shown(path)));
    if folders.iter().any(|path| passing(path)) {
        said.push("temporary ones".into());
    }
    let how = match session.approvals.as_str() {
        "untrusted" => "once you allow it",
        _ => "without asking",
    };
    format!("{}, {how}", said.join(", "))
}

/// Whether commands reach the network, and whether that takes a guard away. Without a sandbox there is
/// nothing to say.
pub fn network(on: bool, sockets: bool) -> (&'static str, bool) {
    match (on, sockets) {
        (true, true) => (
            "on, with local sockets such as Docker's: a command can leave the sandbox",
            true,
        ),
        (true, false) => ("on for every command", true),
        (false, true) => ("off, but local sockets are open", true),
        (false, false) => ("off", false),
    }
}

/// What a request to the session's server costs, as far as is known.
pub fn billed(session: &Session) -> &'static str {
    match (session.device, session.nearby, &session.confirms) {
        (true, ..) => "on this machine",
        (false, true, _) => nearby(session.plain).1,
        (false, false, Some(_)) => "the plan's included usage, as you confirmed",
        (false, false, None) => "may be charged",
    }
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
    fn a_folder_is_told_by_what_it_is_to_the_session() {
        let own = |writable: Option<Vec<std::path::PathBuf>>| {
            let session = Session {
                cwd: "/w".into(),
                writable,
                sandbox: "workspace-write".into(),
                approvals: "untrusted".into(),
                ..Session::default()
            };
            let shown = |path: &Path| path.display().to_string();
            may_write(&session, Some(Path::new("/t")), shown)
        };
        let all = ["/w", "/tmp", "/t", "/data"].map(Into::into).to_vec();
        assert_eq!(
            own(Some(all)),
            "this folder, /data, temporary ones, once you allow it"
        );
        assert_eq!(own(Some(vec![])), "nothing, it only reads");
        assert_eq!(own(None), "this folder, once you allow it");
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
