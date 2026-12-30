use std::net::Ipv4Addr;
use std::net::TcpListener;
use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering;

/// Below what Linux (32768) and macOS (49152) hand out on their own.
const FIRST: u32 = 20_000;
const COUNT: u32 = 10_000;

/// Returns a free loopback port for a program that has to be told its port before it starts.
///
/// The system gives a port that was bound as port 0 and closed again to whoever asks next, such as a
/// test beside this one. It never gives out one of these unasked, and no two calls in a process get
/// the same one.
pub fn unassigned_port() -> u16 {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    // Test processes that run side by side start in different places.
    let start = std::process::id();
    (0..COUNT)
        .map(|_| {
            let call = CALLS.fetch_add(1, Ordering::Relaxed);
            (FIRST + start.wrapping_add(call) % COUNT) as u16
        })
        .find(|&port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok())
        .expect("a free port")
}
