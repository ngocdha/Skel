//! `skel sessions`: what was asked here before, the last used first, and what of it runs now.
//! With `--find`, those of them that say some words.
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use chrono::Utc;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::OPENAI_PROVIDER_ID;
use codex_core_api::SessionSource;
use codex_core_api::SqliteConfig;
use codex_core_api::ThreadId;
use codex_rollout::RolloutConfig;
use codex_state::PINNED_THREAD_SECTION_ID;
use codex_thread_store::ListThreadsParams;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::LocalThreadStoreConfig;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::SearchThreadsParams;
use codex_thread_store::SortDirection;
use codex_thread_store::StoredThread;
use codex_thread_store::ThreadSortKey;
use codex_thread_store::ThreadStore;
use skel_events::Kept;
use skel_events::past::Saying;
use skel_events::window::Confirms;
use skel_events::window::Listed;
use skel_tui::Mention;
use skel_tui::Runs;
use skel_tui::Saved;

use crate::config;
use crate::detach;
use crate::export;
use crate::prune;

/// Which sessions to list.
#[derive(Debug, clap::Args, PartialEq, Eq)]
pub struct Which {
    /// Show the sessions of every folder.
    #[arg(long)]
    pub all: bool,
    /// Show at most COUNT sessions.
    #[arg(long, value_name = "COUNT", default_value_t = 20)]
    pub most: usize,
    /// Only show sessions in which you or the model wrote TEXT, in upper or lower case, with the
    /// place.
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    pub find: Option<String>,
}

/// What to do with the saved sessions. Without one they are listed.
#[derive(Debug, clap::Subcommand, PartialEq, Eq)]
pub enum Command {
    /// List the sessions. This is the default.
    List(#[command(flatten)] Which),
    #[command(flatten)]
    Here(Here),
}

/// What is only done on the machine that has the sessions.
#[derive(Debug, clap::Subcommand, PartialEq, Eq)]
pub enum Here {
    /// Remove old sessions, files that ended sessions left behind, and worktrees that no session
    /// needs. This only shows what it would remove, unless you add --apply.
    Prune(#[command(flatten)] prune::Options),
    /// Export a session: its changes as a patch, the conversation as Markdown or ATIF, or its record
    /// for a bug report.
    Export(#[command(flatten)] export::Options),
}

impl Here {
    pub async fn run(self, home: &AbsolutePathBuf, folder: &Path) -> anyhow::Result<()> {
        match self {
            Self::Prune(options) => prune::run(home, folder, &options).await,
            Self::Export(options) => export::run(home, &options).await,
        }
    }
}

/// The saved sessions of a folder, or of all.
pub struct Found {
    /// The last used first, each with the profile it says it has.
    pub saved: Vec<(StoredThread, Option<String>)>,
    /// There are older ones.
    pub more: bool,
    /// Those that run in a process of their own, whatever their folder.
    pub running: Vec<detach::Runs>,
    /// Those whose process gives no answer.
    pub silent: Vec<ThreadId>,
    /// Where each says the words it was looked for by.
    says: HashMap<ThreadId, String>,
}

impl Found {
    /// Whether and how another process has this session now.
    pub fn state(&self, home: &Path, thread: &ThreadId) -> Option<Runs> {
        match self.running.iter().find(|own| own.thread == *thread) {
            Some(own) if !own.attached => Some(Runs::Away),
            Some(_) => Some(Runs::Shown),
            None if self.silent.contains(thread) => Some(Runs::Silent),
            None => open(home, thread).then_some(Runs::Open),
        }
    }
}

impl Found {
    /// As the desktop window has them, each with where it says the words.
    pub fn listed(&self, home: &Path) -> impl Iterator<Item = (Listed, Option<String>)> {
        self.saved.iter().map(|(saved, profile)| {
            let busy = self.state(home, &saved.thread_id).is_some();
            let own = listed_as((saved.clone(), profile.clone()), busy);
            (own, self.says.get(&saved.thread_id).cloned())
        })
    }
}

/// A saved session with its profile, as the window has it in a list.
pub fn listed_as((saved, profile): (StoredThread, Option<String>), busy: bool) -> Listed {
    let section = saved.section.as_ref();
    Listed {
        id: saved.thread_id.to_string(),
        asked: saved.preview,
        name: saved.name.filter(|name| !name.trim().is_empty()),
        pinned: section.is_some_and(|own| own.id == PINNED_THREAD_SECTION_ID),
        profile,
        folder: saved.cwd,
        used: u64::try_from(saved.recency_at.timestamp()).unwrap_or_default(),
        busy,
    }
}

/// The sessions that say `words`, for the desktop window. It gives up after a while, as every file has
/// to be read for this.
pub async fn saying(home: &AbsolutePathBuf, words: &str) -> anyhow::Result<Saying> {
    const MOST: usize = 50;
    const WAIT: Duration = Duration::from_secs(10);
    let mut saying = Saying {
        words: words.into(),
        ..Saying::default()
    };
    if words.trim().is_empty() {
        return Ok(saying);
    }
    match tokio::time::timeout(WAIT, search(home, None, None, MOST, Some(words))).await {
        Ok(found) => {
            let (found, _) = found?;
            let all = found.listed(home);
            saying.sessions = all
                .map(|(own, around)| (own, around.unwrap_or_default()))
                .collect();
            saying.cut = found.more;
        }
        Err(_) => saying.cut = true,
    }
    Ok(saying)
}

/// At most `most` of the sessions of `folder` and `profile`, where those are named.
pub async fn find(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<&str>,
    most: usize,
) -> anyhow::Result<Found> {
    Ok(search(home, folder, profile, most, None).await?.0)
}

/// A session in a terminal that can give way to another one of its folder.
pub struct Gives<'a> {
    pub home: &'a AbsolutePathBuf,
    pub folder: &'a Path,
    pub thread: ThreadId,
    pub profile: &'a str,
    /// It is read-only, or has ceilings of its own, which the next one has to keep.
    pub held: bool,
    /// One of them is in money, which only a profile with a price can keep.
    pub spends: bool,
}

/// The others that `own` can give way to, the last used first, each that it cannot with the reason.
pub async fn beside(own: &Gives<'_>) -> anyhow::Result<Vec<Kept>> {
    const MOST: usize = 200;
    let found = find(own.home, Some(own.folder), None, MOST + 1).await?;
    let now = Utc::now();
    let mut kept = vec![];
    for (saved, recorded) in &found.saved {
        if saved.thread_id == own.thread {
            continue;
        }
        let state = found.state(own.home, &saved.thread_id);
        // One that runs may have been resumed under another name, which is then the one to ask by.
        let runs = found.running.iter().find(|r| r.thread == saved.thread_id);
        let profile = runs.map(|runs| runs.profile.clone()).or(recorded.clone());
        let meta = match &saved.rollout_path {
            Some(path) => codex_rollout::read_session_meta_line(path).await.ok(),
            None => None,
        };
        let route = meta.and_then(|meta| meta.meta.route);
        let codex = route.and_then(|route| crate::route::has_codex_tools(&route)) == Some(true);
        let blocked = match &profile {
            Some(profile) => own.blocked(saved, profile, state),
            None => Some("its record names no profile"),
        };
        let name = saved.name.clone();
        let name = name.filter(|name| !name.trim().is_empty());
        let ago = (now - saved.recency_at).num_seconds();
        kept.push(Kept {
            id: saved.thread_id.to_string(),
            asked: in_a_row(&name.unwrap_or_else(|| saved.preview.clone())),
            profile: profile.unwrap_or_default(),
            ago: u64::try_from(ago).unwrap_or_default(),
            runs: state == Some(Runs::Away),
            codex,
            blocked: blocked.map(Into::into),
        });
    }
    kept.truncate(MOST);
    Ok(kept)
}

/// What was asked, as a row shows it and words are looked for in it: one space between two words, and
/// not all of a file that was pasted.
fn in_a_row(asked: &str) -> String {
    const MOST: usize = 2_000;
    let asked: String = asked.chars().take(MOST).collect();
    let words: Vec<&str> = asked.split_whitespace().collect();
    words.join(" ")
}

impl Gives<'_> {
    /// Why this session cannot give way to `saved`, as far as that is known without opening it.
    fn blocked(
        &self,
        saved: &StoredThread,
        profile: &str,
        state: Option<Runs>,
    ) -> Option<&'static str> {
        match state {
            Some(Runs::Open | Runs::Shown) => return Some("open elsewhere; close it there first"),
            Some(Runs::Silent) => return Some("running, but not responding"),
            // It goes on as it was started, so nothing could hold it back.
            Some(Runs::Away) if self.held => {
                return Some("in the background, where your limits would not apply");
            }
            Some(Runs::Away) | None => {}
        }
        // Nobody looked at that account for this, so nothing may say that they did.
        if config::confirms(&saved.model_provider) != Confirms::Nothing {
            return Some("needs a --verified option");
        }
        let Ok(name) = profile.parse() else {
            return Some("its record names no profile");
        };
        // One that runs has read its own, and has its own price.
        if state.is_some() {
            return None;
        }
        if config::has_profile(self.home, &name).is_err() {
            return Some("its profile is gone");
        }
        (self.spends && profile != self.profile)
            .then_some("another profile, which --max-spend may not fit")
    }
}

/// The session of `folder` that was last used, whatever its profile, and the profile it says it has.
/// One that was left with only a draft in it is in no file, and counts by when it was left.
pub async fn last(
    home: &AbsolutePathBuf,
    folder: &Path,
) -> anyhow::Result<Option<(ThreadId, Option<String>)>> {
    let (found, store) = search(home, Some(folder), None, 1, None).await?;
    let saved = found.saved.first().map(|(saved, profile)| {
        let used = u64::try_from(saved.recency_at.timestamp()).unwrap_or_default();
        // One that runs may have been resumed under another name, which is then the one to ask by.
        let runs = found
            .running
            .iter()
            .find(|own| own.thread == saved.thread_id);
        let profile = runs.map(|own| own.profile.clone()).or(profile.clone());
        (used, saved.thread_id, profile)
    });
    let mut draft: Option<(u64, ThreadId, Option<String>)> = None;
    for own in &found.running {
        if own.cwd != folder || own.attached || draft.as_ref().is_some_and(|d| own.used < d.0) {
            continue;
        }
        let params = ReadThreadParams {
            thread_id: own.thread,
            include_archived: false,
            include_history: false,
        };
        if store.read_thread(params).await.is_err() {
            draft = Some((own.used, own.thread, Some(own.profile.clone())));
        }
    }
    let last = match (saved, draft) {
        (Some(saved), Some(draft)) if draft.0 >= saved.0 => Some(draft),
        (saved, draft) => saved.or(draft),
    };
    Ok(last.map(|(_, thread_id, profile)| (thread_id, profile)))
}

/// The profile on record for `thread`: the one it runs with now, or the one its file names.
pub async fn recorded(home: &Path, thread: ThreadId) -> anyhow::Result<Option<String>> {
    let (running, _) = detach::running(home).await?;
    if let Some(own) = running.into_iter().find(|own| own.thread == thread) {
        return Ok(Some(own.profile));
    }
    let id = thread.to_string();
    let Some(path) = codex_rollout::find_thread_path_by_id_str(home, &id, None).await? else {
        return Ok(None);
    };
    let meta = codex_rollout::read_session_meta_line(&path).await?;
    Ok(meta.meta.route.map(|route| route.profile))
}

/// Where the sessions of `home` are saved.
pub fn saved_in(home: &AbsolutePathBuf) -> RolloutConfig {
    RolloutConfig {
        codex_home: home.to_path_buf(),
        sqlite: SqliteConfig::from_sqlite_home_with_nfs_enforcement(home.clone(), false),
        cwd: home.to_path_buf(),
        model_provider_id: OPENAI_PROVIDER_ID.into(),
        generate_memories: false,
    }
}

/// With `words`, only the sessions in which the person or the model said them.
async fn search(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<&str>,
    most: usize,
    words: Option<&str>,
) -> anyhow::Result<(Found, LocalThreadStore)> {
    let (running, silent) = detach::running(home).await?;
    let config = saved_in(home);
    // The search would go by the index alone, which a session can be missing from: one that was
    // copied here, or whose row could not be written. The files are the truth, as for the list.
    let db = match words {
        Some(_) => None,
        None => codex_rollout::state_db::get_state_db(&config).await,
    };
    let store = LocalThreadStore::new(LocalThreadStoreConfig::from_config(&config), db);

    let mut found: Vec<(StoredThread, Option<String>)> = vec![];
    let mut says = HashMap::new();
    let mut cursor = None;
    for nth in 0.. {
        let (page, next) = match words {
            Some(words) => said(&store, words, folder, most, cursor, nth).await?,
            None => {
                let page = store
                    .list_threads(ListThreadsParams {
                        included_thread_ids: None,
                        // Few of a page may have the profile that is wanted, and each page reads
                        // the folder.
                        page_size: match &profile {
                            Some(_) => 200,
                            None => most.clamp(1, 200),
                        },
                        cursor,
                        sort_key: ThreadSortKey::RecencyAt,
                        sort_direction: SortDirection::Desc,
                        allowed_sources: vec![SessionSource::Exec],
                        model_providers: Some(vec![]),
                        cwd_filters: folder.map(|folder| vec![folder.to_path_buf()]),
                        section: None,
                        project_id: None,
                        archived: false,
                        search_term: None,
                        relation_filter: None,
                        use_state_db_only: false,
                    })
                    .await?;
                let all = page.items.into_iter().map(|saved| (saved, None));
                (all.collect(), page.next_cursor)
            }
        };
        for (saved, around) in page {
            let own = profile_of(&saved).await;
            if profile.is_none() || profile == own.as_deref() {
                says.extend(around.map(|around| (saved.thread_id, around)));
                found.push((saved, own));
            }
        }
        cursor = next;
        // What the search leaves out is not in its pages, so only one found more says that there
        // are older ones.
        let enough = most.saturating_add(usize::from(words.is_some()));
        if cursor.is_none() || found.len() >= enough {
            break;
        }
    }
    let more = found.len() > most || (cursor.is_some() && words.is_none());
    found.truncate(most);
    let found = Found {
        saved: found,
        more,
        running,
        silent,
        says,
    };
    Ok((found, store))
}

/// A page of sessions, each with where it says the words it was looked for by, and where the
/// next page begins.
type Page = (Vec<(StoredThread, Option<String>)>, Option<String>);

/// The `nth` page of the sessions in which the person or the model said `words`, in any case.
/// The search knows no folder and no profile, so those of other folders are taken out here, and
/// a page can come back with less than was asked for, or nothing, before the last one.
async fn said(
    store: &LocalThreadStore,
    words: &str,
    folder: Option<&Path>,
    most: usize,
    cursor: Option<String>,
    nth: u32,
) -> anyhow::Result<Page> {
    // One more than was asked for says whether there are older ones. Each page looks through
    // every session again, so where most of a page was not wanted the next is four times as long.
    let size = most.saturating_add(1).clamp(1, 200);
    let size = size.saturating_mul(4_usize.saturating_pow(nth)).min(3_200);
    let page = store
        .search_threads(SearchThreadsParams {
            include_attached_threads: false,
            account: None,
            page_size: size,
            cursor,
            sort_key: ThreadSortKey::RecencyAt,
            sort_direction: SortDirection::Desc,
            allowed_sources: vec![SessionSource::Exec],
            source_kinds: None,
            archived: false,
            search_term: words.to_string(),
        })
        .await?;
    let here = |cwd: &Path| {
        folder.is_none_or(|folder| codex_rollout::matches_cwd_filters(cwd, &[folder.into()]))
    };
    let found = page.items.into_iter().filter(|one| here(&one.thread.cwd));
    let found = found.map(|one| (one.thread, Some(one.snippet)));
    Ok((found.collect(), page.next_cursor))
}

pub async fn list(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<String>,
    most: usize,
    words: Option<&str>,
    via: Option<&str>,
) -> anyhow::Result<()> {
    let text = listed(home, folder, profile, most, words, via).await?;
    match std::io::stdout().write_all(text.as_bytes()) {
        // `skel sessions | head`
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        done => Ok(done?),
    }
}

/// What `skel sessions` prints.
async fn listed(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<String>,
    most: usize,
    words: Option<&str>,
    via: Option<&str>,
) -> anyhow::Result<String> {
    wanted(most, words)?;
    let resolve = |folder: &Path| {
        folder
            .canonicalize()
            .with_context(|| format!("resolve {}", folder.display()))
    };
    let folder = folder.map(resolve).transpose()?;
    // A command that comes back from here names every other folder.
    let here = std::env::current_dir().and_then(|here| here.canonicalize());
    let named = folder.as_deref() != here.ok().as_deref();
    let (found, store) = search(home, folder.as_deref(), profile.as_deref(), most, words).await?;
    let more = found.more;
    let mut rows = vec![];
    let mut old = vec![];
    // Each profile on the list, and the provider that its session has.
    let mut listed = BTreeSet::new();
    // One that is in no file says nothing yet, and an old one that says the words was found.
    let running = found.running.iter().filter(|_| words.is_none());
    for own in running {
        let wanted = folder.as_ref().is_none_or(|folder| *folder == own.cwd)
            && profile
                .as_ref()
                .is_none_or(|profile| *profile == own.profile);
        if !wanted
            || found
                .saved
                .iter()
                .any(|(saved, _)| saved.thread_id == own.thread)
        {
            continue;
        }
        // An old one that still runs, or one with only a draft in it, which is in no file.
        let params = ReadThreadParams {
            thread_id: own.thread,
            include_archived: false,
            include_history: false,
        };
        listed.insert((own.profile.clone(), own.provider.clone()));
        match store.read_thread(params).await {
            Ok(saved) => old.push((saved, Some(own.profile.clone()))),
            Err(_) => rows.push(Saved {
                id: own.thread.to_string(),
                profile: Some(own.profile.clone()),
                folder: named.then(|| own.cwd.clone()),
                runs: found.state(home, &own.thread),
                via: via.map(Into::into),
                ..Saved::default()
            }),
        }
    }
    let now = Utc::now();
    let own = |(saved, profile): &(StoredThread, Option<String>)| {
        Some((profile.clone()?, saved.model_provider.clone()))
    };
    listed.extend(found.saved.iter().filter_map(own));
    let saved = found.saved.iter().chain(&old).cloned();
    rows.extend(saved.map(|(saved, profile)| {
        Saved {
            runs: found.state(home, &saved.thread_id),
            found: words
                .zip(found.says.get(&saved.thread_id))
                .map(|(words, around)| Mention {
                    words: words.into(),
                    around: around.clone(),
                }),
            id: saved.thread_id.to_string(),
            asked: saved.preview,
            profile,
            folder: named.then_some(saved.cwd),
            ago: (now - saved.recency_at).to_std().unwrap_or_default(),
            via: via.map(Into::into),
        }
    }));

    let mut hints: Vec<String> = vec![];
    // What a command on the list lacks, which nobody may miss.
    let mut needs: Vec<String> = vec![];
    if rows.iter().any(|row| row.runs == Some(Runs::Away)) {
        let on = via.map(|host| format!(" --ssh {}", skel_tui::quoted(host)));
        let on = on.unwrap_or_default();
        hints.push(format!("skel{on} stop ID ends a background session"));
    }
    // Nobody looked at the account for this list, so it says no such thing in their name.
    for (profile, provider) in listed {
        let option = match config::confirms(&provider) {
            Confirms::Nothing => continue,
            Confirms::ChatgptAccount => "--verified-chatgpt-account LABEL",
            Confirms::TeamCredits => "--verified-credits-disabled",
        };
        needs.push(format!("{profile} also needs {option}"));
    }
    if folder.is_some() {
        hints.push("--all includes other folders".into());
    }
    if more {
        hints.push(format!(
            "--most {} shows older ones",
            most.saturating_mul(2)
        ));
    }
    // The words as they are said back, on one row.
    let said = words.map(|words| format!("\"{}\"", skel_events::one_row(words)));
    let said = said.unwrap_or_default();
    let say = match words {
        Some(_) => format!(" that contain {said}"),
        None => String::new(),
    };
    let title = match &folder {
        Some(folder) => format!("Sessions in {}{say}, most recent first", folder.display()),
        None => format!("All sessions{say}, most recent first"),
    };
    // Over SSH the far side has no terminal, but the person does.
    if via.is_some() {
        needs.append(&mut hints);
    }
    let text = if !rows.is_empty() {
        skel_tui::sessions(&title, &rows, &needs, &hints)
    } else if words.is_some() && folder.is_some() {
        format!("no saved session in this folder contains {said}; --all searches every folder\n")
    } else if words.is_some() {
        format!("no saved session contains {said}\n")
    } else if folder.is_some() {
        "no saved session in this folder; --all lists those of every folder\n".into()
    } else {
        "no saved session\n".into()
    };
    Ok(text)
}

/// `--find` needs something to look for: the search has no answer for nothing.
pub fn wanted(most: usize, words: Option<&str>) -> anyhow::Result<()> {
    anyhow::ensure!(most > 0, "--most needs a number above 0");
    anyhow::ensure!(
        words.is_none_or(|words| !words.trim().is_empty()),
        "--find needs some text to look for"
    );
    Ok(())
}

/// The profile that a saved session says it has.
pub async fn profile_of(saved: &StoredThread) -> Option<String> {
    let meta = codex_rollout::read_session_meta_line(saved.rollout_path.as_ref()?).await;
    Some(meta.ok()?.meta.route?.profile)
}

/// Whether another process has the session now: a live one holds the lock beside its output.
fn open(home: &Path, thread: &ThreadId) -> bool {
    let lock = home
        .join(crate::SAVED_OUTPUT)
        .join(format!("{thread}.lock"));
    lock.exists() && codex_core_api::acquire_skel_output_lock(home, thread).is_none()
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
pub mod tests;
