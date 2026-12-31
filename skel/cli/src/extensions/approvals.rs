//! What the person approved: a copy of each extension by its digest, and a record that names it.
//!
//! The steps are those of `Trust` in OpenCode (`opencode-plugin-runtime/src/machines.rs`), with the
//! two states Skel needs: nobody said yes to these bytes, or somebody did and the record is on
//! disk. There is no "approved for this run": a yes that cannot be saved is an error. An
//! [`Approved`] is only ever read from the copy, so nothing can run before that.
//!
//! ```text
//! SKEL_HOME/extensions/KIND/NAME/                       the person's folder, only ever read
//! SKEL_HOME/extension-approvals/copies/DIGEST           what was approved, whole
//! SKEL_HOME/extension-approvals/records/KIND.NAME.json  which copy that is
//! SKEL_HOME/extension-files/DIGEST/                     the copy as files, where a kind needs them
//! ```
//!
//! The copy comes first and the record after it, each written beside its place, synced and renamed.
//! A crash between them leaves a copy that nothing names. The next yes removes it.

mod bundle;
mod question;

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::File;
use std::fs::TryLockError;
use std::io;
use std::io::Read as _;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::PoisonError;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use serde::Deserialize;
use serde::Serialize;
use skel_events::Ask;
use skel_events::one_row;

use super::named::Files;
use bundle::Extension;
pub use bundle::Kind;
pub use bundle::Right;
pub(super) use bundle::is_name;
pub(super) use question::shown_digest;

/// The folders under the home. The sandbox keeps commands from writing any of them and from
/// reading the second one: see `PRIVATE` in `config.rs`.
const SOURCES: &str = "extensions";
pub(crate) const APPROVALS: &str = "extension-approvals";
const FILES: &str = "extension-files";
const COPIES: &str = "copies";
const RECORDS: &str = "records";

const VERSION: u32 = 1;
const MOST_RECORD: u64 = 4096;
/// The permission bits of what is kept, and no others: whoever copies a home mostly loses them.
const FOLDER: u32 = 0o700;
const RECORD: u32 = 0o600;
const COPY: u32 = 0o400;
/// How long another Skel that writes here is waited for.
const PATIENCE: Duration = Duration::from_secs(10);

/// The number of the next question. All of a process take theirs from here, whatever kind they are
/// about and whoever asks, so that no answer can be for two of them. Those of a turn count from one.
static NEXT: AtomicU64 = AtomicU64::new(1 << 63);

/// The person's yes, as it is on disk.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    /// Whose yes it is, and on which machine: see [`place`].
    place: String,
    kind: Kind,
    name: String,
    digest: String,
}

/// An extension that the person approved, as it is in the approved copy. Only [`Extensions`] makes
/// one, and only from that copy, so whoever loads an extension takes one of these and nothing else.
#[derive(Debug, PartialEq, Eq)]
pub struct Approved {
    extension: Extension,
    digest: String,
    /// Where [`Extensions::unpack`] put its files, once it did.
    unpacked: OnceLock<PathBuf>,
}

impl Approved {
    pub fn kind(&self) -> Kind {
        self.extension.kind()
    }

    pub fn name(&self) -> &str {
        self.extension.name()
    }

    /// What the person said yes to.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// What it may do beyond what its kind does. Whoever loads it has to see to each of these, and
    /// to refuse one that it does not know how to hold to.
    pub fn rights(&self) -> &BTreeSet<Right> {
        self.extension.rights()
    }

    /// Each file's path, with `/` between the names, and its bytes.
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        let files = self.extension.files().iter();
        files.map(|(path, file)| (path.as_str(), file.bytes.as_slice()))
    }

    /// The files outside its copy that the command line of a server names, as they were when the person
    /// said yes. Those that only root could change are not among them.
    pub(crate) fn elsewhere(&self) -> &Files {
        self.extension.elsewhere()
    }

    /// The script of a panel.
    pub fn script(&self) -> Option<&str> {
        self.extension.script().ok()
    }

    /// The program that it may start and its arguments, as [`Right::Run`] has it. `folder` is the one
    /// from [`Extensions::unpack`] of this very one, where it has to start. For another folder there
    /// is no program.
    ///
    /// The approval covers the words, the files of the copy and those of [`Self::elsewhere`]. Before
    /// each start whoever loads it still has to look at the last ones, and refuse it if one changed. It
    /// may do more than commands of the session, so it is also refused if they could write
    ///
    /// - the program, or whatever another word names by a path, also after a `=` or in a list: a
    ///   script there is as good as the program,
    /// - a folder in the `PATH` that it gets, or one that is not there yet: a script of the copy can
    ///   begin with `#!/usr/bin/env node`.
    ///
    /// Look at where each path leads, by every name of it, and at the folders above it. `mcp/serve.rs`
    /// does all of this.
    pub fn program(&self, folder: &Path) -> Option<(PathBuf, &[String])> {
        let (program, arguments) = self.extension.command()?.split_first()?;
        let folder = self.unpacked.get().filter(|own| *own == folder)?;
        // An absolute one stays what it is.
        Some((folder.join(program.trim_start_matches("./")), arguments))
    }
}

/// What the person is asked to approve: these bytes, and not what the folder holds by the time
/// they answer.
#[derive(Debug, PartialEq, Eq)]
struct Proposal {
    extension: Extension,
    /// What they approved before, which says what is new.
    before: Option<Extension>,
    folder: PathBuf,
}

/// An extension that is not loaded.
#[derive(Debug, PartialEq, Eq)]
pub struct Waiting {
    pub kind: Kind,
    /// As the folder is called, on one row and with nothing hidden in it.
    pub name: String,
    /// Why it is not loaded, for a person, in the same way.
    pub why: String,
    /// Whether the person can be asked for it as it is.
    pub asks: bool,
}

/// What there is in the home.
#[derive(Debug, Default)]
pub struct Found {
    pub approved: Vec<Approved>,
    pub waiting: Vec<Waiting>,
    /// What is wrong with the folders themselves, each on one row.
    pub problems: Vec<String>,
}

/// The extensions of one Skel home. No project has any: nothing here takes a project's folder.
///
/// A session looks once, as it starts, and loads what is in [`Found::approved`]. What the person
/// changes in a folder later counts from the next start. What they revoke, or approve anew, can be
/// seen before: ask [`Extensions::holds`] before each use that matters.
pub struct Extensions {
    home: PathBuf,
    /// The questions that wait for an answer, by the number of their [`Ask`].
    asked: Mutex<BTreeMap<u64, Proposal>>,
}

impl Extensions {
    pub fn of(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            asked: Mutex::default(),
        }
    }

    /// Where the person puts an extension.
    fn folder(&self, kind: Kind, name: &str) -> PathBuf {
        self.home.join(SOURCES).join(kind.word()).join(name)
    }

    /// Looks at every extension there is.
    pub fn look(&self) -> Found {
        self.look_at(|_| true, &|| None)
    }

    /// Looks at those of `kind` alone, for who loads no other. What is wrong with the folders themselves
    /// it says of all.
    pub fn look_for(&self, kind: Kind) -> Found {
        self.look_at(|own| own == kind, &|| None)
    }

    /// The variables that servers ask for, whether or not the person approved these: what is handed to a
    /// server by name is often a key. Those that every server gets are not among them.
    pub fn variables(&self) -> BTreeSet<String> {
        let sources = self.sources(&mut vec![]).into_iter();
        let named = sources
            .filter(|(kind, _)| *kind == Kind::Mcp)
            .flat_map(|(kind, name)| bundle::variables(&self.folder(kind, &name)));
        let every = codex_mcp::create_env_for_mcp_server(None, &[]).unwrap_or_default();
        // Nor the way to the proxy, without which a command reaches nothing.
        let ways = codex_network_proxy::PROXY_ENV_KEYS.iter();
        let ways = ways.chain(&codex_network_proxy::CUSTOM_CA_ENV_KEYS);
        named
            .filter(|name| !every.keys().any(|own| own.eq_ignore_ascii_case(name)))
            .filter(|name| !ways.clone().any(|own| own.eq_ignore_ascii_case(name)))
            .collect()
    }

    /// Looks at the servers alone, for a session where each gets `search` as its `PATH`.
    pub fn look_for_servers(&self, search: impl Fn() -> OsString) -> Found {
        self.look_at(|own| own == Kind::Mcp, &|| Some(search()))
    }

    fn look_at(
        &self,
        wanted: impl Fn(Kind) -> bool,
        search: &dyn Fn() -> Option<OsString>,
    ) -> Found {
        let mut found = Found::default();
        let mut seen = BTreeSet::new();
        for (kind, name) in self.sources(&mut found.problems) {
            if !wanted(kind) {
                continue;
            }
            match self.state(kind, &name, search) {
                Ok(approved) => found.approved.push(approved),
                Err((why, proposal)) => found.waiting.push(Waiting {
                    kind,
                    name: one_row(&name),
                    why: one_row(&why),
                    asks: proposal.is_some(),
                }),
            }
            seen.insert((kind, name));
        }
        for (kind, name) in self.recorded(&mut found.problems) {
            if wanted(kind) && !seen.contains(&(kind, name.clone())) {
                found.waiting.push(Waiting {
                    kind,
                    name: one_row(&name),
                    why: "you approved it, but its folder is gone. Revoke it to clear the approval"
                        .to_string(),
                    asks: false,
                });
            }
        }
        for problem in &mut found.problems {
            *problem = one_row(problem);
        }
        found
    }

    /// What [`Self::look`] gave a session, for another process of the same one: the approved copy
    /// with this `digest`, if the yes to it still stands. It has not looked at the folder since.
    pub fn again(&self, kind: Kind, name: &str, digest: &str) -> anyhow::Result<Approved> {
        let own = self
            .saved(kind, name)?
            .context("it is no longer approved")?;
        ensure!(
            own.digest() == digest,
            "you approved another version of it since this session started"
        );
        Ok(own)
    }

    /// The extension in this folder if it is approved as it is now, or else why it is not and what
    /// can be asked for. `search` gives the `PATH` of a server, if that is known.
    fn state(
        &self,
        kind: Kind,
        name: &str,
        search: &dyn Fn() -> Option<OsString>,
    ) -> Result<Approved, (String, Option<Box<Proposal>>)> {
        let folder = self.folder(kind, name);
        let read = Extension::read(kind, name, &folder).and_then(|mut own| {
            self.keeps_keys(&own)?;
            own.look_elsewhere(&folder, search)?;
            // Nobody is asked for a skill that no session would have.
            if kind == Kind::Skill {
                let main = own.files().get(crate::skills::MAIN);
                crate::skills::says(name, main.map(|file| file.bytes.as_slice()))?;
            }
            Ok(own)
        });
        let extension = match read {
            Ok(extension) => extension,
            Err(err) => return Err((format!("it cannot be approved: {err:#}"), None)),
        };
        let (why, before) = match self.saved(kind, name) {
            // The folder only says whether it changed. What is loaded is the copy.
            Ok(Some(own)) => match own.extension.news(&extension) {
                None => return Ok(own),
                Some(news) => {
                    let why = format!("{news} since you approved it");
                    (why, Some(own.extension))
                }
            },
            Ok(None) => ("you have not approved it yet".into(), None),
            Err(err) => (
                format!("the approval you gave cannot be used: {err:#}"),
                None,
            ),
        };
        let proposal = Proposal {
            extension,
            before,
            folder,
        };
        Err((why, Some(Box::new(proposal))))
    }

    /// Fails if `own` asks for the variable of a key that a profile here names.
    fn keeps_keys(&self, own: &Extension) -> anyhow::Result<()> {
        for right in own.rights() {
            if let Right::Variable(name) = right {
                let keys = crate::config::named_keys(&self.home);
                ensure!(
                    !keys.iter().any(|key| key.eq_ignore_ascii_case(name)),
                    "{name} holds the API key of a model, and no extension can have that"
                );
            }
        }
        Ok(())
    }

    /// Reads the extension once, and gives the question for a person about exactly those bytes. It
    /// is kept under a number that no other question of this process gets, until [`Self::answer`] or
    /// [`Self::forget`]. Whoever shows it, here or in another process, sends back that number and the
    /// digest that was on the screen.
    ///
    /// Only a person may be asked, on a screen where they see all of it. No automatic reviewer, no
    /// policy that answers for them, no input that is not a terminal and no run that nobody attends
    /// may say yes: these neither ask nor load what is not approved yet.
    pub fn ask(&self, kind: Kind, name: &str) -> anyhow::Result<Ask> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (why, proposal) = match self.state(kind, name, &|| None) {
            Ok(_) => bail!("{}/{name} is already approved", kind.word()),
            Err(waiting) => waiting,
        };
        let proposal = proposal.with_context(|| one_row(&why))?;
        let ask = proposal.ask(id);
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.insert(id, *proposal);
        Ok(ask)
    }

    /// Records the person's yes to the question `id`, for the bytes with the `digest` that they were
    /// shown. It returns when the yes is on disk, with what may be loaded. A question is answered
    /// once, whatever comes of it.
    pub fn answer(&self, id: u64, digest: &str) -> anyhow::Result<Approved> {
        let asked = self.take(id);
        let asked = asked.context("this question was already answered, or never asked")?;
        ensure!(
            asked.extension.digest() == digest,
            "the answer is for another version than the question"
        );
        self.approve(&asked)
    }

    /// Drops the question `id`, for a no.
    pub fn forget(&self, id: u64) {
        self.take(id);
    }

    fn take(&self, id: u64) -> Option<Proposal> {
        let mut asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
        asked.remove(&id)
    }

    fn approve(&self, proposal: &Proposal) -> anyhow::Result<Approved> {
        let extension = &proposal.extension;
        let (kind, name) = (extension.kind(), extension.name());
        let _lock = self.lock()?;
        let bytes = extension.encode();
        let digest = bundle::digest(&bytes);
        let copy = self.copy(&digest);
        if read_own(&copy, bundle::MOST_COPY, COPY).ok().as_ref() != Some(&bytes) {
            replace(&copy, &bytes, COPY).context("could not save the approved copy")?;
        }
        let record = serde_json::to_vec(&Record {
            version: VERSION,
            place: place(),
            kind,
            name: name.to_string(),
            digest,
        })?;
        replace(&self.record(kind, name), &record, RECORD)
            .context("could not save the approval")?;
        self.sweep();
        match self.saved(kind, name)? {
            Some(own) if own.extension == *extension => Ok(own),
            _ => bail!("the approval was not saved"),
        }
    }

    /// Forgets a yes. Says whether there was one.
    pub fn revoke(&self, kind: Kind, name: &str) -> anyhow::Result<bool> {
        let record = self.record(kind, name);
        let gone = |err: &io::Error| err.kind() == io::ErrorKind::NotFound;
        if !bundle::is_name(name) || record.symlink_metadata().is_err_and(|err| gone(&err)) {
            return Ok(false);
        }
        let _lock = self.lock()?;
        match std::fs::remove_file(&record) {
            Ok(()) => {}
            Err(err) if gone(&err) => return Ok(false),
            Err(err) => return Err(err).context("could not remove the approval"),
        }
        sync_folder(&record)?;
        self.sweep();
        Ok(true)
    }

    /// Whether the yes to `own` still stands: it was neither revoked nor given to another version
    /// since. It reads one small file, so it can be asked before each use.
    pub fn holds(&self, own: &Approved) -> bool {
        let digest = self.approved(own.kind(), own.name());
        digest.is_ok_and(|digest| digest.as_deref() == Some(own.digest()))
    }

    /// Puts the files of `own` on the disk, for a program that reads them there, and gives their
    /// folder. Its name is the digest. Programs can be run and the rest can be read, both by the
    /// person alone. Call it at each start: it compares every file with the approved one, writes those
    /// that differ or are gone, and takes away whatever else there is.
    ///
    /// No command writes there, since the sandbox holds the home. A program without one can, as Python
    /// does with `__pycache__`. That is gone at the next start of any session. What is right stays
    /// where it is, so a program of another session that runs from there goes on.
    ///
    /// The folder goes when the yes is taken back or given to another version. Stop what runs from
    /// it once [`Self::holds`] says no.
    pub fn unpack(&self, own: &Approved) -> anyhow::Result<PathBuf> {
        let _lock = self.lock()?;
        ensure!(self.holds(own), "it is no longer approved");
        let files = self.home.join(FILES);
        make_folder(&files)?;
        let folder = files.join(own.digest());
        let approved = own.extension.reduced();
        if folder.symlink_metadata().is_ok_and(|own| !own.is_dir()) {
            std::fs::remove_file(&folder)?;
        }
        make_folder(&folder)?;
        tidy(&folder, "", approved.files(), &files)?;
        for (path, file) in approved.files() {
            let path = folder.join(path);
            if file.is_at(&path) {
                continue;
            }
            let around = path.parent().unwrap_or(&folder);
            own_folder().recursive(true).create(around)?;
            remove_all(&path)?;
            File::create_new(&path)?.write_all(&file.bytes)?;
            set_mode(&path, file.mode)?;
        }
        // The same each time: its name is the digest.
        let _ = own.unpacked.set(folder.clone());
        Ok(folder)
    }

    fn approvals(&self) -> PathBuf {
        self.home.join(APPROVALS)
    }

    fn record(&self, kind: Kind, name: &str) -> PathBuf {
        let file = format!("{}.{name}.json", kind.word());
        self.approvals().join(RECORDS).join(file)
    }

    fn copy(&self, digest: &str) -> PathBuf {
        self.approvals().join(COPIES).join(digest)
    }

    /// The folders that the person made, by kind and name.
    fn sources(&self, problems: &mut Vec<String>) -> Vec<(Kind, String)> {
        let root = self.home.join(SOURCES);
        for name in names(&root, problems) {
            if Kind::of(&name).is_none() && root.join(&name).is_dir() {
                problems.push(format!(
                    "{SOURCES}/{name} is ignored: extensions go into {SOURCES}/panel, \
                     {SOURCES}/skill or {SOURCES}/mcp"
                ));
            }
        }
        let mut all = vec![];
        for kind in Kind::ALL {
            // A link above the kinds was reported already.
            if !root.is_symlink() {
                let names = names(&root.join(kind.word()), problems);
                all.extend(names.into_iter().map(|name| (kind, name)));
            }
        }
        all
    }

    /// The extensions that have a record, whether or not it is a good one.
    fn recorded(&self, problems: &mut Vec<String>) -> Vec<(Kind, String)> {
        let names = names(&self.approvals().join(RECORDS), problems).into_iter();
        let own = |file: String| {
            let (kind, name) = file.strip_suffix(".json")?.split_once('.')?;
            Some((Kind::of(kind)?, name.to_string()))
        };
        names.filter_map(own).collect()
    }

    /// The digest that the person approved under this name. `None` if they did not, and an error if
    /// there is a record that cannot be relied on, which is no approval either.
    fn approved(&self, kind: Kind, name: &str) -> anyhow::Result<Option<String>> {
        let record = self.record(kind, name);
        if record
            .symlink_metadata()
            .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        self.guarded()?;
        let bytes = read_own(&record, MOST_RECORD, RECORD).context("the approval record")?;
        let own: Record =
            serde_json::from_slice(&bytes).context("the approval record is damaged")?;
        ensure!(
            own.version == VERSION,
            "the approval record is from another version of Skel"
        );
        ensure!(
            own.place == place(),
            "it was given on another machine or by another user"
        );
        ensure!(
            own.kind == kind && own.name == name,
            "the approval record belongs to another extension"
        );
        ensure!(is_digest(&own.digest), "the approval record is damaged");
        Ok(Some(own.digest))
    }

    /// What the person approved under this name, or as [`Self::approved`] has it.
    fn saved(&self, kind: Kind, name: &str) -> anyhow::Result<Option<Approved>> {
        let Some(digest) = self.approved(kind, name)? else {
            return Ok(None);
        };
        let copy = self.copy(&digest);
        let bytes = read_own(&copy, bundle::MOST_COPY, COPY).context("the approved copy")?;
        ensure!(
            bundle::digest(&bytes) == digest,
            "the approved copy was changed"
        );
        let extension = Extension::decode(&bytes).context("could not read the approved copy")?;
        ensure!(
            extension.kind() == kind && extension.name() == name,
            "the approved copy belongs to another extension"
        );
        Ok(Some(Approved {
            extension,
            digest,
            unpacked: OnceLock::new(),
        }))
    }

    /// Fails if another user of this machine could have put an approval here, or if this is a copy
    /// of the folders and not what Skel made.
    fn guarded(&self) -> anyhow::Result<()> {
        let approvals = self.approvals();
        for (folder, mode) in [
            (&self.home, None),
            (&approvals, Some(FOLDER)),
            (&approvals.join(COPIES), Some(FOLDER)),
            (&approvals.join(RECORDS), Some(FOLDER)),
        ] {
            let shown = folder.display();
            let own = folder.symlink_metadata();
            let own = own.with_context(|| shown.to_string())?;
            ensure!(own.is_dir(), "{shown} is not a folder");
            only_ours(&own, mode).with_context(|| shown.to_string())?;
        }
        Ok(())
    }

    /// Lets one process write here at a time, and makes the folders as they have to be.
    fn lock(&self) -> anyhow::Result<File> {
        let approvals = self.approvals();
        for folder in [
            &approvals,
            &approvals.join(COPIES),
            &approvals.join(RECORDS),
        ] {
            make_folder(folder).with_context(|| folder.display().to_string())?;
        }
        self.guarded()?;
        let mut own = std::fs::OpenOptions::new();
        own.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            own.mode(RECORD).custom_flags(libc::O_NOFOLLOW);
        }
        let file = own
            .open(approvals.join("lock"))
            .context("could not lock the approvals")?;
        let until = Instant::now() + PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => {
                    bail!("another Skel is saving an approval. Try again in a moment")
                }
                Err(TryLockError::Error(err)) => {
                    return Err(err).context("could not lock the approvals");
                }
            }
        }
    }

    /// Removes the copies that no record names, their files, and what a crash left half written.
    /// Whoever calls it has the lock. What cannot be removed does no harm: only a record makes a
    /// copy count.
    fn sweep(&self) {
        // All that a record of another version of Skel has to say here.
        #[derive(Deserialize)]
        struct Named {
            digest: String,
        }
        let approvals = self.approvals();
        let all = |folder: PathBuf| {
            // Behind a link are things of someone else.
            let own = folder.symlink_metadata().is_ok_and(|own| own.is_dir());
            let entries = own.then(|| std::fs::read_dir(folder)).into_iter().flatten();
            entries.flatten().flatten()
        };
        let mut named = BTreeSet::new();
        for record in all(approvals.join(RECORDS)) {
            if is_half_written(&record.file_name()) {
                let _ = std::fs::remove_file(record.path());
                continue;
            }
            let own = std::fs::read(record.path()).ok();
            let own = own.and_then(|own| serde_json::from_slice::<Named>(&own).ok());
            let Some(own) = own else {
                // Nobody can tell which copy this one still wants.
                return;
            };
            named.insert(own.digest);
        }
        let copies = all(approvals.join(COPIES));
        for own in copies.chain(all(self.home.join(FILES))) {
            let name = own.file_name();
            let unnamed = |name: &str| is_digest(name) && !named.contains(name);
            if is_half_written(&name) || name.to_str().is_some_and(unnamed) {
                let _ = remove_all(&own.path());
            }
        }
    }
}

const HALF_WRITTEN: &str = ".new-";

fn is_half_written(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with(HALF_WRITTEN)
}

/// The names in `folder`, in order, without those that begin with a dot. A folder that is not
/// there has none. A link is not followed, as it can lead to where a project or a command writes.
fn names(folder: &Path, problems: &mut Vec<String>) -> Vec<String> {
    let shown = folder.display();
    if folder.is_symlink() {
        problems.push(format!("{shown} is a link, so Skel ignores it"));
        return vec![];
    }
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return vec![],
        Err(err) => {
            problems.push(format!("{shown}: {err}"));
            return vec![];
        }
    };
    let mut names = vec![];
    for entry in entries {
        match entry {
            // One that is not UTF-8 is refused for its name later on, however it is spelled here.
            Ok(entry) => names.push(entry.file_name().to_string_lossy().into_owned()),
            Err(err) => problems.push(format!("{shown}: {err}")),
        }
    }
    names.retain(|name| !name.starts_with('.'));
    names.sort();
    names
}

/// Reads a file of at most `most` bytes that only this user can have written, with this `mode`.
fn read_own(path: &Path, most: u64, mode: u32) -> anyhow::Result<Vec<u8>> {
    let file = bundle::open(path)?;
    let own = file.metadata()?;
    ensure!(own.is_file(), "not a file");
    // By another name, a hard link, a command could rewrite the record or the copy to approve something
    // else. The extension's own files are checked the same way in `bundle`.
    #[cfg(unix)]
    ensure!(
        std::os::unix::fs::MetadataExt::nlink(&own) == 1,
        "it is a hard link, so it could be changed under another name"
    );
    only_ours(&own, Some(mode))?;
    let mut bytes = vec![];
    file.take(most + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= most, "too large");
    Ok(bytes)
}

/// Fails unless it is this user's and nobody else can write to it, or has exactly this `mode`.
#[cfg(unix)]
fn only_ours(own: &std::fs::Metadata, mode: Option<u32>) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    ensure!(own.uid() == me(), "it belongs to another user");
    let now = own.mode() & 0o7777;
    ensure!(
        now & 0o022 == 0,
        "others on this machine can write to it. Change that with chmod go-w"
    );
    ensure!(
        mode.is_none_or(|mode| now == mode),
        "its mode is not the one that Skel set, so it was copied or changed"
    );
    Ok(())
}

/// Nobody can approve anything on such a system: see `person` in `extensions.rs`.
#[cfg(not(unix))]
fn only_ours(_own: &std::fs::Metadata, _mode: Option<u32>) -> anyhow::Result<()> {
    bail!("extensions are not supported on this system")
}

#[cfg(unix)]
fn me() -> u32 {
    // SAFETY: it only reads who this process runs as.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn me() -> u32 {
    0
}

/// Names this user of this machine. A yes counts nowhere else, so a home that was copied, cloned or
/// handed on brings no approvals along.
fn place() -> String {
    place_of(machine().as_deref(), me())
}

/// The machine's own ID is nobody's business, so what is kept is a digest. Without one, as in many
/// containers, that is what it says, and no machine with an ID takes it for its own.
fn place_of(machine: Option<&str>, user: u32) -> String {
    let machine = machine.unwrap_or("no ID");
    bundle::digest(format!("skel-approval\0{machine}\0{user}").as_bytes())
}

#[cfg(target_vendor = "apple")]
fn machine() -> Option<String> {
    let mut id = [0u8; 16];
    let wait = libc::timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    // SAFETY: it writes the 16 bytes that `id` has room for, and reads `wait`.
    let read = unsafe { libc::gethostuuid(id.as_mut_ptr(), &wait) };
    (read == 0 && id != [0; 16]).then(|| id.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(not(target_vendor = "apple"))]
fn machine() -> Option<String> {
    let files = ["/etc/machine-id", "/var/lib/dbus/machine-id"];
    let ids = files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok());
    let mut ids = ids.map(|id| id.trim().to_string());
    // An image that was not started yet has an empty one, or a word in its place.
    ids.find(|id| {
        id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()) && *id != "0".repeat(32)
    })
}

/// Whether `text` is a digest as [`bundle::digest`] writes one. It becomes the name of a file.
fn is_digest(text: &str) -> bool {
    let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
    text.len() == 64 && text.chars().all(hex)
}

/// Makes a folder for this user alone.
fn own_folder() -> std::fs::DirBuilder {
    let mut own = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut own, FOLDER);
    own
}

/// Makes `folder` for this user alone. One that is there gets the same permission bits: a yes
/// mends what a copy of the home lost.
fn make_folder(folder: &Path) -> anyhow::Result<()> {
    match own_folder().create(folder) {
        Ok(()) => sync_folder(folder)?,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            let own = folder.symlink_metadata()?;
            ensure!(own.is_dir(), "not a folder");
        }
        Err(err) => return Err(err.into()),
    }
    Ok(set_mode(folder, FOLDER)?)
}

/// Takes whatever has not the name of one of `files` out of `folder`, where their paths begin with
/// `at`. It goes to `aside` in one step and is removed there, since the program that wrote it can
/// still be writing. What is left there goes with the next [`Extensions::sweep`].
fn tidy(
    folder: &Path,
    at: &str,
    files: &BTreeMap<String, bundle::File>,
    aside: &Path,
) -> anyhow::Result<()> {
    set_mode(folder, FOLDER)?;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        let is_dir = path.symlink_metadata().is_ok_and(|own| own.is_dir());
        if let Some(name) = entry.file_name().to_str() {
            let name = format!("{at}{name}");
            let below = format!("{name}/");
            let mut inside = files.range(below.clone()..);
            let holds = inside
                .next()
                .is_some_and(|(own, _)| own.starts_with(&below));
            if is_dir && holds {
                tidy(&path, &below, files, aside)?;
                continue;
            }
            if !is_dir && files.contains_key(&name) {
                continue;
            }
        }
        if is_dir {
            // Moving a folder writes in it. If this fails, the next step does.
            let _ = set_mode(&path, FOLDER);
        }
        let mut out = tempfile::Builder::new();
        let out = out.prefix(HALF_WRITTEN).tempdir_in(aside)?.keep();
        let moved = std::fs::rename(&path, out.join("out"));
        let _ = remove_all(&out);
        match moved {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
    }
    Ok(())
}

/// Removes what is at `path`, if anything. A program can have made a folder that nobody may write in,
/// so that is allowed first. A link is removed and not followed.
fn remove_all(path: &Path) -> io::Result<()> {
    let own = match path.symlink_metadata() {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        own => own?,
    };
    if !own.is_dir() {
        return std::fs::remove_file(path);
    }
    set_mode(path, FOLDER)?;
    for entry in std::fs::read_dir(path)? {
        remove_all(&entry?.path())?;
    }
    std::fs::remove_dir(path)
}

fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
    Ok(())
}

/// Puts a file of `bytes` at `path`, whole and on disk, or leaves what is there.
fn replace(path: &Path, bytes: &[u8], mode: u32) -> anyhow::Result<()> {
    let folder = path.parent().context("a file without a folder")?;
    let mut own = tempfile::Builder::new();
    let mut own = own.prefix(HALF_WRITTEN).tempfile_in(folder)?;
    own.write_all(bytes)?;
    set_mode(own.path(), mode)?;
    own.as_file().sync_all()?;
    own.persist(path)?;
    let synced = sync_folder(path);
    if synced.is_err() {
        // It may not outlast a crash, and whoever called hears that it was not saved.
        let _ = std::fs::remove_file(path);
    }
    synced
}

/// Makes the name of `path` last, and not only what is in it.
fn sync_folder(path: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        File::open(folder)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
#[path = "approvals_tests.rs"]
mod tests;
