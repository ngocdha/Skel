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
static READ_ONLY: OnceLock<(Vec<PathBuf>, Source)> = OnceLock::new();
static OPEN: OnceLock<PathBuf> = OnceLock::new();

/// Name the files and folders this process keeps private. `source` is asked before every
/// sandboxed launch and guarded read, so it can list what exists now. The first call counts.
pub fn keep_private(source: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static) {
    let _ = SOURCE.set(Box::new(source));
}

/// What [`keep_private`] named, as it is now, by every name that a mount gives it. A file on macOS
/// has further ones, such as `/.vol` and its number. Whoever opens one asks where it is.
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

/// macOS shows what is on its disk for data twice: in its place, as `/Users`, and below this folder.
/// No link leads there. A path of either kind has the other as well.
#[cfg(target_os = "macos")]
const DATA: &str = "/System/Volumes/Data";

#[cfg(target_os = "macos")]
fn other_names(paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    let file = |path: &Path| {
        let own = path.symlink_metadata().ok()?;
        Some((own.dev(), own.ino()))
    };
    let other = |path: PathBuf| {
        let other = match path.strip_prefix(DATA) {
            Ok(rest) => Path::new("/").join(rest),
            Err(_) => Path::new(DATA).join(path.strip_prefix("/").ok()?),
        };
        (file(&path)? == file(&other)?).then_some(other)
    };
    paths.filter_map(other).collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn other_names(_paths: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    vec![]
}

/// Name the folders of this process that commands may read and never write. A link to one is
/// named as the user spells it. One that is not there yet counts from when it is. The first call
/// counts.
///
/// `links` is asked before every sandboxed launch for what is in them by a link, or has a second name
/// somewhere. What that leads to is kept too.
pub fn keep_read_only(
    folders: Vec<PathBuf>,
    links: impl Fn() -> Vec<PathBuf> + Send + Sync + 'static,
) {
    let _ = READ_ONLY.set((folders, Box::new(links)));
}

/// Let what this process starts write in `folder` all the same, which lies in one that
/// [`keep_read_only`] named. This is for a process that starts one program and made the folder for it
/// alone. The first call counts.
pub fn let_write(folder: PathBuf) {
    let _ = OPEN.set(folder);
}

/// The folders that [`keep_read_only`] named.
pub fn read_only_folders() -> &'static [PathBuf] {
    READ_ONLY.get().map_or(&[], |(folders, _)| folders)
}

/// All that [`keep_read_only`] named, as it is now. The folders come first.
fn read_only_paths() -> Vec<PathBuf> {
    let Some((folders, links)) = READ_ONLY.get() else {
        return vec![];
    };
    folders.iter().cloned().chain(links()).collect()
}

/// What a launch keeps from its command.
#[derive(Default)]
pub(crate) struct Kept {
    private: Vec<PathBuf>,
    read_only: Vec<PathBuf>,
    /// See [`let_write`].
    open: Option<PathBuf>,
}

impl Kept {
    /// What this process named, as it is now.
    pub(crate) fn now() -> Self {
        Self {
            private: private_paths(),
            read_only: read_only_paths(),
            open: OPEN.get().cloned(),
        }
    }

    /// Narrows `policy` for a launch, unless it gives commands the whole disk.
    pub(crate) fn hold(&self, policy: &mut FileSystemSandboxPolicy, cwd: &Path) -> io::Result<()> {
        // The Windows sandboxes have not been tried with these rules.
        if !cfg!(windows) && !policy.has_full_disk_write_access() {
            hold_read_only(policy, cwd, &self.read_only).map_err(io::Error::other)?;
        }
        deny_private(policy, cwd, &self.private);
        if let Some(open) = &self.open
            && !policy.has_full_disk_write_access()
        {
            push(policy, open.clone(), FileSystemAccessMode::Write);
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

/// Something that has to stay read-only, and that commands could change all the same. A sandbox holds
/// what is there, at the place where it is.
#[derive(Debug, PartialEq, Eq)]
pub struct Loose {
    /// The name that this program goes by.
    pub path: PathBuf,
    /// Where that leads.
    pub real: PathBuf,
    pub how: How,
}

#[derive(Debug, PartialEq, Eq)]
pub enum How {
    /// This link is on the way there, in a folder that commands write.
    Link(PathBuf),
    /// It is not there, and commands could make it.
    Missing,
    /// It has a second name, a hard link, and nothing says where that is.
    SecondName,
}

impl fmt::Display for Loose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (path, real) = (self.path.display(), self.real.display());
        match &self.how {
            How::Link(link) => {
                let on_the_way = *link != self.path;
                write!(f, "{path} leads to {real}")?;
                if on_the_way {
                    write!(f, " by the link {}", link.display())?;
                }
                let above = link.parent().unwrap_or(link).display();
                write!(
                    f,
                    ", and a command that may write in {above} could put another link in its place"
                )?;
                if on_the_way {
                    write!(f, ". Let it lead to {real} itself")?;
                }
                Ok(())
            }
            How::Missing => write!(
                f,
                "{path} leads to {real}, which is not there, and a command could make it. Make it, \
                 or remove the link"
            ),
            How::SecondName => write!(
                f,
                "{path} has a second name somewhere, a hard link, by which a command could change \
                 it. Give it a name of its own: `cp '{path}' '{path}.new' && mv '{path}.new' '{path}'`"
            ),
        }
    }
}

impl std::error::Error for Loose {}

/// Take from `policy` whatever lets commands write in one of `paths`, by any name of it.
///
/// A rule for a folder above one of them stays, and the path gets a narrower one beside it. A rule
/// that leads to the path itself, or into it, goes. One that is not there has nothing to keep.
///
/// Fails for one that commands could change all the same, as whoever starts this program next would
/// go by that. A sandbox holds a file or a folder, and no link to it.
pub fn hold_read_only(
    policy: &mut FileSystemSandboxPolicy,
    cwd: &Path,
    paths: &[PathBuf],
) -> Result<(), Loose> {
    if !policy.entries.iter().any(|rule| rule.access.can_write()) {
        return Ok(());
    }
    // By their other names too, and those of a link on the way.
    let real = paths.iter().filter_map(|own| own.canonicalize().ok());
    #[cfg_attr(not(target_os = "linux"), expect(unused_mut))]
    let mut others = other_names(real.chain(paths.iter().flat_map(|own| links(own).0)));
    // WSLg makes a second mount of the whole disk at /mnt/wslg/distro. The Linux sandbox covers it, and
    // takes no rule for a part of it, only when it is a second root, the same folder as /. Elsewhere a
    // mount of the home's parent could sit there, and a grant for /mnt would reach the home, so a name
    // of it there is kept.
    #[cfg(target_os = "linux")]
    if wslg_distro_is_a_second_root() {
        others.retain(|own| !own.starts_with("/mnt/wslg/distro"));
    }
    let paths: Vec<_> = paths
        .iter()
        .chain(&others)
        .map(|path| {
            let (links, end) = links(path);
            let real = real_path(&end);
            let there = real.metadata().ok();
            (path, links, real, there)
        })
        .collect();
    let mut rules = Rules::default();
    policy.entries.retain(|rule| {
        let places = places(rule, cwd);
        let inside = |place: &PathBuf| {
            let mut kept = paths.iter().filter(|(.., there)| there.is_some());
            kept.any(|(_, _, real, _)| place.starts_with(real))
        };
        if rule.access.can_write() && places.iter().any(inside) {
            return false;
        }
        rules.add(places, rule.access);
        true
    });
    for (path, links, real, there) in paths {
        let how = if let Some(link) = links.iter().find(|link| rules.replace(link)) {
            Some(How::Link(link.clone()))
        } else if there.is_none() && !links.is_empty() && rules.replace(&real) {
            Some(How::Missing)
        } else if there.as_ref().is_some_and(has_second_name) {
            Some(How::SecondName)
        } else {
            None
        };
        if let Some(how) = how {
            let path = path.clone();
            return Err(Loose { path, real, how });
        }
        if there.is_some() && rules.write(&real) {
            push(policy, real.clone(), FileSystemAccessMode::Read);
            // The next one is weighed with what is held by now.
            rules.add(vec![real], FileSystemAccessMode::Read);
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

    /// Whether commands could put another thing at `path`, itself or with a folder that it is in. A
    /// sandbox keeps in place what they cannot write, and so all that is above.
    fn replace(&self, path: &Path) -> bool {
        let way = path.ancestors().zip(path.ancestors().skip(1));
        let mut open = way.take_while(|(_, above)| self.write(above));
        open.any(|(own, above)| can_replace(above, own))
    }

    /// What [`changed_by_commands`] says. `others` gives the other names of some paths.
    fn changed(
        &self,
        path: &Path,
        others: impl Fn(Vec<PathBuf>) -> Vec<PathBuf>,
    ) -> Option<PathBuf> {
        let every = |own: Vec<PathBuf>| [own.clone(), others(own)].concat();
        let (links, end) = links(path);
        let mut links = every(links).into_iter();
        // Only the rules count here, and not whether the system would let this user do it.
        let link = links.find(|link| link.parent().is_some_and(|folder| self.write(folder)));
        let mut own = every(vec![real_path(&end)]).into_iter();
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

/// Whether the system lets this user put something else at `path`, which `above` is around. The rules of
/// a sandbox can give more than the user has, such as the folders of a package manager.
#[cfg_attr(not(target_os = "linux"), expect(unused_variables))]
fn can_replace(above: &Path, path: &Path) -> bool {
    #[cfg(target_os = "linux")]
    return crate::bwrap::current_user_can_replace_child(above, path);
    #[cfg(not(target_os = "linux"))]
    return true;
}

/// Whether the Linux sandbox hides WSLg's second mount of the disk at `/mnt/wslg/distro`. It does, and
/// this crate takes no rule for a name of the home there, only when the folder is a second root.
#[cfg(target_os = "linux")]
fn wslg_distro_is_a_second_root() -> bool {
    second_root(Path::new("/mnt/wslg/distro"), Path::new("/"))
}

/// Whether `distro` is the same folder as `root`, device and inode, as WSLg's second mount of the disk
/// is. Mirrors `wslg::is_duplicate_root` in `codex-linux-sandbox`, which this crate cannot reach. One
/// that cannot be looked at is not taken to be a second root, so its name is kept.
#[cfg(target_os = "linux")]
fn second_root(distro: &Path, root: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(distro), std::fs::metadata(root)) {
        (Ok(distro), Ok(root)) => {
            distro.is_dir() && (distro.dev(), distro.ino()) == (root.dev(), root.ino())
        }
        _ => false,
    }
}

/// Whether the file is somewhere else too, and this user could change it there. The files of a package
/// manager can have many names, and are not the user's.
pub fn has_second_name(own: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        own.is_file() && own.nlink() > 1 && own.uid() == unsafe { libc::geteuid() }
    }
    #[cfg(not(unix))]
    false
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
    if cfg!(windows) || read_only_folders().is_empty() {
        return Ok(());
    }
    let (private, read_only) = (private_paths(), read_only_paths());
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
        hold_read_only(&mut alone, cwd, &read_only).map_err(|loose| {
            format!("this cannot be granted: {loose}. Ask for the folder in it that you need")
        })?;
        if alone.entries.first() != Some(rule) {
            return Err(
                "write access there cannot be granted: commands may read the Skel home, and what \
                 its links lead to, and never write it. Say what you would change, for the user to \
                 do it"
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
            path.map(|path| real_path(path.as_path())).collect()
        }
        FileSystemPath::Special {
            value: FileSystemSpecialPath::Root,
        } => cwd.ancestors().last().map(real_path).into_iter().collect(),
        _ => {
            // The one question for which the policy says where such a rule holds, whatever it allows.
            let mut alone = rule.clone();
            alone.access = FileSystemAccessMode::Write;
            let alone = FileSystemSandboxPolicy::restricted(vec![alone]);
            let named = alone.configured_writable_roots_with_cwd(cwd).into_iter();
            named.map(|path| real_path(path.as_path())).collect()
        }
    }
}

/// `path` with its links followed, as far as it is there.
fn real_path(path: &Path) -> PathBuf {
    let mut above = path.ancestors();
    let found = above.find_map(|above| {
        let below = path.strip_prefix(above).ok()?;
        Some(above.canonicalize().ok()?.join(below))
    });
    // Joining nothing leaves a separator at the end.
    let found = found.unwrap_or_else(|| path.to_path_buf());
    found.components().collect()
}

/// Where each link stands that `path` leads through, with the links before it followed, and where it ends.
/// Nothing needs to be there.
fn links(path: &Path) -> (Vec<PathBuf>, PathBuf) {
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
                    return (found, at);
                }
                at.pop();
                ahead.push(parts.as_path().to_path_buf());
                ahead.push(target);
                break;
            }
        }
    }
    (found, at)
}

#[cfg(test)]
#[path = "private_tests.rs"]
mod tests;
