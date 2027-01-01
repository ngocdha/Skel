//! What the saved sessions used, by day and model, for the desktop window. It is read from their
//! records on this computer, which have what the server said of each request. Money is counted only with
//! the price that a profile names, for that profile's own model.

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use chrono::DateTime;
use chrono::Local;
use chrono::Utc;
use codex_core_api::AbsolutePathBuf;
use codex_rollout::RolloutItem;
use skel_events::past::Spending;
use skel_events::past::Spent;

use crate::budget;
use crate::config;

/// The most days that are counted.
const MOST: u32 = 90;
/// How long it may take. What was used last is read first.
const WAIT: Duration = Duration::from_secs(15);
/// What a line with the use of one request has in it.
const RECORD: &str = "token_usage_record";

/// A day, a profile and a model.
type Of = (String, String, String);

/// What was used in the last `days` days, the last day first.
pub async fn of(home: &AbsolutePathBuf, days: u32) -> anyhow::Result<Spending> {
    let days = days.clamp(1, MOST);
    let since = Utc::now() - chrono::Duration::days(days.into());
    let mut spending = Spending {
        days,
        ..Spending::default()
    };
    let mut rows: BTreeMap<Of, Spent> = BTreeMap::new();
    let deadline = Instant::now() + WAIT;
    for file in files(home, since) {
        if Instant::now() > deadline {
            spending.cut = true;
            break;
        }
        // One that cannot be read is no reason to tell nothing of the others.
        let counted = count(&file, since, deadline, &mut rows).await;
        match counted {
            Ok(Counted::Some) => spending.sessions += 1,
            Ok(Counted::Nothing) => {}
            Ok(Counted::Cut) => {
                spending.sessions += 1;
                spending.cut = true;
            }
            Err(_) => spending.cut = true,
        }
    }
    let mut prices: BTreeMap<String, Option<(String, budget::Price)>> = BTreeMap::new();
    for row in rows.values_mut() {
        if !prices.contains_key(&row.profile) {
            let price = price(home, &row.profile).await;
            prices.insert(row.profile.clone(), price);
        }
        if let Some(Some((model, price))) = prices.get(&row.profile)
            && *model == row.model
        {
            row.cost = Some(price.dollars(row.input, row.cached, row.written, row.output));
        }
    }
    spending.rows = rows.into_values().rev().collect();
    Ok(spending)
}

/// The model that `profile` names, and its price.
async fn price(home: &AbsolutePathBuf, profile: &str) -> Option<(String, budget::Price)> {
    let own = config::peek(home, &profile.parse().ok()?).await.ok()?;
    let price = budget::Price::of(own.skel?.price?).ok()?;
    Some((own.model?, price))
}

/// The records that something was written to since then, the last one first.
fn files(home: &Path, since: DateTime<Utc>) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut folders = vec![home.join("sessions"), home.join("archived_sessions")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            let written = entry.metadata().and_then(|own| own.modified());
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(".jsonl"))
                && let Ok(written) = written
                && DateTime::<Utc>::from(written) >= since
            {
                found.push((written, path));
            }
        }
    }
    found.sort();
    found.into_iter().rev().map(|(_, path)| path).collect()
}

#[derive(PartialEq, Eq)]
enum Counted {
    Nothing,
    Some,
    Cut,
}

async fn count(
    file: &Path,
    since: DateTime<Utc>,
    deadline: Instant,
    rows: &mut BTreeMap<Of, Spent>,
) -> anyhow::Result<Counted> {
    let meta = codex_rollout::read_session_meta_line(file).await?.meta;
    let profile = meta.route.map(|route| route.profile).unwrap_or_default();
    let mut lines = codex_rollout::open_rollout_line_reader(file).await?;
    let mut counted = Counted::Nothing;
    let mut read = 0_usize;
    while let Some(line) = lines.next_line().await? {
        read += 1;
        if read.is_multiple_of(1_000) && Instant::now() > deadline {
            return Ok(Counted::Cut);
        }
        if !line.contains(RECORD) {
            continue;
        }
        let Ok(line) = codex_rollout::parse_rollout_line(&line) else {
            continue;
        };
        let RolloutItem::TokenUsageRecord(own) = line.item else {
            continue;
        };
        let Ok(at) = DateTime::parse_from_rfc3339(&line.timestamp) else {
            continue;
        };
        // A session that goes on from another one has the records of that one too.
        if at < since || own.thread_id != meta.id {
            continue;
        }
        let day = at.with_timezone(&Local).format("%Y-%m-%d").to_string();
        let model = own.model.unwrap_or_else(|| "unknown".into());
        let row = rows
            .entry((day.clone(), profile.clone(), model.clone()))
            .or_insert_with(|| Spent {
                day,
                model,
                profile: profile.clone(),
                ..Spent::default()
            });
        let number = |own: i64| u64::try_from(own).unwrap_or_default();
        row.requests += 1;
        row.input += number(own.usage.input_tokens);
        row.cached += number(own.usage.cached_input_tokens);
        row.written += number(own.usage.cache_write_input_tokens);
        row.output += number(own.usage.output_tokens);
        counted = Counted::Some;
    }
    Ok(counted)
}

#[cfg(test)]
#[path = "spending_tests.rs"]
mod tests;
