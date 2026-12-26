//! Skel only: whether sandboxed commands may use the Unix sockets of programs outside the sandbox.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets every command that this process sandboxes use Unix sockets, and so reach programs outside
/// the sandbox that act for whoever asks. Only the user's own settings may ask for it.
pub fn allow_unix_sockets() {
    ALLOWED.store(true, Ordering::Relaxed);
}

/// Whether sandboxed commands may use Unix sockets, as [`allow_unix_sockets`] lets them.
pub fn unix_sockets_allowed() -> bool {
    ALLOWED.load(Ordering::Relaxed)
}
