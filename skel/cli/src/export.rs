//! `skel sessions export`: what a session changed, as a patch that `git apply` takes, or its record
//! for a bug report.
//!
//! A patch comes from one of two places. Git knows all that differs in the session's folder since
//! the commit it began at, whoever changed it. The record has each patch that the session applied
//! with `apply_patch`, with the lines it was applied at, and nothing of what commands changed.

mod atif;
mod markdown;
mod recorded;
mod redact;

use std::io::IsTerminal;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::bail;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ThreadId;
use codex_protocol::protocol::SessionMetaLine;
use skel_events::one_row;

use crate::terminal::complain;
use crate::worktree::changes;
use recorded::Recorded;
#[cfg(unix)]
pub use recorded::whole;

#[derive(Debug, clap::Args, PartialEq, Eq)]
pub struct Options {
    /// The session's ID.
    #[arg(value_parser = ThreadId::from_string)]
    thread_id: ThreadId,
    /// Write the changes as a patch for `git apply`: everything that differs in the session's folder
    /// since the commit it started at. Without that commit, the edits on the session's record.
    #[arg(long, required_unless_present_any = ["trace", "markdown", "atif"], conflicts_with = "trace")]
    patch: bool,
    /// With --patch, take only the edits that Skel made itself, and nothing that commands changed.
    #[arg(long, requires = "patch", conflicts_with_all = ["trace", "markdown", "atif"])]
    recorded: bool,
    /// Write the session's record as JSON lines for a bug report. Skel removes the keys it
    /// recognizes and the names of your folders, your user and this machine. The conversation stays,
    /// so read the file before you send it.
    #[arg(long)]
    trace: bool,
    /// Write what you and the model said as Markdown, with a line for each command and each edited
    /// file. Keys and names are not removed.
    #[arg(long, conflicts_with_all = ["patch", "trace"])]
    markdown: bool,
    /// Write the instructions, messages, thoughts, calls and results as an ATIF trajectory, for
    /// tools such as Harbor. Keys and names are not removed.
    #[arg(long, conflicts_with_all = ["patch", "trace", "markdown"])]
    atif: bool,
    /// Write to FILE instead of stdout. FILE must not exist yet.
    #[arg(long, value_name = "FILE")]
    out: Option<PathBuf>,
}

/// Whether `text` has something in it that a record is given out without.
pub(crate) fn holds_key(text: &str) -> bool {
    redact::holds_key(text)
}

pub async fn run(home: &AbsolutePathBuf, options: &Options) -> anyhow::Result<()> {
    if let Some(out) = &options.out
        && out.symlink_metadata().is_ok()
    {
        bail!("{} already exists; choose another name", out.display());
    }
    let (file, meta) = find(home, options.thread_id).await?;
    let text = match options.trace {
        true => trace(home, &file, &meta).await?,
        false if options.markdown => markdown::read(&file, &meta).await?.into_bytes(),
        false if options.atif => atif::read(&file, &meta).await?.into_bytes(),
        false => patch(&file, &meta, options.recorded).await?,
    };
    match &options.out {
        Some(out) => save(out, &text),
        None => {
            let mut stdout = std::io::stdout();
            // A model wrote some of it. A program that reads it gets it as it is.
            let done = match stdout.is_terminal() {
                true => {
                    let text = String::from_utf8_lossy(&text);
                    stdout.write_all(skel_events::printable(&text).as_bytes())
                }
                false => stdout.write_all(&text),
            };
            match done {
                Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                done => Ok(done?),
            }
        }
    }
}

/// Writes a new file for the person alone.
fn save(out: &Path, text: &[u8]) -> anyhow::Result<()> {
    let mut new = std::fs::OpenOptions::new();
    new.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    let write = || new.open(out)?.write_all(text);
    write().with_context(|| format!("write {}", out.display()))
}

/// The conversation of `session` as Markdown in a new file, for the desktop window.
#[cfg(unix)]
pub async fn conversation(home: &Path, session: &str, out: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(out.is_absolute(), "Give a path that starts with / or ~");
    anyhow::ensure!(
        out.symlink_metadata().is_err(),
        "{} already exists. Choose another name",
        out.display()
    );
    let thread = ThreadId::from_string(session).context("the window named no session")?;
    let (file, meta) = find(home, thread).await?;
    save(out, markdown::read(&file, &meta).await?.as_bytes())
}

/// The file of the session and what it says of it.
async fn find(home: &Path, thread: ThreadId) -> anyhow::Result<(PathBuf, SessionMetaLine)> {
    let id = thread.to_string();
    let file = match codex_rollout::find_thread_path_by_id_str(home, &id, None).await? {
        Some(file) => Some(file),
        None => codex_rollout::find_archived_thread_path_by_id_str(home, &id, None).await?,
    };
    let file = file.with_context(|| format!("no saved session {thread}"))?;
    let meta = codex_rollout::read_session_meta_line(&file).await?;
    Ok((file, meta))
}

/// The commit that a session began at. Fails where its files cannot be compared with one.
pub fn base(meta: &SessionMetaLine) -> anyhow::Result<&str> {
    let route = meta.meta.route.as_deref();
    anyhow::ensure!(
        !route.is_some_and(crate::route::is_away),
        "the session's files are on another machine"
    );
    let commit = commit(meta);
    commit.context("the session's record names no commit to compare with")
}

fn commit(meta: &SessionMetaLine) -> Option<&str> {
    let git = meta.git.as_ref();
    let commit = git.and_then(|git| git.commit_hash.as_ref());
    commit.map(|commit| commit.0.as_str())
}

async fn patch(file: &Path, meta: &SessionMetaLine, recorded: bool) -> anyhow::Result<Vec<u8>> {
    let folder = &meta.meta.cwd;
    let head = |source: &[&str]| {
        let mut head = format!("# Session: {}\n", meta.meta.id);
        head.push_str(&format!(
            "# Folder: {}\n",
            one_row(&folder.to_string_lossy())
        ));
        let base = commit(meta).unwrap_or("not known");
        head.push_str(&format!("# Base commit: {}\n", one_row(base)));
        head.extend(source.iter().map(|line| format!("# {}\n", one_row(line))));
        head.push('\n');
        head
    };
    if !recorded {
        let changes = base(meta).and_then(|commit| {
            anyhow::ensure!(folder.is_dir(), "the session's folder is gone");
            changes::since(folder, commit)
        });
        match changes {
            Ok(changes) if changes.is_empty() => {
                bail!(
                    "nothing in {} has changed since the commit the session started at",
                    folder.display()
                )
            }
            Ok(changes) => {
                let head = head(&[
                    "Source: Git. Everything that differs in the folder between the base commit and now,",
                    "no matter who changed it. Apply it at the top of a checkout of the base commit.",
                ]);
                return Ok([head.into_bytes(), changes].concat());
            }
            Err(why) => complain(&format!(
                "Using the edits on the session's record instead, without what commands changed: {why:#}"
            )),
        }
    }
    // Git takes the names in a patch from the top of the checkout.
    let top = changes::top(folder).ok().flatten();
    let top = top.unwrap_or_else(|| folder.clone());
    let Recorded { patches, notes } = recorded::read(file, &top).await?;
    if patches.is_empty() {
        notes.iter().for_each(|note| complain(note));
        bail!(
            "the session's record has no edits to export. It does not include what commands changed"
        );
    }
    let top = format!(
        "Apply it in {}, or at the top of a copy of it.",
        top.display()
    );
    let mut source = vec![
        "Source: the session's record. The result of all its edits with apply_patch.",
        &top,
        "What commands changed is not included, so edits that build on it may not apply.",
    ];
    source.extend(notes.iter().map(String::as_str));
    notes.iter().for_each(|note| complain(note));
    Ok([head(&source), patches].concat().into_bytes())
}

async fn trace(home: &Path, file: &Path, meta: &SessionMetaLine) -> anyhow::Result<Vec<u8>> {
    let redactor = redact::Redactor::new(home, &meta.meta.cwd);
    let mut lines = codex_rollout::open_rollout_line_reader(file).await?;
    let mut out = String::new();
    let mut lost = 0;
    while let Some(line) = lines.next_line().await? {
        match serde_json::from_str(&line) {
            Ok(record) => {
                out.push_str(&redactor.line(record));
                out.push('\n');
            }
            Err(_) if line.trim().is_empty() => {}
            // It cannot be told what is in it.
            Err(_) => lost += 1,
        }
    }
    if lost > 0 {
        complain(&format!(
            "Left out lines of the record that are not valid JSON: {lost}"
        ));
    }
    complain(
        "Skel removed the keys it recognizes and the names of your folders, your user and this \
         machine. The conversation is still there, with prompts, code and command output. Read it \
         before you send it to anyone.",
    );
    Ok(out.into_bytes())
}

#[cfg(all(test, unix))]
#[path = "export_tests.rs"]
mod tests;
