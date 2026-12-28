//! Skel only: keeps the tests off the network. Many configurations of a test name the servers of OpenAI,
//! and one that is slow to answer fails a test that has nothing to do with it.
//!
//! This stands in for the system's `getaddrinfo` in the test program. It finds no name of another host.
//! Loopback, addresses in digits and this machine's own name go on to the system.

use std::ffi::CStr;
use std::net::IpAddr;
use std::sync::Once;

use libc::addrinfo;
use libc::c_char;
use libc::c_int;

type Lookup = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const addrinfo,
    *mut *mut addrinfo,
) -> c_int;

/// Whether `host` is looked up elsewhere. A name without a dot is one of this machine.
fn is_outside(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    host.contains('.') && !host.ends_with(".localhost") && host.parse::<IpAddr>().is_err()
}

/// # Safety
///
/// As for the function of the same name in the C library.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn getaddrinfo(
    node: *const c_char,
    service: *const c_char,
    hints: *const addrinfo,
    found: *mut *mut addrinfo,
) -> c_int {
    if !node.is_null() {
        // SAFETY: the caller gives a string of C.
        let host = unsafe { CStr::from_ptr(node) }.to_string_lossy();
        // An IPv6 address can have the name of an interface after it.
        if is_outside(&host) && !host.contains('%') {
            // Once is enough: many tests do, and most of them do not care for the answer.
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                eprintln!("Tests are offline: {host} and other hosts are not found, on purpose.");
            });
            return libc::EAI_NONAME;
        }
    }
    // SAFETY: the next function of this name is the system's, and it gets what it was called with.
    unsafe {
        let next = libc::dlsym(libc::RTLD_NEXT, c"getaddrinfo".as_ptr());
        assert!(!next.is_null(), "the system has no getaddrinfo");
        std::mem::transmute::<*mut libc::c_void, Lookup>(next)(node, service, hints, found)
    }
}

#[cfg(test)]
mod tests {
    use super::is_outside;

    #[test]
    fn only_names_of_other_hosts_are_outside() {
        for host in ["chatgpt.com", "api.openai.com.", "10.example"] {
            assert!(is_outside(host), "{host}");
        }
        for host in [
            "localhost",
            "a.localhost",
            "my-laptop",
            "127.0.0.1",
            "::1",
            "10.0.0.1",
        ] {
            assert!(!is_outside(host), "{host}");
        }
    }
}
