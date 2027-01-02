//! Unit tests for `--ssh` host validation, shell quoting, and remote session command construction (`ssh.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::os::unix::process::ExitStatusExt;

use super::*;

fn remote() -> Remote {
    Remote {
        host: "me@box".into(),
        profile: Some("deepseek".into()),
        ..Remote::default()
    }
}

fn ids() -> (ThreadId, Uuid) {
    let thread = ThreadId::from_string("01a2a86d-a56f-7eb0-94ef-e2dcfc594e04").unwrap();
    (thread, Uuid::nil())
}

#[test]
fn a_host_is_no_option() {
    for host in ["box", "me@box", "ssh://me@box:22", "10.0.0.1"] {
        known(host).unwrap();
    }
    for host in ["", "-oProxyCommand=x", "-", "a b", "a\nb", "a\x1b"] {
        assert!(known(host).is_err(), "{host:?}");
    }
}

#[test]
fn every_shell_reads_a_word_back_whole() {
    let words = [
        "",
        " ",
        "plain/Path_1.x",
        "it's",
        "a\\",
        "\\'",
        "a\\ dir!",
        "$HOME",
        "`id`",
        "$(id)",
        "\"",
        "*",
        "~",
        "~/x",
        "a;b",
        "#x",
        "{a,b}",
        "=ls",
        "^x",
        "%self",
        "-x",
        "!!",
        "'\\''!",
        "dự án",
        "a&b|c>d<e",
        "[x]",
        "(x)",
        "a=b",
        "100%",
        "\\",
        "'",
        "!",
    ];
    assert_eq!(quoted("plain/Path_1.x").unwrap(), "plain/Path_1.x");
    assert!(quoted("a\nb").is_err() && quoted("a\0").is_err());
    let all: Vec<String> = words.iter().map(|word| quoted(word).unwrap()).collect();
    // With `exec`, as the command for a session has it.
    let line = format!("exec /usr/bin/env printf '%s|' {}", all.join(" "));
    let expected: String = words.iter().map(|word| format!("{word}|")).collect();
    let mut tried = 0;
    for shell in ["sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh"] {
        let run = std::process::Command::new(shell)
            .args(["-c", &line])
            .output();
        // Those that are installed here.
        let Ok(run) = run else {
            continue;
        };
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{shell}");
        tried += 1;
    }
    assert!(tried > 0);
    // The text that looks for Skel stays one plain quoted word.
    assert_eq!(quoted(FIND).unwrap(), format!("'{FIND}'"));
}

#[test]
fn the_command_names_the_same_session_each_time() {
    let (thread, visitor) = ids();
    let of = |remote: &Remote, visit| {
        let words = remote.arguments(thread, visitor, visit).unwrap();
        words.join(" ")
    };
    let common =
        format!("--detachable --profile=deepseek --visitor={visitor} --visit=1 --via=me@box");
    let new = remote();
    assert_eq!(of(&new, 1), format!("{common} --session-id={thread}"));
    assert_eq!(of(&new, 7), of(&new, 1).replace("visit=1", "visit=7"));
    let whole = Remote {
        cd: Some("-odd dir".into()),
        worktree: Some("fix".into()),
        codex_defaults: true,
        team_credits_disabled: true,
        chatgpt_account: Some("l".into()),
        ..remote()
    };
    assert_eq!(
        of(&whole, 1),
        format!(
            "{common} --cd=-odd dir --worktree=fix --codex-defaults \
             --verified-team-credits-disabled \
             --verified-chatgpt-account=l --session-id={thread}"
        )
    );
    // The person has to say again what they checked.
    let again = whole.again(thread);
    assert!(again.contains(" --verified-credits-disabled "), "{again}");
    assert!(again.contains(" --codex-defaults "), "{again}");
    // Another terminal that has it by now keeps it from a connection made again.
    let named = Remote {
        resume: Resume::Thread(thread),
        take_over: true,
        ..remote()
    };
    let resumed = format!("{common} --session-id={thread} resume");
    assert_eq!(of(&named, 1), format!("{resumed} --take-over {thread}"));
    // The session itself lets a visitor take it over only once.
    assert!(of(&named, 2).ends_with(&format!(" --take-over {thread}")));
    // The other machine remembers for this visitor which one was the latest.
    let latest = Remote {
        resume: Resume::Latest,
        ..remote()
    };
    assert_eq!(of(&latest, 1), format!("{common} resume"));
    assert_eq!(
        latest.again(thread),
        "skel --ssh me@box --profile deepseek resume"
    );
    let latest = Remote {
        cd: Some("a b".into()),
        worktree: Some("fix".into()),
        ..latest
    };
    assert_eq!(
        latest.again(thread),
        "skel --ssh me@box --profile deepseek --cd 'a b' --worktree fix resume"
    );
    let again = format!("skel --ssh me@box --profile deepseek resume {thread}");
    assert_eq!(new.again(thread), again);
    // Without a profile the Skel there takes one, as it would for a person at that machine.
    let unnamed = Remote {
        profile: None,
        ..remote()
    };
    assert_eq!(
        of(&unnamed, 1),
        format!("{common} --session-id={thread}").replace(" --profile=deepseek", "")
    );
    assert_eq!(
        unnamed.again(thread),
        format!("skel --ssh me@box resume {thread}")
    );
    let command = new.command(thread, visitor, 1).unwrap();
    assert!(
        command.starts_with("exec /bin/sh -c 'trap \"exit 130\" INT; for skel in "),
        "{command}"
    );
}

#[test]
fn only_what_the_person_left_open_is_set() {
    let usual = "permitlocalcommand no\nserveraliveinterval 0\nconnecttimeout none\n\
        controlpath none\nsessiontype default\nstdinnull no\nforkafterauthentication no\n";
    let settings = Settings::read(usual);
    assert_eq!(
        settings.options(),
        [
            "RemoteCommand=none",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=4",
            "ConnectTimeout=20",
            "PermitLocalCommand=yes",
            "LocalCommand=/bin/sh -c 'touch \"$SKEL_SSH_REACHED\"'",
        ]
    );
    assert!(settings.tells() && !settings.shares());
    let own = "permitlocalcommand yes\nlocalcommand x\nserveraliveinterval 30\nconnecttimeout 5\n\
        controlpath /x/y\nsessiontype none\nstdinnull yes\n";
    let settings = Settings::read(own);
    assert_eq!(
        settings.options(),
        ["RemoteCommand=none", "SessionType=default", "StdinNull=no"]
    );
    assert!(!settings.tells() && settings.shares());
    assert_eq!(Settings::default().options(), ["RemoteCommand=none"]);
    // It may run a command, and names none.
    assert!(Settings::read("permitlocalcommand yes\n").tells());
    // A connection to share that would not notice a dead network is left alone.
    let shared = Settings::read("controlpath /x/y\nserveraliveinterval 0\n");
    assert!(!shared.shares() && shared.options().contains(&"ControlPath=none"));
}

#[test]
fn the_waits_grow_up_to_two_minutes() {
    let seconds: Vec<f32> = (1..=11).map(|failed| wait(failed).as_secs_f32()).collect();
    assert_eq!(
        seconds,
        [0.5, 1., 2., 4., 8., 16., 32., 64., 120., 120., 120.]
    );
    assert_eq!(wait(0), FIRST);
    assert_eq!(wait(u32::MAX), LONGEST);
}

#[test]
fn only_a_lost_connection_is_made_again() {
    let exited = |code| ExitStatus::from_raw(code << 8);
    let killed = ExitStatus::from_raw(2);
    for (status, reached, interrupted, expected) in [
        (exited(0), true, false, Verdict::Over(0)),
        (exited(3), true, false, Verdict::Over(3)),
        (exited(127), true, false, Verdict::Over(127)),
        (exited(255), true, false, Verdict::Lost),
        (exited(255), false, false, Verdict::Never),
        (exited(255), true, true, Verdict::Stopped),
        (killed, true, false, Verdict::Stopped),
    ] {
        assert_eq!(
            verdict(status, reached, interrupted),
            expected,
            "{status:?}"
        );
    }
    // No end of Skel's own looks like one of `ssh`.
    let ends = [
        Outcome::Denied.into(),
        Outcome::Cancelled.into(),
        anyhow::anyhow!("other"),
        crate::again(),
    ];
    for end in &ends {
        assert_ne!(i32::from(Exit::of(end).code), FAILED);
    }
}

#[test]
fn a_visitor_gets_the_session_that_was_chosen_first() {
    let home = tempfile::tempdir().unwrap();
    let (visitor, other) = (Uuid::new_v4(), Uuid::new_v4());
    let (first, second) = (ThreadId::new(), ThreadId::new());
    let of = |visitor, thread| chosen(home.path(), visitor, thread).unwrap();
    assert_eq!(of(visitor, None), None);
    assert_eq!(of(visitor, Some(first)), Some(first));
    assert_eq!(of(visitor, Some(second)), Some(first));
    assert_eq!(of(visitor, None), Some(first));
    assert_eq!(of(other, Some(second)), Some(second));
}

#[test]
fn a_visitor_is_known_to_the_processes_that_come_later() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("detached")).unwrap();
    let (visitor, other) = (Uuid::new_v4().to_string(), Uuid::new_v4().to_string());
    let of = |name: &str, visit| Visitor {
        name: name.into(),
        visit,
    };
    assert!(!was_let_in(home.path(), &visitor));
    assert!(!came_too_late(home.path(), &of(&visitor, 1)));
    remember_let_in(home.path(), &of(&visitor, 2));
    assert!(was_let_in(home.path(), &visitor));
    assert!(!was_let_in(home.path(), &other));
    // The connection before that one is lost, and the ones after it are not.
    for (own, visit, late) in [
        (&visitor, 1, true),
        (&visitor, 2, false),
        (&visitor, 3, false),
        (&other, 1, false),
    ] {
        assert_eq!(came_too_late(home.path(), &of(own, visit)), late, "{visit}");
    }
    // An earlier Skel wrote that they were let in, and no more.
    std::fs::write(home.path().join(format!("detached/{other}.in")), "").unwrap();
    assert!(!came_too_late(home.path(), &of(&other, 1)));
    // No name of a visitor is a path.
    remember_let_in(home.path(), &of("../out", 1));
    assert!(!home.path().join("out.in").exists());
}

#[test]
fn the_other_skel_is_asked_for_the_sessions_that_say_some_words() {
    let words = |find: Option<&str>| {
        let find = find.map(Into::into);
        listing("box", false, 5, find, Some("deepseek".into()), None).unwrap()
    };
    assert_eq!(
        words(None),
        [
            "--profile=deepseek",
            "--via=box",
            "sessions",
            "--most=5",
            "--all"
        ]
    );
    // In one word with its option, whatever it begins with.
    assert_eq!(words(Some("-x two")).last().unwrap(), "--find=-x two");
    assert_eq!(words(Some("-x two")).len(), 6);
    let here = listing("box", false, 5, Some("x".into()), None, Some("/a b".into())).unwrap();
    assert_eq!(
        here,
        ["--cd=/a b", "--via=box", "sessions", "--most=5", "--find=x"]
    );
    // The login shell there gets it as one word too.
    assert_eq!(
        quoted("--find=it's $HOME").unwrap(),
        r"'--find=it'\''s $HOME'"
    );
    assert!(quoted("--find=a\nb").is_err());
}

#[test]
fn a_skel_that_does_not_take_find_may_be_older() {
    let ended = |code: u8| anyhow::Error::from(Exit { code, error: None });
    let told = |looks: bool, code: u8| Exit::of(&older("me@box", looks, ended(code)));
    // The option was not known there.
    let exit = told(true, 2);
    assert_eq!(exit.code, 2);
    assert_eq!(
        exit.error.unwrap(),
        "the Skel on me@box did not accept --find; it may be older than this one"
    );
    // Anything else is as it was.
    assert_eq!(
        told(true, 1),
        Exit {
            code: 1,
            error: None
        }
    );
    assert_eq!(
        told(false, 2),
        Exit {
            code: 2,
            error: None
        }
    );
    let lost = older(
        "me@box",
        true,
        anyhow::anyhow!("could not list the sessions on me@box"),
    );
    assert_eq!(lost.to_string(), "could not list the sessions on me@box");
}
