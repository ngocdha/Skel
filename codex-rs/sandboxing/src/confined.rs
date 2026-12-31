//! Skel only: whether every command that this process starts stays in its sandbox.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

static CONFINED: AtomicBool = AtomicBool::new(false);

/// While `on`, nothing lets a command out of its sandbox: no rule, and no yes that was given
/// before. A read-only session says so, since such a command could write.
pub fn confine(on: bool) {
    CONFINED.store(on, Ordering::Relaxed);
}

/// Whether commands stay in their sandbox, as [`confine`] says.
pub fn confined() -> bool {
    CONFINED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_says_what_was_said_last() {
        // Nothing else in these tests asks.
        let said = [true, false].map(|on| {
            super::confine(on);
            super::confined()
        });
        assert_eq!(said, [true, false]);
    }
}
