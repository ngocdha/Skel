use crate::LogQuery;
use crate::SqliteConfig;
use crate::StateRuntime;
use crate::runtime::test_support::test_thread_metadata;
use crate::runtime::test_support::unique_temp_dir;
use codex_protocol::ThreadId;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;
use std::path::Path;
use std::sync::Arc;

async fn start(home: &Path) -> (SqliteConfig, Arc<StateRuntime>) {
    let sqlite = SqliteConfig::new_for_testing(home.abs());
    let runtime = StateRuntime::init(sqlite.clone(), "test-provider".to_string())
        .await
        .expect("the state database is enough to start");
    (sqlite, runtime)
}

fn databases(home: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".sqlite"))
        .collect();
    names.sort();
    names
}

/// What a session does without using a store leaves the home with the state database alone.
#[tokio::test]
async fn a_new_home_holds_only_the_state_database() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let (_, runtime) = start(&home).await;
    let thread_id = ThreadId::new();
    let metadata = test_thread_metadata(&home, thread_id, home.clone());
    runtime.upsert_thread(&metadata).await?;
    assert!(
        runtime
            .memories()
            .mark_thread_memory_mode_polluted(thread_id)
            .await?
    );
    assert_eq!(
        runtime
            .memories()
            .record_stage1_output_usage(&[thread_id])
            .await?,
        0
    );
    runtime.clear_all_memory_data().await?;
    assert_eq!(runtime.thread_data_error().await, None);
    assert_eq!(runtime.delete_thread(thread_id).await?, 1);
    assert_eq!(databases(&home), ["state_5.sqlite"]);
    assert!(runtime.logs_reclamation.get().is_none());

    // A closed runtime does not open what it never needed, or start its upkeep.
    runtime.close().await;
    assert!(runtime.max_log_id(&LogQuery::default()).await.is_err());
    assert!(matches!(runtime.logs_reclamation.get(), Some(None)));
    assert!(
        runtime
            .thread_goals()
            .get_thread_goal(thread_id)
            .await
            .is_err()
    );
    assert_eq!(databases(&home), ["state_5.sqlite"]);
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}

#[tokio::test]
async fn the_first_use_of_a_store_creates_its_database_alone() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let (_, runtime) = start(&home).await;
    let thread_id = ThreadId::new();

    runtime.thread_goals().get_thread_goal(thread_id).await?;
    let mut expected = vec!["goals_1.sqlite", "state_5.sqlite"];
    assert_eq!(databases(&home), expected);

    runtime
        .memories()
        .list_stage1_outputs_for_global(/*n*/ 1)
        .await?;
    expected.insert(1, "memories_1.sqlite");
    assert_eq!(databases(&home), expected);

    runtime
        .thread_queue()
        .enqueue(thread_id, r#"{"n":1}"#)
        .await?;
    expected.insert(2, "queue_1.sqlite");
    assert_eq!(databases(&home), expected);

    assert!(runtime.logs_reclamation.get().is_none());
    runtime.max_log_id(&LogQuery::default()).await?;
    expected.insert(1, "logs_2.sqlite");
    assert_eq!(databases(&home), expected);
    assert!(runtime.logs_reclamation.get().is_some());

    runtime.close().await;
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}

#[tokio::test]
async fn a_database_that_cannot_open_costs_only_its_own_store() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let paths = SqliteConfig::new_for_testing(home.as_path().abs());
    let broken = [
        paths.logs_db_path(),
        paths.goals_db_path(),
        paths.memories_db_path(),
        paths.memories_v2_db_path(),
        paths.queue_db_path(),
    ];
    for path in &broken {
        std::fs::create_dir_all(path)?;
    }
    let (sqlite, runtime) = start(&home).await;
    let thread_id = ThreadId::new();
    let metadata = test_thread_metadata(&home, thread_id, home.clone());
    runtime.upsert_thread(&metadata).await?;
    assert!(runtime.get_thread(thread_id).await?.is_some());
    assert!(runtime.max_log_id(&LogQuery::default()).await.is_err());
    // Its rows may be in there, so the thread is not reported as deleted.
    assert!(runtime.thread_data_error().await.is_some());
    assert!(runtime.delete_thread(thread_id).await.is_err());
    assert!(runtime.get_thread(thread_id).await?.is_some());

    // The next use after the fault is gone succeeds without a restart.
    let queue = runtime.thread_queue();
    assert!(queue.enqueue(thread_id, "{}").await.is_err());
    std::fs::remove_dir(sqlite.queue_db_path())?;
    queue.enqueue(thread_id, "{}").await?;

    runtime.close().await;
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}

/// Rows that an earlier version left are still deleted with their thread.
#[tokio::test]
async fn deleting_a_thread_cleans_databases_already_in_the_home() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let (_, runtime) = start(&home).await;
    let thread_id = ThreadId::new();
    let metadata = test_thread_metadata(&home, thread_id, home.clone());
    runtime.upsert_thread(&metadata).await?;
    runtime.thread_queue().enqueue(thread_id, "{}").await?;
    runtime.close().await;

    let (_, runtime) = start(&home).await;
    runtime.delete_thread(thread_id).await?;
    assert_eq!(
        runtime
            .thread_queue()
            .list_page(thread_id, /*offset*/ 0, /*limit*/ 10)
            .await?,
        Vec::new()
    );
    runtime.close().await;
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}

/// The mark lives in the state database, so a fault in the memories must not lose it.
#[tokio::test]
async fn a_thread_is_marked_polluted_while_the_memories_cannot_open() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let (sqlite, runtime) = start(&home).await;
    let thread_id = ThreadId::new();
    let metadata = test_thread_metadata(&home, thread_id, home.clone());
    runtime.upsert_thread(&metadata).await?;
    std::fs::create_dir(sqlite.memories_db_path())?;

    let marked = runtime
        .memories()
        .mark_thread_memory_mode_polluted(thread_id)
        .await;
    assert!(marked.is_err());
    assert_eq!(
        runtime.get_thread_memory_mode(thread_id).await?.as_deref(),
        Some("polluted")
    );
    runtime.close().await;
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}

#[tokio::test]
async fn tasks_that_first_use_a_store_together_share_one_database() -> anyhow::Result<()> {
    let home = unique_temp_dir();
    let (_, runtime) = start(&home).await;
    let thread_id = ThreadId::new();
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let runtime = Arc::clone(&runtime);
            tokio::spawn(async move {
                runtime.max_log_id(&LogQuery::default()).await?;
                runtime.thread_queue().enqueue(thread_id, "{}").await
            })
        })
        .collect();
    for task in tasks {
        task.await??;
    }
    let queued = runtime
        .thread_queue()
        .list_page(thread_id, /*offset*/ 0, /*limit*/ 10)
        .await?;
    assert_eq!(queued.len(), 8);
    runtime.close().await;
    tokio::fs::remove_dir_all(home).await?;
    Ok(())
}
