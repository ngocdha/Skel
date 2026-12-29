//! What the person said before in this folder, in this session and in others: the up arrow brings it back.
//!
//! One file in the Skel home has a line of JSON for each prompt. Several sessions write it at once, so each
//! write is one append under a lock. The prompts are in the session logs too; this only finds them without
//! reading those. `[history]` in `config.toml` turns it off, with `persistence = "none"`, or bounds it.

use std::fs::File;
use std::fs::OpenOptions;
use std::fs::TryLockError;
use std::io;
use std::io::Read as _;
use std::io::Seek as _;
use std::io::SeekFrom;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use codex_config::types::HistoryPersistence;
use codex_core_api::Config;
use serde::Deserialize;
use serde::Serialize;

/// The bytes that the file may have before its older half goes, unless the person says how many.
const MOST_BYTES: usize = 1024 * 1024;
/// A longer prompt is a document that was pasted, which nobody looks for with an arrow.
const LONGEST: usize = 16 * 1024;
/// The prompts of one folder that are brought back.
const OFFERED: usize = 200;

#[derive(Serialize, Deserialize)]
struct Prompt {
    folder: PathBuf,
    text: String,
}

/// The prompts of a folder.
pub(crate) struct Recall {
    /// `None` where the person wants none kept.
    file: Option<PathBuf>,
    folder: PathBuf,
    most: usize,
}

impl Recall {
    pub(crate) fn of(config: &Config) -> Self {
        let keeps = config.history.persistence == HistoryPersistence::SaveAll;
        Self {
            file: keeps.then(|| config.codex_home.join("prompts.jsonl").to_path_buf()),
            folder: config.cwd.to_path_buf(),
            most: config.history.max_bytes.unwrap_or(MOST_BYTES),
        }
    }

    /// Whether the person lets what they write be kept.
    pub(crate) fn keeps(&self) -> bool {
        self.file.is_some()
    }

    /// What was said here before, the oldest first. A file that cannot be read has nothing.
    pub(crate) fn earlier(&self) -> Vec<String> {
        let Some(text) = self.file.as_deref().and_then(|file| read(file).ok()) else {
            return vec![];
        };
        let said = text.lines().rev().filter_map(|line| {
            let prompt: Prompt = serde_json::from_str(line).ok()?;
            (prompt.folder == self.folder).then_some(prompt.text)
        });
        let mut said: Vec<String> = said.take(OFFERED).collect();
        said.reverse();
        said
    }

    /// Keeps `text`. That it could not be written is no reason to disturb the person: it is in the session's log.
    pub(crate) fn keep(&self, text: &str) {
        if let Some(file) = &self.file
            && !text.trim().is_empty()
            && text.len() <= LONGEST
        {
            let _ = self.append(file, text);
        }
    }

    fn append(&self, path: &Path, text: &str) -> io::Result<()> {
        let prompt = Prompt {
            folder: self.folder.clone(),
            text: text.to_string(),
        };
        let line = serde_json::to_string(&prompt)? + "\n";
        if line.len() > self.most {
            return Ok(());
        }
        let mut file = opened(path)?;
        lock(&file)?;
        let size = usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX);
        if size.saturating_add(line.len()) > self.most {
            let mut all = vec![];
            file.read_to_end(&mut all)?;
            let kept = newest(&all, (self.most / 2).saturating_sub(line.len()));
            file.set_len(0)?;
            file.write_all(kept)?;
        } else if size > 0 {
            // A line that was cut short, as when the disk was full, must not take this one with it.
            let mut last = [0];
            file.seek(SeekFrom::End(-1))?;
            file.read_exact(&mut last)?;
            if last != *b"\n" {
                file.write_all(b"\n")?;
            }
        }
        file.write_all(line.as_bytes())
    }
}

/// Takes the lock, which another session has for a moment at the most, as has a command that is just being
/// started: until it runs, it has all of this process's files. A file system that hangs is not waited for.
fn lock(file: &File) -> io::Result<()> {
    let mut tries = 100;
    loop {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) if tries > 0 => {
                tries -= 1;
                std::thread::sleep(Duration::from_millis(1));
            }
            taken => return Ok(taken?),
        }
    }
}

/// The last whole lines of `all` that are `most` bytes or less.
fn newest(all: &[u8], most: usize) -> &[u8] {
    let Some(cut) = all.len().checked_sub(most).filter(|cut| *cut > 0) else {
        return all;
    };
    // The byte before it may end a line.
    let end = all[cut - 1..].iter().position(|byte| *byte == b'\n');
    end.map_or(&[], |end| &all[cut + end..])
}

fn read(path: &Path) -> io::Result<String> {
    // A line that was cut short is no reason to lose the others.
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The file, for its owner alone.
fn opened(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

#[cfg(test)]
#[path = "recall_tests.rs"]
mod tests;
