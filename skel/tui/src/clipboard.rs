//! The person's clipboard: the one of the machine they sit at. The system's own tool writes that of
//! the machine Skel's terminal side runs on, which over SSH is another one. There, and where no
//! tool works, the terminal is asked to, by OSC 52, and tmux by its own command, since it lets no
//! such sequence through.

use std::process::Command;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::attention;
use skel_events::within::exits_within;

const WAIT: Duration = Duration::from_secs(3);
/// The bytes a terminal is sent at the most: several take no more, and cut what is longer.
const MOST: usize = 100_000;
/// The bytes that GNU Screen passes on at once.
const PIECE: usize = 252;
/// A terminal says nothing of what it did with the text, so nothing is promised.
const SENT: &str = "sent to your terminal · paste to check";
/// The way that is left for what cannot be copied.
const FILE: &str = "/copy FILE writes it to a file";

#[cfg(target_os = "macos")]
const TOOLS: &[&[&str]] = &[&["pbcopy"]];
#[cfg(windows)]
const TOOLS: &[&[&str]] = &[&["clip"]];
#[cfg(not(any(target_os = "macos", windows)))]
const TOOLS: &[&[&str]] = &[
    &["wl-copy"],
    &["xclip", "-selection", "clipboard"],
    &["xsel", "-ib"],
];

/// Writes `text` to the clipboard; what came of it, for the person. `say` sends the terminal a
/// sequence, and `runs` runs a command with the text and says whether it went well.
pub(crate) fn copy(
    text: &str,
    env: &dyn Fn(&str) -> Option<String>,
    runs: &dyn Fn(&[&str], &str) -> bool,
    say: &dyn Fn(&str),
) -> String {
    let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    let remote = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .into_iter()
        .any(set);
    // With a display of its own the other machine's clipboard is the person's too.
    if (!remote || set("DISPLAY")) && TOOLS.iter().any(|tool| runs(tool, text)) {
        return format!(
            "copied the last answer, {} characters",
            text.chars().count()
        );
    }
    // No tool worked: the terminal may take it, here as over SSH.
    let names: Vec<&str> = TOOLS
        .iter()
        .filter_map(|tool| tool.first())
        .copied()
        .collect();
    let names = names.join(", ");
    if text.len() > MOST {
        return match remote {
            true => format!("too long to send through the terminal · {FILE}"),
            false => format!("could not copy: none of these works ({names}) · {FILE}"),
        };
    }
    if !(set("TMUX") && runs(&["tmux", "load-buffer", "-w", "-"], text)) {
        say(&sequence(text, env));
    }
    match remote {
        true => SENT.into(),
        // With one of them it would be sure.
        false => format!("{SENT} · none of these works ({names})"),
    }
}

/// What asks the terminal to take `text`, through what stands between.
fn sequence(text: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let plain = format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
    if attention::garbles(env) {
        // GNU Screen would print what it does not know.
        let pieces = plain.as_bytes().chunks(PIECE);
        return pieces
            .map(|piece| format!("\x1bP{}\x1b\\", String::from_utf8_lossy(piece)))
            .collect();
    }
    let tmux = env("TERM").is_some_and(|term| term.starts_with("tmux")) || env("TMUX").is_some();
    match tmux {
        true => {
            let passed = plain.replace('\x1b', "\x1b\x1b");
            format!("\x1bPtmux;{passed}\x1b\\{plain}")
        }
        false => plain,
    }
}

/// Runs `command` with `text` on its input.
pub(crate) fn runs(command: &[&str], text: &str) -> bool {
    let Some((name, args)) = command.split_first() else {
        return false;
    };
    let mut command = Command::new(name);
    command.args(args);
    exits_within(command, text.as_bytes().to_vec(), WAIT)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// What is told, what is run and what the terminal is sent, where `works` names the commands
    /// that go well.
    fn copied(text: &str, vars: &[(&str, &str)], works: &[&str]) -> (String, Vec<String>, String) {
        let (ran, sent) = (RefCell::new(vec![]), RefCell::new(String::new()));
        let env = |name: &str| {
            let found = vars.iter().find(|(own, _)| *own == name);
            found.map(|(_, value)| (*value).to_string())
        };
        let runs = |command: &[&str], _: &str| {
            ran.borrow_mut().push(command[0].to_string());
            works.contains(&command[0])
        };
        let told = copy(text, &env, &runs, &|text| sent.borrow_mut().push_str(text));
        (told, ran.into_inner(), sent.into_inner())
    }

    #[test]
    fn the_systems_own_tool_is_used_on_this_machine() {
        let tool = TOOLS[0][0];
        let (told, ran, sent) = copied("né", &[], &[tool]);
        assert_eq!(told, "copied the last answer, 2 characters");
        assert_eq!((ran, sent), (vec![tool.to_string()], String::new()));
    }

    #[test]
    fn without_a_tool_that_works_the_terminal_is_asked_here_too() {
        let names: Vec<&str> = TOOLS.iter().map(|tool| tool[0]).collect();
        let names = names.join(", ");
        let (told, ran, sent) = copied("a", &[], &[]);
        assert_eq!(
            told,
            format!("sent to your terminal · paste to check · none of these works ({names})")
        );
        assert_eq!(ran.len(), TOOLS.len());
        assert_eq!(sent, "\x1b]52;c;YQ==\x07");
        // As over SSH: tmux by its own command, and GNU Screen in pieces.
        let tmux = ("TMUX", "/tmp/tmux-1/default,1,0");
        let (told, ran, sent) = copied("a", &[tmux], &["tmux"]);
        assert!(told.starts_with("sent to your terminal · paste to check"));
        assert_eq!((ran.last().unwrap().as_str(), sent.as_str()), ("tmux", ""));
        let (.., sent) = copied("a", &[tmux], &[]);
        assert_eq!(
            sent,
            "\x1bPtmux;\x1b\x1b]52;c;YQ==\x07\x1b\\\x1b]52;c;YQ==\x07"
        );
        let (.., sent) = copied(&"x".repeat(600), &[("STY", "1.pts")], &[]);
        assert!(sent.matches("\x1bP").count() > 2 && !sent.starts_with("\x1b]"));
        // What the terminal is sent is base64 whatever the answer says.
        let (.., sent) = copied("\x07\x1b]52;c;eA==\x07\x1b[2J", &[], &[]);
        let inner = sent
            .strip_prefix("\x1b]52;c;")
            .and_then(|rest| rest.strip_suffix('\x07'));
        assert!(
            inner.is_some_and(|inner| inner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))),
            "{sent:?}"
        );
    }

    #[test]
    fn what_is_too_long_for_the_terminal_names_the_file() {
        let long = "x".repeat(MOST + 1);
        let (told, _, sent) = copied(&long, &[], &[]);
        assert!(
            told.starts_with("could not copy: none of these works (")
                && told.ends_with(" · /copy FILE writes it to a file")
                && sent.is_empty(),
            "{told}"
        );
        let ssh = ("SSH_CONNECTION", "1.2.3.4 5 6.7.8.9 22");
        let (told, ran, sent) = copied(&long, &[ssh], &[]);
        assert_eq!(
            told,
            "too long to send through the terminal · /copy FILE writes it to a file"
        );
        assert!(ran.is_empty() && sent.is_empty());
        // At the limit it still goes.
        let (told, _, sent) = copied(&"x".repeat(MOST), &[ssh], &[]);
        assert!(told.starts_with("sent") && !sent.is_empty());
    }

    #[test]
    fn over_ssh_the_terminal_is_asked_and_nothing_is_promised() {
        let tool = TOOLS[0][0];
        let ssh = ("SSH_CONNECTION", "1.2.3.4 5 6.7.8.9 22");
        let (told, ran, sent) = copied("hi", &[ssh], &[tool]);
        assert_eq!(told, "sent to your terminal · paste to check");
        assert!(ran.is_empty());
        assert_eq!(sent, "\x1b]52;c;aGk=\x07");
        // tmux takes it by its own command, and else both ways are tried.
        let tmux = ("TMUX", "/tmp/tmux-1/default,1,0");
        let (_, ran, sent) = copied("hi", &[ssh, tmux], &["tmux"]);
        assert_eq!((ran, sent), (vec!["tmux".to_string()], String::new()));
        let (.., sent) = copied("hi", &[ssh, tmux], &[]);
        assert_eq!(
            sent,
            "\x1bPtmux;\x1b\x1b]52;c;aGk=\x07\x1b\\\x1b]52;c;aGk=\x07"
        );
        let screen = [ssh, ("TERM", "screen"), ("STY", "1.pts")];
        let (.., sent) = copied(&"x".repeat(600), &screen, &[]);
        assert!(sent.matches("\x1bP").count() > 2 && !sent.starts_with("\x1b]"));
    }
}
