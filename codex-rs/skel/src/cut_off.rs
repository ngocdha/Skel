//! A session that a crash ended while a command or a patch ran. What that did is not known, so the
//! person is asked before the model gets another request: they can look first.

use std::path::Path;

use codex_history::ToolJournalScan;
use codex_rollout::RolloutRecorder;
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
                    "unknown: it ran in whole, in part or not at all. Skel does not run it again and \
                     tells the model so",
                ),
                ("look at", look),
            ],
        }
    }

    /// In the session's file, unless something was said since.
    pub async fn in_file(path: &Path) -> anyhow::Result<Option<Self>> {
        let (items, ..) = RolloutRecorder::load_rollout_items(path).await?;
        let mut journal = ToolJournalScan::default();
        for item in &items {
            // The store has checked the file by now.
            journal.observe(item).map_err(anyhow::Error::msg)?;
        }
        let cut_off = journal.cut_off();
        Ok(cut_off.map(|call| Self::new(call.what(), call.is_patch())))
    }

    pub fn subject(&self) -> Subject {
        Subject::Command(self.what.clone())
    }
}

/// How to go on where nobody can be asked.
pub const CONFIRM: &str = "--confirm-cut-off";
