//! What Git says of the folder of a new session, for the first line of its record.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use codex_git_utils::collect_git_info;
use codex_git_utils::get_git_repo_root;
use codex_protocol::protocol::GitInfo;
use tokio::sync::Mutex;
use tokio::sync::OnceCell;
use tokio::task::JoinSet;
use tokio::time::Instant;
use tokio::time::timeout_at;

/// How long the first line waits for Git, counted from when Git was asked. Git mostly answers within
/// milliseconds. Where it takes longer, the record has no commit, branch and remote.
const WAIT: Duration = Duration::from_secs(2);

/// Git is asked as a session is created, since the person can switch branches before its first line
/// is written. Only who writes the answer down waits for it, and all of them get the same one.
#[derive(Clone)]
pub struct SessionGitInfo(Arc<Asked>);

struct Asked {
    answer: OnceCell<Option<GitInfo>>,
    /// Git ends with it, also when nobody wants the answer any more.
    asking: Mutex<JoinSet<Option<GitInfo>>>,
    until: Instant,
}

impl SessionGitInfo {
    pub fn ask(cwd: &Path) -> Self {
        let mut asking = JoinSet::new();
        if get_git_repo_root(cwd).is_some() {
            let cwd = cwd.to_path_buf();
            asking.spawn(async move { collect_session_git_info(&cwd).await });
        }
        Self::of(asking, WAIT)
    }

    /// An answer that a test gives.
    #[cfg(test)]
    pub(crate) fn from_query(
        query: impl Future<Output = Option<GitInfo>> + Send + 'static,
        wait: Duration,
    ) -> Self {
        let mut asking = JoinSet::new();
        asking.spawn(query);
        Self::of(asking, wait)
    }

    fn of(asking: JoinSet<Option<GitInfo>>, wait: Duration) -> Self {
        Self(Arc::new(Asked {
            answer: OnceCell::new(),
            asking: Mutex::new(asking),
            until: Instant::now() + wait,
        }))
    }

    #[expect(
        clippy::await_holding_invalid_type,
        reason = "only the caller that waits for Git holds it, and the others wait for its answer"
    )]
    pub async fn answer(&self) -> Option<GitInfo> {
        let own = &self.0;
        let settle = || async {
            let mut asking = own.asking.lock().await;
            let said = timeout_at(own.until, asking.join_next()).await;
            asking.abort_all();
            said.ok().flatten().and_then(Result::ok).flatten()
        };
        own.answer.get_or_init(settle).await.clone()
    }
}

/// Capture the Git fields shared by thread metadata and the initial rollout header.
pub(crate) async fn collect_session_git_info(cwd: &Path) -> Option<GitInfo> {
    get_git_repo_root(cwd)?;
    let info = collect_git_info(cwd).await?;
    Some(GitInfo {
        commit_hash: info.commit_hash,
        branch: info.branch,
        repository_url: info.repository_url,
    })
}

#[cfg(test)]
#[path = "session_git_tests.rs"]
mod tests;
