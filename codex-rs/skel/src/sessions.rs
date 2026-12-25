//! `skel sessions`: what was asked here before, the last used first, and what of it runs now.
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
use skel_tui::Runs;
use skel_tui::Saved;

use crate::detach;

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
                cwd_filters: folder.clone().map(|folder| vec![folder]),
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
            if profile.is_none() || profile == own {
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

    let state = |thread: &ThreadId| match running.iter().find(|own| own.thread == *thread) {
        Some(own) if !own.attached => Some(Runs::Away),
        Some(_) => Some(Runs::Shown),
        None if silent.contains(thread) => Some(Runs::Silent),
        None => open(home, thread).then_some(Runs::Open),
    };
    let mut rows = vec![];
    for own in &running {
        let wanted = folder.as_ref().is_none_or(|folder| *folder == own.cwd)
            && profile
                .as_ref()
                .is_none_or(|profile| *profile == own.profile);
        if !wanted || found.iter().any(|(saved, _)| saved.thread_id == own.thread) {
            continue;
        }
        // An old one that still runs, or one with only a draft in it, which is in no file.
        let params = ReadThreadParams {
            thread_id: own.thread,
            include_archived: false,
            include_history: false,
        };
        match store.read_thread(params).await {
            Ok(saved) => found.push((saved, Some(own.profile.clone()))),
            Err(_) => rows.push(Saved {
                id: own.thread.to_string(),
                profile: Some(own.profile.clone()),
                folder: named.then(|| own.cwd.clone()),
                runs: state(&own.thread),
                via: via.map(Into::into),
                ..Saved::default()
            }),
        }
    }
    let now = Utc::now();
    rows.extend(found.into_iter().map(|(saved, profile)| Saved {
        id: saved.thread_id.to_string(),
        asked: saved.preview,
        profile,
        folder: named.then_some(saved.cwd),
        ago: (now - saved.recency_at).to_std().unwrap_or_default(),
        runs: state(&saved.thread_id),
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
    for (profile, option) in [
        ("chatgpt", "--verified-chatgpt-account LABEL"),
        ("claude", "--verified-team-credits-disabled"),
    ] {
        if rows
            .iter()
            .any(|row| row.profile.as_deref() == Some(profile))
        {
            needs.push(format!("{profile} also needs {option}"));
        }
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
