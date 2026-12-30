//! The way back for the work of a session in a worktree that Skel made: into the main checkout of the
//! repository.
//!
//! The work is taken once, as objects of Git, and what is written comes from those, since the session
//! can write in its worktree at any moment. It is what is new there since the last time. The first time
//! it is what is new since the commit that the session began at, or since a later one that both sides
//! have. Each file goes by itself:
//!
//! - What the checkout has already stays as it is.
//! - What the person changed there and did not commit, or Git does not know of, stops all of it.
//! - A file that is as the session found it, or as Skel left it, gets what the worktree has.
//! - A file that other commits changed gets both changes, unless they are in the same place.
//!
//! Git never writes in the checkout or in its repository. It has its index and new objects elsewhere, and
//! [`swap`] puts the files into their places.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::Context;
use anyhow::anyhow;
use anyhow::bail;
use anyhow::ensure;
use sha2::Digest;
use sha2::Sha256;

use super::CLEANS;
use super::Checkout;
use super::Git;
use super::PROGRAMS;
use super::brought;
use super::brought::Bring;
use super::brought::Memory;
use super::brought::Now;
use super::brought::Wrote;
use super::changes::Taken;
use super::changes::some;
use super::files::Differs;
use super::files::Entry;
use super::files::LIST;
use super::files::listed;
use super::files::put;
use super::is_placed;
use super::path;
use super::programs;
use super::quoted;
use super::review::Work;
use super::review::said;
use super::swap;
use super::swap::Found;
use super::swap::New;
use super::swap::Put;

/// There is no work, or the checkout has all of it.
const NOTHING: &str = "There is nothing new to bring back";
/// The largest file in which two changes are brought together.
const MOST_MERGED: u64 = 16 << 20;

/// The main checkout of the repository, if `own` is a worktree that Skel made for it.
pub fn main_checkout(home: &Path, own: &Checkout) -> anyhow::Result<Option<Checkout>> {
    let is_ours = own.own != own.common
        && own.is_known()
        // Else a session could write the repository.
        && !own.common.starts_with(&own.top)
        && is_placed(home, &own.common, &own.top)?;
    // A bare repository has none.
    let top = own.common.parent().filter(|_| own.common.ends_with(".git"));
    let Some(top) = top.filter(|_| is_ours) else {
        return Ok(None);
    };
    let main = Checkout::around(top)?.filter(|main| {
        main.top == top && main.own == own.common && main.common == own.common && main.is_known()
    });
    Ok(main)
}

/// What it takes to bring the work back.
pub struct Plan {
    /// The branch that the main checkout is on.
    pub branch: Option<String>,
    /// Names the work, and where it goes.
    pub digest: String,
    /// The files of it that the checkout does not have so.
    pub count: usize,
    /// Why it cannot be done.
    pub refusal: Option<String>,
    files: Vec<Wanted>,
    /// The work as the checkout has it, and all of it: two trees.
    from: String,
    to: String,
    /// Both sides began here.
    base: String,
    memory: Memory,
}

/// What speaks against it, with the files that it is about.
#[derive(Default)]
struct Against {
    /// They are repositories of their own.
    inner: Vec<PathBuf>,
    /// The person changed them in the checkout, and did not commit that.
    own: Vec<PathBuf>,
    /// They are where a file would go, or a folder around it.
    way: Vec<PathBuf>,
    /// Commits there changed them in the same places.
    both: Vec<PathBuf>,
}

/// A file that has to be another one in the checkout, or gone.
#[derive(Debug)]
struct Wanted {
    name: PathBuf,
    found: Found,
    before: Option<Entry>,
    after: Option<Entry>,
}

/// Looks at how what was `taken` from a worktree goes into its main checkout.
pub fn plan(work: &Work, taken: &Taken<'_>, into: &Checkout) -> anyhow::Result<Plan> {
    let branch = branch(&into.git(&into.top))?;
    let base = base(work, taken, into)?;
    let to = taken.tree()?;
    let mut plan = Plan {
        digest: digest(into, branch.as_deref(), [&base, &to]),
        branch,
        count: 0,
        refusal: None,
        files: vec![],
        from: base.clone(),
        to,
        base,
        memory: Memory::of(&work.home, &taken.checkout.top, &into.top),
    };
    if let Err(why) = plan.look(work, taken, into) {
        plan.refusal = Some(said(&why));
    }
    Ok(plan)
}

/// The tree of the last commit that both sides have. That is the one that the session began at, or a
/// later one once somebody merged one side into the other.
fn base(work: &Work, taken: &Taken<'_>, into: &Checkout) -> anyhow::Result<String> {
    let git = taken.git(&taken.checkout.top);
    let mut base = work.base.clone();
    if let (Some(own), Some(other)) = (commit(&git)?, commit(&into.git(&into.top))?)
        && let Some(both) = git.ask(&["merge-base", &own, &other])?
    {
        let both = String::from_utf8_lossy(&both).trim_end().to_string();
        let later = ["merge-base", "--is-ancestor", &base, &both];
        if git.ask(&later)?.is_some() {
            base = both;
        }
    }
    let tree = git.say(&["rev-parse", &format!("{base}^{{tree}}")])?;
    Ok(String::from_utf8_lossy(&tree).trim_end().to_string())
}

fn digest(into: &Checkout, branch: Option<&str>, trees: [&String; 2]) -> String {
    let mut own = Sha256::new();
    let (top, branch) = (into.top.as_os_str().as_bytes(), branch.unwrap_or_default());
    for part in [
        top,
        branch.as_bytes(),
        trees[0].as_bytes(),
        trees[1].as_bytes(),
    ] {
        own.update((part.len() as u64).to_le_bytes());
        own.update(part);
    }
    format!("{:x}", own.finalize())
}

impl Plan {
    /// Fails with why it cannot be done.
    fn look(&mut self, work: &Work, taken: &Taken<'_>, into: &Checkout) -> anyhow::Result<()> {
        let by_hand = match branch(&taken.git(&taken.checkout.top))? {
            Some(own) => format!(
                "Commit the work in its worktree, then merge it yourself: git -C {} merge {}",
                quoted(&into.top),
                skel_tui::quoted(&own)
            ),
            None => "Commit the work in its worktree on a branch, then merge that yourself".into(),
        };
        let mut states = States {
            taken,
            to: self.to.clone(),
            files: HashMap::new(),
        };
        // As long as nothing more is known, it is all that the session did.
        self.count = states.since(&self.base).map_or(0, BTreeMap::len);
        let there = There::new(taken, into);
        let mut there =
            there.map_err(|why| anyhow!("Skel cannot write there: {why:#}. {by_hand}"))?;
        let news = self.news(&mut there, &mut states, into)?;
        there.look(news.keys().cloned())?;
        let against = self.sort(news, &there, &mut states, work)?;

        let (missed, top) = (&taken.missed, into.top.display());
        ensure!(
            missed.is_empty(),
            "Git cannot read this in the worktree: {}",
            some(missed)
        );
        ensure!(
            against.inner.is_empty(),
            "This is a Git repository of its own, which Skel does not bring back: {}. Move it elsewhere",
            some(&against.inner)
        );
        ensure!(
            against.own.is_empty(),
            "The same files have changes in {top} that are not committed: {}. Commit or stash those first",
            some(&against.own)
        );
        ensure!(
            against.way.is_empty(),
            "Something else is in the way in {top}: {}. Move it first",
            some(&against.way)
        );
        ensure!(
            against.both.is_empty(),
            "Both sides changed the same places: {}. {by_hand}",
            some(&against.both)
        );
        ensure!(!self.files.is_empty(), NOTHING);
        Ok(())
    }

    /// Finds out what the checkout has of the work already, and what is new since then.
    fn news(
        &mut self,
        there: &mut There<'_>,
        states: &mut States<'_>,
        into: &Checkout,
    ) -> anyhow::Result<BTreeMap<PathBuf, Differs>> {
        there.look(self.memory.names())?;
        let last = self.memory.stands(
            |name| there.now(name),
            |own, now| match &own.before {
                // Hardly any other file would have the same new name.
                None => Ok(now.is_some()),
                before => {
                    let both = there.merged([before, now, &own.after])?;
                    Ok(both.as_ref() == Some(now))
                }
            },
        )?;
        if let Some(last) = last
            // Git can have removed what nothing in the repository led to.
            && states.since(&last.to).is_some()
        {
            self.from = last.to.clone();
            self.digest = digest(into, self.branch.as_deref(), [&self.from, &self.to]);
        }
        let news = states.since(&self.from);
        let mut news = news.context("Git cannot compare the work")?.clone();
        // What Skel wrote and is still there goes on from that, also if the rest was taken back.
        for name in self.memory.names() {
            let now = there.of(&name)?.now.as_ref();
            if self.memory.wrote(&name, now)
                && let Some(state) = self.memory.state(&name, now)
                && let Some(own) = states.since(state).and_then(|all| all.get(&name))
            {
                news.insert(name, own.clone());
            }
        }
        Ok(news)
    }

    /// Finds out what is to be written for the `news`, and what speaks against it.
    fn sort(
        &mut self,
        news: BTreeMap<PathBuf, Differs>,
        there: &There<'_>,
        states: &mut States<'_>,
        work: &Work,
    ) -> anyhow::Result<Against> {
        self.count = 0;
        let mut against = Against::default();
        let mut versions = None;
        for news in news.into_values() {
            let seen = there.of(&news.name)?;
            if news.both().any(Entry::is_repository) {
                if seen.index != news.is {
                    self.count += 1;
                    against.inner.push(news.name);
                }
                continue;
            }
            // A commit of the session can be there without its history, as after a squashed merge.
            let mut is_version = || {
                let all = match &versions {
                    Some(all) => all,
                    None => versions.insert(there.taken.versions(&work.base)?),
                };
                anyhow::Ok(all.contains(&(news.name.clone(), seen.now.clone())))
            };
            // What the person did in the checkout began with this.
            let state = self.memory.state(&news.name, seen.now.as_ref());
            let before = match state.and_then(|state| states.was(state, &news)) {
                Some(state) => state,
                None if states.was(&self.base, &news).as_ref() == Some(&seen.now) => {
                    seen.now.clone()
                }
                None if seen.is_clean && seen.now != news.is && is_version()? => seen.now.clone(),
                None => news.was.clone(),
            };
            let after = there.merged([&before, &seen.now, &news.is])?;
            let is_there = matches!(seen.found, Found::Nothing | Found::File(_))
                || seen.now == news.is && news.is.is_none();
            if is_there && after.as_ref() == Some(&seen.now) {
                continue;
            }
            self.count += 1;
            let is_skels = self.memory.wrote(&news.name, seen.now.as_ref());
            match after {
                _ if !seen.is_clean && !is_skels => match seen.is_known {
                    true => against.own.push(news.name),
                    false => against.way.push(news.name),
                },
                Some(after) => self.files.push(Wanted {
                    name: news.name,
                    found: seen.found.clone(),
                    before: seen.now.clone(),
                    after,
                }),
                None => against.both.push(news.name),
            }
        }
        // A file cannot be where something else is, unless that goes with the rest.
        let goes = self.files.iter().filter(|own| own.after.is_none());
        let goes: HashSet<&Path> = goes.map(|own| own.name.as_path()).collect();
        for own in self.files.iter().filter(|own| own.after.is_some()) {
            match &own.found {
                Found::Behind(other) if !goes.contains(other.as_path()) => {
                    against.way.push(other.clone());
                }
                Found::Other if !is_left_empty(&there.into.top, &own.name, &goes) => {
                    against.way.push(own.name.clone());
                }
                _ => {}
            }
        }
        against.way.sort();
        against.way.dedup();
        Ok(against)
    }

    /// What each file is to have in the checkout, as files elsewhere. Git makes them as it would there,
    /// with the ends of lines that are set and through filters of the person's own.
    fn stage(&self, taken: &Taken<'_>, into: &Checkout) -> anyhow::Result<Vec<Put>> {
        const AFTER: &str = "after";
        let room = &taken.room;
        // In here is what the last commit says of files, too.
        room.copy_index(into, AFTER)?;
        let (empty, out) = (room.join("empty"), room.join("out"));
        std::fs::create_dir(&empty)?;
        let mut git = room.git(into, &empty, AFTER);
        git.vars.push(("GIT_WORK_TREE", empty.clone().into()));
        git.settings
            .extend(programs(&into.git(&into.top), PROGRAMS)?);
        let files = self.files.iter();
        let files: Vec<_> = files
            .map(|own| (own.name.as_path(), own.after.as_ref()))
            .collect();
        put(room, &git, &files)?;

        let mut names = vec![];
        for (name, _) in files.iter().filter(|(_, after)| after.is_some()) {
            names.extend(name.as_os_str().as_bytes());
            names.push(0);
        }
        let mut to = OsString::from("--prefix=");
        to.push(&out);
        to.push("/");
        let args = [
            "checkout-index".as_ref(),
            to.as_ref(),
            "-z".as_ref(),
            "--stdin".as_ref(),
        ];
        let made = git.run_with(&args, room.input(&names)?, None)?;
        let why = String::from_utf8_lossy(&made.stderr).trim().to_string();
        ensure!(made.status.success(), "git checkout-index failed: {why}");

        let puts = self.files.iter().map(|own| {
            let from = out.join(&own.name);
            let new = match &own.after {
                None => New::Nothing,
                Some(_) if from.is_symlink() => New::Link(from.read_link()?),
                Some(after) => New::File(from, after.mode == 0o100755),
            };
            let was = match own.found {
                Found::File(stamp) => Some(stamp),
                _ => None,
            };
            let name = own.name.clone();
            Ok(Put { name, was, new })
        });
        puts.collect()
    }
}

/// Brings the work with this `digest` back. Returns where to, and how many files changed there.
pub fn bring(work: &Work, digest: &str) -> anyhow::Result<(PathBuf, usize)> {
    let _lock = brought::lock(&work.home)?;
    let (taken, into) = work.take()?;
    let into = into.context("This session is in no worktree that Skel made")?;
    let mut plan = plan(work, &taken, &into)?;
    if let Some(why) = &plan.refusal
        && (why == NOTHING || plan.digest == digest)
    {
        bail!("{why}");
    }
    ensure!(
        plan.digest == digest,
        "The work changed since you looked at it. Look at it again, then bring it back"
    );
    let puts = plan.stage(&taken, &into)?;
    let files = plan.files.iter();
    let files = files.map(|own| Wrote::new(&own.name, own.before.clone(), own.after.clone()));
    let new = Bring {
        from: plan.from.clone(),
        to: plan.to.clone(),
        done: false,
        files: files.collect(),
    };
    // Before anything is written, so that what a crash leaves behind is known for Skel's own.
    plan.memory.begin(new, &taken.room.join("objects"))?;
    if let Err(why) = swap::all(&into.top, &into.common, &puts) {
        let _ = plan.memory.undo();
        return Err(why.context("Nothing was brought back"));
    }
    // Should this fail, the next time finds out by looking at each file.
    let _ = plan.memory.finish();
    brought::forget(&work.home);
    Ok((into.top, puts.len()))
}

/// Whether nothing would be left in the folder `name` without the files in `goes`.
fn is_left_empty(top: &Path, name: &Path, goes: &HashSet<&Path>) -> bool {
    let Ok(entries) = std::fs::read_dir(top.join(name)) else {
        return false;
    };
    let mut some = false;
    for entry in entries {
        some = true;
        let own = entry.map(|own| (name.join(own.file_name()), own.file_type()));
        let goes = match own {
            Ok((own, Ok(kind))) if kind.is_dir() => is_left_empty(top, &own, goes),
            Ok((own, _)) => goes.contains(own.as_path()),
            Err(_) => false,
        };
        if !goes {
            return false;
        }
    }
    some
}

/// The commit that a checkout is at.
pub(super) fn commit(git: &Git<'_>) -> anyhow::Result<Option<String>> {
    let own = git.ask(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])?;
    Ok(own.map(|own| String::from_utf8_lossy(&own).trim_end().to_string()))
}

/// The branch that a checkout is on.
fn branch(git: &Git<'_>) -> anyhow::Result<Option<String>> {
    let own = git.head()?;
    Ok(own.and_then(|own| Some(own.strip_prefix("refs/heads/")?.to_string())))
}

/// The work as it is and as it was, each state a tree.
struct States<'a> {
    taken: &'a Taken<'a>,
    /// What it is now.
    to: String,
    /// The files that are not the same now, by the state since which that is so. There are none of a
    /// state that Git has no more.
    files: HashMap<String, Option<BTreeMap<PathBuf, Differs>>>,
}

impl States<'_> {
    fn since(&mut self, state: &str) -> Option<&BTreeMap<PathBuf, Differs>> {
        let files = self.files.entry(state.to_string());
        let files = files.or_insert_with(|| {
            let all = self.taken.between(state, &self.to).ok()?.into_iter();
            Some(all.map(|own| (own.name.clone(), own)).collect())
        });
        files.as_ref()
    }

    /// What the file of `news` was in `state`.
    fn was(&mut self, state: &str, news: &Differs) -> Option<Option<Entry>> {
        let own = self.since(state)?.get(&news.name);
        // One that is not among them is as it is now.
        Some(own.map_or(&news.is, |own| &own.was).clone())
    }
}

/// The main checkout, as far as it was looked at.
struct There<'a> {
    taken: &'a Taken<'a>,
    into: &'a Checkout,
    hooks: Vec<(String, String)>,
    /// All that its index has, as `git ls-files --stage -z` lists it.
    index: Vec<u8>,
    /// What the last commit has where the index has something else. `None` if there is no commit.
    last: Option<HashMap<PathBuf, Option<Entry>>>,
    files: HashMap<PathBuf, Seen>,
}

#[derive(Clone, Debug)]
struct Seen {
    found: Found,
    /// What it is, if Git took it as it is now.
    now: Option<Entry>,
    index: Option<Entry>,
    /// Git has it in the index or in the last commit.
    is_known: bool,
    /// It is the same in all three, or in none.
    is_clean: bool,
}

impl<'a> There<'a> {
    fn new(taken: &'a Taken<'a>, into: &'a Checkout) -> anyhow::Result<Self> {
        let git = into.git(&into.top);
        let hooks = programs(&git, CLEANS)?;
        programs(&git, PROGRAMS)?;
        let index = git.say(&["ls-files", "--stage", "-z"])?;
        let last = commit(&git)?.map(|head| {
            let args = [&["diff-index", "--cached"], &LIST[..], &[&head]].concat();
            let staged = listed(&git.say(&args)?)?.into_iter();
            anyhow::Ok(staged.map(|own| (own.name, own.was)).collect())
        });
        Ok(Self {
            taken,
            into,
            hooks,
            index,
            last: last.transpose()?,
            files: HashMap::new(),
        })
    }

    /// Git with an index of its own that has nothing in it yet.
    fn git(&self) -> Git<'_> {
        let room = &self.taken.room;
        let _ = std::fs::remove_file(room.join("there"));
        let mut git = room.git(self.into, &self.into.top, "there");
        git.settings.extend(self.hooks.iter().cloned());
        git
    }

    fn of(&self, name: &Path) -> anyhow::Result<&Seen> {
        self.files.get(name).context("a file was not looked at")
    }

    fn now(&self, name: &Path) -> Now {
        let seen = self.files.get(name);
        seen.map_or_else(Now::default, |seen| Now {
            entry: seen.now.clone(),
            known: seen.is_known,
        })
    }

    /// Looks at the files with these names. Each is read, whatever Git was told to think of it.
    fn look(&mut self, names: impl IntoIterator<Item = PathBuf>) -> anyhow::Result<()> {
        let names: BTreeSet<PathBuf> = names.into_iter().collect();
        let names: Vec<PathBuf> = names
            .into_iter()
            .filter(|name| !self.files.contains_key(name))
            .collect();
        let wanted: HashSet<&[u8]> = names.iter().map(|own| own.as_os_str().as_bytes()).collect();
        let index = entries(&self.index, |name| wanted.contains(name));
        let mut found = vec![];
        for name in &names {
            let own = swap::look(&self.into.top, name);
            found.push(own.with_context(|| format!("look at {}", name.display()))?);
        }

        let is_file = |found: &Found| matches!(found, Found::File(_));
        let files = names.iter().zip(&found).filter(|(_, found)| is_file(found));
        let files: Vec<&Path> = files.map(|(name, _)| name.as_path()).collect();
        let mut now = HashMap::new();
        if !files.is_empty() {
            let (git, room) = (self.git(), &self.taken.room);
            // By what it has there Git tells how the lines of a file end.
            let own = files.iter().filter_map(|name| {
                let (_, entry) = index.get(*name).filter(|(stage, _)| *stage == 0)?;
                (!entry.is_repository()).then_some((*name, Some(entry)))
            });
            put(room, &git, &own.collect::<Vec<_>>())?;
            let mut input = vec![];
            for name in files {
                input.extend(name.as_os_str().as_bytes());
                input.push(0);
            }
            let args = ["update-index", "--add", "--remove", "-z", "--stdin"];
            git.say_with(&args, room.input(&input)?)?;
            now = entries(&git.say(&["ls-files", "--stage", "-z"])?, |_| true);
        }
        for (name, found) in names.iter().zip(found) {
            let now = now.remove(name.as_path()).map(|(_, own)| own);
            let staged = index.get(name.as_path());
            let has_conflict = staged.is_some_and(|(stage, _)| *stage != 0);
            let index = staged.map(|(_, own)| own.clone());
            let last = self.last.as_ref();
            let last = last.and_then(|last| last.get(name).unwrap_or(&index).clone());
            let seen = Seen {
                is_known: index.is_some() || last.is_some(),
                is_clean: !has_conflict && now == index && now == last,
                found,
                now,
                index,
            };
            self.files.insert(name.clone(), seen);
        }
        Ok(())
    }

    /// What comes of a file that was `ours` and `theirs` after it was one and the same `before`. `None`
    /// if both changed it in the same place.
    fn merged(
        &self,
        [before, ours, theirs]: [&Option<Entry>; 3],
    ) -> anyhow::Result<Option<Option<Entry>>> {
        if ours == before || ours == theirs {
            return Ok(Some(theirs.clone()));
        }
        if theirs == before {
            return Ok(Some(ours.clone()));
        }
        let all = [before, ours, theirs].map(Option::as_ref);
        let [Some(before), Some(ours), Some(theirs)] = all else {
            return Ok(None);
        };
        if [before, ours, theirs].iter().any(|own| own.is_link()) {
            return Ok(None);
        }
        let mode = match ours.mode == before.mode {
            true => theirs.mode,
            false => ours.mode,
        };
        let id = match () {
            () if ours.id == before.id || ours.id == theirs.id => theirs.id.clone(),
            () if theirs.id == before.id => ours.id.clone(),
            () => match self.merged_text([&before.id, &ours.id, &theirs.id])? {
                Some(id) => id,
                None => return Ok(None),
            },
        };
        Ok(Some(Some(Entry { mode, id })))
    }

    fn merged_text(&self, [before, ours, theirs]: [&str; 3]) -> anyhow::Result<Option<String>> {
        let (git, room) = (self.git(), &self.taken.room);
        let mut args: Vec<OsString> = vec!["merge-file".into(), "--stdout".into()];
        for (name, id) in [("ours", ours), ("before", before), ("theirs", theirs)] {
            let show = ["cat-file", "blob", id].map(OsStr::new);
            let file = git.run_with(&show, Stdio::null(), Some(MOST_MERGED))?;
            // It is too large, or no text.
            if !file.status.success()
                || file.stdout.len() as u64 == MOST_MERGED
                || file.stdout.contains(&0)
            {
                return Ok(None);
            }
            std::fs::write(room.join(name), file.stdout)?;
            args.push(room.join(name).into());
        }
        let args: Vec<&OsStr> = args.iter().map(OsString::as_os_str).collect();
        let merged = git.run(&args)?;
        if !merged.status.success() {
            return Ok(None);
        }
        let args = ["hash-object", "-w", "--stdin"];
        let id = git.say_with(&args, room.input(&merged.stdout)?)?;
        Ok(Some(String::from_utf8_lossy(&id).trim_end().to_string()))
    }
}

/// What `git ls-files --stage -z` lists of the files that are `wanted`: `MODE ID STAGE`, a tab and the
/// name. The stage is not 0 of one that is in conflict.
fn entries(list: &[u8], wanted: impl Fn(&[u8]) -> bool) -> HashMap<PathBuf, (u32, Entry)> {
    let files = list.split(|b| *b == 0).filter_map(|file| {
        let tab = file.iter().position(|b| *b == b'\t')?;
        let name = Some(&file[tab + 1..]).filter(|name| wanted(name))?;
        let mut words = std::str::from_utf8(&file[..tab]).ok()?.split(' ');
        let mode = u32::from_str_radix(words.next()?, 8).ok()?;
        let id = words.next()?.to_string();
        let stage = words.next()?.parse().ok()?;
        Some((path(name), (stage, Entry { mode, id })))
    });
    files.collect()
}
