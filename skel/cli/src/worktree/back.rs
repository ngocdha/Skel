//! The files as they were before a turn, as far as Skel's own edits tell that. What cannot go back stays
//! as it is and is named first, so the person knows it before they say yes.

use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;
use skel_events::Change;
use skel_events::one_row;
use skel_events::past::Back;

use super::brought;
use super::review::Work;
use super::review::said;
use super::swap;
use super::undo;
use super::undo::Plan;

/// The most files that are named as changed by something else.
const MOST: usize = 50;

/// What was done from a turn on, as the session's record has it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub turn: String,
    pub at: Option<u64>,
    /// Skel's own edits, in their order.
    pub changes: Vec<Change>,
    pub commands: Vec<String>,
}

/// What going back would do.
pub fn look(work: &Work, done: &Done) -> anyhow::Result<Back> {
    let (plans, mut stays) = plans(work, &done.changes);
    let files = plans
        .iter()
        .flat_map(|own| &own.texts)
        .map(|(name, ..)| name.clone())
        .collect();
    let mut others = others(work, done);
    if others.len() > MOST {
        let more = others.len() - MOST;
        others.truncate(MOST);
        stays.push(format!("{more} more files have changed since"));
    }
    stays.extend(others.iter().map(|name| {
        format!(
            "{} has changed since, and not by an edit of Skel's",
            one_row(&name.to_string_lossy())
        )
    }));
    Ok(Back {
        turn: done.turn.clone(),
        digest: digest(&plans),
        files,
        stays,
        commands: done.commands.clone(),
        fault: None,
    })
}

/// Goes back, if the files are still as they were for the look with this `digest`.
pub fn restore(work: &Work, done: &Done, wanted: &str) -> anyhow::Result<()> {
    let _lock = brought::lock(&work.home)?;
    let (plans, _) = plans(work, &done.changes);
    ensure!(
        digest(&plans) == wanted,
        "the files have changed since you looked at them. Look again"
    );
    let mut puts = vec![];
    let (mut rooms, mut top) = (vec![], None);
    for plan in plans {
        let Plan {
            top: own,
            puts: more,
            room,
            ..
        } = plan;
        puts.extend(more);
        rooms.push(room);
        top = Some(own);
    }
    match top {
        Some(top) => swap::into(&top, &puts),
        None => Ok(()),
    }
}

pub fn cannot(turn: &str, why: &anyhow::Error) -> Back {
    Back {
        turn: turn.into(),
        fault: Some(said(why)),
        ..Back::default()
    }
}

/// What to do for each file, or for those that go together because one became the other. With why, for
/// those that cannot go back.
fn plans(work: &Work, changes: &[Change]) -> (Vec<Plan>, Vec<String>) {
    let mut groups: Vec<(BTreeSet<&Path>, Vec<usize>)> = vec![];
    for (at, change) in changes.iter().enumerate() {
        let names = [Some(change.path.as_path()), change.moved_to.as_deref()];
        let mut own: BTreeSet<&Path> = names.into_iter().flatten().collect();
        let mut all = vec![at];
        groups.retain_mut(|(names, more)| {
            let apart = names.is_disjoint(&own);
            if !apart {
                own.append(names);
                all.append(more);
            }
            apart
        });
        all.sort_unstable();
        groups.push((own, all));
    }
    let (mut plans, mut stays) = (vec![], vec![]);
    for (_, all) in groups {
        let own: Vec<Change> = all.iter().map(|at| changes[*at].clone()).collect();
        match undo::plan(work, &own) {
            Ok(plan) if plan.puts.is_empty() => {}
            Ok(plan) => plans.push(plan),
            Err(why) => stays.push(format!("{why:#}")),
        }
    }
    (plans, stays)
}

fn digest(plans: &[Plan]) -> String {
    let mut own = Sha256::new();
    let mut add = |part: Option<&[u8]>| {
        own.update(
            part.map_or(u64::MAX, |part| part.len() as u64)
                .to_le_bytes(),
        );
        own.update(part.unwrap_or_default());
    };
    for (name, was, is) in plans.iter().flat_map(|own| &own.texts) {
        add(Some(name.as_os_str().as_encoded_bytes()));
        add(was.as_deref().map(str::as_bytes));
        add(is.as_deref().map(str::as_bytes));
    }
    format!("{:x}", own.finalize())
}

/// Files that are other than when the session began, were written since the turn and that no edit of
/// Skel's is about. One that is gone has no time, so it is among them whenever it went.
fn others(work: &Work, done: &Done) -> Vec<PathBuf> {
    let Some(at) = done.at else { return vec![] };
    let at = UNIX_EPOCH + Duration::from_secs(at);
    let own = done.changes.iter();
    let own: BTreeSet<&Path> = own
        .flat_map(|own| [Some(own.path.as_path()), own.moved_to.as_deref()])
        .flatten()
        .collect();
    let since = |name: &PathBuf| match name.symlink_metadata() {
        Ok(file) => file.modified().unwrap_or(SystemTime::now()) >= at,
        Err(_) => !done.commands.is_empty(),
    };
    let now = work.compared();
    let names = now.changes.into_iter().map(|own| own.path);
    names
        .chain(now.untold)
        .filter(|name| !own.contains(name.as_path()) && since(name))
        .map(|name| match name.strip_prefix(&work.folder) {
            Ok(own) => own.to_path_buf(),
            Err(_) => name,
        })
        .collect()
}

#[cfg(test)]
#[path = "back_tests.rs"]
mod tests;
