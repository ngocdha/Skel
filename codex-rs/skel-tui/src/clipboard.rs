//! The person's clipboard, written by the system's own tool.

use std::process::Command;
use std::time::Duration;

use crate::within::exits_within;

const WAIT: Duration = Duration::from_secs(3);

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

/// Writes `text` to the clipboard; what came of it, for the person.
pub(crate) fn copy(text: &str) -> String {
    let taken = TOOLS.iter().filter_map(|tool| tool.split_first());
    for (name, args) in taken {
        let mut command = Command::new(name);
        command.args(args);
        if exits_within(command, text.as_bytes().to_vec(), WAIT) {
            return format!("copied {} characters", text.chars().count());
        }
    }
    let names: Vec<&str> = TOOLS
        .iter()
        .filter_map(|tool| tool.first())
        .copied()
        .collect();
    format!("no clipboard tool here ({})", names.join(", "))
}
