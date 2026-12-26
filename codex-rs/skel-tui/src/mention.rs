//! `@` in the composer: the workspace's files and folders, found by the letters typed after it, so
//! one is named by its path and the agent reads it. Lines of a file can follow its name, as in
//! `@parse#2-4`. The list is read when an `@` is first there, and again at a later one once
//! something ran that may have changed it, on a thread of its own: the interface draws on
//! meanwhile, and the files show when it arrives.

use std::collections::BTreeSet;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::thread;
use std::time::Duration;

use super::within::within;

/// Files listed at most: a larger tree is cut, not walked to its end.
const MOST: usize = 20_000;
/// Files offered at once.
const SHOWN: usize = 8;
/// How long git may take to list them: past it, it is killed and the tree walked instead.
const GIT_WAIT: Duration = Duration::from_secs(3);

/// Where the list goes once read: to the interface's thread, as an input that wakes it.
pub(crate) type Arrive = Arc<dyn Fn(Vec<String>) + Send + Sync>;

#[derive(Default)]
pub(crate) struct Files {
    root: Option<PathBuf>,
    arrive: Option<Arrive>,
    /// The list is as the files are, as far as is known here; and it is being read.
    fresh: bool,
    reading: bool,
    /// Each path read, with its lower case: made once, not at every key.
    list: Vec<(String, String)>,
    /// What was asked for last, and what was found.
    last: Mutex<Option<(String, Vec<String>)>>,
}

#[cfg(feature = "headless")]
impl Clone for Files {
    /// The list as it is. Only one interface can wait for a new one.
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            arrive: None,
            list: self.list.clone(),
            ..Self::default()
        }
    }
}

impl Files {
    pub(crate) fn new(root: PathBuf, arrive: Arrive) -> Self {
        Self {
            root: Some(root),
            arrive: Some(arrive),
            ..Self::default()
        }
    }

    /// Starts reading the list where it is not known, off the interface's thread; it comes back
    /// through the [`Arrive`] given, to be [`Files::loaded`]. An older one is offered meanwhile.
    pub(crate) fn load(&mut self) {
        let (Some(root), Some(arrive)) = (self.root.clone(), self.arrive.clone()) else {
            return;
        };
        if self.fresh || self.reading {
            return;
        }
        self.fresh = true;
        let reader = thread::Builder::new().name("skel-files".into());
        // No thread to read it: no files are offered.
        self.reading = reader.spawn(move || arrive(list(&root))).is_ok();
    }

    /// Something ran that may have made a file or taken one away.
    pub(crate) fn changed(&mut self) {
        self.fresh = false;
    }

    /// Whether a file that is not in the list is none as far as is known here.
    pub(crate) fn known(&self) -> bool {
        self.fresh && !self.reading
    }

    /// The list, read. A folder ends in a `/`.
    pub(crate) fn loaded(&mut self, list: Vec<String>) {
        self.reading = false;
        self.last = Mutex::default();
        let mut folders = BTreeSet::new();
        for path in &list {
            let mut ends = path.rmatch_indices('/').map(|(at, _)| &path[..=at]);
            // Where a folder is known, so are those it is in.
            while ends.next().is_some_and(|folder| folders.insert(folder)) {}
        }
        let folders: Vec<String> = folders.into_iter().map(str::to_string).collect();
        let all = list.into_iter().chain(folders);
        self.list = all.map(|path| (path.to_lowercase(), path)).collect();
    }

    /// The files and folders that `query` could name, the closest first, each with the lines it asks for.
    pub(crate) fn matching(&self, query: &str) -> Vec<String> {
        // A frame asks for the same more than once.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref().is_none_or(|(asked, _)| asked != query) {
            let found = self.closest(query, |_| true);
            let found = match lines(query) {
                // Unless it is part of a name.
                Some((name, lines)) if found.is_empty() => {
                    let files = self.closest(name, |path| !path.ends_with('/')).into_iter();
                    files.map(|path| format!("{path}:{lines}")).collect()
                }
                _ => found,
            };
            *last = Some((query.to_string(), found));
        }
        last.as_ref()
            .map(|(_, found)| found.clone())
            .unwrap_or_default()
    }

    /// The `wanted` paths that hold `query`'s letters in order, the closest first, and of those a file before a
    /// folder.
    fn closest(&self, query: &str, wanted: impl Fn(&str) -> bool) -> Vec<String> {
        let query = query.to_lowercase();
        let list = self.list.iter().filter(|(_, path)| wanted(path));
        let found = list.filter_map(|(lower, path)| {
            let score = score(path, lower, &query)?;
            Some((score, path.ends_with('/'), path.len(), path))
        });
        // Only the closest are shown: each match goes in among them, in order, or not at all.
        let mut closest = Vec::with_capacity(SHOWN + 1);
        for one in found {
            let at = closest.partition_point(|kept| *kept < one);
            if at < SHOWN {
                closest.insert(at, one);
                closest.truncate(SHOWN);
            }
        }
        closest.into_iter().map(|(.., path)| path.clone()).collect()
    }

    #[cfg(test)]
    pub(crate) fn with(list: Vec<String>) -> Self {
        let mut files = Self::default();
        files.loaded(list);
        files.fresh = true;
        files
    }
}

/// The lines asked for after a name, `#7` or `#2-4`, or with a `:` as compilers write them; and the name.
fn lines(query: &str) -> Option<(&str, &str)> {
    let (name, lines) = query.rsplit_once(['#', ':'])?;
    let (first, last) = lines.split_once('-').unwrap_or((lines, "0"));
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (!name.is_empty() && number(first) && number(last)).then_some((name, lines))
}

/// How well `path` (`lower` in lower case) matches `query` (lower is better): its name begins with it, or
/// holds it; the path does; its letters begin words of the name, then of the path; or they are in the path
/// in order. `None` when they are not.
fn score(path: &str, lower: &str, query: &str) -> Option<usize> {
    if query.is_empty() {
        // Not a folder: with nothing typed, the shortest would be all there is.
        return (!path.ends_with('/')).then_some(0);
    }
    let own = name(lower);
    if own.starts_with(query) {
        return Some(0);
    }
    if own.contains(query) {
        return Some(1);
    }
    if lower.contains(query) {
        return Some(2);
    }
    let mut letters = lower.chars();
    if !query.chars().all(|q| letters.any(|c| c == q)) {
        return None;
    }
    if begins_words(name(path), query) {
        return Some(3);
    }
    if begins_words(path, query) {
        return Some(4);
    }
    Some(5)
}

/// The last part of `path`, a folder's too.
fn name(path: &str) -> &str {
    let whole = path.strip_suffix('/').unwrap_or(path);
    &path[whole.rfind('/').map_or(0, |at| at + 1)..]
}

/// Whether `query` can be read off `text` in pieces that each begin a word: `apptest` in `app_tests.rs`,
/// `fs` in `fileSearch.ts`.
fn begins_words(text: &str, query: &str) -> bool {
    let mut before = ' ';
    // Each letter in lower case, and whether a word begins there.
    let letters = text.chars().map(|c| {
        let begins = !before.is_alphanumeric() || (c.is_uppercase() && !before.is_uppercase());
        before = c;
        (c.to_lowercase().next().unwrap_or(c), begins)
    });
    let letters: Vec<(char, bool)> = letters.collect();
    let mut query = query.chars();
    let first = query.next();
    // For each letter, whether what was read of the query so far can end there.
    let ends = letters
        .iter()
        .map(|(c, begins)| *begins && Some(*c) == first);
    let mut ends: Vec<bool> = ends.collect();
    for q in query {
        let (mut just_before, mut earlier) = (false, false);
        for (end, (c, begins)) in ends.iter_mut().zip(&letters) {
            let here = *c == q && (just_before || (*begins && earlier));
            just_before = std::mem::replace(end, here);
            earlier |= just_before;
        }
    }
    ends.contains(&true)
}

/// The workspace's files: what git tracks and would track, else a walk that skips hidden
/// folders and build output.
fn list(root: &Path) -> Vec<String> {
    if let Some(out) = tracked(root) {
        let out = String::from_utf8_lossy(&out);
        let names = out.split_terminator('\0');
        return names.take(MOST).map(str::to_string).collect();
    }
    let mut out = vec![];
    walk(root, root, &mut out);
    out
}

/// What git lists under `root`, a NUL after each name (`-z`): a line each, it writes a name past
/// ASCII as escapes in quotes. Nothing outside a repository, where git is not run: on a Mac without
/// the developer tools it opens a window that offers to install them.
fn tracked(root: &Path) -> Option<Vec<u8>> {
    root.ancestors().find(|dir| dir.join(".git").exists())?;
    // The watcher a repository's config may name is a program, which git would run.
    let listing = "-c core.fsmonitor=false ls-files -z -co --exclude-standard";
    let mut git = Command::new("git");
    git.args(listing.split(' ')).current_dir(root);
    within(git, GIT_WAIT)
}

/// The files under `dir` onto `out`, as paths from `root`, until there are [`MOST`].
fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MOST {
            return;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        // The entry's own type, as git lists it: a linked folder is one entry, never walked
        // into (a link to `.` would be walked again at every level).
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(root, &path, out);
        } else if let Ok(relative) = path.strip_prefix(root) {
            let relative = relative.to_string_lossy();
            out.push(relative.into_owned());
        }
    }
}

#[cfg(test)]
#[path = "mention_tests.rs"]
mod tests;
