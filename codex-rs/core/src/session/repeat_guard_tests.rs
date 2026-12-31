use super::RepeatGuard;
use super::call_in_text;
use super::fingerprint;
use super::sleeps;
use super::waits;
use codex_protocol::models::ResponseItem;
use pretty_assertions::assert_eq;

fn output(text: &str) -> ResponseItem {
    serde_json::from_value(serde_json::json!({
        "type": "function_call_output", "call_id": "a", "output": text
    }))
    .unwrap()
}

/// Makes the calls, each with its result, and says of each what the guard did:
/// nothing, `w`arned or `r`efused.
fn made(guard: &mut RepeatGuard, calls: &[(&str, &str)]) -> String {
    calls
        .iter()
        .map(|(call, result)| {
            if guard.refuse(call).is_some() {
                'r'
            } else if guard.note((*call).to_string(), &output(result)).is_some() {
                'w'
            } else {
                '.'
            }
        })
        .collect()
}

#[test]
fn the_third_time_warns_and_the_sixth_is_refused() {
    let mut guard = RepeatGuard::default();
    assert_eq!(made(&mut guard, &[("test", "ok"); 8]), "..wwwrrr");
    // Something else runs, and after it the same call does again.
    assert_eq!(made(&mut guard, &[("read", "text"), ("test", "ok")]), "..");
}

#[test]
fn a_round_of_several_calls_is_a_loop_too() {
    let round = [("a", "1"), ("b", "2"), ("c", "3")];
    let mut guard = RepeatGuard::default();
    assert_eq!(made(&mut guard, &round.repeat(6)), "........wwwwwwwrrr");
    let long: Vec<String> = (0..9).map(|n| n.to_string()).collect();
    let long: Vec<_> = long.iter().map(|call| (call.as_str(), "x")).collect();
    // More than the guard takes for one round.
    let told = made(&mut RepeatGuard::default(), &long.repeat(7));
    assert_eq!(told, ".".repeat(63));
    let told = made(&mut RepeatGuard::default(), &long[..8].repeat(6));
    assert!(told.ends_with(&"r".repeat(8)), "{told}");
}

#[test]
fn another_result_or_a_change_between_is_no_loop() {
    let results: Vec<String> = (0..12).map(|n| format!("{n} left")).collect();
    let calls: Vec<_> = results.iter().map(|own| ("count", own.as_str())).collect();
    assert_eq!(made(&mut RepeatGuard::default(), &calls), ".".repeat(12));

    // The test fails the same way after each edit by a command.
    let edits: Vec<String> = (0..8).map(|n| format!("sed {n}")).collect();
    let calls: Vec<_> = edits
        .iter()
        .flat_map(|edit| [(edit.as_str(), ""), ("test", "failed")])
        .collect();
    assert_eq!(made(&mut RepeatGuard::default(), &calls), ".".repeat(16));

    // And after each patch that applied. Every patch is another one.
    let patches: Vec<String> = (0..8).map(|n| format!("patch {n}")).collect();
    let calls: Vec<_> = patches
        .iter()
        .flat_map(|patch| [("test", "failed"), ("test", "failed"), (patch, "applied")])
        .collect();
    assert_eq!(made(&mut RepeatGuard::default(), &calls), ".".repeat(24));
}

#[test]
fn the_same_patch_that_keeps_applying_is_a_loop() {
    let round = [("patch", "applied"), ("test", "failed")];
    let mut guard = RepeatGuard::default();
    assert_eq!(made(&mut guard, &round.repeat(6)), ".....wwwwwrr");
    // With another result around it, it is none.
    let results: Vec<String> = (0..6).map(|n| format!("{n} failed")).collect();
    let calls: Vec<_> = results
        .iter()
        .flat_map(|result| [("patch", "applied"), ("test", result)])
        .collect();
    assert_eq!(made(&mut RepeatGuard::default(), &calls), ".".repeat(12));
}

#[test]
fn a_wait_between_two_calls_starts_the_count_again() {
    let mut guard = RepeatGuard::default();
    for _ in 0..12 {
        assert_eq!(made(&mut guard, &[("poll", "in progress"); 2]), "..");
        guard.waited();
    }
    // Once nothing waits any more, it is a loop like any other.
    assert_eq!(made(&mut guard, &[("poll", "in progress"); 7]), "..wwwrr");
}

#[test]
fn the_model_is_told_what_is_true_and_what_it_can_do() {
    let mut guard = RepeatGuard::default();
    let note = |guard: &mut RepeatGuard| guard.note("bench".into(), &output("took 12 ms"));
    let warnings = [(); 5].map(|()| note(&mut guard));
    assert_eq!(warnings[1], None);
    assert_eq!(
        warnings[2].as_deref(),
        Some(
            "[This call was made 3 times in a row with the same result, apart from times and \
             IDs. Do not repeat it. Use what the results say, try something else, or tell the user \
             what is in the way. To wait for something, run `sleep` with a number of seconds \
             first. To run something several times on purpose, put a loop in one command.]"
        )
    );
    let refusal = |refused: &str| {
        format!(
            "not run: it was made 5 times with the same result, and calls like it have been \
             refused {refused}. Do something else: use what the results say, or tell the user \
             what is in the way. After other work it runs again. 3 steps in a row with nothing \
             but such calls end the turn."
        )
    };
    assert_eq!(guard.refuse("bench"), Some(refusal("once")));
    assert_eq!(guard.refuse("bench"), Some(refusal("2 times")));
    // As it says, other work lets it run again.
    guard.note("read".into(), &output("text"));
    assert_eq!(guard.refuse("bench"), None);
}

#[test]
fn how_long_it_took_makes_no_other_result() {
    let same = |one: &str, other: &str| fingerprint(&output(one)) == fingerprint(&output(other));
    assert!(same(
        "Chunk ID: a1b2c3\nWall time: 0.0123 seconds\n5 passed in 0.02s",
        "Chunk ID: d4e5f6\nWall time: 1.5000 seconds\n5 passed in 1.31s"
    ));
    assert!(!same("5 passed in 0.02s", "6 passed in 0.02s"));
    assert!(!same("1 item", "2 items"));
}

/// What programs print anew each time, though nothing else changed.
const ANEW: [(&str, &str); 17] = [
    (
        "2026-12-31T10:06:02.123Z ERROR refused",
        "2026-12-31T10:06:09.7Z ERROR refused",
    ),
    ("[10:06:02] build failed", "[10:07:41] build failed"),
    ("Dec 31 10:06 out.log", "Dec 31 10:07 out.log"),
    ("2026-12-31 10:06 +0100", "2026-12-31 10:07 +0100"),
    ("at 9:59 PM: refused", "at 10:01 PM: refused"),
    ("backup-20261231T100602Z.tar", "backup-20261231T100709Z.tar"),
    (
        r#"{"ts":1798711562,"ok":false}"#,
        r#"{"ts":1798711569,"ok":false}"#,
    ),
    (
        "request 3f0c1b52-7d0e-4c1b-9a51-0d6c1c2f7a10 failed",
        "request 91b2a7de-0c3f-4e55-8a0b-5a7f0e9d3c21 failed",
    ),
    ("[main 1a2b3c4] Fix", "[main 9f8e7d6] Fix"),
    (
        "request_id: req_011CUq4Zk9sVh2Lx8mTqR7bN",
        "request_id: req_011CUr7Ab3dWf5My1nPwS2cK",
    ),
    ("<Server at 0x7f3a5c1d2e80>", "<Server at 0x7f9b0e4f6a10>"),
    (
        "thread 'main' (41250) panicked at src/a.rs:3:5",
        "thread 'main' (41377) panicked at src/a.rs:3:5",
    ),
    ("no file /tmp/.tmpAb3dEf/x", "no file /tmp/.tmpQz9xYw/x"),
    ("done in 1m30s", "done in 1m32.5s"),
    ("t=1798711562.25", "t=1798711569.5"),
    (r#"{"request_id": "req-1", "ok": false}"#, r#"{"request_id": "req-2", "ok": false}"#),
    ("X-Request-Id: 7\nrefused", "X-Request-Id: 8\nrefused"),
];

#[test]
fn a_loop_whose_results_have_a_new_time_or_id_in_them_is_still_one() {
    for (one, other) in ANEW {
        let calls = [("test", one), ("test", other)].repeat(3);
        assert_eq!(made(&mut RepeatGuard::default(), &calls), "..wwwr", "{one}");
    }
}

#[test]
fn what_tells_of_progress_is_no_time_and_no_id() {
    for (one, other) in [
        // Where the error is, and how much is left.
        ("src/main.rs:12:34: error", "src/main.rs:15:20: error"),
        ("error at 12:34", "error at 15:20"),
        ("1048576 bytes left", "1040384 bytes left"),
        ("step 41250", "step 41377"),
        // A day does not pass between two calls. It is what was asked for.
        ("report of 2026-12-30", "report of 2026-12-31"),
        ("version 1.2.3", "version 1.2.4"),
        (
            "test_parses_the_header_2 failed",
            "test_parses_the_header_3 failed",
        ),
        ("0x10", "0x20"),
        ("id: 7", "id: 8"),
        ("getUserByIdFromCache2 failed", "getUserByIdFromCache3 failed"),
        ("2048000000000 bytes", "2047000000000 bytes"),
        ("1798000000 bytes", "1799000000 bytes"),
        ("loss 1.2345678e-05", "loss 1.9876543e-05"),
        ("wrote 0x0012000 of it", "wrote 0x0090000 of it"),
        ("copied 1048576b", "copied 9048576b"),
        ("total 100000000000000000001", "total 100000000000000000002"),
        ("10.0.0.12", "10.0.0.13"),
        ("it was defaced", "it was effaced"),
    ] {
        assert_ne!(
            fingerprint(&output(one)),
            fingerprint(&output(other)),
            "{one}"
        );
    }
}

#[test]
fn waiting_is_no_loop() {
    assert!(waits("wait_command", "{}"));
    assert!(waits(
        "exec_command",
        r#"{"cmd":"sleep 30 && gh run view 1"}"#
    ));
    assert!(waits(
        "exec_command",
        r#"{"cmd":"while true; do sleep 1; done"}"#
    ));
    for command in [
        "sleep 0.5",
        "sleep .5; make",
        "curl -f localhost\nsleep 2",
        "make & sleep 1m",
        "(sleep 5; cat log)",
        "until curl -f localhost; do sleep 1; done",
        "while sleep 5; do cat log; done",
        "timeout 60 bash -c 'sleep 5; cat log'",
        "bash -lc \"sleep 5\"",
        "bash -euo pipefail -c 'sleep 5; make'",
        "sh -ec 'sleep 5'",
    ] {
        assert!(sleeps(command), "{command}");
    }
    // The word is there, but nothing sleeps.
    for command in [
        "grep -rn sleep src",
        "grep -rn 'sleep 5' src",
        "grep -c 'sleep 5' run.sh",
        "cat docs/sleep.md",
        "man sleep",
        "echo sleep 5",
        "sleep --help",
        "nosleep 5",
        "python3 sleep 5",
    ] {
        assert!(!sleeps(command), "{command}");
    }
    assert!(!waits("exec_command", r#"{"cmd":"cat docs/sleep.md"}"#));
    assert!(!waits("exec_command", r#"{"cmd":"tr"#));
    assert!(!waits("read", r#"{"path":"sleep"}"#));
}

#[test]
fn the_turn_stops_once_refusing_does_not_help() {
    let mut guard = RepeatGuard::default();
    assert_eq!([(); 3].map(|()| guard.step(1, 1)), [false, false, true]);

    // One call that runs between the refused ones is no way around it.
    let mut guard = RepeatGuard::default();
    let steps = [1, 0, 1, 0, 1, 0, 1];
    assert_eq!(
        steps.map(|refused| guard.step(1, refused)),
        [false, false, false, false, false, false, true]
    );

    // Two of them are.
    let mut guard = RepeatGuard::default();
    for _ in 0..5 {
        assert!(
            ![1, 0, 0]
                .map(|refused| guard.step(1, refused))
                .contains(&true)
        );
    }
    // A step in which some calls ran is not refused as a whole.
    let mut guard = RepeatGuard::default();
    assert_eq!([(); 3].map(|()| guard.step(2, 1)), [false; 3]);
}

#[test]
fn only_a_call_that_ends_the_answer_counts_as_one_in_its_text() {
    let called = |text: &str| call_in_text(text, ["read", "exec_command"].into_iter());
    for (text, tool) in [
        (
            "I will look.\n<tool_call>\n{\"name\": \"read\", \"arguments\": {}}\n</tool_call>",
            "read",
        ),
        (
            "<function=exec_command>\n<parameter=cmd>read x</parameter>\n</function>\n</tool_call>",
            "exec_command",
        ),
        ("[TOOL_CALLS]exec_command{\"cmd\":\"ls\"}", "exec_command"),
        // The end of it is missing, and so are words after it.
        ("<tool_call>{\"name\": \"read\"", "read"),
        ("  <invoke name=\"read\"></invoke>\n", "read"),
    ] {
        assert_eq!(called(text), Some(tool), "{text}");
    }
    for text in [
        "Done.",
        "",
        "Call read to see it.",
        // Said about, shown in code, followed by words, or of no tool there is.
        "Models write <tool_call>read</tool_call>",
        "```\n<tool_call>read</tool_call>\n```",
        "<tool_call>read</tool_call>\nThat is how it looks.",
        "<tool_call>{\"name\": \"web_search\"}</tool_call>",
        "<tool_call>{\"name\": \"read_file\"}</tool_call>",
    ] {
        assert_eq!(called(text), None, "{text}");
    }
}
