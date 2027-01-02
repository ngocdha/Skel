//! Unit tests for desktop panel extension approval, loading, and live revocation (`panels.rs`).

use skel_events::Ask;
use skel_events::Request;
use tempfile::TempDir;

use super::*;
use crate::budget::Asked;

const MAY: &str = "description = 'What it costs'\nmay = ['session']\n";

/// A home with the panel `usage`, which may see the session.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        home.write("usage", MAY, "return []");
        home
    }

    fn write(&self, name: &str, about: &str, script: &str) {
        let folder = self.0.path().join("extensions/panel").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("extension.toml"), about).unwrap();
        std::fs::write(folder.join("panel.js"), script).unwrap();
    }

    /// A session that begins now: its panels, what the window is told, and the notes of the start.
    fn begins(&self) -> (Mutex<Panels>, Vec<Down>, Vec<String>) {
        let mut session = Session {
            usage: usage(10),
            limit: Some(1_000),
            ..Session::default()
        };
        let (panels, told) = Panels::look(self.0.path(), &mut session, None);
        (Mutex::new(panels), told, session.notes)
    }

    fn approve(&self) {
        let (panels, told, _) = self.begins();
        for ask in told.iter().filter_map(asked) {
            says(&panels, ask, true);
        }
    }
}

fn usage(input: u64) -> Usage {
    Usage {
        input,
        cached: 4,
        output: 3,
        thinking: 2,
        context: 12,
    }
}

fn asked(down: &Down) -> Option<&Ask> {
    match down {
        Down::Event(Event::Ask(ask)) => Some(ask),
        _ => None,
    }
}

/// The person says yes or no to `ask`. What the window is told.
fn says(panels: &Mutex<Panels>, ask: &Ask, allow: bool) -> Vec<Down> {
    let Request::Extension { id, digest, allow } = ask.answer(allow, false, None) else {
        panic!("{ask:?}");
    };
    let told = Mutex::new(vec![]);
    let answered = lock(panels).answered(id, allow);
    if let Some(name) = answered.filter(|_| allow) {
        let tell = |down| told.lock().unwrap().push(down);
        Panels::approve(panels, &name, (id, &digest), tell);
    }
    told.into_inner().unwrap()
}

/// Why the panel `usage` is not loaded, if that is all that the window is told.
fn why_not(told: &[Down]) -> &str {
    match told {
        [Down::Event(Event::Warning(why))] => why.strip_prefix("could not load the panel usage: "),
        _ => None,
    }
    .unwrap_or_else(|| panic!("{told:?}"))
}

fn sees(input: u64) -> Value {
    json!({
        "tokens": { "input": input, "cached": 4, "output": 3, "thinking": 2 },
        "context": { "used": 12, "limit": 1_000 },
        "used": { "tokens": input + 3 },
        "limits": {},
    })
}

fn usage_panel(script: &str, input: u64) -> Down {
    Down::Panel(Panel {
        name: "usage".into(),
        script: script.into(),
        sees: sees(input),
    })
}

#[test]
fn a_panel_is_loaded_only_after_a_yes_and_from_then_on() {
    let home = Home::new();
    let (panels, told, notes) = home.begins();
    let [down] = &told[..] else {
        panic!("{told:?}");
    };
    let ask = asked(down).unwrap();
    assert_eq!(ask.title, "Load the panel usage?");
    assert!(ask.of_extension() && notes.is_empty());
    assert_eq!(
        ask.facts[0].1,
        "see what the session used, and its limits\ndraw a panel in the desktop window"
    );
    // What the session uses meanwhile is nothing for a panel that is not there.
    assert_eq!(lock(&panels).used(usage(20)), []);
    assert_eq!(says(&panels, ask, true), [usage_panel("return []", 20)]);
    // The question is answered once.
    assert_eq!(says(&panels, ask, true), []);

    let (_, told, _) = home.begins();
    assert_eq!(told, [usage_panel("return []", 10)]);
}

#[test]
fn a_yes_is_for_what_was_shown_and_not_for_what_came_after() {
    let home = Home::new();
    let (panels, first, _) = home.begins();
    home.write("usage", MAY, "return ['another']");
    let shown = asked(&first[0]).unwrap();
    assert_eq!(says(&panels, shown, true), [usage_panel("return []", 10)]);
    // The other one asks for itself, and until then neither runs.
    let (panels, second, _) = home.begins();
    let ask = asked(&second[0]).unwrap();
    assert!(second.len() == 1 && ask.title.ends_with("which changed since you approved it?"));
    // The answer to the first question is none to this one, and neither is a yes to what that one
    // showed. There is no second try.
    assert_eq!(says(&panels, shown, true), []);
    let mixed = Ask {
        id: ask.id,
        ..shown.clone()
    };
    let told = says(&panels, &mixed, true);
    assert_eq!(
        why_not(&told),
        "the answer is for another version than the question"
    );
    assert_eq!(says(&panels, ask, true), []);
    let (_, told, _) = home.begins();
    assert_eq!(asked(&told[0]).unwrap().subject, ask.subject);
}

#[test]
fn a_panel_that_gets_no_yes_is_asked_about_in_the_next_session() {
    let home = Home::new();
    let (panels, told, _) = home.begins();
    let ask = asked(&told[0]).unwrap();
    assert_eq!(says(&panels, ask, false), []);
    // A no is not turned into a yes, and nothing of it is written.
    assert_eq!(says(&panels, ask, true), []);
    assert!(!home.0.path().join("extension-approvals").exists());
    let (_, told, _) = home.begins();
    assert!(told.len() == 1 && asked(&told[0]).is_some());
}

#[test]
fn a_panel_is_gone_once_the_yes_to_it_no_longer_counts() {
    let home = Home::new();
    home.write("plain", "", "return []");
    home.approve();
    let extensions = Extensions::of(home.0.path());
    let (panels, told, _) = home.begins();
    let [Down::Panel(plain), Down::Panel(usage_panel)] = &told[..] else {
        panic!("{told:?}");
    };
    // Both find out when there is something new to see, the one that sees nothing as well.
    for panel in [plain, usage_panel] {
        assert!(extensions.revoke(Kind::Panel, &panel.name).unwrap());
        let told = lock(&panels).used(usage(20));
        let gone = Down::Revoked {
            panel: panel.name.clone(),
        };
        let why = format!(
            "the panel {} was removed, because its approval no longer counts",
            panel.name
        );
        assert_eq!(told[..2], [gone, Down::Event(Event::Warning(why))]);
    }
    // For this session that is all, whatever is approved later.
    home.approve();
    assert_eq!(lock(&panels).used(usage(30)), []);

    // A yes to another version is none to this one, and that one is for the next session.
    let (panels, _, _) = home.begins();
    home.write("usage", MAY, "return ['another']");
    assert_eq!(lock(&panels).used(usage(40)).len(), 1);
    home.approve();
    let told = lock(&panels).used(usage(50));
    assert!(matches!(&told[..], [Down::Revoked { panel }, _] if panel == "usage"));
}

#[test]
fn a_panel_sees_the_session_only_with_the_right_to() {
    let home = Home::new();
    home.write("plain", "", "return []");
    home.approve();
    let (panels, told, _) = home.begins();
    let plain = Down::Panel(Panel {
        name: "plain".into(),
        script: "return []".into(),
        sees: Value::Null,
    });
    assert_eq!(told, [plain, usage_panel("return []", 10)]);
    let sees = Down::Sees {
        panel: "usage".into(),
        value: sees(30),
    };
    assert_eq!(lock(&panels).used(usage(30)), [sees]);
}

#[test]
fn an_answer_is_for_the_panel_that_was_asked_about() {
    let home = Home::new();
    home.write("other", MAY, "return ['other']");
    let skill = home.0.path().join("extensions/skill/notes");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\ndescription: Notes\n---\n").unwrap();
    let (panels, told, _) = home.begins();
    // Whoever loads skills asks beside this, and gets its own answers.
    let skills = Extensions::of(home.0.path());
    let notes = skills.ask(Kind::Skill, "notes").unwrap();
    assert_eq!(lock(&panels).answered(notes.id, true), None);
    let asks: Vec<_> = told.iter().filter_map(asked).collect();
    assert_eq!(asks.len(), 2);
    let usage = [usage_panel("return []", 10)];
    assert_eq!(says(&panels, asks[1], true), usage);
}

#[test]
fn a_panel_that_cannot_be_loaded_says_why() {
    let home = Home::new();
    home.write("usage", "may = ['session', 'run sh']\n", "return []");
    let (_, told, notes) = home.begins();
    assert_eq!(told, []);
    let [note] = &notes[..] else {
        panic!("{notes:?}");
    };
    assert!(
        note.starts_with("could not load the panel usage: it cannot be approved: ")
            && note.contains("is not a permission for panels"),
        "{note}"
    );

    // A yes that cannot be kept is none.
    home.write("usage", MAY, "return []");
    let (panels, told, _) = home.begins();
    std::fs::write(home.0.path().join("extension-approvals"), "in the way").unwrap();
    let told = says(&panels, asked(&told[0]).unwrap(), true);
    assert!(why_not(&told).contains("extension-approvals"), "{told:?}");
    assert_eq!(lock(&panels).used(usage(1)), []);
}

#[test]
fn a_folder_of_panels_that_is_not_looked_into_is_told_of_once() {
    let home = Home::new();
    let panels = home.0.path().join("extensions/panel");
    let elsewhere = home.0.path().join("elsewhere");
    std::fs::rename(&panels, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &panels).unwrap();
    let why = format!("{} is a link, so Skel ignores it", panels.display());
    // Also where whoever loads another kind looked before.
    for notes in [vec![], vec![why.clone()]] {
        let mut session = Session {
            notes,
            ..Session::default()
        };
        let (_, told) = Panels::look(home.0.path(), &mut session, None);
        assert_eq!((told, session.notes), (vec![], vec![why.clone()]));
    }
}

#[test]
fn skills_and_servers_are_nothing_to_the_window() {
    let home = Home::new();
    let skill = home.0.path().join("extensions/skill/notes");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\ndescription: Notes\n---\n").unwrap();
    home.approve();
    let (_, told, notes) = home.begins();
    assert_eq!(told, [usage_panel("return []", 10)]);
    assert_eq!(notes, Vec::<String>::new());
}

#[test]
fn a_panel_sees_the_ceilings_and_what_was_used_of_them() {
    let home = Home::new();
    home.approve();
    let price = codex_config::config_toml::SkelPrice {
        input: 1.0,
        cached_input: None,
        output: 4.0,
    };
    let asked = Asked {
        spend: Some(2.5),
        tokens: Some(500),
        requests: None,
    };
    let budget = Budget::new(asked, Some(price)).unwrap().unwrap();
    budget.began_with(&codex_protocol::protocol::TokenUsage {
        input_tokens: 100_000,
        output_tokens: 25_000,
        ..Default::default()
    });
    let mut session = Session::default();
    let (_, told) = Panels::look(home.0.path(), &mut session, Some(budget));
    let [Down::Panel(panel)] = &told[..] else {
        panic!("{told:?}");
    };
    assert_eq!(
        panel.sees["limits"],
        json!({ "tokens": 500, "spend_usd": 2.5 })
    );
    assert_eq!(
        panel.sees["used"],
        json!({ "requests": 0, "tokens": 125_000, "spend_usd": 0.2 })
    );
    assert_eq!(panel.sees["context"], json!({ "used": 0, "limit": null }));
}
