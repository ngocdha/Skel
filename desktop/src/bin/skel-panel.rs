//! Runs the script of a panel once. The desktop window starts this program for each run, hands it the
//! script and what that sees, and reads what came of it.
//!
//! PsychoScript, which runs the script, has limits for memory and time, and ends a script at them
//! with an error in words. They do not hold. It looks at them only now and then, and until the next
//! look a script can copy gigabytes, or match one regular expression for hours. So the system limits
//! this process too, and that holds whatever the script does.
//!
//! PsychoScript gives a script nothing that reaches out of this process. For the day that it has a
//! hole, the system also refuses this process every call that it does not need.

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
    end_in_time();
    let input = serde_json::from_reader(io::stdin().lock())?;
    let outcome = match confine() {
        Ok(()) => run(input),
        Err(err) => Err(format!("its process cannot be limited: {err}")),
    };
    let mut to = io::stdout().lock();
    serde_json::to_writer(&mut to, &outcome)?;
    to.flush()
}

/// Has a signal end this process after [`SECONDS`], also if the window is gone by then. Whoever started
/// the window can have ignored or blocked that signal, which every program inherits.
fn end_in_time() {
    // SAFETY: the set is filled before it is used, and outlives the call that takes it.
    unsafe {
        libc::signal(libc::SIGALRM, libc::SIG_DFL);
        let mut own: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut own);
        libc::sigaddset(&mut own, libc::SIGALRM);
        libc::sigprocmask(libc::SIG_UNBLOCK, &own, std::ptr::null_mut());
        libc::alarm(SECONDS);
    }
}

/// What a call of the system's said.
fn done(code: libc::c_long) -> io::Result<()> {
    match code {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Changes one thing of this process.
fn set(what: libc::c_int, value: libc::c_ulong) -> io::Result<()> {
    let none: libc::c_ulong = 0;
    // SAFETY: it takes numbers.
    done(unsafe { libc::prctl(what, value, none, none, none) }.into())
}

/// Takes from this process what no script needs.
fn confine() -> io::Result<()> {
    let limits = [
        (libc::RLIMIT_CPU, BUSY),
        (libc::RLIMIT_DATA, MEMORY),
        // No further file, socket, process or thread. That stops no call which needs none, such as
        // one that removes a file or ends another program: see `filter`.
        (libc::RLIMIT_NOFILE, 0),
        (libc::RLIMIT_NPROC, 0),
    ];
    // Whatever the window had open and did not keep for itself.
    // SAFETY: it takes numbers, and nothing here owns one of the files that are closed.
    done(unsafe { libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, 0) })?;
    // To be ended by a limit is no crash that the system has to keep.
    set(libc::PR_SET_DUMPABLE, 0)?;
    for (what, most) in limits {
        let own = libc::rlimit {
            rlim_cur: most,
            rlim_max: most,
        };
        // SAFETY: it reads a struct that outlives the call.
        done(unsafe { libc::setrlimit(what, &own) }.into())?;
    }
    filter()
}

/// The calls that a run still needs: for memory, its clock and the seed of a hash table, to write what
/// came of it, and to end. Rust ends a program that is out of memory by a signal, which [`filter`] lets
/// this process send to itself.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
const CALLS: [libc::c_long; 17] = [
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_brk,
    libc::SYS_mmap,
    libc::SYS_munmap,
    libc::SYS_mremap,
    libc::SYS_madvise,
    libc::SYS_futex,
    libc::SYS_rt_sigreturn,
    libc::SYS_rt_sigaction,
    libc::SYS_rt_sigprocmask,
    libc::SYS_sigaltstack,
    libc::SYS_clock_gettime,
    libc::SYS_getrandom,
    libc::SYS_getpid,
    libc::SYS_gettid,
    libc::SYS_exit_group,
];

/// Has the system refuse this process every call but [`CALLS`] and a signal to itself. A refused one
/// fails as one that is not permitted, so that another libc, which may try others first, goes on.
///
/// It was tried on x86_64 alone. For aarch64 it is the same with other numbers, and untested.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
fn filter() -> io::Result<()> {
    use std::mem::offset_of;

    /// The processor that this is built for, as the system names it to a filter: the number of its
    /// programs, with 64 bits and the low byte first.
    const KIND: u32 = 0xc000_0000
        | match cfg!(target_arch = "x86_64") {
            true => libc::EM_X86_64 as u32,
            false => libc::EM_AARCH64 as u32,
        };
    let step = |code: u32, k: u32, (jt, jf): (u8, u8)| {
        let code = code as u16;
        libc::sock_filter { code, jt, jf, k }
    };
    // Of a longer number that is its low half, which comes first in memory.
    let load = |at: usize| {
        let code = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
        step(code, at as u32, (0, 0))
    };
    // How many steps to go over if what was loaded is this number, and how many if not.
    let is = |number: u32, over: (u8, u8)| {
        let code = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
        step(code, number, over)
    };
    let end = |how: u32| step(libc::BPF_RET | libc::BPF_K, how, (0, 0));

    // A program can also make the calls of another kind of processor, where the same numbers are
    // others. This one has no reason to.
    let mut steps = vec![
        load(offset_of!(libc::seccomp_data, arch)),
        is(KIND, (1, 0)),
        end(libc::SECCOMP_RET_KILL_PROCESS),
        load(offset_of!(libc::seccomp_data, nr)),
    ];
    for call in CALLS {
        steps.extend([is(call as u32, (0, 1)), end(libc::SECCOMP_RET_ALLOW)]);
    }
    steps.extend([
        is(libc::SYS_tgkill as u32, (0, 3)),
        // Its first argument is the program whose thread gets the signal.
        load(offset_of!(libc::seccomp_data, args)),
        is(std::process::id(), (0, 1)),
        end(libc::SECCOMP_RET_ALLOW),
        end(libc::SECCOMP_RET_ERRNO | libc::EPERM as u32),
    ]);
    let program = libc::sock_fprog {
        len: steps.len() as u16,
        filter: steps.as_mut_ptr(),
    };
    // The system takes no filter without this from a program that is not root's.
    set(libc::PR_SET_NO_NEW_PRIVS, 1)?;
    let mode = libc::c_ulong::from(libc::SECCOMP_MODE_FILTER);
    // SAFETY: the steps, and what points to them, outlive the call.
    done(unsafe { libc::prctl(libc::PR_SET_SECCOMP, mode, &raw const program) }.into())
}

/// The numbers of the calls are those of a processor. For any other kind nobody has tried them, and no
/// script runs without a filter.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn filter() -> io::Result<()> {
    let why = "there is no filter of its calls yet for this kind of processor";
    Err(io::Error::other(why))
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

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::ExitStatus;
    use std::ptr::null;

    use super::*;

    /// Does something in a process of its own. How that one ends.
    fn apart(does: impl FnOnce() -> libc::c_int) -> ExitStatus {
        // SAFETY: the new process makes calls of the system's alone, and ends without cleaning up what
        // is its parent's.
        unsafe {
            let own = libc::fork();
            if own == 0 {
                libc::_exit(does());
            }
            let mut status = 0;
            assert_eq!(libc::waitpid(own, &mut status, 0), own);
            ExitStatus::from_raw(status)
        }
    }

    #[test]
    fn whatever_gets_out_of_the_engine_reaches_no_file_and_no_program() {
        let folder = tempfile::tempdir().unwrap();
        let there = || {
            let all = std::fs::read_dir(folder.path()).unwrap().flatten();
            let mut all: Vec<_> = all.map(|own| own.file_name()).collect();
            all.sort();
            all
        };
        let path = |name: &str| {
            let path = folder.path().join(name).into_os_string();
            CString::new(path.into_encoded_bytes()).unwrap()
        };
        let [file, moved, link, made] = ["file", "moved", "link", "made"].map(path);
        std::fs::write(folder.path().join("file"), "x").unwrap();
        let parent = std::process::id() as libc::pid_t;
        let arguments = [c"true".as_ptr(), null()];
        // One after the other, as any program can. The last one takes the place of this program.
        // SAFETY: each path ends in a zero and outlives the call, and so does the list.
        let calls: [&dyn Fn() -> libc::c_long; 10] = unsafe {
            [
                &|| libc::rename(file.as_ptr(), moved.as_ptr()).into(),
                &|| libc::symlink(moved.as_ptr(), link.as_ptr()).into(),
                &|| libc::unlink(moved.as_ptr()).into(),
                &|| libc::mkdir(made.as_ptr(), 0o700).into(),
                &|| libc::chmod(made.as_ptr(), 0o500).into(),
                &|| libc::open(made.as_ptr(), libc::O_RDONLY).into(),
                &|| libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0).into(),
                // Zero is no signal, and says whether another one could be sent.
                &|| libc::kill(parent, 0).into(),
                &|| libc::syscall(libc::SYS_tgkill, parent, parent, 0),
                &|| libc::execve(c"/bin/true".as_ptr(), arguments.as_ptr(), &null()).into(),
            ]
        };
        let refused = |call: &&dyn Fn() -> libc::c_long| {
            call() == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        };
        let first = |one: Option<usize>| one.map_or(0, |at| at as libc::c_int + 1);
        // The number of the first one that is not refused, or none.
        let let_through = apart(|| match confine() {
            Ok(()) => first(calls.iter().position(|call| !refused(call))),
            Err(_) => 100,
        });
        assert_eq!(let_through.code(), Some(0));
        assert_eq!(there(), ["file"]);
        // Without all that each of them works, or this would show nothing.
        let stopped = apart(|| first(calls.iter().position(|call| call() == -1)));
        assert_eq!(stopped.code(), Some(0));
        assert_eq!(there(), ["link", "made"]);
    }

    /// The number with which this one asks who it is makes a folder there, and the one that gives memory
    /// back starts a program.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn a_call_in_the_way_of_a_program_with_32_bits_ends_the_process() {
        let ended = apart(|| {
            if confine().is_err() {
                return 100;
            }
            // SAFETY: the call reads a path at no address, and changes the register it answers in.
            unsafe {
                std::arch::asm!("int 0x80", inout("eax") libc::SYS_getpid as u32 => _, in("ecx") 0, in("edx") 0)
            };
            0
        });
        // A system that knows no such programs ends it too, by another signal.
        let by = ended.signal();
        assert!(matches!(by, Some(libc::SIGSYS | libc::SIGSEGV)), "{ended}");
    }
}
