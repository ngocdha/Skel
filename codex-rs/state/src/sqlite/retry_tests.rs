//! Tests safe retries against real SQLite writer contention.

use super::SqliteWriteQueryExt;
use super::retry_on_busy;
use crate::SqliteConfig;
use crate::runtime::test_support::unique_temp_dir;
use anyhow::Context;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;
use sqlx::SqlitePool;
use sqlx::sqlite::SqlitePoolOptions;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::sync::mpsc;

async fn open_messages(sqlite: &SqliteConfig) -> anyhow::Result<SqlitePool> {
    let pool = sqlite.open_read_write_pool(&sqlite.state_db_path()).await?;
    sqlx::query("CREATE TABLE messages (id INTEGER PRIMARY KEY, body TEXT NOT NULL)")
        .execute(&pool)
        .await?;
    Ok(pool)
}

async fn messages(pool: &SqlitePool) -> anyhow::Result<Vec<(i64, String)>> {
    Ok(sqlx::query_as("SELECT id, body FROM messages ORDER BY id")
        .fetch_all(pool)
        .await?)
}

#[tokio::test]
#[expect(
    clippy::await_holding_invalid_type,
    reason = "Only this sequential retry closure owns these connections. The guards keep the real competing SQLite lock alive across attempts; no other task takes either guard."
)]
async fn retries_after_a_competing_writer_releases_its_lock() -> anyhow::Result<()> {
    let sqlite_home = unique_temp_dir();
    tokio::fs::create_dir_all(&sqlite_home).await?;
    let _cleanup = scopeguard::guard(sqlite_home.clone(), |sqlite_home| {
        let _ = std::fs::remove_dir_all(sqlite_home);
    });
    let sqlite = SqliteConfig::new_for_testing(sqlite_home.as_path().abs());
    let pool = open_messages(&sqlite).await?;
    let mut competing_writer = pool.acquire().await?;
    let mut writer = pool.acquire().await?;
    sqlx::query("PRAGMA busy_timeout=0")
        .execute(&mut *writer)
        .await?;
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut *competing_writer)
        .await?;
    let competing_writer = Mutex::new(competing_writer);
    let writer = Mutex::new(writer);

    retry_on_busy(|| async {
        let mut writer = writer.lock().await;
        let result = sqlx::query("INSERT INTO messages (body) VALUES ('saved once')")
            .execute(&mut **writer)
            .await;
        // Release the competing transaction only after SQLite actually rejected
        // the write. This cannot pass by racing the first attempt's busy wait.
        if result.is_err() {
            let mut competing_writer = competing_writer.lock().await;
            sqlx::query("ROLLBACK")
                .execute(&mut **competing_writer)
                .await?;
        }
        result.map_err(anyhow::Error::from)
    })
    .await?;

    assert_eq!(messages(&pool).await?, vec![(1, "saved once".to_string())]);
    drop(writer);
    drop(competing_writer);
    pool.close().await;
    Ok(())
}

/// A pool whose one connection never waits for a lock, and a signal for each attempt that ends.
fn impatient_writer(pool: &SqlitePool) -> (SqlitePool, mpsc::UnboundedReceiver<()>) {
    let (attempt_finished, finished) = mpsc::unbounded_channel();
    let writer = SqlitePoolOptions::new()
        .max_connections(/*max*/ 1)
        .after_release(move |_, _| {
            let _ = attempt_finished.send(());
            Box::pin(async { Ok(true) })
        })
        .connect_lazy_with(
            (*pool.connect_options())
                .clone()
                .busy_timeout(Duration::ZERO),
        );
    (writer, finished)
}

#[tokio::test]
async fn single_statement_writes_survive_received_busy_and_happen_once() -> anyhow::Result<()> {
    let sqlite_home = unique_temp_dir();
    tokio::fs::create_dir_all(&sqlite_home).await?;
    let _cleanup = scopeguard::guard(sqlite_home.clone(), |sqlite_home| {
        let _ = std::fs::remove_dir_all(sqlite_home);
    });
    let sqlite = SqliteConfig::new_for_testing(sqlite_home.as_path().abs());
    let pool = open_messages(&sqlite).await?;
    for returning in [false, true] {
        let (writer, mut finished) = impatient_writer(&pool);
        let mut competing_writer = pool.acquire().await?;
        sqlx::query("BEGIN IMMEDIATE")
            .execute(&mut *competing_writer)
            .await?;
        let write = async {
            if returning {
                let row = sqlx::query_as::<_, (i64, String)>(
                    "INSERT INTO messages (body) VALUES (?) RETURNING id, body",
                )
                .bind("returned bound value")
                .fetch_optional_write(&writer)
                .await?;
                assert_eq!(row, Some((2, "returned bound value".to_string())));
            } else {
                let result = sqlx::query("INSERT INTO messages (body) VALUES (?)")
                    .bind("plain bound value")
                    .execute_with_busy_retry(&writer)
                    .await?;
                assert_eq!(result.rows_affected(), 1);
            }
            Ok::<(), anyhow::Error>(())
        };
        // Release the lock only after SQLite rejected the first attempt, not while its busy
        // handler could still turn that attempt into a success.
        let release = async {
            finished
                .recv()
                .await
                .context("no completed writer attempt")?;
            sqlx::query("ROLLBACK")
                .execute(&mut *competing_writer)
                .await?;
            Ok(())
        };
        tokio::try_join!(write, release)?;
        writer.close().await;
    }
    assert_eq!(
        messages(&pool).await?,
        vec![
            (1, "plain bound value".to_string()),
            (2, "returned bound value".to_string())
        ]
    );
    pool.close().await;
    Ok(())
}
