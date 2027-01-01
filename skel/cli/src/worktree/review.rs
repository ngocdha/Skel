//! What the desktop window hears of the work in a session's folder.

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Context;
use anyhow::ensure;
use skel_events::Change;
use skel_events::commit::Commit;
use skel_events::commit::Committed;
use skel_events::commit::Uncommitted;
use skel_events::past::Back;
use skel_events::window::Apart;
use skel_events::window::Brought;
use skel_events::window::Compared;

use super::Checkout;
use super::back;
use super::bring;
use super::brought;
use super::changes::Room;
use super::changes::Taken;
use super::commit;
use super::undo;
use crate::export;

/// The work of a session.
pub struct Work {
    pub home: PathBuf,
    /// The session's folder, as the session calls it.
    pub folder: PathBuf,
    /// The commit that it began at.
    pub base: String,
    /// Git is killed once this is set. What is being written is still written to its end.
    pub stop: Arc<AtomicBool>,
}

impl Work {
    pub fn compared(&self) -> Compared {
        self.compare().unwrap_or_else(|why| cannot(&why))
    }

    pub fn bring(&self, digest: &str) -> Brought {
        match bring::bring(self, digest) {
            Ok((into, files)) => Brought::Done { into, files },
            Err(why) => Brought::Refused { why: said(&why) },
        }
    }

    /// Undoes these changes of a turn, or says why not.
    pub fn undo(&self, changes: &[Change]) -> Option<String> {
        let done = undo::undo(self, changes);
        done.err()
            .map(|why| said(&why.context("Nothing was undone")))
    }

    pub fn commit(&self, wanted: &Commit) -> Committed {
        refused(commit::commit(self, wanted))
    }

    pub fn switch(&self, head: &str, branch: &str) -> Committed {
        refused(commit::switch(self, head, branch))
    }

    /// What going back over what was `done` since a turn would do to the files.
    pub fn back(&self, done: &back::Done) -> Back {
        let back = back::look(self, done);
        back.unwrap_or_else(|why| back::cannot(&done.turn, &why))
    }

    /// Goes back over it, or says why not.
    pub fn restore(&self, done: &back::Done, digest: &str) -> Option<String> {
        let done = back::restore(self, done, digest);
        done.err()
            .map(|why| said(&why.context("Nothing was changed")))
    }

    /// Only which files differ and how, for the terminal.
    pub fn differs(&self) -> Compared {
        let told = self.take().and_then(|(taken, _)| self.told(&taken));
        told.map_or_else(
            |why| cannot(&why),
            |(changes, untold)| Compared {
                changes,
                untold,
                ..Compared::default()
            },
        )
    }

    fn compare(&self) -> anyhow::Result<Compared> {
        let (taken, into) = self.take()?;
        let (changes, untold) = self.told(&taken)?;
        let folder = self.folder.canonicalize()?;
        let whole = commit::whole(self, &taken)?;
        let apart = into.map(|into| match bring::plan(self, &taken, &into) {
            Ok(plan) => Apart {
                into: into.top,
                branch: plan.branch,
                digest: plan.digest,
                files: plan.count,
                blocked: plan.refusal,
            },
            Err(why) => Apart {
                into: into.top,
                blocked: Some(said(&why)),
                ..Apart::default()
            },
        });
        let uncommitted = commit::look(&taken, &folder, &whole);
        let uncommitted = uncommitted.unwrap_or_else(|why| Uncommitted {
            blocked: Some(said(&why)),
            ..Uncommitted::default()
        });
        Ok(Compared {
            uncommitted: Some(Box::new(uncommitted)),
            changes,
            untold,
            fault: None,
            git: skel_events::git::read(&self.folder),
            apart,
        })
    }

    /// The files that differ, and those whose lines are not told.
    fn told(&self, taken: &Taken<'_>) -> anyhow::Result<(Vec<Change>, Vec<PathBuf>)> {
        let folder = self.folder.canonicalize()?;
        let told = taken.edits(&folder, &self.base)?;
        // The names are from the top of the checkout on, and the session knows its folder by its own.
        let below = folder.strip_prefix(&taken.checkout.top)?;
        let whole = commit::whole(self, taken)?;
        let missed = taken.missed.iter().filter(|own| {
            own.starts_with(below) && !told.changes.iter().any(|(name, _)| name == *own)
        });
        let untold = told.untold.iter().chain(missed);
        let mut untold: Vec<PathBuf> = untold.map(|own| whole(own)).collect();
        untold.sort();
        untold.dedup();
        let changes = told.changes.into_iter().map(|(name, edit)| Change {
            path: whole(&name),
            moved_to: None,
            edit,
        });
        Ok((changes.collect(), untold))
    }

    /// Takes what is in the folder, or in the whole worktree if it can go back to a main checkout, which
    /// is the second.
    pub(super) fn take(&self) -> anyhow::Result<(Taken<'_>, Option<Checkout>)> {
        ensure!(
            self.folder.is_dir(),
            "the session's folder no longer exists"
        );
        let own = Checkout::around(&self.folder)?;
        let own = own.context("the session's folder is not in a Git checkout")?;
        own.has(&self.base)?;
        let into = bring::main_checkout(&self.home, &own)?;
        let mut kept = None;
        let mut folder = self.folder.canonicalize()?;
        if let Some(into) = &into {
            folder = own.top.clone();
            kept = Some(brought::Memory::of(&self.home, &own.top, &into.top).objects());
        }
        let room = brought::room(&self.home)?;
        let room = Room::new(room, &own, kept.as_deref(), Some(&*self.stop))?;
        Ok((Taken::of(own, &folder, room)?, into))
    }
}

fn refused(done: anyhow::Result<Committed>) -> Committed {
    done.unwrap_or_else(|why| Committed::Refused { why: said(&why) })
}

/// The commit that the checkout around `folder` is at.
pub fn head(folder: &Path) -> Option<String> {
    let own = Checkout::around(folder).ok()??;
    bring::commit(&own.git(&own.top)).ok()?
}

/// How `folder` differs from the commit that the session with the record `file` began at, or from the
/// one it is at now for a session that has no record yet. Git is killed once `stop` is set.
pub async fn since_it_began(
    home: PathBuf,
    folder: PathBuf,
    file: Option<PathBuf>,
    stop: Arc<AtomicBool>,
) -> Compared {
    let base = async {
        let Some(file) = file.filter(|file| file.exists()) else {
            return Ok(None);
        };
        let meta = codex_rollout::read_session_meta_line(&file).await;
        let meta = meta.context("could not read the session's record")?;
        anyhow::Ok(Some(export::base(&meta)?.to_string()))
    };
    let base = match base.await {
        Ok(base) => base,
        Err(why) => return cannot(&why),
    };
    let done = tokio::task::spawn_blocking(move || {
        let Some(base) = base.or_else(|| head(&folder)) else {
            return cannot(&anyhow::anyhow!("the session did not start at a commit"));
        };
        Work {
            home,
            folder,
            base,
            stop,
        }
        .differs()
    });
    done.await.unwrap_or_else(|why| cannot(&why.into()))
}

/// Why nothing can be told of the changes.
pub fn cannot(why: &anyhow::Error) -> Compared {
    let why = anyhow::anyhow!("Could not compare the files: {why:#}");
    Compared {
        fault: Some(said(&why)),
        ..Compared::default()
    }
}

/// `why` as a sentence of its own. What Git says can be long, and its last words are those that count.
pub fn said(why: &anyhow::Error) -> String {
    const MOST: usize = 600;
    let why = format!("{why:#}");
    let mut letters = why.chars();
    let first = letters.next().map(char::to_uppercase);
    let why: String = first.into_iter().flatten().chain(letters).collect();
    match why.char_indices().rev().nth(MOST) {
        None => why,
        Some((at, _)) => {
            let begin: String = why.chars().take(60).collect();
            format!("{begin} … {}", &why[at..])
        }
    }
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
