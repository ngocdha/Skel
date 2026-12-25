//! Sockets of programs outside the sandbox stay out of reach, whatever the network setting: some of
//! those programs, such as Docker, start others for whoever asks.

use super::CreateSeatbeltCommandArgsParams;
use super::MACOS_PATH_TO_SEATBELT_EXECUTABLE;
use super::create_seatbelt_command_args;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;
use std::net::TcpListener;
use std::os::unix::net::UnixDatagram;
use std::os::unix::net::UnixListener;
use std::process::Command;

/// Prints what it can use. The sockets named first were made outside.
const INSIDE: &str = r#"
import os, socket, sys
folder, port = sys.argv[1:]
unix = socket.AF_UNIX
for kind in [socket.SOCK_STREAM, socket.SOCK_DGRAM]:
    left, right = socket.socketpair(unix, kind)
    left.sendmsg([b'ok'])
    assert right.recvmsg(2)[0] == b'ok'
print('pair')
os.symlink(folder + '/stream', folder + '/alias')
for name, path in [
    ('stream', folder + '/stream'),
    ('alias', folder + '/alias'),
    ('resolver', '/var/run/mDNSResponder'),
]:
    try:
        socket.socket(unix).connect(path)
        print(name)
    except PermissionError:
        pass
for make in [lambda: socket.socket(unix, socket.SOCK_DGRAM), lambda: socket.socketpair(unix, socket.SOCK_DGRAM)[0]]:
    for use in [lambda s: s.connect(folder + '/dgram'), lambda s: s.sendto(b'x', folder + '/dgram')]:
        try:
            end = make()
            use(end)
            end.send(b'x')
        except OSError:
            pass
try:
    socket.create_connection(('127.0.0.1', int(port)), 5)
    print('tcp')
except PermissionError:
    pass
try:
    own = socket.socket(unix)
    own.bind(folder + '/own')
    own.listen()
    socket.socket(unix).connect(folder + '/own')
    print('own')
except PermissionError:
    pass
"#;

#[test]
fn network_access_reaches_no_socket_made_outside() {
    assert_reaches(
        NetworkSandboxPolicy::Enabled,
        /*granted*/ false,
        "pair resolver tcp",
    );
}

#[test]
fn without_network_only_connected_pairs_work() {
    assert_reaches(
        NetworkSandboxPolicy::Restricted,
        /*granted*/ false,
        "pair",
    );
}

#[test]
fn a_grant_for_a_folder_still_holds() {
    assert_reaches(
        NetworkSandboxPolicy::Enabled,
        /*granted*/ true,
        "pair stream alias resolver tcp own reached:dgram",
    );
}

#[track_caller]
fn assert_reaches(network: NetworkSandboxPolicy, granted: bool, expected: &str) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().canonicalize().unwrap();
    let _stream = UnixListener::bind(path.join("stream")).unwrap();
    let datagrams = UnixDatagram::bind(path.join("dgram")).unwrap();
    datagrams.set_nonblocking(true).unwrap();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let root = AbsolutePathBuf::from_absolute_path(&path).unwrap();
    let grants = if granted { vec![root.clone()] } else { vec![] };
    let args = create_seatbelt_command_args(CreateSeatbeltCommandArgsParams {
        command: vec![
            "/usr/bin/python3".to_string(),
            "-c".to_string(),
            INSIDE.to_string(),
            path.display().to_string(),
            tcp.local_addr().unwrap().port().to_string(),
        ],
        file_system_sandbox_policy: &FileSystemSandboxPolicy::workspace_write(
            &[root],
            /*exclude_tmpdir_env_var*/ true,
            /*exclude_slash_tmp*/ true,
        ),
        network_sandbox_policy: network,
        sandbox_policy_cwd: &path,
        enforce_managed_network: false,
        managed_network: None,
        extra_allow_unix_sockets: &grants,
    })
    .unwrap();
    let output = Command::new(MACOS_PATH_TO_SEATBELT_EXECUTABLE)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let mut seen = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if datagrams.recv(&mut [0; 9]).is_ok() {
        seen.push("reached:dgram".to_string());
    }
    assert_eq!(seen.join(" "), expected, "{output:?}");
}
