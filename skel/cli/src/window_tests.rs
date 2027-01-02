//! Unit tests for `skel --window` protocol dispatch, request validation, and engine isolation (`window.rs`).

use clap::Parser;

use super::*;
use skel_events::past::Fork;

fn run(name: &str) -> Run {
    Run(name.into())
}

fn asks(name: &str, request: Request) -> Up {
    Up::Do {
        run: run(name),
        request,
    }
}

fn yes() -> Request {
    Request::Answer {
        id: 1,
        allow: true,
        lasting: false,
        why: None,
    }
}

#[test]
fn a_request_for_another_engine_does_nothing() {
    let own = run("own");
    assert_eq!(wanted(asks("own", yes()), &own), Wanted::Request(yes()));
    for other in ["", "other", "OWN", "own "] {
        assert_eq!(wanted(asks(other, yes()), &own), Wanted::Stale, "{other:?}");
        // Also where it would end the session if it were for this one.
        assert_eq!(wanted(asks(other, Request::Lost), &own), Wanted::Stale);
    }
}

#[test]
fn a_window_asks_only_for_what_is_its_own() {
    let own = run("own");
    for request in [
        Request::Alert(skel_events::Alert::Asked),
        Request::Resting(true),
        Request::Anew,
        Request::Lost,
    ] {
        assert_eq!(
            wanted(asks("own", request.clone()), &own),
            Wanted::Nonsense,
            "{request:?}"
        );
    }
    for up in [
        Up::Hello(Hello::new("1")),
        Up::Look {
            folder: None,
            most: 1,
        },
        Up::Check {
            profile: "p".into(),
        },
        Up::Search,
        Up::Models {
            profile: "p".into(),
        },
        Up::Add(window::Add::Service(window::NewProfile::of(
            window::Service::Deepseek,
        ))),
        Up::SignIn {
            profile: "p".into(),
        },
        Up::Key {
            profile: "p".into(),
            key: window::Secret("k".into()),
        },
        Up::Tidy {
            id: "t".into(),
            what: window::Tidy::Delete,
        },
        Up::Archived { most: 1 },
        Up::Open(Open::default()),
    ] {
        assert_eq!(wanted(up, &own), Wanted::Nonsense);
    }
}

#[test]
fn a_session_of_the_window_is_checked_like_a_command_line() -> anyhow::Result<()> {
    let id = "01a2a86d-a56f-7eb0-94ef-e2dcfc594e04";
    let open = Open {
        profile: "claude".into(),
        folder: "/w x".into(),
        resume: Some(id.into()),
        team_credits_disabled: true,
        chatgpt_account: None,
        worktree: None,
        model: None,
        fork: None,
        aside: false,
    };
    let args = Args::of_window(&open)?;
    assert!(args.verified_credits_disabled && args.verified_chatgpt_account.is_none());
    assert_eq!(args.cd.as_deref(), Some(Path::new("/w x")));
    assert_eq!(args.background, crate::Background::Session);
    assert!(!args.detachable && !args.json && !args.codex_defaults && args.ssh.is_none());
    let Some(Command::Resume {
        thread_id,
        take_over: false,
        confirm_legacy_route: false,
        confirm_cut_off: false,
        prompt: None,
    }) = args.command
    else {
        panic!("no resume");
    };
    assert_eq!(thread_id.map(|own| own.to_string()).as_deref(), Some(id));
    // Nobody confirmed anything that the window did not say.
    let plain = Open {
        team_credits_disabled: false,
        resume: None,
        ..open.clone()
    };
    let args = Args::of_window(&plain)?;
    assert!(!args.verified_credits_disabled && args.command.is_none());
    assert_eq!(args.worktree, None);
    let apart = Open {
        worktree: Some("Fix it".into()),
        model: Some("claude-opus-5-6".into()),
        ..plain.clone()
    };
    let fork = Fork {
        session: id.into(),
        before: Some("turn".into()),
    };
    let on = Open {
        fork: Some(fork.clone()),
        aside: true,
        ..plain
    };
    let args = Args::of_window(&on)?;
    let own = args.fork.context("no fork")?;
    assert_eq!(
        (own.from.to_string(), own.before),
        (id.into(), fork.before.clone())
    );
    assert!(args.read_only && args.command.is_none());
    let args = Args::of_window(&apart)?;
    assert_eq!(args.worktree.as_deref(), Some("skel/fix-it"));
    assert_eq!(args.picked.as_deref(), Some("claude-opus-5-6"));
    for wrong in [
        Open {
            folder: "here".into(),
            ..open.clone()
        },
        Open {
            profile: "../claude".into(),
            ..open.clone()
        },
        Open {
            resume: Some("latest".into()),
            ..open.clone()
        },
        Open {
            model: Some("m".into()),
            ..open.clone()
        },
        Open {
            fork: Some(fork),
            ..open.clone()
        },
        Open {
            fork: Some(Fork::default()),
            ..on.clone()
        },
        Open { fork: None, ..on },
        // It has its folder already.
        Open {
            worktree: Some("x".into()),
            ..open
        },
    ] {
        assert!(Args::of_window(&wrong).is_err(), "{wrong:?}");
    }
    Ok(())
}

#[test]
fn an_engine_takes_no_other_option() {
    assert!(Args::try_parse_from(["skel", "--window"]).is_ok_and(|args| args.window));
    for more in [
        &["--profile", "p"][..],
        &["--verified-team-credits-disabled"],
        &["--detachable"],
        &["--json"],
        &["--cd", "/"],
    ] {
        let words = [&["skel", "--window"], more].concat();
        assert!(Args::try_parse_from(words).is_err(), "{more:?}");
    }
}

/// The engine's end of a window whose words are `ups`.
fn window(ups: impl IntoIterator<Item = Up>) -> (mpsc::UnboundedSender<Up>, Ups) {
    let (send, heard) = mpsc::unbounded_channel();
    for up in ups {
        send.send(up).unwrap();
    }
    (send, heard)
}

#[tokio::test]
async fn an_engine_does_nothing_before_a_hello() {
    let (gone, mut ups) = window([]);
    drop(gone);
    assert!(!greeted(&mut ups).await.unwrap());
    let (_window, mut ups) = window([Up::Hello(Hello::new("1"))]);
    assert!(greeted(&mut ups).await.unwrap());
    let other = Hello {
        window: window::WINDOW + 1,
        version: "1".into(),
    };
    for wrong in [Up::Hello(other), Up::Open(Open::default())] {
        let (_window, mut ups) = window([wrong]);
        assert!(greeted(&mut ups).await.is_err());
    }
}

#[tokio::test]
async fn a_window_that_leaves_ends_the_session_once() {
    let (downs, mut said) = mpsc::unbounded_channel();
    let (window, ups) = window([]);
    let mut front = Front::new(ups, Downs(downs), "p");
    let own = front.run.clone();
    let (requests, mut asked) = mpsc::unbounded_channel();
    front.open(Session::default(), None, move |request| {
        let _ = requests.send(request);
    });
    let Some(Down::Opened { run, .. }) = said.recv().await else {
        panic!("not opened");
    };
    assert_eq!(run, own);
    window.send(asks("another", yes())).unwrap();
    window
        .send(Up::Do {
            run,
            request: yes(),
        })
        .unwrap();
    drop(window);
    assert_eq!(asked.recv().await, Some(yes()));
    assert_eq!(asked.recv().await, Some(Request::Lost));
    assert_eq!(asked.recv().await, None);
}

#[tokio::test]
async fn nothing_after_nonsense_is_heard() {
    let (downs, _said) = mpsc::unbounded_channel();
    let (window, ups) = window([]);
    let mut front = Front::new(ups, Downs(downs), "p");
    let own = front.run.clone();
    let (requests, mut asked) = mpsc::unbounded_channel();
    front.open(Session::default(), None, move |request| {
        let _ = requests.send(request);
    });
    window.send(Up::Open(Open::default())).unwrap();
    // The engine may have hung up on the window by now.
    let _ = window.send(Up::Do {
        run: own,
        request: yes(),
    });
    assert_eq!(asked.recv().await, Some(Request::Lost));
    assert_eq!(asked.recv().await, None);
}

#[tokio::test]
async fn every_run_has_a_name_of_its_own() {
    let (downs, _said) = mpsc::unbounded_channel();
    let front = || Front::new(window([]).1, Downs(downs.clone()), "p");
    assert_ne!(front().run, front().run);
}

#[tokio::test]
async fn an_account_is_told_only_of_its_own_profile() {
    let text = "Anthropic rejected Claude Code's login, or does not allow this request. Run \
                `claude auth login` to sign in again";
    let error = Event::Error {
        text: text.into(),
        cause: skel_events::Cause::Other,
    };
    for (profile, provider, tells) in [
        ("claude", "claude_code", true),
        ("opus", "claude_code", true),
        ("claude", "hosted_chat", false),
    ] {
        let (downs, mut said) = mpsc::unbounded_channel();
        let mut front = Front::new(window([]).1, Downs(downs), profile);
        front.uses(provider);
        front.send(error.clone());
        drop(front);
        assert_eq!(said.recv().await, Some(Down::Event(error.clone())));
        let standing = matches!(
            said.recv().await,
            Some(Down::Standing {
                standing: Standing::SignedOut { .. },
                ..
            })
        );
        assert_eq!(standing, tells, "{profile} {provider}");
    }
}

#[tokio::test]
async fn a_look_lists_profiles_and_what_is_wrong_with_them() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text);
    write("config.toml", "")?;
    write(
        "keyed.config.toml",
        "model = \"m\"\nmodel_provider = \"own\"\n[model_providers.own]\nname = \"own\"\n\
         base_url = \"http://127.0.0.1:1/v1\"\nenv_key = \"SKEL_TEST_NO_SUCH_KEY\"\n",
    )?;
    // The provider says what is to be confirmed, and the name does not.
    write("claude.config.toml", "model = \"m\"\n")?;
    let claude = include_str!("../../../docs/skel/claude.config.toml");
    write("opus.config.toml", claude)?;
    let chatgpt = include_str!("../../../docs/skel/chatgpt.config.toml");
    write("plan.config.toml", chatgpt)?;
    write("broken.config.toml", "model = [")?;
    write("not a name.config.toml", "")?;
    write("notes.toml", "")?;
    std::fs::create_dir(folder.path().join("folder.config.toml"))?;
    let home = AbsolutePathBuf::from_absolute_path(folder.path())?;
    let found = look(&home, None, 5).await?;
    let told = |own: &Profile| (own.name.clone(), own.confirms, own.fault.is_some());
    assert_eq!(
        found.profiles.iter().map(told).collect::<Vec<_>>(),
        [
            ("broken".into(), Confirms::Nothing, true),
            ("claude".into(), Confirms::Nothing, false),
            ("keyed".into(), Confirms::Nothing, false),
            ("opus".into(), Confirms::TeamCredits, false),
            ("plan".into(), Confirms::ChatgptAccount, false),
        ]
    );
    assert_eq!(found.profiles[2].provider.as_deref(), Some("own"));
    assert_eq!(
        found.profiles[2].key.as_deref(),
        Some("SKEL_TEST_NO_SUCH_KEY")
    );
    // What there is a profile for is offered no more.
    let offers = [
        window::Service::Antigravity,
        window::Service::Deepseek,
        window::Service::Openrouter,
        window::Service::Other,
    ];
    assert_eq!(found.offers, offers);
    assert!(found.sessions.is_empty() && !found.more);
    let gone = Arc::new(AtomicBool::new(false));
    let none = HashSet::new();
    let missing = Standing::None {
        missing: Some("SKEL_TEST_NO_SUCH_KEY".into()),
        saved: false,
    };
    assert_eq!(standing(&home, "keyed", &none, gone.clone()).await, missing);
    for unknown in ["broken", "not a name", "../keyed"] {
        let own = standing(&home, unknown, &none, gone.clone()).await;
        assert!(
            matches!(own, Standing::Unknown { .. }),
            "{unknown}: {own:?}"
        );
    }
    // A key goes where the next engine reads it, and only for a profile that wants one.
    assert!(save_key(&home, "claude", "sk-1").await.is_err());
    let saved = save_key(&home, "keyed", "sk-1").await?;
    let there = Standing::None {
        missing: None,
        saved: true,
    };
    assert_eq!(saved, there);
    assert_eq!(standing(&home, "keyed", &none, gone.clone()).await, there);
    let env = std::fs::read_to_string(folder.path().join(".env"))?;
    assert_eq!(env, "SKEL_TEST_NO_SUCH_KEY='sk-1'\n");
    // Nor is there anything to sign in to or out of.
    assert!(sign_in(&home, "keyed", gone.clone()).await.is_err());
    assert!(
        sign_out(&home, "keyed", Confirms::Nothing, None)
            .await
            .is_err()
    );
    // It is removed from there, and only once.
    let key = "SKEL_TEST_NO_SUCH_KEY";
    assert!(forget_key(&home, "claude", key).await.is_err());
    // The person was asked about something else than the profile names now.
    assert!(forget_key(&home, "keyed", "OTHER").await.is_err());
    for (name, login) in [
        ("plan", Confirms::TeamCredits),
        ("keyed", Confirms::TeamCredits),
    ] {
        let why = sign_out(&home, name, login, None).await.unwrap_err();
        assert_eq!(why.to_string(), CHANGED, "{name}");
    }
    assert_eq!(forget_key(&home, "keyed", key).await?, None);
    assert_eq!(std::fs::read_to_string(folder.path().join(".env"))?, "");
    assert!(forget_key(&home, "keyed", key).await.is_err());
    assert_eq!(standing(&home, "keyed", &none, gone.clone()).await, missing);
    // The size of the context goes into the profile, beside what the person wrote there.
    let file = folder.path().join("keyed.config.toml");
    let before = std::fs::read_to_string(&file)?;
    std::fs::write(&file, format!("# mine\n{before}"))?;
    let size = |model: &'static str, tokens| save_size(&home, "keyed", model, tokens);
    for (model, tokens) in [("other", 32_768), ("m", 0), ("m", i64::MAX)] {
        assert!(size(model, tokens).await.is_err(), "{model} {tokens}");
    }
    size("m", 32_768).await?;
    size("m", 65_536).await?;
    let after = std::fs::read_to_string(&file)?;
    assert!(after.starts_with("# mine\n") && after.contains("model_context_window = 65536"));
    assert!(!after.contains("32768") && after.contains("SKEL_TEST_NO_SUCH_KEY"));
    // No login was ever made, and to ask makes none.
    let own = standing(&home, "plan", &none, gone).await;
    assert!(matches!(own, Standing::SignedOut { .. }), "{own:?}");
    assert!(!folder.path().join("chatgpt-auth").exists());
    Ok(())
}

#[tokio::test]
async fn only_the_answer_that_names_a_panel_loads_it() {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join("extensions/panel/p");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("panel.js"), "return []").unwrap();
    // The person answers in one session after the other, by these requests.
    let begins = |requests: fn(&skel_events::Ask) -> Vec<Request>| {
        let (say, said) = mpsc::unbounded_channel();
        let (window, ups) = window([]);
        let mut front = Front::new(ups, Downs(say), "p");
        front.home = AbsolutePathBuf::from_absolute_path(home.path()).ok();
        let run = front.run.clone();
        let (to_the_turn, turn) = mpsc::unbounded_channel();
        front.open(Session::default(), None, move |request| {
            let _ = to_the_turn.send(request);
        });
        async move {
            let (mut said, mut turn) = (said, turn);
            assert!(matches!(said.try_recv(), Ok(Down::Opened { .. })));
            let Ok(Down::Event(Event::Ask(ask))) = said.try_recv() else {
                panic!("no question");
            };
            for request in requests(&ask) {
                let run = run.clone();
                window.send(Up::Do { run, request }).unwrap();
            }
            drop(window);
            let mut heard = vec![];
            while let Some(request) = turn.recv().await {
                heard.push(request);
            }
            drop(front);
            (heard, said.recv().await)
        }
    };
    // An answer to a command goes on to the turn, and one about another extension to whoever asked.
    let other = |ask: &skel_events::Ask| {
        let mut command = ask.clone();
        command.subject = skel_events::Subject::Command("ls".into());
        let (id, digest) = (1, "d".to_string());
        let allow = true;
        vec![
            command.answer(allow, false, None),
            Request::Extension { id, digest, allow },
        ]
    };
    let (heard, told) = begins(other).await;
    assert!(
        matches!(
            &heard[..],
            [
                Request::Answer { .. },
                Request::Extension { id: 1, .. },
                Request::Lost
            ]
        ),
        "{heard:?}"
    );
    assert_eq!(told, None);
    let (heard, told) = begins(|ask| vec![ask.answer(false, false, None)]).await;
    assert_eq!((heard, told), (vec![Request::Lost], None));
    assert!(!home.path().join("extension-approvals").exists());
    let (heard, told) = begins(|ask| vec![ask.answer(true, false, None)]).await;
    assert_eq!(heard, [Request::Lost]);
    assert!(
        matches!(&told, Some(Down::Panel(panel)) if panel.script == "return []"),
        "{told:?}"
    );
}
