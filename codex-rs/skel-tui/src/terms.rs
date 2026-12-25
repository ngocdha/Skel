//! What the session may do, in plain words: the profile's own words are for whoever writes one.

use crate::Session;
use crate::cells::Forms;
use crate::printable::one_row;
use crate::style;
use crate::text::Span;

/// What commands may write, briefly and at length.
pub(crate) fn writes(sandbox: &str, approvals: &str) -> (String, String) {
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
pub(crate) fn asks(approvals: &str, sandbox: &str) -> (String, String) {
    let open = matches!(sandbox, "danger-full-access" | "external-sandbox");
    let (short, long) = match approvals {
        "on-request" if open => (
            "asks if dangerous",
            "only before a command that looks dangerous",
        ),
        "on-request" => ("asks before more", "before it does more than that"),
        "never" => ("never asks", "never; what is not allowed fails"),
        "untrusted" => ("asks first", "before each edit and most commands"),
        "granular" => ("asks for some things", "for some things only"),
        own => return (one_row(own), one_row(own)),
    };
    (short.into(), long.into())
}

/// Both on one row, and the network when commands have it, the longest way to say it first. What
/// takes a guard away stands out.
pub(crate) fn forms(session: &Session) -> Forms {
    let bare = session.sandbox == "danger-full-access";
    let writes = writes(&session.sandbox, &session.approvals).0;
    let asks = asks(&session.approvals, &session.sandbox).0;
    let quiet = |text: String| Span::styled(text, style::dim());
    let loud = |text: String| Span::styled(text, style::waiting());
    let may = match bare {
        true => loud(writes),
        false => quiet(writes),
    };
    if may.content.is_empty() {
        return vec![];
    }
    let mut guards = vec![may.clone()];
    if session.network && !bare {
        guards.extend([quiet(" · ".into()), loud("network on".into())]);
    }
    let mut whole = guards.clone();
    if !asks.is_empty() {
        let asks = match bare && session.approvals == "never" {
            true => loud(asks),
            false => quiet(asks),
        };
        whole.extend([quiet(" · ".into()), asks]);
    }
    vec![whole, guards, vec![may]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_more_is_promised_than_there_is() {
        let said = |sandbox: &str, approvals: &str, network| {
            let session = Session {
                sandbox: sandbox.into(),
                approvals: approvals.into(),
                network,
                ..Session::default()
            };
            let whole = forms(&session).swap_remove(0);
            whole
                .into_iter()
                .map(|span| span.content)
                .collect::<String>()
        };
        for (sandbox, approvals, network, expected) in [
            (
                "workspace-write",
                "on-request",
                false,
                "edits this folder · asks before more",
            ),
            (
                "workspace-write",
                "never",
                true,
                "edits this folder · network on · never asks",
            ),
            (
                "workspace-write",
                "untrusted",
                false,
                "edits this folder · asks first",
            ),
            (
                "danger-full-access",
                "untrusted",
                true,
                "full access · asks first",
            ),
            (
                "read-only",
                "on-request",
                false,
                "reads only · asks before more",
            ),
            (
                "danger-full-access",
                "on-request",
                true,
                "full access · asks if dangerous",
            ),
            (
                "danger-full-access",
                "never",
                true,
                "full access · never asks",
            ),
        ] {
            assert_eq!(said(sandbox, approvals, network), expected);
            let long = writes(sandbox, approvals).1;
            assert!(approvals != "untrusted" || !long.contains("without asking"));
        }
    }
}
