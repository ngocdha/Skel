//! Unit tests for `skel --window` binary discovery, handshake, JSONL framing, and clean shutdown (`engine.rs`).

use std::os::unix::fs::PermissionsExt;

use skel_events::window::Home;

use super::*;

const HELLO: &str = r#"{"hello":{"window":14,"version":"1"}}"#;
const HOME: &str = r#"{"home":{"profiles":[],"sessions":[],"more":false}}"#;

fn heard(text: &str) -> (Vec<Down>, Option<String>) {
    let mut downs = vec![];
    let why = read(text.as_bytes(), |down| {
        downs.push(down);
        true
    });
    (downs, why)
}

/// A program that does what `script` says in place of an engine.
fn stand_in(folder: &Path, script: &str) -> PathBuf {
    let path = folder.join("skel");
    std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn start(program: &Path) -> Engine {
    let program = Program::now(program.into());
    loop {
        match Engine::start(&program, Arc::new(|| {})) {
            // Another test's child still has the file as it was written.
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy => {}
            started => return started.unwrap(),
        }
    }
}

/// Every word of `engine` up to its last.
fn all(engine: &Engine) -> Vec<Word> {
    let end = Instant::now() + Duration::from_secs(10);
    let mut words = vec![];
    while !matches!(words.last(), Some(Word::Gone(_))) {
        assert!(Instant::now() < end, "it never ended: {words:?}");
        match engine.next() {
            Some(word) => words.push(word),
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    words
}

#[test]
fn an_engine_says_hello_first() {
    let home = || Down::Home(Home::default());
    assert_eq!(heard(&format!("{HELLO}\n{HOME}\n")), (vec![home()], None));
    let (downs, why) = heard(&format!("{HOME}\n{HELLO}\n"));
    assert!(downs.is_empty() && why.unwrap().contains("as this window expects"));
    // An old Skel knows no such option, and says so in words.
    let (downs, why) = heard("error: unexpected argument '--window'\n");
    assert!(downs.is_empty() && why.unwrap().contains("isn't the engine"));
    let other = HELLO.replace("\"window\":14", "\"window\":1");
    let (downs, why) = heard(&format!("{other}\n{HOME}\n"));
    assert!(downs.is_empty() && why.unwrap().contains("are different versions"));
}

#[test]
fn a_word_that_is_cut_off_is_not_heard() {
    let (downs, why) = heard(&format!("{HELLO}\n{HOME}"));
    assert!(downs.is_empty() && why.unwrap().contains("middle of a message"));
}

#[test]
fn the_engine_is_the_one_beside_the_window_before_any_on_the_path() {
    let folder = tempfile::tempdir().unwrap();
    let [near, far] = ["near", "far"].map(|name| {
        let own = folder.path().join(name);
        std::fs::create_dir(&own).unwrap();
        stand_in(&own, "exit")
    });
    let window = near.with_file_name("skel-desktop");
    let path = || far.parent().map(Path::to_path_buf).into_iter();
    assert_eq!(find(None, Some(&window), path()), Ok(near.clone()));
    let elsewhere = folder.path().join("skel-desktop");
    assert_eq!(find(None, Some(&elsewhere), path()), Ok(far.clone()));
    assert_eq!(find(Some(near.clone()), None, path()), Ok(near.clone()));
    // One without a folder is that of this folder, and none on the path.
    let named = find(Some("Cargo.toml".into()), None, path()).unwrap();
    assert!(named.is_absolute() && named.is_file(), "{named:?}");
    // What was named is not there: no other is taken for it.
    assert!(find(Some(folder.path().join("no")), Some(&window), path()).is_err());
    let nowhere = [PathBuf::new(), ".".into(), "bin".into()];
    assert!(find(None, None, nowhere.into_iter()).is_err());
}

#[test]
fn an_engine_that_is_let_go_reads_the_end_of_its_input() {
    let folder = tempfile::tempdir().unwrap();
    let left = folder.path().join("left");
    let script = format!(
        "echo '{HELLO}'; cat > {0}; echo over >> {0}",
        left.display()
    );
    let program = stand_in(folder.path(), &script);
    let engine = start(&program);
    engine.say(Up::Check {
        profile: "p".into(),
    });
    engine.leave();
    let end = Instant::now() + Duration::from_secs(10);
    let told = loop {
        let told = std::fs::read_to_string(&left).unwrap_or_default();
        if told.ends_with("over\n") {
            break told;
        }
        assert!(Instant::now() < end, "it was not let go: {told:?}");
        std::thread::sleep(Duration::from_millis(5));
    };
    let lines: Vec<_> = told.lines().collect();
    assert!(lines[0].starts_with(r#"{"hello":{"window":14"#), "{told}");
    assert_eq!(lines[1..], [r#"{"check":{"profile":"p"}}"#, "over"]);
}

#[test]
fn an_engine_that_was_changed_since_the_window_began_is_not_started() {
    let folder = tempfile::tempdir().unwrap();
    let ran = folder.path().join("ran");
    let path = stand_in(folder.path(), "exit");
    let program = Program::now(path.clone());
    // As a command of a session would put it there.
    let other = tempfile::tempdir_in(folder.path()).unwrap();
    let other = stand_in(other.path(), &format!("touch {}", ran.display()));
    std::fs::rename(other, path).unwrap();
    let why = Engine::start(&program, Arc::new(|| {})).err().unwrap();
    assert!(why.to_string().contains("Restart the window"), "{why}");
    std::thread::sleep(Duration::from_millis(200));
    assert!(!ran.exists());
}

#[test]
fn an_engine_that_dies_leaves_its_last_errors() {
    let folder = tempfile::tempdir().unwrap();
    let script = format!("echo '{HELLO}'; echo 'skel: no luck' >&2; exit 1");
    let program = stand_in(folder.path(), &script);
    let engine = start(&program);
    assert_eq!(all(&engine), [Word::Gone(Some("skel: no luck".into()))]);
    // To speak to it now does nothing.
    engine.say(Up::Check {
        profile: "p".into(),
    });
}

#[test]
fn only_the_end_of_its_errors_is_kept() {
    let kept = Mutex::new(vec![]);
    let text = format!("{}end", "x".repeat(3 * ERRORS));
    keep_last(text.as_bytes(), &kept);
    let kept = kept.into_inner().unwrap();
    assert!(kept.len() == ERRORS && kept.ends_with(b"end"));
}
