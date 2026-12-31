pub(crate) mod chat;
mod output_check;
mod reply_loop;
pub(crate) mod responses;
mod responses_error;

pub(crate) use output_check::OutputCheck;
pub(crate) use reply_loop::ReplyLoop;
pub(crate) use responses::ResponsesStreamEvent;
pub use responses::spawn_response_stream;

use std::time::Duration;
use tokio::time::Instant;

/// How many idle limits a stream may send bytes without one whole event. DeepSeek documents
/// keep-alive comments for up to ten minutes before it starts to answer. The default limit of
/// five minutes allows thirty.
const QUIET_IDLE_LIMITS: u32 = 6;

/// How long to wait for more of a stream. Bytes of any kind show that the server is there, such
/// as the comments it sends while a request waits in its queue, so the idle limit counts from
/// the last bytes. A second bound counts from the last whole event, so that a server which only
/// ever sends comments still ends. A dead connection sends no bytes and ends at the first.
pub(crate) struct Wait {
    idle: Duration,
    bytes_at: Instant,
    event_at: Instant,
}

impl Wait {
    /// A wait for a stream whose last event came at `event_at` and whose last bytes at `bytes_at`.
    pub(crate) fn new(idle: Duration, event_at: Instant, bytes_at: Instant) -> Self {
        Self {
            idle,
            bytes_at,
            event_at,
        }
    }

    pub(crate) fn bytes(&mut self) {
        self.bytes_at = Instant::now();
    }

    pub(crate) fn event(&mut self) {
        self.bytes_at = Instant::now();
        self.event_at = self.bytes_at;
    }

    fn quiet_limit(&self) -> Duration {
        self.idle.saturating_mul(QUIET_IDLE_LIMITS)
    }

    /// When the wait is over.
    pub(crate) fn deadline(&self) -> Instant {
        let silent = after(self.bytes_at, self.idle);
        silent.min(after(self.event_at, self.quiet_limit()))
    }

    /// Once the deadline has passed: the reason if bytes still came and it was events that did
    /// not. `None` if the stream fell silent, which is the idle timeout. It does not ask what
    /// time it is now, as a busy machine may get here long after the deadline.
    pub(crate) fn quiet(&self) -> Option<String> {
        let silent = after(self.bytes_at, self.idle);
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
