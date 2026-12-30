//! What the interface shows of a response before Core has it. Skel makes Core wait for the whole
//! response, so that no tool runs for one that breaks off. This looks at the provider's events on
//! their way there and changes none: a copy of the words goes to the interface, which draws them
//! and keeps nothing. What was said, and what runs, is still only what Core says.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use codex_extension_api::ModelRequestContributor;
use codex_extension_api::ModelRequestInput;
use codex_extension_api::ModelRequestKind;
use codex_extension_api::ModelResponseInterceptor;
use codex_extension_api::ModelResponseStream;
use codex_extension_api::ResponseEvent;
use codex_protocol::models::ResponseItem;
use futures::StreamExt;
use skel_events::Reading;
use skel_tui::Piece;
use tokio::sync::mpsc;

/// The two ends: what looks at the responses, and what is seen of them.
pub fn channel() -> (Watcher, Previews) {
    let (seen, pieces) = mpsc::unbounded_channel();
    let over = Arc::new(AtomicU64::new(0));
    let watcher = Watcher {
        begun: AtomicU64::new(0),
        over: Arc::clone(&over),
        seen,
    };
    (watcher, Previews { pieces, over })
}

/// A piece of the response with this number.
#[derive(Debug)]
struct Seen {
    response: u64,
    piece: Piece,
}

#[derive(Debug)]
pub struct Watcher {
    begun: AtomicU64,
    /// The latest response that is over. One begins only after the one before it.
    over: Arc<AtomicU64>,
    seen: mpsc::UnboundedSender<Seen>,
}

pub struct Previews {
    pieces: mpsc::UnboundedReceiver<Seen>,
    over: Arc<AtomicU64>,
}

/// A piece that has yet to be asked whether it still counts.
pub struct Coming(Seen);

impl Previews {
    /// The next piece. Whatever Core said before it was sent can be had from Core by now.
    pub async fn next(&mut self) -> Option<Coming> {
        self.pieces.recv().await.map(Coming)
    }

    /// `coming`, unless its response is over. Core says what became of that one, and may have
    /// done so already: its words must not appear once more after that.
    pub fn counts(&self, Coming(seen): Coming) -> Option<Piece> {
        let over = seen.response <= self.over.load(Ordering::Acquire);
        (!over || seen.piece == Piece::Over).then_some(seen.piece)
    }
}

impl ModelRequestContributor for Watcher {
    fn request(&self, input: ModelRequestInput<'_>) -> Option<Box<dyn ModelResponseInterceptor>> {
        if input.kind != ModelRequestKind::Generation {
            return None;
        }
        let response = Response {
            number: self.begun.fetch_add(1, Ordering::Relaxed) + 1,
            over: Arc::clone(&self.over),
            seen: self.seen.clone(),
            wrote: false,
        };
        response.tell(Piece::Sent);
        Some(Box::new(response))
    }
}

/// One response on its way. It is over when it is whole, when it fails and when Core drops it.
struct Response {
    number: u64,
    over: Arc<AtomicU64>,
    seen: mpsc::UnboundedSender<Seen>,
    /// A message of it was written, and another one would be a paragraph of its own.
    wrote: bool,
}

impl Response {
    fn tell(&self, piece: Piece) {
        // Nobody listens once the interface is gone.
        let _ = self.seen.send(Seen {
            response: self.number,
            piece,
        });
    }

    fn ends(&self) {
        if self.over.fetch_max(self.number, Ordering::AcqRel) < self.number {
            self.tell(Piece::Over);
        }
    }

    fn sees(&mut self, event: &ResponseEvent) {
        match event {
            ResponseEvent::PromptProgress(own) => {
                self.tell(Piece::Reading(Reading {
                    total: own.total,
                    cached: own.cache,
                    read: own.processed,
                    millis: own.time_ms,
                }));
            }
            ResponseEvent::OutputTextDelta(text) => {
                self.wrote = true;
                self.tell(Piece::Text(text.clone()));
            }
            ResponseEvent::ReasoningSummaryDelta { delta, .. }
            | ResponseEvent::ReasoningContentDelta { delta, .. } => {
                self.tell(Piece::Thinking(delta.clone()));
            }
            ResponseEvent::ReasoningSummaryPartAdded { summary_index } if *summary_index > 0 => {
                self.tell(Piece::Thinking("\n\n".into()));
            }
            ResponseEvent::OutputItemAdded(item) => match item {
                ResponseItem::Message { .. } if self.wrote => {
                    self.tell(Piece::Text("\n\n".into()));
                }
                ResponseItem::FunctionCall { name, .. }
                | ResponseItem::CustomToolCall { name, .. } => {
                    self.tell(Piece::Call(name.clone()));
                }
                _ => {}
            },
            // Before Core has it: whatever Core says of the response comes after this.
            ResponseEvent::Completed { .. } => self.ends(),
            _ => {}
        }
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        self.ends();
    }
}

impl ModelResponseInterceptor for Response {
    fn intercept(mut self: Box<Self>, stream: ModelResponseStream) -> ModelResponseStream {
        let looked = stream.inspect(move |event| match event {
            Ok(event) => self.sees(event),
            Err(_) => self.ends(),
        });
        looked.boxed()
    }
}

#[cfg(test)]
mod tests {
    use futures::stream;

    use super::*;

    fn begin(
        watcher: &Watcher,
        kind: ModelRequestKind,
    ) -> Option<Box<dyn ModelResponseInterceptor>> {
        watcher.request(ModelRequestInput {
            kind,
            thread_id: "t",
            client_metadata: &mut None,
            model: "m",
        })
    }

    fn text(delta: &str) -> ResponseEvent {
        ResponseEvent::OutputTextDelta(delta.into())
    }

    fn completed() -> ResponseEvent {
        ResponseEvent::Completed {
            response_id: "r".into(),
            engine_timing: None,
            token_usage: None,
            usage_metadata: None,
            reasoning_removals: None,
            end_turn: None,
        }
    }

    /// What has come and still counts.
    fn counted(previews: &mut Previews) -> Vec<Piece> {
        let mut out = vec![];
        while let Ok(seen) = previews.pieces.try_recv() {
            out.extend(previews.counts(Coming(seen)));
        }
        out
    }

    #[tokio::test]
    async fn every_event_goes_on_as_it_is_and_the_words_are_seen_before() {
        let (watcher, mut previews) = channel();
        assert!(begin(&watcher, ModelRequestKind::Warmup).is_none());
        let own = begin(&watcher, ModelRequestKind::Generation).expect("a response");
        let events = [
            ResponseEvent::ReasoningContentDelta {
                delta: "Hm.".into(),
                content_index: 0,
            },
            text("It "),
            text("stops."),
            completed(),
        ];
        let expected: Vec<String> = events.iter().map(|event| format!("{event:?}")).collect();
        let mut stream = own.intercept(stream::iter(events.map(Ok)).boxed());
        let mut passed = vec![];
        for wanted in [
            vec![Piece::Sent, Piece::Thinking("Hm.".into())],
            vec![Piece::Text("It ".into())],
            vec![Piece::Text("stops.".into())],
            vec![Piece::Over],
        ] {
            let event = stream.next().await.expect("an event").expect("no error");
            passed.push(format!("{event:?}"));
            assert_eq!(counted(&mut previews), wanted);
        }
        assert!(stream.next().await.is_none());
        drop(stream);
        assert_eq!(passed, expected);
        assert!(counted(&mut previews).is_empty(), "it is over once");
    }

    #[tokio::test]
    async fn nothing_of_a_response_that_is_over_is_shown_late() {
        // Whole, dropped halfway, and never answered.
        for take in [Some(3), Some(1), None] {
            let (watcher, mut previews) = channel();
            let own = begin(&watcher, ModelRequestKind::Generation).expect("a response");
            match take {
                Some(take) => {
                    let events = [text("one"), text("two"), completed()];
                    let mut stream = own.intercept(stream::iter(events.map(Ok)).boxed());
                    for _ in 0..take {
                        stream.next().await.expect("an event").expect("no error");
                    }
                }
                None => drop(own),
            }
            assert_eq!(counted(&mut previews), [Piece::Over], "{take:?}");
            let _next = begin(&watcher, ModelRequestKind::Generation).expect("a response");
            assert_eq!(counted(&mut previews), [Piece::Sent], "{take:?}");
        }
    }
}
