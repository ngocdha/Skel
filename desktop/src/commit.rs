//! A commit from the changes: which files, what it says and on which branch. The engine makes it of just
//! what was shown, by its digest. Nothing is pushed: the window has the command for that.

use std::collections::HashMap;
use std::collections::HashSet;

use skel_events::commit::Commit;
use skel_events::commit::Committed;
use skel_events::commit::Loose;
use skel_events::commit::Uncommitted;
use skel_events::one_row;
use skel_events::printable;

use super::*;
use crate::card::QUIET;

/// Where the message is written, and the name of a new branch.
pub const MESSAGE: &str = "commit-message";
pub const BRANCH: &str = "commit-branch";

/// What the window keeps of the commits of one session.
#[derive(Default)]
pub struct Commits {
    /// The form is open.
    pub open: bool,
    pub message: String,
    /// It goes on a new branch with this name.
    pub fresh: Option<String>,
    /// The files that the person ticked or not, against what is ticked by itself.
    flipped: HashSet<PathBuf>,
    /// The files as they were when the form was opened, or when they were told as changed since.
    shown: HashMap<PathBuf, String>,
    /// Those that changed while the form was open, and from when a press counts again.
    pub news: Vec<String>,
    from: f64,
    /// The engine is at it.
    pub works: bool,
    pub said: Option<Committed>,
}

impl Commits {
    /// Takes what became of it.
    pub fn hears(&mut self, own: Committed) {
        self.works = false;
        if !matches!(own, Committed::Refused { .. }) {
            self.open = false;
            self.message.clear();
            self.fresh = None;
            self.flipped.clear();
        }
        self.said = Some(own);
    }

    fn shows(&mut self, files: &[Loose]) {
        self.shown = files
            .iter()
            .map(|own| (own.path.clone(), own.digest.clone()))
            .collect();
    }
}

impl Talk {
    /// What can be committed, once the engine told it.
    pub fn uncommitted(&self) -> Option<&Uncommitted> {
        let own = self.compared.as_ref().filter(|own| own.fault.is_none())?;
        own.uncommitted.as_deref()
    }

    /// Whether this file goes into the commit. Those that the changes show do by themselves. What was
    /// there before the session does not, nor what a filter hides.
    pub fn commits(&self, own: &Loose) -> bool {
        let narrowed = self.review.narrowed.as_ref();
        let shown = self.compared.as_ref().is_some_and(|all| {
            let changes = narrowed.map_or(&all.changes, |own| &own.changes);
            let name = || crate::changes::near_name(&own.path, &self.session.cwd);
            changes.iter().any(|one| one.path == own.path)
                || all.untold.contains(&own.path) && self.review.narrow.has_untold(&name())
        });
        shown != self.review.commit.flipped.contains(&own.path)
    }

    /// The files that go into it.
    pub fn to_commit(&self) -> Vec<&Loose> {
        let files = self.uncommitted().map_or(&[][..], |own| &own.files);
        files.iter().filter(|own| self.commits(own)).collect()
    }

    /// Finds out whether a file of the commit is another one than the person saw as they wrote.
    pub(super) fn commit_news(&mut self, clock: f64) -> bool {
        if !self.review.commit.open {
            return false;
        }
        let shown = &self.review.commit.shown;
        let news = self.to_commit().into_iter();
        let news = news.filter(|own| shown.get(&own.path) != Some(&own.digest));
        let news: Vec<String> = news
            .map(|own| crate::changes::near_name(&own.path, &self.session.cwd))
            .collect();
        let files = self.uncommitted().map(|own| own.files.clone());
        let commit = &mut self.review.commit;
        commit.shows(&files.unwrap_or_default());
        if news.is_empty() {
            return false;
        }
        for own in news {
            if !commit.news.contains(&own) {
                commit.news.push(own);
            }
        }
        commit.from = clock + QUIET;
        true
    }
}

impl App {
    /// The form for a commit opens or closes. What was written stays.
    pub fn toggle_commit(&mut self, tx: &mut Tx) {
        let live = self.stage == Stage::Live;
        let Some(talk) = self.talk.as_mut().filter(|_| live) else {
            return;
        };
        let files = talk.uncommitted().map(|own| own.files.clone());
        let detached = talk.uncommitted().is_some_and(|own| own.branch.is_none());
        let commit = &mut talk.review.commit;
        commit.open = !commit.open;
        if commit.open {
            commit.shows(&files.unwrap_or_default());
            commit.news.clear();
            commit.said = None;
            if detached {
                commit.fresh.get_or_insert_default();
            }
            self.past.message = TextEdit::new(&commit.message);
            self.past.branch = TextEdit::new(commit.fresh.as_deref().unwrap_or_default());
            self.edit.focused = false;
            tx.focus_when_shown(MESSAGE, false);
        } else {
            self.past.message.focused = false;
            tx.focus_when_shown("commit-open", tx.by_keys());
        }
        tx.instant();
    }

    /// Opens the changes with that form, from anywhere.
    pub fn go_commit(&mut self, tx: &mut Tx) {
        if !self.shows_changes() {
            self.choose_tab(None, tx);
        }
        let open = |own: &Talk| own.review.commit.open;
        if !self.talk.as_ref().is_some_and(open) {
            self.toggle_commit(tx);
        }
    }

    pub fn can_commit(&self) -> bool {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        let own = talk.and_then(Talk::uncommitted);
        own.is_some_and(|own| own.blocked.is_none() && !own.files.is_empty())
    }

    pub fn write_message(&mut self, _: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            talk.review
                .commit
                .message
                .clone_from(&self.past.message.text);
        }
    }

    pub fn write_branch(&mut self, _: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            talk.review.commit.fresh = Some(self.past.branch.text.clone());
        }
    }

    /// The commit goes on a new branch, or on the one that is checked out.
    pub fn commit_anew(&mut self, anew: bool, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else { return };
        let cut = |own: &str| own.chars().take(40).collect::<String>();
        let first = self.past.message.text.lines().next().unwrap_or_default();
        let own = anew.then(|| slug(&cut(first)));
        self.past.branch = TextEdit::new(own.as_deref().unwrap_or_default());
        talk.review.commit.fresh = own;
        if anew {
            tx.focus_when_shown(BRANCH, false);
        }
        tx.instant();
    }

    pub fn tick_loose(&mut self, path: &Path, tx: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            let own = &mut talk.review.commit.flipped;
            if !own.remove(path) {
                own.insert(path.into());
            }
        }
        tx.instant();
    }

    /// What is in the way of the commit that is written.
    pub fn no_commit(&self) -> Option<&'static str> {
        let talk = self.talk.as_ref()?;
        let commit = &talk.review.commit;
        match () {
            () if commit.works => Some("Git is working"),
            () if talk.running() => {
                Some("Skel is working. Wait until it is done, or stop it first")
            }
            () if talk.to_commit().is_empty() => Some("Choose at least one file"),
            () if commit.message.trim().is_empty() => Some("Write a commit message"),
            () if commit
                .fresh
                .as_ref()
                .is_some_and(|own| own.trim().is_empty()) =>
            {
                Some("Name the new branch")
            }
            () => None,
        }
    }

    pub fn commit(&mut self, tx: &mut Tx) {
        let live = self.stage == Stage::Live && !self.is_leaving();
        if !live || tx.key_repeat() {
            return;
        }
        if let Some(why) = self.no_commit() {
            return tx.announce(why.to_owned(), LiveRegion::Polite);
        }
        let now = self.clock;
        let Some(talk) = &mut self.talk else { return };
        // It is about files that they may not have seen yet.
        if talk.review.commit.from > now {
            return;
        }
        let Some(own) = talk.uncommitted() else {
            return;
        };
        let commit = Commit {
            branch: own.branch.clone(),
            head: own.head.clone(),
            fresh: talk
                .review
                .commit
                .fresh
                .as_ref()
                .map(|own| own.trim().into()),
            message: talk.review.commit.message.clone(),
            files: talk.to_commit().into_iter().cloned().collect(),
        };
        let run = talk.run.clone();
        self.git_works(Up::Commit { run, commit }, tx);
    }

    /// Takes the checkout to another branch.
    pub fn switch_branch(&mut self, branch: &str, tx: &mut Tx) {
        let live = self.stage == Stage::Live && !self.is_leaving();
        let talk = self.talk.as_ref().filter(|own| live && !own.running());
        let Some((talk, own)) = talk.and_then(|talk| Some((talk, talk.uncommitted()?))) else {
            return;
        };
        let (run, head) = (talk.run.clone(), own.head.clone());
        let branch = branch.to_owned();
        self.git_works(Up::Switch { run, head, branch }, tx);
    }

    fn git_works(&mut self, up: Up, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else { return };
        talk.review.commit.works = true;
        talk.review.commit.said = None;
        if is_too_long(&up) {
            let why = "The commit is too large".into();
            talk.review.commit.hears(Committed::Refused { why });
        } else if let Some(engine) = &self.engine {
            engine.say(up);
        }
        tx.instant();
    }

    pub(super) fn hear_committed(&mut self, own: Committed, tx: &mut Tx) {
        tx.announce(committed_words(&own), LiveRegion::Polite);
        if let Some(talk) = &mut self.talk {
            talk.review.commit.hears(own);
            self.branch = words::branch(&talk.session.cwd);
        }
        self.past.message.focused = false;
        self.files.changed();
        self.ask_changes();
    }
}

/// The name of a branch, of the first words of the message.
fn slug(words: &str) -> String {
    let parts = words.split(|own: char| !own.is_ascii_alphanumeric());
    let parts: Vec<String> = parts
        .filter(|own| !own.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    parts.join("-")
}

/// What became of it, in words.
pub fn committed_words(own: &Committed) -> String {
    let files = |count: &usize| match count {
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    };
    let also = |note: &Option<String>| {
        let own = note.as_deref().map(|own| format!(" {}", printable(own)));
        own.unwrap_or_default()
    };
    match own {
        Committed::Done {
            branch,
            commit,
            files: count,
            note,
            ..
        } => {
            let (count, branch, commit) = (files(count), one_row(branch), one_row(commit));
            format!("{count} committed to {branch} as {commit}.{}", also(note))
        }
        Committed::Switched {
            branch,
            files: count,
            note,
        } => {
            let (count, branch) = (files(count), one_row(branch));
            format!("Switched to {branch}, which changed {count}.{}", also(note))
        }
        Committed::Refused { why } => format!("Nothing was changed. {}", printable(why)),
    }
}
