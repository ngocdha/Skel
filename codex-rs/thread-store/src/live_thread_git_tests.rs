//! A new thread whose Git is slow to answer: its settings are a pipe that nobody has written to yet.

use std::fs::File;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use codex_protocol::ThreadId;
use codex_protocol::models::BaseInstructions;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::input_text;
use codex_protocol::protocol::GitInfo;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_protocol::protocol::ThreadMemoryMode;
use codex_rollout::RolloutItem;
use codex_state::StateRuntime;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::time::timeout;

use super::LiveThread;
use crate::CreateThreadParams;
use crate::LocalThreadStore;
use crate::LocalThreadStoreConfig;
use crate::ThreadPersistenceMetadata;

/// Less than the first line of a record waits for Git, and than Git itself is given.
const SOON: Duration = Duration::from_millis(1500);
const BEFORE_GIT_GIVES_UP: Duration = Duration::from_secs(4);
const REMOTE: &str = "https://example.invalid/own/repo.git";

struct Repository {
    folder: TempDir,
    /// Git waits for what comes from the pipe as long as this is open.
    held: Option<File>,
    head: String,
}

impl Repository {
    fn held() -> Self {
        let folder = TempDir::new().unwrap();
        let mut own = Self {
            folder,
            held: None,
            head: String::new(),
        };
        own.git(&["init", "-q", "-b", "main"]);
        let who = ["-c", "user.name=t", "-c", "user.email=t@localhost"];
        own.git(&[&who[..], &["commit", "-qm", "one", "--allow-empty"]].concat());
        own.git(&["remote", "add", "origin", REMOTE]);
        own.head = own.git(&["rev-parse", "HEAD"]);
        let (pipe, kept) = own.settings();
        std::fs::rename(&pipe, &kept).unwrap();
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        let held = File::options().read(true).write(true).open(&pipe);
        own.held = Some(held.unwrap());
        own
    }

    /// The pipe, and the settings that were in its place.
    fn settings(&self) -> (PathBuf, PathBuf) {
        let git = self.folder.path().join(".git");
        (git.join("config"), git.join("kept"))
    }

    fn release(&mut self) {
        let (pipe, kept) = self.settings();
        std::fs::rename(kept, pipe).unwrap();
        self.held = None;
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.folder.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }
}

struct Session {
    _home: TempDir,
    state: Arc<StateRuntime>,
    id: ThreadId,
    live: LiveThread,
    file: PathBuf,
}

impl Session {
    async fn begin(repository: &Repository) -> Self {
        let home = TempDir::new().unwrap();
        let config = LocalThreadStoreConfig {
            codex_home: home.path().to_path_buf(),
            sqlite: codex_state::SqliteConfig::new_for_testing(home.path().abs()),
            default_model_provider_id: "test-provider".to_string(),
        };
        let state = StateRuntime::init(
            config.sqlite.clone(),
            config.default_model_provider_id.clone(),
        )
        .await
        .unwrap();
        let store = Arc::new(LocalThreadStore::new(config, Some(state.clone())));
        let id = ThreadId::new();
        let params = CreateThreadParams {
            attached_thread: false,
            creator_user_id: None,
            creator_account_id: None,
            session_id: id.into(),
            thread_id: id,
            extra_config: None,
            forked_from_id: None,
            parent_thread_id: None,
            source: SessionSource::Exec,
            thread_source: None,
            originator: "test_originator".to_string(),
            base_instructions: BaseInstructions::default(),
            dynamic_tools: Vec::new(),
            selected_capability_roots: Vec::new(),
            multi_agent_version: None,
            history_mode: ThreadHistoryMode::Paginated,
            history_base: None,
            last_inherited_turn_id: None,
            inherited_history_visibility: Default::default(),
            subagent_history_start_ordinal: None,
            initial_window_id: codex_protocol::ContextWindowId::new_uuid_v7(),
            runtime_workspace_roots: None,
            metadata: ThreadPersistenceMetadata {
                cwd: Some(repository.folder.path().to_path_buf()),
                model_provider: "test-provider".to_string(),
                memory_mode: ThreadMemoryMode::Enabled,
            },
        };
        let live = timeout(SOON, LiveThread::create(store, params))
            .await
            .expect("the thread waited for Git")
            .unwrap();
        let file = live.local_rollout_path().await.unwrap().unwrap();
        Self {
            _home: home,
            state,
            id,
            live,
            file,
        }
    }

    async fn say(&self, message: &str) {
        let message = ResponseItem::from(ResponseInputItem::Message {
            role: "user".to_string(),
            content: vec![input_text(message)],
            phase: None,
        });
        let item = RolloutItem::ResponseItem(message.into());
        self.live.append_items(&[item]).await.unwrap();
    }

    /// What the record says of Git. It has one header, as its first line.
    async fn recorded(&self) -> Option<GitInfo> {
        let text = std::fs::read_to_string(&self.file).unwrap();
        let headers = text.lines().map(|line| line.contains("\"session_meta\""));
        let headers: Vec<_> = headers.collect();
        assert_eq!(headers.iter().filter(|is| **is).count(), 1, "{text}");
        assert!(headers[0], "{text}");
        let meta = codex_rollout::read_session_meta_line(&self.file).await;
        meta.unwrap().git
    }

    /// The commit, the branch and the remote that the index has.
    async fn indexed(&self) -> [Option<String>; 3] {
        let row = self.state.get_thread(self.id).await.unwrap().unwrap();
        let remote = row.git_origin_url.map(|url| url.to_string());
        [row.git_sha, row.git_branch, remote]
    }
}

fn fields(git: Option<GitInfo>) -> [Option<String>; 3] {
    match git {
        None => [None, None, None],
        Some(git) => [
            git.commit_hash.map(|sha| sha.0),
            git.branch,
            git.repository_url.map(|url| url.to_string()),
        ],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_begins_before_git_has_answered_and_records_the_answer() {
    let mut repository = Repository::held();
    let session = Session::begin(&repository).await;
    assert!(!session.file.exists());

    // The person looks at another branch before they say something. The record has the first one.
    repository.release();
    let known = session.live.git_info.as_ref().unwrap().answer().await;
    repository.git(&["checkout", "-qb", "next"]);
    session.say("one").await;
    session.say("two").await;
    let expected = [
        Some(repository.head.clone()),
        Some("main".to_string()),
        Some(REMOTE.to_string()),
    ];
    assert_eq!(fields(known), expected);
    assert_eq!(fields(session.recorded().await), expected);
    assert_eq!(session.indexed().await, expected);
    session.live.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_message_waits_for_a_stuck_git_only_so_long() {
    let repository = Repository::held();
    let session = Session::begin(&repository).await;
    timeout(BEFORE_GIT_GIVES_UP, session.say("one"))
        .await
        .expect("the message waited for Git");
    // Both say the same: nothing.
    assert_eq!(fields(session.recorded().await), [None, None, None]);
    assert_eq!(session.indexed().await, [None, None, None]);
    let again = Instant::now();
    session.say("two").await;
    assert!(again.elapsed() < Duration::from_secs(1));
    session.live.shutdown().await.unwrap();
    assert_eq!(fields(session.recorded().await), [None, None, None]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_with_nothing_said_ends_without_waiting_for_git() {
    let repository = Repository::held();
    let session = Session::begin(&repository).await;
    let ends = Instant::now();
    session.live.flush().await.unwrap();
    session.live.shutdown().await.unwrap();
    assert!(ends.elapsed() < Duration::from_secs(1));
    assert!(!session.file.exists());
    assert_eq!(session.state.get_thread(session.id).await.unwrap(), None);
}
