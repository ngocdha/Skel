use super::*;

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
    assert!(shown().starts_with("There are no extensions in "));
    put(home.path(), "skill/notes/SKILL.md", "Take notes.\n");
    put(home.path(), "panel/notes/main.rn", "x");
    put(home.path(), "mcp/Bad\u{1b}[2J/a", "x");
    let found = all.look();
    let Some(proposal) = &found.waiting[1].proposal else {
        panic!("{found:?}");
    };
    all.approve(proposal).unwrap();
    assert_eq!(
        shown(),
        "mcp/Bad\\u{1b}[2J  it cannot be approved: its name has to be 1 to 64 of a-z, 0-9, - and _, \
         and begin with a letter or a digit\n\
         panel/notes       waits for you: you have not approved it\n\
         skill/notes       approved\n\n\
         Look at one and answer with: skel extensions approve NAME\n"
    );
}

#[test]
fn a_name_that_two_kinds_have_needs_its_kind() {
    let home = tempfile::tempdir().unwrap();
    let all = Extensions::of(home.path());
    put(home.path(), "skill/notes/SKILL.md", "Take notes.\n");
    let found = |wanted: &str| one(home.path(), all.look(), wanted);
    assert!(
        found("notes")
            .unwrap()
            .is_err_and(|own| own.kind == Kind::Skill)
    );
    put(home.path(), "panel/notes/main.rn", "x");
    let err = found("notes").unwrap_err().to_string();
    assert!(err.contains("put the kind before it"), "{err}");
    assert!(
        found("panel/notes")
            .unwrap()
            .is_err_and(|own| own.kind == Kind::Panel)
    );
    let err = found("other").unwrap_err().to_string();
    assert!(err.starts_with("there is no extension other in "), "{err}");
}
