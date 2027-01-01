//! What the session may do, in plain words: the profile's own words are for whoever writes one.

pub(crate) use skel_events::terms::asks;
pub(crate) use skel_events::terms::billed;
pub(crate) use skel_events::terms::may_write;
pub(crate) use skel_events::terms::network;
pub(crate) use skel_events::terms::writes;

use crate::Session;
use crate::cells::Forms;
use crate::cells::keyed;
use crate::style;
use crate::text::Span;

/// Both on one row, and the network when commands have it, the longest way to say it first. What
/// takes a guard away stands out.
pub(crate) fn forms(session: &Session) -> Forms {
    // It is a guard that the person put on, so it is said first and how it comes off.
    if session.read_only {
        let on = Span::raw("read-only");
        let dim = |text: &str| Span::styled(text.to_string(), style::dim());
        let what = dim(" · no edits, network or approvals");
        let off = keyed(" · shift+tab turns it off");
        return vec![
            [vec![on.clone(), what], off.clone()].concat(),
            [vec![on.clone()], off].concat(),
            vec![on],
        ];
    }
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
                "edits this folder · asks for more access",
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
                "edits this folder · asks before edits",
            ),
            (
                "danger-full-access",
                "untrusted",
                true,
                "full access · asks before edits",
            ),
            (
                "read-only",
                "on-request",
                false,
                "reads only · asks for more access",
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
