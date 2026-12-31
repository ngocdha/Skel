//! An extension as bytes in memory: read once from its folder, and written as one row of bytes that
//! its digest is of and that the approved copy holds. Reading that row back gives the same extension.
//!
//! After `codex-rs/hooks/src/engine/plugin_fingerprint.rs`, but no file is left out here, and what
//! cannot be told apart by a person or cannot be copied as it is refuses the whole extension.
//!
//! Only `approvals` reads one, from a folder or from a copy. Whoever loads an extension gets an
//! [`Approved`](super::Approved).

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File as Open;
use std::io::Read as _;
use std::path::Path;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use codex_config::TomlValue;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest as _;
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization as _;

use super::question;
use crate::extensions::named;
use crate::extensions::named::Elsewhere;
use crate::extensions::named::Files;

/// Begins the row of bytes. What a [`Kind`] and a [`Right`] allow is in Skel and not in the bytes,
/// so a change to that needs another number here, as a change to the bytes themselves does. Then
/// every extension of the kind asks again. A test holds the words to these numbers.
pub(super) const TAG: &[u8] = b"skel-extension-v1\0";
/// The same for a server, whose sandbox and whose files elsewhere came later.
pub(super) const TAG_SERVER: &[u8] = b"skel-extension-v2\0";
/// The file in an extension's folder that says what it is and what it may do.
pub(super) const ABOUT: &str = "extension.toml";
/// What a panel runs.
const SCRIPT: &str = "panel.js";
/// Files and folders of one extension.
const MOST_ENTRIES: usize = 2_000;
const MOST_FILE: u64 = 8 * 1024 * 1024;
const MOST_BYTES: u64 = 32 * 1024 * 1024;
const LONGEST_PATH: usize = 1024;
/// So many rights a person still reads before they answer. Most are the tools of a server.
const MOST_RIGHTS: usize = 40;
/// The characters of a right's value or of a description.
const LONGEST: usize = 200;
/// Those of a tool's name, as MCP has it.
const LONGEST_TOOL: usize = 128;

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

/// What an extension may do beyond what its kind does. There is one only where something enforces
/// it, and [`Right::offered`] says for which kind. What a person reads of each is in `question.rs`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// For a panel: the tokens, requests and money that the session of its window used, and its
    /// ceilings. Nothing that was said in it, no name of a file or a model, and nothing of other
    /// sessions.
    Session,
    /// For an MCP server: Skel starts this program with these arguments, through no shell. The
    /// program is an absolute path, or `./FILE` for one of the extension's own, and it starts in the
    /// folder of the approved copy, so that no word of it is looked up in `PATH` or in a project.
    /// Whoever starts it refuses a program or a script that commands of the session could write.
    ///
    /// The sandbox holds it as it holds a command of the session, and keeps the network from it.
    Run(Vec<String>),
    /// For an MCP server: its sandbox has the network, all of it.
    Network,
    /// For an MCP server: it reaches this host, or all below it as in `*.example.com`. It has no other
    /// way out than a proxy of Skel's, which lets it to these alone.
    Site(String),
    /// For an MCP server: its program has no sandbox. From there on nothing holds it back, so no
    /// other right says anything about it any more.
    Unsandboxed,
    /// For an MCP server: its program gets the value of this environment variable. Without it the
    /// program gets the plain ones alone that any program needs, such as `HOME` and `PATH`. That is
    /// no word on what it finds by itself, as in a file.
    Variable(String),
    /// For an MCP server: the model is offered this tool of it, by the name that the server gives
    /// it. It has no other for the model, whatever it lists.
    Tool(String),
}

/// Programs that only start another one, which most of them look up in `PATH`.
const STARTERS: [&str; 16] = [
    "busybox", "chrt", "doas", "env", "ionice", "nice", "nohup", "setsid", "stdbuf", "sudo",
    "taskset", "time", "timeout", "toybox", "unshare", "xargs",
];

impl Right {
    /// How the rights of `kind` are written in `extension.toml`.
    fn offered(kind: Kind) -> &'static [&'static str] {
        match kind {
            Kind::Panel => &["session"],
            // What it says to the model is all that it is.
            Kind::Skill => &[],
            Kind::Mcp => &[
                "run PROGRAM",
                "network",
                "network HOST",
                "unsandboxed",
                "variable NAME",
                "tool NAME",
            ],
        }
    }

    /// Reads a right as `extension.toml` has it, for an extension of `kind` with these files.
    fn parse(text: &str, kind: Kind, files: &BTreeMap<String, File>) -> anyhow::Result<Self> {
        let (name, value) = text.split_once(' ').unwrap_or((text, ""));
        let offered = Self::offered(kind);
        let known = offered
            .iter()
            .any(|own| own.split(' ').next() == Some(name));
        ensure!(
            known,
            "{ABOUT}: {text:?} is not a permission for {}s. {}",
            kind.called(),
            match offered {
                [] => "They cannot ask for any".to_string(),
                offered => format!("They can ask for {}", offered.join(", ")),
            }
        );
        // One of the extension's own can be called like these.
        let program = value.split(' ').next().filter(|own| own.starts_with('/'));
        let program = program.and_then(|own| own.rsplit('/').next());
        if let Some(program) = program.filter(|own| name == "run" && STARTERS.contains(own)) {
            bail!(
                "{ABOUT}: {text:?}: {program} starts another program, and Skel cannot check which one. \
                 Name that program instead, by its whole path"
            );
        }
        let own = Self::of(name, value).with_context(|| match name {
            "run" => format!(
                "{ABOUT}: {text:?} is not a valid run line. Write the whole path of the program, or \
                 ./FILE for a file of the extension, and then its arguments, with one space between \
                 them. No shell reads the line, so quotes and backslashes are not allowed. Neither \
                 are two dots in a row, characters other than ASCII, or more than {LONGEST} characters"
            ),
            "variable" => format!(
                "{ABOUT}: {text:?} is not allowed. The name of a variable can only have A-Z, a-z, 0-9 \
                 and _, and cannot start with a digit. No extension can have the API key of a model"
            ),
            "tool" => format!(
                "{ABOUT}: {text:?} is not the name of a tool. Write it as the server does, with at \
                 most {LONGEST_TOOL} characters from A-Z, a-z, 0-9, _, -, . and /"
            ),
            "network" => format!(
                "{ABOUT}: {text:?} is not a host name. Write one host, such as api.example.com, or \
                 *.example.com for all of its subdomains"
            ),
            _ => format!("{ABOUT}: {text:?} has extra words. Write only {name:?}"),
        })?;
        if let Self::Run(words) = &own {
            named::script(words).with_context(|| format!("{ABOUT}: {text:?}"))?;
            for own in words.iter().filter_map(|word| word.strip_prefix("./")) {
                let there = files.keys().any(|path| is_in(path, own));
                ensure!(there, "{ABOUT}: {text:?}: the extension has no file {own}");
            }
            let program = words[0].strip_prefix("./").map(|own| files.get(own));
            ensure!(
                program.is_none_or(|own| own.is_some_and(File::runs)),
                "{ABOUT}: {text:?}: {} is not an executable file. Make it one with chmod u+x",
                words[0]
            );
        }
        Ok(own)
    }

    /// The right that [`Self::parts`] took apart. Each is written in one way only, and no two of
    /// them look alike.
    fn of(name: &str, value: &str) -> Option<Self> {
        match name {
            "session" if value.is_empty() => Some(Self::Session),
            "network" if value.is_empty() => Some(Self::Network),
            "network" => {
                let own = [value.to_owned()];
                // Written in one way only.
                let fits = value.len() <= LONGEST
                    && crate::network::checked(&own).is_ok_and(|checked| checked == own);
                fits.then(|| Self::Site(value.into()))
            }
            "unsandboxed" if value.is_empty() => Some(Self::Unsandboxed),
            "run" => {
                let words: Vec<String> = value.split(' ').map(str::to_string).collect();
                // Quotes would mean nothing, and a person sees the words between two of them.
                let quote = |c: char| matches!(c, '"' | '\'' | '`' | '\\');
                let plain = |word: &String| {
                    !word.is_empty()
                        && word.chars().all(|c| c.is_ascii_graphic() && !quote(c))
                        // It starts in the approved copy, and nothing leads from there to elsewhere.
                        && !word.contains("..")
                };
                let (from, way) = words[0].split_once('/')?;
                let fits = value.len() <= LONGEST
                    && words.iter().all(plain)
                    && matches!(from, "" | ".")
                    && !way.split('/').any(|step| matches!(step, "" | "."));
                fits.then_some(Self::Run(words))
            }
            "variable" => {
                let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
                let fits = (1..=LONGEST).contains(&value.len())
                    && value.chars().all(plain)
                    && !value.starts_with(|c: char| c.is_ascii_digit())
                    // Nothing that Skel runs gets one of these.
                    && !crate::config::CREDENTIALS
                        .iter()
                        .any(|key| key.eq_ignore_ascii_case(value));
                fits.then(|| Self::Variable(value.into()))
            }
            "tool" => {
                let plain =
                    |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/');
                let fits = (1..=LONGEST_TOOL).contains(&value.len()) && value.chars().all(plain);
                fits.then(|| Self::Tool(value.into()))
            }
            _ => None,
        }
    }

    fn parts(&self) -> (&'static str, String) {
        match self {
            Self::Session => ("session", String::new()),
            Self::Run(words) => ("run", words.join(" ")),
            Self::Network => ("network", String::new()),
            Self::Site(value) => ("network", value.clone()),
            Self::Unsandboxed => ("unsandboxed", String::new()),
            Self::Variable(value) => ("variable", value.clone()),
            Self::Tool(value) => ("tool", value.clone()),
        }
    }
}

/// A file of an extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct File {
    /// Its permission bits, 0 where the system has none.
    pub(super) mode: u32,
    pub(super) bytes: Vec<u8>,
}

impl File {
    /// Whether the file at `path` is this one, bit for bit.
    pub(super) fn is_at(&self, path: &Path) -> bool {
        read_file(path, MOST_FILE).is_ok_and(|own| own == *self)
    }

    /// Whether one of the bits is set that make it a program.
    pub(super) fn runs(&self) -> bool {
        self.mode & 0o111 != 0
    }
}

/// An extension whole, in memory. That there is one says nothing of whether it was approved: only
/// [`Approved`](super::Approved) does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Extension {
    kind: Kind,
    name: String,
    rights: BTreeSet<Right>,
    /// By their paths, with `/` between the names.
    files: BTreeMap<String, File>,
    /// What the command line of a server names that is not among them. See [`Self::look_elsewhere`].
    elsewhere: Files,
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
            "{ABOUT}: the description has to be one line of at most {LONGEST} visible characters"
        );
        ensure!(
            about.may.len() <= MOST_RIGHTS,
            "{ABOUT}: more than {MOST_RIGHTS} permissions"
        );
        Ok(about)
    }
}

/// The variables that the `extension.toml` in `folder` asks for. A file with a mistake in it names them
/// too: what it says of a key is true while somebody works on the file.
pub(super) fn variables(folder: &Path) -> Vec<String> {
    let Ok(file) = read_file(&folder.join(ABOUT), MOST_FILE) else {
        return vec![];
    };
    let text = String::from_utf8_lossy(&file.bytes);
    // As it is read for the question, where a name can be written in other ways.
    let read = text.parse().map(TomlValue::Table).ok();
    let read = read.and_then(|own| About::deserialize(own).ok());
    let read = read.map(|own| own.may).unwrap_or_default();
    let named = read
        .iter()
        .map(String::as_str)
        .chain(text.split(['"', '\'']));
    let named =
        named.filter_map(
            |own| match Right::of("variable", own.strip_prefix("variable ")?)? {
                Right::Variable(name) => Some(name),
                _ => None,
            },
        );
    named.collect()
}

/// Whether a person could not see `c`, or take it for another one.
fn misleads(c: char) -> bool {
    skel_events::unprintable(c) || draws_nothing(c) && c != ' '
}

/// Whether `c` is a blank, or one of those that `printable` lets through and that draw nothing of
/// their own: joiners and the choice of how an emoji is drawn.
pub(super) fn draws_nothing(c: char) -> bool {
    is_blank(c) || matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0e}' | '\u{fe0f}')
}

/// Whether `c` is only room. The last one is the empty cell of a drawing in Braille.
pub(super) fn is_blank(c: char) -> bool {
    c.is_whitespace() || c == '\u{2800}'
}

/// Whether `name` can name an extension. It is part of the name of its record.
pub(in crate::extensions) fn is_name(name: &str) -> bool {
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
        // What follows many blanks is easily missed, and two of them read like one.
        && !name.contains("  ")
        && !name.chars().any(misleads)
}

/// Whether `path` is that of the file `own`, or of one in the folder `own`.
fn is_in(path: &str, own: &str) -> bool {
    let rest = path.strip_prefix(own);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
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
            "its name can only have a-z, 0-9, - and _, at most 64 of them, and has to start with a \
             letter or a digit"
        );
        let own = folder.symlink_metadata()?;
        ensure!(!own.is_symlink(), "its folder is a link");
        ensure!(own.is_dir(), "it is not a folder");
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
                    "{path}: the name has invisible or misleading characters"
                );
                ensure!(
                    path.len() <= LONGEST_PATH,
                    "it has a path longer than {LONGEST_PATH} bytes"
                );
                ensure!(
                    seen.insert(folded(&path)),
                    "{path}: another name differs from this one only in case or accents"
                );
                ensure!(
                    seen.len() <= MOST_ENTRIES,
                    "it has more than {MOST_ENTRIES} files and folders"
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
        ensure!(!files.is_empty(), "it has no files");
        let own = Self {
            kind,
            name: name.to_string(),
            rights: Self::asked(kind, &files)?,
            files,
            elsewhere: Files::new(),
        };
        if kind == Kind::Panel {
            own.script()?;
        }
        Ok(own)
    }

    /// The program that it starts, and its arguments.
    pub(super) fn command(&self) -> Option<&[String]> {
        self.rights.iter().find_map(|own| match own {
            Right::Run(words) => Some(words.as_slice()),
            _ => None,
        })
    }

    /// Reads the files that its command line names and that are not in its `folder`. `search` gives the
    /// `PATH` that it gets, if that is known.
    pub(super) fn look_elsewhere(
        &mut self,
        folder: &Path,
        search: &dyn Fn() -> Option<OsString>,
    ) -> anyhow::Result<()> {
        let Some(words) = self.command() else {
            return Ok(());
        };
        let search = search();
        if let Some(script) = named::script(words)? {
            let there = folder.join(script);
            // All that is in a folder of its own is approved.
            ensure!(
                there.is_file() || there.is_dir() && !Path::new(script).is_absolute(),
                "{ABOUT}: no such file: {script}. Write the full name of the script, with an ending \
                 such as .js, so that Skel can tell when it changes"
            );
        }
        let place = named::Place {
            folder,
            user: dirs::home_dir(),
            every: search.is_none(),
            search: search.or_else(crate::detach::path).unwrap_or_default(),
        };
        let words: Vec<_> = words.iter().map(OsString::from).collect();
        self.elsewhere = place.elsewhere(&words)?;
        Ok(())
    }

    /// What is different in `now`, if this is what the person said yes to.
    pub(super) fn news(&self, now: &Self) -> Option<String> {
        let own = (&self.kind, &self.name, &self.rights, &self.files);
        match own == (&now.kind, &now.name, &now.rights, &now.files) {
            true => named::news(&self.elsewhere, &now.elsewhere),
            false => Some("it changed".to_string()),
        }
    }

    /// The rights that the files of an extension of `kind` ask for.
    fn asked(kind: Kind, files: &BTreeMap<String, File>) -> anyhow::Result<BTreeSet<Right>> {
        let about = About::of(files)?;
        let rights = about.may.iter();
        let rights = rights.map(|text| Right::parse(text, kind, files));
        let rights = rights.collect::<anyhow::Result<BTreeSet<_>>>()?;
        let programs = rights.iter().filter(|own| matches!(own, Right::Run(_)));
        ensure!(
            programs.count() <= 1,
            "{ABOUT}: only one run line is allowed"
        );
        Ok(rights)
    }

    pub(super) fn kind(&self) -> Kind {
        self.kind
    }

    pub(super) fn name(&self) -> &str {
        &self.name
    }

    pub(super) fn rights(&self) -> &BTreeSet<Right> {
        &self.rights
    }

    pub(super) fn files(&self) -> &BTreeMap<String, File> {
        &self.files
    }

    pub(super) fn elsewhere(&self) -> &Files {
        &self.elsewhere
    }

    /// What a panel runs. An error says why it is no panel: a file that nothing would use, or a script
    /// that the question would not show.
    pub(super) fn script(&self) -> anyhow::Result<&str> {
        let mut names = self.files.keys();
        if let Some(other) = names.find(|own| ![ABOUT, SCRIPT].contains(&own.as_str())) {
            bail!("{other}: a panel can only have the files {SCRIPT} and {ABOUT}");
        }
        let script = self.files.get(SCRIPT);
        let script = script.with_context(|| format!("a panel needs the file {SCRIPT}"))?;
        let text = std::str::from_utf8(&script.bytes).ok();
        let short = |own: &&str| own.len() <= question::MOST_SHOWN;
        let text = text.filter(|own| short(own) && question::is_shown(script));
        text.with_context(|| {
            let most = question::MOST_SHOWN >> 10;
            format!(
                "{SCRIPT}: it has to be text of at most {most} KB, so that you can see all of it"
            )
        })
    }

    /// What the file at `path` is, if it is one that does something: a program, by its permission
    /// bits or as the right to `run` names it, or what the model reads first of a skill.
    pub(super) fn part(&self, path: &str) -> Option<&'static str> {
        let named = |own: &Right| match own {
            Right::Run(words) => {
                let mut words = words.iter().filter_map(|word| word.strip_prefix("./"));
                words.any(|own| is_in(path, own))
            }
            _ => false,
        };
        if self.kind == Kind::Skill && path == "SKILL.md" {
            return Some("what the model reads");
        }
        let runs = self.files.get(path).is_some_and(File::runs);
        (runs || self.rights.iter().any(named)).then_some("a program")
    }

    /// What it says of itself, which nobody checked.
    pub(super) fn description(&self) -> String {
        About::of(&self.files).unwrap_or_default().description
    }

    /// The same with the permission bits that its files get on the disk: a program can be run and
    /// everything read, by this user alone.
    pub(super) fn reduced(&self) -> Self {
        let mut own = self.clone();
        for file in own.files.values_mut() {
            file.mode = if file.runs() { 0o500 } else { 0o400 };
        }
        own
    }

    /// Names all of it: the kind, the name, the rights, each file's path, mode and bytes, and what a
    /// command line names elsewhere.
    pub(super) fn digest(&self) -> String {
        digest(&self.encode())
    }

    /// All of it in one row. Each field has its length before it, so that nothing can move from one
    /// to the next, and there is one row only for each extension.
    pub(super) fn encode(&self) -> Vec<u8> {
        let server = self.kind == Kind::Mcp;
        let mut out = if server { TAG_SERVER } else { TAG }.to_vec();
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
        if server {
            count(&mut out, self.elsewhere.len());
        }
        for (path, own) in &self.elsewhere {
            put(&mut out, path.as_bytes());
            put(&mut out, &[u8::from(own.found)]);
            put(
                &mut out,
                own.leads.as_deref().unwrap_or_default().as_bytes(),
            );
            put(&mut out, &own.size.to_le_bytes());
            put(&mut out, &own.digest);
        }
        out
    }

    /// The extension that [`encode`](Self::encode) wrote. `None` for anything it would not have.
    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        // What follows compares it with the kind.
        let rest = bytes.strip_prefix(TAG);
        let mut rest = rest.or_else(|| bytes.strip_prefix(TAG_SERVER))?;
        let kind = Kind::of(text(&mut rest)?)?;
        let name = text(&mut rest)?.to_string();
        for _ in 0..number(&mut rest)? {
            // The files say them as well, and what follows compares the two.
            let _ = (take(&mut rest)?, take(&mut rest)?);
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
        let mut elsewhere = Files::new();
        if kind == Kind::Mcp {
            for _ in 0..number(&mut rest)? {
                let path = text(&mut rest)?.to_string();
                let own = Elsewhere {
                    found: take(&mut rest)? == [1],
                    leads: Some(text(&mut rest)?.to_string()).filter(|own| !own.is_empty()),
                    size: u64::from_le_bytes(take(&mut rest)?.try_into().ok()?),
                    digest: take(&mut rest)?.try_into().ok()?,
                };
                elsewhere.insert(path, own);
            }
        }
        let own = Self {
            kind,
            name,
            rights: Self::asked(kind, &files).ok()?,
            files,
            elsewhere,
        };
        // Two of the same, another order, other rights or something after the end.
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
        "it is a link, which can lead out of the folder. Put the file itself there"
    );
    ensure!(own.is_file(), "it is neither a file nor a folder");
    // From here on it is the open file that counts, whatever the name leads to by now.
    let file = open(path)?;
    let own = file.metadata()?;
    ensure!(own.is_file(), "it is neither a file nor a folder");
    let mode = mode(&own)?;
    let most = MOST_FILE.min(left);
    let mut bytes = vec![];
    file.take(most + 1).read_to_end(&mut bytes)?;
    let size = bytes.len() as u64;
    ensure!(
        size <= MOST_FILE,
        "it is larger than {} MB",
        MOST_FILE >> 20
    );
    ensure!(
        size <= left,
        "with this file, the extension is larger than {} MB",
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
        "it is a hard link, so the file has another name elsewhere. Put a copy there"
    );
    let mode = own.mode() & 0o7777;
    ensure!(
        mode & 0o7000 == 0,
        "its mode {mode:o} has a set-user, set-group or sticky bit"
    );
    // The group of a file is mostly the person alone. Whoever changes one only has it asked for again.
    ensure!(
        mode & 0o002 == 0,
        "everyone on this machine can write to it, as its mode is {mode:o}. Change that for the \
         whole folder with chmod -R o-w"
    );
    Ok(mode)
}

#[cfg(not(unix))]
fn mode(_own: &std::fs::Metadata) -> anyhow::Result<u32> {
    Ok(0)
}
