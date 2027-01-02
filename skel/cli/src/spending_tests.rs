//! Unit tests for daily per-model token and spend aggregation (`spending.rs`).

#![allow(clippy::expect_used, clippy::unwrap_used)]

use serde_json::json;

use super::*;
use crate::sessions;

#[tokio::test]
async fn the_requests_of_each_day_and_model_are_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let home = AbsolutePathBuf::from_absolute_path(dir.path().canonicalize().unwrap()).unwrap();
    std::fs::write(
        home.join("p.config.toml"),
        "model = \"m\"\n[skel.price]\ninput = 1.0\ncached_input = 0.5\noutput = 2.0\n",
    )
    .unwrap();
    let work = home.join("work").to_path_buf();
    let (id, file) = sessions::tests::save(&home, &work, 0, "p", "go", "Done.");
    let other = sessions::tests::save(&home, &work, 1, "p", "go", "Done.").0;
    let used = json!({"input_tokens": 1_000_000, "cached_input_tokens": 400_000,
        "cache_write_input_tokens": 200_000, "output_tokens": 100_000,
        "reasoning_output_tokens": 0, "total_tokens": 1_100_000});
    let mut text = std::fs::read_to_string(&file).unwrap();
    let now = Utc::now();
    let mut add = |at: DateTime<Utc>, thread: codex_core_api::ThreadId, model: &str| {
        let line = json!({"timestamp": at.to_rfc3339(), "ordinal": 9, "type": RECORD,
            "payload": {"thread_id": thread, "turn_id": "t", "session_id": thread,
                "root_turn_id": "t", "response_id": "r", "model": model, "usage": used,
                "turn_token_usage": used, "thread_token_usage": used}});
        text.push_str(&format!("{line}\n"));
    };
    add(now, id, "m");
    add(now, id, "m");
    add(now, id, "picked");
    // It came along from another session, and counts there.
    add(now, other, "m");
    add(now - chrono::Duration::days(8), id, "m");
    text.push_str("half a line");
    std::fs::write(&file, text).unwrap();

    let own = of(&home, 7).await.unwrap();
    assert_eq!((own.days, own.sessions, own.cut), (7, 1, false));
    let rows: Vec<_> = own.rows.iter().collect();
    assert_eq!(rows.len(), 2);
    let mine = rows.iter().find(|row| row.model == "m").unwrap();
    assert_eq!(
        (mine.requests, mine.input, mine.cached, mine.written),
        (2, 2_000_000, 800_000, 400_000)
    );
    assert_eq!(mine.profile, "p");
    // 0.8 million fresh, 0.8 million from the cache, 0.4 million written to it, and 0.2 million out.
    assert!((mine.cost.unwrap() - 2.1).abs() < 1e-9, "{:?}", mine.cost);
    // The price in the profile is that of its own model.
    let picked = rows.iter().find(|row| row.model == "picked").unwrap();
    assert_eq!(picked.cost, None);
    assert_eq!(of(&home, 30).await.unwrap().rows.len(), 3);
    // Nobody counts for years.
    assert_eq!(of(&home, 4_000).await.unwrap().days, MOST);
}
