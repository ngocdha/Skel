//! A session that a crash ended while a command, a patch or a tool of an MCP server ran. What that
//! did is not known, so the person is asked before the model gets another request: they can look
//! first.

use std::path::Path;

use codex_mcp::unseen;
use codex_thread_store::scan_tool_journal;
use skel_tui::Subject;

/// What a crash cut off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutOff {
    pub title: &'static str,
    /// The command, the patch by its files, or the tool with its arguments.
    pub what: String,
    pub facts: [(&'static str, &'static str); 2],
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Was {
    Command,
    Patch,
    /// A tool of an MCP server.
    Tool,
}

impl CutOff {
    pub(crate) fn new(what: String, was: Was) -> Self {
        let (title, look) = match was {
            Was::Patch => (
                "This session ended while a patch was applied. Go on?",
                "the files it names. A .skel-*.tmp beside one is a write that did not finish: delete it",
            ),
            Was::Command => (
                "This session ended while a command ran. Go on?",
                "the files, and what it did elsewhere",
            ),
            Was::Tool => (
                "This session ended while a tool of an MCP server ran. Go on?",
                "what the tool works on: the files, or the service that its server is for",
            ),
        };
        Self {
            title,
            what,
            facts: [
                (
                    "outcome",
                    "unknown: it ran in whole, in part or not at all. Skel does not run it again",
                ),
                ("look at", look),
            ],
        }
    }

    /// In the session's file, unless something was said since.
    pub async fn in_file(path: &Path) -> anyhow::Result<Option<Self>> {
        // By the store's own rules, which take a record that was written twice.
        let cut_off = scan_tool_journal(path).await?.cut_off();
        Ok(cut_off.map(|own| {
            let was = match (own.is_patch(), own.is_of_server()) {
                (true, _) => Was::Patch,
                (_, true) => Was::Tool,
                _ => Was::Command,
            };
            let what = match was {
                // The arguments, as its question has them.
                Was::Tool => unseen::written_out(&own.what()).into_owned(),
                Was::Command | Was::Patch => own.what(),
            };
            Self::new(what, was)
        }))
    }

    pub fn subject(&self) -> Subject {
        Subject::Command(self.what.clone())
    }
}

/// How to go on where nobody can be asked.
pub const CONFIRM: &str = "--confirm-cut-off";
