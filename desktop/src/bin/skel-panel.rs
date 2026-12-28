//! Runs the script of a panel once. The desktop window starts this program for each run, hands it the
//! script and what that sees, and reads what came of it.
//!
//! PsychoScript, which runs the script, has limits for memory and time, and ends a script at them
//! with an error in words. They do not hold. It looks at them only now and then, and until the next
//! look a script can copy gigabytes, or match one regular expression for hours. So the system limits
//! this process too, and that holds whatever the script does.

#[path = "../panel/wire.rs"]
mod wire;

use std::io;
use std::io::Write as _;
use std::time::Duration;

use psychoscript::Clock;
use psychoscript::DiagnosticKind;
use psychoscript::DisabledClock;
use psychoscript::DisabledRandom;
use psychoscript::Limits;
use psychoscript::ProgramOptions;
use psychoscript::Runtime;
use psychoscript::thread_clock::ThreadClock;

use crate::wire::Input;
use crate::wire::MOST_SAID;
use crate::wire::Outcome;

/// The limits that the engine looks at: for the script's heap, and for its time on a processor.
const HEAP: u64 = 8 << 20;
const MILLIS: u64 = 50;

/// The limits that the system holds: seconds in all, seconds on a processor, and bytes.
const SECONDS: u32 = 2;
const BUSY: u64 = 1;
const MEMORY: u64 = 64 << 20;

fn main() -> io::Result<()> {
    // SAFETY: it takes a number. The signal ends this process, also if the window is gone by then.
    unsafe { libc::alarm(SECONDS) };
    let input = serde_json::from_reader(io::stdin().lock())?;
    let outcome = match confine() {
        Ok(()) => run(input),
        Err(err) => Err(format!("its process cannot be limited: {err}")),
    };
    let mut to = io::stdout().lock();
    serde_json::to_writer(&mut to, &outcome)?;
    to.flush()
}

/// Takes from this process what no script needs.
fn confine() -> io::Result<()> {
    let limits = [
        (libc::RLIMIT_CPU, BUSY),
        (libc::RLIMIT_DATA, MEMORY),
        // No further file, socket, process or thread. The engine has a function for none of them, and
        // this is for the day that it has a hole.
        (libc::RLIMIT_NOFILE, 0),
        (libc::RLIMIT_NPROC, 0),
    ];
    let done = |code: libc::c_long| match code {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    };
    // SAFETY: these calls take numbers, and a struct that outlives the call. Nothing here owns one of
    // the files that are closed.
    unsafe {
        // Whatever the window had open and did not keep for itself.
        done(libc::syscall(
            libc::SYS_close_range,
            3,
            libc::c_uint::MAX,
            0,
        ))?;
        // To be ended by a limit is no crash that the system has to keep.
        done(libc::prctl(libc::PR_SET_DUMPABLE, 0).into())?;
        for (what, most) in limits {
            let own = libc::rlimit {
                rlim_cur: most,
                rlim_max: most,
            };
            done(libc::setrlimit(what, &own).into())?;
        }
    }
    Ok(())
}

/// Runs the script once. It is the body of a function that has what it sees as `session`, or no such
/// name where it sees nothing.
fn run(Input { script, sees }: Input) -> Outcome {
    let runtime = Runtime::make()
        .clock(DisabledClock::new("a panel has no clock"))
        .random(DisabledRandom::new("a panel has no random numbers"))
        .limits(Limits {
            max_heap_bytes: Some(HEAP),
            timeout_ms: Some(MILLIS),
            clock: Clock::ThreadCpu,
            max_result_bytes: Some(MOST_SAID),
            ..Limits::default()
        });
    let sees = (!sees.is_null()).then_some(("session", sees));
    let options = ProgramOptions::new().bindings(sees);
    let outcome = runtime.execute_with(script.as_str(), &options);
    let slow = format!("it ran for more than {MILLIS} ms");
    // It can be over before the engine looked again.
    let took = ThreadClock::current_now().unwrap_or(Duration::MAX);
    if outcome.result.is_ok() && took > Duration::from_millis(MILLIS) {
        return Err(slow);
    }
    outcome.json().map_err(|err| {
        let what = match err.kind {
            DiagnosticKind::TimeoutExceeded => slow,
            DiagnosticKind::MemoryLimitExceeded
            | DiagnosticKind::ObjectLimitExceeded
            | DiagnosticKind::StringLimitExceeded => {
                format!("it used more than {} MB", HEAP >> 20)
            }
            DiagnosticKind::ResultLimitExceeded => {
                format!("it returned more than {} KB", MOST_SAID >> 10)
            }
            // The lines after the first are for whoever has a terminal.
            _ => {
                let said = err.message_lossy();
                let first = said.lines().next().unwrap_or_default();
                first.chars().take(200).collect()
            }
        };
        match err.location {
            Some((line, column)) => format!("{what} (line {line}, column {column})"),
            None => what,
        }
    })
}
