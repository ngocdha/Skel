//! The idle limit of a Responses stream, in paused time: what counts as a sign of life.

use super::*;
use bytes::Bytes;
use codex_client::TransportError;
use codex_protocol::error::IncompleteKind;
use futures::stream;
use http::HeaderMap;
use http::StatusCode;
use serde_json::json;

const IDLE: Duration = Duration::from_secs(1);
const GAP: Duration = Duration::from_millis(600);
const COMMENT: &str = ": keep-alive\n\n";

fn created() -> String {
    let event = json!({"type": "response.created", "response": {"id": "resp_1"}});
    format!("data: {event}\n\n")
}

fn completed() -> String {
    let event = json!({"type": "response.completed", "response": {"id": "resp_1"}});
    format!("data: {event}\n\n")
}

/// `count` comments, each after a wait of [`GAP`].
fn comments(count: usize) -> Vec<(Duration, String)> {
    vec![(GAP, COMMENT.to_owned()); count]
}

/// A stream whose parts each come after a wait. It then stays open and sends nothing.
fn open(parts: Vec<(Duration, String)>) -> ResponseStream {
    open_within(IDLE, parts)
}

fn open_within(limits: impl Into<Silence>, parts: Vec<(Duration, String)>) -> ResponseStream {
    let sent = stream::unfold(parts.into_iter(), |mut parts| async move {
        let (wait, part) = parts.next()?;
        tokio::time::sleep(wait).await;
        Some((Ok::<_, TransportError>(Bytes::from(part)), parts))
    });
    respond_within(limits, Box::pin(sent.chain(stream::pending())))
}

fn respond(bytes: ByteStream) -> ResponseStream {
    respond_within(IDLE, bytes)
}

fn respond_within(limits: impl Into<Silence>, bytes: ByteStream) -> ResponseStream {
    spawn_response_stream(
        StreamResponse {
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            bytes,
        },
        limits,
        /*telemetry*/ None,
        /*turn_state*/ None,
        /*strict_output*/ true,
    )
}

/// How the stream ended, and after how many milliseconds.
async fn end(mut stream: ResponseStream) -> (Option<Result<ResponseEvent, ApiError>>, u128) {
    let start = Instant::now();
    let mut last = None;
    while let Some(event) = stream.rx_event.recv().await {
        last = Some(event);
    }
    (last, start.elapsed().as_millis())
}

#[tokio::test(start_paused = true)]
async fn keep_alive_comments_keep_a_waiting_stream_open() {
    // The request waits in a queue for 4.8 s, far past the limit of 1 s, and is then answered.
    let mut parts = comments(8);
    parts.push((GAP, created()));
    // An event starts the count of comments again.
    parts.extend(comments(8));
    parts.push((GAP, completed()));
    let (last, took) = end(open(parts)).await;
    assert!(
        matches!(&last, Some(Ok(ResponseEvent::Completed { response_id, .. })) if response_id == "resp_1"),
        "{last:?}"
    );
    assert_eq!(took, 18 * 600);
}

/// The stream ends as one that went silent, after `at` milliseconds.
async fn assert_silent(parts: Vec<(Duration, String)>, at: u128) {
    let (last, took) = end(open(parts)).await;
    assert!(
        matches!(&last, Some(Err(ApiError::Stream(message))) if message == "idle timeout waiting for SSE"),
        "{last:?}"
    );
    assert_eq!(took, at);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_falls_silent_times_out_as_before() {
    // A dead connection sends no bytes. It ends one limit after the start or the last event.
    assert_silent(vec![], 1000).await;
    assert_silent(vec![(GAP, created())], 1600).await;
}

#[tokio::test(start_paused = true)]
async fn silence_after_comments_times_out_one_limit_after_the_last_bytes() {
    assert_silent(comments(2), 2200).await;
    assert_silent(
        [comments(2), vec![(GAP, created())], comments(1)].concat(),
        3400,
    )
    .await;
}

#[tokio::test(start_paused = true)]
async fn half_an_event_is_a_sign_of_life_like_a_comment() {
    let whole = completed();
    let (first, second) = whole.split_at(whole.len() / 2);
    let parts = vec![
        (GAP, created()),
        (GAP, first.to_owned()),
        (GAP, second.to_owned()),
    ];
    let (last, took) = end(open(parts)).await;
    assert!(
        matches!(&last, Some(Ok(ResponseEvent::Completed { .. }))),
        "{last:?}"
    );
    assert_eq!(took, 1800);
}

#[tokio::test(start_paused = true)]
async fn comments_alone_end_at_six_idle_limits() {
    let forever = stream::unfold((), |()| async {
        tokio::time::sleep(GAP).await;
        Some((Ok::<_, TransportError>(Bytes::from(COMMENT)), ()))
    });
    let (last, took) = end(respond(Box::pin(forever))).await;
    // The server answers but never starts. Asking again would wait as long, so it is not retried.
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(error)))
            if error.reason == "no event for 6s, only keep-alive bytes"),
        "{last:?}"
    );
    assert_eq!(took, 6000);
}

#[tokio::test(start_paused = true)]
async fn the_count_of_comments_starts_again_at_each_event() {
    // 5.4 s of comments, an event, and comments without end: 6 s more, counted from the event.
    let head = [comments(9), vec![(GAP, created())]].concat();
    let head = stream::unfold(head.into_iter(), |mut parts| async move {
        let (wait, part) = parts.next()?;
        tokio::time::sleep(wait).await;
        Some((Ok::<_, TransportError>(Bytes::from(part)), parts))
    });
    let forever = stream::unfold((), |()| async {
        tokio::time::sleep(GAP).await;
        Some((Ok::<_, TransportError>(Bytes::from(COMMENT)), ()))
    });
    let (last, took) = end(respond(Box::pin(head.chain(forever)))).await;
    assert!(
        matches!(&last, Some(Err(ApiError::ResponseIncomplete(_)))),
        "{last:?}"
    );
    assert_eq!(took, 6000 + 6000);
}

/// A server of the user's own may take 30 s until it answers, and then 1 s between two parts.
fn own_server() -> Silence {
    Silence::new(IDLE, Some(Duration::from_secs(30)))
}

/// Some servers announce the response, and read the prompt only then.
fn announced() -> Vec<(Duration, String)> {
    let event = json!({"type": "response.in_progress", "response": {"id": "resp_1"}});
    vec![(GAP, created()), (GAP, format!("data: {event}\n\n"))]
}

#[tokio::test(start_paused = true)]
async fn a_server_that_reads_in_silence_is_waited_for_and_not_asked_again() {
    let mut parts = announced();
    parts.push((Duration::from_secs(20), completed()));
    let (last, took) = end(open_within(own_server(), parts)).await;
    assert!(
        matches!(&last, Some(Ok(ResponseEvent::Completed { .. }))),
        "{last:?}"
    );
    assert_eq!(took, 2 * 600 + 20_000);

    for parts in [vec![], announced(), comments(3)] {
        let (last, took) = end(open_within(own_server(), parts)).await;
        let Some(Err(ApiError::ResponseIncomplete(error))) = last else {
            panic!("{last:?}");
        };
        assert_eq!((error.kind, took), (IncompleteKind::Silent, 30_000));
        assert!(
            error
                .to_string()
                .starts_with("The server did not begin to answer within 30s.")
                && error.reason.contains("`stream_idle_timeout_ms = 1800000`"),
            "{error}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn once_the_server_answers_or_says_how_far_it_has_read_the_idle_limit_counts() {
    let item = json!({"type": "message", "id": "m", "role": "assistant", "content": []});
    let progress = json!({"total": 9, "cache": 0, "processed": 3, "time_ms": 9});
    for sign in [
        json!({"type": "response.output_item.added", "item": item}),
        json!({"type": "response.output_text.delta", "delta": "O"}),
        json!({"type": "response.in_progress", "prompt_progress": progress}),
    ] {
        let mut parts = announced();
        parts.push((18 * GAP, format!("data: {sign}\n\n")));
        let (last, took) = end(open_within(own_server(), parts)).await;
        assert!(
            matches!(&last, Some(Err(ApiError::Stream(message))) if message == "idle timeout waiting for SSE"),
            "{sign}: {last:?}"
        );
        assert_eq!(took, 12_000 + 1000, "{sign}");
    }
}

/// A closed connection is no silence: it ends at once, and the request can be sent again.
#[tokio::test(start_paused = true)]
async fn a_connection_that_closes_while_the_server_reads_ends_the_wait() {
    let (last, took) = end(respond_within(own_server(), Box::pin(stream::empty()))).await;
    assert!(
        matches!(&last, Some(Err(ApiError::Stream(message))) if message == "stream closed before response.completed"),
        "{last:?}"
    );
    assert_eq!(took, 0);
}
