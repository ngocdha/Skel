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
use skel_events::commit::Commit;
use skel_events::commit::Committed;
use skel_events::window::Brought;
use skel_events::window::Down;
use tokio::sync::mpsc;
use tokio::task::spawn_blocking;

use super::Downs;
use super::past;
use crate::export;
use crate::worktree::back;
use crate::worktree::brought;
use crate::worktree::review;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Compare,
    /// The work with this digest.
    Bring(String),
    /// These changes are to be undone.
    Undo(Vec<Change>),
    Commit(Commit),
    /// The checkout is to go to this branch, from the commit that it was shown at.
    Switch {
        head: String,
        branch: String,
    },
    Points,
    /// What going back to before this turn does to the files.
    Back(String),
    /// The files are to go back to before this turn, as the look with the digest had it.
    Restore {
        turn: String,
        digest: String,
    },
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
            let why = match self.does(&job, now.as_deref()).await {
                Ok(down) => {
                    downs.say(down);
                    continue;
                }
                Err(why) => why,
            };
            let said = review::said(&why);
            downs.say(match job {
                Job::Compare => Down::Compared(review::cannot(&why)),
                Job::Bring(_) => Down::Brought(Brought::Refused { why: said }),
                Job::Undo(_) => Down::Undone { why: Some(said) },
                Job::Commit(_) | Job::Switch { .. } => {
                    Down::Committed(Committed::Refused { why: said })
                }
                Job::Points => Down::Points(vec![]),
                Job::Back(turn) => Down::Back(back::cannot(&turn, &why)),
                Job::Restore { .. } => Down::Restored { why: Some(said) },
            });
        }
    }

    async fn does(&mut self, job: &Job, now: Option<&str>) -> anyhow::Result<Down> {
        if *job == Job::Points {
            let file = self.record();
            return Ok(Down::Points(match file {
                Some(file) => past::points(file).await?,
                None => vec![],
            }));
        }
        let done = match job {
            Job::Back(turn) | Job::Restore { turn, .. } => {
                let file = self.record().context("the session has no record yet")?;
                Some(past::since(file, turn).await?)
            }
            _ => None,
        };
        let done = done.unwrap_or_default();
        let (work, job) = (self.work(now).await?, job.clone());
        let done = spawn_blocking(move || match job {
            Job::Compare | Job::Points => Down::Compared(work.compared()),
            Job::Bring(digest) => Down::Brought(work.bring(&digest)),
            Job::Undo(changes) => Down::Undone {
                why: work.undo(&changes),
            },
            Job::Commit(wanted) => Down::Committed(work.commit(&wanted)),
            Job::Switch { head, branch } => Down::Committed(work.switch(&head, &branch)),
            Job::Back(_) => Down::Back(work.back(&done)),
            Job::Restore { digest, .. } => Down::Restored {
                why: work.restore(&done, &digest),
            },
        });
        done.await.context("Skel stopped while doing this")
    }

    /// The session's record, once there is one.
    fn record(&self) -> Option<&PathBuf> {
        let file = self.file.as_ref();
        file.filter(|file| self.resumed || file.exists())
    }

    async fn work(&mut self, now: Option<&str>) -> anyhow::Result<review::Work> {
        ensure!(!self.away, "the session's files are on another machine");
        if self.base.is_none()
            && let Some(file) = self.record()
        {
            let meta = codex_rollout::read_session_meta_line(file).await;
            let meta = meta.context("could not read the session's record")?;
            // Git can have been too slow for the record of a new session, and not for this.
            let base = export::base(&meta).or_else(|why| now.ok_or(why))?;
            self.base = Some(base.to_string());
        }
        let base = self.base.as_deref().or(now);
        Ok(review::Work {
            home: self.home.clone().context("could not find the Skel home")?,
            folder: self.folder.clone(),
            base: base
                .context("the session did not start at a commit")?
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
