//! A whole conversation as Markdown: what the person and the model said, with a line for each command
//! and each file that was edited.

use std::path::Path;

use codex_protocol::items::AgentMessageContent;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::SessionMetaLine;
use codex_rollout::RolloutItem;
use skel_events::one_row;

use crate::tui;

/// The conversation on record in `file`.
pub async fn read(file: &Path, meta: &SessionMetaLine) -> anyhow::Result<String> {
    let mut lines = codex_rollout::open_rollout_line_reader(file).await?;
    let mut out = format!(
        "# Session {}\n\n- Folder: {}\n- Started: {}\n",
        meta.meta.id,
        code(&meta.meta.cwd.to_string_lossy()),
        one_row(&meta.meta.timestamp)
    );
    let mut who = "";
    while let Some(line) = lines.next_line().await? {
        let Ok(line) = codex_rollout::parse_rollout_line(&line) else {
            continue;
        };
        let RolloutItem::EventMsg {
            event: EventMsg::ItemCompleted(event),
            ..
        } = line.item
        else {
            continue;
        };
        let (from, text) = match event.item {
            TurnItem::UserMessage(own) => ("You", own.message()),
            TurnItem::AgentMessage(own) => {
                let parts = own.content.iter().map(|part| match part {
                    AgentMessageContent::Text { text } => text.as_str(),
                });
                ("Skel", parts.collect())
            }
            TurnItem::CommandExecution(own) => {
                let command = tui::command_text(&own.command);
                ("Skel", format!("- Ran {}", code(&command)))
            }
            TurnItem::FileChange(own) if own.status == Some(PatchApplyStatus::Completed) => {
                let mut names: Vec<_> = own.changes.keys().collect();
                names.sort();
                let names = names
                    .iter()
                    .map(|own| format!("- Edited {}", code(&own.to_string_lossy())));
                ("Skel", names.collect::<Vec<_>>().join("\n"))
            }
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        // Each message of the person stands under a heading of its own.
        if who != from || from == "You" {
            out.push_str(&format!("\n## {from}\n"));
            who = from;
        }
        out.push_str(&format!("\n{}\n", text.trim_end()));
    }
    Ok(out)
}

/// `text` on one row as code, whatever backticks are in it.
fn code(text: &str) -> String {
    let text = one_row(text);
    let runs = text.split(|c| c != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or_default() + 1);
    match fence.len() {
        1 => format!("`{text}`"),
        _ => format!("{fence} {text} {fence}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_holds_whatever_is_in_it() {
        assert_eq!(code("ls a"), "`ls a`");
        assert_eq!(code("echo `date`"), "`` echo `date` ``");
        assert_eq!(code("a ``` b"), "```` a ``` b ````");
        assert!(!code("a\nb").contains('\n'));
    }
}
