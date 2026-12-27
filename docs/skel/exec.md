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

`exec`, `--json` and piped stdin select one unattended turn. Batch stdout
carries JSONL objects with `version` equal to 1, a `type` and a `data` object.
Read the ID from `thread.started.data.thread_id` and the profile of the run
from `profile` beside it. Its `sandbox` is `ok`, or
`unavailable` when commands cannot run in their sandbox on this machine and
so will all fail. It is absent when they run on another machine. The final
record is `turn.completed`, `turn.failed`, `turn.denied` or `turn.cancelled`. A
`request.retrying` record says that a request broke and is being sent again,
after `wait_ms` milliseconds, as retry `attempt` of at most `limit`. If a
request ended the turn, `turn.failed` has a `cause`: `no_answer`, `key`, `model`,
`spent`, `busy`, `broke`, `full` or `other`. Where the server said when to try
again, `retry_at` is that time in Unix seconds.
At the prompt, a failed request prints its error and asks for the next line. Startup
errors can exit before emitting any events. Diagnostics go to stderr.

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
Under the Linux sandbox its namespace should end with Skel, but this has
not been tested.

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
  counts whether it was accepted or not.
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
- `stop_reason`: `completed`, `failed`, `denied`, `cancelled` or
  `empty_answer`. A failure or cancellation with a known cause appends its
  code, as in `failed:context_window_exceeded` or `cancelled:interrupted`.
  A cause that came with an HTTP status appends the number too, as in
  `failed:http_connection_failed:402`. An unreachable server has no status.

## Exit codes

| Exit | Meaning |
| ---: | --- |
| 0 | Turn completed. Verify the work separately. |
| 1 | Configuration, runtime, model or unsupported request error |
| 2 | Argument parsing error |
| 3 | A requested approval was denied, even if the turn failed afterwards. The terminal interface goes on instead. |
| 130 | Cancelled, including by SIGTERM or SIGHUP and after a denial |
