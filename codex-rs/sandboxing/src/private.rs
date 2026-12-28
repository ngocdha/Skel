//! What a process keeps from what it runs in a sandbox: files of its own that no command reads,
//! such as its keys and logins, and folders of its own that no command writes, such as its home.
//! The session's profile does not name them, so approvals and resume work as before: a command
//! that runs outside the sandbox has them as the user does, and so does a profile whose
//! commands have the whole disk.
//!
//! Each launch asks again, about all of its rules together. What the user grants for a command, a
//! turn or a session comes after the start, and a link can lead elsewhere by then.

use std::fmt;
use std::io;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;
use std::sync::OnceLock;

use codex_protocol::models::AdditionalPermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::PROTECTED_METADATA_PATH_NAMES;
use codex_protocol::permissions::grants_root_write;
use codex_utils_absolute_path::AbsolutePathBuf;

type Source = Box<dyn Fn() -> Vec<PathBuf> + Send + Sync>;

static SOURCE: OnceLock<Source> = OnceLock::new();
static READ_ONLY: OnceLock<Vec<PathBuf>> = OnceLock::new();
static OPEN: OnceLock<PathBuf> = OnceLock::new();

/// Name the files and folders this process keeps private. `source` is asked before every
/// sandboxed launch and guarded read, so it can list what exists now. The first call counts.
pub fn keep_private(source: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) {
    let _ = SOURCE.set(Box::new(source));
}

/// What [`keep_private`] named, as it is now, by every name that a mount gives it.
pub fn private_paths() -> Vec<PathBuf> {
    let mut paths = SOURCE.get().map(|source| source()).unwrap_or_default();
    let real = paths.iter().filter_map(|path| path.canonicalize().ok());
    let others = other_names(real);
    paths.extend(others);
    paths
}

/// The names that these have besides `paths`, by a second mount of what they are in. None of `paths`
/// leads through a link. One that is not there yet has them too.
#[cfg(target_os = "linux")]
fn other_names(paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mounts = crate::mounts::Mounts::now();
    paths.flat_map(|path| mounts.others(&path)).collect()
}

#[cfg(not(target_os = "linux"))]
fn other_names(_paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    vec![]
}

/// Name the folders of this process that commands may read and never write. A link to one is
/// named as the user spells it. One that is not there yet counts from when it is. The first call
/// counts.
pub fn keep_read_only(folders: Vec<PathBuf>) {
    let _ = READ_ONLY.set(folders);
}

/// Let what this process starts write in `folder` all the same, which lies in one that
/// [`keep_read_only`] named. This is for a process that starts one program and made the folder for it
/// alone. The first call counts.
pub fn let_write(folder: PathBuf) {
    let _ = OPEN.set(folder);
}

/// What [`keep_read_only`] named.
pub fn read_only_folders() -> &'static [PathBuf] {
    READ_ONLY.get().map_or(&[], Vec::as_slice)
}

/// What a launch keeps from its command.
#[derive(Default)]
pub(crate) struct Kept<'a> {
    private: Vec<PathBuf>,
    read_only: &'a [PathBuf],
    /// See [`let_write`].
    open: Option<&'a Path>,
}

impl Kept<'static> {
    /// What this process named, as it is now.
    pub(crate) fn now() -> Self {
        Self {
            private: private_paths(),
            read_only: read_only_folders(),
            open: OPEN.get().map(PathBuf::as_path),
        }
    }
}

impl Kept<'_> {
    /// Narrows `policy` for a launch, unless it gives commands the whole disk.
    pub(crate) fn hold(&self, policy: &mut FileSystemSandboxPolicy, cwd: &Path) -> io::Result<()> {
        // The Windows sandboxes have not been tried with these rules.
        if !cfg!(windows) && !policy.has_full_disk_write_access() {
            hold_read_only(policy, cwd, self.read_only).map_err(io::Error::other)?;
        }
        deny_private(policy, cwd, &self.private);
        if let Some(open) = self.open.filter(|_| !policy.has_full_disk_write_access()) {
            push(policy, open.to_path_buf(), FileSystemAccessMode::Write);
        }
        Ok(())
    }
}

/// Deny `private` to a launch with `policy`, unless the policy gives commands the whole disk.
///
/// Only a path the policy would let a command read gets a rule, so a profile that already
/// hides one stays as it is. The Linux sandbox covers a denied path that exists and, inside a
/// writable folder, would put an empty file in place of a missing one. So a missing path gets
/// no rule there. Each launch looks again, and a file made later is hidden from the next one.
/// So is one that is replaced by a rename: that takes the cover off in commands already running.
pub fn deny_private(policy: &mut FileSystemSandboxPolicy, cwd: &Path, private: &[PathBuf]) {
    // The Windows sandboxes have not been tried with these rules.
    if cfg!(windows) || private.is_empty() || policy.has_full_disk_write_access() {
        return;
    }
    // The sandbox hides the file itself, whatever name leads to it.
    let hidden: Vec<PathBuf> = private
        .iter()
        .flat_map(|path| {
            let named = (!cfg!(target_os = "linux")).then(|| path.clone());
            named.into_iter().chain(path.canonicalize().ok())
        })
        .collect();
    // A rule for something in a hidden folder would open that part of it again.
    let rules = std::mem::take(&mut policy.entries);
    let (mut kept, mut written) = (vec![], vec![]);
    for rule in rules {
        let places = places(&rule, cwd);
        let inside = |place: &PathBuf| {
            let mut hidden = hidden.iter();
            hidden.any(|hidden| place != hidden && place.starts_with(hidden))
        };
        if rule.access != FileSystemAccessMode::Deny && places.iter().any(inside) {
            continue;
        }
        if rule.access.can_write() {
            written.extend(places);
        }
        kept.push(rule);
    }
    policy.entries = kept;
    let mut denied = Vec::new();
    for path in hidden {
        // A folder that commands write can be named through a link, which the policy does not see.
        let shown = policy.can_read_local_path_with_cwd(&path, cwd)
            || written.iter().any(|place| path.starts_with(place));
        if shown && !denied.contains(&path) {
            denied.push(path);
        }
    }
    for path in denied {
        push(policy, path, FileSystemAccessMode::Deny);
    }
}

/// Whether `path` is one of `private` or lies in one.
pub fn is_private(path: &Path, private: &[PathBuf]) -> bool {
    private.iter().any(|kept| {
        path.starts_with(kept)
            || kept
                .canonicalize()
                .is_ok_and(|resolved| path.starts_with(resolved))
    })
}

/// A folder that has to stay read-only is reached through a link that commands could replace.
#[derive(Debug, PartialEq, Eq)]
pub struct LooseLink {
    /// Where the link stands.
    pub link: PathBuf,
    /// The folder itself.
    pub folder: PathBuf,
}

impl fmt::Display for LooseLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { link, folder } = self;
        write!(
            f,
            "{} is a link to the Skel home {}, and a command that may write in {} could put \
             another one in its place",
            link.display(),
            folder.display(),
            link.parent().unwrap_or(link).display()
        )
    }
}

impl std::error::Error for LooseLink {}

/// Take from `policy` whatever lets commands write in one of `folders`, by any name of it.
///
/// A rule for a folder above one of them stays, and the folder gets a narrower one beside it. A rule
/// that leads to the folder itself, or into it, goes.
///
/// Fails if commands could replace a link that leads to one of `folders`. A sandbox holds the
/// folder and not the link, and whoever starts this program next would follow another one.
pub fn hold_read_only(
    policy: &mut FileSystemSandboxPolicy,
    cwd: &Path,
    folders: &[PathBuf],
) -> Result<(), LooseLink> {
    if !policy.entries.iter().any(|rule| rule.access.can_write()) {
        return Ok(());
    }
    // By their other names too, and those of a link on the way.
    let real = folders.iter().filter_map(|own| own.canonicalize().ok());
    let mut others = other_names(real.chain(folders.iter().flat_map(|own| links(own))));
    // WSL shows the whole disk a second time here. The sandbox covers all of that, and takes no rule
    // for a part of it.
    others.retain(|own| !own.starts_with("/mnt/wslg/distro"));
    // One that is not there has nothing to keep.
    let folders: Vec<(&PathBuf, PathBuf)> = folders
        .iter()
        .chain(&others)
        .filter_map(|folder| Some((folder, folder.canonicalize().ok()?)))
        .collect();
    let mut rules = Rules::default();
    policy.entries.retain(|rule| {
        let places = places(rule, cwd);
        let inside = |place: &PathBuf| folders.iter().any(|(_, real)| place.starts_with(real));
        if rule.access.can_write() && places.iter().any(inside) {
            return false;
        }
        rules.add(places, rule.access);
        true
    });
    for (folder, real) in folders {
        if let Some(link) = rules.loose(links(folder)) {
            let folder = real;
            return Err(LooseLink { link, folder });
        }
        if rules.write(&real) {
            push(policy, real, FileSystemAccessMode::Read);
        }
    }
    Ok(())
}

/// The rules of a policy as it weighs them itself, but by where they lead.
#[derive(Default)]
struct Rules(Vec<(PathBuf, FileSystemAccessMode)>);

impl Rules {
    fn add(&mut self, places: Vec<PathBuf>, access: FileSystemAccessMode) {
        self.0
            .extend(places.into_iter().map(|place| (place, access)));
    }

    /// Whether they let commands write at `path`, which leads through no link.
    fn write(&self, path: &Path) -> bool {
        let rules = self.0.iter().filter(|(place, _)| path.starts_with(place));
        let nearest = rules.max_by_key(|(place, access)| (place.components().count(), *access));
        nearest.is_some_and(|(_, access)| access.can_write())
    }

    /// The first of these links that commands could replace, which they do in its folder.
    fn loose(&self, links: Vec<PathBuf>) -> Option<PathBuf> {
        let mut links = links.into_iter();
        links.find(|link| link.parent().is_some_and(|folder| self.write(folder)))
    }

    /// What [`changed_by_commands`] says. `others` gives the other names of some paths.
    fn changed(
        &self,
        path: &Path,
        others: impl Fn(Vec<PathBuf>) -> Vec<PathBuf>,
    ) -> Option<PathBuf> {
        let every = |own: Vec<PathBuf>| [own.clone(), others(own)].concat();
        let link = self.loose(every(links(path)));
        let mut own = every(vec![real(path)]).into_iter();
        link.or_else(|| own.find(|own| self.write(own)))
    }
}

/// Where a command with `policy` could change what `path` leads to: at the file or folder itself, or
/// at a link on the way there, by any name that a mount gives them. A path that is not there yet
/// counts, since a command could make it.
pub fn changed_by_commands(
    policy: &FileSystemSandboxPolicy,
    cwd: &Path,
    path: &Path,
) -> Option<PathBuf> {
    let mut rules = Rules::default();
    for rule in &policy.entries {
        rules.add(places(rule, cwd), rule.access);
    }
    rules.changed(path, |own| other_names(own.into_iter()))
}

/// Keeps the sandbox on where a grant gives a command the whole disk. Without one, nothing would
/// be kept from it. The launch adds what that is, on the machine where the command runs.
pub(crate) fn narrow_grant(base: &FileSystemSandboxPolicy, granted: &mut FileSystemSandboxPolicy) {
    let keeps = !cfg!(windows) && !read_only_folders().is_empty();
    if !keeps || grants_root_write(&base.entries) || !grants_root_write(&granted.entries) {
        return;
    }
    // Every sandbox has a `/proc` of its own, so this takes nothing away.
    push(granted, "/proc".into(), FileSystemAccessMode::Read);
    // As `for_approved_command` has it. The sandbox would otherwise have to make the folders that
    // it protects at the top of the disk, which only root can.
    for name in PROTECTED_METADATA_PATH_NAMES {
        push(
            granted,
            Path::new("/").join(name),
            FileSystemAccessMode::Write,
        );
    }
}

/// Names what a command asks for by where it leads. That is then what the user is asked about, and
/// a link that changes later grants nothing else. Fails, with a word for the model, for what no
/// grant gives: a yes to it would be one to nothing.
pub fn settle_request(asked: &mut AdditionalPermissionProfile, cwd: &Path) -> Result<(), String> {
    let folders = read_only_folders();
    if cfg!(windows) || folders.is_empty() {
        return Ok(());
    }
    let private = private_paths();
    let rules = asked.file_system.iter_mut();
    let rules = rules.flat_map(|files| &mut files.entries);
    for rule in rules.filter(|rule| rule.access.can_read()) {
        let places = places(rule, cwd);
        if let Some(place) = places.iter().find(|place| is_private(place, &private)) {
            return Err(format!(
                "{} cannot be granted: it is among the keys, logins, approvals and earlier \
                 sessions that no command reads or writes",
                place.display()
            ));
        }
        let mut alone = FileSystemSandboxPolicy::restricted(vec![rule.clone()]);
        hold_read_only(&mut alone, cwd, folders).map_err(|link| {
            format!("this cannot be granted: {link}. Ask for the folder in it that you need")
        })?;
        if alone.entries.first() != Some(rule) {
            return Err(
                "write access there cannot be granted: commands may read the Skel home and never \
                 write it. Say what you would change, for the user to do it"
                    .to_string(),
            );
        }
        if let FileSystemPath::Path { path } = &mut rule.path
            && let [place] = places.as_slice()
            && let Ok(place) = AbsolutePathBuf::from_absolute_path(place)
        {
            *path = place.into();
        }
    }
    Ok(())
}

fn push(policy: &mut FileSystemSandboxPolicy, path: PathBuf, access: FileSystemAccessMode) {
    let Ok(path) = AbsolutePathBuf::from_absolute_path(path) else {
        return;
    };
    let rule = FileSystemSandboxEntry::new(FileSystemPath::from(path), access);
    if !policy.entries.contains(&rule) {
        policy.entries.push(rule);
    }
}

/// Where `rule` holds, with every link on the way followed. Nowhere for a pattern.
fn places(rule: &FileSystemSandboxEntry, cwd: &Path) -> Vec<PathBuf> {
    match &rule.path {
        FileSystemPath::Path { path } => {
            let path = path.to_abs_path().into_iter();
            path.map(|path| real(path.as_path())).collect()
        }
        FileSystemPath::Special {
            value: FileSystemSpecialPath::Root,
        } => cwd.ancestors().last().map(real).into_iter().collect(),
        _ => {
            // The one question for which the policy says where such a rule holds, whatever it allows.
            let mut alone = rule.clone();
            alone.access = FileSystemAccessMode::Write;
            let alone = FileSystemSandboxPolicy::restricted(vec![alone]);
            let named = alone.configured_writable_roots_with_cwd(cwd).into_iter();
            named.map(|path| real(path.as_path())).collect()
        }
    }
}

/// `path` with its links followed, as far as it is there.
fn real(path: &Path) -> PathBuf {
    let mut above = path.ancestors();
    let found = above.find_map(|above| {
        let below = path.strip_prefix(above).ok()?;
        Some(above.canonicalize().ok()?.join(below))
    });
    // Joining nothing leaves a separator at the end.
    let found = found.unwrap_or_else(|| path.to_path_buf());
    found.components().collect()
}

/// Where each link stands that `path` leads through, with the links before it followed.
fn links(path: &Path) -> Vec<PathBuf> {
    // As many as the system follows.
    const MOST: usize = 40;
    let mut found = vec![];
    let mut at = PathBuf::new();
    let mut ahead = vec![path.to_path_buf()];
    while let Some(next) = ahead.pop() {
        let mut parts = next.components();
        while let Some(part) = parts.next() {
            match part {
                Component::ParentDir => {
                    at.pop();
                }
                Component::CurDir => {}
                part => at.push(part),
            }
            if let Ok(target) = std::fs::read_link(&at) {
                found.push(at.clone());
                if found.len() == MOST {
                    return found;
                }
                at.pop();
                ahead.push(parts.as_path().to_path_buf());
                ahead.push(target);
                break;
            }
        }
    }
    found
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
