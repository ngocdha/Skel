//! Keeps one test from turning off the spans that another one looks at.
//!
//! `tracing` remembers for each span whether anybody wants it. While it knows of a single subscriber,
//! it asks only the thread that reaches the span first. Many tests here set a subscriber for their
//! own thread, so a test beside them, which has none, could answer "never" for all. With two
//! subscribers `tracing` asks every one of them, whatever thread it is on.

use ctor::ctor;
use tracing::Dispatch;
use tracing::subscriber::NoSubscriber;

/// Before any test runs, as a span that is being remembered meanwhile could still be missed.
#[ctor]
fn know_of_two_subscribers() {
    for _ in 0..2 {
        // `tracing` holds them weakly. These have to last as long as the process.
        std::mem::forget(Dispatch::new(NoSubscriber::default()));
    }
}

#[test]
fn a_thread_without_a_subscriber_turns_off_no_span() {
    fn span() -> tracing::Span {
        tracing::info_span!("reached first by another thread")
    }

    let _subscriber = tracing::subscriber::set_default(tracing_subscriber::registry());
    let elsewhere = std::thread::spawn(|| span().is_disabled());

    assert!(elsewhere.join().expect("the thread should end"));
    assert!(!span().is_disabled());
}
