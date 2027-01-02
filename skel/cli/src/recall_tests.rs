//! Unit tests for per-folder prompt history persistence, size trimming, and damaged-line recovery (`recall.rs`).

use super::*;

fn recall(home: &Path, folder: &str) -> Recall {
    Recall {
        file: Some(home.join("prompts.jsonl")),
        folder: folder.into(),
        most: MOST_BYTES,
    }
}

#[test]
fn a_folder_has_its_own_prompts_in_the_order_they_were_said() {
    let home = tempfile::tempdir().unwrap();
    let (one, two) = (recall(home.path(), "/one"), recall(home.path(), "/two"));
    assert_eq!(one.earlier(), [""; 0]);
    one.keep("first");
    two.keep("elsewhere");
    one.keep("second\nwith \"a line\" more");
    one.keep("  \n");
    assert_eq!(one.earlier(), ["first", "second\nwith \"a line\" more"]);
    assert_eq!(two.earlier(), ["elsewhere"]);
    for n in 0..OFFERED {
        one.keep(&n.to_string());
    }
    let earlier = one.earlier();
    assert_eq!((earlier.len(), earlier[0].as_str()), (OFFERED, "0"));
}

#[test]
fn nothing_is_kept_where_the_person_wants_none() {
    let home = tempfile::tempdir().unwrap();
    let none = Recall {
        file: None,
        ..recall(home.path(), "/one")
    };
    none.keep("secret");
    assert_eq!(none.earlier(), [""; 0]);
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 0);
}

#[test]
fn the_file_stays_small_and_loses_the_oldest() {
    let home = tempfile::tempdir().unwrap();
    let small = Recall {
        most: 1_000,
        ..recall(home.path(), "/one")
    };
    for n in 0..200 {
        small.keep(&format!("prompt {n}"));
        let size = std::fs::metadata(home.path().join("prompts.jsonl"))
            .unwrap()
            .len();
        assert!(size <= 1_000, "{size} after {n}");
    }
    let earlier = small.earlier();
    let expected: Vec<String> = (200 - earlier.len()..200)
        .map(|n| format!("prompt {n}"))
        .collect();
    assert_eq!(earlier, expected);
    assert!(earlier.len() > 5, "{earlier:?}");
    small.keep(&"x".repeat(2_000));
    recall(home.path(), "/one").keep(&"x".repeat(LONGEST + 1));
    assert_eq!(
        small.earlier(),
        expected,
        "a long one is not kept, and costs no other"
    );
}

#[test]
fn a_damaged_line_costs_only_itself() {
    let home = tempfile::tempdir().unwrap();
    let own = Recall {
        most: 1_000,
        ..recall(home.path(), "/one")
    };
    own.keep("before");
    let mut file = opened(own.file.as_deref().unwrap()).unwrap();
    // Without its end, as a full disk leaves it.
    file.write_all(b"[1]\n\n{\"folder\":\"/one\",\"te\xff")
        .unwrap();
    own.keep("after");
    assert_eq!(own.earlier(), ["before", "after"]);
    // Nor does it keep the file from being made smaller.
    (0..100).for_each(|n| own.keep(&n.to_string()));
    assert_eq!(own.earlier().last().unwrap(), "99");
}

#[test]
fn only_whole_lines_are_kept() {
    let newest = |most| newest(b"one\ntwo\nsix\n", most);
    for (most, expected) in [
        (0, &b""[..]),
        (3, b""),
        (4, b"six\n"),
        (7, b"six\n"),
        (8, b"two\nsix\n"),
        (12, b"one\ntwo\nsix\n"),
        (99, b"one\ntwo\nsix\n"),
    ] {
        assert_eq!(newest(most), expected, "{most}");
    }
}

#[test]
fn a_prompt_waits_for_another_session_to_write() {
    let home = tempfile::tempdir().unwrap();
    let own = recall(home.path(), "/one");
    let other = opened(own.file.as_deref().unwrap()).unwrap();
    other.lock().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| own.keep("said meanwhile"));
        std::thread::sleep(Duration::from_millis(10));
        other.unlock().unwrap();
    });
    assert_eq!(own.earlier(), ["said meanwhile"]);
}

/// Several sessions write at once, and a line is never broken by another.
#[test]
fn sessions_do_not_write_into_each_other() {
    let home = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for folder in ["/one", "/two", "/three", "/four"] {
            let home = home.path();
            scope.spawn(move || {
                let own = Recall {
                    most: 4_000,
                    ..recall(home, folder)
                };
                (0..200).for_each(|n| own.keep(&format!("{folder} {n}")));
            });
        }
    });
    let text = read(&home.path().join("prompts.jsonl")).unwrap();
    assert!(text.lines().count() > 10);
    for line in text.lines() {
        let prompt: Prompt = serde_json::from_str(line).unwrap();
        assert!(Path::new(&prompt.text).starts_with("/"), "{line}");
    }
}

#[cfg(unix)]
#[test]
fn only_its_owner_can_read_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().unwrap();
    recall(home.path(), "/one").keep("mine");
    let file = std::fs::metadata(home.path().join("prompts.jsonl")).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
}
