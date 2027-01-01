//! The MCP server that `agy` starts. It passes lines between `agy` and the Skel that serves the
//! tools, over a socket in a folder that only this user can open.
use std::io::Read;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;

/// The first argument with which Skel is this server. The socket's path comes after it.
pub const ARGUMENT: &str = "--antigravity-tools";

fn pass(mut from: impl Read, mut to: impl Write) {
    let mut buf = [0; 16 * 1024];
    while let Ok(n @ 1..) = from.read(&mut buf) {
        if to.write_all(&buf[..n]).and_then(|()| to.flush()).is_err() {
            break;
        }
    }
}

/// Runs until Skel closes the socket, or `agy` its end and Skel has answered.
pub fn run(socket: &Path) -> std::io::Result<()> {
    let socket = UnixStream::connect(socket)?;
    let own = socket.try_clone()?;
    std::thread::spawn(move || {
        pass(std::io::stdin().lock(), &own);
        let _ = own.shutdown(Shutdown::Write);
    });
    pass(&socket, std::io::stdout().lock());
    Ok(())
}
