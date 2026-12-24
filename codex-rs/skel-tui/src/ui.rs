//! The interface running: the thread that owns the terminal, the one that reads its keys, and
//! the way in for the session's events.

use std::io;
use std::io::IsTerminal;
use std::io::Write as _;
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyEvent;

use crate::Event;
use crate::Request;
use crate::Session;
use crate::app::Action;
use crate::app::App;
use crate::clipboard;
use crate::git;
use crate::git::Git;
use crate::live;
use crate::mention::Files;
use crate::printable::one_row;
use crate::screen::Cursor;
use crate::screen::Screen;
use crate::style::Paint;
use crate::terminal;
use crate::text::Line;

/// How long the interface waits for input while nothing moves.
const IDLE: Duration = Duration::from_secs(1);

/// What the interface's thread takes.
pub(crate) enum Input {
    Event(Event),
    Key(KeyEvent),
    Paste(String),
    Resize(u16, u16),
    Files(Vec<String>),
    Git(Option<Git>),
}

/// The interface running. Dropping it gives the terminal back.
pub struct Ui {
    inbox: Sender<Input>,
    thread: Option<JoinHandle<Option<String>>>,
}

/// Takes the terminal and starts drawing; `send` is called with what the person wants. Fails
/// without having changed the terminal when it is not one that can be drawn on.
pub fn start(session: Session, send: impl Fn(Request) + Send + 'static) -> io::Result<Ui> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("the interface needs a terminal"));
    }
    let size = crossterm::terminal::size()?;
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        terminal::restore();
        previous(info);
    }));
    let started = terminal::enter().and_then(|()| run(session, size, send));
    if started.is_err() {
        terminal::restore();
    }
    started
}

fn run(
    session: Session,
    size: (u16, u16),
    send: impl Fn(Request) + Send + 'static,
) -> io::Result<Ui> {
    let ground = terminal::ground();
    let paint = Paint::detect(ground.light);
    let (inbox, taken) = mpsc::channel();

    let keys = inbox.clone();
    std::thread::Builder::new()
        .name("skel-keys".into())
        .spawn(move || terminal::read_keys(!ground.answered, |input| keys.send(input).is_ok()))?;

    let state = inbox.clone();
    let look = git::watch(session.cwd.clone(), move |git| {
        let _ = state.send(Input::Git(git));
    });
    let listed = inbox.clone();
    let files = Files::new(
        session.cwd.clone(),
        Box::new(move |list| {
            let _ = listed.send(Input::Files(list));
        }),
    );

    let folder = session.cwd.file_name().unwrap_or_default();
    terminal::title(&format!("╱ skel · {}", one_row(&folder.to_string_lossy())));

    let mut app = App::new(session, size, paint.panels(), Instant::now());
    app.files = files;
    if !ground.typed.is_empty() {
        app.composer.set(&ground.typed);
    }
    let screen = Screen::new(terminal::out(), paint);
    let thread = std::thread::Builder::new()
        .name("skel-interface".into())
        .spawn(move || draw(app, screen, &taken, &look, &send))?;
    Ok(Ui {
        inbox,
        thread: Some(thread),
    })
}

type Drawn = (Vec<Line>, Option<Cursor>);

/// Runs until the person leaves or the session is over; what to say then.
fn draw(
    mut app: App,
    mut screen: Screen<Box<dyn io::Write + Send>>,
    taken: &mpsc::Receiver<Input>,
    look: &Sender<()>,
    send: &dyn Fn(Request),
) -> Option<String> {
    let mut shown: Option<Drawn> = None;
    let mut over = false;
    let mut lost = false;
    while !over {
        for request in app.outbox.drain(..) {
            send(request);
        }
        if std::mem::take(&mut app.stale) {
            let _ = look.send(());
        }
        let now = Instant::now();
        app.frame(now);
        let finished = app.take_finished();
        let drawn = live::render(&app, now);
        if !finished.is_empty() || shown.as_ref() != Some(&drawn) {
            let size = (app.width, app.height);
            // Nowhere to draw any more: the terminal is gone, and the session with it.
            if screen
                .frame(&finished, &drawn.0, drawn.1, size.0, size.1)
                .is_err()
            {
                lost = true;
                break;
            }
            shown = Some(drawn);
        }
        app.card_drawn(Instant::now());
        let wait = if app.moving(now) { live::FRAME } else { IDLE };
        let first = match taken.recv_timeout(wait) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Everything that came at once is drawn once.
        for input in first.into_iter().chain(taken.try_iter()) {
            let now = Instant::now();
            let action = match input {
                Input::Event(event) => app.event(event, now),
                Input::Key(key) => app.key(key, now),
                Input::Paste(text) => {
                    app.paste(&text);
                    None
                }
                Input::Resize(width, height) => {
                    resize(&mut app, &mut screen, (width, height));
                    shown = None;
                    None
                }
                Input::Files(list) => {
                    app.files.loaded(list);
                    None
                }
                Input::Git(git) => {
                    // A read that failed keeps what was known.
                    app.git = git.or(app.git.take());
                    None
                }
            };
            match action {
                Some(Action::Quit) => {
                    over = true;
                    break;
                }
                Some(Action::Copy(text)) => app.notice(clipboard::copy(&text), now),
                Some(Action::Editor) => {
                    let _ = screen.clear();
                    let text = terminal::editor(&app.composer.text());
                    app.composer.restore(text.trim_end_matches('\n'));
                    came_back(&mut app, &mut screen);
                    shown = None;
                }
                Some(Action::Suspend) => {
                    let _ = screen.clear();
                    terminal::suspend();
                    came_back(&mut app, &mut screen);
                    shown = None;
                }
                Some(Action::TurnPage) => {
                    let _ = screen.turn_page(app.height);
                    app.print_page();
                    shown = None;
                }
                None => {}
            }
        }
    }
    let finished = app.take_finished();
    let _ = screen.frame(&finished, &[], None, app.width, app.height);
    let _ = screen.clear();
    send(if lost { Request::Lost } else { Request::Quit });
    app.farewell()
}

/// The window may have changed while something else had the terminal.
fn came_back(app: &mut App, screen: &mut Screen<Box<dyn io::Write + Send>>) {
    if let Ok(size) = crossterm::terminal::size() {
        resize(app, screen, size);
    }
}

fn resize<W: io::Write>(app: &mut App, screen: &mut Screen<W>, (width, height): (u16, u16)) {
    let (width, height) = (usize::from(width).max(1), usize::from(height).max(1));
    // A lower window drops rows, and a narrower one wraps them.
    if (width, height) != (app.width, app.height) {
        screen.resized(width);
    }
    (app.width, app.height) = (width, height);
}

impl Ui {
    /// Tells the interface what happened.
    pub fn send(&self, event: Event) {
        let _ = self.inbox.send(Input::Event(event));
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.send(Event::Quit);
        let farewell = self.thread.take().and_then(|thread| thread.join().ok());
        terminal::restore();
        if let Some(farewell) = farewell.flatten() {
            // The terminal may be gone, which must not stop the session from ending in order.
            let _ = writeln!(io::stdout(), "{}", crate::printable(&farewell));
        }
    }
}
