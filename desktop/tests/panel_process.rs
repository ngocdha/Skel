//! Runs of a panel's script as the window starts them, with what a script could do to the program that
//! runs it.

use std::io::Read as _;
use std::io::Write as _;
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Child;
use std::process::Command;
use std::process::ExitStatus;
use std::process::Stdio;
use std::time::Duration;
use std::time::Instant;

use serde_json::Value;
use serde_json::json;

/// The panel that comes with Skel.
const USAGE: &str = include_str!("../panels/usage/panel.js");

/// How a run went.
struct Ran {
    /// What the script returned, or why it did not. `None` where the process was ended.
    said: Option<Result<Value, String>>,
    /// The signal that ended it.
    signal: Option<i32>,
    took: Duration,
    /// The most memory it had at once, in megabytes.
    peak: i64,
}

/// The program as the window starts it.
fn program() -> Command {
    let mut own = Command::new(env!("CARGO_BIN_EXE_skel-panel"));
    own.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    own
}

/// Starts a run and hands it its input.
fn start(mut program: Command, script: &str, sees: &Value) -> Child {
    let mut process = program.spawn().unwrap();
    let input = json!({ "script": script, "sees": sees }).to_string();
    let mut to = process.stdin.take().unwrap();
    to.write_all(input.as_bytes()).unwrap();
    process
}

// It is waited for by the call that tells its memory too.
#[allow(clippy::zombie_processes)]
fn run(script: &str, sees: &Value) -> Ran {
    let began = Instant::now();
    let mut process = start(program(), script, sees);
    let mut said = String::new();
    let mut from = process.stdout.take().unwrap();
    from.read_to_string(&mut said).unwrap();
    // SAFETY: the process is this test's own child, which nothing else waits for, and both structs
    // are filled before they are read.
    let (used, status) = unsafe {
        let mut used: libc::rusage = std::mem::zeroed();
        let (pid, mut status) = (i32::try_from(process.id()).unwrap(), 0);
        assert_eq!(libc::wait4(pid, &mut status, 0, &mut used), pid);
        (used, ExitStatus::from_raw(status))
    };
    Ran {
        said: serde_json::from_str(&said).ok(),
        signal: status.signal(),
        took: began.elapsed(),
        // In kilobytes, and on macOS in bytes.
        peak: used.ru_maxrss
            / if cfg!(target_os = "macos") {
                1 << 20
            } else {
                1024
            },
    }
}

/// Why `script` returned nothing.
fn fails(script: &str) -> String {
    match run(script, &json!(1)).said {
        Some(Err(why)) => why,
        said => panic!("{script}: {said:?}"),
    }
}

#[test]
fn the_panel_that_comes_with_skel_shows_the_session() {
    let sees = json!({
        "tokens": { "input": 1_234_567, "cached": 1_000_000, "output": 34_567, "thinking": 200 },
        "context": { "used": 50_000, "limit": 200_000 },
        "used": { "requests": 10, "tokens": 1_269_134, "spend_usd": 0.0042 },
        "limits": { "requests": 40, "spend_usd": 2.5 },
    });
    let own = run(USAGE, &sees);
    let shown = json!([
        { "title": "Tokens" },
        { "row": ["Input", "1,234,567"] },
        { "row": ["from the cache", "81%"] },
        { "row": ["Output", "34,567"] },
        { "title": "Context" },
        { "row": ["50,000 of 200,000", "25%"] },
        { "bar": 0.25 },
        { "title": "Your limits" },
        { "row": ["Money", "$0.0042 of $2.50"] },
        { "bar": 0.0042 / 2.5 },
        { "row": ["Requests", "10 of 40"] },
        { "bar": 0.25 },
    ]);
    assert_eq!(own.said, Some(Ok(shown)));
    assert_eq!(own.signal, None);
    // A session that began just now, in a profile without limits and for a model of which nobody knows
    // how much it reads.
    let sees = json!({
        "tokens": { "input": 0, "cached": 0, "output": 0, "thinking": 0 },
        "context": { "used": 0, "limit": null },
        "used": { "tokens": 0 },
        "limits": {},
    });
    let Some(Ok(Value::Array(lines))) = run(USAGE, &sees).said else {
        panic!("no lines");
    };
    let last = lines.last().unwrap()["text"].as_str().unwrap();
    assert!(
        lines.len() == 6 && last.starts_with("None is set."),
        "{lines:?}"
    );
}

#[test]
fn the_example_of_the_guide_runs_with_a_limit_and_without() {
    let guide = include_str!("../../docs/skel/desktop.md");
    let (_, example) = guide.split_once("```js\n").unwrap();
    let (example, _) = example.split_once("```").unwrap();
    let title = json!({ "title": "Context" });
    for (limit, rest) in [
        (
            json!(1000),
            vec![
                json!({ "row": ["Tokens", "250 of 1000"] }),
                json!({ "bar": 0.25 }),
            ],
        ),
        (Value::Null, vec![json!({ "row": ["Tokens", "250"] })]),
    ] {
        let sees = json!({ "context": { "used": 250, "limit": limit } });
        let shown = [vec![title.clone()], rest].concat();
        assert_eq!(run(example, &sees).said, Some(Ok(Value::Array(shown))));
    }
}

#[test]
fn a_script_that_fails_says_why_and_where() {
    for (script, why) in [
        ("", "Code cannot be empty."),
        (
            "const a = 1;\nreturn b;",
            "Unknown identifier 'b'. (line 2, column 8)",
        ),
        ("return 1 +", "SyntaxError"),
        ("throw new Error('x\\ny')", "Error: x (line 1, column 7)"),
        // Whatever is thrown is a failure.
        ("throw undefined", "Uncaught undefined"),
        ("throw null", "Uncaught null"),
        ("throw 'words'", "Uncaught words"),
        ("await (async () => { throw 1 })()", "Uncaught 1"),
        ("return 5n", "BigInt"),
        ("return 'x'.repeat(20000)", "it returned more than 16 KB"),
        ("while (true) {}", "it ran for more than 50 ms"),
        // It comes to an end, but too late.
        (
            "/^(a|a)*b$/.test('a'.repeat(22)); return []",
            "it ran for more than 50 ms",
        ),
        (
            "const a = []; while (true) a.push(Array(100).fill(0))",
            "it used more than 8 MB",
        ),
        ("const f = () => f() + 1; return f()", "Maximum call stack"),
        ("await new Promise(() => {})", "never settle"),
    ] {
        let told = fails(script);
        assert!(told.contains(why), "{script}: {told}");
        assert!(!told.contains('\n') && told.len() < 300, "{told}");
    }
    assert!(fails(&format!("throw 'x'.repeat({})", 1 << 20)).len() < 300);
    // Without the right to see the session there is no such name.
    let none = run("return session", &Value::Null).said;
    assert!(none.is_some_and(|own| own.unwrap_err().contains("Unknown identifier 'session'")));
}

#[test]
fn a_script_reaches_nothing_but_its_value() {
    let names = [
        "process",
        "fetch",
        "XMLHttpRequest",
        "WebSocket",
        "Worker",
        "WebAssembly",
        "Deno",
        "Bun",
        "module",
        "globalThis",
        "window",
        "document",
        "Proxy",
        "Reflect",
        "eval",
        "performance",
        "setTimeout",
        "setInterval",
        "setImmediate",
        "queueMicrotask",
        "requestAnimationFrame",
        "SharedArrayBuffer",
        "Atomics",
        "AbortSignal",
        "task",
        "Intl",
    ];
    for name in names {
        let own = run(&format!("return typeof {name}"), &json!(1)).said;
        assert_eq!(own, Some(Ok(json!("undefined"))), "{name}");
    }
    for (script, why) in [
        ("return Date.now()", "a panel has no clock"),
        ("return new Date()", "a panel has no clock"),
        ("return Math.random()", "a panel has no random numbers"),
        (
            "return crypto.randomUUID()",
            "a panel has no random numbers",
        ),
        ("return require('fs')", "Cannot import"),
        ("import fs from 'fs'; return 1", "Cannot import"),
        ("return await import('fs')", ""),
        ("return Function('return 1')()", "not supported"),
        (
            "return (() => 1).constructor('return 1')()",
            "not supported",
        ),
        ("session = 2", "Cannot assign"),
    ] {
        let told = fails(script);
        assert!(told.contains(why), "{script}: {told}");
    }
}

#[test]
fn a_run_keeps_nothing_open_that_the_window_had() {
    let (mut from, to) = std::io::pipe().unwrap();
    let mut program = program();
    let own = to.as_raw_fd();
    // SAFETY: it takes numbers, in the new process alone. That one has this open too.
    unsafe {
        program.pre_exec(move || {
            libc::fcntl(own, libc::F_SETFD, 0);
            Ok(())
        });
    }
    let mut process = start(program, "/^(a|a)*b$/.test('a'.repeat(60))", &json!(1));
    drop(to);
    // It ends once nobody has it open.
    assert_eq!(from.read(&mut [0]).unwrap(), 0);
    // The script still ran by then, or something else would have ended it before this.
    let pid = i32::try_from(process.id()).unwrap();
    // SAFETY: it takes numbers, and nobody waited for this child yet.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let ended = process.wait().unwrap().signal();
    assert_eq!(ended, Some(libc::SIGTERM), "it had it open to its end");
}

/// A program that started at the same moment can have inherited the other end of its input.
#[test]
fn a_run_does_not_wait_for_the_end_of_its_input() {
    let mut process = program().spawn().unwrap();
    let mut to = process.stdin.take().unwrap();
    let input = json!({ "script": "return session + 1", "sees": 1 }).to_string();
    to.write_all(input.as_bytes()).unwrap();
    let mut said = String::new();
    let mut from = process.stdout.take().unwrap();
    from.read_to_string(&mut said).unwrap();
    let said: Result<Value, String> = serde_json::from_str(&said).unwrap();
    assert_eq!(said, Ok(json!(2)));
    assert!(process.wait().unwrap().success());
    drop(to);
}

#[test]
fn a_run_ends_in_time_whatever_became_of_the_signal_for_that() {
    // Whoever started the window ignored it, or blocked it. The input never comes, so that nothing
    // else ends this.
    let ignored = || {
        // SAFETY: it takes numbers.
        unsafe { libc::signal(libc::SIGALRM, libc::SIG_IGN) };
        Ok(())
    };
    let blocked = || {
        // SAFETY: the set is filled before it is used, and outlives the call that takes it.
        unsafe {
            let mut own: libc::sigset_t = std::mem::zeroed();
            libc::sigfillset(&mut own);
            libc::sigprocmask(libc::SIG_BLOCK, &own, std::ptr::null_mut());
        }
        Ok(())
    };
    let runs = [ignored as fn() -> _, blocked].map(|before| {
        let mut program = program();
        // SAFETY: both only change signals of the new process.
        unsafe { program.pre_exec(before) };
        program.spawn().unwrap()
    });
    for mut process in runs {
        let end = Instant::now() + Duration::from_secs(10);
        while process.try_wait().unwrap().is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = process.kill();
        let ended = process.wait().unwrap().signal();
        assert_eq!(ended, Some(libc::SIGALRM));
    }
}

/// PsychoScript looks at its limits only now and then, and ends none of these in time. In the window
/// itself each would take the only thread for seconds or for good, or all of the memory.
#[test]
fn whatever_a_script_does_ends_soon_and_stays_small() {
    let hostile = [
        "/^(a|a)*b$/.test('a'.repeat(60))",
        "'a'.repeat(60).match('^(a|a)*b$')",
        "'a'.repeat(60).split(/^(a|a)*b$/)",
        "let n = 0; while (true) n += 'x'.repeat(3e6).length",
        "const s = 'x'.repeat(3e6); let n = 0; while (true) n += (s + 'y').length",
        "const a = Array(1000).fill('x'.repeat(3000)); while (true) a.join(',')",
        "const s = JSON.stringify(Array(60000).fill(1)); while (true) JSON.parse(s)",
        "const s = 'a=b&'.repeat(5e5); while (true) new URLSearchParams(s)",
        "const a = Array.from({ length: 1e5 }, (_, i) => 'k' + ((i * 7919) % 100003)); while (true) a.slice().sort()",
        "const s = 'é'.repeat(1e6); let n = 0; while (true) n += s.localeCompare(s + 'x')",
        "const a = Array(5e5).fill('x'); let n = 0; while (true) n += a.includes('y')",
        "const b = new Uint8Array(7e6); while (true) b.slice().reverse()",
        "while (true) structuredClone(Array(4e4).fill({}))",
    ];
    let runs = hostile.map(|script| {
        std::thread::spawn(move || {
            let own = run(script, &json!(1));
            assert!(!matches!(own.said, Some(Ok(_))), "{script} came to an end");
            assert!(
                own.took < Duration::from_secs(4),
                "{script}: {:?}",
                own.took
            );
            assert!(own.peak < 160, "{script}: {} MB", own.peak);
            println!("{:5} ms {:4} MB  {script}", own.took.as_millis(), own.peak);
        })
    });
    for own in runs {
        own.join().unwrap();
    }
    // Rust ends a program that gets no more memory by a signal to itself, which the window has words
    // for. On macOS that signal would leave a report behind, and another one stands for it.
    let own = run(hostile[3], &json!(1));
    let signal = match cfg!(target_os = "macos") {
        true => libc::SIGUSR1,
        false => libc::SIGABRT,
    };
    assert_eq!(own.signal, Some(signal), "{}", hostile[3]);
}
