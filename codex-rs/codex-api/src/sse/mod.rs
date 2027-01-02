pub(crate) mod chat;
mod output_check;
mod reply_loop;
pub(crate) mod responses;
mod responses_error;

pub(crate) use output_check::OutputCheck;
pub(crate) use reply_loop::ReplyLoop;
pub(crate) use responses::ResponsesStreamEvent;
pub use responses::spawn_response_stream;

use crate::ApiError;
use codex_client::ByteStream;
use codex_client::TransportError;
use codex_protocol::error::IncompleteKind;
use codex_protocol::error::ResponseIncompleteError;
use futures::StreamExt;
use http::HeaderMap;
use http::header::TRANSFER_ENCODING;
use std::future::Future;
use std::time::Duration;
use tokio::time::Instant;
use tokio::time::timeout;
use tokio::time::timeout_at;

const FINAL_CHUNK_TIMEOUT: Duration = Duration::from_millis(100);

/// Whether the body is in chunks, whose end has to be read before its socket is free again.
pub(crate) fn is_chunked(headers: &HeaderMap) -> bool {
    headers
        .get(TRANSFER_ENCODING)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"chunked"))
}

/// Read the end of a chunked body whose answer is whole. Call it once the event channel is closed,
/// so that nobody waits for it.
pub(crate) async fn finish_body(body: &mut ByteStream) {
    // Let HTTP/1.1 consume a late terminator and return the socket to the pool.
    // The parser may already have buffered bytes after completion. Only count
    // additional body chunks here, stopping at the first chunk that takes us
    // past the size of a [DONE] marker.
    let _ = timeout(FINAL_CHUNK_TIMEOUT, async {
        let mut remaining = b"data: [DONE]\r\n\r\n".len();
        while let Some(Ok(chunk)) = body.next().await {
            if chunk.is_empty() || chunk.len() > remaining {
                break;
            }
            remaining -= chunk.len();
        }
    })
    .await;
}

/// How long the server may be silent while it answers one request.
#[derive(Clone, Copy, Debug)]
pub struct Silence {
    /// Between two pieces of the answer. Before the first one too, unless `first` is set.
    idle: Duration,
    first: Option<FirstAnswer>,
}

/// The wait until an answer begins, for a server that says nothing while it reads the prompt.
#[derive(Clone, Copy, Debug)]
struct FirstAnswer {
    asked_at: Instant,
    limit: Duration,
}

impl Silence {
    /// The limits of a request that is sent now.
    pub fn new(idle: Duration, first_answer: Option<Duration>) -> Self {
        let asked_at = Instant::now();
        let first = first_answer.map(|limit| FirstAnswer { asked_at, limit });
        Self { idle, first }
    }

    /// What `opening` comes to, if the server sends the head of its response in time.
    pub async fn opens<T>(
        self,
        opening: impl Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        let deadline = match self.first {
            Some(first) => after(first.asked_at, first.limit),
            None => after(Instant::now(), self.idle),
        };
        timeout_at(deadline, opening).await.unwrap_or_else(|_| {
            Err(match self.first {
                Some(first) => first.is_over(deadline),
                None => ApiError::Transport(TransportError::Timeout),
            })
        })
    }

    /// The answer has begun, or the server said how far it has read: it no longer goes silent
    /// because it reads.
    pub(crate) fn begun(&mut self) {
        self.first = None;
    }
}

impl From<Duration> for Silence {
    fn from(idle: Duration) -> Self {
        Self::new(idle, /*first_answer*/ None)
    }
}

impl FirstAnswer {
    /// The end of the turn. Sent again, the prompt would be read from its start, so this says what
    /// to set instead.
    fn is_over(self, deadline: Instant) -> ApiError {
        let waited = deadline - self.asked_at;
        let waited = match (waited + Duration::from_millis(500)).as_secs() {
            secs @ 0..120 => format!("{secs}s"),
            secs => format!("{} minutes", secs / 60),
        };
        let longer = self
            .limit
            .saturating_mul(2)
            .max(Duration::from_secs(30 * 60));
        let longer = longer.as_millis();
        ApiError::ResponseIncomplete(Box::new(ResponseIncompleteError {
            kind: IncompleteKind::Silent,
            reason: format!(
                "The server did not begin to answer within {waited}. If it needs longer to read \
                 the conversation, set `stream_idle_timeout_ms = {longer}` in the provider's table \
                 of your profile and resume the session."
            ),
            partial_output: vec![],
            response_id: None,
            token_usage: None,
        }))
    }
}

/// How many idle limits a stream may send bytes without one whole event. DeepSeek documents
/// keep-alive comments for up to ten minutes before it starts to answer. The default limit of
/// five minutes allows thirty.
const QUIET_IDLE_LIMITS: u32 = 6;

/// How long to wait for more of a stream. Bytes of any kind show that the server is there, such
/// as the comments it sends while a request waits in its queue, so the idle limit counts from
/// the last bytes. A second bound counts from the last whole event, so that a server which only
/// ever sends comments still ends. A dead connection sends no bytes and ends at the first.
pub(crate) struct Wait {
    silence: Silence,
    bytes_at: Instant,
    event_at: Instant,
}

impl Wait {
    /// A wait for a stream whose last event came at `event_at` and whose last bytes at `bytes_at`.
    pub(crate) fn new(silence: Silence, event_at: Instant, bytes_at: Instant) -> Self {
        Self {
            silence,
            bytes_at,
            event_at,
        }
    }

    /// See [`Silence::begun`].
    pub(crate) fn begun(&mut self) {
        self.silence.begun();
    }

    pub(crate) fn bytes(&mut self) {
        self.bytes_at = Instant::now();
    }

    pub(crate) fn event(&mut self) {
        self.bytes_at = Instant::now();
        self.event_at = self.bytes_at;
    }

    fn quiet_limit(&self) -> Duration {
        self.silence.idle.saturating_mul(QUIET_IDLE_LIMITS)
    }

    /// When the wait is over.
    pub(crate) fn deadline(&self) -> Instant {
        let silent = after(self.bytes_at, self.silence.idle);
        let deadline = silent.min(after(self.event_at, self.quiet_limit()));
        // The wait for an answer to begin is only ever longer than that.
        self.silence.first.map_or(deadline, |first| {
            deadline.max(after(first.asked_at, first.limit))
        })
    }

    /// Once the deadline has passed: the end of the turn, if the answer has yet to begin and the
    /// server had a time of its own for that.
    pub(crate) fn unbegun(&self) -> Option<ApiError> {
        let first = self.silence.first?;
        Some(first.is_over(self.deadline()))
    }

    /// Once the deadline has passed: the reason if bytes still came and it was events that did
    /// not. `None` if the stream fell silent, which is the idle timeout. It does not ask what
    /// time it is now, as a busy machine may get here long after the deadline.
    pub(crate) fn quiet(&self) -> Option<String> {
        let silent = after(self.bytes_at, self.silence.idle);
        (after(self.event_at, self.quiet_limit()) < silent).then(|| {
            let limit = self.quiet_limit();
            format!("no event for {limit:?}, only keep-alive bytes")
        })
    }
}

/// `wait` after `at`. A wait too long to count is about thirty years, as for a tokio timeout.
fn after(at: Instant, wait: Duration) -> Instant {
    at.checked_add(wait)
        .unwrap_or_else(|| at + Duration::from_secs(86400 * 365 * 30))
}
