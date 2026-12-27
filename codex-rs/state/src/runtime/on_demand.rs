//! Databases that the first caller to need one creates, migrates and opens.
//! Nothing Skel runs needs them, so a session leaves its home without them, and a
//! fault in one of their files cannot cost it the state database.

use crate::SqliteConfig;
use crate::migrations::runtime_goals_migrator;
use crate::migrations::runtime_logs_migrator;
use crate::migrations::runtime_memories_migrator;
use crate::migrations::runtime_queue_migrator;
use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Clone, Copy, Debug)]
pub(crate) enum OnDemandDb {
    Logs,
    Goals,
    Memories,
    MemoriesV2,
    Queue,
}

/// One database of a runtime. Clones share its pool.
#[derive(Clone)]
pub(crate) struct OnDemandPool {
    sqlite: SqliteConfig,
    db: OnDemandDb,
    /// Holds `None` when the runtime closed before anything opened the database.
    pool: Arc<OnceCell<Option<SqlitePool>>>,
}

impl OnDemandPool {
    pub(crate) fn new(sqlite: SqliteConfig, db: OnDemandDb) -> Self {
        Self {
            sqlite,
            db,
            pool: Arc::new(OnceCell::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn already_open(sqlite: SqliteConfig, db: OnDemandDb, pool: SqlitePool) -> Self {
        Self {
            sqlite,
            db,
            pool: Arc::new(OnceCell::new_with(Some(Some(pool)))),
        }
    }

    /// The database, created and migrated if this is its first use. A failure is not
    /// remembered: the next caller tries again.
    pub(crate) async fn get(&self) -> anyhow::Result<&SqlitePool> {
        self.pool
            .get_or_try_init(|| async { Box::pin(self.open()).await.map(Some) })
            .await?
            .as_ref()
            .ok_or_else(|| sqlx::Error::PoolClosed.into())
    }

    /// The database if it is open or its file exists, for callers with nothing to do in an
    /// empty one.
    pub(crate) async fn get_existing(&self) -> anyhow::Result<Option<&SqlitePool>> {
        if !self.pool.initialized() && !tokio::fs::try_exists(self.path()).await? {
            return Ok(None);
        }
        self.get().await.map(Some)
    }

    pub(crate) fn opened(&self) -> Option<&SqlitePool> {
        self.pool.get()?.as_ref()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.pool
            .get()
            .is_some_and(|pool| pool.as_ref().is_none_or(SqlitePool::is_closed))
    }

    /// Close the database, and keep one that was never opened from opening later.
    pub(crate) async fn close(&self) {
        if let Some(pool) = self.pool.get_or_init(|| async { None }).await {
            pool.close().await;
        }
    }

    pub(crate) fn sqlite(&self) -> &SqliteConfig {
        &self.sqlite
    }

    pub(crate) fn path(&self) -> PathBuf {
        match self.db {
            OnDemandDb::Logs => self.sqlite.logs_db_path(),
            OnDemandDb::Goals => self.sqlite.goals_db_path(),
            OnDemandDb::Memories => self.sqlite.memories_db_path(),
            OnDemandDb::MemoriesV2 => self.sqlite.memories_v2_db_path(),
            OnDemandDb::Queue => self.sqlite.queue_db_path(),
        }
    }

    async fn open(&self) -> anyhow::Result<SqlitePool> {
        let (sqlite, telemetry) = (&self.sqlite, /*telemetry_override*/ None);
        match self.db {
            OnDemandDb::Logs => {
                sqlite
                    .open_logs_db(&runtime_logs_migrator(), telemetry)
                    .await
            }
            OnDemandDb::Goals => {
                sqlite
                    .open_goals_db(&runtime_goals_migrator(), telemetry)
                    .await
            }
            OnDemandDb::Memories => {
                sqlite
                    .open_memories_db(&runtime_memories_migrator(), telemetry)
                    .await
            }
            OnDemandDb::MemoriesV2 => sqlite.open_memories_v2_db().await,
            OnDemandDb::Queue => {
                sqlite
                    .open_queue_db(&runtime_queue_migrator(), telemetry)
                    .await
            }
        }
    }
}

#[cfg(test)]
#[path = "on_demand_tests.rs"]
mod tests;
