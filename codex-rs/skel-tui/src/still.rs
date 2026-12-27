//! The interface at one moment, as the text a terminal would get, for looking at many of them side
//! by side. State, keys and drawing are the real ones. Only the clock is not: it moves when
//! [`Window::wait`] says so, and as far as that at once.

use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Event;
use crate::Session;
use crate::Way;
use crate::app::App;
use crate::git;
use crate::live;
use crate::screen::Block;
use crate::screen::Screen;
use crate::style::Depth;
use crate::style::Paint;
use crate::wire::Look;

/// What the terminal shows colours like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    /// All colours, on a dark or on a light background.
    Dark,
    Light,
    /// 256 colours on a dark background.
    Indexed,
    /// The terminal's own sixteen.
    Terminal,
    /// None.
    Plain,
}

impl Palette {
    fn paint(self) -> Paint {
        // As the gallery's page has them.
        let ground = match self {
            Self::Dark | Self::Indexed => Some([0x1E; 3]),
            Self::Light => Some([0xFF; 3]),
            Self::Terminal | Self::Plain => None,
        };
        let (depth, light) = match self {
            Self::Dark => (Depth::True, Some(false)),
            Self::Light => (Depth::True, Some(true)),
            Self::Indexed => (Depth::Indexed, Some(false)),
            Self::Terminal => (Depth::Ansi, None),
            Self::Plain => (Depth::None, None),
        };
        Paint {
            depth,
            light,
            ground,
        }
    }
}

/// A terminal window with a session in it.
pub struct Window {
    app: App,
    now: Instant,
    paint: Paint,
    /// Every block printed so far, the header first.
    printed: Vec<Block>,
    /// Whether the header is drawn once it is among them.
    headed: bool,
}

impl Window {
    /// Without `headed` the header is left out once it is printed, as if it had scrolled away.
    pub fn new(session: Session, size: (u16, u16), palette: Palette, headed: bool) -> Self {
        let (now, paint) = (Instant::now(), palette.paint());
        let mut app = App::new(session, size, paint.panels(), now);
        let look = Look {
            size,
            typed: String::new(),
            paint,
            way: Way::Bell,
            ascii: false,
            tmux: false,
            links: false,
            files: false,
            shift_enter: true,
            joins: false,
        };
        app.shown_on(&look, now);
        Self {
            app,
            now,
            paint,
            printed: vec![],
            headed,
        }
    }

    pub fn event(&mut self, event: Event) {
        self.app.event(event, self.now);
        self.step();
    }

    /// Presses a key. What only a terminal can do for one, such as to copy, is left out.
    pub fn press(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        self.app.key(KeyEvent::new(code, modifiers), self.now);
        self.step();
    }

    /// Types `text` a key at a time.
    pub fn enter(&mut self, text: &str) {
        for c in text.chars() {
            self.press(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    /// Lets time pass, a frame at a time as when the interface runs.
    pub fn wait(&mut self, time: Duration) {
        let until = self.now + time;
        while self.now < until {
            self.now = until.min(self.now + live::FRAME);
            self.step();
        }
    }

    /// The project's files, for `@`.
    pub fn files(&mut self, list: &[&str]) {
        let list = list.iter().map(ToString::to_string).collect();
        self.app.files.loaded(list);
    }

    /// The project's state, as `git status --porcelain=v2 --branch` says it.
    pub fn git(&mut self, status: &str) {
        self.app.git = Some(git::parse(status));
    }

    /// Everything printed so far and the live rows under it, as one frame on an empty screen.
    pub fn draw(&mut self) -> String {
        self.step();
        let (rows, cursor) = live::render(&self.app, self.now);
        let mut screen = Screen::new(vec![], self.paint);
        let (width, height) = (self.app.width, self.app.height);
        let printed = self.printed.get(usize::from(!self.headed)..);
        // Writing to memory does not fail.
        let _ = screen.frame(printed.unwrap_or_default(), &rows, cursor, width, height);
        String::from_utf8_lossy(screen.output()).into_owned()
    }

    fn step(&mut self) {
        self.app.frame(self.now);
        self.printed.extend(self.app.take_finished());
        let front = self.app.front_card();
        self.app.card_drawn(front, self.now);
    }
}
