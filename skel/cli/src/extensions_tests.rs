//! Unit tests for `skel extensions` listing and kind disambiguation (`extensions.rs`).

use super::*;

const SKILL: &str = "---\ndescription: Notes\n---\nTake notes.\n";

fn put(home: &Path, path: &str, text: &str) {
    let path = home.join("extensions").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_list_says_how_each_one_stands_and_what_to_do() {
    let home = tempfile::tempdir().unwrap();
    let all = Extensions::of(home.path());
    let shown = || listed(home.path(), &all.look());
    assert!(shown().starts_with("No extensions in "));
    put(home.path(), "skill/notes/SKILL.md", SKILL);
    put(home.path(), "panel/notes/panel.js", "x");
    put(home.path(), "mcp/Bad\u{1b}[2J/a", "x");
    let ask = all.ask(Kind::Skill, "notes").unwrap();
    let digest = approvals::shown_digest(&ask).unwrap();
    all.answer(ask.id, digest).unwrap();
    assert_eq!(
        shown(),
        "mcp/Bad\\u{1b}[2J  it cannot be approved: its name can only have a-z, 0-9, - and _, at most 64 \
         of them, and has to start with a letter or a digit\n\
         panel/notes       needs your approval: you have not approved it yet\n\
         skill/notes       approved\n\n\
         To review and approve one: skel extensions approve NAME\n"
    );
}

#[test]
fn a_name_that_two_kinds_have_needs_its_kind() {
    let home = tempfile::tempdir().unwrap();
    let all = Extensions::of(home.path());
    put(home.path(), "skill/notes/SKILL.md", SKILL);
    let found = |wanted: &str| one(home.path(), all.look(), wanted);
    assert!(
        found("notes")
            .unwrap()
            .is_err_and(|own| own.kind == Kind::Skill)
    );
    put(home.path(), "panel/notes/panel.js", "x");
    let err = found("notes").unwrap_err().to_string();
    assert!(
        err.ends_with("Name the kind too: panel/notes or skill/notes"),
        "{err}"
    );
    assert!(
        found("panel/notes")
            .unwrap()
            .is_err_and(|own| own.kind == Kind::Panel)
    );
    let err = found("other").unwrap_err().to_string();
    assert!(
        err.starts_with("could not find the extension other in "),
        "{err}"
    );
}
