//! What a session's record says of its turns, for going back to before one of them.

use std::path::Path;

use anyhow::Context;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::PatchApplyStatus;
use codex_rollout::RolloutItem;
use codex_rollout::RolloutRecorder;
use skel_events::past::Point;

use crate::tui;
use crate::worktree::back::Done;

/// The most that is told of a message or a command.
const LONGEST: usize = 64 * 1024;
const COMMAND: usize = 300;
/// The commands that are told.
const COMMANDS: usize = 50;

async fn items(file: &Path) -> anyhow::Result<Vec<RolloutItem>> {
    let read = RolloutRecorder::load_rollout_items(file).await;
    Ok(read.context("could not read the session's record")?.0)
}

/// The turns on record in `file` that a message of the person began, the oldest first.
pub async fn points(file: &Path) -> anyhow::Result<Vec<Point>> {
    Ok(points_in(&items(file).await?))
}

fn points_in(items: &[RolloutItem]) -> Vec<Point> {
    let mut points = vec![];
    let mut turn: Option<Point> = None;
    let mut is_said = false;
    for item in items {
        let RolloutItem::EventMsg { event, .. } = item else {
            continue;
        };
        match event {
            EventMsg::TurnStarted(own) => {
                points.extend(turn.take().filter(|_| is_said));
                is_said = false;
                turn = Some(Point {
                    turn: own.turn_id.clone(),
                    at: own.started_at.and_then(|at| at.try_into().ok()),
                    ..Point::default()
                });
            }
            EventMsg::ItemCompleted(own) => {
                let Some(turn) = turn.as_mut().filter(|turn| turn.turn == own.turn_id) else {
                    continue;
                };
                match &own.item {
                    // What was said to the turn later is a part of it.
                    TurnItem::UserMessage(own) if !is_said => {
                        is_said = true;
                        turn.said = cut(&own.message(), LONGEST);
                    }
                    TurnItem::FileChange(own)
                        if own.status == Some(PatchApplyStatus::Completed) =>
                    {
                        turn.files += own.changes.len();
                    }
                    TurnItem::CommandExecution(_) => turn.commands += 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    points.extend(turn.filter(|_| is_said));
    points
}

/// What was done from `turn` on.
pub async fn since(file: &Path, turn: &str) -> anyhow::Result<Done> {
    since_in(&items(file).await?, turn)
}

fn since_in(items: &[RolloutItem], turn: &str) -> anyhow::Result<Done> {
    let event = |item: &RolloutItem| match item {
        RolloutItem::EventMsg { event, .. } => Some(event.clone()),
        _ => None,
    };
    let mut events = items.iter().filter_map(event);
    let at = events.find_map(|event| match event {
        EventMsg::TurnStarted(own) if own.turn_id == turn => Some(own.started_at),
        _ => None,
    });
    let at = at.context("could not find this turn in the session")?;
    let mut done = Done {
        turn: turn.into(),
        at: at.and_then(|at| at.try_into().ok()),
        ..Done::default()
    };
    let mut more = 0;
    for event in events {
        let EventMsg::ItemCompleted(own) = event else {
            continue;
        };
        match own.item {
            TurnItem::FileChange(own) => match own.status {
                Some(PatchApplyStatus::Completed) => {
                    done.changes.extend(tui::changes(&own.changes));
                }
                // Some of it may be written, which nothing tells.
                Some(PatchApplyStatus::Failed) => done.commands.push("a patch that failed".into()),
                Some(PatchApplyStatus::Declined) | None => {}
            },
            TurnItem::CommandExecution(own) => match done.commands.len() < COMMANDS {
                true => done
                    .commands
                    .push(cut(&tui::command_text(&own.command), COMMAND)),
                false => more += 1,
            },
            TurnItem::McpToolCall(own) => {
                done.commands.push(format!("{}: {}", own.server, own.tool));
            }
            _ => {}
        }
    }
    if more > 0 {
        done.commands.push(format!("and {more} more"));
    }
    Ok(done)
}

/// At most the first `most` bytes of `text`.
fn cut(text: &str, most: usize) -> String {
    match text.len() <= most {
        true => text.into(),
        false => format!("{} …", &text[..text.floor_char_boundary(most)]),
    }
}

#[cfg(test)]
#[path = "past_tests.rs"]
mod tests;
