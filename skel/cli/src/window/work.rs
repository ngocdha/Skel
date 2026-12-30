//! What the window asks of the work in the session's folder: what differs there, and to bring it back
//! from a worktree. Git does it on a thread for that, one thing after the other, so neither a turn nor
//! the window's pipe waits for it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Context;
use anyhow::ensure;
use skel_events::Change;
use skel_events::Session;
use skel_events::window::Brought;
use skel_events::window::Down;
use tokio::sync::mpsc;
use tokio::task::spawn_blocking;

use super::Downs;
use crate::export;
use crate::worktree::brought;
use crate::worktree::review;

#[derive(Debug, PartialEq, Eq)]
pub enum Job {
    Compare,
    /// The work with this digest.
    Bring(String),
    /// These changes are to be undone.
    Undo(Vec<Change>),
}

/// Does it for one session.
pub struct Worker {
    home: Option<PathBuf>,
    folder: PathBuf,
    /// Its record, which is there once something was said.
    file: Option<PathBuf>,
    resumed: bool,
    /// Its files are on another machine.
    away: bool,
    stop: Arc<AtomicBool>,
    /// The commit that it began at, once that is known for good.
    base: Option<String>,
}

impl Worker {
    pub fn new(
        session: &Session,
        home: Option<PathBuf>,
        away: bool,
        stop: Arc<AtomicBool>,
    ) -> Self {
        if let Some(home) = &home {
            brought::prepare(home);
        }
        Self {
            home,
            folder: session.cwd.clone(),
            file: session.file.clone(),
            resumed: session.resumed,
            away,
            stop,
            base: None,
        }
    }

    /// Does what is asked for until nobody can ask any more.
    pub async fn serve(mut self, asked: mpsc::UnboundedReceiver<Job>, downs: Downs) {
        // A new session has it on its record only later, when the folder can be at another one.
        let mut now = None;
        if !self.resumed && !self.away {
            let folder = self.folder.clone();
            let head = spawn_blocking(move || review::head(&folder)).await;
            now = head.ok().flatten();
        }
        let mut jobs = Jobs { asked, next: None };
        while let Some(job) = jobs.next().await {
            let failed = match job {
                Job::Compare => |why: &_| Down::Compared(review::cannot(why)),
                Job::Bring(_) => |why: &_| {
                    let why = review::said(why);
                    Down::Brought(Brought::Refused { why })
                },
                Job::Undo(_) => |why: &_| Down::Undone {
                    why: Some(review::said(why)),
                },
            };
            let done = match self.work(now.as_deref()).await {
                Ok(work) => spawn_blocking(move || match job {
                    Job::Compare => Down::Compared(work.compared()),
                    Job::Bring(digest) => Down::Brought(work.bring(&digest)),
                    Job::Undo(changes) => Down::Undone {
                        why: work.undo(&changes),
                    },
                })
                .await
                .context("Skel failed at it"),
                Err(why) => Err(why),
            };
            downs.say(done.unwrap_or_else(|why| failed(&why)));
        }
    }

    async fn work(&mut self, now: Option<&str>) -> anyhow::Result<review::Work> {
        ensure!(!self.away, "the session's files are on another machine");
        if self.base.is_none()
            && let Some(file) = self
                .file
                .as_ref()
                .filter(|file| self.resumed || file.exists())
        {
            let meta = codex_rollout::read_session_meta_line(file).await;
            let meta = meta.context("the session's record cannot be read")?;
            self.base = Some(export::base(&meta)?.to_string());
        }
        let base = self.base.as_deref().or(now);
        Ok(review::Work {
            home: self.home.clone().context("Skel has no home")?,
            folder: self.folder.clone(),
            base: base
                .context("the session did not begin at a commit")?
                .to_string(),
            stop: Arc::clone(&self.stop),
        })
    }
}

/// What is asked for, one after the other.
struct Jobs {
    asked: mpsc::UnboundedReceiver<Job>,
    next: Option<Job>,
}

impl Jobs {
    /// The next one. Of questions that wait one behind the other only one counts, since its answer says
    /// how things are by then.
    async fn next(&mut self) -> Option<Job> {
        let job = match self.next.take() {
            Some(job) => job,
            None => self.asked.recv().await?,
        };
        while job == Job::Compare
            && self.next.is_none()
            && let Ok(more) = self.asked.try_recv()
        {
            self.next = Some(more).filter(|more| *more != Job::Compare);
        }
        Some(job)
    }
}

#[cfg(test)]
#[path = "work_tests.rs"]
mod tests;
