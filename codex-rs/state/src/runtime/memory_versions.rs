//! Keeps v2 memory state apart from v1 while sharing the source thread catalog.
//! Reset and thread deletion always cover every existing version.

use super::MemoryStore;
use super::StateRuntime;
use codex_protocol::MemoryVersion;
use codex_protocol::ThreadId;

impl StateRuntime {
    pub async fn memories_for_version(
        &self,
        version: MemoryVersion,
    ) -> anyhow::Result<MemoryStore> {
        Ok(match version {
            MemoryVersion::V1 => self.memories.clone(),
            MemoryVersion::V2 => self.memories_v2.clone(),
        })
    }

    pub async fn clear_all_memory_data(&self) -> anyhow::Result<()> {
        self.memories.clear_memory_data().await?;
        self.memories_v2.clear_memory_data().await
    }

    pub(super) async fn delete_versioned_thread_memory(
        &self,
        thread_id: ThreadId,
    ) -> anyhow::Result<()> {
        self.memories.delete_thread_memory(thread_id).await?;
        self.memories_v2.delete_thread_memory(thread_id).await
    }
}

#[cfg(test)]
#[path = "memory_versions_tests.rs"]
mod tests;
