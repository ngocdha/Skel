//! The interface running: the thread that keeps its state and draws it, the terminal it is shown
//! in, and the way in for the session's events.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::io;
use std::io::IsTerminal;
use std::io::Write as _;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::mpsc;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;

use serde::Deserialize;
use serde::Serialize;

use crate::Event;
use crate::Request;
use crate::Session;
use crate::app::Action;
use crate::app::App;
use crate::attention;
use crate::git;
use crate::git::Git;
use crate::live;
use crate::mention::Files;
use crate::relay;
use crate::screen::Cursor;
use crate::screen::Screen;
use crate::terminal;
use crate::text::Line;
use crate::wire::Down;
use crate::wire::Look;
use crate::wire::Up;

/// How long the interface waits for input while nothing moves.
const IDLE: Duration = Duration::from_secs(1);

/// The least time between two frames that show only more of a response that is coming. A fast model
/// sends a hundred pieces a second and more, and nobody sees as many frames.
const APART: Duration = Duration::from_millis(33);

/// When the screen is drawn next: at once, whatever happened, unless that can wait.
struct Beat {
    drawn: Option<Instant>,
    /// Something is yet to be drawn that cannot.
    urgent: bool,
}

impl Beat {
    fn new() -> Self {
        Self {
            drawn: None,
            urgent: true,
        }
    }

    /// `input` came. What the person does and what is done waits for nothing.
    fn takes(&mut self, input: &Input) {
        self.urgent |= !matches!(
            input,
            Input::Event(Event::Preview(_)) | Input::Up(_, Up::Drawn(_), _)
        );
    }

    /// How long the next frame waits; `None` when it is due.
    fn waits(&self, now: Instant) -> Option<Duration> {
        let next = self.drawn.filter(|_| !self.urgent)? + APART;
        Some(next.saturating_duration_since(now)).filter(|left| !left.is_zero())
    }

    /// The time for a frame came, and it was drawn unless the terminal takes none yet.
    fn beats(&mut self, now: Instant, drawn: bool) {
        self.drawn = Some(now);
        self.urgent &= !drawn;
    }
}

/// What the interface's thread takes.
pub(crate) enum Input {
    Event(Event),
    Files(Vec<String>),
    Git(Option<Git>),
    /// What a terminal says, by its number, and the way to it.
    Up(u64, Up, Sender<Down>),
    /// The person at the terminal with this number says this as they come in.
    Prompt(u64, String),
    /// The terminal with this number lost its place to another one.
    Revoked(u64),
}

/// Which terminal shows the session. One at a time does.
#[derive(Default)]
struct Door {
    holder: Option<(u64, Option<Visitor>)>,
    last: u64,
    /// The visitors who were let in, each with their latest visit.
    known: HashMap<String, u32>,
    /// The session ends, and takes no terminal any more.
    closed: bool,
    /// When a terminal last came or went.
    used: Option<SystemTime>,
    /// The way to each terminal whose connection is open, also when it has lost its place or left.
    downs: HashMap<u64, Sender<Down>>,
    /// How the session ended, for those who are connected only now.
    word: Option<Down>,
}

/// A person's `skel --ssh`, whose connections can be lost and made again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Visitor {
    pub name: String,
    /// Which of their connections this is. An earlier one can still be there and try to come in
    /// when the network it came by is gone.
    pub visit: u32,
}

/// What became of asking for the session's one place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// It is the terminal's with this number.
    Yes(u64),
    /// Another terminal has it.
    Busy,
    /// The session ends.
    Closed,
}

/// The way to a running interface for the terminals that come and go.
#[derive(Clone)]
pub struct Entrance {
    inbox: Sender<Input>,
    door: Arc<Mutex<Door>>,
}

impl Entrance {
    fn door(&self) -> MutexGuard<'_, Door> {
        self.door.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for the place. Whoever holds it loses it to a later visit of the same visitor, or to
    /// one that wants it anyway. A visitor may want that once: when their connection is made again,
    /// someone they lost the session to keeps it.
    pub fn claim(&self, visitor: Option<Visitor>, take_over: bool) -> Claim {
        let mut door = self.door();
        if door.closed {
            return Claim::Closed;
        }
        let latest = visitor
            .as_ref()
            .and_then(|own| door.known.get(&own.name).copied());
        // A visit from before the last one comes too late, also when that one has left again.
        if let (Some(latest), Some(own)) = (latest, &visitor)
            && own.visit <= latest
        {
            return Claim::Busy;
        }
        if let Some((holder, own)) = &door.holder {
            let same = own
                .as_ref()
                .zip(visitor.as_ref())
                .is_some_and(|(own, new)| own.name == new.name);
            if !same && !(take_over && latest.is_none()) {
                return Claim::Busy;
            }
            let _ = self.inbox.send(Input::Revoked(*holder));
        }
        door.last += 1;
        let number = door.last;
        if let Some(own) = &visitor {
            door.known.insert(own.name.clone(), own.visit);
        }
        door.holder = Some((number, visitor));
        door.used = Some(SystemTime::now());
        Claim::Yes(number)
    }

    /// The terminal with this number is gone.
    fn release(&self, number: u64) {
        let mut door = self.door();
        let held = door.holder.take_if(|(holder, _)| *holder == number);
        if held.is_some() {
            door.used = Some(SystemTime::now());
        }
    }

    /// The terminal with this number, which had the place, never came. The session takes no other
    /// one then, unless another has the place already; whether it takes none.
    pub fn give_up(&self, number: u64) -> bool {
        let mut door = self.door();
        door.holder.take_if(|(holder, _)| *holder == number);
        door.closed |= door.holder.is_none();
        door.closed
    }

    /// The connection of the terminal with this number is read to its end.
    #[cfg(unix)]
    fn disconnected(&self, number: u64) {
        self.door().downs.remove(&number);
        self.release(number);
    }

    /// Whether a terminal has yet to hear all that it was sent, or is about to be connected.
    pub fn occupied(&self) -> bool {
        let door = self.door();
        door.holder.is_some() || !door.downs.is_empty()
    }

    /// The last word for all that are connected, and for those who will be.
    fn over(&self, word: Down) {
        let mut door = self.door();
        for down in door.downs.values() {
            let _ = down.send(word.clone());
        }
        door.word = Some(word);
    }

    pub fn attached(&self) -> bool {
        self.door().holder.is_some()
    }

    /// When a terminal last came to the session or left it.
    pub fn used(&self) -> Option<SystemTime> {
        self.door().used
    }

    /// Whether the session ends.
    pub fn closed(&self) -> bool {
        self.door().closed
    }

    /// Takes no terminal any more. Without `anyway` only if there is none now; whether it did.
    pub fn close(&self, anyway: bool) -> bool {
        let mut door = self.door();
        door.closed |= anyway || door.holder.is_none();
        door.closed
    }

    /// Shows the session in the terminal at the other end of `stream`, which holds the place
    /// `number`, and says `prompt` for its person.
    #[cfg(unix)]
    pub fn attach(
        &self,
        stream: std::os::unix::net::UnixStream,
        number: u64,
        prompt: Option<String>,
    ) -> io::Result<()> {
        let opened = self.connect(stream, number, prompt);
        if opened.is_err() {
            // Else nobody would hold the place, and nobody could have it.
            self.release(number);
        }
        opened
    }

    #[cfg(unix)]
    fn connect(
        &self,
        stream: std::os::unix::net::UnixStream,
        number: u64,
        prompt: Option<String>,
    ) -> io::Result<()> {
        use crate::wire;

        let (down, downs) = mpsc::channel::<Down>();
        let mut writer = stream.try_clone()?;
        std::thread::Builder::new()
            .name("skel-to-terminal".into())
            .spawn(move || {
                for down in downs {
                    // What the person did before their terminal went is still read.
                    if wire::send(&mut writer, &down).is_err() {
                        return;
                    }
                }
                // Nothing more comes: the session is over, or this terminal's part in it.
                let _ = writer.shutdown(std::net::Shutdown::Write);
            })?;
        if let Some(prompt) = prompt {
            let _ = self.inbox.send(Input::Prompt(number, prompt));
        }
        {
            let mut door = self.door();
            if let Some(word) = &door.word {
                let _ = down.send(word.clone());
            }
            door.downs.insert(number, down.clone());
        }
        let own = self.clone();
        let reads = std::thread::Builder::new()
            .name("skel-from-terminal".into())
            .spawn(move || {
                let mut reader = io::BufReader::new(stream);
                // To its end, also when the interface is over: that is how the last word is known
                // to have arrived.
                while let Ok(up) = wire::receive::<Up>(&mut reader) {
                    let _ = own.inbox.send(Input::Up(number, up, down.clone()));
                }
                let _ = own.inbox.send(Input::Up(number, Up::Gone, down));
                own.disconnected(number);
            });
        if reads.is_err() {
            self.disconnected(number);
        }
        reads.map(drop)
    }
}

/// The interface running. Dropping it ends it, and gives the terminal back.
pub struct Ui {
    entrance: Entrance,
    thread: Option<JoinHandle<()>>,
    /// The thread that has this process's terminal, the way to it, and what to say after it.
    own: Option<(JoinHandle<Option<String>>, Sender<Down>)>,
}

/// Takes the terminal and starts drawing; `send` is called with what the person wants. Fails
/// without having changed the terminal when it is not one that can be drawn on.
pub fn start(session: Session, send: impl Fn(Request) + Send + 'static) -> io::Result<Ui> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("the interface needs a terminal"));
    }
    let taken = relay::take()?;
    let started = host(session, send).and_then(|ui| own(ui, taken));
    if started.is_err() {
        terminal::restore();
    }
    started
}

/// Shows `ui` in this process's terminal.
fn own(mut ui: Ui, taken: relay::Taken) -> io::Result<Ui> {
    let entrance = &ui.entrance;
    let Claim::Yes(number) = entrance.claim(None, false) else {
        return Err(io::Error::other("the interface has a terminal already"));
    };
    let (down, downs) = mpsc::channel();
    let inbox = entrance.inbox.clone();
    let way = down.clone();
    let up = move |up| inbox.send(Input::Up(number, up, down.clone())).is_ok();
    up(Up::Here(taken.look));
    let keys = up.clone();
    std::thread::Builder::new()
        .name("skel-keys".into())
        .spawn(move || terminal::read_keys(taken.late, keys))?;
    let shown = std::thread::Builder::new()
        .name("skel-terminal".into())
        .spawn(move || match relay::show(downs.into_iter(), &up) {
            Some(Down::Leave { farewell }) => farewell,
            _ => None,
        })?;
    ui.own = Some((shown, way));
    Ok(ui)
}

/// Starts the interface without a terminal. [`Entrance::attach`] gives it one.
pub fn host(session: Session, send: impl Fn(Request) + Send + 'static) -> io::Result<Ui> {
    let (inbox, taken) = mpsc::channel();
    let state = inbox.clone();
    let look = git::watch(session.cwd.clone(), move |git| {
        let _ = state.send(Input::Git(git));
    });
    let listed = inbox.clone();
    let files = Files::new(
        session.cwd.clone(),
        Arc::new(move |list| {
            let _ = listed.send(Input::Files(list));
        }),
    );
    let mut app = App::new(session, (80, 24), false, Instant::now());
    app.files = files;
    let entrance = Entrance {
        inbox,
        door: Arc::default(),
    };
    let door = entrance.clone();
    let thread = std::thread::Builder::new()
        .name("skel-interface".into())
        .spawn(move || run(app, &taken, &door, &look, &send))?;
    Ok(Ui {
        entrance,
        thread: Some(thread),
        own: None,
    })
}

type Drawn = (Vec<Line>, Option<Cursor>);

/// The terminal that shows the session.
struct Port {
    number: u64,
    down: Sender<Down>,
    look: Look,
    screen: Screen<Vec<u8>>,
    shown: Option<Drawn>,
    titled: String,
    frames: u64,
    /// The frame that is on its way to the screen, and whether the card in front is in it first.
    waits: Option<u64>,
    /// The card in front as it was drawn last.
    card: Option<u64>,
    /// The person's editor has the terminal, or their shell.
    away: bool,
    /// What was typed for the time after that.
    typed: Vec<Up>,
    folder: String,
}

impl Port {
    fn new(number: u64, down: Sender<Down>, look: Look, folder: String) -> Self {
        Self {
            number,
            down,
            screen: Screen::new(vec![], look.paint).linked(look.links),
            look,
            shown: None,
            titled: String::new(),
            frames: 0,
            waits: None,
            card: None,
            away: false,
            typed: vec![],
            folder,
        }
    }

    fn send(&self, down: Down) {
        // One that is gone says so itself.
        let _ = self.down.send(down);
    }

    /// What the screen wrote since the last call.
    fn text(&mut self) -> String {
        let bytes = std::mem::take(self.screen.output());
        String::from_utf8(bytes).unwrap_or_default()
    }

    /// Draws what changed, unless the last frame is not on the screen yet: a slow terminal gets
    /// fewer frames, and the session never waits for it. Whether what there is now is drawn.
    fn draw(&mut self, app: &mut App, now: Instant) -> bool {
        if self.away || self.waits.is_some() {
            return false;
        }
        let finished = app.take_finished();
        let drawn = live::render(app, now);
        let front = app.front_card();
        if finished.is_empty() && self.shown.as_ref() == Some(&drawn) {
            // Another card that looks the same is on the screen too.
            self.card = front;
            app.card_drawn(self.card, Instant::now());
        } else {
            // Writing to memory does not fail.
            let _ = self
                .screen
                .frame(&finished, &drawn.0, drawn.1, app.width, app.height);
            self.shown = Some(drawn);
            self.card = front;
            self.frames += 1;
            self.waits = Some(self.frames);
            let (number, text) = (self.frames, self.text());
            self.send(Down::Frame { number, text });
        }
        let title = app.watch.state.title(&self.folder, self.look.ascii);
        if self.titled != title {
            self.send(Down::Say(terminal::titled(&title)));
            self.titled = title;
        }
        true
    }

    /// Takes the live rows away, with everything drawn so far above them.
    fn clear(&mut self, app: &mut App) {
        let finished = app.take_finished();
        let _ = self
            .screen
            .frame(&finished, &[], None, app.width, app.height);
        let _ = self.screen.clear();
        let text = self.text();
        self.send(Down::Say(text));
    }

    /// The terminal is something else's for a while.
    fn hand_over(&mut self, app: &mut App, to: Down) {
        self.clear(app);
        self.send(to);
        self.away = true;
    }

    /// The window may have changed while something else had the terminal, and so may its focus.
    fn came_back(&mut self, app: &mut App, size: (u16, u16)) {
        app.watch.focused = None;
        self.away = false;
        self.titled.clear();
        // Nobody has seen its card again yet. What was typed meanwhile is not an answer.
        for card in &mut app.approvals {
            card.unseen();
        }
        self.resize(app, size);
    }

    fn resize(&mut self, app: &mut App, size: (u16, u16)) {
        let before = (app.width, app.height);
        app.resized(size);
        // A lower window drops rows, and a narrower one wraps them.
        if before != (app.width, app.height) {
            self.screen.resized(app.width);
        }
        self.shown = None;
    }
}

/// Runs until the person leaves or the session is over.
fn run(
    mut app: App,
    taken: &mpsc::Receiver<Input>,
    door: &Entrance,
    look: &Sender<()>,
    send: &dyn Fn(Request),
) {
    let folder = {
        let cwd = &app.session.cwd;
        let name = cwd.file_name().unwrap_or(cwd.as_os_str());
        name.to_string_lossy().into_owned()
    };
    let mut port: Option<Port> = None;
    let mut over = false;
    let mut lost = false;
    let mut resting = false;
    let mut beat = Beat::new();
    // What the persons at terminals that are not ready yet came to say, by their numbers.
    let mut prompts: HashMap<u64, String> = HashMap::new();
    // The terminals that lost the session while their editors were open, each with its draft. More
    // than one can be on its way: whoever comes next can lose the session too.
    let mut late: Vec<(u64, String)> = vec![];
    while !over {
        if let Some(alert) = app.watch.due(Instant::now()) {
            // Behind the person's editor it would come only once they are back.
            let tells = |port: &&Port| !app.session.alerts.silent && !port.away;
            if let Some(port) = port.as_ref().filter(tells) {
                let way = app.session.alerts.way.unwrap_or(port.look.way);
                let alert = attention::sequence(alert, &folder, way, port.look.tmux);
                port.send(Down::Say(alert));
            }
            app.outbox.push(Request::Alert(alert));
        }
        for request in app.outbox.drain(..) {
            send(request);
        }
        // After every request before it, so that whoever hears it knows of them.
        let rests = app.resting() && late.is_empty() && !door.attached();
        if app.session.detachable && resting != rests {
            resting = rests;
            send(Request::Resting(resting));
        }
        if std::mem::take(&mut app.stale) {
            let _ = look.send(());
        }
        let now = Instant::now();
        let later = beat.waits(now);
        if later.is_none() {
            app.frame(now);
            let drawn = port.as_mut().is_none_or(|port| port.draw(&mut app, now));
            beat.beats(now, drawn);
        }
        let seen = port.is_some();
        let wait = if seen && app.moving(now) {
            live::FRAME
        } else {
            IDLE
        };
        let wait = app.watch.wait(now).map_or(wait, |due| due.min(wait));
        let wait = later.map_or(wait, |later| later.min(wait));
        let first = match taken.recv_timeout(wait) {
            Ok(input) => Some(input),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Everything that came at once is drawn once.
        let mut inputs: VecDeque<Input> = first.into_iter().chain(taken.try_iter()).collect();
        while let Some(input) = inputs.pop_front() {
            beat.takes(&input);
            let now = Instant::now();
            let action = match input {
                Input::Event(event) => app.event(event, now),
                Input::Files(list) => {
                    app.files.loaded(list);
                    None
                }
                Input::Git(git) => {
                    // A read that failed keeps what was known.
                    app.git = git.or(app.git.take());
                    None
                }
                Input::Prompt(number, text) => {
                    prompts.insert(number, text);
                    None
                }
                Input::Revoked(number) => {
                    if let Some(old) = port.take_if(|port| port.number == number) {
                        old.send(Down::Taken);
                        late.extend(app.left().map(|draft| (number, draft)));
                    }
                    None
                }
                Input::Up(number, Up::Here(mut look), down) => {
                    look.paint = look.paint.themed(app.session.theme);
                    // One that lost its place before it was ready is told so.
                    let holds = door.door().holder.as_ref().map(|(holder, _)| *holder);
                    let prompt = prompts.remove(&number);
                    if holds == Some(number) {
                        app.shown_on(&look, now);
                        port = Some(Port::new(number, down, look, folder.clone()));
                        // Only now, so that what happened before it is among what is printed.
                        if let Some(text) = prompt {
                            app.say(text, now);
                            app.seen(now);
                        }
                    } else {
                        let _ = down.send(Down::Taken);
                    }
                    None
                }
                Input::Up(number, up, _) => match &mut port {
                    Some(own) if own.number == number => match up {
                        Up::Gone => {
                            port = None;
                            app.left();
                            // An ordinary session goes with its terminal.
                            lost = !app.session.detachable;
                            None
                        }
                        // The keys are the editor's or the shell's by now, but for those that
                        // came first. They are for the composer as it is after that.
                        up @ (Up::Key(_) | Up::Paste(_)) if own.away => {
                            own.typed.push(up);
                            None
                        }
                        up => {
                            let action = told(&mut app, own, up, now);
                            if !own.away {
                                for up in own.typed.drain(..).rev() {
                                    inputs.push_front(Input::Up(number, up, own.down.clone()));
                                }
                            }
                            action
                        }
                    },
                    // From a terminal that lost its place. Only what its person wrote counts.
                    _ => {
                        if up == Up::Gone {
                            prompts.remove(&number);
                        }
                        let left = matches!(up, Up::Edited { .. } | Up::Gone);
                        let at = late.iter().position(|(own, _)| left && *own == number);
                        let draft = at.map(|at| late.remove(at));
                        if let (Some((_, draft)), Up::Edited { text, .. }) = (draft, up) {
                            app.edited_late(&draft, &text);
                        }
                        None
                    }
                },
            };
            if lost {
                over = true;
                break;
            }
            let Some(own) = &mut port else {
                over |= action == Some(Action::Quit);
                if over {
                    break;
                }
                continue;
            };
            match action {
                Some(Action::Quit) => {
                    over = true;
                    break;
                }
                Some(Action::Copy(text)) => own.send(Down::Copy(text)),
                // One from before files would end at a message that it does not know.
                Some(Action::Write { .. }) if !own.look.files => app.refuse(
                    "the Skel in this terminal is from before /copy FILE · come back with a \
                     newer one"
                        .into(),
                    now,
                ),
                Some(Action::Write { text, to }) => {
                    let host = app.session.via.clone();
                    own.send(Down::Write { text, to, host });
                }
                Some(Action::Editor) => {
                    let text = app.lend();
                    own.hand_over(&mut app, Down::Editor(text));
                }
                Some(Action::Suspend) => own.hand_over(&mut app, Down::Suspend),
                Some(Action::TurnPage) => {
                    // What a slow terminal has yet to get goes before the page.
                    let finished = app.take_finished();
                    let (width, height) = (app.width, app.height);
                    let _ = own.screen.frame(&finished, &[], None, width, height);
                    let _ = own.screen.turn_page(app.height);
                    app.print_page();
                    own.shown = None;
                }
                Some(Action::Detach) => {
                    own.clear(&mut app);
                    own.send(Down::Detached {
                        farewell: app.detached(),
                    });
                    door.release(own.number);
                    port = None;
                    app.left();
                }
                None => {}
            }
        }
    }
    // What the person said last is sent before the session hears that they left.
    for request in app.outbox.drain(..) {
        send(request);
    }
    if let Some(port) = &mut port {
        port.clear(&mut app);
        port.send(Down::Leave {
            farewell: app.farewell(),
        });
    }
    send(match () {
        () if lost => Request::Lost,
        () if app.anew => Request::Anew,
        () => Request::Quit,
    });
}

/// What the terminal that shows the session says.
fn told(app: &mut App, port: &mut Port, up: Up, now: Instant) -> Option<Action> {
    match up {
        Up::Key(key) => return app.key(key, now),
        Up::Paste(text) => app.paste(&text, now),
        Up::Resize(width, height) => port.resize(app, (width, height)),
        Up::Focus(focused) => app.watch.focused = Some(focused),
        Up::Drawn(number) => {
            if port.waits.take_if(|waits| *waits == number).is_some() {
                app.card_drawn(port.card, now);
            }
        }
        Up::Copied(notice) => match notice.split(' ').next() {
            Some("copied" | "wrote") => app.done(notice, now),
            Some("sent") => app.notice(notice, now),
            _ => app.refuse(notice, now),
        },
        Up::Edited { text, size } => {
            app.edited(&text);
            port.came_back(app, size);
        }
        Up::Back { size } => port.came_back(app, size),
        Up::Here(_) | Up::Gone => {}
    }
    None
}

impl Ui {
    /// Tells the interface what happened.
    pub fn send(&self, event: Event) {
        let _ = self.entrance.inbox.send(Input::Event(event));
    }

    /// The way in for terminals of other processes.
    pub fn entrance(&self) -> Entrance {
        self.entrance.clone()
    }

    fn end(&mut self) {
        self.entrance.close(true);
        self.send(Event::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    /// Ends the interface. The terminals that are connected wait for the last word.
    pub fn finish(mut self) -> Last {
        self.end();
        Last(self.entrance.clone())
    }
}

/// The way to the terminals that a session had as it ended.
pub struct Last(Entrance);

impl Last {
    /// The session's process is done. Its terminals end with the same status, one that was let in
    /// too late to be shown anything too.
    pub fn over(self, code: u8, error: Option<String>) {
        self.0.over(Down::Over { code, error });
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.end();
        let Some((own, way)) = self.own.take() else {
            return;
        };
        // Heard only when the interface did not come to say it itself.
        let _ = way.send(Down::Leave { farewell: None });
        let farewell = own.join().ok().flatten();
        terminal::restore();
        if let Some(farewell) = farewell {
            // The terminal may be gone, which must not stop the session from ending in order.
            let _ = writeln!(io::stdout(), "{}", crate::printable(&farewell));
        }
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
