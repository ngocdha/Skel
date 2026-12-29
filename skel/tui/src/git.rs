//! The project's git state for the footer, read on a thread of its own: once as the session opens
//! and again after each call that may have changed it.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use skel_events::git::read;
use skel_events::window::GitState;

/// Calls that end within this of one another are read once.
const SETTLE: Duration = Duration::from_millis(150);

/// Reads the state of the project at `cwd` each time it is asked to; `arrive` takes it.
pub(crate) fn watch(
    cwd: PathBuf,
    arrive: impl Fn(Option<GitState>) + Send + 'static,
) -> mpsc::Sender<()> {
    let (ask, asked) = mpsc::channel::<()>();
    // No thread to read it: the footer says nothing of git.
    let _ = std::thread::Builder::new()
        .name("skel-git".into())
        .spawn(move || {
            while asked.recv().is_ok() {
                arrive(read(&cwd));
                std::thread::sleep(SETTLE);
                // Asked again meanwhile, however often: once more covers it.
                let again = asked.try_iter().count() > 0;
                if again {
                    arrive(read(&cwd));
                }
            }
        });
    ask
}
