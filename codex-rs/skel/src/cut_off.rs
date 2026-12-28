//! A session that a crash ended while a command or a patch ran. What that did is not known, so the
//! person is asked before the model gets another request: they can look first.

use std::path::Path;

use codex_thread_store::scan_tool_journal;
use skel_tui::Subject;

/// What a crash cut off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CutOff {
    pub title: &'static str,
    /// The command, or the patch by its files.
    pub what: String,
    pub facts: [(&'static str, &'static str); 2],
}

impl CutOff {
    pub(crate) fn new(what: String, patch: bool) -> Self {
        let (title, look) = match patch {
            true => (
                "This session ended while a patch was applied. Go on?",
                "the files it names. A .skel-*.tmp beside one is a write that did not finish: delete it",
            ),
            false => (
                "This session ended while a command ran. Go on?",
                "the files, and what it did elsewhere",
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
        Ok(cut_off.map(|own| Self::new(own.what(), own.is_patch())))
    }

    pub fn subject(&self) -> Subject {
        Subject::Command(self.what.clone())
    }
}

/// How to go on where nobody can be asked.
pub const CONFIRM: &str = "--confirm-cut-off";
