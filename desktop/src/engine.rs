//! An engine, `skel --window`, as the window has it: a child process and its pipe.
//!
//! The pipe is what holds the two together. When this process ends, in whatever way, the engine
//! reads the end of it, stops what it runs and saves the session.

use std::io;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::process::Child;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;

use skel_events::printable;
use skel_events::window;
use skel_events::window::Down;
use skel_events::window::Hello;
use skel_events::window::Up;

use crate::program::Program;

/// The name of the engine's program.
const PROGRAM: &str = "skel";
/// How long an engine may take to end once its window lets it go: Core gets ten seconds, and the
/// turn before it three. The engine gives up by itself a little before that.
pub const ENDS: Duration = Duration::from_secs(22);
/// The last of what it printed as errors, which is shown when it ends without a word.
const ERRORS: usize = 4 << 10;

/// The engines that have not ended yet, those that were let go among them.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// How many engines still run.
pub fn running() -> usize {
    RUNNING.load(Ordering::SeqCst)
}

/// What comes from an engine.
#[derive(Debug, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "nearly all of them say something"
)]
pub enum Word {
    Says(Down),
    /// Its pipe is closed, and nothing more comes. Why, where that is known.
    Gone(Option<String>),
}

pub struct Engine {
    /// Dropping it closes the engine's input.
    ups: Option<mpsc::Sender<Up>>,
    words: mpsc::Receiver<Word>,
}

/// Wakes the window, from any thread.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The engine's program, as it is now: the one that the person named, the one installed beside this
/// program, or the one on the path.
pub fn program(named: Option<PathBuf>) -> Result<Program, String> {
    let beside = std::env::current_exe().ok();
    let beside = beside.and_then(|own| own.canonicalize().ok());
    let path = std::env::var_os("PATH").unwrap_or_default();
    find(named, beside.as_deref(), std::env::split_paths(&path)).map(Program::now)
}

fn find(
    named: Option<PathBuf>,
    own: Option<&Path>,
    path: impl Iterator<Item = PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(named) = named {
        // Without its folder it would be looked for on the path when it is started.
        let named = std::path::absolute(&named).unwrap_or(named);
        return match named.is_file() {
            true => Ok(named),
            false => Err(format!("Couldn't find {}", named.display())),
        };
    }
    let beside = own
        .and_then(Path::parent)
        .map(|folder| folder.join(PROGRAM));
    // A relative folder on the path would be one of whatever project this was started in.
    let path = path.filter(|folder| folder.is_absolute());
    let mut all = beside.into_iter().chain(path.map(|own| own.join(PROGRAM)));
    all.find(|file| file.is_file()).ok_or_else(|| {
        "The window needs the skel command, but it is neither next to skel-desktop nor on the \
         PATH"
            .into()
    })
}

impl Engine {
    /// Starts one. It has said hello before anything else that comes from it.
    pub fn start(program: &Program, wake: Wake) -> io::Result<Self> {
        let mut child = program
            .command()?
            .arg("--window")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (stdin, stdout, stderr) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take());
        RUNNING.fetch_add(1, Ordering::SeqCst);
        let child = Reaped(child);
        let (Some(stdin), Some(stdout), Some(stderr)) = (stdin, stdout, stderr) else {
            return Err(io::Error::other("the engine has no pipe"));
        };
        let (ups, asked) = mpsc::channel::<Up>();
        let _ = ups.send(Up::Hello(Hello::new(env!("CARGO_PKG_VERSION"))));
        thread("skel-up", move || write(stdin, &asked, child))?;
        let errors = Arc::new(Mutex::new(vec![]));
        let read_errors = {
            let errors = Arc::clone(&errors);
            thread("skel-errors", move || keep_last(stderr, &errors))?
        };
        let (send, words) = mpsc::channel();
        thread("skel-down", move || {
            let why = read(BufReader::new(stdout), |down| {
                let sent = send.send(Word::Says(down)).is_ok();
                wake();
                sent
            });
            // Its last errors come by a pipe of their own, which something it started could keep
            // open for longer.
            let end = Instant::now() + Duration::from_millis(500);
            while !read_errors.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
            }
            let errors = errors.lock().unwrap_or_else(PoisonError::into_inner);
            let said = printable(String::from_utf8_lossy(&errors).trim());
            let _ = send.send(Word::Gone(why.or((!said.is_empty()).then_some(said))));
            wake();
        })?;
        Ok(Self {
            ups: Some(ups),
            words,
        })
    }

    /// One that is only a pair of channels: what it is told, and what it says.
    #[cfg(test)]
    pub fn pretend() -> (Self, mpsc::Receiver<Up>, mpsc::Sender<Word>) {
        let ((ups, asked), (says, words)) = (mpsc::channel(), mpsc::channel());
        let own = Self {
            ups: Some(ups),
            words,
        };
        (own, asked, says)
    }

    /// Tells it something. One that is gone hears nothing, which its last word says too. Whether its
    /// pipe was still written to.
    pub fn say(&self, up: Up) -> bool {
        let ups = self.ups.as_ref();
        ups.is_some_and(|ups| ups.send(up).is_ok())
    }

    /// What it said since, one at a time.
    pub fn next(&self) -> Option<Word> {
        self.words.try_recv().ok()
    }

    /// Nothing more is said to it. It takes what it was told, ends by itself and still says how, and
    /// is made to end if it does not.
    pub fn finish(&mut self) {
        self.ups = None;
    }

    /// Lets it go, and hears nothing more of it.
    pub fn leave(mut self) {
        self.finish();
    }
}

/// The engine's process. It ends with this.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let end = Instant::now() + ENDS;
        while matches!(self.0.try_wait(), Ok(None)) {
            if Instant::now() > end {
                let _ = self.0.kill();
                let _ = self.0.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

fn thread(
    name: &str,
    run: impl FnOnce() + Send + 'static,
) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).spawn(run)
}

/// Writes what the engine is told, until nobody tells it any more. Its input is closed then, and
/// the process waited for.
fn write(to: impl Write, asked: &mpsc::Receiver<Up>, child: Reaped) {
    let mut to = BufWriter::new(to);
    while let Ok(up) = asked.recv() {
        if window::write(&mut to, &up)
            .and_then(|()| to.flush())
            .is_err()
        {
            break;
        }
    }
    // Before the wait for its end, which this begins.
    drop(to);
    drop(child);
}

/// Reads what the engine says until it is over or `take` wants no more. What is wrong with it, if
/// something is.
fn read(mut from: impl io::BufRead, mut take: impl FnMut(Down) -> bool) -> Option<String> {
    let mut greeted = false;
    loop {
        match window::read::<Down>(&mut from, window::MOST_DOWN) {
            Ok(None) => return None,
            Ok(Some(Down::Hello(hello))) if !greeted => {
                if let Some(why) = hello.refusal() {
                    return Some(why);
                }
                greeted = true;
            }
            Ok(Some(down)) if greeted => {
                if !take(down) {
                    return None;
                }
            }
            Ok(Some(_)) => {
                return Some(
                    "The engine didn't start as this window expects. Install skel and \
                     skel-desktop from the same build"
                        .into(),
                );
            }
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Some("The engine stopped in the middle of a message".into());
            }
            Err(err) => {
                let own = "This isn't the engine that this window needs: it sent something that \
                           isn't a message";
                return Some(format!("{own} ({err})"));
            }
        }
    }
}

fn keep_last(mut from: impl Read, to: &Mutex<Vec<u8>>) {
    let mut some = [0; 1024];
    while let Ok(count @ 1..) = from.read(&mut some) {
        let mut to = to.lock().unwrap_or_else(PoisonError::into_inner);
        to.extend_from_slice(&some[..count]);
        let over = to.len().saturating_sub(ERRORS);
        to.drain(..over);
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
