//! What the patches on a session's record come to, as one patch that `git apply` takes.
//!
//! For each patch the record has the lines that changed with their numbers, as Core compared the
//! file before and after, and the whole text of a new or a deleted file. It does not have what a
//! file said that a "new" one took the place of.
//!
//! The patches cannot stand one after the other. Git reads a file that is renamed or deleted as it
//! was before all of them, and so loses without a word what an earlier one changed. So each file is
//! followed through them here, and what became of it is said once. Only a file whose text nobody
//! saw whole has its patches one by one, which Git does add up.

use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;
use codex_protocol::items::TurnItem;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::FileChange;
use codex_protocol::protocol::PatchApplyStatus;
use codex_rollout::RolloutItem;

pub struct Recorded {
    pub patches: String,
    /// What is not in them that one could look for.
    pub notes: Vec<String>,
}

/// The patches on record in `file`, with names from `top` on.
pub async fn read(file: &Path, top: &Path) -> anyhow::Result<Recorded> {
    let mut lines = codex_rollout::open_rollout_line_reader(file).await?;
    let mut files = Files::default();
    while let Some(line) = lines.next_line().await? {
        let Ok(line) = codex_rollout::parse_rollout_line(&line) else {
            continue;
        };
        let RolloutItem::EventMsg { event, .. } = line.item else {
            continue;
        };
        let (changes, status) = match event {
            EventMsg::ItemCompleted(event) => match event.item {
                TurnItem::FileChange(item) => (item.changes, item.status),
                _ => continue,
            },
            // How a session with the older kind of record has it.
            EventMsg::PatchApplyEnd(event) => (event.changes, Some(event.status)),
            _ => continue,
        };
        let mut changes: Vec<_> = changes.into_iter().collect();
        changes.sort_by(|one, other| one.0.cmp(&other.0));
        match status {
            Some(PatchApplyStatus::Completed) => {
                for (path, change) in changes {
                    files.change(path, change);
                }
            }
            Some(PatchApplyStatus::Failed) => {
                let names = changes.iter().map(|(path, _)| path.to_string_lossy());
                files.notes.push(format!(
                    "Left out: a patch that failed. Some of it may have been written to {}",
                    names.collect::<Vec<_>>().join(", ")
                ));
            }
            Some(PatchApplyStatus::Declined) | None => {}
        }
    }
    Ok(files.finish(top))
}

/// What became of one file.
#[derive(Debug, Default)]
struct File {
    /// Where it was before the session, unless the session made it.
    before: Option<PathBuf>,
    /// Where it is, unless it was deleted.
    now: Option<PathBuf>,
    /// Its whole text before the session and now, once the record gave it away.
    texts: Option<(String, String)>,
    /// Until then, what changed in it.
    diffs: Vec<String>,
}

#[derive(Default)]
struct Files {
    files: Vec<File>,
    /// Where a file is that the record does not say enough of.
    lost: HashSet<PathBuf>,
    notes: Vec<String>,
}

impl Files {
    fn change(&mut self, path: PathBuf, change: FileChange) {
        let to = match &change {
            FileChange::Update { move_path, .. } => move_path.clone(),
            _ => None,
        };
        if self.lost.contains(&path) {
            self.lost.extend(to);
            return;
        }
        let makes = matches!(change, FileChange::Add { .. });
        let was = |own: &File| own.before.as_ref() == Some(&path);
        let at = self.files.iter().position(|own| {
            // One that was deleted can be made again.
            own.now.as_ref() == Some(&path) || makes && own.now.is_none() && was(own)
        });
        let unseen = at.is_none() && !makes && self.files.iter().any(was);
        let mut file = match at {
            Some(at) => self.files.remove(at),
            None if makes => File {
                now: Some(path.clone()),
                texts: Some(Default::default()),
                ..File::default()
            },
            None => File {
                before: Some(path.clone()),
                now: Some(path.clone()),
                ..File::default()
            },
        };
        let taken = to.as_ref().is_some_and(|to| {
            *to != path && self.files.iter().any(|own| own.now.as_ref() == Some(to))
        });
        let done = if taken {
            Err(anyhow::anyhow!("it took the place of another file"))
        } else if unseen {
            Err(anyhow::anyhow!(
                "something else made it again once it was gone"
            ))
        } else {
            file.change(&path, change)
        };
        match done {
            // What the session made and deleted was never there.
            Ok(()) if file.before.is_none() && file.now.is_none() => {}
            Ok(()) => {
                let at = at.unwrap_or(self.files.len());
                self.files.insert(at, file);
            }
            Err(why) => {
                self.notes.push(left_out(&path, &why));
                self.files.retain(|own| own.now != to || to.is_none());
                self.lost.extend([Some(path), to].into_iter().flatten());
            }
        }
    }

    fn finish(self, top: &Path) -> Recorded {
        let Self {
            files, mut notes, ..
        } = self;
        let mut patches = String::new();
        for file in &files {
            match file.patch(top) {
                Ok(patch) => patches.push_str(&patch),
                Err(why) => {
                    let path = file.now.as_ref().or(file.before.as_ref());
                    notes.extend(path.map(|path| left_out(path, &why)));
                }
            }
        }
        Recorded { patches, notes }
    }
}

fn left_out(path: &Path, why: &anyhow::Error) -> String {
    format!("Left out: {}: {why}", path.display())
}

impl File {
    fn change(&mut self, path: &Path, change: FileChange) -> anyhow::Result<()> {
        match change {
            FileChange::Add { content } => {
                let texts = self.texts.as_mut();
                let (_, now) = texts.context(
                    "it was written anew, and the record does not have the text it had until then",
                )?;
                *now = content;
                self.now = Some(path.into());
            }
            FileChange::Delete { content } => {
                if self.texts.is_none() {
                    let mut before = content;
                    for diff in std::mem::take(&mut self.diffs).iter().rev() {
                        before = step(&before, diff, '+', '-')?;
                    }
                    self.texts = Some((before, String::new()));
                }
                self.now = None;
            }
            FileChange::Update {
                unified_diff,
                move_path,
            } => {
                // Core takes a lone carriage return for the end of a line, and Git does not.
                ensure!(
                    !unified_diff.replace("\r\n", "\n").contains('\r'),
                    "its lines end in a way that Git does not know"
                );
                match &mut self.texts {
                    Some((_, now)) => *now = step(now, &unified_diff, '-', '+')?,
                    None if unified_diff.is_empty() => {}
                    None => self.diffs.push(unified_diff),
                }
                if move_path.is_some() {
                    self.now = move_path;
                }
            }
        }
        Ok(())
    }

    fn patch(&self, top: &Path) -> anyhow::Result<String> {
        let name = |path: &Path| {
            let below = path.strip_prefix(top);
            let below = below.ok().filter(|below| {
                let mut parts = below.components();
                parts.all(|part| matches!(part, std::path::Component::Normal(_)))
            });
            let below = below.with_context(|| format!("it is outside {}", top.display()))?;
            let names: Vec<_> = below.iter().map(|name| name.to_string_lossy()).collect();
            Ok::<_, anyhow::Error>(names.join("/"))
        };
        let old = self.before.as_deref().map(name).transpose()?;
        let new = self.now.as_deref().map(name).transpose()?;
        // One of the two is there. Git repeats it where the other is not.
        let either = old.as_deref().or(new.as_deref()).unwrap_or_default();
        let a = quoted("a/", either);
        let b = quoted("b/", new.as_deref().unwrap_or(either));
        let head = format!("diff --git {a} {b}\n");
        let (before, now) = match &self.texts {
            Some((before, now)) => (before.as_str(), now.as_str()),
            None => ("", ""),
        };
        Ok(match (&old, &new) {
            (None, _) => {
                let lines = whole("", now, "/dev/null", &b);
                format!("{head}new file mode 100644\n{lines}")
            }
            (_, None) => {
                let lines = whole(before, "", &a, "/dev/null");
                format!("{head}deleted file mode 100644\n{lines}")
            }
            (Some(old), Some(new)) => {
                let mut out = String::new();
                if old != new {
                    let (from, to) = (quoted("", old), quoted("", new));
                    out = format!("{head}rename from {from}\nrename to {to}\n");
                }
                // From here on it has its new name.
                let a = quoted("a/", new);
                let head = format!("diff --git {a} {b}\n");
                if before != now {
                    out.push_str(&head);
                    out.push_str(&whole(before, now, &a, &b));
                }
                for diff in &self.diffs {
                    out.push_str(&format!("{head}--- {a}\n+++ {b}\n{diff}"));
                }
                out
            }
        })
    }
}

/// `text` after the hunks of `diff`, which take the lines with `from` out and put those with `to`
/// in. The other way round it is the text before them. Fails where `text` does not have the lines.
fn step(text: &str, diff: &str, from: char, to: char) -> anyhow::Result<String> {
    let changed = "something else changed it between two patches";
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = String::new();
    let mut at = 0;
    let mut rows = diff.split_inclusive('\n').peekable();
    while let Some(row) = rows.next() {
        // `@@ -8,2 +8,2 @@`
        let place = row
            .strip_prefix("@@ ")
            .context("a diff on record is broken")?;
        let place = place.split(' ').find_map(|range| range.strip_prefix(from));
        let mut place = place
            .unwrap_or_default()
            .split(',')
            .map(str::parse::<usize>);
        let first = place
            .next()
            .and_then(Result::ok)
            .context("a diff on record is broken")?;
        // Where no line is taken out, it is the one before.
        let none = place.next().is_some_and(|count| count == Ok(0));
        let first = if none { first } else { first.saturating_sub(1) };
        out.extend(lines.get(at..first).context(changed)?.iter().copied());
        at = first;
        while let Some(row) = rows.next_if(|row| !row.starts_with("@@ ")) {
            // The line before it has no end.
            let ends = !rows.peek().is_some_and(|next| next.starts_with('\\'));
            let line = row.get(1..).unwrap_or_default();
            let line = if ends {
                line
            } else {
                line.trim_end_matches('\n')
            };
            if row.starts_with([' ', from]) {
                ensure!(lines.get(at) == Some(&line), "{changed}");
                at += 1;
            }
            if row.starts_with([' ', to]) {
                out.push_str(line);
            }
        }
    }
    out.extend(lines.get(at..).context(changed)?.iter().copied());
    Ok(out)
}

/// The hunk that puts one whole text in the place of another, under both names. Nothing where both
/// are empty, as Git has it.
pub fn whole(before: &str, now: &str, a: &str, b: &str) -> String {
    if before == now {
        return String::new();
    }
    let range = |text: &str| match text.split_inclusive('\n').count() {
        0 => "0,0".to_string(),
        count => format!("1,{count}"),
    };
    let (old, new) = (range(before), range(now));
    let mut out = format!("--- {a}\n+++ {b}\n@@ -{old} +{new} @@\n");
    for (text, sign) in [(before, '-'), (now, '+')] {
        for line in text.split_inclusive('\n') {
            out.push(sign);
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    out
}

/// The name as Git writes it: in quotes where a byte of it could be taken for something else.
fn quoted(side: &str, name: &str) -> String {
    let plain = |b: u8| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\');
    if name.bytes().all(plain) {
        return format!("{side}{name}");
    }
    let mut out = format!("\"{side}");
    for b in name.bytes() {
        match b {
            b if plain(b) || b == b' ' => out.push(char::from(b)),
            b => out.push_str(&format!("\\{b:03o}")),
        }
    }
    out.push('"');
    out
}

#[cfg(all(test, unix))]
#[path = "recorded_tests.rs"]
mod tests;
