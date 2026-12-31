//! Keeps the computer from going to sleep by itself while a turn runs, as it would once nobody has
//! touched it for a while. Closing the lid, or telling it to sleep, works as ever.
//!
//! The system's own program holds it awake for as long as its input is open. So it lets go with this
//! process, however that ends.

use std::process::Child;
use std::process::Command;
use std::process::Stdio;

/// The program and its arguments. It is called by its whole path: a project could have put another one
/// of that name in `PATH`.
#[cfg(target_os = "linux")]
const PROGRAM: (&str, &[&str]) = (
    "/usr/bin/systemd-inhibit",
    &[
        "--what=idle",
        "--who=Skel",
        "--why=A turn is running",
        "--mode=block",
        "/bin/cat",
    ],
);
#[cfg(target_os = "macos")]
const PROGRAM: (&str, &[&str]) = ("/usr/bin/caffeinate", &["-i", "/bin/cat"]);
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const PROGRAM: (&str, &[&str]) = ("", &[]);

pub struct Awake {
    program: (&'static str, &'static [&'static str]),
    /// The person wants it, and the program is there.
    can: bool,
    held: Option<Child>,
}

impl Awake {
    pub fn new(wanted: bool) -> Self {
        Self::by(PROGRAM, wanted)
    }

    fn by(program: (&'static str, &'static [&'static str]), wanted: bool) -> Self {
        Self {
            program,
            can: wanted && !program.0.is_empty(),
            held: None,
        }
    }

    /// Holds the computer awake from now on, or lets go. To say the same again changes nothing.
    pub fn keep(&mut self, awake: bool) {
        match (awake && self.can, &self.held) {
            (true, None) => {
                let (program, arguments) = self.program;
                let started = Command::new(program)
                    .args(arguments)
                    // It has no use for the keys and settings of this process.
                    .env_clear()
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
                // Without it all works as before, so it is not tried again and again.
                self.can = started.is_ok();
                self.held = started.ok();
            }
            (false, Some(_)) => self.release(),
            _ => {}
        }
    }

    fn release(&mut self) {
        let Some(mut held) = self.held.take() else {
            return;
        };
        drop(held.stdin.take());
        // It ends by itself now. Something has to hear of that, or it stays in the list of processes.
        std::thread::spawn(move || held.wait());
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;
    use std::time::Instant;

    fn runs(pid: u32) -> bool {
        // SAFETY: signal 0 only asks whether the process is there.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    #[test]
    fn it_is_held_once_and_let_go_with_the_turn() {
        let mut awake = Awake::by(("/bin/cat", &[]), true);
        assert!(awake.held.is_none());
        awake.keep(true);
        let first = awake.held.as_ref().map(Child::id).expect("a process");
        awake.keep(true);
        assert_eq!(awake.held.as_ref().map(Child::id), Some(first));
        assert!(runs(first));
        awake.keep(false);
        let start = Instant::now();
        while runs(first) {
            assert!(start.elapsed() < Duration::from_secs(10), "it goes on");
            std::thread::sleep(Duration::from_millis(5));
        }
        awake.keep(false);
        // The next turn holds it again.
        awake.keep(true);
        assert!(awake.held.is_some());
    }

    #[test]
    fn without_the_program_or_the_wish_nothing_is_started() {
        let mut awake = Awake::by(("/bin/cat", &[]), false);
        awake.keep(true);
        assert!(awake.held.is_none());
        let mut awake = Awake::by(("/nonexistent/skel-inhibit", &[]), true);
        awake.keep(true);
        assert!(awake.held.is_none() && !awake.can);
    }
}
