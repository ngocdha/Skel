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
//! ```
//!
//! The copy comes first and the record after it, each written beside its place, synced and renamed.
//! A crash between them leaves a copy that nothing names. The next yes removes it.

use std::collections::BTreeSet;
use std::fs::File;
use std::fs::TryLockError;
use std::io;
use std::io::Read as _;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context;
use anyhow::bail;
use anyhow::ensure;
use serde::Deserialize;
use serde::Serialize;

use super::bundle;
use super::bundle::Extension;
use super::bundle::Kind;

/// The folders under the home. The sandbox keeps commands from writing both and from reading the
/// second one: see `PRIVATE` in `config.rs`.
const SOURCES: &str = "extensions";
pub(crate) const APPROVALS: &str = "extension-approvals";
const COPIES: &str = "copies";
const RECORDS: &str = "records";

const VERSION: u32 = 1;
const MOST_RECORD: u64 = 4096;
/// How long another Skel that writes here is waited for.
const PATIENCE: Duration = Duration::from_secs(10);

/// The person's yes, as it is on disk.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    kind: Kind,
    name: String,
    digest: String,
}

/// An extension that the person approved, as it is in the approved copy. Only this module makes
/// one, and only from that copy.
#[derive(Debug, PartialEq, Eq)]
pub struct Approved(Extension);

impl Approved {
    pub fn extension(&self) -> &Extension {
        &self.0
    }
}

/// What the person is asked to approve: these bytes, and not what the folder holds by the time
/// they answer.
#[derive(Debug, PartialEq, Eq)]
pub struct Proposal {
    pub(super) extension: Extension,
    /// What they approved before, which says what is new.
    pub(super) before: Option<Extension>,
    pub(super) folder: PathBuf,
}

/// An extension that is not loaded.
#[derive(Debug, PartialEq, Eq)]
pub struct Waiting {
    pub kind: Kind,
    /// As the folder is called, which can be anything: print it with `skel_events::one_row`.
    pub name: String,
    /// Why it is not loaded, for a person. It can quote names from the folder, so print it the
    /// same way.
    pub why: String,
    /// `None` where it cannot be approved as it is.
    pub proposal: Option<Proposal>,
}

/// What there is in the home.
#[derive(Debug, Default)]
pub struct Found {
    pub approved: Vec<Approved>,
    pub waiting: Vec<Waiting>,
    /// What is wrong with the folders themselves. Print it like [`Waiting::why`].
    pub problems: Vec<String>,
}

/// The extensions of one Skel home. No project has any: nothing here takes a project's folder.
pub struct Extensions {
    home: PathBuf,
}

impl Extensions {
    pub fn of(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    /// Where the person puts an extension.
    pub(super) fn folder(&self, kind: Kind, name: &str) -> PathBuf {
        self.home.join(SOURCES).join(kind.word()).join(name)
    }

    /// Looks at every extension there is. A session calls this once as it starts, and loads what
    /// is in `approved` and nothing else.
    pub fn look(&self) -> Found {
        let mut found = Found::default();
        let mut seen = BTreeSet::new();
        for (kind, name) in self.sources(&mut found.problems) {
            match self.state(kind, &name) {
                Ok(approved) => found.approved.push(approved),
                Err(waiting) => found.waiting.push(waiting),
            }
            seen.insert((kind, name));
        }
        for (kind, name) in self.recorded(&mut found.problems) {
            if !seen.contains(&(kind, name.clone())) {
                found.waiting.push(Waiting {
                    kind,
                    why: "you approved it, and its folder is gone. Revoke it to forget that"
                        .to_string(),
                    name,
                    proposal: None,
                });
            }
        }
        found
    }

    /// Whether the extension in this folder is approved as it is now.
    fn state(&self, kind: Kind, name: &str) -> Result<Approved, Waiting> {
        let folder = self.folder(kind, name);
        let waiting = |why: String, proposal| Waiting {
            kind,
            name: name.to_string(),
            why,
            proposal,
        };
        let extension = match Extension::read(kind, name, &folder) {
            Ok(extension) => extension,
            Err(err) => return Err(waiting(format!("it cannot be approved: {err:#}"), None)),
        };
        let (why, before) = match self.saved(kind, name) {
            // The folder only says whether it changed. What is loaded is the copy.
            Ok(Some(own)) if own.0.digest() == extension.digest() => return Ok(own),
            Ok(Some(own)) => ("it changed since you approved it".into(), Some(own.0)),
            Ok(None) => ("you have not approved it".into(), None),
            Err(err) => (format!("what you approved cannot be used: {err:#}"), None),
        };
        let proposal = Proposal {
            extension,
            before,
            folder,
        };
        Err(waiting(why, Some(proposal)))
    }

    /// Records a yes to `proposal`. Call it only once a person gave that yes, to the question in
    /// [`Proposal::ask`]. It returns when the yes is on disk, with what may be loaded.
    pub fn approve(&self, proposal: &Proposal) -> anyhow::Result<Approved> {
        let extension = &proposal.extension;
        let (kind, name) = (extension.kind(), extension.name());
        let _lock = self.lock()?;
        let bytes = extension.encode();
        let digest = bundle::digest(&bytes);
        let copy = self.approvals().join(COPIES).join(&digest);
        if read_own(&copy, bundle::MOST_COPY).ok().as_ref() != Some(&bytes) {
            replace(&copy, &bytes, 0o400).context("save the approved copy")?;
        }
        let record = serde_json::to_vec(&Record {
            version: VERSION,
            kind,
            name: name.to_string(),
            digest,
        })?;
        replace(&self.record(kind, name), &record, 0o600).context("save the approval")?;
        self.sweep();
        match self.saved(kind, name)? {
            Some(own) if own.0 == *extension => Ok(own),
            _ => bail!("the approval was not kept"),
        }
    }

    /// Forgets a yes. Says whether there was one.
    pub fn revoke(&self, kind: Kind, name: &str) -> anyhow::Result<bool> {
        if !bundle::is_name(name) || !self.approvals().exists() {
            return Ok(false);
        }
        let _lock = self.lock()?;
        let record = self.record(kind, name);
        match std::fs::remove_file(&record) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err).context("remove the approval"),
        }
        sync_folder(&record)?;
        self.sweep();
        Ok(true)
    }

    fn approvals(&self) -> PathBuf {
        self.home.join(APPROVALS)
    }

    fn record(&self, kind: Kind, name: &str) -> PathBuf {
        let file = format!("{}.{name}.json", kind.word());
        self.approvals().join(RECORDS).join(file)
    }

    /// The folders that the person made, by kind and name.
    fn sources(&self, problems: &mut Vec<String>) -> Vec<(Kind, String)> {
        let root = self.home.join(SOURCES);
        for name in names(&root, problems) {
            if Kind::of(&name).is_none() && root.join(&name).is_dir() {
                problems.push(format!(
                    "{SOURCES}/{name} is not looked at: an extension goes into {SOURCES}/panel, \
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

    /// What the person approved under this name. `None` if they did not, and an error if there is
    /// a record or a copy that cannot be relied on, which is no approval either.
    fn saved(&self, kind: Kind, name: &str) -> anyhow::Result<Option<Approved>> {
        let record = self.record(kind, name);
        if record
            .symlink_metadata()
            .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
        {
            return Ok(None);
        }
        self.guarded()?;
        let bytes = read_own(&record, MOST_RECORD).context("its record")?;
        let own: Record = serde_json::from_slice(&bytes).context("its record is damaged")?;
        ensure!(
            own.version == VERSION,
            "its record is of another version of Skel"
        );
        ensure!(
            own.kind == kind && own.name == name,
            "its record is that of another extension"
        );
        // It becomes the name of a file.
        let hex = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        ensure!(
            own.digest.len() == 64 && own.digest.chars().all(hex),
            "its record is damaged"
        );
        let copy = self.approvals().join(COPIES).join(&own.digest);
        let bytes = read_own(&copy, bundle::MOST_COPY).context("the approved copy")?;
        ensure!(
            bundle::digest(&bytes) == own.digest,
            "the approved copy was changed"
        );
        let extension = Extension::decode(&bytes).context("the approved copy cannot be read")?;
        ensure!(
            extension.kind() == kind && extension.name() == name,
            "the approved copy is that of another extension"
        );
        Ok(Some(Approved(extension)))
    }

    /// Fails if another user of this machine could have put an approval here.
    fn guarded(&self) -> anyhow::Result<()> {
        let approvals = self.approvals();
        for folder in [
            &self.home,
            &approvals,
            &approvals.join(COPIES),
            &approvals.join(RECORDS),
        ] {
            let shown = folder.display();
            let own = folder.symlink_metadata();
            let own = own.with_context(|| shown.to_string())?;
            ensure!(own.is_dir(), "{shown} is not a folder");
            only_ours(&own).with_context(|| shown.to_string())?;
        }
        Ok(())
    }

    /// Lets one process write here at a time, and makes the folders if they are not there.
    fn lock(&self) -> anyhow::Result<File> {
        let approvals = self.approvals();
        for folder in [
            &approvals,
            &approvals.join(COPIES),
            &approvals.join(RECORDS),
        ] {
            let mut own = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut own, 0o700);
            match own.create(folder) {
                Ok(()) => sync_folder(folder)?,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err).with_context(|| folder.display().to_string()),
            }
        }
        self.guarded()?;
        let mut own = std::fs::OpenOptions::new();
        own.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            own.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let file = own
            .open(approvals.join("lock"))
            .context("lock the approvals")?;
        let until = Instant::now() + PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => bail!("another Skel is writing the approvals"),
                Err(TryLockError::Error(err)) => return Err(err).context("lock the approvals"),
            }
        }
    }

    /// Removes the copies that no record names, and what a crash left half written. Whoever calls
    /// it has the lock. What cannot be removed does no harm: only a record makes a copy count.
    fn sweep(&self) {
        let approvals = self.approvals();
        let (copies, records) = (approvals.join(COPIES), approvals.join(RECORDS));
        let (Ok(copies), Ok(records)) = (std::fs::read_dir(copies), std::fs::read_dir(records))
        else {
            return;
        };
        let mut named = BTreeSet::new();
        for record in records.flatten() {
            if is_half_written(&record.file_name()) {
                let _ = std::fs::remove_file(record.path());
            } else if let Ok(bytes) = read_own(&record.path(), MOST_RECORD)
                && let Ok(own) = serde_json::from_slice::<Record>(&bytes)
            {
                named.insert(own.digest);
            }
        }
        for copy in copies.flatten() {
            if !copy
                .file_name()
                .to_str()
                .is_some_and(|name| named.contains(name))
            {
                let _ = std::fs::remove_file(copy.path());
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
        problems.push(format!("{shown} is a link, and is not followed"));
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

/// Reads a file of at most `most` bytes that only this user can have written.
fn read_own(path: &Path, most: u64) -> anyhow::Result<Vec<u8>> {
    let file = bundle::open(path)?;
    let own = file.metadata()?;
    ensure!(own.is_file(), "not a file");
    only_ours(&own)?;
    let mut bytes = vec![];
    file.take(most + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= most, "too large");
    Ok(bytes)
}

#[cfg(unix)]
fn only_ours(own: &std::fs::Metadata) -> anyhow::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    // SAFETY: it only reads who this process runs as.
    let me = unsafe { libc::geteuid() };
    ensure!(own.uid() == me, "it belongs to another user");
    ensure!(
        own.mode() & 0o022 == 0,
        "others on this machine can write to it. Take that away with chmod go-w"
    );
    Ok(())
}

/// Nobody can approve anything on such a system: see `person` in `extensions.rs`.
#[cfg(not(unix))]
fn only_ours(_own: &std::fs::Metadata) -> anyhow::Result<()> {
    bail!("extensions are not supported on this system")
}

/// Puts a file of `bytes` at `path`, whole and on disk, or leaves what is there.
fn replace(path: &Path, bytes: &[u8], mode: u32) -> anyhow::Result<()> {
    let folder = path.parent().context("a file without a folder")?;
    let mut own = tempfile::Builder::new();
    let mut own = own.prefix(HALF_WRITTEN).tempfile_in(folder)?;
    own.write_all(bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(mode);
        own.as_file().set_permissions(mode)?;
    }
    #[cfg(not(unix))]
    let _ = mode;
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
