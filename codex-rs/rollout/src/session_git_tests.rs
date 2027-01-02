use std::future::pending;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use codex_protocol::ThreadId;
use codex_protocol::models::BaseInstructions;
use codex_protocol::protocol::AgentMessageEvent;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::GitInfo;
use codex_protocol::protocol::SessionSource;
use codex_protocol::protocol::ThreadHistoryMode;
use codex_utils_absolute_path::test_support::PathExt;
use pretty_assertions::assert_eq;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tokio::time::sleep;

use super::SessionGitInfo;
use crate::RolloutConfig;
use crate::RolloutGitInfo;
use crate::RolloutItem;
use crate::RolloutRecorder;
use crate::RolloutRecorderParams;

/// Longer than any of these tests waits for something that comes.
const LONG: Duration = Duration::from_secs(30);

fn on(branch: &str) -> GitInfo {
    GitInfo {
        commit_hash: None,
        branch: Some(branch.to_string()),
        repository_url: None,
    }
}

fn branch(git: Option<GitInfo>) -> Option<String> {
    git.and_then(|git| git.branch)
}

async fn recorder(home: &Path, git: &SessionGitInfo) -> (RolloutRecorder, PathBuf) {
    let config = RolloutConfig {
        codex_home: home.to_path_buf(),
        sqlite: codex_state::SqliteConfig::new_for_testing(home.abs()),
        cwd: home.to_path_buf(),
        model_provider_id: "test-provider".to_string(),
        generate_memories: true,
    };
    let params = RolloutRecorderParams::new(
        ThreadId::new(),
        /*forked_from_id*/ None,
        /*parent_thread_id*/ None,
        SessionSource::Exec,
        /*thread_source*/ None,
        "test_originator".to_string(),
        BaseInstructions::default(),
        Vec::new(),
    )
    .with_history_mode(ThreadHistoryMode::Paginated)
    .with_git_info(RolloutGitInfo::Asked(git.clone()));
    let recorder = RolloutRecorder::new(&config, params).await.unwrap();
    let path = recorder.rollout_path().to_path_buf();
    (recorder, path)
}

fn says(message: &str) -> [RolloutItem; 1] {
    [RolloutItem::EventMsg(EventMsg::AgentMessage(
        AgentMessageEvent {
            moderation: None,
            message: message.to_string(),
            phase: None,
            memory_citation: None,
            delivery: None,
            questions: None,
        },
    ))]
}

/// The lines of a record in order: the branch in a header, or the words of a message. Each has to have
/// the number of its place.
fn lines(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap();
    let lines = text.lines().enumerate().map(|(at, line)| {
        let line = crate::parse_rollout_line(line).unwrap();
        assert_eq!(line.ordinal, Some(at as u64));
        match line.item {
            RolloutItem::SessionMeta(meta) => {
                format!("header {}", branch(meta.git).unwrap_or("-".into()))
            }
            RolloutItem::EventMsg {
                event: EventMsg::AgentMessage(own),
                ..
            } => own.message,
            other => panic!("{other:?}"),
        }
    });
    lines.collect()
}

#[tokio::test]
async fn the_first_line_waits_for_git_and_is_written_once() {
    let home = TempDir::new().unwrap();
    let (answer, query) = oneshot::channel();
    let git = SessionGitInfo::from_query(async { query.await.ok() }, LONG);
    let (recorder, path) = recorder(home.path(), &git).await;

    recorder.record_canonical_items(&says("one")).await.unwrap();
    let writes = [recorder.clone(), recorder.clone()].map(|own| {
        tokio::spawn(async move {
            own.flush().await.unwrap();
            own.persist().await.unwrap();
        })
    });
    recorder.record_canonical_items(&says("two")).await.unwrap();
    sleep(Duration::from_millis(100)).await;
    // A process that ends here leaves no file, and nothing was said to be saved.
    assert!(!path.exists());
    assert!(writes.iter().all(|write| !write.is_finished()));

    answer.send(on("main")).unwrap();
    for write in writes {
        write.await.unwrap();
    }
    recorder
        .record_canonical_items(&says("three"))
        .await
        .unwrap();
    recorder.shutdown().await.unwrap();
    assert_eq!(lines(&path), ["header main", "one", "two", "three"]);
    // Whatever else is stored about the session gets the same.
    assert_eq!(branch(git.answer().await).as_deref(), Some("main"));
}

#[tokio::test]
async fn a_git_that_does_not_answer_in_time_is_missing_from_the_record() {
    let home = TempDir::new().unwrap();
    let late = async {
        sleep(Duration::from_millis(150)).await;
        Some(on("main"))
    };
    let git = SessionGitInfo::from_query(late, Duration::from_millis(20));
    let (recorder, path) = recorder(home.path(), &git).await;
    recorder.record_canonical_items(&says("one")).await.unwrap();
    recorder.flush().await.unwrap();
    assert_eq!(lines(&path), ["header -", "one"]);

    // What comes later counts nowhere, so that nothing else says otherwise than the record.
    sleep(Duration::from_millis(200)).await;
    assert_eq!(branch(git.answer().await), None);
    recorder.shutdown().await.unwrap();
    assert_eq!(lines(&path), ["header -", "one"]);
}

#[tokio::test]
async fn an_answer_that_is_there_counts_whenever_it_is_wanted() {
    let git = SessionGitInfo::from_query(async { Some(on("main")) }, Duration::ZERO);
    sleep(Duration::from_millis(50)).await;
    assert_eq!(branch(git.answer().await).as_deref(), Some("main"));
}

#[tokio::test]
async fn a_session_that_ends_first_waits_only_if_something_was_said() {
    let home = TempDir::new().unwrap();
    let began = Instant::now();
    let silent = SessionGitInfo::from_query(pending(), LONG);
    let (recorder, path) = self::recorder(home.path(), &silent).await;
    recorder.flush().await.unwrap();
    recorder.shutdown().await.unwrap();
    assert!(began.elapsed() < LONG / 2);
    assert!(!path.exists());

    let git = SessionGitInfo::from_query(pending(), Duration::from_millis(50));
    let (recorder, path) = self::recorder(home.path(), &git).await;
    recorder.record_canonical_items(&says("one")).await.unwrap();
    recorder.shutdown().await.unwrap();
    assert_eq!(lines(&path), ["header -", "one"]);
}

#[tokio::test]
async fn git_ends_with_the_session() {
    struct Ends(Option<oneshot::Sender<()>>);
    impl Drop for Ends {
        fn drop(&mut self) {
            let _ = self.0.take().unwrap().send(());
        }
    }
    let (ends, ended) = oneshot::channel();
    let own = Ends(Some(ends));
    let query = async move {
        let _own = own;
        pending().await
    };
    let git = SessionGitInfo::from_query(query, LONG);
    sleep(Duration::from_millis(20)).await;
    drop(git);
    tokio::time::timeout(LONG, ended).await.unwrap().unwrap();
}
