//! Configured thread-store construction.

use crate::config::Config;
use crate::config::ThreadStoreConfig;
use codex_features::Feature;
use codex_protocol::protocol::SessionRoute;
use codex_rollout::state_db::StateDbHandle;
use codex_thread_store::InMemoryThreadStore;
use codex_thread_store::LocalThreadStore;
use codex_thread_store::LocalThreadStoreConfig;
use codex_thread_store::SessionRouteCheck;
use codex_thread_store::ThreadStore;
use std::sync::Arc;
use tracing::warn;

/// Builds the configured thread store.
pub struct ThreadStoreBuilder<'config> {
    config: &'config Config,
    state_db: Option<StateDbHandle>,
    session_route: Option<(SessionRoute, SessionRouteCheck, bool)>,
    goes_on_after_cut_off: bool,
    copies_history: bool,
}

impl<'config> ThreadStoreBuilder<'config> {
    pub fn from_config(config: &'config Config, state_db: Option<StateDbHandle>) -> Self {
        Self {
            config,
            state_db,
            session_route: None,
            goes_on_after_cut_off: false,
            copies_history: true,
        }
    }

    /// See [`LocalThreadStore::without_history_copy`].
    pub fn without_history_copy(mut self) -> Self {
        self.copies_history = false;
        self
    }

    /// See [`LocalThreadStore::going_on_after_cut_off`].
    pub fn going_on_after_cut_off(mut self) -> Self {
        self.goes_on_after_cut_off = true;
        self
    }

    /// Opt into persisted route checks for a local store. `check` decides on a
    /// thread whose record is not the same as `route`.
    pub fn with_session_route(
        mut self,
        route: SessionRoute,
        check: SessionRouteCheck,
        allow_legacy: bool,
    ) -> Self {
        self.session_route = Some((route, check, allow_legacy));
        self
    }

    pub fn build(self) -> Arc<dyn ThreadStore> {
        let Self {
            config,
            state_db,
            session_route,
            goes_on_after_cut_off,
            copies_history,
        } = self;
        match &config.experimental_thread_store {
            ThreadStoreConfig::Local => {
                let compression_enabled = config
                    .features
                    .enabled(Feature::LocalThreadStoreCompression);
                let background_migration_enabled = config
                    .features
                    .enabled(Feature::BackgroundPaginatedRolloutMigration);
                let has_state_db = state_db.is_some();
                let mut store =
                    LocalThreadStore::new(LocalThreadStoreConfig::from_config(config), state_db);
                if let Some((route, check, allow_legacy)) = session_route {
                    store = store.with_session_route(route, check, allow_legacy);
                }
                if goes_on_after_cut_off {
                    store = store.going_on_after_cut_off();
                }
                if !copies_history {
                    store = store.without_history_copy();
                }
                let store = Arc::new(store);
                if has_state_db && background_migration_enabled {
                    let startup_store = Arc::clone(&store);
                    let codex_home = config.codex_home.to_path_buf();
                    tokio::spawn(async move {
                        if let Err(err) = startup_store.migrate_rollouts_on_startup().await {
                            warn!("failed to migrate legacy rollouts on startup: {err}");
                        }
                        if compression_enabled {
                            codex_rollout::spawn_rollout_compression_worker(
                                codex_home,
                                codex_rollout::RolloutCompressionTrigger::Startup,
                            );
                        }
                    });
                } else if compression_enabled {
                    codex_rollout::spawn_rollout_compression_worker(
                        config.codex_home.to_path_buf(),
                        codex_rollout::RolloutCompressionTrigger::Startup,
                    );
                }
                store
            }
            ThreadStoreConfig::InMemory { id } => {
                Arc::new(InMemoryThreadStore::for_id(id).with_state_db(state_db))
            }
        }
    }
}
