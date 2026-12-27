//! The terminal's side of a session: it takes the terminal, writes what the session draws and
//! passes on what the person does.

use std::io;
use std::io::Write as _;

use crate::attention;
use crate::clipboard;
use crate::file;
use crate::style::Paint;
use crate::terminal;
use crate::wire::Down;
use crate::wire::Look;
use crate::wire::Up;

/// The terminal is Skel's from here on. `Err` leaves it as it was.
pub(crate) fn take() -> io::Result<Taken> {
    // Fails without having changed anything when it is not a terminal.
    let size = crossterm::terminal::size()?;
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // It is caught, and the source is shown in place of the drawing.
        if skel_draw::drawing() {
            return;
        }
        terminal::restore();
        previous(info);
    }));
    if let Err(error) = terminal::enter() {
        terminal::restore();
        return Err(error);
    }
    let ground = terminal::ground();
    terminal::report_focus();
    let env = |name: &str| std::env::var(name).ok();
    Ok(Taken {
        look: Look {
            size,
            typed: ground.typed,
            paint: Paint::detect(ground.light, ground.colour),
            way: attention::way(env),
            ascii: attention::garbles(env),
            tmux: env("TMUX").is_some_and(|set| !set.is_empty()),
            links: attention::links(env),
            files: true,
            shift_enter: ground.shift_enter,
            joins: ground.joins,
        },
        late: !ground.answered,
    })
}

pub(crate) struct Taken {
    pub(crate) look: Look,
    /// The terminal has yet to answer what it was asked.
    pub(crate) late: bool,
}

/// Does what the session says until it has no more use for this terminal; its last word. `host` is
/// this machine when the person sits at another one.
pub(crate) fn show(
    downs: impl Iterator<Item = Down>,
    up: &dyn Fn(Up) -> bool,
    host: Option<&str>,
) -> Option<Down> {
    let mut out = terminal::out();
    let mut write = |text: &str| out.write_all(text.as_bytes()).and_then(|()| out.flush());
    let size = || crossterm::terminal::size().unwrap_or((80, 24));
    // What it says back may reach nobody any more. What it is told still counts: the session's
    // last word can be on its way already.
    for down in downs {
        match down {
            Down::Frame { number, text } => {
                if write(&text).is_err() {
                    up(Up::Gone);
                    return None;
                }
                up(Up::Drawn(number));
            }
            Down::Say(text) => {
                let _ = write(&text);
            }
            Down::Copy(text) => {
                let env = |name: &str| std::env::var(name).ok();
                let told = clipboard::copy(&text, &env, &clipboard::runs, &terminal::say);
                up(Up::Copied(told));
            }
            Down::Write { text, to } => {
                let told = file::write(
                    &text,
                    &to,
                    host,
                    std::env::current_dir().ok().as_deref(),
                    std::env::home_dir().as_deref(),
                );
                up(Up::Copied(told));
            }
            Down::Editor(text) => {
                let text = terminal::editor(&text);
                up(Up::Edited { text, size: size() });
            }
            Down::Suspend => {
                terminal::suspend();
                up(Up::Back { size: size() });
            }
            last @ (Down::Leave { .. }
            | Down::Detached { .. }
            | Down::Taken
            | Down::Over { .. }) => {
                return Some(last);
            }
        }
    }
    None
}

/// What ended a terminal's part in a session of another process.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Left {
    /// The session is over, with this exit status and what went wrong.
    Over {
        code: u8,
        error: Option<String>,
    },
    /// It goes on without a terminal, or in another one.
    Detached,
    Taken,
    /// Its process ended without a word.
    Vanished,
}

/// Shows the session at the other end of `stream` in this terminal, until one of them leaves.
/// `host` is what the person calls this machine when they came to it over SSH.
#[cfg(unix)]
pub fn attach(stream: std::os::unix::net::UnixStream, host: Option<&str>) -> io::Result<Left> {
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::PoisonError;

    use crate::wire;

    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let up = move |up: Up| {
        let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
        wire::send(&mut *writer, &up).is_ok()
    };
    let taken = take()?;
    up(Up::Here(taken.look));
    let keys = up.clone();
    std::thread::Builder::new()
        .name("skel-keys".into())
        .spawn(move || terminal::read_keys(taken.late, keys))?;
    let mut stream = io::BufReader::new(stream);
    let mut downs = std::iter::from_fn(|| wire::receive::<Down>(&mut stream).ok());
    let last = show(&mut downs, &up, host);
    terminal::restore();
    let say = |text: &str| {
        // The terminal may be gone.
        let _ = writeln!(io::stdout(), "{}", crate::printable(text));
    };
    let last = match last {
        Some(Down::Leave { farewell }) => {
            if let Some(farewell) = farewell {
                say(&farewell);
            }
            // The commands stop and the session is saved before its process says so.
            downs.find(|down| matches!(down, Down::Over { .. }))
        }
        last => last,
    };
    Ok(match last {
        Some(Down::Over { code, error }) => Left::Over { code, error },
        Some(Down::Detached { farewell }) => {
            say(&farewell);
            Left::Detached
        }
        Some(Down::Taken) => Left::Taken,
        _ => Left::Vanished,
    })
}
