//! `skel sessions`: what was asked here before, the last used first, and what of it runs now.
use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use anyhow::Context;
use chrono::Utc;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::OPENAI_PROVIDER_ID;
use codex_core_api::SessionSource;
use codex_core_api::SqliteConfig;
use codex_core_api::ThreadId;
use codex_rollout::RolloutConfig;
use codex_thread_store::ListThreadsParams;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::LocalThreadStoreConfig;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::SortDirection;
use codex_thread_store::StoredThread;
use codex_thread_store::ThreadSortKey;
use codex_thread_store::ThreadStore;
use skel_events::window::Confirms;
use skel_tui::Runs;
use skel_tui::Saved;

use crate::config;
use crate::detach;

/// The saved sessions of a folder, or of all.
pub struct Found {
    /// The last used first, each with the profile it says it has.
    pub saved: Vec<(StoredThread, Option<String>)>,
    /// There are older ones.
    pub more: bool,
    running: Vec<detach::Runs>,
    silent: Vec<ThreadId>,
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

/// At most `most` of the sessions of `folder` and `profile`, where those are named.
pub async fn find(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<&str>,
    most: usize,
) -> anyhow::Result<Found> {
    Ok(search(home, folder, profile, most).await?.0)
}

/// The session of `folder` that was last used, whatever its profile, and the profile it says it has.
/// One that was left with only a draft in it is in no file, and counts by when it was left.
pub async fn last(
    home: &AbsolutePathBuf,
    folder: &Path,
) -> anyhow::Result<Option<(ThreadId, Option<String>)>> {
    let (found, store) = search(home, Some(folder), None, 1).await?;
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

async fn search(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<&str>,
    most: usize,
) -> anyhow::Result<(Found, LocalThreadStore)> {
    let (running, silent) = detach::running(home).await?;
    let config = RolloutConfig {
        codex_home: home.to_path_buf(),
        sqlite: SqliteConfig::from_sqlite_home_with_nfs_enforcement(home.clone(), false),
        cwd: home.to_path_buf(),
        model_provider_id: OPENAI_PROVIDER_ID.into(),
        generate_memories: false,
    };
    let db = codex_rollout::state_db::get_state_db(&config).await;
    let store = LocalThreadStore::new(LocalThreadStoreConfig::from_config(&config), db);

    let mut found: Vec<(StoredThread, Option<String>)> = vec![];
    let mut cursor = None;
    loop {
        let page = store
            .list_threads(ListThreadsParams {
                included_thread_ids: None,
                // Few of a page may have the profile that is wanted, and each page reads the folder.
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
        for saved in page.items {
            let own = profile_of(&saved).await;
            if profile.is_none() || profile == own.as_deref() {
                found.push((saved, own));
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() || found.len() >= most {
            break;
        }
    }
    let more = cursor.is_some() || found.len() > most;
    found.truncate(most);
    let found = Found {
        saved: found,
        more,
        running,
        silent,
    };
    Ok((found, store))
}

pub async fn list(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
    profile: Option<String>,
    most: usize,
    via: Option<&str>,
) -> anyhow::Result<()> {
    let resolve = |folder: &Path| {
        folder
            .canonicalize()
            .with_context(|| format!("resolve {}", folder.display()))
    };
    let folder = folder.map(resolve).transpose()?;
    // A command that comes back from here names every other folder.
    let here = std::env::current_dir().and_then(|here| here.canonicalize());
    let named = folder.as_deref() != here.ok().as_deref();
    let (found, store) = search(home, folder.as_deref(), profile.as_deref(), most).await?;
    let more = found.more;
    let mut rows = vec![];
    let mut old = vec![];
    // Each profile on the list, and the provider that its session has.
    let mut listed = BTreeSet::new();
    for own in &found.running {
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
    rows.extend(saved.map(|(saved, profile)| Saved {
        runs: found.state(home, &saved.thread_id),
        id: saved.thread_id.to_string(),
        asked: saved.preview,
        profile,
        folder: named.then_some(saved.cwd),
        ago: (now - saved.recency_at).to_std().unwrap_or_default(),
        via: via.map(Into::into),
    }));

    let mut hints: Vec<String> = vec![];
    // What a command on the list lacks, which nobody may miss.
    let mut needs: Vec<String> = vec![];
    if rows.iter().any(|row| row.runs == Some(Runs::Away)) {
        let on = via.map(|host| format!(" --ssh {}", skel_tui::quoted(host)));
        let on = on.unwrap_or_default();
        hints.push(format!("skel{on} stop ID ends a running one"));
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
        hints.push("--all shows other folders".into());
    }
    if more {
        hints.push(format!(
            "--most {} shows older ones",
            most.saturating_mul(2)
        ));
    }
    let title = match &folder {
        Some(folder) => format!("Sessions in {}, the last used first", folder.display()),
        None => "All sessions, the last used first".into(),
    };
    // Over SSH the far side has no terminal, but the person does.
    if via.is_some() {
        needs.append(&mut hints);
    }
    let text = if !rows.is_empty() {
        skel_tui::sessions(&title, &rows, &needs, &hints)
    } else if folder.is_some() {
        "no saved session in this folder; --all shows those of every folder\n".into()
    } else {
        "no saved session\n".into()
    };
    match std::io::stdout().write_all(text.as_bytes()) {
        // `skel sessions | head`
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        done => Ok(done?),
    }
}

async fn profile_of(saved: &StoredThread) -> Option<String> {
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
