//! Takes connections from the listeners, and knows when nothing more can be refused to a command that has
//! ended. Its result then need not wait for a refusal that cannot come.
//!
//! Until it ends, a connection is in at least one of three places: the kernel's queue of its listener,
//! the count of those whose command is not known, and the count of its own command. It gets into the next
//! one before it leaves the one before, so whoever looks at them in this order misses none.

use rama_core::Service;
use rama_core::extensions::ExtensionsMut;
use rama_core::extensions::ExtensionsRef;
use rama_core::graceful::ShutdownGuard;
use rama_core::rt::Executor;
use rama_net::stream::SocketInfo;
use rama_tcp::TcpStream;
use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;
use std::sync::Weak;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::error;
use tracing::trace;

/// A connection counts as open while one of these is held. The state of a connection has one, and nothing
/// can be refused to it without that state.
pub(crate) type OpenConnection = watch::Receiver<()>;

/// Comes with a connection whose command is not known yet.
#[derive(Clone, Debug)]
struct Unnamed(Arc<Mutex<Option<OpenConnection>>>);

/// The connections to all listeners of a proxy.
#[derive(Default)]
pub(crate) struct Arrivals {
    /// Those whose command is not known: not yet, or for good where nothing says it.
    unnamed: watch::Sender<()>,
    listeners: Mutex<Vec<Weak<TcpListener>>>,
}

impl Arrivals {
    /// Looks into the queue of `listener` from now on. Do this before anything can connect to it, and then
    /// serve it.
    pub(crate) fn watch(&self, listener: TcpListener) -> Arc<TcpListener> {
        let listener = Arc::new(listener);
        self.listeners().push(Arc::downgrade(&listener));
        listener
    }

    /// Serves the connections to `listener`. This is the loop of Rama's `serve_graceful`, which cannot
    /// count a connection before the kernel has let go of it.
    pub(crate) async fn serve<S>(
        &self,
        listener: Arc<TcpListener>,
        guard: ShutdownGuard,
        service: S,
    ) where
        S: Service<TcpStream>,
    {
        let service = Arc::new(service);
        let mut cancelled = pin!(guard.cancelled());
        loop {
            let accepted = poll_fn(|cx| {
                let open = self.unnamed.subscribe();
                let accepted = listener.poll_accept(cx);
                accepted.map_ok(|(stream, peer)| (stream, peer, open))
            });
            let accepted = tokio::select! {
                _ = cancelled.as_mut() => break,
                accepted = accepted => accepted,
            };
            match accepted {
                Ok((stream, peer, open)) => {
                    let info = SocketInfo::new(stream.local_addr().ok(), peer);
                    let mut stream = TcpStream::new(stream);
                    let extensions = stream.extensions_mut();
                    extensions.insert(info);
                    extensions.insert(Executor::graceful(guard.clone()));
                    extensions.insert(Unnamed(Arc::new(Mutex::new(Some(open)))));
                    let service = Arc::clone(&service);
                    guard.spawn_task(async move {
                        let _ = service.serve(stream).await;
                    });
                }
                Err(err) if rama_net::conn::is_connection_error(&err) => {
                    trace!("proxy connection failed before it was accepted: {err}");
                }
                Err(err) => {
                    // Most likely too many files are open. Some may be closed by then.
                    error!("failed to accept a proxy connection: {err}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    /// Waits until the command of each connection that was made before this is known, or the connection
    /// has ended.
    pub(crate) async fn named(&self) {
        while self.any_queued() {
            // The task of its listener takes it.
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        self.unnamed.closed().await;
    }

    /// Whether the kernel has a connection that the proxy did not take yet.
    #[cfg(unix)]
    fn any_queued(&self) -> bool {
        use std::os::fd::AsRawFd;

        let mut listeners = self.listeners();
        listeners.retain(|listener| listener.strong_count() > 0);
        listeners.iter().filter_map(Weak::upgrade).any(|listener| {
            // Before the queue, as that is where one goes from there.
            #[cfg(target_os = "macos")]
            if any_half_open(listener.as_raw_fd()) {
                return true;
            }
            let mut queue = libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `queue` is one valid entry, and a timeout of zero does not wait.
            let found = unsafe { libc::poll(&mut queue, 1, 0) };
            // If this failed, there may be one.
            found != 0
        })
    }

    /// Nothing tells here, and the shared listeners are not counted, so there may always be one.
    #[cfg(not(unix))]
    fn any_queued(&self) -> bool {
        true
    }

    fn listeners(&self) -> MutexGuard<'_, Vec<Weak<TcpListener>>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether a connection to the `listener` is not in its queue yet. On macOS a program can have connected, and
/// even have ended, before the kernel puts its connection there. Linux does that first.
#[cfg(target_os = "macos")]
fn any_half_open(listener: std::os::fd::RawFd) -> bool {
    // From <sys/proc_info.h>, as the libc crate has neither: the number of the question, the size of
    // `struct socket_fdinfo`, and where `psi.soi_incqlen`, a short, is in it.
    const PROC_PIDFDSOCKETINFO: libc::c_int = 3;
    const SIZE: usize = 792;
    const INCOMPLETE: usize = 196;

    #[repr(C, align(8))]
    struct Info([u8; SIZE]);

    let mut info = Info([0; SIZE]);
    // SAFETY: the kernel writes at most `SIZE` bytes to `info`, which has as many.
    let written = unsafe {
        libc::proc_pidfdinfo(
            libc::getpid(),
            listener,
            PROC_PIDFDSOCKETINFO,
            (&raw mut info).cast(),
            SIZE as libc::c_int,
        )
    };
    // Without an answer the queue alone has to do.
    written == SIZE as libc::c_int && info.0[INCOMPLETE..INCOMPLETE + 2] != [0, 0]
}

/// Takes what counts `stream` among the connections whose command is not known.
pub(crate) fn take_unnamed(stream: &TcpStream) -> Option<OpenConnection> {
    let Unnamed(open) = stream.extensions().get()?;
    open.lock().unwrap_or_else(PoisonError::into_inner).take()
}

#[cfg(test)]
#[cfg(unix)]
#[path = "arrivals_tests.rs"]
mod tests;
