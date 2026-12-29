//! A bound on the work for one diagram. Upstream has none: a subgraph whose ID comes twice is moved once for each,
//! and the router then walks millions of cells. What is counted is work and not time, so that a source is drawn
//! or not drawn alike each time.

use std::cell::Cell;
use std::panic::resume_unwind;

/// The cells walked and the boxes looked at for one diagram. The largest of upstream's own takes 175,000 in 5 ms,
/// and all of this is some 20 ms.
const MOST: u32 = 500_000;

thread_local! {
    static LEFT: Cell<u32> = const { Cell::new(0) };
}

/// Begins a diagram.
pub fn begin() {
    LEFT.set(MOST);
}

/// Takes `work` from what is left, and ends the diagram where that is not enough: the caller of the whole
/// catches it. No panic hook runs.
pub fn spend(work: u32) {
    match LEFT.get().checked_sub(work) {
        Some(left) => LEFT.set(left),
        None => resume_unwind(Box::new("the diagram takes too much work")),
    }
}
