//! What the person does with the saved sessions in the window's list: another name, a pin, out of the
//! list and back, or gone for good. Core's store does it, and keeps the names and the pins.

use std::path::Path;

use anyhow::Context;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::SessionSource;
use codex_core_api::ThreadId;
use codex_core_api::acquire_skel_output_lock;
use codex_state::PINNED_THREAD_SECTION_ID;
use codex_thread_store::ArchiveThreadParams;
use codex_thread_store::ListThreadsParams;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::LocalThreadStoreConfig;
use codex_thread_store::MoveThreadToSectionParams;
use codex_thread_store::ReadThreadParams;
use codex_thread_store::SortDirection;
use codex_thread_store::StoredThread;
use codex_thread_store::ThreadMetadataPatch;
use codex_thread_store::ThreadSortKey;
use codex_thread_store::ThreadStore;
use codex_thread_store::UpdateThreadMetadataParams;
use skel_events::one_row;
use skel_events::window::Down;
use skel_events::window::Tidy;

use super::listed_as;
use crate::prune;
use crate::sessions;

/// The most characters of a name.
const LONGEST: usize = 200;
/// The most that are pinned and listed for that alone.
const PINNED: usize = 100;

const BUSY: &str = "It is open. Close it first, here or where it is running";

/// The store with its database, which has the names and the pins. Without it the files would move and
/// the list would not know.
async fn store(home: &AbsolutePathBuf) -> anyhow::Result<LocalThreadStore> {
    let config = sessions::saved_in(home);
    let db = codex_rollout::state_db::try_init(&config).await;
    let db = db.context("could not open the session database")?;
    let config = LocalThreadStoreConfig::from_config(&config);
    Ok(LocalThreadStore::new(config, Some(db)))
}

/// The same for looking only, which never fails for a database that is not there.
async fn looks(home: &AbsolutePathBuf) -> LocalThreadStore {
    let config = sessions::saved_in(home);
    let db = codex_rollout::state_db::get_state_db(&config).await;
    LocalThreadStore::new(LocalThreadStoreConfig::from_config(&config), db)
}

fn params(archived: bool, most: usize, folder: Option<&Path>) -> ListThreadsParams {
    ListThreadsParams {
        included_thread_ids: None,
        page_size: most,
        cursor: None,
        sort_key: ThreadSortKey::RecencyAt,
        sort_direction: SortDirection::Desc,
        allowed_sources: vec![SessionSource::Exec],
        model_providers: Some(vec![]),
        cwd_filters: folder.map(|folder| vec![folder.to_path_buf()]),
        section: None,
        project_id: None,
        archived,
        search_term: None,
        relation_filter: None,
        use_state_db_only: false,
    }
}

async fn with_profiles(all: Vec<StoredThread>) -> Vec<(StoredThread, Option<String>)> {
    let mut found = vec![];
    for saved in all {
        let profile = sessions::profile_of(&saved).await;
        found.push((saved, profile));
    }
    found
}

/// The pinned sessions, however old they are.
pub async fn pinned(
    home: &AbsolutePathBuf,
    folder: Option<&Path>,
) -> Vec<(StoredThread, Option<String>)> {
    let mut wanted = params(/*archived*/ false, PINNED, folder);
    wanted.section = Some(Some(PINNED_THREAD_SECTION_ID.into()));
    wanted.sort_key = ThreadSortKey::SectionPosition;
    wanted.sort_direction = SortDirection::Asc;
    // Without a database there are none.
    match looks(home).await.list_threads(wanted).await {
        Ok(page) => with_profiles(page.items).await,
        Err(_) => vec![],
    }
}

/// Whether there is an archived session, as far as its folder says.
pub fn has_archived(home: &Path) -> bool {
    let folder = home.join(codex_rollout::ARCHIVED_SESSIONS_SUBDIR);
    let mut all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    all.any(|own| codex_rollout::rollout_id_from_path(&own.path()).is_some())
}

/// The archived sessions, the last used first.
pub async fn archived(home: &AbsolutePathBuf, most: usize) -> anyhow::Result<Down> {
    let store = looks(home).await;
    let mut wanted = params(/*archived*/ true, most.min(200), None);
    let mut all = vec![];
    let more = loop {
        let page = store.list_threads(wanted.clone()).await?;
        all.extend(page.items);
        wanted.cursor = page.next_cursor;
        if wanted.cursor.is_none() || all.len() >= most {
            break wanted.cursor.is_some() || all.len() > most;
        }
    };
    all.truncate(most);
    // None of them runs: an archived session cannot be resumed.
    let all = with_profiles(all).await.into_iter();
    let sessions = all.map(|own| listed_as(own, /*busy*/ false)).collect();
    Ok(Down::Archived { sessions, more })
}

pub async fn tidy(home: &AbsolutePathBuf, id: &str, what: &Tidy) -> anyhow::Result<()> {
    let thread_id = ThreadId::from_string(id).context("the window named no session")?;
    let store = store(home).await?;
    match what {
        Tidy::Rename(name) => {
            let name: String = one_row(name.trim()).chars().take(LONGEST).collect();
            let patch = ThreadMetadataPatch {
                name: Some(Some(name).filter(|name| !name.is_empty())),
                ..ThreadMetadataPatch::default()
            };
            let params = UpdateThreadMetadataParams {
                thread_id,
                patch,
                include_archived: true,
            };
            store.update_thread_metadata(params).await?;
            return Ok(());
        }
        Tidy::Pin(pinned) => {
            let section = pinned.then(|| PINNED_THREAD_SECTION_ID.to_owned());
            let params = MoveThreadToSectionParams {
                thread_id,
                section,
                before_thread_id: None,
            };
            return Ok(store.move_thread_to_section(params).await?);
        }
        Tidy::Archive | Tidy::Restore | Tidy::Delete => {}
    }
    let root = home.canonicalize()?;
    if let Some(name) = prune::linked(&root) {
        anyhow::bail!("{name} in the Skel home is a link to another folder");
    }
    if *what == Tidy::Delete {
        let params = ReadThreadParams {
            thread_id,
            include_archived: true,
            include_history: false,
        };
        let session = store.read_thread(params).await?;
        return prune::one(home, session).await;
    }
    // Held until the files are in their new place, so that nobody resumes it meanwhile.
    let _lock = acquire_skel_output_lock(&root, &thread_id).context(BUSY)?;
    let params = ArchiveThreadParams { thread_id };
    match what {
        Tidy::Archive => store.archive_thread(params).await?,
        _ => drop(store.unarchive_thread(params).await?),
    }
    Ok(())
}

#[cfg(test)]
#[path = "tidy_tests.rs"]
mod tests;
