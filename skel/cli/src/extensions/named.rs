//! What the command line of an MCP server names on the disk. A script there is as good as the program,
//! so a yes to the server is one to each such file as it was then: see [`news`]. And `mcp/serve.rs`
//! starts none if a command of the session could write one of them.
//!
//! What a program loads by itself is not among them, such as the modules of an interpreter.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::bail;
use anyhow::ensure;
use codex_sandboxing::Loose;
use sha2::Digest as _;
use sha2::Sha256;

/// A script that starts another one, and so on.
const MOST_SCRIPTS: usize = 5;
/// Comparing a larger file would hold up each start. The programs that people install have up to
/// 200 MB.
const MOST_BYTES: u64 = 512 << 20;

/// Where a command line is read.
pub(crate) struct Place<'a> {
    /// Where the program starts: the folder of the extension, or its approved copy.
    pub(crate) folder: &'a Path,
    /// What `~` and `$HOME` are to a program that knows them.
    pub(crate) user: Option<PathBuf>,
    /// The folders in which a program is found by its name.
    pub(crate) search: OsString,
    /// Take every program in these that has the name, and not the first alone. That is for a yes, as
    /// nobody can tell then which one it will be: a session leaves out the folders that its commands
    /// write.
    pub(crate) every: bool,
}

/// Something that a command line names.
pub(crate) struct Named {
    /// The word that does, as it stands there.
    pub(crate) word: OsString,
    pub(crate) path: PathBuf,
    how: How,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum How {
    /// From the folder where the program starts, so it is one of the extension's files.
    Own,
    /// By its whole path.
    Whole,
    /// By its name, in `PATH`.
    Found,
}

/// Files that are not the extension's own, by their paths.
pub(crate) type Files = BTreeMap<String, Elsewhere>;

/// Such a file, as it was when somebody looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Elsewhere {
    /// It was found by its name, and another time another one can be. So it does nothing if that is so.
    pub found: bool,
    /// Where the person's own links lead, if only root can change what is there, as in a virtual
    /// environment of Python. Then that counts and no bytes do: an update of the system changes those.
    pub leads: Option<String>,
    pub size: u64,
    pub digest: [u8; 32],
}

impl Place<'_> {
    /// Everything that `words`, a program and its arguments, could name. If the program is a script,
    /// so does its first line, and that of the interpreter there if it is one too.
    pub(crate) fn names(&self, words: &[OsString]) -> anyhow::Result<Vec<Named>> {
        let mut all = vec![];
        self.add(words, MOST_SCRIPTS, &mut all)?;
        Ok(all)
    }

    fn add(&self, words: &[OsString], scripts: usize, all: &mut Vec<Named>) -> anyhow::Result<()> {
        ensure!(
            scripts > 0,
            "its script needs too many other scripts to run it"
        );
        for word in words {
            all.extend(self.paths(word));
        }
        let Some((program, arguments)) = words.split_first() else {
            return Ok(());
        };
        let mut programs = vec![self.folder.join(program)];
        // A shell looks up the name of a script, and `env` that of a program.
        for word in arguments.iter().filter(|word| is_bare(word)) {
            for path in self.found(word) {
                programs.push(path.clone());
                all.push(Named {
                    word: word.clone(),
                    path,
                    how: How::Found,
                });
            }
        }
        for program in programs {
            if let Some(words) = first_line(&program) {
                self.add(&words, scripts - 1, all)?;
            }
        }
        Ok(())
    }

    /// What `env` on the first line of the script `program` is asked for and does not find.
    pub(crate) fn missing(&self, program: &OsStr) -> Option<OsString> {
        let words = first_line(&self.folder.join(program))?;
        let (env, arguments) = words.split_first()?;
        let option = |word: &&OsString| {
            let word = word.as_encoded_bytes();
            word.starts_with(b"-") || word.contains(&b'=')
        };
        let name = arguments.iter().find(|word| !option(word))?;
        let is_env = Path::new(env).file_name() == Some("env".as_ref());
        (is_env && is_bare(name) && self.found(name).is_empty()).then(|| name.clone())
    }

    /// The files called `name` in the folders of [`Self::search`], up to the first program.
    fn found(&self, name: &OsStr) -> Vec<PathBuf> {
        let mut all = vec![];
        for folder in std::env::split_paths(&self.search) {
            let own = folder.join(name);
            if own.is_absolute() && own.is_file() {
                // `env` passes over a file that cannot be run, and a shell can read it.
                let last = !self.every && runs(&own);
                all.push(own);
                if last {
                    break;
                }
            }
        }
        all
    }

    /// Every path that `word` could name: it, and what begins after any sign in it that is no part of
    /// a path, as in `--config=/a`, `[/a,/b]`, `-I/a`, `$HOME/a` or `file:%2Fa`. Each goes to the end and
    /// to every sign on the way, as a name can have such a sign too.
    fn paths(&self, word: &OsStr) -> Vec<Named> {
        let mut paths = vec![];
        let Some(text) = word.to_str() else {
            let path = self.folder.join(word);
            let how = match Path::new(word).is_absolute() {
                true => How::Whole,
                false => How::Own,
            };
            let word = word.to_owned();
            return vec![Named { word, path, how }];
        };
        let is_sign = |c: char| !c.is_alphanumeric() && !"/._-~+".contains(c);
        for text in self.readings(text) {
            let signs = text.char_indices().filter(|(_, c)| is_sign(*c));
            let signs: Vec<_> = signs.map(|(at, c)| (at, at + c.len_utf8())).collect();
            let starts = signs.iter().map(|(_, after)| *after);
            for start in std::iter::once(0).chain(starts) {
                let ends = signs.iter().map(|(at, _)| *at).chain([text.len()]);
                for end in ends.filter(|end| *end > start) {
                    paths.extend(self.whole(&text[start..end]));
                }
            }
        }
        paths.sort();
        paths.dedup();
        let named = |(path, how)| Named {
            word: word.to_owned(),
            path,
            how,
        };
        paths.into_iter().map(named).collect()
    }

    /// `text` as it stands, and as a program could read it that knows percent signs or `$HOME`.
    fn readings(&self, text: &str) -> Vec<String> {
        let mut bytes = vec![];
        let mut rest = text.as_bytes();
        while let Some((byte, after)) = rest.split_first() {
            let digits = after.get(..2).filter(|_| *byte == b'%');
            let digits = digits.and_then(|own| std::str::from_utf8(own).ok());
            let sign = digits.and_then(|own| u8::from_str_radix(own, 16).ok());
            bytes.push(sign.unwrap_or(*byte));
            rest = &after[if sign.is_some() { 2 } else { 0 }..];
        }
        let decoded = String::from_utf8_lossy(&bytes).into_owned();
        let mut all = vec![text.to_string(), decoded];
        if let Some(user) = self.user.as_ref().and_then(|own| own.to_str()) {
            let known = |own: &String| own.replace("${HOME}", user).replace("$HOME", user);
            let both = all.iter().flat_map(|own| [own.clone(), known(own)]);
            all = both.collect();
        }
        all.sort();
        all.dedup();
        all
    }

    /// Where `path` leads from the folder in which the program starts. What is no file there can still
    /// have a whole path in it, as `-I/a` has.
    fn whole(&self, path: &str) -> Vec<(PathBuf, How)> {
        if path.starts_with('/') {
            return vec![(path.into(), How::Whole)];
        }
        if let (Some(rest), Some(user)) = (path.strip_prefix('~'), &self.user)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return vec![(user.join(rest.trim_start_matches('/')), How::Whole)];
        }
        let own = self.folder.join(path);
        let after = path.find('/').filter(|_| own.symlink_metadata().is_err());
        let after = after.map(|at| (PathBuf::from(&path[at..]), How::Whole));
        // The first line of a script can lead out of it.
        let how = match path.split('/').any(|step| step == "..") {
            true => How::Whole,
            false => How::Own,
        };
        std::iter::once((own, how)).chain(after).collect()
    }

    /// The files elsewhere that `words` name, as they are now. Those that only root can change are left
    /// out: whoever can do that needs no server.
    pub(crate) fn elsewhere(&self, words: &[OsString]) -> anyhow::Result<Files> {
        let mut all = Files::new();
        for named in self.names(words)? {
            if named.how == How::Own || !named.path.is_file() || is_roots(&named.path) {
                continue;
            }
            let path: PathBuf = named.path.components().collect();
            let text = |path: &Path| {
                let text = path.to_str().map(str::to_string);
                text.with_context(|| format!("{}: not UTF-8", path.display()))
            };
            let name = text(&path)?;
            let found = named.how == How::Found;
            if let Some(own) = all.get_mut(&name) {
                own.found &= found;
                continue;
            }
            let now = match roots_end(&path) {
                Some(end) => Elsewhere {
                    found,
                    leads: Some(text(&end)?),
                    size: 0,
                    digest: [0; 32],
                },
                None => match Elsewhere::read(&path, found) {
                    // Where a server would get this one, it is refused.
                    Err(_) if found && self.every => continue,
                    own => own?,
                },
            };
            all.insert(name, now);
        }
        Ok(all)
    }
}

/// What is different in `now`, the files that a command line names, since the yes to `was`.
pub(crate) fn news(was: &Files, now: &Files) -> Option<String> {
    for (path, own) in now {
        match was.get(path) {
            Some(was) if was == own => {}
            Some(_) => return Some(format!("{path} changed")),
            // Or only root could change it then.
            None => return Some(format!("{path} is new")),
        }
    }
    let gone = gone(was, now).next();
    gone.map(|path| format!("{path} was removed"))
}

/// Those of `was` that are not there any more.
pub(crate) fn gone<'a>(was: &'a Files, now: &'a Files) -> impl Iterator<Item = &'a String> {
    let missed = was.iter().filter(|(_, own)| !own.found);
    let missed = missed.map(|(path, _)| path);
    missed.filter(|path| !now.contains_key(*path) && !Path::new(path).is_file())
}

impl Elsewhere {
    fn read(path: &Path, found: bool) -> anyhow::Result<Self> {
        let shown = || path.display().to_string();
        let file = open(path).with_context(shown)?;
        let own = file.metadata().with_context(shown)?;
        // Between the look and the start it could change by the other name.
        ensure!(
            !codex_sandboxing::has_second_name(&own),
            Loose {
                path: path.to_path_buf(),
                real: path.to_path_buf(),
                how: codex_sandboxing::How::SecondName,
            }
        );
        ensure!(
            own.len() <= MOST_BYTES,
            "{} has {} MB, and Skel compares at most {} MB at each start. Name the folder that it is \
             in instead, or pass its path in a variable",
            path.display(),
            own.len() >> 20,
            MOST_BYTES >> 20
        );
        let mut digest = Sha256::new();
        // It can grow meanwhile, and then it changed.
        let size = std::io::copy(&mut file.take(MOST_BYTES), &mut digest).with_context(shown)?;
        Ok(Self {
            found,
            leads: None,
            size,
            digest: digest.finalize().into(),
        })
    }
}

/// Opens the file that `path` leads to. It does not wait for a pipe's other end.
fn open(path: &Path) -> anyhow::Result<File> {
    let mut own = std::fs::OpenOptions::new();
    own.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut own, libc::O_NONBLOCK);
    let file = own.open(path)?;
    ensure!(file.metadata()?.is_file(), "it is not a file");
    Ok(file)
}

/// Whether nobody but root can change what `path` leads to: the file, each folder above it, and each
/// link on the way there. For root himself, as in many containers, there is no such file.
#[cfg(unix)]
fn is_roots(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;

    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return false;
    }
    // As many links as the system follows.
    let mut links = 40;
    let mut pending = vec![path.to_path_buf()];
    while let Some(path) = pending.pop() {
        for own in path.ancestors() {
            let Ok(about) = own.symlink_metadata() else {
                return false;
            };
            // Nobody writes into a link. It is replaced in the folder that it is in.
            if about.uid() != 0 || !about.is_symlink() && about.mode() & 0o022 != 0 {
                return false;
            }
            if about.is_symlink() {
                let (Ok(target), Some(above)) = (std::fs::read_link(own), own.parent()) else {
                    return false;
                };
                if links == 0 {
                    return false;
                }
                links -= 1;
                pending.push(above.join(target));
            }
        }
    }
    true
}

/// Nobody can approve a server on such a system.
#[cfg(not(unix))]
fn is_roots(_path: &Path) -> bool {
    false
}

/// Where the links at `path` that are not root's alone lead, if that [is root's](is_roots).
fn roots_end(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    // As many as the system follows.
    for _ in 0..40 {
        // The folder can be behind a link too, or be told by two dots.
        let folder = path.parent()?.canonicalize().ok()?;
        let own = folder.join(path.file_name()?);
        if is_roots(&own) {
            return Some(own);
        }
        path = folder.join(std::fs::read_link(&own).ok()?);
    }
    None
}

/// Whether the file at `path` is marked as a program.
fn runs(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        path.metadata()
            .is_ok_and(|own| own.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    path.is_file()
}

/// Whether `word` is a name alone, which a program can look up in `PATH`.
fn is_bare(word: &OsStr) -> bool {
    Path::new(word).components().count() == 1
}

/// The program and the argument that the first line of a script names.
fn first_line(program: &Path) -> Option<Vec<OsString>> {
    let mut start = vec![];
    // The system reads no more of it either.
    let mut file = open(program).ok()?.take(256);
    file.read_to_end(&mut start).ok()?;
    let line = start.strip_prefix(b"#!")?;
    let line = line.split(|byte| *byte == b'\n').next()?;
    let line = String::from_utf8_lossy(line);
    let words: Vec<_> = line.split_ascii_whitespace().map(OsString::from).collect();
    (!words.is_empty()).then_some(words)
}

/// Programs that run what a file says, by their names without a version. After them the letters of the
/// options that take code instead, and of those that take the word after them.
const INTERPRETERS: [(&[&str], &str, &str); 9] = [
    (
        &[
            "sh", "bash", "dash", "ash", "zsh", "ksh", "mksh", "csh", "tcsh",
        ],
        "c",
        "oO",
    ),
    (&["fish"], "cC", "dfop"),
    (&["python", "pypy"], "c", "WX"),
    (&["node", "nodejs", "bun"], "ep", "rC"),
    (&["deno"], "", "c"),
    (&["perl"], "eE", "IMm"),
    (&["ruby"], "e", "rCEI"),
    (&["lua", "luajit"], "e", "l"),
    (&["php"], "rBRE", "cdSt"),
];
/// The same options as words.
const TAKE_CODE: [&str; 4] = ["--command", "--eval", "--init-command", "--print"];
const TAKE_NEXT: [&str; 8] = [
    "--conditions",
    "--env-file",
    "--experimental-loader",
    "--import",
    "--init-file",
    "--loader",
    "--rcfile",
    "--require",
];

/// The script that `words` have an interpreter run. `None` if the program is none that is known here, or
/// runs something else, such as a module. Fails for code on the command line, as `env` does for a
/// program: nobody sees to what that starts.
pub(crate) fn script(words: &[String]) -> anyhow::Result<Option<&str>> {
    let Some((program, arguments)) = words.split_first() else {
        return Ok(None);
    };
    let name = program.rsplit('/').next().unwrap_or(program);
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, '.' | '-'));
    let known = INTERPRETERS.iter().find(|(own, ..)| own.contains(&name));
    let Some((_, take_code, take_next)) = known else {
        return Ok(None);
    };
    let code = || {
        bail!(
            "{program} is given code here, and Skel cannot check what that starts. Put the code into a \
             script in the extension, and name that as ./FILE"
        )
    };
    let mut rest = arguments.iter().map(String::as_str);
    while let Some(word) = rest.next() {
        if word == "--" {
            return Ok(rest.next());
        }
        if word.starts_with("--") {
            let option = word.split('=').next().unwrap_or(word);
            if TAKE_CODE.contains(&option) {
                return code();
            }
            if TAKE_NEXT.contains(&word) {
                rest.next();
            }
            continue;
        }
        if let Some(letters) = word.strip_prefix('-') {
            // Several can stand together, as in `-euo pipefail`. What follows one can also be its value.
            let mut letters = letters.chars();
            while let Some(own) = letters.next().filter(char::is_ascii_alphabetic) {
                if take_code.contains(own) {
                    return code();
                }
                if own == 'm' && name.starts_with("py") {
                    return Ok(None);
                }
                if take_next.contains(own) {
                    if letters.as_str().is_empty() {
                        rest.next();
                    }
                    break;
                }
            }
            continue;
        }
        // These two have commands of their own, and fetch what has a scheme, as in `npm:` or `https:`.
        let scheme = word.split_once(':').map_or("", |(scheme, _)| scheme);
        let fetched = !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphabetic());
        let no_file = fetched || !word.contains(['/', '.']);
        match matches!(name, "bun" | "deno") && no_file {
            true if word == "run" => {}
            true if word == "eval" => return code(),
            true => return Ok(None),
            false => return Ok(Some(word)),
        }
    }
    Ok(None)
}

#[cfg(test)]
#[cfg(unix)]
#[path = "named_tests.rs"]
mod tests;
