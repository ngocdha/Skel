//! `skel sessions prune`: removes old sessions, what ended ones left behind and the worktrees that
//! nobody needs. Without `--apply` it only says what it would remove.
//!
//! What is removed is in the Skel home or in the folder beside it for worktrees. A folder there that
//! is a link is left alone with all that is in it, as it can lead anywhere. The sockets are in a
//! folder of the system's, and `detach` knows which are Skel's. No session that runs is touched:
//! each holds a lock beside its saved output, which is taken here before anything of it goes.

use std::collections::HashMap;
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;
use chrono::Days;
use chrono::Utc;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ThreadId;
use codex_core_api::acquire_skel_output_lock;
use codex_core_api::remove_skel_output_dir;
use codex_thread_store::DeleteThreadParams;
use codex_thread_store::DeleteThreadsParams;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::LocalThreadStoreConfig;
use codex_thread_store::StoredThread;
use codex_thread_store::ThreadStore;
use codex_thread_store::ThreadStoreError;
use skel_events::one_row;

use crate::SAVED_OUTPUT;
use crate::detach;
use crate::effort;
use crate::models;
use crate::sessions;
use crate::worktree::spare;
use crate::worktree::spare::Spare;

/// How many sessions are deleted in one go. The store looks through all of them each time, and each
/// takes a few open files meanwhile.
const AT_ONCE: usize = 50;

#[derive(Debug, clap::Args, PartialEq, Eq)]
pub struct Options {
    /// Remove sessions last used more than DAYS days ago.
    #[arg(long, value_name = "DAYS", default_value_t = 30)]
    older_than: u32,
    /// Remove the old sessions of every folder, not only of this one.
    #[arg(long)]
    all: bool,
    /// Also delete the branch of each removed worktree, if it is merged.
    #[arg(long)]
    branches: bool,
    /// Remove what is listed. Without this option, nothing changes.
    #[arg(long)]
    apply: bool,
}

pub async fn run(home: &AbsolutePathBuf, folder: &Path, options: &Options) -> anyhow::Result<()> {
    let report = prune(home, folder, options).await?;
    match std::io::stdout().write_all(report.text(options.apply).as_bytes()) {
        Err(err) if err.kind() != std::io::ErrorKind::BrokenPipe => return Err(err.into()),
        _ => {}
    }
    let failed = report.failed.len();
    ensure!(failed == 0, "could not remove {failed} of these");
    Ok(())
}

/// What went, or would go, and what did not.
#[derive(Debug, Default)]
struct Report {
    /// Each with its size.
    gone: Vec<(String, u64)>,
    /// What has to stay, with the reason.
    left: Vec<String>,
    /// What should have gone.
    failed: Vec<String>,
    hints: Vec<String>,
}

impl Report {
    /// Notes `what`, which went unless `done` says otherwise.
    fn took(&mut self, what: String, size: u64, done: anyhow::Result<()>) {
        match done {
            Ok(()) => self.gone.push((what, size)),
            Err(err) => self.failed.push(format!("{what}: {err:#}")),
        }
    }

    fn text(&self, applied: bool) -> String {
        let mut out = String::new();
        let mut part = |title: &str, rows: &[String]| {
            if !rows.is_empty() {
                out.push_str(&format!("{title}\n"));
                // Prompts and names are in them, which anyone may have written.
                out.extend(rows.iter().map(|row| format!("  {}\n", one_row(row))));
            }
        };
        let gone = self.gone.iter().map(|(what, size)| match size {
            0 => what.clone(),
            size => format!("{what} ({})", bytes(*size)),
        });
        let gone: Vec<String> = gone.collect();
        let (went, stay) = match applied {
            true => ("Removed", "Kept"),
            false => ("Would remove", "Would keep"),
        };
        part(went, &gone);
        part("Could not remove", &self.failed);
        part(stay, &self.left);
        let total = bytes(self.gone.iter().map(|(_, size)| size).sum());
        out.push_str(&match (gone.len(), applied) {
            (0, true) => "Nothing was removed\n".to_string(),
            (0, false) => "Nothing to remove\n".to_string(),
            (count, true) => format!("Removed {count}, {total} in total\n"),
            (count, false) => {
                format!("{count} to remove, {total} in total. Nothing has been removed yet: to do it, add --apply\n")
            }
        });
        for hint in &self.hints {
            out.push_str(&format!("{}\n", one_row(hint)));
        }
        out
    }
}

pub(crate) fn bytes(size: u64) -> String {
    let mut left = size as f64;
    let mut units = ["B", "KB", "MB", "GB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    for next in units {
        if left < 1000.0 {
            break;
        }
        (left, unit) = (left / 1000.0, next);
    }
    match unit {
        "B" => format!("{size} B"),
        _ => format!("{left:.1} {unit}"),
    }
}

/// The size of a file, or of all that is in a folder. No link is followed, and a file with several names
/// counts once.
pub(crate) fn size(path: &Path) -> u64 {
    fn of(path: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
        match path.symlink_metadata() {
            Ok(own) if own.is_dir() => {
                let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
                entries.map(|entry| of(&entry.path(), seen)).sum()
            }
            Ok(own) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if own.nlink() > 1 && !seen.insert((own.dev(), own.ino())) {
                        return 0;
                    }
                }
                own.len()
            }
            Err(_) => 0,
        }
    }
    of(path, &mut HashSet::new())
}

async fn prune(home: &AbsolutePathBuf, folder: &Path, options: &Options) -> anyhow::Result<Report> {
    let resolve = |folder: &Path| {
        let found = folder.canonicalize();
        found.with_context(|| format!("resolve {}", folder.display()))
    };
    let (root, folder) = (resolve(home)?, resolve(folder)?);
    let mut report = Report::default();
    let mut beside = beside(&root);

    let wanted = (!options.all).then_some(folder.as_path());
    let mut found = sessions::find(home, wanted, None, usize::MAX).await?;
    let before = Utc::now().checked_sub_days(Days::new(options.older_than.into()));
    let mut old: Vec<StoredThread> = found.saved.drain(..).map(|(saved, _)| saved).collect();
    old.retain(|saved| before.is_some_and(|before| saved.recency_at < before));
    let answers = |thread: &ThreadId| found.running.iter().any(|own| own.thread == *thread);
    let runs = |thread: &ThreadId| answers(thread) || found.silent.contains(thread);
    old.retain(|one| {
        let runs = runs(&one.thread_id) || held(&root, &one.thread_id);
        if runs {
            report
                .left
                .push(format!("{}: it seems to be running", named(one)));
        }
        !runs
    });
    let went = match linked(&root) {
        _ if old.is_empty() => HashSet::new(),
        Some(name) => {
            let count = old.len();
            let why = format!("{name} in the Skel home is a link to another place");
            report.left.push(format!("old sessions ({count}): {why}"));
            HashSet::new()
        }
        None if options.apply => delete(home, &root, &old, &beside, &mut report).await,
        None => would_delete(home, &root, &old, &beside, &mut report).await,
    };

    // Looked at now, since a session may have been saved meanwhile. Without them nothing else is
    // known to be of no session.
    let saved = match saved(&root).await {
        Ok(saved) => saved,
        Err(err) => {
            report
                .failed
                .push(format!("files of ended sessions: {err:#}"));
            return Ok(report);
        }
    };
    let known: HashSet<ThreadId> = saved.iter().flat_map(|own| own.ids.clone()).collect();
    beside.retain(|thread, _| !known.contains(thread) && !went.contains(thread) && !runs(thread));
    leftovers(&root, beside, &went, options.apply, &mut report);

    let (used, unknown) = in_use(&root, &found, &saved, &went);
    worktrees(
        &root,
        &folder,
        &used,
        unknown.as_deref(),
        options,
        &mut report,
    );
    Ok(report)
}

/// The folders that sessions use, and why Skel cannot tell all of them where that is so. Those that
/// `went` need theirs no more.
fn in_use(
    root: &Path,
    found: &sessions::Found,
    saved: &[Saved],
    went: &HashSet<ThreadId>,
) -> (Vec<PathBuf>, Option<String>) {
    let known: HashSet<ThreadId> = saved.iter().flat_map(|own| own.ids.clone()).collect();
    let answers = |thread: &ThreadId| found.running.iter().any(|own| own.thread == *thread);
    let mut used: Vec<PathBuf> = found.running.iter().map(|own| own.cwd.clone()).collect();
    let mut unknown = None;
    for own in saved {
        match &own.folder {
            _ if own.ids.iter().any(|id| went.contains(id)) => {}
            Some(folder) => used.push(folder.clone()),
            None => {
                let file = own.file.display();
                unknown = Some(format!("{file} does not say which folder its session uses"));
            }
        }
    }
    let locks = root.join(SAVED_OUTPUT);
    if locks.is_symlink() || locks.exists() && !is_folder(&locks) {
        let locks = locks.display();
        unknown = Some(format!(
            "{locks} is not a folder, so Skel cannot tell which sessions are running"
        ));
    }
    // A session in which nothing was said yet is in no file.
    let mut open = outputs(root);
    open.retain(|thread| held(root, thread));
    open.extend(&found.silent);
    if let Some(thread) = open
        .iter()
        .find(|own| !known.contains(own) && !answers(own))
    {
        unknown = Some(format!(
            "session {thread} is running, and has not saved its folder yet"
        ));
    }
    (used, unknown)
}

/// The worktrees that Skel made, each with why it has to stay where it does, for someone who wants to
/// remove some.
pub async fn trees(
    home: &AbsolutePathBuf,
) -> anyhow::Result<Vec<(PathBuf, anyhow::Result<Spare>)>> {
    let root = home.canonicalize().context("find the Skel home")?;
    let (used, unknown) = now_in_use(home, &root).await?;
    let all = spare::folders(&root)?.into_iter();
    Ok(all
        .map(|folder| {
            let spare = one_tree(&root, &folder, &used, unknown.as_deref());
            (folder, spare)
        })
        .collect())
}

/// Who runs comes first, and then what is saved: a session can be saved meanwhile.
async fn now_in_use(
    home: &AbsolutePathBuf,
    root: &Path,
) -> anyhow::Result<(Vec<PathBuf>, Option<String>)> {
    let found = sessions::find(home, None, None, usize::MAX).await?;
    let saved = saved(root).await?;
    Ok(in_use(root, &found, &saved, &HashSet::new()))
}

/// Removes those of `wanted` that can still go and are at the commit that the person was shown. Each
/// comes back with why it stayed, or with what it freed. One takes a while, so each is looked at right
/// before it goes.
pub async fn clear(
    home: &AbsolutePathBuf,
    wanted: &[(PathBuf, String)],
) -> anyhow::Result<Vec<(PathBuf, anyhow::Result<u64>)>> {
    let root = home.canonicalize().context("find the Skel home")?;
    let mut done = vec![];
    for (folder, commit) in wanted {
        let freed = size(folder);
        let (used, unknown) = now_in_use(home, &root).await?;
        let gone = || {
            let own = spare::folders(&root)?.contains(folder);
            ensure!(own, "it is not there any more");
            let spare = one_tree(&root, folder, &used, unknown.as_deref())?;
            ensure!(spare.commit == *commit, "it has other commits now");
            spare.remove()?;
            Ok(freed)
        };
        done.push((folder.clone(), gone()));
    }
    #[cfg(unix)]
    crate::worktree::brought::forget(&root);
    Ok(done)
}

/// One of the worktrees that Skel made, or why it has to stay.
fn one_tree(
    root: &Path,
    folder: &Path,
    used: &[PathBuf],
    unknown: Option<&str>,
) -> anyhow::Result<Spare> {
    let within = |own: &PathBuf| {
        own.starts_with(folder) || own.canonicalize().is_ok_and(|own| own.starts_with(folder))
    };
    let here = std::env::current_dir().and_then(|here| here.canonicalize());
    ensure!(!used.iter().any(within), "a session uses it");
    ensure!(!here.as_ref().is_ok_and(within), "you are in it");
    if let Some(unknown) = unknown {
        anyhow::bail!("{unknown}");
    }
    spare::look(root, folder)
}

/// The store follows a link at these names, so nothing is moved or deleted where one of them is a link.
pub(crate) fn linked(root: &Path) -> Option<&'static str> {
    let names = ["sessions", "archived_sessions", "thread-writer-locks"];
    names.into_iter().find(|name| root.join(name).is_symlink())
}

/// Deletes this one session, saved or archived, with all that is beside it. A worktree of it stays
/// until the next `skel sessions prune`, which knows whether anything needs it.
pub(crate) async fn one(home: &AbsolutePathBuf, session: StoredThread) -> anyhow::Result<()> {
    let root = home.canonicalize()?;
    let (id, name) = (session.thread_id, named(&session));
    let mut report = Report::default();
    let beside = beside(&root);
    let went = delete(home, &root, &[session], &beside, &mut report).await;
    let why = report.failed.into_iter().chain(report.left);
    let why: Vec<String> = why
        .map(|why| why.trim_start_matches(&format!("{name}: ")).to_owned())
        .collect();
    match went.contains(&id) {
        true if why.is_empty() => Ok(()),
        true => anyhow::bail!(
            "The session was deleted, but some of its files were not: {}",
            why.join("; ")
        ),
        false => anyhow::bail!("{}", why.join("; ")),
    }
}

/// The session as the person knows it.
fn named(one: &StoredThread) -> String {
    let days = (Utc::now() - one.recency_at).num_days();
    let asked: String = one_row(one.preview.trim()).chars().take(60).collect();
    format!(
        "session {}, last used {days} days ago: {asked}",
        one.thread_id
    )
}

/// Whether a process holds the lock of this session, found out without leaving a trace. What
/// cannot be told counts as held.
fn held(root: &Path, thread: &ThreadId) -> bool {
    let base = root.join(SAVED_OUTPUT);
    let lock = base.join(format!("{thread}.lock"));
    let absent = |path: &Path| match path.symlink_metadata() {
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => false,
    };
    if absent(&base) {
        return false;
    }
    if !is_folder(&base) {
        return true;
    }
    // Closing the file is not enough to let go of the lock: a process that is just being started has
    // the file too.
    let taken = |file: std::fs::File| file.try_lock().is_ok() && file.unlock().is_ok();
    let free = || std::fs::File::open(&lock).is_ok_and(taken);
    !absent(&lock) && !(lock.symlink_metadata().is_ok_and(|own| own.is_file()) && free())
}

/// Whether there is a folder, and no link to one.
fn is_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|own| own.is_dir())
}

/// The session with this whole name.
fn thread_of(name: &str) -> Option<ThreadId> {
    let thread = ThreadId::from_string(name).ok()?;
    (thread.to_string() == name).then_some(thread)
}

/// The files that sessions have in the home beside their record and their saved output.
fn beside(root: &Path) -> HashMap<ThreadId, Vec<PathBuf>> {
    let mut found: HashMap<ThreadId, Vec<PathBuf>> = HashMap::new();
    let mut look = |folder: &str, session: for<'a> fn(&'a str) -> Option<&'a str>| {
        let folder = root.join(folder);
        let entries = is_folder(&folder).then(|| std::fs::read_dir(&folder));
        for entry in entries.into_iter().flatten().flatten().flatten() {
            let name = entry.file_name();
            let thread = name.to_str().and_then(session).and_then(thread_of);
            if let Some(thread) = thread.filter(|_| !is_folder(&entry.path())) {
                found.entry(thread).or_default().push(entry.path());
            }
        }
    };
    look("detached", |name| name.strip_suffix(".log"));
    look(effort::FOLDER, |name| Some(name));
    look(models::FOLDER, |name| Some(name));
    // Core removes one with its session, unless that is killed.
    look("shell_snapshots", |name| name.split('.').next());
    found
}

/// The sessions that have saved output, or the lock for it.
fn outputs(root: &Path) -> Vec<ThreadId> {
    let base = root.join(SAVED_OUTPUT);
    let entries = is_folder(&base).then(|| std::fs::read_dir(&base));
    let entries = entries.into_iter().flatten().flatten().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    let threads = names.filter_map(|name| thread_of(name.strip_suffix(".lock").unwrap_or(&name)));
    let mut threads: Vec<ThreadId> = threads.collect::<HashSet<_>>().into_iter().collect();
    threads.sort_by_key(ToString::to_string);
    threads
}

/// Removes one of [`beside`]. A link goes itself, and not what it leads to.
fn remove(file: &Path) -> anyhow::Result<()> {
    ensure!(
        file.parent().is_some_and(is_folder),
        "its folder has been replaced by a link"
    );
    match std::fs::remove_file(file) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

/// How much the session takes with all that is beside it.
fn whole(root: &Path, one: &StoredThread, beside: &HashMap<ThreadId, Vec<PathBuf>>) -> u64 {
    let record = one.rollout_path.iter();
    let files = record.chain(beside.get(&one.thread_id).into_iter().flatten());
    let output = codex_core_api::skel_output_dir(root, &one.thread_id);
    files.map(|file| size(file)).sum::<u64>() + size(&output)
}

async fn would_delete(
    home: &AbsolutePathBuf,
    root: &Path,
    old: &[StoredThread],
    beside: &HashMap<ThreadId, Vec<PathBuf>>,
    report: &mut Report,
) -> HashSet<ThreadId> {
    for one in old {
        report.gone.push((named(one), whole(root, one, beside)));
    }
    let config = LocalThreadStoreConfig::from_config(&sessions::saved_in(home));
    let store = LocalThreadStore::new(config, None);
    let ids: Vec<ThreadId> = old.iter().map(|one| one.thread_id).collect();
    if let Err(err) = store.preflight_delete_threads(&ids, true).await {
        report
            .left
            .push(format!("some of these sessions have to stay: {err}"));
    }
    ids.into_iter().collect()
}

/// Deletes these sessions and what is beside them. Returns those that are gone.
async fn delete(
    home: &AbsolutePathBuf,
    root: &Path,
    old: &[StoredThread],
    beside: &HashMap<ThreadId, Vec<PathBuf>>,
    report: &mut Report,
) -> HashSet<ThreadId> {
    let mut went = HashSet::new();
    let config = sessions::saved_in(home);
    // Without the database the files would go and their rows would stay.
    let db = match codex_rollout::state_db::try_init(&config).await {
        Ok(db) => db,
        Err(err) => {
            let count = old.len();
            let why = format!("old sessions ({count}): could not open their database: {err:#}");
            report.failed.push(why);
            return went;
        }
    };
    let store = LocalThreadStore::new(LocalThreadStoreConfig::from_config(&config), Some(db));
    let mut waiting: Vec<&StoredThread> = old.iter().collect();
    loop {
        let before = went.len();
        let mut refused = vec![];
        for some in waiting.chunks(AT_ONCE) {
            // Held until the session is gone, so that nobody resumes it meanwhile.
            let mut locks = vec![];
            for one in some {
                match acquire_skel_output_lock(root, &one.thread_id) {
                    Some(lock) => locks.push((one, whole(root, one, beside), lock)),
                    None => report.left.push(format!(
                        "{}: it seems to be running, or skel-output is not a private folder",
                        named(one)
                    )),
                }
            }
            let thread_ids = locks.iter().map(|(one, ..)| one.thread_id).collect();
            let all = store
                .delete_threads(DeleteThreadsParams { thread_ids })
                .await;
            for (one, size, _lock) in locks {
                let thread_id = one.thread_id;
                let done = match &all {
                    Ok(()) => Ok(()),
                    // One that has to stay keeps no other.
                    Err(_) => store.delete_thread(DeleteThreadParams { thread_id }).await,
                };
                match done {
                    // The try with all of them can have come this far.
                    Ok(()) | Err(ThreadStoreError::ThreadNotFound { .. }) => {}
                    Err(err) => {
                        refused.push((*one, err));
                        continue;
                    }
                }
                went.insert(thread_id);
                report.gone.push((named(one), size));
                for file in beside.get(&thread_id).into_iter().flatten() {
                    if let Err(err) = remove(file) {
                        report.failed.push(format!("{}: {err:#}", file.display()));
                    }
                }
                if let Err(err) = remove_skel_output_dir(root, &thread_id) {
                    let output = codex_core_api::skel_output_dir(root, &thread_id);
                    report.failed.push(format!("{}: {err}", output.display()));
                }
            }
        }
        // A fork that went by now can have been what kept another.
        if went.len() > before && !refused.is_empty() {
            waiting = refused.into_iter().map(|(one, _)| one).collect();
            continue;
        }
        for (one, err) in refused {
            let why = format!("{}: {err}", named(one));
            match err {
                // A fork needs it, or a process has it.
                ThreadStoreError::InvalidRequest { .. } | ThreadStoreError::Conflict { .. } => {
                    report.left.push(why);
                }
                _ => report.failed.push(why),
            }
        }
        return went;
    }
}

/// A session's file, whatever its folder and kind.
struct Saved {
    /// The session it says it is of, and the one its name says.
    ids: Vec<ThreadId>,
    file: PathBuf,
    /// `None` where the file does not say.
    folder: Option<PathBuf>,
}

/// Every session file there is. What cannot be read is an error, as a session that nobody sees
/// could lose its worktree.
async fn saved(root: &Path) -> anyhow::Result<Vec<Saved>> {
    let mut files = vec![];
    for name in ["sessions", "archived_sessions"] {
        let folder = root.join(name);
        // Such as one on a disk that is not there now.
        ensure!(
            !folder.is_symlink() || folder.exists(),
            "{} is a link to a folder that is not there",
            folder.display()
        );
        records(&folder, 0, &mut files)?;
    }
    let mut saved = vec![];
    for file in files {
        let meta = codex_rollout::read_session_meta_line(&file).await.ok();
        let named = codex_rollout::rollout_id_from_path(&file);
        saved.push(Saved {
            ids: meta.iter().map(|own| own.meta.id).chain(named).collect(),
            folder: meta.map(|own| own.meta.cwd),
            file,
        });
    }
    Ok(saved)
}

fn records(folder: &Path, depth: u32, found: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    let entries = match std::fs::read_dir(folder) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        entries => entries.with_context(|| format!("read {}", folder.display()))?,
    };
    for entry in entries {
        let path = entry?.path();
        // The year, the month and the day.
        if path.is_dir() && depth < 3 {
            records(&path, depth + 1, found)?;
        } else if codex_rollout::rollout_id_from_path(&path).is_some() {
            found.push(path);
        }
    }
    Ok(())
}

/// What ended sessions left behind: `beside`, which is of sessions that have no record, the saved
/// output that no process holds, old visits and sockets. `went` are counted already.
fn leftovers(
    root: &Path,
    beside: HashMap<ThreadId, Vec<PathBuf>>,
    went: &HashSet<ThreadId>,
    apply: bool,
    report: &mut Report,
) {
    let mut beside: Vec<_> = beside.into_iter().collect();
    beside.sort_by_key(|(_, files)| files.first().cloned());
    for (thread, files) in beside {
        let lock = match apply {
            true => acquire_skel_output_lock(root, &thread).map(Some),
            false => (!held(root, &thread)).then_some(None),
        };
        let Some(_lock) = lock else {
            let why = "it seems to be running, or skel-output is not a private folder";
            report
                .left
                .push(format!("files of session {thread}: {why}"));
            continue;
        };
        for file in files {
            let what = format!(
                "file of a session that no longer exists: {}",
                file.display()
            );
            let (size, done) = (size(&file), if apply { remove(&file) } else { Ok(()) });
            report.took(what, size, done);
        }
    }
    for thread in outputs(root) {
        if went.contains(&thread) || held(root, &thread) {
            continue;
        }
        let output = codex_core_api::skel_output_dir(root, &thread);
        let what = format!("saved output of an ended session: {}", output.display());
        let size = size(&output);
        let done = || {
            // Letting go of the lock removes its file.
            let lock = acquire_skel_output_lock(root, &thread);
            let _lock = lock.context("could not take its lock")?;
            Ok(remove_skel_output_dir(root, &thread)?)
        };
        report.took(what, size, if apply { done() } else { Ok(()) });
    }
    #[cfg(unix)]
    if is_folder(&root.join("detached")) {
        for file in crate::ssh::old_visits(&root.join("detached")) {
            let what = format!("record of an old SSH connection: {}", file.display());
            let (size, done) = (size(&file), if apply { remove(&file) } else { Ok(()) });
            report.took(what, size, done);
        }
    }
    match detach::stale(root) {
        Ok(sockets) => {
            for (thread, path) in sockets {
                let what = format!("socket of an ended session: {}", path.display());
                let done = match apply {
                    true => detach::remove_stale(root, &thread),
                    false => Ok(()),
                };
                report.took(what, 0, done);
            }
        }
        Err(err) => report
            .failed
            .push(format!("sockets of ended sessions: {err:#}")),
    }
}

/// The worktrees that Skel made. `used` are the folders of the sessions that stay or run, and
/// `unknown` says why there may be one more.
fn worktrees(
    root: &Path,
    near: &Path,
    used: &[PathBuf],
    unknown: Option<&str>,
    options: &Options,
    report: &mut Report,
) {
    let folders = spare::folders(root).unwrap_or_else(|err| {
        report.failed.push(format!("unused worktrees: {err:#}"));
        vec![]
    });
    let mut branches = vec![];
    for folder in folders {
        let what = format!("worktree {}", folder.display());
        // Right before it goes: to remove the others took a while.
        match one_tree(root, &folder, used, unknown) {
            Ok(spare) => {
                let size = size(&folder);
                branches.extend(take(what, size, spare, options.apply, report));
            }
            Err(why) => report.left.push(format!("{what}: {why:#}")),
        }
    }
    let gone = spare::missing(root, near).unwrap_or_else(|err| {
        report
            .failed
            .push(format!("missing worktrees of this repository: {err:#}"));
        vec![]
    });
    for (folder, spare) in gone {
        let what = format!("Git's entry for the missing worktree {}", folder.display());
        match spare {
            Ok(spare) => drop(take(what, 0, spare, options.apply, report)),
            Err(why) => report.left.push(format!("{what}: {why:#}")),
        }
    }

    for (branch, spare) in branches {
        let repository = spare.repository().display();
        let what = format!("branch {branch} of {repository}");
        let quoted = skel_tui::quoted(&branch);
        let commit = &spare.commit;
        if !options.branches {
            let on = skel_tui::quoted(&repository.to_string());
            report.hints.push(match options.apply {
                true => format!("The branch {branch} stays. If it is merged, you can delete it: git -C {on} branch -d {quoted}"),
                false => format!("The {what} stays. To delete it too if it is merged, add --branches"),
            });
        } else if !options.apply {
            report.gone.push((format!("{what}, if it is merged"), 0));
        } else {
            match spare.delete_branch(&branch) {
                Ok(()) => {
                    let again = format!("git branch {quoted} {commit}");
                    report
                        .gone
                        .push((format!("{what}. To recreate it: {again}"), 0));
                }
                Err(why) => report.left.push(format!("{what}: {why:#}")),
            }
        }
    }
    #[cfg(unix)]
    if options.apply {
        crate::worktree::brought::forget(root);
    }
}

/// Removes this worktree. Returns the branch it had, once it is gone.
fn take(
    what: String,
    size: u64,
    spare: Spare,
    apply: bool,
    report: &mut Report,
) -> Option<(String, Spare)> {
    let what = match spare.ignored {
        0 => what,
        1 => format!("{what}, with 1 file or folder that Git ignores"),
        count => format!("{what}, with {count} files or folders that Git ignores"),
    };
    let done = if apply { spare.remove() } else { Ok(()) };
    let gone = done.is_ok();
    report.took(what, size, done);
    gone.then_some((spare.branch.clone()?, spare))
}

#[cfg(all(test, unix))]
#[path = "prune_tests.rs"]
mod tests;
