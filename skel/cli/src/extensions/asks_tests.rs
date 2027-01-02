//! Unit tests for in-session extension approval ordering (skills before MCP) and decline handling (`extensions/asks.rs`).

use std::os::unix::fs::PermissionsExt as _;

use skel_events::Ask;
use skel_events::Request;

use super::*;

/// A home with these skills and servers, which all wait for a yes.
struct Home(tempfile::TempDir);

impl Home {
    fn new(skills: &[&str], servers: &[&str]) -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        for name in skills {
            home.write(&format!("skill/{name}"), "SKILL.md", "Take notes.");
        }
        for name in servers {
            let may = "may = [\"run ./server\", \"tool find\"]\n";
            home.write(&format!("mcp/{name}"), "extension.toml", may);
            home.write(&format!("mcp/{name}"), "server", "#!/bin/sh\n");
        }
        home
    }

    fn write(&self, folder: &str, file: &str, text: &str) {
        let folder = self.0.path().join("extensions").join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let header = "---\ndescription: Notes\n---\n";
        let header = if file == "SKILL.md" { header } else { "" };
        std::fs::write(folder.join(file), format!("{header}{text}")).unwrap();
        let mode = if file == "server" { 0o755 } else { 0o644 };
        let mode = std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(folder.join(file), mode).unwrap();
    }

    fn asks(&self) -> Asks {
        let waiting = Extensions::of(self.0.path()).look().waiting;
        let names = |kind| {
            let own = waiting.iter().filter(|own| own.kind == kind && own.asks);
            own.map(|own| own.name.clone()).collect::<Vec<_>>()
        };
        Asks::new(self.0.path(), &names(Kind::Skill), &names(Kind::Mcp))
    }

    fn is_approved(&self, name: &str) -> bool {
        let found = Extensions::of(self.0.path()).look();
        found.approved.iter().any(|own| own.name() == name)
    }
}

fn next(asks: &Asks) -> Ask {
    match &asks.next()[..] {
        [Event::Ask(ask)] => ask.clone(),
        other => panic!("{other:?}"),
    }
}

/// The person's answer to `ask`, as an interface sends it.
fn says_to(asks: &Asks, ask: &Ask, allow: bool) -> Option<Result<Approved, Event>> {
    let Request::Extension { id, digest, allow } = ask.answer(allow, false, None) else {
        panic!("{ask:?}");
    };
    asks.answer(id, &digest, allow)
}

#[test]
fn one_is_asked_about_after_the_other_the_skills_first() {
    let home = Home::new(&["notes", "deploy"], &["tracker", "docs"]);
    let asks = home.asks();
    for (kind, name) in [
        ("skill", "deploy"),
        ("skill", "notes"),
        ("MCP server", "docs"),
        ("MCP server", "tracker"),
    ] {
        let ask = next(&asks);
        assert_eq!(ask.title, format!("Load the {kind} {name}?"));
        // The next one waits until this one is answered, whatever else is said.
        assert_eq!(asks.next(), []);
        assert!(asks.answer(ask.id + 1, "", true).is_none());
        assert!(asks.answer(ask.id - 1, "", false).is_none());
        assert_eq!(asks.next(), []);
        let own = says_to(&asks, &ask, true).unwrap().unwrap();
        assert_eq!((own.kind().called(), own.name()), (kind, name));
        // An answer is one.
        assert!(says_to(&asks, &ask, true).is_none());
    }
    assert_eq!(asks.next(), []);
}

#[test]
fn a_no_ends_those_of_its_kind_and_no_other() {
    let home = Home::new(&["a", "b"], &["c", "d", "e"]);
    let asks = home.asks();
    let skill = next(&asks);
    assert!(says_to(&asks, &skill, false).is_none());
    // A no is not turned into a yes.
    assert!(says_to(&asks, &skill, true).is_none());
    let server = next(&asks);
    assert_eq!(server.title, "Load the MCP server c?");
    assert!(says_to(&asks, &server, true).unwrap().is_ok());
    assert!(says_to(&asks, &next(&asks), false).is_none());
    assert_eq!(asks.next(), []);
    let approved = ["a", "b", "c", "d", "e"].map(|name| home.is_approved(name));
    assert_eq!(approved, [false, false, true, false, false]);

    // One to what was not shown is none, and ends them as a no does.
    let asks = home.asks();
    let ask = next(&asks);
    let Some(Err(Event::Warning(why))) = asks.answer(ask.id, &"0".repeat(64), true) else {
        panic!("another version was approved");
    };
    let not = "could not load the skill a: the answer is for another version";
    assert!(why.starts_with(not), "{why}");
    assert_eq!(next(&asks).title, "Load the MCP server d?");
    // The next session asks all of them again.
    assert_eq!(next(&home.asks()).title, "Load the skill a?");
}

#[test]
fn one_that_is_gone_by_the_time_is_passed_over() {
    let home = Home::new(&["a"], &["b", "c"]);
    let asks = home.asks();
    let folder = home.0.path().join("extensions");
    std::fs::remove_dir_all(folder.join("skill/a")).unwrap();
    std::fs::remove_dir_all(folder.join("mcp/b")).unwrap();
    let [Event::Warning(a), Event::Warning(b), Event::Ask(c)] = &asks.next()[..] else {
        panic!("no question about the last one");
    };
    assert!(a.starts_with("could not load the skill a: "), "{a}");
    assert!(b.starts_with("could not load the MCP server b: "), "{b}");
    assert_eq!(c.title, "Load the MCP server c?");
}
