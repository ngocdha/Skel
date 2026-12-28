//! An extension as bytes in memory: read once from its folder, and written as one row of bytes that
//! its digest is of and that the approved copy holds. Reading that row back gives the same extension.
//!
//! After `codex-rs/hooks/src/engine/plugin_fingerprint.rs`, but no file is left out here, and what
//! cannot be told apart by a person or cannot be copied as it is refuses the whole extension.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fs::File as Open;
use std::io::Read as _;
use std::path::Path;

use anyhow::Context;
use anyhow::ensure;
use codex_config::TomlValue;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest as _;
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization as _;

/// Begins the row of bytes. A change to what they mean needs another one, and then every
/// extension asks again.
const TAG: &[u8] = b"skel-extension-v1\0";
/// The file in an extension's folder that says what it is and what it may do.
const ABOUT: &str = "extension.toml";
/// Files and folders of one extension.
const MOST_ENTRIES: usize = 2_000;
const MOST_FILE: u64 = 8 * 1024 * 1024;
const MOST_BYTES: u64 = 32 * 1024 * 1024;
const LONGEST_PATH: usize = 1024;
/// So many rights a person still reads before they answer.
const MOST_RIGHTS: usize = 20;
/// The characters of a right's value or of a description.
const LONGEST: usize = 200;

/// What an extension is. The word is the name of its folder too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Panel,
    Skill,
    Mcp,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Panel, Self::Skill, Self::Mcp];

    pub fn word(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Skill => "skill",
            Self::Mcp => "mcp",
        }
    }

    pub fn of(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.word() == word)
    }
}

/// What an extension may do beyond what its kind does. One that Skel does not know is refused, as
/// nobody could say what a yes to it allows.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// See what the session used, and its limits.
    Session,
    /// Run this program outside the sandbox.
    Run(String),
    /// Connect to this host.
    Network(String),
    /// Get the value of this environment variable.
    Variable(String),
}

impl Right {
    /// Reads `session` or `run PROGRAM`, as `extension.toml` has it.
    fn parse(text: &str) -> anyhow::Result<Self> {
        let (name, value) = text.split_once(' ').unwrap_or((text, ""));
        Self::of(name, value).with_context(|| {
            format!(
                "{ABOUT}: {text:?} is no right this Skel knows. There are \"session\", \
                 \"run PROGRAM\", \"network HOST\" and \"variable NAME\""
            )
        })
    }

    fn of(name: &str, value: &str) -> Option<Self> {
        let fits = !value.is_empty()
            && value.trim() == value
            && value.chars().count() <= LONGEST
            && !value.chars().any(misleads);
        match name {
            "session" if value.is_empty() => Some(Self::Session),
            "run" if fits => Some(Self::Run(value.into())),
            "network" if fits => Some(Self::Network(value.into())),
            "variable" if fits => Some(Self::Variable(value.into())),
            _ => None,
        }
    }

    fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::Session => ("session", ""),
            Self::Run(value) => ("run", value),
            Self::Network(value) => ("network", value),
            Self::Variable(value) => ("variable", value),
        }
    }
}

/// A file of an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// Its permission bits, 0 where the system has none.
    pub mode: u32,
    pub bytes: Vec<u8>,
}

/// An extension whole, in memory. That there is one says nothing of whether it was approved: only
/// [`Approved`](super::Approved) does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    kind: Kind,
    name: String,
    rights: BTreeSet<Right>,
    /// By their paths, with `/` between the names.
    files: BTreeMap<String, File>,
}

/// What `extension.toml` says.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct About {
    description: String,
    may: Vec<String>,
}

impl About {
    fn of(files: &BTreeMap<String, File>) -> anyhow::Result<Self> {
        let Some(file) = files.get(ABOUT) else {
            return Ok(Self::default());
        };
        let text =
            std::str::from_utf8(&file.bytes).with_context(|| format!("{ABOUT}: not UTF-8"))?;
        let table: TomlValue = text
            .parse()
            .map(TomlValue::Table)
            .with_context(|| ABOUT.to_string())?;
        let about: Self = table.try_into().with_context(|| ABOUT.to_string())?;
        ensure!(
            about.description.chars().count() <= LONGEST
                && !about.description.chars().any(misleads),
            "{ABOUT}: the description has to be one line of at most {LONGEST} characters that show"
        );
        ensure!(
            about.may.len() <= MOST_RIGHTS,
            "{ABOUT}: more than {MOST_RIGHTS} rights"
        );
        Ok(about)
    }
}

/// Whether a person could not see `c`, or take it for another one.
fn misleads(c: char) -> bool {
    skel_events::unprintable(c)
        || (c.is_whitespace() && c != ' ')
        // Joiners and the choice of how an emoji is drawn, which `printable` lets through.
        || matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

/// Whether `name` can name an extension. It is part of the name of its record.
pub(super) fn is_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    (1..=64).contains(&name.len()) && name.chars().all(plain) && !name.starts_with(['-', '_'])
}

/// Whether `name` can be that of a file or folder in an extension.
fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.trim() == name
        && !name.contains(['/', '\\'])
        && !name.chars().any(misleads)
}

/// `path` as a disk that ignores case, and how an accent is written, has it.
fn folded(path: &str) -> String {
    let lower: String = path.nfkc().flat_map(char::to_lowercase).collect();
    lower.nfkc().collect()
}

impl Extension {
    /// Reads all of `folder`, once.
    pub(super) fn read(kind: Kind, name: &str, folder: &Path) -> anyhow::Result<Self> {
        ensure!(
            is_name(name),
            "its name has to be 1 to 64 of a-z, 0-9, - and _, and begin with a letter or a digit"
        );
        let own = folder.symlink_metadata()?;
        ensure!(!own.is_symlink(), "its folder is a link");
        ensure!(own.is_dir(), "not a folder");
        let mut files = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut left = MOST_BYTES;
        let mut pending = vec![(folder.to_path_buf(), String::new())];
        while let Some((folder, at)) = pending.pop() {
            let shown = if at.is_empty() { "its folder" } else { &at };
            let entries = std::fs::read_dir(&folder).with_context(|| shown.to_string())?;
            for entry in entries {
                let entry = entry.with_context(|| shown.to_string())?;
                let name = entry.file_name();
                let name = name.to_str().with_context(|| {
                    format!(
                        "{}: the name is not UTF-8",
                        at.clone() + &name.to_string_lossy()
                    )
                })?;
                let path = format!("{at}{name}");
                ensure!(
                    is_plain(name),
                    "{path}: the name has characters that do not show or that mislead"
                );
                ensure!(
                    path.len() <= LONGEST_PATH,
                    "a path longer than {LONGEST_PATH} bytes"
                );
                ensure!(
                    seen.insert(folded(&path)),
                    "{path}: another name there differs from it only in case or accents"
                );
                ensure!(
                    seen.len() <= MOST_ENTRIES,
                    "more than {MOST_ENTRIES} files and folders"
                );
                let kind = entry.file_type().with_context(|| path.clone())?;
                if kind.is_dir() {
                    pending.push((entry.path(), path + "/"));
                    continue;
                }
                let file = read_file(&entry.path(), left).with_context(|| path.clone())?;
                left -= file.bytes.len() as u64;
                files.insert(path, file);
            }
        }
        ensure!(!files.is_empty(), "there is no file in it");
        let about = About::of(&files)?;
        let rights = about.may.iter().map(|text| Right::parse(text));
        Ok(Self {
            kind,
            name: name.to_string(),
            rights: rights.collect::<anyhow::Result<_>>()?,
            files,
        })
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn rights(&self) -> &BTreeSet<Right> {
        &self.rights
    }

    pub fn files(&self) -> &BTreeMap<String, File> {
        &self.files
    }

    /// What it says of itself, which nobody checked.
    pub fn description(&self) -> String {
        About::of(&self.files).unwrap_or_default().description
    }

    /// Names all of it: the kind, the name, the rights, and each file's path, mode and bytes.
    pub fn digest(&self) -> String {
        digest(&self.encode())
    }

    /// All of it in one row. Each field has its length before it, so that nothing can move from one
    /// to the next, and there is one row only for each extension.
    pub(super) fn encode(&self) -> Vec<u8> {
        let mut out = TAG.to_vec();
        put(&mut out, self.kind.word().as_bytes());
        put(&mut out, self.name.as_bytes());
        count(&mut out, self.rights.len());
        for (name, value) in self.rights.iter().map(Right::parts) {
            put(&mut out, name.as_bytes());
            put(&mut out, value.as_bytes());
        }
        count(&mut out, self.files.len());
        for (path, file) in &self.files {
            put(&mut out, path.as_bytes());
            put(&mut out, &file.mode.to_le_bytes());
            put(&mut out, &file.bytes);
        }
        out
    }

    /// The extension that [`encode`](Self::encode) wrote. `None` for anything it would not have.
    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(TAG)?;
        let kind = Kind::of(text(&mut rest)?)?;
        let name = text(&mut rest)?.to_string();
        let mut rights = BTreeSet::new();
        for _ in 0..number(&mut rest)? {
            rights.insert(Right::of(text(&mut rest)?, text(&mut rest)?)?);
        }
        let mut files = BTreeMap::new();
        for _ in 0..number(&mut rest)? {
            let path = text(&mut rest)?.to_string();
            let mode = u32::from_le_bytes(take(&mut rest)?.try_into().ok()?);
            let bytes = take(&mut rest)?.to_vec();
            if !path.split('/').all(is_plain) {
                return None;
            }
            files.insert(path, File { mode, bytes });
        }
        let own = Self {
            kind,
            name,
            rights,
            files,
        };
        // Two of the same, another order or something after the end.
        (is_name(&own.name) && own.encode() == bytes).then_some(own)
    }
}

/// The bytes that the copy of the largest extension can have.
pub(super) const MOST_COPY: u64 = MOST_BYTES + 8 * 1024 * 1024;

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn count(out: &mut Vec<u8>, count: usize) {
    out.extend((count as u64).to_le_bytes());
}

fn put(out: &mut Vec<u8>, field: &[u8]) {
    count(out, field.len());
    out.extend(field);
}

fn number(rest: &mut &[u8]) -> Option<usize> {
    let (number, after) = rest.split_first_chunk()?;
    *rest = after;
    usize::try_from(u64::from_le_bytes(*number)).ok()
}

fn take<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (field, after) = number(rest).and_then(|length| rest.split_at_checked(length))?;
    *rest = after;
    Some(field)
}

fn text<'a>(rest: &mut &'a [u8]) -> Option<&'a str> {
    std::str::from_utf8(take(rest)?).ok()
}

/// Opens `path` to read it, unless a link stands there. It does not wait for a pipe's other end.
pub(super) fn open(path: &Path) -> std::io::Result<Open> {
    let mut own = std::fs::OpenOptions::new();
    own.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut own, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    own.open(path)
}

/// Reads the file at `path`, which may add `left` bytes to its extension.
fn read_file(path: &Path, left: u64) -> anyhow::Result<File> {
    let own = path.symlink_metadata()?;
    ensure!(
        !own.is_symlink(),
        "a link, which can lead out of the folder. Put the file itself there"
    );
    ensure!(own.is_file(), "neither a file nor a folder");
    // From here on it is the open file that counts, whatever the name leads to by now.
    let file = open(path)?;
    let own = file.metadata()?;
    ensure!(own.is_file(), "neither a file nor a folder");
    let mode = mode(&own)?;
    let most = MOST_FILE.min(left);
    let mut bytes = vec![];
    file.take(most + 1).read_to_end(&mut bytes)?;
    let size = bytes.len() as u64;
    ensure!(size <= MOST_FILE, "larger than {} MB", MOST_FILE >> 20);
    ensure!(
        size <= left,
        "with it the extension is larger than {} MB",
        MOST_BYTES >> 20
    );
    Ok(File { mode, bytes })
}

#[cfg(unix)]
fn mode(own: &std::fs::Metadata) -> anyhow::Result<u32> {
    use std::os::unix::fs::MetadataExt as _;
    // By its other name it is a file of something else, such as a key.
    ensure!(
        own.nlink() == 1,
        "a hard link: the file has another name elsewhere. Put a copy there"
    );
    let mode = own.mode() & 0o7777;
    ensure!(
        mode & 0o7000 == 0,
        "its mode {mode:o} has a set-user, set-group or sticky bit"
    );
    Ok(mode)
}

#[cfg(not(unix))]
fn mode(_own: &std::fs::Metadata) -> anyhow::Result<u32> {
    Ok(0)
}
