//! A request that failed: what it means, what the person can do next, and the server's own words
//! under that.

use crate::Cause;
use crate::Session;
use crate::cells;
use crate::printable::one_row;
use crate::printable::printable;
use crate::style;
use crate::text::Line;
use crate::wrap::wrap;

/// The words under a failure that has no advice of its own, once a message was taken for it. The
/// engine keeps what was asked, so the same words sent again would be said twice.
const KEPT: &str = "Your message is kept. Send \"go on\" to try again.";

/// The rows of a failure. `compacts` says that it was of `/compact`, not of a message, and `kept`
/// that a turn had taken the person's message when it failed.
pub(crate) fn rows(
    text: &str,
    cause: Cause,
    session: &Session,
    (compacts, kept): (bool, bool),
    width: usize,
) -> Vec<Line> {
    let Some((what, next)) = advice(cause, session, compacts) else {
        let next = (kept && !compacts).then_some(KEPT);
        return cells::error(text, next, width);
    };
    let mut rows = cells::error(&what, None, width);
    let set_in = Line::from("  ");
    for line in next.lines() {
        rows.extend(wrap(&Line::from(line), width, &set_in, &set_in));
    }
    // The engine's words for a full context name another program, and what cannot be done here. For
    // some servers that broke it has only another company's, about its own.
    let words = match cause {
        Cause::Full => "",
        Cause::Broke if text.contains("experiencing high demand") => "",
        _ => text.trim(),
    };
    for line in words.lines() {
        let line = Line::styled(printable(line), style::dim());
        rows.extend(wrap(&line, width, &set_in, &set_in));
    }
    rows
}

/// What it means, and what to do about it. `None` where the server's words say all there is.
fn advice(cause: Cause, session: &Session, compacts: bool) -> Option<(String, String)> {
    let host = one_row(session.route.split(" · ").next().unwrap_or_default());
    let on = session
        .via
        .as_ref()
        .map(|via| format!(" on {}", one_row(via)));
    let on = on.unwrap_or_default();
    let profile = one_row(&session.profile);
    // The engine keeps what was asked before it sends it, so the same words again would be said
    // twice.
    let again = match compacts {
        true => "type /compact again",
        false => "send \"go on\"",
    };
    let kept = if compacts {
        ""
    } else {
        " Your message is kept."
    };
    Some(match cause {
        Cause::Other => return None,
        Cause::NoAnswer => {
            let first = match (session.device, session.nearby) {
                (true, _) => "Start the server",
                (false, true) => "Start the server, or check the network",
                (false, false) => "Check the network",
            };
            (
                format!("No answer from {host}"),
                format!("{first}, then {again}.{kept}"),
            )
        }
        Cause::Key => match (&session.login, &session.key) {
            (Some(login), _) => (
                format!("{host} rejected the login"),
                format!("In another terminal{on}, run: {login}\nThen {again}."),
            ),
            (None, Some(key)) => (
                format!("{host} rejected the API key"),
                match &session.via {
                    // A shell that nobody logs in to reads no file of the person's.
                    Some(_) => format!(
                        "Put {key}=... into .env in the Skel home{on}. Then leave with ctrl+c twice \
                         and resume: Skel reads keys only when it starts."
                    ),
                    None => format!(
                        "Leave with ctrl+c twice, set {key} in that shell and resume: Skel reads \
                         keys only when it starts. If .env in the Skel home sets it, change it \
                         there: that value wins."
                    ),
                },
            ),
            (None, None) if session.device || session.nearby => (
                format!("{host} requires an API key"),
                format!(
                    "In {profile}.config.toml{on}, set env_key to the name of the variable that \
                     holds the key. Then start a new session: this one stays without a key."
                ),
            ),
            (None, None) => (
                format!("{host} rejected the login"),
                format!("Renew auth.json in the Skel home{on}, then leave and resume."),
            ),
        },
        Cause::Model => (
            format!(
                "{host} has no model {}, or the address is wrong",
                one_row(&session.model)
            ),
            format!(
                "Check model and base_url in {profile}.config.toml{on}, then start a new session: \
                 this one keeps its model."
            ),
        ),
        Cause::Spent => (
            format!("Your plan, quota or balance at {host} is used up"),
            format!("Once you have more, {again}. The session is saved."),
        ),
        Cause::Busy => (
            format!("{host} is busy or limiting your requests"),
            format!("Wait a little, then {again}."),
        ),
        Cause::Broke => (
            format!("{host} failed while answering"),
            format!("To try again, {again}. If it keeps failing, check the server's log."),
        ),
        Cause::Ceiling => (
            "The session has reached a limit you set".into(),
            "Skel sends nothing more to the model. To continue, leave and resume it. Raise a \
             limit on tokens or spending first; one on requests starts again at 0."
                .into(),
        ),
        Cause::Full => (
            "The context window is full".into(),
            match session.renews {
                true => "Skel could not compact the conversation, and kept all of it. /new starts \
                         an empty session here."
                    .into(),
                false => format!(
                    "Skel could not compact the conversation, and kept all of it. Leave, then \
                     start a new session: {}",
                    session.begin()
                ),
            },
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::line_width;

    const CAUSES: [Cause; 8] = [
        Cause::Broke,
        Cause::NoAnswer,
        Cause::Key,
        Cause::Model,
        Cause::Spent,
        Cause::Busy,
        Cause::Full,
        Cause::Other,
    ];

    #[test]
    fn each_cause_says_what_to_do_in_any_window() {
        let session = Session {
            route: "127.0.0.1:8001 · this machine".into(),
            profile: "studio".into(),
            key: Some("STUDIO_KEY".into()),
            device: true,
            ..Session::default()
        };
        let said = |cause, session: &Session, width| {
            let rows = rows(
                "Codex: 401 \u{1b}[2J bad key",
                cause,
                session,
                (false, false),
                width,
            );
            assert!(rows.iter().all(|row| line_width(row) <= width), "{cause:?}");
            let rows: Vec<String> = rows.iter().map(Line::plain).collect();
            rows.join("\n")
        };
        for cause in CAUSES {
            for width in 14..120 {
                assert!(!said(cause, &session, width).contains('\u{1b}'));
            }
        }
        let key = said(Cause::Key, &session, 100);
        assert!(key.starts_with("✗ 127.0.0.1:8001 rejected the API key\n  Leave with"));
        assert!(key.contains("bad key"), "{key}");
        assert!(said(Cause::NoAnswer, &session, 100).contains("Start the server"));
        // A server on the person's network may be down, or out of reach. It may want a key.
        let nearby = Session {
            route: "192.168.1.20:8080 · your network, not encrypted".into(),
            key: None,
            device: false,
            nearby: true,
            plain: true,
            ..session.clone()
        };
        let none = said(Cause::NoAnswer, &nearby, 100);
        assert!(
            none.starts_with("✗ No answer from 192.168.1.20:8080\n"),
            "{none}"
        );
        assert!(
            none.contains("Start the server, or check the network"),
            "{none}"
        );
        let key = said(Cause::Key, &nearby, 100);
        assert!(
            key.starts_with("✗ 192.168.1.20:8080 requires an API key\n"),
            "{key}"
        );
        assert!(key.contains("In studio.config.toml, set env_key"), "{key}");
        assert!(
            !key.contains("auth.json") && !key.contains("Studio."),
            "{key}"
        );
        // One on this machine may want a key as well.
        let keyless = Session {
            key: None,
            ..session.clone()
        };
        let key = said(Cause::Key, &keyless, 100);
        assert!(key.contains("In studio.config.toml, set env_key"), "{key}");
        assert!(!said(Cause::Full, &session, 100).contains("Codex"));
        let full = |session: &Session| said(Cause::Full, session, 400);
        assert!(full(&session).ends_with("new session: skel --profile studio"));
        let there = Session {
            via: Some("box".into()),
            cwd: "/srv/my site".into(),
            ..session.clone()
        };
        let begin = "skel --ssh box --profile studio --cd '/srv/my site'";
        assert!(full(&there).ends_with(begin), "{}", full(&there));
        assert!(said(Cause::Key, &there, 400).contains("into .env in the Skel home on box."));
        let here = Session {
            renews: true,
            ..session.clone()
        };
        assert!(full(&here).contains("/new starts"));
        let rows = rows("no", Cause::NoAnswer, &session, (true, false), 100);
        let rows: Vec<String> = rows.iter().map(Line::plain).collect();
        let rows = rows.join("\n");
        assert!(rows.contains("type /compact again") && !rows.contains("message"));
        let login = Session {
            login: Some("skel --profile chatgpt login".into()),
            via: Some("box".into()),
            ..session
        };
        let login = said(Cause::Key, &login, 100);
        assert!(
            login.contains("In another terminal on box, run: skel --profile"),
            "{login}"
        );
    }
}
