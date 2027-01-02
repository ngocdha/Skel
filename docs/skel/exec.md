# Scripts and the plain prompt

Part of [Skel Documentation](README.md) · Next: [Context and Checkpoints](context.md)

Use `skel exec` (or piped stdin) to run Skel non-interactively in scripts and CI, `--read-only` to guarantee no files or external state change, hard ceilings (`--max-requests`, `--max-tokens`, `--max-spend`) to cap unattended runs, or `--plain` for screen readers and minimal terminals.

## Unattended runs

`skel exec`, `--json` and piped input each run a single turn without asking you anything. A request that needs
your approval counts as denied. The model knows that nobody can approve anything, and no tool tells it how to
ask. The only calls to an MCP server that run are those you [allowed in advance](mcp.md#each-call-asks-you). If
the model's server is busy, the run [keeps asking for about two minutes](routes.md#when-a-server-is-busy).

```sh
skel exec "Why does the build fail?"            # the answer on stdout
skel exec --json "Why does the build fail?"     # JSON lines on stdout
skel exec --max-requests 40 --worktree fix-build --json "Fix the build"
```

| | stdout | stderr |
| --- | --- | --- |
| Without `--json` | Only the answer | The session's ID, each command, patch and tool call as it happens, failures, retries, warnings |
| With `--json` | One JSON object per line | Warnings and errors |

Without `--json`, control and invisible characters in the answer are written as `\u{...}`. With it the text is
exact. Before 28 December 2026 `exec` and piped input wrote JSON lines by default, so an older script that
reads them now needs `--json`.

With `--ephemeral`, `exec` doesn't save the session. You can't resume it, it gets no MCP servers, and it lacks
the [protection against running a command twice](sessions.md#after-an-interrupted-command).

### JSON records

Every line has `version` 1, a `type` and a `data` object.

| `type` | `data` |
| --- | --- |
| `thread.started` | `thread_id`, the session's ID, and `profile`. `sandbox` is `ok`, or `unavailable` if this machine can't make the sandbox, in which case every command will fail. It is absent when commands run on another machine. `read_only`, `limits`, `temperature` and `server` (a model server on your network) appear where they apply |
| `turn.started` | `turn_id` |
| `command.started`, `command.finished` | `call_id`, then the `command`, or its `status` and `exit_code` |
| `patch.finished` | `call_id`, `status` and `files` |
| `tool.started`, `tool.finished` | A call to an [MCP server](mcp.md): `server`, `tool` and `arguments`, then a `status` of `completed` or `failed` |
| `approval.denied` | `kind` and `call_id` |
| `request.retrying` | A request failed and will be sent again after `wait_ms` milliseconds, as retry `attempt` of at most `limit` |
| `request.finished` | `tokens`, what one answered request used, as in the [counters](#counters), or null if the server didn't say |
| `message` | `text`, the model's final answer |
| `turn.completed`, `turn.failed`, `turn.denied`, `turn.cancelled`, `turn.limited` | The last record. It holds the [counters](#counters) and, if a limit or a price is set, `used` |

If a request to the model ended the turn, `turn.failed` also has a `cause`: `no_answer`, `key`, `model`,
`spent`, `busy`, `broke`, `full` or `other`. Where the server said when to try again, `retry_at` is that time
in Unix seconds. An unattended turn that ends without an answer fails.

A run that is [refused before it starts](#exit-codes) writes no records. Its stdout stays empty and stderr
says why.

## Exit codes

| Exit | Meaning | Last record |
| ---: | --- | --- |
| 0 | The turn completed. Check the work separately | `turn.completed` |
| 1 | The run started and then failed: the model's server, a request or Skel itself | `turn.failed` |
| 2 | The run didn't start, and nothing was sent to a model. The arguments, the settings or a policy refused it, or the session can't be resumed right now | none |
| 3 | An approval or an answer was needed and nobody could give it, even if the turn failed later. Don't retry it unchanged | `turn.denied`, or `turn.failed` with `denied` set |
| 4 | A [limit](#limits) on requests, tokens or spending stopped the run | `turn.limited` |
| 130 | Cancelled, including by SIGTERM or SIGHUP, and after a denial | `turn.cancelled` |

A run that was denied something still prints the model's answer, so check the exit code and not just the
output. The terminal interface doesn't use these codes: it exits with 0 when you leave.

`skel stop`, `skel sessions`, `skel init`, `skel doctor`, `skel extensions`, `skel exec-server`, and
`skel login`/`logout` exit with 2 for arguments they can't take, and with 1 when they couldn't do what you
asked (`skel extensions approve` also exits with 3 if you decline or run without a terminal). Until 28 December
2026 a refused run exited with 1.

## Read-only

`--read-only` keeps a run from changing anything, whatever its profile allows. Use it when you only want the
model to look: small models sometimes edit files anyway.

- Commands have nowhere to write and no network, as with `sandbox_mode = "read-only"`.
- Skel asks for no approvals. A command that the sandbox blocks fails, and a request to leave the sandbox is
  refused. Rules in the Skel home and earlier approvals don't let a command out either.
- The model can't use `apply_patch`, the tools of MCP servers or anything that asks for more permissions. A
  session that starts read-only doesn't offer them.

The option applies to this run only. The saved session keeps what the profile allows, so you can resume it
with or without `--read-only`. It needs a sandbox that Skel makes itself: if `thread.started` says
`sandbox: unavailable`, every command fails, and a profile that leaves the sandbox to another program is
refused.

In the terminal interface, Shift+Tab or `/read-only` turns it on and off between turns. It applies to commands
that start from the next turn on. Skel still asks about a [skill](skills.md) that waits for your approval, and
about a [command that was cut off](sessions.md#after-an-interrupted-command).

A command that is already running in the background keeps the access it was started with. If that is more than
read-only allows, Skel turns read-only on, names the command and asks whether to stop it:

- **Yes** stops it, as Ctrl+X in `/ps` does. Your next message waits until it has ended. Outside the Linux
  sandbox, a process that left the command's group [keeps running](#background-servers) all the same.
- **No** or Esc leaves it running, as may suit your development server. It can then still change files or use
  the network, and the model can act through it, for example by writing to a pipe that it reads. If nothing may
  change, stop it. If you leave a [detachable session](sessions.md#leave-a-session-running) without an answer,
  that is a no.

No message reaches the model before you answer. While read-only is on, the model can't type into a terminal
that was opened with more access. It can wait for the command, read its output and stop it.

Skel doesn't know of a process that [left its command's group](#background-servers), so it can't name that one.
The [desktop window](desktop.md) asks in the same way.

A session that you switch keeps offering the same tools, because its server would otherwise read the whole
conversation again. Skel refuses each call of a tool that read-only rules out, and tells the model once when
you turn it on or off.

<a id="ceilings"></a>

## Limits

An unattended run can keep sending requests for as long as the server accepts them. Three options stop it.
Each has a setting of the same name under `[skel]`, in a profile or your own `config.toml`:

| Option | Setting | Stops once |
| --- | --- | --- |
| `--max-requests COUNT` | `max_requests` | this run has sent COUNT requests to the model, including failed ones |
| `--max-tokens TOKENS` | `max_tokens` | the session has used TOKENS tokens, input and output together |
| `--max-spend USD` | `max_spend` | the session has spent USD dollars |

An option overrides the setting. Skel checks before each request. The request that crosses a limit on tokens
or money still completes, because its cost is only known afterwards. An unattended run then ends with
`turn.limited` and exit code 4. Its `limit` is `requests`, `tokens` or `spend`, and `used` says what was used:
`requests`, `tokens` and, with a price, `spend_usd`.

Requests count per run. Tokens and money count for the whole session, including earlier runs and answers that
were cut off, so a resumed session that is over one of those limits sends nothing. The limits also apply in
the terminal interface, in [background sessions](sessions.md#leave-a-session-running) and over SSH.

**Skel knows no prices.** It refuses a spending limit unless your settings say what the model costs, in US
dollars per million tokens:

```toml
[skel.price]
input = 0.00
cached_input = 0.00   # optional: without it, cached input is priced as input
output = 0.00         # reasoning tokens count as output
```

Copy the figures from your provider's price list. The limit follows Skel's own count at these prices, not the
provider's bill. A wrong or outdated price makes the limit wrong, and a request that failed before the server
reported its usage isn't counted. Claude and OpenAI's newer models charge 1.25 times the input price for tokens
that they write to their cache. Skel counts these at that price if the server reports them. `--max-requests`
needs no price, and it also stops a loop of failing requests.

## Background servers

A command can start a server with `&`, and the server keeps running after the command and the turn have ended,
unless you turn off [`skel_tools`](tools.md) or use `--codex-defaults`. The model gets the command's exit code
and a session ID, reads the server's output with `wait_command` and stops it with `stop`. In the terminal
interface, `/ps` lists it with the other background commands.

Skel stops these servers when it exits, on SIGTERM and on SIGHUP. In `exec` and at the plain prompt, Ctrl+C
stops them too. In the terminal interface, Ctrl+C and Esc stop only the turn and the command it is waiting
for. Skel keeps at most 64 commands and stops an older one to make space for the next.

- With the network restricted, the sandbox refuses `bind`, so a server can only open a port under a profile
  that allows network access. With [`sites`](sandbox.md#sites) or `commands_may_use`, later commands can't
  reach the server, and on macOS `sites` refuses local ports altogether.
- Skel stops a command's whole process group: SIGTERM first, then SIGKILL after two seconds. On macOS, and for
  commands without a sandbox, a process that left the group with `setsid` or a double fork keeps running,
  still inside its sandbox if it had one. The Linux sandbox ends as a whole, so nothing escapes there.
- If Skel is killed or crashes, its commands are stopped too. On Linux the kernel does this. On macOS a small
  shell waits beside each command that has no terminal, which you see in `ps` as `/bin/sh -c read -r over …`.

To check a run's results after Skel exits, use `--background detached` (the default is `--background session`,
which stops background servers when Skel exits). `--background detached` works only in unattended runs. Some
things are stopped all the same:

- commands that are still running, and servers stopped with `wait_command`
- every server in the Linux sandbox, because the sandbox ends with Skel
- servers started by a command with `tty`, which lose their terminal
- everything, if you press Ctrl+C

A turn that fails or reaches a limit, SIGTERM and SIGHUP leave the servers running. A small process reads and
discards their output, and exits once they close it. Stop the servers yourself when you are done.

## Denied approvals

A denied approval writes `approval.denied` at once. If the turn later fails, is cancelled or reaches a limit,
the last record keeps its own type and has `denied` set to true. Don't retry such a turn automatically.

A command that the sandbox blocks isn't a denial. It ends with `command.finished` and the status `failed`, and
doesn't set `denied`. A project marked untrusted, if the profile sets no `approval_policy`, or a granular
policy that allows sandbox approvals, is different: there Skel asks a second time before it runs the blocked
command without the sandbox, even if you approved the first run. Saying no to that, or running unattended,
counts as a denial.

## Counters

The last record also has `data.counters`, for that turn alone. They hold counts, tool names, error codes and
argument names, and never messages, paths, commands or file contents.

- `tool_calls`: calls per tool, as `exec_command`, `write_stdin`, `wait_command`, `read`, `apply_patch`,
  `checkpoint` and `other`. A patch typed as a shell command counts as `exec_command`. A `checkpoint` call
  counts whether or not it was accepted. `read_skill` appears only if the model called it.
- `reads`: `read_tool` counts `read` calls, and `shell` counts files read by shell commands, as far as Codex's
  parser recognizes them. `reads_after_patch` counts the first read of a file after a patch changed it.
- `model_requests` and `tokens` (`input`, `cached_input`, `output`, `reasoning`, `total`): the responses in
  this turn and the usage they reported, including compaction requests. An answer that was empty or broke off
  counts too if it reported its usage.
- `reconnects`: requests sent again after the stream broke or the server failed.
- `prompt_tokens_upper_bound`: the input tokens of the turn's first request that wasn't a compaction, or null
  if it reported no usage. It limits the size of the prompt and tools from above, because it also includes the
  history and your message.
- `compactions`: how often Skel compacted the context by itself during the turn. Checkpoints that the model
  wrote are in `checkpoints_installed`.
- `fallback`: which step of each [compaction](context.md#when-the-context-fills) produced the result:
  `summary` or `masked`, and `cut` if the newest results were also cut. One that only cut counts as `cut`
  alone. One that failed ends the turn and shows as the `context_window_exceeded` stop reason. OpenAI's own
  remote compaction counts only under `compactions`.
- `checkpoints_installed`: contexts replaced through the model's own
  [`checkpoint`](context.md#model-chosen-checkpoints) calls.
- `cut_outputs`: tool results that the model sees shortened, by the tool itself or by the model's output
  limit. Text that only quotes a cut marker doesn't count.
- `failed_patches`: patches refused for their `grammar`, because their `context` lines didn't match, while
  being applied (`apply`), or for `other` reasons. A shell patch whose heredoc quoting breaks runs as an
  ordinary command and isn't counted.
- `patches_with_line_numbers`: patches with a line that starts with digits and a tab, or digits and `: `,
  which is how `read` and patch results number lines. The model should leave those numbers out. A file whose
  content really starts that way, such as a TSV, counts too.
- `rejected_arguments`: the `count` of argument names that a tool doesn't have, their `names` if they look
  like identifiers, and `parse_errors`, for arguments that were missing, malformed or of the wrong type.
- `stop_reason`: `completed`, `failed`, `denied`, `cancelled`, `limited` or `empty_answer`. A known cause is
  added, as in `failed:context_window_exceeded` or `cancelled:interrupted`, and an HTTP status too, as in
  `failed:http_connection_failed:402`. An unreachable server has no status.

## The plain prompt

`skel --plain` reads one line per turn and prints one line after another, without redrawing anything. That
suits screen readers and very simple terminals. Skel also uses it by itself when `TERM` is unset or `dumb`, or
when its output isn't a terminal. Piped input starts an [unattended run](#unattended-runs) instead.

An empty line or end of input ends the session, except at the first prompt, where it is an error. A failed
request prints its error, and you can type the next line.

Each command is printed as it starts. If one fails, you see its exit code and the last line of its output. If
the sandbox stops a command at once, you see `Command denied by sandbox` in place of that line, and anything
in the command that looks like a secret is replaced, because both could contain one. The model still gets the
output. Answers, warnings and approval requests show control and invisible characters, such as bidi overrides
and zero-width spaces, as `\u{...}`.

An approval covers one command or patch, or the requested permissions for one turn. Only `y` or `yes`
approves. What you typed before the request appeared is discarded, so it can't answer something you haven't
seen. If you decline, the turn runs to its end and the session then ends with exit code 3. Continue it with
`skel resume`.

Ctrl+C stops the turn and its background commands. Skel then takes up to three seconds to collect the last
events, about two of which can go into saving finished tool calls, so that the session can be resumed even on
a slow disk. Shutting down can take another ten. SIGTERM and SIGHUP do the same. A signal that arrives while
the session starts takes effect once it has started, before any turn.
