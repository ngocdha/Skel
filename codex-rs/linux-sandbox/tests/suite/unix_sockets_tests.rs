//! Sockets of programs outside the sandbox stay out of reach, whatever the network setting: some of
//! those programs, such as the systemd user manager, start others for whoever asks.

use super::codex_linux_sandbox_exe;
use super::create_env_from_core_vars;
use super::should_skip_bwrap_tests;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;
use std::process::Command;
use std::process::Stdio;

/// Listens outside the sandbox, runs the client inside it, and prints what each of them saw.
const OUTSIDE: &str = r#"
import os, socket, subprocess, sys
folder, client, *sandbox = sys.argv[1:]
unix = socket.AF_UNIX
listeners = {}
for name, kind, address in [
    ('stream', socket.SOCK_STREAM, folder + '/stream'),
    ('seqpacket', socket.SOCK_SEQPACKET, folder + '/seqpacket'),
    ('dgram', socket.SOCK_DGRAM, folder + '/dgram'),
    ('abstract', socket.SOCK_STREAM, '\0' + folder),
]:
    listeners[name] = socket.socket(unix, kind)
    listeners[name].bind(address)
    if kind != socket.SOCK_DGRAM:
        listeners[name].listen()
tcp = socket.create_server(('127.0.0.1', 0))
done = subprocess.run([*sandbox, 'python3', '-c', client, folder, str(tcp.getsockname()[1])],
    capture_output=True, text=True, timeout=30)
sys.stderr.write(done.stderr)
seen = done.stdout.split()
for name, listener in listeners.items():
    listener.setblocking(False)
    try:
        listener.recv(9) if name == 'dgram' else listener.accept()
        seen.append('reached:' + name)
    except BlockingIOError:
        pass
print(' '.join(seen))
sys.exit(done.returncode)
"#;

const INSIDE: &str = r#"
import socket, sys
folder, port = sys.argv[1:]
unix = socket.AF_UNIX
kinds = [socket.SOCK_STREAM, socket.SOCK_SEQPACKET, socket.SOCK_DGRAM, socket.SOCK_RAW]
flags = [0, socket.SOCK_CLOEXEC | socket.SOCK_NONBLOCK]
for kind in kinds:
    for flag in flags:
        for make in [lambda: socket.socket(unix, kind | flag), lambda: socket.socketpair(unix, kind | flag)[0]]:
            for address in [folder + '/stream', folder + '/seqpacket', folder + '/dgram', '\0' + folder]:
                for use in [lambda s: s.connect(address), lambda s: s.sendmsg([b'x'], [], 0, address)]:
                    try:
                        with make() as end:
                            # A full queue must not hang the test.
                            end.settimeout(0.2)
                            use(end)
                            end.send(b'x')
                    except OSError:
                        pass
for flag in flags:
    left, right = socket.socketpair(unix, socket.SOCK_STREAM | flag)
    # Not `send`, which the sandbox refuses without network.
    left.sendmsg([b'ok'])
    assert right.recvmsg(2)[0] == b'ok'
print('pair')
try:
    socket.create_connection(('127.0.0.1', int(port)), 5)
    print('tcp')
except OSError:
    pass
try:
    own = socket.socket(unix)
    own.bind(folder + '/own')
    own.listen()
    socket.socket(unix).connect(folder + '/own')
    print('own')
except OSError:
    pass
"#;

#[test_case::test_case(NetworkSandboxPolicy::Enabled, false, "pair tcp"; "network")]
#[test_case::test_case(NetworkSandboxPolicy::Restricted, false, "pair"; "no_network")]
#[test_case::test_case(
    NetworkSandboxPolicy::Enabled, true,
    "pair tcp own reached:stream reached:seqpacket reached:dgram reached:abstract";
    "network_and_the_user_allows_them"
)]
#[test_case::test_case(
    NetworkSandboxPolicy::Restricted, true, "pair reached:dgram";
    "no_network_and_the_user_allows_them"
)]
#[tokio::test]
async fn sockets_made_outside_are_out_of_reach(
    network: NetworkSandboxPolicy,
    allowed: bool,
    expected: &str,
) {
    if should_skip_bwrap_tests().await {
        eprintln!("skipping bwrap test: bwrap sandbox prerequisites are unavailable");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let profile = PermissionProfile::workspace_write_with(
        &[AbsolutePathBuf::from_absolute_path(folder.path()).unwrap()],
        network,
        /*exclude_tmpdir_env_var*/ true,
        /*exclude_slash_tmp*/ true,
    );
    let mut command = Command::new("python3");
    command
        .args(["-c", OUTSIDE])
        .arg(folder.path())
        .arg(INSIDE)
        .arg(codex_linux_sandbox_exe())
        .arg("--sandbox-policy-cwd")
        .arg(folder.path())
        .arg("--permission-profile")
        .arg(serde_json::to_string(&profile).unwrap());
    if allowed {
        command.arg("--allow-unix-sockets");
    }
    let output = command
        .arg("--")
        .env_clear()
        .envs(create_env_from_core_vars())
        .current_dir(folder.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        expected,
        "{output:?}"
    );
}
