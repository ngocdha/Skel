//! The window's state, and what the timeline asks of whoever shows it.

use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use opencode_kit::model::Transcript;
use rune::Tx;
use rune::Waker;
use rune_knobs::Knobs;
use session_view::ViewState;
use session_view::detail::Activity;
use session_view::detail::Detail;
use session_view::detail::Placement;
use skel_events::Event;
use skel_events::Session;
use skel_events::Usage;

use crate::demo;
use crate::feed::Feed;

pub struct App {
    pub knobs: Knobs,
    pub clock: f64,
    pub now_ms: i64,
    pub view: ViewState,
    pub session: Session,
    pub feed: Feed,
    pub usage: Usage,
    pub running: bool,
    /// The made-up events that are yet to come, and when the next one does.
    pub coming: std::collections::VecDeque<Event>,
    pub next: f64,
    pub turns: usize,
}

pub fn now_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| i64::try_from(now.as_millis()).unwrap_or(i64::MAX))
}

impl App {
    pub fn new() -> Self {
        Self {
            knobs: Knobs::default(),
            clock: 0.0,
            now_ms: now_ms(),
            view: ViewState::default(),
            session: Session::default(),
            feed: Feed::new("none"),
            usage: Usage::default(),
            running: false,
            coming: std::collections::VecDeque::new(),
            next: 0.0,
            turns: 0,
        }
    }

    pub fn show_demo(&mut self, turns: usize) {
        self.session = demo::session();
        self.feed = Feed::new("demo");
        let (before, earlier) = (self.session.before, self.session.earlier.clone());
        self.feed.earlier(before, &earlier, self.now_ms);
        for turn in 0..turns {
            for event in demo::turn(turn) {
                self.happened(&event);
            }
        }
        self.feed.settle();
        self.turns = turns;
    }

    pub fn happened(&mut self, event: &Event) {
        match event {
            Event::TurnStarted | Event::CompactStarted => self.running = true,
            Event::TurnEnded { .. } => self.running = false,
            Event::Usage(usage) => self.usage = *usage,
            _ => {}
        }
        self.feed.take(event, self.now_ms);
    }
}

pub fn setup(app: &mut App, waker: Waker) {
    app.view.setup(waker, false);
}

pub fn poll(app: &mut App, now: f64, tx: &mut Tx) -> bool {
    app.clock = now;
    app.now_ms = now_ms();
    let mut changed = false;
    if now >= app.next
        && let Some(event) = app.coming.pop_front()
    {
        app.happened(&event);
        app.feed.settle();
        app.next = now + 0.02;
        changed = true;
    }
    if !app.coming.is_empty() {
        tx.request_poll();
    }
    session_view::poll(app, now, tx) | changed
}

impl session_view::TimelineHost for App {
    fn knobs(&self) -> &Knobs {
        &self.knobs
    }
    fn clock(&self) -> f64 {
        self.clock
    }
    fn now_ms(&self) -> i64 {
        self.now_ms
    }
    fn active_session_id(&self) -> Option<&str> {
        Some(self.feed.name())
    }
    fn transcript(&self, session: &str) -> Option<&Transcript> {
        (session == self.feed.name()).then(|| self.feed.transcript())
    }
    fn transcript_version(&self, _: &str) -> Option<u64> {
        Some(self.feed.rev())
    }
    fn session_directory(&self, _: &str) -> Option<&str> {
        self.session.cwd.to_str()
    }
    fn is_session_live(&self, session: &str) -> bool {
        session == self.feed.name() && self.running
    }
    fn timeline_busy(&self, _: &Transcript) -> bool {
        self.running
    }
    /// Commands and changes stand open on their own, thoughts are folded, as in the terminal.
    fn timeline_detail(&self) -> Detail {
        let of = |placement, expanded| Activity {
            placement,
            expanded,
        };
        Detail([
            of(Placement::Separate, true),
            of(Placement::Separate, true),
            of(Placement::Separate, false),
            of(Placement::Separate, false),
            of(Placement::Separate, false),
            of(Placement::Grouped, false),
            of(Placement::Separate, false),
        ])
    }
    /// A fenced `ui` block is the model's code, and stays that.
    fn code_block_lang(&self, _: &str) -> bool {
        false
    }
    fn fold_user_messages(&self) -> bool {
        true
    }
    // What would start another program or write a file on a click.
    fn context_menu(
        &mut self,
        _: session_view::images::menu::MenuAt,
        _: rune::PointerPress,
        _: &mut Tx,
    ) {
    }
    fn open_file(&mut self, _: std::path::PathBuf) {}
    fn reveal_file(&mut self, _: &std::path::Path) -> bool {
        false
    }
    fn save_tool_output(&mut self, _: &str, _: &str, _: &mut Tx) {}
    session_view::delegate_view_state!(view);
}
