//! What differs in a checkout, file by file, for the desktop window.

use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::Context;
use anyhow::ensure;
use serde::Deserialize;
use serde::Serialize;
use skel_events::Edit;
use skel_events::window::MOST_DOWN;

use super::Git;
use super::changes::INDEX;
use super::changes::PLAIN;
use super::changes::Room;
use super::changes::Taken;
use super::path;
use crate::export::whole;

/// How Git lists files that differ, for [`listed`].
pub const LIST: [&str; 6] = [
    "--raw",
    "-z",
    "--no-abbrev",
    "--no-renames",
    "--no-relative",
    "--ignore-submodules=none",
];

/// The largest file that is told where all of it is new or gone, and the most that is told of one that
/// changed.
const MOST_TOLD: usize = 1 << 20;
/// The largest file of which the lines are compared, before and after together.
const MOST_COMPARED: usize = 16 << 20;
/// The most that is read of what Git says of the lines.
const MOST_READ: u64 = 64 << 20;
/// All that is told, and all the names.
const MOST_TEXT: usize = 16 << 20;
const MOST_NAMES: usize = 8 << 20;
/// A byte can take six in JSON, and there is more in the line than these.
const _: () = assert!(6 * (MOST_TEXT + MOST_NAMES) < MOST_DOWN - (8 << 20));
/// The files that are told with their lines.
const MOST_FILES: usize = 5_000;

/// A file as Git has it: its mode, and the ID of what is in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entry {
    pub mode: u32,
    pub id: String,
}

impl Entry {
    pub fn is_link(&self) -> bool {
        self.mode == 0o120000
    }

    /// Whether it is another repository, of which Git has only the commit it is at.
    pub fn is_repository(&self) -> bool {
        self.mode == 0o160000
    }
}

/// A file that is not the same in two states, by its name from the top of the checkout on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Differs {
    pub name: PathBuf,
    pub was: Option<Entry>,
    pub is: Option<Entry>,
}

impl Differs {
    pub fn both(&self) -> impl Iterator<Item = &Entry> {
        self.was.iter().chain(&self.is)
    }
}

/// Reads what Git prints with [`LIST`]: `:MODE MODE ID ID LETTER` and then the name, each to a NUL.
pub fn listed(list: &[u8]) -> anyhow::Result<Vec<Differs>> {
    let mut fields = list.split(|b| *b == 0);
    let mut found = vec![];
    while let Some(head) = fields.next().filter(|head| !head.is_empty()) {
        let name = fields.next();
        let own = std::str::from_utf8(head).ok().and_then(|head| {
            let mut words = head.strip_prefix(':')?.split(' ');
            let mut mode = || u32::from_str_radix(words.next()?, 8).ok();
            let modes = [mode()?, mode()?];
            let mut entry = |mode| {
                let id = words.next()?.to_string();
                Some((mode != 0).then_some(Entry { mode, id }))
            };
            Some(Differs {
                was: entry(modes[0])?,
                is: entry(modes[1])?,
                name: path(name?),
            })
        });
        found.push(own.context("Git listed the files in a format that Skel does not know")?);
    }
    Ok(found)
}

/// What is told of the files that differ, by their names from the top of the checkout on.
#[derive(Debug, Default)]
pub struct Told {
    pub changes: Vec<(PathBuf, Edit)>,
    /// Those that are only named.
    pub untold: Vec<PathBuf>,
}

impl Taken<'_> {
    /// All of it as one tree.
    pub fn tree(&self) -> anyhow::Result<String> {
        let tree = self.git(&self.checkout.top).say(&["write-tree"])?;
        Ok(String::from_utf8_lossy(&tree).trim_end().to_string())
    }

    /// The files that are not the same in two trees.
    pub fn between(&self, from: &str, to: &str) -> anyhow::Result<Vec<Differs>> {
        let args = [&["diff-tree", "-r"], &LIST[..], &[from, to]].concat();
        listed(&self.git(&self.checkout.top).say(&args)?)
    }

    /// What each file was in the last commits since `commit`, with its name.
    pub fn versions(&self, commit: &str) -> anyhow::Result<HashSet<(PathBuf, Option<Entry>)>> {
        const LAST: &str = "--max-count=500";
        let git = self.git(&self.checkout.top);
        let commits = git.say(&["rev-list", LAST, &format!("{commit}..HEAD")])?;
        let args = [&["diff-tree", "--stdin", "--no-commit-id", "-r"], &LIST[..]];
        let all = git.say_with(&args.concat(), self.room.input(&commits)?)?;
        Ok(listed(&all)?
            .into_iter()
            .map(|own| (own.name, own.is))
            .collect())
    }

    /// What differs in `folder` since `commit`. A file that is no text or too large is only named.
    pub fn edits(&self, folder: &Path, commit: &str) -> anyhow::Result<Told> {
        let args = [&["diff-index", "--cached"], &LIST[..], &[commit, "--", "."]];
        let all = listed(&self.git(folder).say(&args.concat())?)?;
        let around = self.checkout.top.as_os_str().len() + 1;
        let names = all.iter().map(|own| around + own.name.as_os_str().len());
        ensure!(
            names.sum::<usize>() <= MOST_NAMES,
            "{} files differ, which is too many to show. Maybe a folder is missing from .gitignore",
            all.len()
        );

        let sizes = self.sizes(&all)?;
        // Of another repository, and of what Git has yet to fetch, it is not known.
        let fits = |own: &Differs, most| {
            let size = |own: &Entry| sizes.get(own.id.as_str()).copied();
            let size: Option<usize> = own.both().map(size).sum();
            size.filter(|size| *size <= most)
        };
        let mut texts: HashMap<&Path, Edit> = HashMap::new();
        let (mut told, mut compared) = (vec![], vec![]);
        for own in all.iter().take(MOST_FILES) {
            match (&own.was, &own.is) {
                (Some(was), Some(is)) if was.id == is.id => {
                    texts.insert(&own.name, Edit::Changed(modes(was, is)));
                }
                (Some(was), Some(is)) if was.is_link() == is.is_link() => {
                    compared.extend(fits(own, MOST_COMPARED).map(|_| own));
                }
                _ => told.extend(fits(own, MOST_TOLD).map(|size| (own, size))),
            }
        }
        // What changed in a file matters more than what a new one has.
        let mut left = MOST_TEXT;
        let mut takes = |size| {
            let rest = left.checked_sub(size);
            left = rest.unwrap_or(left);
            rest.is_some()
        };
        let lines = self.lines(folder, commit, &all, &compared)?.into_iter();
        let lines = lines.filter(|(_, lines)| takes(lines.len()));
        texts.extend(lines.map(|(own, lines)| (own.name.as_path(), Edit::Changed(lines))));
        told.retain(|(_, size)| takes(*size));

        let blobs = self.blobs(told.iter().map(|(own, _)| *own))?;
        let text = |own: &Entry| {
            let bytes = blobs.get(&own.id).filter(|bytes| !bytes.contains(&0))?;
            Some(String::from_utf8_lossy(bytes).into_owned())
        };
        for (own, _) in told {
            let edit = match (&own.was, &own.is) {
                (None, Some(is)) => text(is).map(Edit::Added),
                (Some(was), None) => text(was).map(Edit::Removed),
                // A link where a file was, or the other way round.
                (Some(was), Some(is)) => text(was)
                    .zip(text(is))
                    .map(|(old, new)| Edit::Changed(modes(was, is) + &whole(&old, &new, "a", "b"))),
                (None, None) => None,
            };
            texts.extend(edit.map(|edit| (own.name.as_path(), edit)));
        }

        let mut out = Told::default();
        for own in &all {
            match texts.remove(own.name.as_path()) {
                Some(edit) => out.changes.push((own.name.clone(), edit)),
                None => out.untold.push(own.name.clone()),
            }
        }
        Ok(out)
    }

    /// How large the files are, by their IDs, as far as Git has them.
    fn sizes(&self, all: &[Differs]) -> anyhow::Result<HashMap<String, usize>> {
        let files = all.iter().flat_map(Differs::both);
        let ids = files.filter(|own| !own.is_repository());
        let args = ["cat-file", "--batch-check=%(objectname) %(objectsize)"];
        let sizes = self.about(&args, ids)?;
        let sizes = String::from_utf8_lossy(&sizes).into_owned();
        let sizes = sizes.lines().filter_map(|line| {
            let (id, size) = line.split_once(' ')?;
            Some((id.to_string(), size.parse().ok()?))
        });
        Ok(sizes.collect())
    }

    /// What is in these files, by their IDs.
    fn blobs<'b>(
        &self,
        all: impl Iterator<Item = &'b Differs>,
    ) -> anyhow::Result<HashMap<String, Vec<u8>>> {
        let ids = all.flat_map(Differs::both);
        let said = self.about(&["cat-file", "--batch"], ids)?;
        let mut rest = said.as_slice();
        let mut blobs = HashMap::new();
        // `ID blob SIZE` on a line, then so many bytes, and the end of a line.
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let head = String::from_utf8_lossy(&rest[..end]).into_owned();
            rest = &rest[end + 1..];
            let mut words = head.split(' ');
            let (id, size) = (words.next(), words.nth(1));
            let size = size.and_then(|size| size.parse::<usize>().ok());
            if let (Some(id), Some(size)) = (id, size) {
                let bytes = rest.get(..size).context("Git did not print a whole file")?;
                blobs.insert(id.to_string(), bytes.to_vec());
                rest = rest.get(size + 1..).unwrap_or_default();
            }
        }
        Ok(blobs)
    }

    /// What Git says of each of `ids`.
    fn about<'b>(
        &self,
        args: &[&str],
        ids: impl Iterator<Item = &'b Entry>,
    ) -> anyhow::Result<Vec<u8>> {
        let ids: BTreeSet<&str> = ids.map(|own| own.id.as_str()).collect();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
        let git = self.git(&self.checkout.top);
        git.say_with(args, self.room.input(input.as_bytes())?)
    }

    /// The lines that differ in those of `all` that are `wanted`, as the hunks of a patch.
    fn lines<'b>(
        &self,
        folder: &Path,
        commit: &str,
        all: &[Differs],
        wanted: &[&'b Differs],
    ) -> anyhow::Result<Vec<(&'b Differs, String)>> {
        const ONLY: &str = "only";
        let Some(first) = wanted.first() else {
            return Ok(vec![]);
        };
        // In this index the others are as they were in the commit, so that only these differ.
        std::fs::copy(self.room.join(INDEX), self.room.join(ONLY))?;
        let names: BTreeSet<&Path> = wanted.iter().map(|own| own.name.as_path()).collect();
        let others = all.iter().map(|own| (own.name.as_path(), own.was.as_ref()));
        let others: Vec<_> = others.filter(|(name, _)| !names.contains(name)).collect();
        let top = self.checkout.top.as_path();
        let mut own = self.room.git(&self.checkout, top, ONLY);
        own.settings.extend(self.hooks.iter().cloned());
        put(&self.room, &own, &others)?;

        let mut git = self.room.git(&self.checkout, folder, ONLY);
        // A session can write `.gitattributes`, and so keep a person from seeing what it changed. There
        // are none in the tree with nothing in it. Git before 2.41 does not know this.
        let nothing = match first.both().any(|own| own.id.len() == 64) {
            true => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
            false => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        };
        git.vars.push(("GIT_ATTR_SOURCE", nothing.into()));
        let args = [
            &["diff-index", "--cached", "--patch"],
            &PLAIN[..],
            &[commit, "--", "."],
        ];
        let args: Vec<&OsStr> = args.concat().into_iter().map(OsStr::new).collect();
        let output = git.run_with(&args, Stdio::null(), Some(MOST_READ))?;
        let mut parts = parts(&output.stdout);
        if output.stdout.len() as u64 == MOST_READ {
            // It was cut off somewhere in the last one.
            parts.pop();
        } else {
            let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
            ensure!(output.status.success(), "git diff-index failed: {why}");
        }
        let told = wanted.iter().zip(parts).filter_map(|(own, part)| {
            let (was, is) = (own.was.as_ref()?, own.is.as_ref()?);
            let hunks = hunks(part, &format!("index {}..{}", was.id, is.id))?;
            let lines = modes(was, is) + &hunks;
            (lines.len() <= MOST_TOLD).then_some((*own, lines))
        });
        Ok(told.collect())
    }
}

/// Puts files into the index of `git`, by their names from the top on, or takes them out.
pub fn put(
    room: &Room<'_>,
    git: &Git<'_>,
    files: &[(&Path, Option<&Entry>)],
) -> anyhow::Result<()> {
    let (mut gone, mut there) = (vec![], vec![]);
    for (name, entry) in files {
        let to = match entry {
            Some(own) => {
                there.extend(format!("{:o} {}\t", own.mode, own.id).into_bytes());
                &mut there
            }
            None => &mut gone,
        };
        to.extend(name.as_os_str().as_encoded_bytes());
        to.push(0);
    }
    // One that goes can be in the way of a folder with its name, or the other way round.
    if !gone.is_empty() {
        let args = ["update-index", "--force-remove", "-z", "--stdin"];
        git.say_with(&args, room.input(&gone)?)?;
    }
    if !there.is_empty() {
        let args = ["update-index", "-z", "--index-info"];
        git.say_with(&args, room.input(&there)?)?;
    }
    Ok(())
}

/// The parts of a patch, one for each file. No line of a file looks like the first of a part, since
/// each has a sign before it.
fn parts(patch: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut at = 0;
    for line in patch.split_inclusive(|b| *b == b'\n') {
        starts.extend(line.starts_with(b"diff --git ").then_some(at));
        at += line.len();
    }
    let ends = starts.iter().skip(1).copied().chain([patch.len()]);
    let parts = starts.iter().zip(ends);
    parts.map(|(start, end)| &patch[*start..end]).collect()
}

/// The hunks in a part of a patch, if it is the one with the line `index` and the file is a text.
fn hunks(part: &[u8], index: &str) -> Option<String> {
    let mut is_own = false;
    let mut at = 0;
    for line in part.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"@@ ") {
            return is_own.then(|| String::from_utf8_lossy(&part[at..]).into_owned());
        }
        is_own |= line.starts_with(index.as_bytes());
        at += line.len();
    }
    None
}

/// The change of a file's mode, as Git says it.
fn modes(was: &Entry, is: &Entry) -> String {
    match was.mode == is.mode {
        true => String::new(),
        false => format!("old mode {:o}\nnew mode {:o}\n", was.mode, is.mode),
    }
}
