//! Unit tests for `skel sessions` listing, phrase search (`--find`), and terminal-escape sanitization (`sessions.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;

use serde_json::json;

use super::*;

/// A Skel home with two folders that sessions were in.
struct Home {
    dir: tempfile::TempDir,
    saved: std::cell::Cell<u32>,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["work", "elsewhere"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let saved = std::cell::Cell::new(0);
        Self { dir, saved }
    }

    fn path(&self) -> AbsolutePathBuf {
        let home = self.dir.path().canonicalize().unwrap().join("home");
        AbsolutePathBuf::from_absolute_path(home).unwrap()
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    /// Saves a session, each used later than the one before.
    fn save(&self, folder: &str, profile: &str, asked: &str, answer: &str) -> ThreadId {
        let nth = self.saved.replace(self.saved.get() + 1);
        let (id, path) = save(
            &self.path(),
            &self.folder(folder),
            nth,
            profile,
            asked,
            answer,
        );
        let used = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000 + u64::from(nth));
        let file = std::fs::File::options().append(true).open(path).unwrap();
        file.set_modified(used).unwrap();
        id
    }

    /// The sessions that say `words`, the last used first, and whether there are older ones.
    async fn find(
        &self,
        folder: Option<&str>,
        profile: Option<&str>,
        most: usize,
        words: &str,
    ) -> (Vec<ThreadId>, bool, Found) {
        let folder = folder.map(|folder| self.folder(folder));
        let (found, _) = search(&self.path(), folder.as_deref(), profile, most, Some(words))
            .await
            .unwrap();
        let ids = found.saved.iter().map(|(saved, _)| saved.thread_id);
        (ids.collect(), found.more, found)
    }

    async fn listed(&self, folder: Option<&str>, words: &str) -> anyhow::Result<String> {
        let folder = folder.map(|folder| self.folder(folder));
        listed(&self.path(), folder.as_deref(), None, 20, Some(words), None).await
    }
}

/// Saves the `nth` session of `home` as Skel writes one: what the harness tells the model with the
/// user's role, what was asked and what was answered.
pub fn save(
    home: &Path,
    cwd: &Path,
    nth: u32,
    profile: &str,
    asked: &str,
    answer: &str,
) -> (ThreadId, PathBuf) {
    let id = ThreadId::new();
    let (minute, second) = (nth / 60, nth % 60);
    let at = format!("2026-12-01T10:{minute:02}:{second:02}.000Z");
    let part = |text: &str, from: serde_json::Value| {
        json!({
            "type": "message",
            "role": "user",
            "content": [{ "type": "input_text", "text": text }],
            "internal_chat_message_metadata_passthrough": {
                "content_item_metadata": [{ "provenance": from }],
            },
        })
    };
    let context = format!(
        "<environment_context>\n  <cwd>{}</cwd>\n  <shell>bash</shell>\n</environment_context>",
        cwd.display()
    );
    let lines = [
        json!({ "type": "session_meta", "payload": {
            "route": {
                "version": 3,
                "profile": profile,
                "provider": "fixture",
                "model": "fixture-model",
                "wire_api": "responses",
                "base_url": "http://127.0.0.1:1/v1",
                "credential_source": "none",
                "policy_sha256": "0",
            },
            "id": id,
            "timestamp": at,
            "cwd": cwd,
            "originator": "skel",
            "cli_version": "0.0.0",
            "source": "exec",
            "model_provider": "fixture",
            "history_mode": "paginated",
        }}),
        json!({ "type": "response_item", "payload":
            part(&context, json!({ "type": "harness", "hook": false })) }),
        json!({ "type": "response_item", "payload": part(asked, json!({ "type": "user" })) }),
        json!({ "type": "event_msg", "payload": {
            "type": "item_completed",
            "thread_id": id,
            "turn_id": "turn",
            "item": {
                "type": "UserMessage",
                "id": "asked",
                "content": [{ "type": "text", "text": asked, "text_elements": [] }],
            },
        }}),
        json!({ "type": "response_item", "payload": {
            "type": "message",
            "role": "assistant",
            "content": [{ "type": "output_text", "text": answer }],
        }}),
    ];
    let mut text = String::new();
    for (ordinal, mut line) in lines.into_iter().enumerate() {
        line["timestamp"] = at.clone().into();
        line["ordinal"] = ordinal.into();
        text.push_str(&format!("{line}\n"));
    }
    let day = home.join("sessions/2026/12/01");
    std::fs::create_dir_all(&day).unwrap();
    let name = format!("rollout-2026-12-01T10-{minute:02}-{second:02}-{id}.jsonl");
    let path = day.join(name);
    std::fs::write(&path, text).unwrap();
    (id, path)
}

#[tokio::test]
async fn a_session_is_found_by_what_was_said_in_it() {
    let home = Home::new();
    let ledger = home.save(
        "work",
        "freehand",
        "add the two numbers",
        "The ledger balances at 42 after the quarterly close.",
    );
    let parser = home.save("work", "freehand", "rename the parser", "Renamed it.");
    let weather = home.save(
        "elsewhere",
        "second",
        "what is the weather",
        "The LEDGER is not about weather.",
    );

    // A word that only the model said, in any case, and where it said it.
    let (ids, more, found) = home.find(Some("work"), None, 20, "Ledger").await;
    assert_eq!((ids, more), (vec![ledger], false));
    assert_eq!(
        found.says[&ledger],
        "The ledger balances at 42 after the quarterly close."
    );
    // What the person asked.
    let (ids, _, found) = home.find(Some("work"), None, 20, "the parser").await;
    assert_eq!(ids, [parser]);
    assert_eq!(found.says[&parser], "rename the parser");

    // The folder and the profile hold, and the last used is first.
    let (ids, ..) = home.find(None, None, 20, "ledger").await;
    assert_eq!(ids, [weather, ledger]);
    let (ids, ..) = home.find(None, Some("second"), 20, "ledger").await;
    assert_eq!(ids, [weather]);
    let (ids, ..) = home.find(Some("work"), Some("second"), 20, "ledger").await;
    assert_eq!(ids, []);
    let (ids, ..) = home
        .find(Some("elsewhere"), Some("second"), 20, "ledger")
        .await;
    assert_eq!(ids, [weather]);

    // What the harness told the model is in every session, and nobody said it.
    for words in ["bash", "environment_context", "elsewhere"] {
        let (ids, ..) = home.find(None, None, 20, words).await;
        assert_eq!(ids, [], "{words}");
    }
    // Neither is what a session is, as its file says it.
    let (ids, ..) = home.find(None, None, 20, "fixture-model").await;
    assert_eq!(ids, []);
}

#[tokio::test]
async fn the_list_says_what_was_looked_for_and_where_it_is_said() {
    let home = Home::new();
    let ledger = home.save(
        "work",
        "freehand",
        "add the two numbers",
        "The ledger balances at 42.",
    );
    home.save("work", "freehand", "rename the parser", "Renamed it.");
    let work = home.folder("work");

    let said = home.listed(Some("work"), "LEDGER").await.unwrap();
    let rows: Vec<&str> = said.lines().collect();
    assert_eq!(
        rows[0],
        format!(
            "Sessions in {} that contain \"LEDGER\", most recent first",
            work.display()
        )
    );
    assert!(rows[2].ends_with("add the two numbers"), "{said}");
    assert_eq!(rows[3].trim_start(), "The ledger balances at 42.");
    assert!(
        rows[4].ends_with(&format!(" --cd {} {ledger}", work.display())),
        "{said}"
    );
    assert!(!said.contains("parser"), "{said}");

    assert_eq!(
        home.listed(Some("work"), "zebra").await.unwrap(),
        "no saved session in this folder contains \"zebra\"; --all searches every folder\n"
    );
    assert_eq!(
        home.listed(None, "zebra").await.unwrap(),
        "no saved session contains \"zebra\"\n"
    );
    for nothing in ["", " \t"] {
        let refused = home.listed(Some("work"), nothing).await.unwrap_err();
        assert_eq!(refused.to_string(), "--find needs some text to look for");
    }
}

#[tokio::test]
async fn what_a_model_wrote_cannot_reach_the_terminal_from_the_list() {
    let home = Home::new();
    let hostile = "\u{1b}]52;c;aG9zdGlsZQ==\u{7}\u{1b}[2Jthe ledger\u{202e} is\r\nhere\u{9b}31m";
    home.save("work", "freehand", "add the two numbers", hostile);
    let reaches = |text: &str| text.contains(['\u{1b}', '\u{7}', '\u{202e}', '\u{9b}', '\r']);

    let said = home.listed(Some("work"), "ledger").await.unwrap();
    let where_said = said.lines().nth(3).unwrap();
    assert!(where_said.contains("the ledger"), "{said:?}");
    assert!(where_said.contains("\\u{1b}]52;c;aG9zdGlsZQ=="), "{said:?}");
    assert!(where_said.contains("is here"), "{said:?}");
    assert!(!reaches(&said), "{said:?}");
    // One session, in its rows: the title, a blank row, three rows and a blank one.
    assert_eq!(said.lines().count(), 6, "{said:?}");

    // What was looked for is said back, and is no more to be trusted.
    for folder in [Some("work"), None] {
        let said = home.listed(folder, "\u{1b}[2Jledger\nx").await.unwrap();
        assert!(said.starts_with("no saved session"), "{said:?}");
        assert!(said.contains("\\u{1b}[2Jledger x"), "{said:?}");
        assert!(!reaches(&said) && said.lines().count() == 1, "{said:?}");
    }
}

/// The search knows no folder, so a page of it can be all of other folders.
#[tokio::test]
async fn sessions_of_other_folders_do_not_hide_the_ones_that_are_wanted() {
    let home = Home::new();
    let mut here = vec![];
    for n in 0..3 {
        here.push(home.save("work", "freehand", &format!("old {n}"), "The ledger."));
    }
    here.reverse();
    // More than a page of them, all used later.
    for n in 0..205 {
        home.save("elsewhere", "second", &format!("new {n}"), "A ledger.");
    }

    let (ids, more, _) = home.find(Some("work"), None, 2, "ledger").await;
    assert_eq!((ids.as_slice(), more), (&here[..2], true));
    let (ids, more, _) = home.find(Some("work"), None, 3, "ledger").await;
    assert_eq!((ids.as_slice(), more), (&here[..], false));
    let (ids, more, _) = home.find(Some("work"), None, 20, "ledger").await;
    assert_eq!((ids.as_slice(), more), (&here[..], false));
    // The same for a profile.
    let (ids, more, _) = home.find(None, Some("freehand"), 2, "ledger").await;
    assert_eq!((ids.as_slice(), more), (&here[..2], true));

    // Everywhere, there are as many as were asked for, and older ones are said to be there.
    let (ids, more, _) = home.find(None, None, 2, "ledger").await;
    assert_eq!((ids.len(), more), (2, true));
    let (ids, more, _) = home.find(None, None, 207, "ledger").await;
    assert_eq!((ids.len(), more), (207, true));
    assert!(!ids.contains(&here[2]));
    let (ids, more, _) = home.find(None, None, 208, "ledger").await;
    assert_eq!((ids.len(), more, ids.last()), (208, false, Some(&here[2])));
    let (ids, more, _) = home.find(None, None, 500, "ledger").await;
    assert_eq!((ids.len(), more), (208, false));
}

#[test]
fn what_was_asked_is_one_row_with_one_space_between_words() {
    assert_eq!(
        in_a_row("Fix the\r\n\n  parser\t now "),
        "Fix the parser now"
    );
    assert!(in_a_row(&"é ".repeat(40_000)).len() < 4_000);
}
