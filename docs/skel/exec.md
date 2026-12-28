# The plain prompt and `skel exec`

Part of [Skel's guide](README.md).

## The plain prompt

The plain prompt reads one line per turn. A blank line after a turn
or EOF closes the session. Only a terminal can grant an approval. Approvals
cover one command or patch, or the requested permissions for one turn.
Text typed before an approval prompt appears is discarded, so it cannot
answer a request you have not seen.
Ctrl-C interrupts the current turn, closes background terminals and allows
up to three seconds to drain events before the ten-second shutdown timeout.
About two of those seconds are for saving the results of the current group of
tool calls, so the thread can be resumed even when the disk is slow.
SIGTERM and SIGHUP cancel the turn the same way, except that they leave
`--background detached` servers running. A signal that arrives while
the thread starts takes effect once it has started, before any turn.
The prompt prints each command as it starts. If one fails, it prints the exit
code and the last line of output. A command that the sandbox stops at once
prints `Command denied by sandbox` instead, and secrets in the command are
redacted, because either could expose a credential. The model still receives
the output. The answer, warnings and approval requests show control
characters and invisible format characters, such as bidi overrides and
zero-width spaces, as `\u{...}` escapes.
Declining a request ends the session once the turn finishes.
Continue with `skel resume`.

## Unattended runs

`exec`, `--json` and piped stdin each select one unattended turn: nobody is asked anything, and
a request for approval counts as denied.

```sh
skel exec "Why does the build fail?"            # the answer on stdout
skel exec --json "Why does the build fail?"     # JSON lines on stdout
skel exec --read-only --max-requests 40 --worktree fix-build --json "Fix the build"
```

| | stdout | stderr |
| --- | --- | --- |
| Without `--json` | The answer, and nothing else | The session's ID, each command as it starts, failures, warnings |
| With `--json` | One JSON object a line, as below | Warnings and errors |

`--json` alone decides the format. Before 28 December 2026 `exec` and piped stdin wrote JSON
lines without it, so a script that reads them has to say `--json` now.

Each JSON line has `version` equal to 1, a `type` and a `data` object.
Read the ID from `thread.started.data.thread_id` and the profile of the run
from `profile` beside it. Its `sandbox` is `ok`, or
`unavailable` when commands cannot run in their sandbox on this machine and
so will all fail. It is absent when they run on another machine. `read_only` is true in a
[read-only](#read-only) run, and `limits` holds the [ceilings](#ceilings) that were set. The final
record is `turn.completed`, `turn.failed`, `turn.denied`, `turn.cancelled` or `turn.limited`. A
`request.retrying` record says that a request broke and is being sent again,
after `wait_ms` milliseconds, as retry `attempt` of at most `limit`. If a
request ended the turn, `turn.failed` has a `cause`: `no_answer`, `key`, `model`,
`spent`, `busy`, `broke`, `full` or `other`. Where the server said when to try
again, `retry_at` is that time in Unix seconds.
At the prompt, a failed request prints its error and asks for the next line. A run that is
[refused before it begins](#exit-codes) writes no record at all: stdout stays empty, and stderr
says why.

## Read-only

`--read-only` makes a run change nothing, whatever its profile allows. Use it when you ask a
model only to look: a small one sometimes edits files all the same.

- Commands have nowhere to write and no network, as with `sandbox_mode = "read-only"`.
- Nothing is asked, so nothing can be approved. A command that the sandbox stops fails, and a
  request to leave the sandbox is refused. No rule in Skel's home and no earlier yes lets a
  command out either.
- The model is offered neither `apply_patch` nor a way to ask for more permissions.

It holds for this run alone. The session's record keeps what the profile allows, so
`skel resume` works with or without the option. In the terminal interface, Shift+Tab or
`/read-only` turns it on and off between turns. It then counts for commands that start from the
next turn on: one that already runs in the background keeps what it began with, and `/ps` stops it. A read-only run needs the sandbox to work: where
`thread.started` says `sandbox: unavailable`, every command fails.

## Ceilings

A run that nobody watches can send requests for as long as its server takes them. Three options
stop it, and each has a setting of the same name under `[skel]` in the profile:

| Option | Setting | Stops the session once |
| --- | --- | --- |
| `--max-requests COUNT` | `max_requests` | this run has sent COUNT requests to the model, failed ones included |
| `--max-tokens TOKENS` | `max_tokens` | the session has used TOKENS tokens, input and output together |
| `--max-spend USD` | `max_spend` | the session has spent USD dollars |

Skel checks before each request, and at a ceiling it sends no more. The request that crosses a
ceiling still completes, because what it cost is known only then. An unattended run ends with
`turn.limited` and [exit code 4](#exit-codes). Its `limit` is `requests`, `tokens` or `spend`,
and `used` holds what the session used: `requests`, `tokens` and, with a price, `spend_usd`.
`turn.completed` carries `used` too when a ceiling or a price is set.

Tokens and money count for the whole session, cut-off answers and earlier runs of it included, so a
resumed session that is over its ceiling sends nothing. Requests count for one run. An option takes
the place of the profile's setting. The ceilings also hold in the terminal interface, in a [session
that goes on without its terminal](sessions.md#leave-a-session-running) and over SSH.

**Skel knows no prices.** A ceiling on spending is refused unless the profile says what its
model costs, in US dollars for a million tokens, as your provider's price list has it:

```toml
[skel.price]
input = 0.00
cached_input = 0.00   # optional: without it cached input counts as input
output = 0.00         # reasoning tokens are output
```

The figure is Skel's own count at these prices, not the provider's bill: a wrong or outdated price
gives a wrong ceiling, and a request that failed before the server said what it used is not
counted. `--max-requests` needs no price and bounds a loop of failing requests.

## Background servers

Under `skel_tools`, a server that a command starts with `&` outlives the
command and the turn. The model gets the command's exit code and a session
ID, polls the server's output with `wait_command` and ends it with `stop`.
In the terminal interface `/ps` lists it as it does other commands in the background.
Ctrl-C, exiting Skel, SIGTERM and SIGHUP stop it too, and so does eviction
when 64 commands are kept. This covers commands that run without a sandbox,
such as approved escalations, and both the macOS and Linux sandboxes.
Skel stops a command's process group. On macOS, and for commands run
without a sandbox, a process that leaves it with `setsid` or a double fork
keeps running after Skel exits, still under the command's sandbox if it had one.
Under the Linux sandbox it ends with Skel, as its namespace does.

If Skel is killed or crashes, a command that still runs is stopped too. On Linux the kernel
does it. macOS has nothing for this, so there a small shell waits beside each command that has
no terminal, and stops its process group when Skel is gone: SIGTERM, then SIGKILL after two
seconds. You see it in `ps` as `/bin/sh -c read -r over …`. It ends with the command.

Under the Linux sandbox the namespace's first process reports the command's
exit and then stays until the server ends. A stop asks that process to send
the server SIGTERM, so it gets the same time to clean up as outside the
sandbox: up to two seconds, after which Skel kills it. The stop returns as
soon as the server has ended. With network restricted the sandbox still
refuses `bind`, so only a profile that allows network can serve a port. A
`tty` command keeps its background processes too: a small process leads the
terminal session in place of the shell, so the terminal does not hang the
server up when the shell exits.

For an unattended run whose results are checked after Skel exits,
`--background detached` leaves such servers running instead. Skel then starts
one small process that reads their output and discards it, so a server
neither blocks nor dies of SIGPIPE, and it exits once the servers close their
output. Commands that are still running, servers stopped with `wait_command`
(even if Skel exits before the stop finishes), servers under the Linux
sandbox, whose namespace ends with Skel, and servers started by a `tty`
command, whose terminal hangs up once Skel exits, are still stopped. So are
all servers on Ctrl-C: a run aborted by hand has nothing left to check them. A
turn that fails or that Skel aborts for another reason leaves the servers
running like a turn that completes, and so do SIGTERM and SIGHUP, which is
what a harness sends on a timeout. Skel refuses the flag in an interactive
session. Stop the servers yourself when the checks finish. A server that
must outlive Skel has to start from a command without `tty`.

## Denied approvals

A declined approval emits `approval.denied` at once, with its `kind` and
`call_id`. If the turn then fails or is cancelled, the final record keeps that
type and sets `denied` to true. Do not retry such a turn automatically.
A command that the sandbox stops emits `command.started` and then
`command.finished` with status `failed`. It is not an approval denial, so it
does not set `denied`.
A call of an [MCP server's tool](mcp.md) emits `tool.started` with its `server`, `tool` and
`arguments`, and `tool.finished` with status `completed` or `failed`.
A project marked untrusted without its own `approval_policy`, or a granular
policy that allows sandbox approvals, is different. There Skel asks again
before running a blocked command without the sandbox, even if you approved the
first run. Declining that request, or running unattended, counts as a denial.
An unattended turn that ends without any answer text fails. The
interactive prompt reports the empty answer and stays open.

## Counters

The final record also carries `data.counters` for that turn alone. They hold
counts, tool names, error codes and argument names, never message text, paths,
commands or file contents.

- `tool_calls`: calls by tool, as `exec_command`, `write_stdin`,
  `wait_command`, `read`, `apply_patch`, `checkpoint` and `other`. A patch
  typed as a shell command counts under `exec_command`. A `checkpoint` call
  counts whether it was accepted or not. `read_skill`, for [skills](skills.md), is there only
  where it was called.
- `reads`: `read_tool` counts `read` calls and `shell` counts files read by
  shell commands, as Core parses them. `reads_after_patch` counts the first
  read of a file after a patch changed it.
- `model_requests` and `tokens` (`input`, `cached_input`, `output`,
  `reasoning`, `total`): the responses of this turn and the usage they
  reported, compaction requests included.
- `reconnects`: requests sent again after the stream broke or the server failed.
- `prompt_tokens_upper_bound`: the input tokens of the turn's first
  non-compaction request, or null when that request reports no usage. It
  bounds the size of the prompt plus tool declarations from above, since it
  also holds the history and the user's message.
- `compactions`: automatic context compactions during the turn. A
  checkpoint the model asked for is not one.
- `fallback`: which step of each [fallback pass](context.md#when-the-context-fills)
  built the installed view, as `summary` or `masked`, and `cut` for a pass
  that also cut the newest results. A pass that found nothing to mask and
  only cut counts under `cut` alone. A pass that ends the turn installs
  nothing and shows as the `context_window_exceeded` stop reason. The
  fallback's steps exist only on the stateless routes, so a compaction
  anywhere else, native remote compaction included, counts under
  `compactions` only.
- `checkpoints_installed`: views installed from the model's own
  [`checkpoint`](context.md#model-chosen-checkpoints) calls.
- `cut_outputs`: tool results the model sees shortened, either by the tool
  itself, found by the marker it writes into the text, or by the model's
  tool output limit when Core records the result in history. Text that only
  quotes a marker does not count.
- `failed_patches`: patches refused for their `grammar`, because their
  `context` lines did not match, that failed while being applied (`apply`), or
  for another reason (`other`). A shell patch whose heredoc quoting breaks
  runs as an ordinary command and is not counted here.
- `patches_with_line_numbers`: patches with an added, removed or context
  line that starts with digits and a tab, or digits and `: `, as `read` and
  patch results number lines. The model should leave those numbers out. A
  patch whose file content really starts that way, such as a TSV row, also
  counts.
- `rejected_arguments`: `count` of argument names a tool does not declare,
  their `names` when they look like identifiers, and `parse_errors`, the
  results that say the arguments were missing, malformed or of a wrong type.
- `stop_reason`: `completed`, `failed`, `denied`, `cancelled`, `limited` or
  `empty_answer`. A failure or cancellation with a known cause appends its
  code, as in `failed:context_window_exceeded` or `cancelled:interrupted`.
  A cause that came with an HTTP status appends the number too, as in
  `failed:http_connection_failed:402`. An unreachable server has no status.

## Exit codes

| Exit | Meaning | Final record |
| ---: | --- | --- |
| 0 | The turn completed. Verify the work separately. | `turn.completed` |
| 1 | Failed after the run began: the model's server, a request or Skel itself | `turn.failed` |
| 2 | Refused before the run began: the arguments, the settings, a policy, or a session that cannot be resumed. Nothing was sent to a model, and the same command will be refused again. | none |
| 3 | Blocked: an approval or an answer was needed that nobody gave, even if the turn failed afterwards. Do not retry it as it is. The terminal interface goes on instead. | `turn.denied`, or `turn.failed` with `denied` |
| 4 | A [ceiling](#ceilings) on requests, tokens or spending stopped the run | `turn.limited` |
| 130 | Cancelled, including by SIGTERM or SIGHUP and after a denial | `turn.cancelled` |

Until 28 December 2026 a refused start exited with 1. `skel stop`, `skel sessions`,
`skel init` and `skel doctor` exit with 2 for arguments they cannot take and with 1 when what
they were asked to do fails.
