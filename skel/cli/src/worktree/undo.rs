//! Takes back what one turn did to a file, for the person who asked for it. The file has to be as that
//! turn left it wherever the turn changed it: nothing is looked for elsewhere in it, so a file that went
//! on since is left alone.

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use skel_events::Change;
use skel_events::Edit;
use skel_events::one_row;

use super::Checkout;
use super::brought;
use super::review::Work;
use super::swap;
use super::swap::New;
use super::swap::Put;

/// A file on its way back.
struct File {
    /// What is there now.
    was: Option<swap::Read>,
    /// What it is to have.
    text: Option<String>,
    /// Its permissions, where something had it before.
    mode: Option<libc::mode_t>,
}

/// What there is to write for some changes to be undone.
pub struct Plan {
    pub top: PathBuf,
    pub puts: Vec<Put>,
    /// The names of the files, each with what it has now and what it is to have.
    pub texts: Vec<(PathBuf, Option<String>, Option<String>)>,
    /// What is written comes from here.
    pub room: tempfile::TempDir,
}

/// Undoes `changes`, the last first: all of them, or none.
pub fn undo(work: &Work, changes: &[Change]) -> anyhow::Result<()> {
    let plan = plan(work, changes)?;
    swap::into(&plan.top, &plan.puts)
}

/// Finds out what undoing `changes` takes, and changes nothing.
pub fn plan(work: &Work, changes: &[Change]) -> anyhow::Result<Plan> {
    let folder = work.folder.canonicalize();
    let folder = folder.context("the session's folder no longer exists")?;
    let checkout = Checkout::around(&folder)?;
    let checkout = checkout.context("the session's folder is not in a Git checkout")?;
    let below = folder.strip_prefix(&checkout.top)?;
    let name = |path: &Path| -> anyhow::Result<PathBuf> {
        // The session knows its folder by its own name.
        let own = path.strip_prefix(&work.folder);
        let own = own.or_else(|_| path.strip_prefix(&folder));
        let own = own.map(|own| below.join(own));
        own.with_context(|| format!("{} is outside the session's folder", shown(path)))
    };
    let mut files: BTreeMap<PathBuf, File> = BTreeMap::new();
    for change in changes.iter().rev() {
        let from = name(&change.path)?;
        let now = change.moved_to.as_deref().map(name).transpose()?;
        let now = now.unwrap_or_else(|| from.clone());
        let own = read(&mut files, &checkout.top, &now)?;
        let since = || format!("{} has changed since", shown(&now));
        let (text, mode) = match &change.edit {
            Edit::Added(text) => {
                ensure!(own.text.as_ref() == Some(text), since());
                own.text = None;
                continue;
            }
            Edit::Removed(text) => {
                ensure!(own.text.is_none(), "{} exists again", shown(&now));
                own.text = Some(text.clone());
                continue;
            }
            Edit::Changed(diff) => {
                let before = own.text.as_deref().and_then(|text| back(text, diff));
                (before.with_context(since)?, own.mode)
            }
        };
        if now != from {
            own.text = None;
            let own = read(&mut files, &checkout.top, &from)?;
            ensure!(own.text.is_none(), "{} exists again", shown(&from));
            (own.text, own.mode) = (Some(text), mode);
        } else {
            own.text = Some(text);
        }
    }

    let room = brought::room(&work.home)?;
    let (mut puts, mut texts) = (vec![], vec![]);
    for (at, (name, file)) in files.into_iter().enumerate() {
        if file.was.as_ref().map(|own| &own.text) == file.text.as_ref() {
            continue;
        }
        let was = file.was.as_ref().map(|own| own.text.clone());
        texts.push((name.clone(), was, file.text.clone()));
        let new = match file.text {
            // A patch that adds a file can write over one, and does not tell what that had.
            None if is_committed(&checkout, &work.base, &name)? => {
                bail!(
                    "{} is in a commit, so Skel does not delete it",
                    shown(&name)
                )
            }
            None => New::Nothing,
            Some(text) => {
                let from = room.path().join(at.to_string());
                std::fs::write(&from, text)?;
                match file.mode {
                    Some(mode) => New::Like(from, mode),
                    None => New::File(from, false),
                }
            }
        };
        let was = file.was.map(|own| own.stamp);
        puts.push(Put { name, was, new });
    }
    Ok(Plan {
        top: checkout.top,
        puts,
        texts,
        room,
    })
}

fn shown(name: &Path) -> String {
    one_row(&name.to_string_lossy())
}

fn read<'a>(
    files: &'a mut BTreeMap<PathBuf, File>,
    top: &Path,
    name: &Path,
) -> anyhow::Result<&'a mut File> {
    if !files.contains_key(name) {
        let was = swap::read(top, name).with_context(|| shown(name))?;
        let file = File {
            text: was.as_ref().map(|own| own.text.clone()),
            mode: was.as_ref().map(|own| own.mode),
            was,
        };
        files.insert(name.into(), file);
    }
    files.get_mut(name).context("it was put there")
}

/// Whether the commit that the session began at has `name`, or the one that is checked out.
fn is_committed(checkout: &Checkout, base: &str, name: &Path) -> anyhow::Result<bool> {
    let git = checkout.git(&checkout.top);
    let name = name.to_str().context("its name is not valid text")?;
    for commit in [base, "HEAD"] {
        if git
            .ask(&["cat-file", "-e", &format!("{commit}:{name}")])?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The text that `diff` made `text` of. `None` if the lines that it left are not all in their places.
fn back(text: &str, diff: &str) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut diff = diff.split_inclusive('\n').peekable();
    while diff.next_if(|line| !line.starts_with("@@ ")).is_some() {}
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut any = false;
    while let Some(head) = diff.next() {
        let mut sides = head.strip_prefix("@@ -")?.split(' ');
        let (_, mut olds) = range(sides.next()?)?;
        let (first, mut news) = range(sides.next()?.strip_prefix('+')?)?;
        // Of no lines it names the one before them.
        let first = if news == 0 {
            first
        } else {
            first.checked_sub(1)?
        };
        out.extend(lines.get(at..first)?.iter().copied());
        at = first;
        while olds > 0 || news > 0 {
            let line = diff.next()?;
            let (sign, mut line) = match line.chars().next()? {
                // An empty line that stayed can have lost its sign.
                '\n' => (' ', line),
                sign => (sign, &line[sign.len_utf8()..]),
            };
            // The next row says that this line has no end.
            if diff.next_if(|next| next.starts_with('\\')).is_some() {
                line = line.strip_suffix('\n')?;
            }
            if matches!(sign, ' ' | '+') {
                news = news.checked_sub(1)?;
                (lines.get(at) == Some(&line)).then_some(())?;
                at += 1;
            }
            match sign {
                ' ' | '-' => {
                    olds = olds.checked_sub(1)?;
                    out.push_str(line);
                }
                '+' => {}
                _ => return None,
            }
        }
        any = true;
    }
    out.extend(lines.get(at..)?.iter().copied());
    any.then_some(out)
}

/// `FIRST,COUNT`, or `FIRST` alone for one line.
fn range(text: &str) -> Option<(usize, usize)> {
    let (first, count) = text.trim_end().split_once(',').unwrap_or((text, "1"));
    Some((first.trim_end().parse().ok()?, count.parse().ok()?))
}

#[cfg(test)]
#[path = "undo_tests.rs"]
mod tests;
