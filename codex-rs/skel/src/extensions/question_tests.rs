use std::path::Path;

use skel_events::Ask;

use super::*;

/// The skill `notes` with these files, each with its mode.
fn extension(files: &[(&str, u32, &[u8])]) -> Extension {
    let temp = tempfile::tempdir().unwrap();
    for (path, _mode, bytes) in files {
        let path = temp.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(*_mode)).unwrap();
        }
    }
    Extension::read(Kind::Skill, "notes", temp.path()).unwrap()
}

fn proposal(before: Option<Extension>, extension: Extension) -> Proposal {
    Proposal {
        extension,
        before,
        folder: Path::new("/h/extensions/skill/notes").into(),
    }
}

fn fact<'a>(ask: &'a Ask, name: &str) -> Option<&'a str> {
    let mut facts = ask.facts.iter();
    facts
        .find(|(own, _)| own == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn a_new_extension_shows_all_that_it_is_and_first_what_it_may_do() {
    let about = b"description = 'Notes'\nmay = ['run sh', 'session']\n";
    let own = extension(&[
        ("extension.toml", 0o644, about),
        ("SKILL.md", 0o644, b"Take notes.\n"),
        ("a.sh", 0o755, b"echo a\n"),
        ("icon.png", 0o644, b"\x89PNG\0"),
    ]);
    let digest = own.digest();
    let ask = proposal(None, own).ask(7);
    assert_eq!((ask.id, ask.title.as_str()), (7, "Load the skill notes?"));
    assert_eq!(ask.lasting, None);
    assert_eq!(
        ask.facts[0],
        (
            "allows".to_string(),
            "give the model instructions and files\n\
             see what the session used, and its limits\n\
             run this program as you, outside the sandbox: sh"
                .to_string()
        )
    );
    assert_eq!(fact(&ask, "says of itself"), Some("Notes"));
    assert_eq!(fact(&ask, "files"), Some("4 files, 74 B"));
    assert_eq!(fact(&ask, "digest"), Some(digest.as_str()));
    #[cfg(unix)]
    {
        assert_eq!(fact(&ask, "permissions"), Some("a.sh, 7 B, mode 755"));
        assert_eq!(fact(&ask, "not shown"), Some("icon.png, 5 B, mode 644"));
    }
    let Subject::Changes(changes) = &ask.subject else {
        panic!("{ask:?}");
    };
    let paths: Vec<_> = changes
        .iter()
        .map(|own| own.path.to_str().unwrap())
        .collect();
    assert_eq!(paths, ["SKILL.md", "a.sh", "extension.toml"]);
    assert_eq!(changes[0].edit, Edit::Added("Take notes.\n".into()));
}

#[cfg(unix)]
#[test]
fn a_changed_extension_shows_what_is_different_and_not_the_rest() {
    let was = extension(&[
        (
            "extension.toml",
            0o644,
            b"may = ['session', 'network a.example']\n",
        ),
        ("SKILL.md", 0o644, b"one\ntwo\n"),
        ("gone.md", 0o644, b"gone\n"),
        ("run.sh", 0o644, b"echo\n"),
        ("same.md", 0o644, b"same\n"),
    ]);
    let is = extension(&[
        (
            "extension.toml",
            0o644,
            b"may = ['session', 'network b.example']\n",
        ),
        ("SKILL.md", 0o644, b"one\n2\n"),
        ("run.sh", 0o755, b"echo\n"),
        ("same.md", 0o644, b"same\n"),
        ("empty", 0o644, b""),
    ]);
    let ask = proposal(Some(was), is).ask(1);
    assert_eq!(
        ask.title,
        "Load the skill notes, which changed since you approved it?"
    );
    assert_eq!(
        ask.facts[..3],
        [
            (
                "also allows".to_string(),
                "connect to b.example".to_string()
            ),
            ("no longer".to_string(), "connect to a.example".to_string()),
            (
                "still allows".to_string(),
                "see what the session used, and its limits".to_string()
            ),
        ]
    );
    assert_eq!(
        fact(&ask, "files"),
        Some(
            "1 added, 1 removed, 2 changed, 1 with other permissions only. \
             Now 5 files, 55 B"
        )
    );
    assert_eq!(
        fact(&ask, "permissions"),
        Some("run.sh, 5 B, mode 644 → 755")
    );
    let Subject::Changes(changes) = &ask.subject else {
        panic!("{ask:?}");
    };
    let edits: Vec<_> = changes
        .iter()
        .map(|own| (own.path.to_str().unwrap(), &own.edit))
        .collect();
    assert_eq!(edits.len(), 4);
    assert_eq!(
        edits[0],
        (
            "SKILL.md",
            &Edit::Changed("@@ -1,2 +1,2 @@\n one\n-two\n+2\n".into())
        )
    );
    assert_eq!(edits[1], ("empty", &Edit::Added(String::new())));
    assert_eq!(edits[3], ("gone.md", &Edit::Removed("gone\n".into())));
}

#[test]
fn a_change_that_allows_nothing_new_says_so() {
    let was = extension(&[("SKILL.md", 0o644, b"one\n")]);
    let is = extension(&[("SKILL.md", 0o644, b"one\r\n")]);
    let ask = proposal(Some(was), is).ask(1);
    assert_eq!(
        ask.facts[0],
        (
            "also allows".to_string(),
            "nothing that it could not do before".to_string()
        )
    );
    // The two lines would look the same.
    let Subject::Changes(changes) = &ask.subject else {
        panic!("{ask:?}");
    };
    assert_eq!(
        changes[0].edit,
        Edit::Changed("@@ -1 +1 @@\n-one\n+one\\u{d}\n".into())
    );
}

#[test]
fn files_that_are_too_long_to_show_are_named() {
    let long = vec![b'a'; MOST_SHOWN + 1];
    let whole = vec![b'a'; MOST_SHOWN];
    let mut files = vec![("0-long", 0o644, &long[..])];
    let names = ["1", "2", "3", "4", "5"];
    files.extend(names.map(|name| (name, 0o644, &whole[..])));
    let ask = proposal(None, extension(&files)).ask(1);
    let hidden = fact(&ask, "not shown").unwrap();
    let hidden: Vec<_> = hidden.lines().map(|row| &row[..2]).collect();
    // Four of the others are all there is room for.
    assert_eq!(hidden, ["0-", "5,"]);
}

#[test]
fn nothing_in_an_extension_steers_the_terminal() {
    let own = extension(&[("SKILL.md", 0o644, "a\u{1b}[2J\u{202e}b\n".as_bytes())]);
    let text = skel_tui::plainly(&proposal(None, own).ask(1));
    assert!(text.contains("a\\u{1b}[2J\\u{202e}b"), "{text}");
    assert!(!text.contains('\u{1b}') && !text.contains('\u{202e}'));
}
