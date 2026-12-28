//! Skel only: the other names that a file has where its file system is mounted more than once, as with
//! `mount --bind` or the top of a Btrfs. No link leads there, so whoever goes by paths misses them.
//!
//! An overlay, and a file system that a program or a server offers, can show the same files as files of
//! their own. The table of mounts does not tell, so those are not found.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::path::PathBuf;

struct Mount {
    /// The file system. Each mount of one names it the same.
    device: Vec<u8>,
    /// The part of it that is mounted.
    root: PathBuf,
    /// Where that is.
    at: PathBuf,
}

/// The mounts that this process sees.
pub(crate) struct Mounts(Vec<Mount>);

impl Mounts {
    pub(crate) fn now() -> Self {
        Self::of(&std::fs::read("/proc/self/mountinfo").unwrap_or_default())
    }

    pub(crate) fn of(table: &[u8]) -> Self {
        let mount = |line: &[u8]| {
            let mut fields = line.split(|byte| *byte == b' ').skip(2);
            Some(Mount {
                device: fields.next()?.to_vec(),
                root: decoded(fields.next()?),
                at: decoded(fields.next()?),
            })
        };
        let lines = table.split(|byte| *byte == b'\n');
        Self(lines.filter_map(mount).collect())
    }

    /// The other names of `path`, which has no link in it, and of what is mounted below it. A name
    /// counts only if it leads to the same file now: another mount can stand in its way. One that is
    /// not there yet has the names that it would have.
    pub(crate) fn others(&self, path: &Path) -> Vec<PathBuf> {
        let mut names = vec![];
        let below = self.0.iter().map(|mount| mount.at.as_path());
        let below = below.filter(|at| *at != path && at.starts_with(path));
        for file in std::iter::once(path).chain(below) {
            for own in &self.0 {
                let Ok(rest) = file.strip_prefix(&own.at) else {
                    continue;
                };
                let place = joined(&own.root, rest);
                for other in self.0.iter().filter(|other| other.device == own.device) {
                    // It lies in what is mounted there, or a part of it is what is mounted there.
                    let (name, of) = if let Ok(rest) = place.strip_prefix(&other.root) {
                        (joined(&other.at, rest), file.to_path_buf())
                    } else if let Ok(rest) = other.root.strip_prefix(&place) {
                        (other.at.clone(), joined(file, rest))
                    } else {
                        continue;
                    };
                    if !name.starts_with(path) && !names.contains(&name) && is_same(&name, &of) {
                        names.push(name);
                    }
                }
            }
        }
        names
    }
}

/// Two names of what is not there are the same if their folders are: they end in the same way.
fn is_same(one: &Path, other: &Path) -> bool {
    let file = |path: &Path| {
        let own = path.symlink_metadata().ok()?;
        Some((own.dev(), own.ino()))
    };
    match (file(one), file(other), one.parent(), other.parent()) {
        (None, None, Some(one), Some(other)) => is_same(one, other),
        (one, other, ..) => one.is_some() && one == other,
    }
}

/// Joining nothing would leave a separator at the end, which a file cannot have.
fn joined(path: &Path, rest: &Path) -> PathBuf {
    path.join(rest).components().collect()
}

/// A path as the table has it: a blank or a backslash is a backslash and three digits of base 8.
fn decoded(text: &[u8]) -> PathBuf {
    let mut out = vec![];
    let mut rest = text;
    while let Some((byte, after)) = rest.split_first() {
        let digits = after.get(..3).filter(|_| *byte == b'\\');
        let digits = digits.and_then(|digits| std::str::from_utf8(digits).ok());
        let sign = digits.and_then(|digits| u8::from_str_radix(digits, 8).ok());
        out.push(sign.unwrap_or(*byte));
        rest = &after[if sign.is_some() { 3 } else { 0 }..];
    }
    PathBuf::from(OsString::from_vec(out))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use pretty_assertions::assert_eq;

    use super::*;

    /// A link to a folder stands in for a second mount of it: what is below it are the same files.
    #[test]
    fn a_second_mount_gives_a_file_another_name() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let (top, home) = (root.join("one"), root.join("one/u/.skel"));
        fs::create_dir_all(home.join("sessions"))?;
        fs::write(home.join(".env"), "KEY=1")?;
        symlink(&top, root.join("the top"))?;
        symlink(&home, root.join("part"))?;
        // Something else stands in the way of these.
        fs::create_dir_all(root.join("covered/u/.skel"))?;

        let at = |name: &str| root.join(name).to_string_lossy().replace(' ', "\\040");
        let mount = |id: u32, device: &str, part: &str, at: &str| {
            format!("{id} 1 {device} {part} {at} rw,noatime shared:1 - btrfs /dev/x rw\n")
        };
        let table = [
            mount(20, "0:9", "/", "/"),
            mount(21, "0:37", "/@home", &at("one")),
            mount(22, "0:37", "/", &at("covered")),
            mount(23, "0:37", "/@home", &at("the top")),
            mount(24, "0:37", "/@home/u/.skel/sessions", &at("part/sessions")),
            mount(25, "0:38", "/@home", &at("covered")),
            mount(26, "0:4", "mnt:[4026531841]", "/run/x"),
            "cut".to_string(),
        ];
        let mounts = Mounts::of(table.concat().as_bytes());
        assert_eq!(
            mounts.others(&home),
            [root.join("the top/u/.skel"), root.join("part/sessions")]
        );
        assert_eq!(
            mounts.others(&home.join(".env")),
            [root.join("the top/u/.skel/.env")]
        );
        // One that is not there yet would have them too.
        assert_eq!(
            mounts.others(&home.join("new/tool")),
            [root.join("the top/u/.skel/new/tool")]
        );
        // The same from the other side, where one of them is the home.
        assert_eq!(
            mounts.others(&root.join("the top/u/.skel")),
            [home, root.join("part/sessions")]
        );
        assert_eq!(mounts.others(Path::new("/etc")), Vec::<PathBuf>::new());
        Ok(())
    }

    #[test]
    fn what_is_mounted_in_a_folder_is_a_part_of_it() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let (home, data) = (root.join("home"), root.join("data"));
        fs::create_dir_all(data.join("own/skill"))?;
        fs::create_dir_all(&home)?;
        symlink(data.join("own"), home.join("extensions"))?;
        let table = format!(
            "20 1 0:9 / / rw - ext4 /dev/x rw\n\
             21 20 0:5 / {} rw - ext4 /dev/y rw\n\
             22 20 0:5 /own/skill {}/extensions/skill rw - ext4 /dev/y rw\n",
            data.display(),
            home.display()
        );
        let mounts = Mounts::of(table.as_bytes());
        assert_eq!(mounts.others(&home), [data.join("own/skill")]);
        Ok(())
    }

    #[test]
    fn a_path_reads_as_it_is() {
        assert_eq!(decoded(b"/a\\040b\\134\\011"), Path::new("/a b\\\t"));
        assert_eq!(decoded(b"/a\\9\\04"), Path::new("/a\\9\\04"));
    }
}
