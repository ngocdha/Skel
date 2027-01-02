//! Subprocess integration tests for the Antigravity (`agy`) session lifecycle (`session.rs`).
//!
//! Drives a scripted `agy` stand-in to verify isolated temp-home creation, `useG1Credits: false`,
//! Unix-socket tool bridging, and clean process teardown.

use super::*;
use codex_claude_code::session::Message;
use pretty_assertions::assert_eq;
use std::os::unix::fs::symlink;

/// A program that stands in for `agy`, as `case` wants it, and one that stands in for Skel's own
/// bridge.
fn fake(case: &str) -> (TempDir, Program) {
    let own = tempfile::tempdir().unwrap();
    let script = |name: &str, text: &str| {
        let path = own.path().join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    std::fs::write(own.path().join("case"), case).unwrap();
    let head = "#!/usr/bin/python3 -ISB\n";
    let path = script("agy", &format!("{head}{}", include_str!("fake.py")));
    let bridge = "import socket, sys, threading
at = socket.socket(socket.AF_UNIX); at.connect(sys.argv[2])
def back():
    for line in at.makefile('r'): print(line, end='', flush=True)
threading.Thread(target=back, daemon=True).start()
for line in sys.stdin: at.sendall(line.encode())
";
    let tools = script("tools", &format!("{head}{bridge}"));
    let folders = own.path().join("sessions");
    (
        own,
        Program {
            path,
            tools,
            folders,
        },
    )
}

fn request(more: &[Value]) -> Request {
    let mut messages = vec![
        json!({"role": "system", "content": "Be Skel"}),
        json!({"role": "user", "content": "Go"}),
    ];
    messages.extend_from_slice(more);
    let input = json!({"model": "gemini-4-neon", "effort": "low", "messages": messages, "tools": [
        {"function": {"name": "read", "description": "Read", "parameters": {"type": "object",
            "properties": {"path": {"type": "string"}}, "required": ["path"]}}}]});
    Request::read(&serde_json::to_vec(&input).unwrap()).unwrap()
}

fn step(live: &mut Session, request: &Request, stop: &AtomicBool) -> Result<Step> {
    live.step(request, stop, &|_, _| Ok(()), &mut |_| {})
}

#[test]
fn a_conversation_runs_through_the_process_and_leaves_nothing() {
    let (_own, program) = fake("plain");
    let stop = AtomicBool::new(false);
    let first = request(&[]);
    let mut live = Session::open(&program, &first, &stop).unwrap();
    let place = live._place.folder.path().to_path_buf();
    for path in [&program.folders, &place] {
        let mode = path.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700, "{}", path.display());
    }
    let one = step(&mut live, &first, &stop).unwrap();
    assert_eq!(one.text, "Reading. ");
    let id = &one.calls[0].id;
    let next = request(&[
        json!({"role": "assistant", "content": one.text, "tool_calls": [
            {"id": id, "function": {"name": "read", "arguments": one.calls[0].arguments.to_string()}}]}),
        json!({"role": "tool", "tool_call_id": id, "content": "1 + 1"}),
    ]);
    assert!(live.continues(&next));
    assert!(matches!(next.messages.last(), Some(Message::Tool { .. })));
    let two = step(&mut live, &next, &stop).unwrap();
    assert_eq!((two.text.as_str(), two.calls.len()), ("1 + 1|Go", 0));
    assert!(place.is_dir());
    drop(live);
    assert!(!place.exists());
}

/// A call comes over a socket and words over a pipe, so on a busy machine the call can be first.
#[test]
fn words_that_a_call_has_overtaken_still_come_before_it() {
    let (sends, lines) = mpsc::channel();
    let late = std::thread::spawn(move || {
        sends.send(From::Tools(0, b"next".to_vec())).unwrap();
        for words in ["Reading", ". "] {
            std::thread::sleep(Duration::from_millis(5));
            sends.send(From::Agy(words.into())).unwrap();
        }
        sends
    });
    let mut later = VecDeque::new();
    let said = said_before(&lines, &mut later);
    assert_eq!(said, [b"Reading".to_vec(), b". ".to_vec()]);
    assert!(matches!(later.pop_front(), Some(From::Tools(0, line)) if line == b"next"));
    assert!(later.is_empty());
    drop(late.join().unwrap());
}

#[test]
fn a_failure_says_which() {
    let stop = AtomicBool::new(false);
    let request = request(&[]);
    let old = Session::open(&fake("old").1, &request, &stop);
    // The folder of the program is gone by then, so it is made again for each.
    assert!(old.is_err());
    for (case, expected) in [
        ("foreign", FOREIGN),
        ("gone", "agy stopped"),
        ("limit", "the plan's quota is used up"),
    ] {
        let (_own, program) = fake(case);
        let mut live = Session::open(&program, &request, &stop).unwrap();
        let error = step(&mut live, &request, &stop).unwrap_err();
        assert_eq!(error.to_string(), expected, "{case}");
    }
    let (_own, program) = fake("old");
    let error = Session::open(&program, &request, &stop).err().unwrap();
    assert_eq!(error.to_string(), VERSION);
}

#[test]
fn a_stop_ends_a_process_that_says_nothing() {
    let (_own, program) = fake("stuck");
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let request = request(&[]);
    let mut live = Session::open(&program, &request, &stop).unwrap();
    let own = std::sync::Arc::clone(&stop);
    let asks = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        own.store(true, Ordering::SeqCst);
    });
    let error = step(&mut live, &request, &stop).unwrap_err();
    assert_eq!(error.to_string(), "interrupted");
    asks.join().unwrap();
}

#[test]
fn the_quota_is_read_and_a_signed_out_person_has_none() {
    let stop = AtomicBool::new(false);
    let (_own, program) = fake("plain");
    let own = quota(&program.path, &stop).unwrap();
    let week = own.week.unwrap();
    assert_eq!(week.left, 0.75);
    assert_eq!(week.resets_at.as_deref(), Some("2027-01-05T16:10:49Z"));
    assert_eq!(own.five_hours.unwrap().resets_at, None);
    let (_own, program) = fake("signed_out");
    let error = quota(&program.path, &stop).unwrap_err();
    assert_eq!(error.to_string(), SIGNED_OUT);
    assert!(read_quota(b"{}").is_err());
}

#[test]
fn agy_is_found_where_its_installer_puts_it_or_on_the_path() {
    let home = tempfile::tempdir().unwrap();
    let (own, program) = fake("plain");
    let path = std::env::join_paths([Path::new("relative"), own.path()]).unwrap();
    assert_eq!(find(home.path(), Some(&path)).unwrap(), program.path);
    assert!(find(home.path(), None).is_err());
    let folder = home.path().join(".local/bin");
    std::fs::create_dir_all(&folder).unwrap();
    symlink(&program.path, folder.join("agy")).unwrap();
    assert_eq!(find(home.path(), Some(&path)).unwrap(), folder.join("agy"));
}

#[test]
fn what_a_killed_session_left_goes_and_what_is_in_use_stays() {
    let all = tempfile::tempdir().unwrap();
    let old = std::time::SystemTime::now() - SETTLED * 2;
    let folder = |name: &str, age| {
        let path = all.path().join(name);
        std::fs::create_dir(&path).unwrap();
        let lock = File::create(path.join(LOCK)).unwrap();
        File::open(&path).unwrap().set_modified(age).unwrap();
        (path, lock)
    };
    let (left, _) = folder("session-left", old);
    let (new, _) = folder("session-new", std::time::SystemTime::now());
    let (other, _) = folder("other", old);
    let (used, lock) = folder("session-used", old);
    lock.lock().unwrap();
    symlink(&other, all.path().join("session-link")).unwrap();
    sweep(all.path());
    let there = [&left, &new, &other, &used].map(|path| path.exists());
    assert_eq!(there, [false, true, true, true]);
}
