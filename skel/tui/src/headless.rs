//! The interface without a terminal: the same state, keys and rows, driven from outside. Skel's
//! model of the session runs it in every order that events and keys can come in.
//!
//! Only the thread that owns the terminal is missing, so a key is taken as soon as it is pressed.

use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Event;
use crate::Request;
use crate::Session;
use crate::Tool;
use crate::Way;
use crate::app::App;
use crate::style::Paint;
use crate::text::Line;
use crate::wire::Look;

const WIDTH: u16 = 80;

/// The keys that do more than type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Sends what is typed.
    Enter,
    /// Keeps what is typed for after the turn.
    Tab,
    Escape,
    Interrupt,
    /// The first choice of a card.
    Yes,
    /// Its second.
    No,
}

#[derive(Clone)]
pub struct Headless {
    app: App,
    now: Instant,
}

/// A call in the live rows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Live {
    pub id: String,
    pub tool: Tool,
    pub background: bool,
    pub printed: String,
}

/// What decides what the interface does next as far as the model's keys go, other than how long ago
/// things were. An open list and a card that was typed past are not in it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Shown {
    pub draft: String,
    /// Whether a turn is shown as running, and if so whether it was asked to stop.
    pub working: Option<bool>,
    pub calls: Vec<Live>,
    pub told: Vec<String>,
    pub opening: Vec<String>,
    pub later: Vec<String>,
    /// The approvals that wait, the one in front first, each with whether it takes keys.
    pub cards: Vec<(u64, bool)>,
    pub writing: Option<String>,
    /// What has come of a response that is not whole.
    pub coming: Option<String>,
    pub compacting: bool,
    /// The turn only makes room, or one that does was asked for: what is said waits.
    pub makes_room: bool,
}

impl Headless {
    pub fn new(session: Session) -> Self {
        let now = Instant::now();
        let mut own = Self {
            app: App::new(session, (WIDTH, 40), false, now),
            now,
        };
        // The first terminal.
        own.come_back();
        own
    }

    pub fn event(&mut self, event: Event) {
        self.app.event(event, self.now);
    }

    pub fn paste(&mut self, text: &str) {
        self.app.paste(text, self.now);
    }

    pub fn press(&mut self, key: Key) {
        let (code, modifiers) = match key {
            Key::Enter => (KeyCode::Enter, KeyModifiers::NONE),
            Key::Tab => (KeyCode::Tab, KeyModifiers::NONE),
            Key::Escape => (KeyCode::Esc, KeyModifiers::NONE),
            Key::Interrupt => (KeyCode::Char('c'), KeyModifiers::CONTROL),
            Key::Yes => (KeyCode::Char('1'), KeyModifiers::NONE),
            Key::No => (KeyCode::Char('2'), KeyModifiers::NONE),
        };
        self.app.key(KeyEvent::new(code, modifiers), self.now);
    }

    /// The rows are on the screen now.
    pub fn drawn(&mut self) {
        let front = self.app.front_card();
        self.app.card_drawn(front, self.now);
    }

    /// The terminal goes, and the session goes on.
    pub fn leave(&mut self) {
        self.app.left(self.now);
    }

    /// Another terminal shows the session; what it prints first, as text.
    pub fn come_back(&mut self) -> Vec<String> {
        let look = Look {
            size: (WIDTH, 40),
            typed: String::new(),
            paint: Paint::detect(None, None),
            way: Way::Bell,
            ascii: false,
            tmux: false,
            links: false,
            files: false,
            shift_enter: true,
            joins: false,
        };
        self.app.shown_on(&look, self.now);
        self.printed()
    }

    /// Whether the interface has nothing left to wait for.
    pub fn resting(&self) -> bool {
        self.app.resting()
    }

    /// Nothing is pressed for a while.
    pub fn wait(&mut self) {
        self.now += Duration::from_secs(5);
    }

    /// What the person asked for since the last call.
    pub fn requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.app.outbox)
    }

    /// The blocks that finished since the last call, as text.
    pub fn printed(&mut self) -> Vec<String> {
        self.app.frame(self.now);
        let blocks = self.app.take_finished().into_iter();
        let texts = blocks.map(|block| {
            let rows: Vec<String> = (block.draw)(WIDTH.into()).iter().map(Line::plain).collect();
            rows.join("\n")
        });
        texts.collect()
    }

    pub fn shown(&self) -> Shown {
        let app = &self.app;
        let live = app.calls.iter().map(|call| Live {
            id: call.id.clone(),
            tool: call.tool.clone(),
            background: call.background,
            printed: call.printed(),
        });
        Shown {
            draft: app.composer.text(),
            working: app.turn.as_ref().map(|turn| turn.stopping),
            calls: live.collect(),
            told: app.told.iter().cloned().collect(),
            opening: app.opening.clone(),
            later: app.later.iter().cloned().collect(),
            cards: app
                .approvals
                .iter()
                .map(|card| (card.ask.id, !card.settling(self.now)))
                .collect(),
            writing: app.answer.as_ref().map(|answer| answer.text().to_string()),
            coming: app
                .preview
                .as_ref()
                .map(|own| own.written().unwrap_or_default().to_string()),
            compacting: app.compacting,
            makes_room: app.makes_room(),
        }
    }
}

impl std::fmt::Debug for Headless {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.shown().fmt(f)
    }
}
