# Sandboxed commands and your local services

**Status: built for Linux**, as option 4, on 24 December 2026, **and for [macOS](#macos)** a day later. How to
use it is in [Sandbox and secrets](sandbox.md#local-services). The rest of this page is what led to the
choice, and "today" in it means before the change. The gap was measured that day on Linux 7.4 with Skel's own
sandbox (bubblewrap and seccomp), and the options [with stand-ins](#how-it-was-measured) for it.

## The gap

A profile with `network_access = true` lets sandboxed commands reach more than the internet. They can also
connect to the Unix sockets of programs that run as you, and some of those programs start others on request,
outside the sandbox.

| Checked | Result |
| --- | --- |
| Local sockets a sandboxed command connects to, network on | 65, among them the D-Bus session bus, `systemd/private`, the keyring, `gpg-agent`, Wayland and X11 |
| The same with network off | None |
| A read-only query to the systemd user manager, network on | Answered |
| Starting a program outside the sandbox | Works on a private D-Bus made for the test. The command could not write the home folder. The service it asked for ran outside its namespaces and did. |
| The same through your own systemd | Not tried, on purpose |
| Network off, a datagram to a socket in `/tmp` | Arrives. The sandbox blocks `connect`, not this. |

So a profile with network access does not hold back a command that means harm. Profiles without it, which is
the default, are not affected in this way. The gap comes from Codex and is older than Skel's changes.

## Options

| | 1. Hide the session bus and systemd | 2. Hide your runtime folder, the system bus, X11 and container sockets | 3. Landlock: no socket made outside the sandbox |
| --- | --- | --- | --- |
| Sockets left of 65 | 54 | 34, nearly all of root's services, which decide themselves who may ask | 0 |
| Stops the systemd way out | Yes | Yes | Yes |
| Stops the others: X11 and Wayland input, Docker, `tmux` | No | Yes, for those on the list | Yes |
| Breaks in the sandbox | Keyring, so also Git and `gh` logins kept there | That, `gpg-agent`, SSH agents in the runtime folder, clipboard, windows and sound | That, and a server of one command cannot be reached by the next, unless its folder is allowed |
| Still works | DNS, HTTPS, sockets and buses a command makes itself | The same | The same |
| Needs | Nothing new | Nothing new | Linux 7.1 or later. Older kernels need another option too. |
| Distance from Codex | Small: beside the mask for `/tmp/codex-daemon-UID` | The same, with a list | Larger: new code in the sandbox launcher |

**4. A ban on Unix sockets.** A command may not create one at all, apart from connected pairs. Codex's sandbox
has this seccomp rule already, for its proxy mode. It works on every kernel Skel supports, leaves none of the
65, and also stops the datagram above. The rule needed one addition: a datagram or raw pair can still send to
any address, so those pairs are refused as well. DNS, HTTPS, Git over HTTPS, Cargo metadata and Node child
processes still worked. Sockets a command makes itself did not: a private D-Bus, Python's multiprocessing
manager, a Node pipe server. The same three fail today with network off.

**5. Leave it** and document the limit.

**Route digest and prompt.** Options 1 to 4 act where the sandbox is put together, as the existing mask does.
The stored permissions stay as they are, so older sessions resume and requests to the model do not change. A
setting that opens a socket again would have to join the digest, but only when it is used.

## What other agents do

Read on 24 December 2026, from source or from the maintainers' own words unless noted. Nothing here was run.

| Agent | Local sockets with network on, Linux |
| --- | --- |
| Claude Code ([sandbox-runtime](https://github.com/anthropic-experimental/sandbox-runtime)) | Option 4 by default, with one switch that allows all. macOS has a list of allowed paths. |
| Codex, proxy mode ([README](https://github.com/openai/codex/blob/main/codex-rs/linux-sandbox/README.md)) | Option 4, with one switch that allows all |
| Codex, plain `network_access = true` | Open. This is what Skel inherited. |
| Gemini CLI ([source](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/sandbox/linux/bwrapArgsBuilder.ts)) | Its bubblewrap arguments hide `/tmp` but not `/run`, and its seccomp filter blocks only `ptrace`, so it looks open |
| nono ([advisory](https://osv.dev/vulnerability/GHSA-27vp-2mmc-vmh3)) | Had this same way out through `systemd-run --user`, CVE-2026-47128. Fixed in 0.55.0 with a list of allowed sockets. |

## Recommendation

**Refuse by default: option 3 on Linux 7.1 or later, option 4 on older kernels.** A setting of your own lets
sockets back in: by path with option 3, all or none with option 4. This replaces an earlier recommendation of
option 2, made before option 4 was measured.

- A list of what to hide, as in options 1 and 2, misses whatever is not on it.
- Option 4 reuses a rule that is in the sandbox already.
- What breaks mostly needs approval already. A commit writes `.git`, which the sandbox keeps read-only, so it
  runs outside the sandbox once you allow it, with your keyring and agents. So does a push that needs one of
  these.
- Option 4 can come first and alone. Option 3 then gives newer kernels back the sockets that commands make
  themselves.

**What stayed open:** services on local TCP ports, which network access includes, and sending out files that a
command can read. Since 31 December 2026 a list of [`sites`](sandbox.md#sites) limits both to the hosts in it.

**Afterwards.** The built rule was checked inside Skel's sandbox. The table's tools gave the results of option
4, and with network off nothing changed for them. Git over HTTPS, `git status`, Cargo metadata and `curl` work
with network on.

## macOS

Seatbelt's rule for network access was a bare `(allow network-outbound)`, which includes every Unix socket.
Measured on 25 December 2026 on macOS 27.3, with network access on. The probe only connected to services and
sent them nothing.

| | Before | After |
| --- | --- | --- |
| Docker's socket, the SSH agent's | Connects | Refused |
| A socket made outside, directly or through a symlink, and a datagram to one | Arrives | Refused |
| Connected pairs, stream and datagram | Work | Work |
| DNS, HTTPS, local TCP ports | Work | Work |
| A server that a command starts on a Unix socket of its own | Works | Can be made, and nothing in the sandbox can connect to it |

With network access off, all of them but the pairs were refused already.

- **The rule** refuses connections to Unix sockets and allows one, `/private/var/run/mDNSResponder`. macOS
  looks up names over it, and without it no host is found.
- **Seatbelt sees the path**, which seccomp does not, so sockets could be allowed by folder. They are not:
  `/tmp` is writable to commands and is also where tmux and others listen.
- **The same switch** as on Linux lifts it, `allow_unix_sockets` under `[skel]`. Grants for single sockets,
  which Codex's code can make, still hold. The proxy mode has settings of its own and is unchanged.

## How it was measured

On Linux, Skel ran each command in its own sandbox against a stand-in for the model. Options 1 and 2 were
imitated with bubblewrap around the same tools, option 3 with a small Landlock program and option 4 with a
small seccomp filter, neither inside Skel's sandbox. The tools tried were a DNS lookup, an HTTPS connection,
`busctl`, connections to the `gpg-agent`, Wayland and Docker sockets, a private D-Bus, and sockets that a
command made itself. Docker's socket was closed to this user from the start.
