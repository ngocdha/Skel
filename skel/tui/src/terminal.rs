//! The terminal itself: its modes, the ground it draws on, the keys read from it, and what has
//! it for a while (the person's editor, a suspend).

use std::io;
use std::io::Write;
use std::sync::Condvar;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use crossterm::event::Event as Terminal;
use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;
use crossterm::event::KeyModifiers;

use crate::wire::Up;

/// The person's title is kept aside, bracketed paste is on, and keys are reported so that
/// Shift+Enter differs from Enter where the terminal can.
const ENTER: &str = "\x1b[22;0t\x1b[?2004h\x1b[>1u";
const LEAVE: &str = "\x1b[?1004l\x1b[<1u\x1b[?2004l\x1b[?25h\x1b[23;0t";
/// The terminal says when it gets the focus and when it loses it.
const FOCUS: &str = "\x1b[?1004h";

pub(crate) fn enter() -> io::Result<()> {
    crossterm::terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    out.write_all(ENTER.as_bytes()).and_then(|()| out.flush())
}

/// The terminal as it was: cooked, the cursor shown, nothing more reported.
pub fn restore() {
    // First, or a report of the focus could come once keys are echoed again.
    say(LEAVE);
    let _ = crossterm::terminal::disable_raw_mode();
}

/// As [`restore`], for a terminal that another machine drew on until its connection was lost, maybe
/// in the middle of a sequence. The modes of its line are the caller's.
pub fn recover() {
    // The end of a title or a question, of a frame, and of a colour.
    const ENDS: &str = "\x1b\\\x1b[?2026l\x1b[0m";
    // What the person's editor may have set there: a screen of its own, the mouse, the arrow keys
    // and the keypad, and the rows that scroll. The first and the last move the cursor to where it
    // was saved, so it is saved right before.
    const EDITOR: &str =
        "\x1b7\x1b[?1049l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1l\x1b>\x1b7\x1b[r\x1b8";
    say(&format!("{ENDS}{EDITOR}{LEAVE}\r\n\x1b[J"));
}

/// Takes back what a session of another machine asked of this terminal, or asks for it again: for
/// a while in which the shell has it.
pub fn lend(to_shell: bool) {
    if to_shell {
        say(LEAVE);
    } else {
        say(&format!("{ENTER}{FOCUS}"));
    }
}

/// Asks for the focus. A report would cut off what is typed before [`ground`] has its answers, so
/// this comes after it.
pub(crate) fn report_focus() {
    say(FOCUS);
}

/// What names the window. `title` must hold no control character.
pub(crate) fn titled(title: &str) -> String {
    format!("\x1b]0;{title}\x07")
}

/// Sends the terminal `sequence`, which draws nothing.
pub(crate) fn say(sequence: &str) {
    let mut out = io::stdout();
    let _ = out
        .write_all(sequence.as_bytes())
        .and_then(|()| out.flush());
}

/// Where frames are written: a descriptor of its own, so that a frame goes out in one write
/// instead of a line at a time.
#[cfg(unix)]
pub(crate) fn out() -> Box<dyn Write + Send> {
    use std::os::fd::AsFd;
    match io::stdout().as_fd().try_clone_to_owned() {
        Ok(own) => Box::new(std::fs::File::from(own)),
        Err(_) => Box::new(io::stdout()),
    }
}

#[cfg(not(unix))]
pub(crate) fn out() -> Box<dyn Write + Send> {
    Box::new(io::stdout())
}

/// What the terminal said of itself, and what the person typed meanwhile.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Ground {
    pub(crate) light: Option<bool>,
    /// The colour it has.
    pub(crate) colour: Option<[u8; 3]>,
    pub(crate) typed: String,
    /// It reports keys as [`ENTER`] asked, and so tells Shift+Enter from Enter.
    pub(crate) shift_enter: bool,
    /// It draws an emoji made of others as one sign.
    pub(crate) joins: bool,
    /// It said its name, which it says last.
    pub(crate) answered: bool,
}

/// How long the terminal may take to answer. Every one in use answers the last question, so
/// only a very slow line waits this long.
#[cfg(unix)]
const ANSWERS: Duration = Duration::from_millis(600);

/// What asks the terminal for its background (OSC 11), for how it reports keys, whether it draws an
/// emoji made of others as one (mode 2027), and then for its name, which ends the wait where it
/// knows none of these. The name is asked last for a late answer too: crossterm lets go of all of
/// these replies, but of the one about the mode only once the name follows. Terminal.app draws the
/// end of that question, so it is not asked there.
#[cfg(unix)]
fn question(program: Option<&str>) -> String {
    let joins = match program {
        Some("Apple_Terminal") => "",
        _ => "\x1b[?2027$p",
    };
    format!("\x1b]11;?\x1b\\\x1b[?u{joins}\x1b[c")
}

/// Asks the terminal, in raw mode and before the keys are read, what it is like.
#[cfg(unix)]
pub(crate) fn ground() -> Ground {
    let mut out = io::stdout();
    let program = std::env::var("TERM_PROGRAM").ok();
    let asked = out
        .write_all(question(program.as_deref()).as_bytes())
        .and_then(|()| out.flush());
    if asked.is_err() {
        return Ground::default();
    }
    let deadline = Instant::now() + ANSWERS;
    let mut got = vec![];
    while reply(&got, b"c").is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut poll = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `poll` is one valid pollfd that outlives the call.
        let ready = unsafe { libc::poll(&mut poll, 1, left.as_millis() as libc::c_int) };
        if ready <= 0 {
            break;
        }
        let mut bytes = [0u8; 256];
        // SAFETY: the buffer is valid for its length and outlives the call.
        let read = unsafe { libc::read(0, bytes.as_mut_ptr().cast(), bytes.len()) };
        match usize::try_from(read) {
            Ok(read) if read > 0 => got.extend_from_slice(&bytes[..read]),
            _ => break,
        }
    }
    answered(&got)
}

#[cfg(not(unix))]
pub(crate) fn ground() -> Ground {
    Ground::default()
}

/// What every reply about the terminal itself begins with.
#[cfg(unix)]
const REPLY: &[u8] = b"\x1b[?";

/// Where the reply that ends in `end` is in `got`, with only numbers before that: the terminal's
/// name ends in `c`, how it reports keys in `u`, and how a mode is set in `$y`.
#[cfg(unix)]
fn reply(got: &[u8], end: &[u8]) -> Option<std::ops::Range<usize>> {
    (0..got.len()).find_map(|start| {
        let rest = got[start..].strip_prefix(REPLY)?;
        let number = |b: &u8| b.is_ascii_digit() || *b == b';';
        let numbers = rest.iter().take_while(|b| number(b)).count();
        let whole = start..start + REPLY.len() + numbers + end.len();
        rest[numbers..].starts_with(end).then_some(whole)
    })
}

/// Takes that reply out of `got`; the numbers in it.
#[cfg(unix)]
fn taken(got: &mut Vec<u8>, end: &[u8]) -> Option<String> {
    let range = reply(got, end)?;
    let whole: Vec<u8> = got.drain(range).collect();
    let numbers = whole.strip_prefix(REPLY)?.strip_suffix(end)?;
    String::from_utf8(numbers.to_vec()).ok()
}

/// Reads the answers in `got`; what is left and can be read is what the person typed.
#[cfg(unix)]
fn answered(got: &[u8]) -> Ground {
    let mut rest = got.to_vec();
    let answered = taken(&mut rest, b"c").is_some();
    // The lowest bit is what [`ENTER`] asked for. A terminal can know of it and not do it.
    let shift_enter = taken(&mut rest, b"u")
        .and_then(|flags| flags.parse::<u32>().ok())
        .is_some_and(|flags| flags & 1 == 1);
    // Set, now or always. One that is not set, or not known, leaves each part as wide as it is.
    let mode = taken(&mut rest, b"$y");
    let joins = matches!(mode.as_deref(), Some("2027;1" | "2027;3"));
    let (mut light, mut colour) = (None, None);
    let open = b"\x1b]11;";
    if let Some(start) = rest.windows(open.len()).position(|five| five == open) {
        let body = &rest[start + open.len()..];
        let end = body.iter().position(|b| matches!(b, 0x07 | 0x1b));
        let said = String::from_utf8_lossy(&body[..end.unwrap_or(body.len())]).into_owned();
        colour = shade(&said);
        light = colour.map(is_light);
        // The end is BEL, or ESC and a backslash.
        let after = end.map_or(body.len(), |end| {
            end + 1 + usize::from(body.get(end) == Some(&0x1b))
        });
        let stop = (start + open.len() + after).min(rest.len());
        rest.drain(start..stop);
    }
    let typed = String::from_utf8_lossy(&rest);
    // A key that is no text (an arrow) is let go with what follows it.
    let typed = typed.split('\u{1b}').next().unwrap_or_default();
    let typed = typed.chars().filter(|c| !c.is_control()).collect();
    Ground {
        light,
        colour,
        typed,
        shift_enter,
        joins,
        answered,
    }
}

/// The colour that `rgb:RRRR/GGGG/BBBB` says.
#[cfg(unix)]
fn shade(said: &str) -> Option<[u8; 3]> {
    let said = said.strip_prefix("rgb:").or(said.strip_prefix("rgba:"))?;
    let mut parts = said.split('/').map(|part| {
        let most = 16f64.powi(i32::try_from(part.len()).ok()?) - 1.0;
        let part = f64::from(u32::from_str_radix(part, 16).ok()?) / most;
        Some((part * 255.0).round() as u8)
    });
    let mut next = || parts.next().flatten();
    Some([next()?, next()?, next()?])
}

#[cfg(unix)]
fn is_light(colour: [u8; 3]) -> bool {
    let [red, green, blue] = colour.map(f64::from);
    0.299 * red + 0.587 * green + 0.114 * blue > 127.5
}

/// Who reads the terminal's keys: the reader thread, or for a while the person's editor.
static KEYS: Keys = Keys::new();

/// How long the editor waits for the reader to give way: it does at once, unless it reads no
/// more.
const GIVE_WAY: Duration = Duration::from_secs(1);

struct Keys {
    turn: Mutex<Turn>,
    changed: Condvar,
    /// How long the editor waits for the reader to give way.
    limit: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The reader's: it waits on the terminal.
    Reader,
    /// The editor wants the terminal: the reader gives way once out of its read.
    Asked,
    /// The editor's: the reader waits until it is given back.
    Editor,
}

impl Keys {
    const fn new() -> Self {
        Self::within(GIVE_WAY)
    }

    const fn within(limit: Duration) -> Self {
        Self {
            turn: Mutex::new(Turn::Reader),
            changed: Condvar::new(),
            limit,
        }
    }

    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reader's, between two reads: while the editor wants the terminal or has it, nothing
    /// is read until it is given back. An editor that asks while the reader still waits for the
    /// one before is given way to as well, or it would wait out its limit.
    fn between(&self) {
        let mut turn = self.turn();
        loop {
            match *turn {
                Turn::Reader => return,
                Turn::Asked => {
                    *turn = Turn::Editor;
                    self.changed.notify_all();
                }
                Turn::Editor => {}
            }
            let woken = self.changed.wait(turn);
            turn = woken.unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The editor's: the terminal, once the reader gave way; `wake` gets it out of its read.
    fn take(&self, wake: impl FnOnce()) {
        *self.turn() = Turn::Asked;
        wake();
        let asked = self.turn();
        let given = self
            .changed
            .wait_timeout_while(asked, self.limit, |turn| *turn == Turn::Asked);
        drop(given.unwrap_or_else(PoisonError::into_inner));
    }

    fn give_back(&self) {
        *self.turn() = Turn::Reader;
        self.changed.notify_all();
    }
}

/// How long after the start an answer that missed its wait may still come.
const LATE: Duration = Duration::from_secs(10);

/// The answer about the background, come late: crossterm reads it as keys, Alt+`]` first. Its
/// end can be Ctrl+G, which would open the editor.
struct Late {
    until: Option<Instant>,
    /// The keys that may be the answer.
    held: Vec<KeyEvent>,
}

impl Late {
    /// The keys to pass on, now that `key` came.
    fn key(&mut self, key: KeyEvent, now: Instant) -> Vec<KeyEvent> {
        const OPENS: &str = "]11;";
        let Some(until) = self.until else {
            return vec![key];
        };
        let alone = key.modifiers == KeyModifiers::ALT;
        if self.held.is_empty() {
            if now >= until {
                self.until = None;
            } else if alone && key.code == KeyCode::Char(']') {
                self.held.push(key);
                return vec![];
            }
            return vec![key];
        }
        let ends = (alone && key.code == KeyCode::Char('\\'))
            || (key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('g'));
        let opened = self.held.len() >= OPENS.len();
        if ends && opened {
            *self = Self {
                until: None,
                held: vec![],
            };
            return vec![];
        }
        self.held.push(key);
        let expected = OPENS.chars().nth(self.held.len() - 1);
        let fits = match key.code {
            KeyCode::Char(c) => {
                expected.map_or(c.is_ascii_hexdigit() || "rgba:/".contains(c), |e| e == c)
            }
            _ => false,
        };
        if fits && self.held.len() < 40 {
            return vec![];
        }
        std::mem::take(&mut self.held)
    }
}

/// The terminal's keys, pastes and sizes, read as they come, until `take` wants no more. `late`
/// says the terminal has yet to answer what it was asked.
pub(crate) fn read_keys(late: bool, take: impl Fn(Up) -> bool) {
    let mut late = Late {
        until: late.then(|| Instant::now() + LATE),
        held: vec![],
    };
    loop {
        KEYS.between();
        let Ok(event) = crossterm::event::read() else {
            return;
        };
        let mut ups = vec![];
        match event {
            Terminal::Key(key) if key.kind != KeyEventKind::Release => {
                let keys = late.key(key, Instant::now()).into_iter();
                ups.extend(keys.map(Up::Key));
                if key.code == KeyCode::Esc {
                    ups.extend(after_escape(|| {
                        let there = crossterm::event::poll(Duration::ZERO);
                        there
                            .is_ok_and(|there| there)
                            .then(crossterm::event::read)?
                            .ok()
                    }));
                }
            }
            other => ups.extend(plain(other)),
        }
        if !ups.into_iter().all(&take) {
            return;
        }
    }
}

/// What an event that is no key means.
fn plain(event: Terminal) -> Option<Up> {
    match event {
        Terminal::Key(key) if key.kind != KeyEventKind::Release => Some(Up::Key(key)),
        Terminal::Paste(text) => Some(Up::Paste(text)),
        Terminal::Resize(width, height) => Some(Up::Resize(width, height)),
        Terminal::FocusGained => Some(Up::Focus(true)),
        Terminal::FocusLost => Some(Up::Focus(false)),
        _ => None,
    }
}

/// What came in one read with an Esc, from `next`. A terminal that sends Esc as the byte alone can
/// have its report of the focus right behind it, which crossterm then reads as Esc, `[` and `O`.
fn after_escape(mut next: impl FnMut() -> Option<Terminal>) -> Vec<Up> {
    let typed = |event: &Terminal, c| {
        matches!(event, Terminal::Key(key) if key.code == KeyCode::Char(c)
            && !key.modifiers.intersects(KeyModifiers::ALT | KeyModifiers::CONTROL))
    };
    let Some(first) = next() else {
        return vec![];
    };
    if !typed(&first, '[') {
        return plain(first).into_iter().collect();
    }
    match next() {
        Some(second) if typed(&second, 'O') => vec![Up::Focus(false)],
        Some(second) if typed(&second, 'I') => vec![Up::Focus(true)],
        second => [Some(first), second]
            .into_iter()
            .flatten()
            .filter_map(plain)
            .collect(),
    }
}

/// `during` with the terminal handed over: nothing reads its keys meanwhile, and it is as it was
/// before Skel took it.
fn handed_over<T>(during: impl FnOnce() -> T) -> T {
    KEYS.take(wake_reader);
    restore();
    let result = during();
    let _ = enter();
    report_focus();
    KEYS.give_back();
    result
}

/// Gets the reader out of its read: crossterm also wakes on SIGWINCH, and reads it as a resize
/// to the size the terminal has, which changes nothing.
fn wake_reader() {
    #[cfg(unix)]
    // SAFETY: raise only sends this thread a signal, and crossterm handles SIGWINCH.
    unsafe {
        libc::raise(libc::SIGWINCH);
    }
}

/// The terminal given back and the process stopped (Ctrl+Z) until the shell continues it.
pub(crate) fn suspend() {
    #[cfg(unix)]
    handed_over(|| {
        // SAFETY: raise only sends this thread a signal. SIGTSTP is not handled here, so its
        // default action stops the process, and the call returns after SIGCONT.
        unsafe { libc::raise(libc::SIGTSTP) };
    });
}

/// `text` written in `$VISUAL` or `$EDITOR`; the text as saved, or as it was when the editor
/// could not run.
pub(crate) fn editor(text: &str) -> String {
    let Ok(path) = draft(&std::env::temp_dir(), text) else {
        return text.to_string();
    };
    let command = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".into());
    let ran = handed_over(|| {
        let mut editor = std::process::Command::new("sh");
        editor.arg("-c").arg(format!("{command} \"$0\"")).arg(&path);
        undisturbed(editor)
    });
    let edited = ran
        .ok()
        .filter(std::process::ExitStatus::success)
        .and_then(|_| std::fs::read_to_string(&path).ok());
    let _ = std::fs::remove_file(&path);
    edited.unwrap_or_else(|| text.to_string())
}

/// Runs `editor` to its end. Ctrl+C there is the editor's, as it is under git: it reaches every
/// process of the terminal's foreground, and would end Skel and lose the draft.
#[cfg(unix)]
fn undisturbed(mut editor: std::process::Command) -> io::Result<std::process::ExitStatus> {
    use std::os::unix::process::CommandExt;
    const SIGNALS: [libc::c_int; 2] = [libc::SIGINT, libc::SIGQUIT];
    // SAFETY: between fork and exec it only calls `signal`, which is async-signal-safe.
    unsafe {
        editor.pre_exec(|| {
            for signal in SIGNALS {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    // SAFETY: a sigaction is integers and a mask, for which all zero is a value. Each call reads
    // and writes only the structs given, which outlive it.
    let before = unsafe {
        let mut ignored: libc::sigaction = std::mem::zeroed();
        ignored.sa_sigaction = libc::SIG_IGN;
        SIGNALS.map(|signal| {
            let mut before: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, &ignored, &mut before);
            before
        })
    };
    let status = editor.status();
    for (signal, before) in SIGNALS.iter().zip(&before) {
        // SAFETY: `before` is what the same call gave for this signal.
        unsafe { libc::sigaction(*signal, before, std::ptr::null_mut()) };
    }
    status
}

#[cfg(not(unix))]
fn undisturbed(mut editor: std::process::Command) -> io::Result<std::process::ExitStatus> {
    editor.status()
}

/// `text` in a new file in `dir` that only the person can read. It is made new, which follows no
/// link: in a shared `/tmp` a name the pid gives away may already be taken.
fn draft(dir: &std::path::Path, text: &str) -> io::Result<std::path::PathBuf> {
    let mut taken = io::Error::from(io::ErrorKind::AlreadyExists);
    for attempt in 1..=8 {
        let name = format!("skel-prompt-{}-{attempt}.md", std::process::id());
        let path = dir.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(mut file) => return file.write_all(text.as_bytes()).map(|()| path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => taken = error,
            Err(error) => return Err(error),
        }
    }
    Err(taken)
}

/// The hand-over of the keys, with a reader as [`read_keys`] is one on a thread of its own.
#[cfg(test)]
mod hand_over {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::atomic::Ordering;
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    /// The editor's limit here: far longer than the real one, so that a machine with much else
    /// to do is not taken for a reader that does not give way.
    const LIMIT: Duration = Duration::from_secs(30);
    /// Far more than a reader that is there takes to give way, and far less than [`LIMIT`].
    const SOON: Duration = Duration::from_secs(5);
    /// Long enough for a thread that can go on to do so.
    const A_WHILE: Duration = Duration::from_millis(30);

    struct Reader {
        keys: Arc<Keys>,
        reading: Arc<AtomicBool>,
        /// Ends its read: whether the terminal is gone.
        wake: mpsc::Sender<bool>,
        ended: mpsc::Receiver<()>,
    }

    impl Reader {
        fn start() -> Self {
            let keys = Arc::new(Keys::within(LIMIT));
            let reading = Arc::new(AtomicBool::new(false));
            let (wake, woken) = mpsc::channel();
            let (end, ended) = mpsc::channel();
            let (own, read) = (Arc::clone(&keys), Arc::clone(&reading));
            thread::spawn(move || {
                loop {
                    own.between();
                    read.store(true, Ordering::SeqCst);
                    let gone = woken.recv().unwrap_or(true);
                    read.store(false, Ordering::SeqCst);
                    if gone {
                        break;
                    }
                }
                let _ = end.send(());
            });
            let reader = Self {
                keys,
                reading,
                wake,
                ended,
            };
            assert!(reader.reads_within(SOON));
            reader
        }

        fn reads(&self) -> bool {
            self.reading.load(Ordering::SeqCst)
        }

        fn reads_within(&self, wait: Duration) -> bool {
            let until = Instant::now() + wait;
            while !self.reads() && Instant::now() < until {
                thread::sleep(Duration::from_millis(1));
            }
            self.reads()
        }

        /// How long the editor waited for the terminal. `after_waking` runs once the reader is
        /// woken and before the editor waits for it.
        fn take(&self, after_waking: impl FnOnce()) -> Duration {
            let asked = Instant::now();
            self.keys.take(|| {
                let _ = self.wake.send(false);
                after_waking();
            });
            asked.elapsed()
        }

        /// The terminal goes: the reader ends, and does not wait for anything.
        fn end(self) {
            let _ = self.wake.send(true);
            assert!(self.ended.recv_timeout(SOON).is_ok());
        }
    }

    #[test]
    fn the_editor_has_the_terminal_to_itself_and_gives_it_back() {
        let reader = Reader::start();
        assert!(reader.take(|| ()) < SOON);
        // A wake-up that says nothing, as the system may send one.
        reader.keys.changed.notify_all();
        assert!(!reader.reads_within(A_WHILE));
        reader.keys.give_back();
        assert!(reader.reads_within(SOON));
        reader.end();
    }

    #[test]
    fn a_second_editor_right_after_the_first_does_not_wait() {
        let reader = Reader::start();
        reader.take(|| ());
        reader.keys.give_back();
        assert!(reader.take(|| ()) < SOON);
        assert!(!reader.reads());
        reader.keys.give_back();
        reader.end();
    }

    #[test]
    fn a_reader_that_was_quick_has_given_way_all_the_same() {
        let reader = Reader::start();
        // The reader does all it can before the editor waits for it.
        assert!(reader.take(|| thread::sleep(A_WHILE)) < SOON);
        assert!(!reader.reads());
        reader.keys.give_back();
        reader.end();
    }

    #[test]
    fn an_editor_still_opens_when_nothing_reads_the_keys() {
        let (done, taken) = mpsc::channel();
        thread::spawn(move || {
            Keys::within(A_WHILE).take(|| ());
            let _ = done.send(());
        });
        assert!(taken.recv_timeout(SOON).is_ok());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_ground_is_read_from_among_what_was_typed() {
        let ground = |got: &str| answered(got.as_bytes());
        assert_eq!(
            ground("fi\x1b]11;rgb:1111/1111/0f0f\x1b\\x \x1b[?62;4cit"),
            Ground {
                light: Some(false),
                colour: Some([0x11, 0x11, 0x0F]),
                typed: "fix it".into(),
                answered: true,
                ..Ground::default()
            }
        );
        assert_eq!(ground("\x1b]11;rgb:ff/fa/f0\x07\x1b[?1c").light, Some(true));
        let silent = Ground {
            answered: true,
            ..Ground::default()
        };
        assert_eq!(ground("\x1b[?1;2c\x1b[A"), silent);
        assert_eq!(ground("\x1b]11;rgb:zz\x07"), Ground::default());
        assert_eq!(ground("\x1b]11;rgb:ffff"), Ground::default());
    }

    #[test]
    fn a_reply_is_known_by_its_end() {
        let ground = |got: &str| answered(got.as_bytes());
        let told = |shift_enter, answered| Ground {
            shift_enter,
            answered,
            ..Ground::default()
        };
        // With the reply about the keys and without it, in both orders.
        assert_eq!(ground("\x1b[?1u\x1b[?62;c"), told(true, true));
        assert_eq!(ground("\x1b[?62;c\x1b[?1u"), told(true, true));
        assert_eq!(ground("\x1b[?62;c"), told(false, true));
        // More than what was asked for, and nothing of it.
        assert_eq!(ground("\x1b[?31u\x1b[?62;c"), told(true, true));
        assert_eq!(ground("\x1b[?0u\x1b[?62;c"), told(false, true));
        assert_eq!(ground("\x1b[?u\x1b[?62;c"), told(false, true));
        // The terminal's name is yet to come: neither another reply nor half of its own is it.
        assert_eq!(ground("\x1b[?1u"), told(true, false));
        for part in ["", "\x1b[?", "\x1b[?62;", "\x1b[?1;2x", "\x1b[?997;1n"] {
            assert_eq!(reply(part.as_bytes(), b"c"), None, "{part:?}");
            assert_eq!(ground(part), Ground::default(), "{part:?}");
        }
        // All of them, and what was typed between.
        let all = "a\x1b]11;rgb:ffff/ffff/ffff\x07b\x1b[?1uc\x1b[?62;22cd";
        let all = ground(all);
        assert_eq!((all.light, all.typed.as_str()), (Some(true), "abcd"));
        assert!(all.shift_enter && all.answered);
    }

    #[test]
    fn emoji_are_joined_only_where_the_terminal_says_so() {
        let joins = |got: &str| answered(got.as_bytes()).joins;
        assert!(joins("\x1b[?2027;1$y\x1b[?62;c") && joins("\x1b[?2027;3$y\x1b[?62;c"));
        // Not known, not set, never set, another mode, cut short, and no answer.
        for not in [
            "2027;0$y", "2027;2$y", "2027;4$y", "2026;1$y", "2027;1$", "1u",
        ] {
            assert!(!joins(&format!("\x1b[?{not}\x1b[?62;c")), "{not}");
        }
        assert!(!joins("\x1b[?62;c"));
        // It is not the terminal's name, and none of it is typed.
        let all = "a\x1b[?1u\x1b[?2027;1$yb\x1b[?62;22c";
        assert_eq!(
            answered(all.as_bytes()),
            Ground {
                typed: "ab".into(),
                shift_enter: true,
                joins: true,
                answered: true,
                ..Ground::default()
            }
        );
        assert!(!answered(b"\x1b[?2027;1$y").answered);
    }

    #[test]
    fn the_name_is_asked_last_and_a_mode_not_everywhere() {
        for program in [None, Some("ghostty"), Some("Apple_Terminal")] {
            let asked = question(program);
            assert!(asked.ends_with("\x1b[c"));
            let mode = asked.contains("\x1b[?2027$p");
            assert_eq!(mode, program != Some("Apple_Terminal"));
        }
    }

    #[test]
    fn a_late_answer_is_not_typed() {
        let now = Instant::now();
        let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
        let plain = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let bell = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        let passed = |keys: Vec<KeyEvent>| {
            let until = Some(now + LATE);
            let mut late = Late {
                until,
                held: vec![],
            };
            let passed = keys.into_iter().flat_map(|key| late.key(key, now));
            passed.collect::<Vec<_>>()
        };
        for end in [alt('\\'), bell] {
            let mut keys = vec![plain('a'), alt(']')];
            keys.extend("11;rgb:1212/12ff/1010".chars().map(plain));
            keys.extend([end, plain('b'), bell]);
            assert_eq!(passed(keys), [plain('a'), plain('b'), bell]);
        }
        let typed = vec![alt(']'), plain('1'), plain('x'), bell];
        assert_eq!(passed(typed.clone()), typed);
    }

    #[test]
    fn a_focus_report_behind_an_escape_is_not_typed() {
        let key = |c| Terminal::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        let after = |events: &[Terminal]| {
            let mut events = events.iter().cloned();
            after_escape(|| events.next())
        };
        let typed =
            |text: &str| -> Vec<Up> { text.chars().filter_map(|c| plain(key(c))).collect() };
        assert_eq!(after(&[key('['), key('O')]), [Up::Focus(false)]);
        assert_eq!(after(&[key('['), key('I')]), [Up::Focus(true)]);
        assert_eq!(after(&[key('['), key('x')]), typed("[x"));
        assert_eq!(after(&[key('[')]), typed("["));
        assert_eq!(after(&[key('a')]), typed("a"));
        assert_eq!(after(&[Terminal::FocusLost]), [Up::Focus(false)]);
        assert_eq!(after(&[]), []);
    }

    #[test]
    fn a_draft_follows_no_link_and_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("skel-draft-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = draft(&dir, "a").unwrap();
        let second = draft(&dir, "b").unwrap();
        assert_ne!(first, second);
        let mode = std::fs::metadata(&first).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
