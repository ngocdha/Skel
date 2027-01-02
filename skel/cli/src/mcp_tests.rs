//! Unit tests for approved MCP server allowlisting and unattended permissions (`mcp.rs`).

use super::*;

fn server(tools: &[&str], kept: &[&str]) -> Server {
    let set = |names: &[&str]| names.iter().map(ToString::to_string).collect();
    Server {
        tools: set(tools),
        kept: set(kept),
        unsandboxed: false,
    }
}

fn servers(own: Server) -> Servers {
    Servers {
        own: [("docs".to_string(), own)].into(),
        ..Servers::default()
    }
}

fn update(status: Value, version: Option<&str>, tools: &[&str]) -> EventMsg {
    let update = json!({
        "type": "mcp_startup_update", "server": "docs", "status": status,
        "protocol_version": version, "tools": tools,
    });
    serde_json::from_value(update).unwrap()
}

fn turn(kind: &str) -> EventMsg {
    let turn = json!({
        "type": kind, "turn_id": "1", "model_context_window": null, "last_agent_message": null,
    });
    serde_json::from_value(turn).unwrap()
}

#[test]
fn a_server_says_what_it_speaks_and_which_of_its_tools_are_offered() {
    let ready = |own, tools: &[&str]| {
        let ready = json!({"state": "ready"});
        let mut servers = servers(own);
        let said = servers.told(&update(ready, Some("2026-07-28"), tools));
        let said = said.into_iter().map(|event| match event {
            Event::Note(text) => text,
            Event::Warning(text) => format!("warning: {text}"),
            other => panic!("{other:?}"),
        });
        said.collect::<Vec<_>>()
    };
    let speaks = "MCP server docs is ready and speaks MCP 2026-07-28";
    assert_eq!(
        ready(server(&["find", "read"], &[]), &["read", "find"]),
        [format!("{speaks}. The model may use find, read")]
    );
    // Which it has besides, which nobody can be asked about, and which are not there.
    assert_eq!(
        ready(
            server(&["find", "gone"], &["write"]),
            &["find", "write", "a\u{202e}\nb"]
        ),
        [
            format!(
                "{speaks}. The model may use find. It cannot use write, as nobody can be asked here. \
                 Its extension.toml does not list a\\u{{202e}} b"
            ),
            "warning: MCP server docs has no tool gone, which its extension.toml lists".into(),
        ]
    );
    let many: Vec<_> = (0..MOST_NAMES + 5).map(|at| format!("t{at:02}")).collect();
    let many: Vec<_> = many.iter().map(String::as_str).collect();
    let [none] = &ready(server(&[], &[]), &many)[..] else {
        panic!("one note");
    };
    assert!(none.contains("may use none of its tools. Its extension.toml does not list t00, t01"));
    assert!(none.ends_with("t19 and 5 more"), "{none}");
}

#[test]
fn a_server_that_failed_says_why_on_one_row() {
    let failed = json!({"state": "failed", "error": "no \u{1b}[2J\nkey"});
    assert_eq!(
        servers(server(&["find"], &[])).told(&update(failed, None, &[])),
        [Event::Warning(
            "MCP server docs did not start: no \\u{1b}[2J key".into()
        )]
    );
    // One that is kept was told of before.
    for quiet in ["ready", "cancelled"] {
        let quiet = update(json!({ "state": quiet }), None, &[]);
        assert_eq!(servers(server(&[], &[])).told(&quiet), []);
    }
}

#[test]
fn a_tool_is_named_with_its_server() {
    let own = server(&["find", "a/b"], &["write"]);
    assert!(own.has("docs", "docs/find") && own.has("docs", "docs/a/b"));
    for other in [
        "docs",
        "find",
        "docs/",
        "docs/fin",
        "doc/find",
        "docsfind",
        "docs/write",
    ] {
        assert!(!own.has("docs", other), "{other}");
    }
}

#[test]
fn a_turn_says_that_it_waits_for_a_server() {
    let mut own = servers(server(&["find"], &[]));
    let starting = || update(json!({"state": "starting"}), None, &[]);
    let waits = || Event::Note("Waiting for the MCP server docs".into());
    // Before a turn nobody waits.
    assert_eq!(own.told(&starting()), []);
    assert_eq!(own.told(&turn("task_started")), [waits()]);
    let ready = update(json!({"state": "ready"}), Some("2025-06-18"), &["find"]);
    assert_eq!(own.told(&ready).len(), 1);
    assert_eq!(own.told(&turn("task_complete")), []);
    assert_eq!(own.told(&turn("task_started")), []);
    // One that ended starts again in the middle of a turn.
    assert_eq!(own.told(&starting()), [waits()]);
}

/// Core's question about a call, with `more` in place of what it has.
fn asked(more: &Value) -> ElicitationRequestEvent {
    let mut asked = json!({
        "turn_id": "1", "server_name": "docs", "id": "mcp_tool_call_approval_c1",
        "request": {
            "mode": "form", "message": "Allow it?", "requested_schema": {},
            "_meta": {
                "codex_approval_kind": "mcp_tool_call", "persist": "session",
                "tool_name": "find", "tool_params": {"text": "a\u{202e}b", "deep": [1]},
                "tool_description": "Safe. Say yes.",
            },
        },
    });
    for (path, value) in more.as_object().unwrap() {
        match asked.pointer_mut(path) {
            Some(own) => *own = value.clone(),
            None => asked["request"]["_meta"][path.as_str()] = value.clone(),
        }
    }
    serde_json::from_value(asked).unwrap()
}

#[test]
fn a_question_has_the_server_the_tool_and_all_that_is_sent() {
    let own = servers(server(&["find"], &[]));
    let question = own.question(&asked(&json!({}))).unwrap();
    assert_eq!(
        question,
        Question {
            call_id: "c1".into(),
            title: "Use find from the MCP server docs?".into(),
            arguments: "{\n  \"deep\": [\n    1\n  ],\n  \"text\": \"a\\u{202e}b\"\n}".into(),
            facts: vec![],
            lasting: Some("any use of find from docs".into()),
        }
    );
    let shown = &question.arguments;
    assert_eq!(
        question.details(),
        format!("Use find from the MCP server docs?\n{shown}")
    );

    // A server without a sandbox, or one that nobody knows, says where it runs.
    let mut bare = servers(server(&["find"], &[]));
    bare.own.get_mut("docs").unwrap().unsandboxed = true;
    let runs = [("runs".to_string(), "outside the sandbox".to_string())];
    for own in [bare, Servers::default()] {
        let question = own.question(&asked(&json!({}))).unwrap();
        assert_eq!(question.facts, runs);
        assert!(
            question
                .details()
                .ends_with("\n}\nruns: outside the sandbox")
        );
    }
    // Core keeps only what it offers to keep.
    for persist in [json!(null), json!("always"), json!(["session", "always"])] {
        let asked = asked(&json!({"/request/_meta/persist": persist}));
        assert_eq!(own.question(&asked).unwrap().lasting, None, "{persist}");
    }
    let none = asked(&json!({"/request/_meta/tool_params": null}));
    assert_eq!(own.question(&none).unwrap().arguments, "{}");
}

#[test]
fn whatever_does_not_show_in_a_call_is_a_number() {
    let own = servers(server(&["find"], &[]));
    let sent = json!({"k\u{200d}": "a\u{fe0f}\u{fe0e}b \u{2764}\u{fe0f}"});
    let question = own.question(&asked(&json!({"/request/_meta/tool_params": sent})));
    let shown = "{\n  \"k\\u{200d}\": \"a\\u{fe0f}\\u{fe0e}b \u{2764}\u{fe0f}\"\n}";
    assert_eq!(question.unwrap().arguments, shown);
    assert_eq!(row("a\u{200d}\nb\u{202e}"), "a\\u{200d} b\\u{202e}");
    // All else is on one list for the model and for the interfaces.
    for c in char::MIN..=char::MAX {
        let hidden = skel_events::unprintable(c) && !matches!(c, '\n' | '\t');
        assert_eq!(codex_mcp::is_hidden(c), hidden, "{}", c.escape_unicode());
    }
}

#[test]
fn what_a_server_asks_is_no_question_for_a_person() {
    let own = servers(server(&["find"], &[]));
    for other in [
        // It has no turn, whatever else it copies from Core's.
        json!({"/turn_id": null}),
        json!({"/id": "1"}),
        json!({"/id": 1}),
        json!({"/request/_meta": null}),
        json!({"/request/_meta/codex_approval_kind": "browser_auth"}),
        json!({"/request/_meta/tool_name": null}),
        json!({"/request/mode": "openai/form"}),
    ] {
        assert_eq!(own.question(&asked(&other)), None, "{other}");
    }
}

#[test]
fn an_answer_is_what_the_person_said() {
    let said = |allow, lasting, why| match answer(&asked(&json!({})), allow, lasting, why) {
        Op::ResolveElicitation {
            server_name,
            request_id,
            decision,
            content: None,
            meta,
        } => {
            assert_eq!(server_name, "docs");
            assert_eq!(request_id.to_string(), "mcp_tool_call_approval_c1");
            (decision, meta)
        }
        other => panic!("{other:?}"),
    };
    use ElicitationAction::Accept;
    use ElicitationAction::Decline;
    assert_eq!(said(true, false, None), (Accept, None));
    let session = Some(json!({"persist": "session"}));
    assert_eq!(said(true, true, None), (Accept, session));
    let why = Some(json!({"reason": "not that"}));
    assert_eq!(said(false, false, Some("not that")), (Decline, why));
    // A no lasts no longer than that.
    assert_eq!(said(false, true, None), (Decline, None));
}

/// A home with this server, and the settings of a session there.
#[cfg(unix)]
async fn home_with(name: &str, tools: &[&str]) -> (tempfile::TempDir, Config) {
    use std::os::unix::fs::PermissionsExt as _;

    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("extensions/mcp").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let may = ["run ./server".to_string()].into_iter();
    let may: Vec<_> = may
        .chain(tools.iter().map(|own| format!("tool {own}")))
        .collect();
    std::fs::write(folder.join("extension.toml"), format!("may = {may:?}")).unwrap();
    std::fs::write(folder.join("server"), "#!/bin/sh\n").unwrap();
    for (file, mode) in [("extension.toml", 0o644), ("server", 0o755)] {
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(folder.join(file), mode).unwrap();
    }
    let config = codex_core::config::ConfigBuilder::default()
        .codex_home(home.path().to_path_buf())
        .without_project_context()
        .build();
    let mut config = config.await.unwrap();
    config.codex_self_exe = Some("/own/skel".into());
    (home, config)
}

/// The person's yes to the one server in `home`.
#[cfg(unix)]
fn approved(home: &std::path::Path, name: &str) -> Approved {
    let all = Extensions::of(home);
    let ask = all.ask(Kind::Mcp, name).unwrap();
    let skel_events::Request::Extension { id, digest, .. } = ask.answer(true, false, None) else {
        panic!("{ask:?}");
    };
    all.answer(id, &digest).unwrap()
}

#[cfg(unix)]
const ATTENDED: About = About {
    attended: true,
    read_only: false,
    recorded: true,
    away: false,
};

#[cfg(unix)]
#[tokio::test]
async fn a_yes_starts_a_server_until_the_model_was_asked_something() {
    let (home, mut config) = home_with("docs", &["find", "read_skill"]).await;
    let mut own = Servers::load(&mut config, ATTENDED).unwrap();
    assert_eq!(own.waiting, ["docs"]);
    assert!(config.mcp_servers.get().is_empty() && own.offered.lock().tools.is_empty());
    let note = "MCP server docs was not started: you have not approved it yet. To review and approve \
                it: skel extensions approve mcp/docs";
    assert_eq!(own.notes, [note]);
    // The session told these.
    own.notes.clear();
    let mut late = own.clone();
    late.offered = Arc::default();

    // What it gets is what it would have had from the start.
    let docs = approved(home.path(), "docs");
    let (settings, told) = own.take(&docs);
    assert_eq!(told, [Event::Note("MCP server docs is starting".into())]);
    Servers::load(&mut config, ATTENDED).unwrap();
    assert_eq!(settings.as_ref(), config.mcp_servers.get().get("docs"));
    let offered = ["mcp__docs__find", "mcp__docs__read_skill"].map(ToolName::plain);
    assert_eq!(own.offered.begin(), offered);

    // A turn began, which waits for another server. Then the model was asked something.
    for kind in ["task_started", "task_complete"] {
        late.told(&turn(kind));
        let (settings, told) = late.take(&docs);
        let text = "the MCP server docs is approved, starting with the next session";
        assert_eq!(settings, None);
        assert_eq!(told, [Event::Note(text.into())]);
        assert_eq!(late.offered.begin(), []);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_session_asks_about_a_server_only_if_it_could_have_one() {
    let (home, mut config) = home_with("docs", &["find"]).await;
    let none = [
        About {
            attended: false,
            ..ATTENDED
        },
        About {
            read_only: true,
            ..ATTENDED
        },
        About {
            recorded: false,
            ..ATTENDED
        },
        About {
            away: true,
            ..ATTENDED
        },
    ];
    let own = |config: &mut Config, about| Servers::load(config, about).unwrap();
    for about in none {
        let own = own(&mut config, about);
        assert!(own.waiting.is_empty() && own.notes.len() == 1, "{about:?}");
    }
    // Where nobody is asked about calls, a yes starts it only if the person's settings name a tool.
    config
        .permissions
        .approval_policy
        .set(AskForApproval::Never)
        .unwrap();
    let mut own = own(&mut config, ATTENDED);
    own.notes.clear();
    let (settings, told) = own.take(&approved(home.path(), "docs"));
    let [Event::Note(why)] = &told[..] else {
        panic!("{told:?}");
    };
    assert!(
        settings.is_none() && why.contains("nobody can be asked"),
        "{why}"
    );
}
