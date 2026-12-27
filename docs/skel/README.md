# Skel development

The `skel` binary runs independently of stock Codex, our comparison control. Nothing installs over `codex` or migrates its sessions. The first
[phase 0 and 1 fixtures](../../skel-history.md#phase-0-freeze-the-control)
use a scripted Responses server. The [live Nanbeige comparison](baseline/nanbeige.md)
records the same repair and restart checks on Unsloth Studio.

## Run the host

From the repository root, run the following commands. The subshell enters
`codex-rs` so rustup selects the pinned Rust 1.101.0 toolchain.

```sh
(cd codex-rs && cargo build --locked -p skel)
(cd codex-rs && cargo test --locked -p skel)
agent=codex-rs/target/debug/skel
```

[Build, test, package and install](release.md) covers the prerequisites,
the release build, the schemas, packaging and installing.

The frozen Phase 1 binaries remain at `.local-control/bin/local-agent`
and `.local-control/bin/codex`. Use the new Skel binary for current checks.
The [control record](baseline/README.md) describes the isolated build when
Cargo cannot fetch V8.

Skel leaves earlier homes and sessions in place. To reuse an existing preview
home, explicitly set `export SKEL_HOME="$HOME/.local-agent"` or use the absolute
path previously assigned to `LOCAL_AGENT_HOME`. Skel ignores that old variable.

The host uses `~/.skel` by default. Set `SKEL_HOME` to another
absolute directory to isolate experiments. It overrides inherited
`CODEX_HOME` and `CODEX_SQLITE_HOME` for the process. Keep profiles and
credentials outside the project. When a sandboxed profile could write
the home, for example when Skel runs from `~` or the home sits under `/tmp`,
Skel keeps the home read-only to commands, as Codex does for `.codex`. A
profile that lists the home or a folder in it as writable is refused, and so
is a sandboxed run that starts in one. Threads saved
before this change in such a setup no longer match their recorded route.

The home has one database, `state_5.sqlite`, the index of the sessions saved under `sessions`.
Databases that an older Skel left there, named `logs_2`, `goals_1`, `memories_1` and `queue_1`, are
no longer used, and Skel leaves them in place.

**Keys, logins and other sessions stay with Skel.** What a command prints goes
to the model in use and into the saved session. So a command in the sandbox
and the model's `read` and `apply_patch` cannot read these in the home, by any
name of it:

- the key file `.env` and its copies such as `.env.old`, the logins `auth.json`,
  `chatgpt-auth`, `secrets` and `.credentials.json`, and `environments.toml`
- what sessions said: `sessions`, `archived_sessions`, `session_index.jsonl`,
  `prompts.jsonl`, `history.jsonl`, `detached`, `log`, `memories` and the
  `*.sqlite*` databases

Claude Code's login in `~/.claude/.credentials.json` and `~/.claude.json` is
kept the same way. Skel itself reads all of them as before, and commands still
read the settings, `skel-output`, `shell_snapshots` and `tmp`. An `AGENTS.md`
that is a link to one of these files is skipped with a warning. The limits:

- A profile that gives commands the whole disk, such as `danger-full-access`,
  still gives the whole disk. A command you approve to run outside the sandbox
  has your own rights.
- Only the file is kept. The variables in `.env` are passed on to commands,
  except the key names Skel knows and every key that a profile in the home names.
- On Linux a single file is hidden from the commands that start while it is
  there. One already running can read a file that was made or replaced since,
  such as an `.env` you just saved or a Claude Code login that was renewed.
  Folders such as `chatgpt-auth` stay hidden from it.
- With [another machine for commands](#run-commands-on-another-machine), the
  Skel there keeps its own home this way. This machine's files are not there.

To use a running local Responses server
with direct tool calls, put its provider in `$SKEL_HOME/config.toml`.

```toml
[model_providers.device_responses]
name = "Local Responses"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "responses"
```

Select the actual loaded model in `device-responses.config.toml` in that
directory. The host does not start the server or download models.

```toml
model = "replace-with-loaded-model"
model_provider = "device_responses"
sandbox_mode = "read-only"
approval_policy = "on-request"
```

```sh
"$agent" --profile device-responses
"$agent" exec --profile device-responses --json "Explain the failing test"
printf '%s\n' "Explain the failing test" | "$agent" exec --profile device-responses --ephemeral
"$agent" resume --profile device-responses THREAD_ID
```

`--profile` is needed only where there is a choice. Without it Skel takes,
in this order, the profile of the session that `resume` goes on with, then
`default_profile`, then the only profile in the home. It prints which one it
took and why. With several profiles and no default it stops and lists them.

```toml
[skel]
default_profile = "device-responses"
```

The default counts only in `$SKEL_HOME/config.toml`, never in a profile's or a
project's file. Every Claude and ChatGPT profile, whatever its name, still needs
its `--verified-…` option on every run, however the profile was chosen.
[Over SSH](#work-on-another-machine) the other machine chooses by the same
rules. The desktop window always names the profile shown in its form.

In a terminal this opens the [terminal interface](#use-the-terminal-interface).
`--plain` selects the line prompt instead, which the rest of this section
describes.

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
- `fallback`: which step of each [fallback pass](#when-the-context-fills)
  built the installed view, as `summary` or `masked`, and `cut` for a pass
  that also cut the newest results. A pass that found nothing to mask and
  only cut counts under `cut` alone. A pass that ends the turn installs
  nothing and shows as the `context_window_exceeded` stop reason. The
  fallback's steps exist only on the stateless routes, so a compaction
  anywhere else, native remote compaction included, counts under
  `compactions` only.
- `checkpoints_installed`: views installed from the model's own
  [`checkpoint`](#model-chosen-checkpoints) calls.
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

| Exit | Meaning |
| ---: | --- |
| 0 | Turn completed. Verify the work separately. |
| 1 | Configuration, runtime, model or unsupported request error |
| 2 | Argument parsing error |
| 3 | A requested approval was denied, even if the turn failed afterwards. The terminal interface goes on instead. |
| 130 | Cancelled, including by SIGTERM or SIGHUP and after a denial |

## Use the terminal interface

In a terminal, `skel --profile NAME` and `skel resume` open an interface with
a composer at the bottom. Finished work is printed into the terminal's own
scrollback, so scrolling, selecting and copying work as usual. Only the area
around the composer is redrawn. The rules it is drawn by are in the
[design note](terminal-interface-design.md).

| Key | What it does |
| --- | --- |
| Enter | Send. While Skel works, tell it now: it stops thinking to read the message, or reads it after the command it waits for. An answer that is being written is finished first, so nothing you read is lost. Until then Up, with nothing typed, takes the message back. |
| Tab | While Skel works, keep the message until it is done. With nothing typed, Up takes the last one back. |
| Ctrl+J, Alt+Enter, Shift+Enter | Start a new line. Ctrl+J works everywhere. Some terminals send Shift+Enter as Enter, which sends the message, so Skel names it only where the terminal confirms that it can tell the two apart. On a Mac, Alt+Enter may need Option set as Meta in the terminal. |
| Up, Down | Move between the rows of the message, then through [earlier ones](#earlier-messages), those of other sessions in this folder too. Ctrl+R finds the last one with the words typed, and Esc then brings the draft back. |
| Esc | Close a list, drop a command or a search, else stop Skel and the command it waits for. Servers that earlier commands left running stay. |
| Ctrl+O | Open or fold thoughts, long output, long changes and the sources of diagrams of the last turn. When it has none, list the older ones, as `/open` does. While a card is open it opens and folds, and lists nothing. |
| Ctrl+L | Draw the last turn again on an empty screen. |
| Ctrl+G | Write the message in `$VISUAL` or `$EDITOR`. |
| Ctrl+Q | Leave a [session that can detach](#leave-a-session-running), which goes on. |
| Ctrl+C twice, Ctrl+D | Leave. Ctrl+D asks for a second one when something would stop. |
| Ctrl+Z | Suspend Skel, until `fg`. Over SSH, suspend `ssh` itself instead, from an empty prompt: Enter, then `~` and Ctrl+Z. Not while a card is open, which Enter would answer. |

Type `@` to name a project file or folder and `/` for the commands. A few letters are enough where
they begin words: `@apptest` finds `app_tests.rs`. Lines can follow the name, as in `@apptest#20-40`,
and the model reads `app_tests.rs:20-40`. A `?` alone shows the
main keys, and `/help` lists all of them. To send a `?` by itself, press Esc and
then Enter. The composer also takes a shell's
editing keys, such as Ctrl+W, Ctrl+K and Ctrl+Y. An accented letter, an emoji and a flag each
count as one character. Backspace takes a separate accent off its letter first.
After an emoji made of several, such as a family, the cursor can stand too far right in a
terminal that does not say how it draws them (mode 2027).

| Command | What it does |
| --- | --- |
| `/status` | What Skel may do, what it used, what runs and how to come back. |
| `/effort` | How hard the model thinks, from the next message on. `/effort low` chooses without the list. Only on the Responses routes, for a model whose levels are known or whose profile names an effort, and with the [`claude` profile](#use-claude-code), which takes low, medium and high. A resumed session keeps the choice until the profile's own effort is changed. `exec`, `--json` and `--plain` go by the profile. |
| `/ps` | The commands in the background. Enter shows what one printed last, and Ctrl+X stops it. |
| `/open` | What was folded, the newest first. Enter prints it whole. |
| `/copy` | Copy the last answer, as the model wrote it. Over SSH, or where no clipboard tool works (on Linux `wl-copy`, `xclip` or `xsel`), your terminal is asked to take it, which some refuse, so paste to check. A terminal is sent at most 100,000 bytes. |
| `/copy FILE` | Write the last answer to a new file. A name that is no whole path starts at the folder you ran `skel` in, and `~/` is your home. A file that is there is never replaced, and the command stays to be given another name. No model can ask for this. |
| `/compact` | Make room: a summary replaces the older conversation. Ctrl+O shows it. What you send meanwhile waits until it is done. |
| `/new` | Leave this session and begin an empty one here, with the same profile and folder. Not in a session that can detach, over SSH, or with a ChatGPT or Claude profile. |
| `/detach` | Leave a session that can detach, which goes on. |
| `/help`, `/quit` | All keys and commands; leave. |

- **Answers.** Text and thoughts appear as the model writes them, and the rule over
  the composer says whether it thinks, writes or writes a change. This is a preview:
  Skel still processes a response only once all of it has arrived, so no command
  runs and nothing is saved before that. An answer that you cut off, with Esc or a
  message, stays on the screen and says that Skel will not remember it. One whose
  connection broke is written again from its start. When nothing came for 15 seconds,
  the rule says so. Command output is shown as it comes. A command that went well keeps the last rows of
  its output, and one that failed more.
- **Thoughts.** While the model thinks, its latest rows show, up to six in a high
  window. Then the thought folds to its first line, which names Ctrl+O where there is
  more. That opens all that the provider sent of it. Some send only a summary, and
  models leave things out, so it is no full account of why an answer came out as it did.
- **Formulas and diagrams.** TeX between `$…$`, `\(…\)`, `$$…$$` or `\[…\]`, and a `math` block, is drawn
  in Unicode. So are Mermaid flowcharts and sequence diagrams, once they are whole. Ctrl+O shows a diagram's
  source under it, and `/copy` takes the answer as the model wrote it. What Skel cannot draw, or has no
  room for, stays as it was written.
- **Links.** A click opens a web address in an answer, also one that is broken over two
  rows, in terminals known to support that: Alacritty, foot, Ghostty, iTerm2, kitty,
  VS Code, WezTerm, Windows Terminal and those built on VTE, such as GNOME's. Most ask
  for Ctrl or Cmd with the click. Not in tmux, Zellij or GNU Screen, and never for a
  file: the click would open it with whatever its kind is opened with. The address
  always stands beside its words.
- **Approvals.** A card shows the whole request and takes yes, no, or no with
  a reason, which the model receives. It ignores keys until the keyboard has
  been quiet for half a second. Words typed while it is open go to your draft, which
  shows under the choices, and answer nothing. With a draft waiting, press an arrow key
  first, then answer. A card for a command that leaves the sandbox, or runs in a wider
  one, says so in red and marks "No", so Enter out of habit refuses: press 1, or an
  arrow and Enter, to allow it. So does a card that asks for more permissions, for a
  command or for the turn. Ctrl+O, Ctrl+L and Ctrl+Z work while a card is open. The
  card says when a command would run outside the sandbox, or in a wider one where
  your profile denies reads, and which command wants
  the network or gets input. A request too long for the card is printed whole above
  it, and the card says where it was cut. The reason, which the model writes, gives way before what else it allows. After a denial Skel goes on, and the
  session does not exit with code 3.
- **A yes that lasts.** The fourth choice holds until the session ends: for the
  same command in the same folder, which the card names when it is not the session's,
  for any change to the same files, or for one address and port. A yes to a file that
  moves holds for both places. It is there only where Core keeps the answer, so not for
  input to a running command, permissions for a turn, or a change that comes
  with a reason. A resumed session asks again. An allowed command that runs a
  script also runs what the script says later. `/status` lists what was allowed.
- **What Skel may do** stands on the row under the composer, in plain words.
  `/status` has the profile's own words beside them. What takes a guard away,
  such as network access, stands out.
- **Failures** say what to do next where Skel can tell, over the server's own
  words. Your message is kept, so after a server that was busy or did not answer
  "go on" is enough. A failure that Skel has no advice for says so too. A new key needs a resume, and another model or a full context
  a new session. Repeat a failed `/compact` with `/compact`.
- **Context.** The footer's number counts against the limit at which Skel compacts, as
  the model's own meter does. From half full a meter is drawn beside it, and its tick is the 85% reading from which
  the model is asked for a [checkpoint](#model-chosen-checkpoints).
- **Git state.** When the checkout's own configuration names a filter program,
  the footer shows the branch without counts, because counting would run it.
- **Changes.** Added and removed lines have a background of their own, and what
  changed within a line is marked. That needs 24-bit colour and a background
  that Skel knows. Elsewhere the lines are coloured. Each has its sign anyway.
- **Colours.** They follow `COLORTERM`, `TERM` and `NO_COLOR`, and there are
  shades for a dark and for a light background. Skel asks the terminal which it
  has, and draws the band behind your words a step from that colour. If the answer
  is missing or wrong, set it in the Skel home, in
  `config.toml` or a profile:

  ```toml
  [skel]
  theme = "light"
  ```

  `auto` is the default. `dark` and `light` are Skel's colours for that
  background. `terminal` uses the sixteen colours of your terminal's own theme
  and no backgrounds. A Skel from before this setting refuses a home that has
  it.
- **Motion.** Set `animations = false` under `[tui]` in `config.toml` to stop
  all of it.
- **Window title.** It says what the session is at, then its folder:
  `○ working`, `▲ needs you`, `✓ done` or `✗ failed`. A key press turns the
  last two back to `╱ skel`. GNU Screen gets plain ASCII.
- **Plain prompt.** `--plain` keeps the line prompt: one line after another,
  with no rules, no motion and nothing redrawn, which also suits a screen
  reader. Skel uses it by itself when `TERM` is unset or `dumb`, or a standard
  stream is not a terminal. `skel exec`, `--json` and piped input are unchanged.

### Earlier messages

The up arrow and Ctrl+R also find what you said in this folder in other sessions, up to 200 messages. They
are in `SKEL_HOME/prompts.jsonl`, which only you can read. The file loses its older half at 1 MB.
Messages over 16 KB are not kept there. To keep none, put this in the Skel home's `config.toml`, and
delete the file:

```toml
[history]
persistence = "none"
```

`max_bytes` there sets another size. Your messages are in the session logs either way. `exec`, `--json`
and `--plain` add nothing.

### Get called back

Skel alerts you when an approval waits for a second, and when a turn finishes
or fails, but only while its window is out of focus. A turn that you stopped,
or that a kept message follows at once, is no reason to call. Notifications
name the folder and never a command or an answer.

- **How.** Ghostty, iTerm2, kitty, WezTerm and Warp get a desktop
  notification. Other terminals, tmux, Zellij and GNU Screen get the bell.
- **Settings.** Skel reads the stock ones under `[tui]`:

  | Setting | Values |
  | --- | --- |
  | `notifications` | `true` (default), `false`, or a list of `"approval-requested"` and `"agent-turn-complete"` |
  | `notification_method` | `"auto"` (default), `"osc9"`, `"osc777"` or `"bel"` |
  | `notification_condition` | `"unfocused"` (default) or `"always"` |

- **While your editor is open** with Ctrl+G, only the command below calls you.
- **When focus is unknown** Skel stays silent. Some terminals report the focus
  only when it changes, so leave the window once and come back. tmux reports it
  only with `set -g focus-events on`, set before you attach. Without that, use
  `notification_condition = "always"`. A notification method that you choose
  yourself needs `set -g allow-passthrough on` in tmux.
- **A command of yours** can play a sound or message a phone. Name it in the
  Skel home, in `config.toml` or a profile:

  ```toml
  [skel]
  alert_command = ["sh", "-c", "notify-send Skel \"$SKEL_ALERT in $SKEL_ALERT_FOLDER\""]
  ```

  `SKEL_ALERT` is `needs-approval`, `finished` or `failed`. The command runs in
  the Skel home, has ten seconds, and gets no inference credentials. Other
  variables, such as `GITHUB_TOKEN`, stay. It ends when you leave Skel. With
  `notifications = false` it still runs, and with `notifications = []` nothing
  does.

`[skel]` counts only in your own files. In a trusted project's
`.codex/config.toml` it is ignored with a warning, and in `/etc/codex` without
one. A trusted project can change the `[tui]` settings, so it can change when
your command runs, but not which one. Alerts are for the terminal interface:
`exec`, `--json` and `--plain` send none. A Skel from before this setting
refuses a home that has `[skel]` in it.

### Work in a worktree

```sh
skel --profile NAME --worktree BRANCH
```

This starts the session in the Git worktree that has `BRANCH` checked out, in
the same subfolder you are in. If there is none, Skel makes one under
`~/.skel-worktrees`, or beside `SKEL_HOME` if you moved that. A branch that
does not exist is made too: from the one remote that has it, else from the
current commit. Skel never deletes a worktree or a branch.

- **Programs.** The repository's hooks do not run. If its own configuration
  names a filter program that a checkout would run, as `git lfs install
  --local` does, Skel stops and prints the `git worktree add` command for you.
  Filters from your own Git configuration run as usual.
- **Not supported.** Submodules, repositories kept apart from their files, and
  files that a partial clone has yet to fetch. Git 2.36 or later is needed.
- **Commits** ask for approval, as they do in the main checkout, because the
  sandbox keeps Git's own folder read-only.
- **The main checkout's `.git`** is read-only too, also when that checkout is
  under `/tmp` or another folder that commands may write. This holds for every
  linked worktree and in folders below the top of a checkout. To let commands
  write it, name that `.git` itself in `writable_roots`.

### Leave a session running

```sh
skel --profile NAME --detachable
```

A session started this way goes on when its window closes, when the SSH
connection drops or when you press Ctrl+Q. Other sessions still stop with their
terminal.

| Command | What it does |
| --- | --- |
| `skel resume --profile NAME [ID]` | Come back. The last messages, the last turn, a draft and any approval are there. Without an ID it is the latest session of the folder. |
| `skel resume --profile NAME --take-over [ID]` | Move the session here from another terminal. One terminal has it at a time. |
| `skel stop [ID]` | End it as Ctrl-C would. Without an ID it is the one session of this folder. `--cd DIR` names another folder. |

- **Approvals wait.** Nothing answers one but a key in the terminal that shows
  it. Your alert command still calls you.
- **It ends by itself** once its turn is done, no message or draft waits and
  every command it left running has ended. Then `skel resume` goes on from what
  was saved. After a failed turn it waits, because only the screen shows why.
- **A server that a command started keeps the session**, since ending it would
  stop the server too. Use `skel stop`.
- **The environment stays** as it was at the start. After a new SSH login a
  forwarded agent has another socket, so `git push` over it can fail.
- **Updates.** A session goes on with the Skel it was started with. A newer one
  that cannot show it says so and leaves it running. `/copy FILE` needs both to
  know it, and is refused where one does not.
- **Logout.** A system with `KillUserProcesses=yes` in `logind.conf` ends the
  session with your login. Start it with `systemd-run --user --scope` there.

Each session has one process, `skel --host`, and nothing else runs in the
background. It is reached by a socket in `/tmp/codex-daemon-UID`, which only
your user can open and which every sandbox hides from the commands it runs.
What such a process says on its error output goes to
`SKEL_HOME/detached/ID.log`, which is removed when the session ends in order.

The socket is no wall against commands that run without a sandbox, such as
those you approved or an allow rule matched: they have your own rights. On
macOS with network access on, the same goes for sandboxed ones, which can reach
[other local services](#local-services).

### Work on another machine

Skel, its profiles, keys and sessions are on the other machine. This one only
runs your own `ssh`.

```sh
skel --ssh HOST --profile NAME --cd project
```

`HOST` is what you would give `ssh`, and `--cd` is a folder there, taken from
your home. The session [can detach](#leave-a-session-running). When the
connection is lost, Skel connects again after half a second, then waits longer
each time, up to two minutes. Enter tries at once and Ctrl+C stops trying; the
session goes on there either way. It is always the same session, no command
runs twice and no prompt is sent twice.

- **Come back later** with `skel --ssh HOST --profile NAME resume [ID]`. With
  an ID the folder is known. Without one, name it with `--cd`.
- **Without `--profile`** the Skel on `HOST` takes one as it would for someone
  at that machine, and shows which. An older Skel there asks for the option
  and lists its profiles.
- **What is not tried again:** a login that fails before the session was first
  reached, a missing Skel there, and any end of the session itself.
- **Logins, host keys and connection settings** are `ssh`'s. Skel adds only what
  you did not set: a keepalive that notices a dead network in little over a minute, a
  20-second limit to connect, and a command that says the login is done. If you
  share connections (`ControlPath`) without a `ServerAliveInterval`, Skel logs
  in on its own, since a shared one would not notice a dead network.
- **Keys.** A command over SSH does not read your interactive shell's files, so
  `export DEEPSEEK_API_KEY=…` in `.bashrc` may not count. Put the
  variable in `SKEL_HOME/.env` there. Sandboxed commands
  [cannot read that file](#run-the-host).
- **Finding Skel.** It is looked for in `PATH`, `~/.local/bin`, `~/.cargo/bin`,
  `/opt/homebrew/bin` and `/usr/local/bin`. Skel is never installed or updated
  there, and nothing is copied.
- **Attestations** such as `--verified-chatgpt-account` are for the account on
  the other machine. They are sent again with each connection.
- **`/copy FILE`** writes on the other machine, from your home there, and says
  so. `scp HOST:FILE .` brings it here. `/copy` alone asks your own terminal.
- **To end a session there** use `skel --ssh HOST stop [ID]`. `exec`, `--json`
  and `--plain` are not for `--ssh`. Use `ssh HOST skel …`.

The plain form works too: `ssh -t HOST skel --profile NAME --detachable`. After
a drop, run it again with `resume`. SSH passes on `TERM` but not the other
variables that name the terminal, so only Ghostty, kitty and a WezTerm that
sets its own `TERM` get notifications. The others get the bell.

### How the interface is built

The interface is the [`skel-tui`](../../codex-rs/skel-tui/src/lib.rs) crate.
It knows the engine only through the events and requests in that file.
Its state and its drawing stay with the session, and
[`relay.rs`](../../codex-rs/skel-tui/src/relay.rs) is all that runs at the
terminal: it writes what it is sent and passes on keys. In an ordinary session
the two are threads of one process. In one that can detach a socket is between
them ([`detach.rs`](../../codex-rs/skel/src/detach.rs)).
[`skel/src/tui/bridge.rs`](../../codex-rs/skel/src/tui/bridge.rs) translates
between them and Core, and [`skel/src/tui.rs`](../../codex-rs/skel/src/tui.rs)
carries out what it says. What is shown of a response before Core has it comes from
[`preview.rs`](../../codex-rs/skel/src/preview.rs), which looks at the provider's
events on their way to Core and changes none. A
[model](../../codex-rs/skel/src/tui/model.rs) checks both in every order in which
messages, stops, compactions, commands and their approvals can meet, also while
the terminal goes and comes. It leaves out reads, patches, permissions, `/effort`,
a stop from `/ps`, a yes that lasts and what a command leaves behind with `&`. After a change
to either, or to how Core runs turns, stops, approvals or commands, run it from `codex-rs`:

```sh
cargo test --offline --locked --profile dev-small -p skel tui::model
```

To see a change to how the interface looks or moves without building Skel, run
the [demo](../../codex-rs/skel-tui/examples/demo.rs) from `codex-rs`. It plays a
script in place of the engine: no model is asked, no command is run and no file
is changed. Name a scene (`answer`, `drawings`, `tools`, `approval`, `background`, `compact`
or `error`) on the command line or as a prompt. Any other prompt plays them all.
`DEMO_STILL=1` stops all motion, and `DEMO_THEME` takes a [theme](#use-the-terminal-interface).
What other interfaces do, and what of it fits here, is in the
[research note](terminal-interface-research.md) and the
[comparison with opencode-native](opencode-native-comparison.md). Formulas and diagrams are laid out by the
[`skel-draw`](../../codex-rs/skel-draw/src/lib.rs) crate.

```sh
cargo run --offline --locked --profile dev-small -p skel-tui --example demo -- tools
```

To see its states side by side, draw the [gallery](../../codex-rs/skel-tui/examples/gallery/main.rs)
from the repository root:

```sh
python3 scripts/tui_gallery.py --watch
```

It serves one page on this machine, by default at `http://127.0.0.1:8737/`: the
demo's scenes, and the composer, the lists, `/status`, risky requests, failures
and more, in six themes and five window sizes. Save a source
file of the interface and the page is drawn again, in about two seconds. It
marks the stills that changed, and shows the compiler's message when the build
fails. Without `--watch` the script writes the page to
`codex-rs/target/tui-gallery/index.html` and ends. `just gallery` does the same.

State, keys and drawing are the interface's own, on a clock that the scenes
move, so the same sources always give the same page. The browser draws the text:
fonts, how dim text looks and the terminal's own sixteen colours differ between
terminals, so check a colour in the demo too. Motion shows in the demo only. A
dashed line marks the window's top, above which a terminal has scrolled. Add a
state to `SHOTS` in the gallery, or to the
[scenes](../../codex-rs/skel-tui/examples/scenes/mod.rs) that the demo plays too.

## Local services

Programs on your machine listen on Unix sockets, and some start others for
whoever asks: systemd, D-Bus, Docker, tmux. A sandboxed command cannot use such
sockets, also with `network_access = true`. The internet and local TCP ports are
not affected.

This has a price in profiles with network access. In the sandbox these fail with
"Operation not permitted":

- `gpg-agent` and SSH agents, Docker and, on Linux, your keyring and the clipboard
- a server on a Unix socket that the command starts itself, as Python's
  `multiprocessing.Manager`, a Node pipe server or a private D-Bus do

A command that you approve to run outside the sandbox has all of them. To allow
Unix sockets in the sandbox, add this to your own `config.toml` or to a profile:

```toml
[skel]
allow_unix_sockets = true
```

**A sandboxed command with network access can then leave the sandbox**, so keep
this to code you trust. It is all or nothing. A project's settings cannot turn it
on, and a session saved without it does not resume with it. With the
`network_proxy` feature on, that feature's own socket settings count instead.

On macOS one socket stays open with network access, the system's own for looking
up names. The [comparison](local-services.md) has the measurements and the other
options.

## Project permissions

A trusted project cannot change what commands may do. On every route, Skel
starts with your own permissions and rules, and warns once, when the project's
`.codex` folder does one of the following:

- loosens the sandbox or turns on network access
- changes approvals, the command environment or a feature that affects them
- adds command rules, even ones that forbid commands

The warning names the settings that were not applied and their files. Of several
rules files it names the first and counts the rest. `exec`, `--json` and
`--plain` print it on stderr, with no record in the JSON.

Skel then leaves out all of the project's `.codex` settings but these:
`model_reasoning_effort`, `model_reasoning_summary`, `model_verbosity`,
`personality`, `service_tier`, `instructions`, `developer_instructions`,
`compact_prompt`, `project_doc_max_bytes`, `project_doc_fallback_filenames`,
`tool_output_token_limit`, `[tui]` and the `skel_` features. A stricter setting
beside the others is left out too. The project stays trusted and its `AGENTS.md`
still counts.

A project also names no file for Skel itself to open: its `model_instructions_file`,
`experimental_compact_prompt_file` and `log_dir` never apply, and a warning names them. Skel runs
outside the sandbox, so the first two could send any file you can read to the model's server. Skel
has no agents, so it does not open a project's agent files either. Put project instructions in
`AGENTS.md`. Skel follows one that is a link, even out of the project, to any file that your profile
lets commands read, so look at the links of a project before you trust it. Only the
[keys, logins and sessions](#run-the-host) that Skel keeps from commands are skipped.

A project may tighten the sandbox in ways that are certainly stricter: remove
all write access with `sandbox_mode = "read-only"`, turn network access off, or
add a sandbox to a profile that has none. Other changes do not apply, such as
removing one of several writable folders. Each writable folder protects its own
`.codex`, so removing one inside another can leave that `.codex` writable.

This is a design choice, not a fix for a Codex bug. Codex documents that a
trusted project may choose these settings, and that the `.codex` folder closest
to the working directory wins. The sandbox protects only the top-level
`.codex`, so a command could write one in a subfolder and loosen the next run
there. Skel gives up project-chosen permissions to rule that out.

Before 27 December 2026 Skel refused to start instead. An unattended run that
counted on that stop now goes on with the profile's permissions, so give the
profile the strictest ones that the run needs.

A session begun before the project had such a file resumes as before. One begun
under a project's stricter sandbox does not resume with a looser one.

To use a setting, put it in the Skel home. Skel still refuses to start when a
project's `config.toml` cannot be read, changes the [route](#choose-a-route) or
asks for something that Skel does not support.

## Resume safely

Run `skel resume THREAD_ID` from the original working directory. The session
keeps the profile it began with, so `--profile NAME` is only needed for another
one, or when that profile's file is gone. From another directory Skel stops and
names the folder the session belongs to. Pass it explicitly. Skel prints the
whole command as you leave.

```sh
skel resume --cd /path/to/original/directory THREAD_ID
```

`skel sessions` lists the saved sessions of this folder, the last used first,
each with the command that resumes it, and says which are running or open
elsewhere. It needs no profile. `--all` lists every folder's, `--most N` more than
20, and `--profile NAME` those of one profile. `skel --ssh HOST sessions` lists
those of another machine, with commands for this one. For ChatGPT and
Claude profiles add their `--verified-…` option yourself: Skel does not say in
your name that you checked the account.

`--find TEXT` keeps the sessions in which you or the model said TEXT, as one
phrase in any case, and shows the place under each. It does not look in commands,
their output, or what Skel itself tells the model, such as the folder and
`AGENTS.md`. The other options still apply. Over `--ssh` the Skel on the other
machine must have `--find` too.

Without `THREAD_ID`, Skel resumes the session that last started a turn with this
folder, provider and model. Without `--profile` too, it resumes the session last
used in this folder, with the profile it began with. Unattended runs count too.
If that one fails a check below or is open elsewhere, Skel says which it was and
stops: it never takes an older one instead. This needs the terminal interface,
and a prompt on the command line still needs an ID.

A resumed session shows its last 12 messages. Change the number with
`earlier_messages` under `[skel]` in your own `config.toml`.

`--cd DIR` (or `-C DIR`) also works for new interactive and `exec` sessions.
Skel resolves relative paths and symlinks before loading project settings,
instructions and tool permissions. Resume still requires the same directory
recorded for the thread. Selecting its parent or another checkout fails.

New Skel threads record a versioned route in the rollout's first `session_meta`
record. Skel compares the provider, model, wire API, base URL and credential
source before replay. It also compares project trust, approvals, the command
environment, the features a profile turns on, model tool support, the account and
the [machine that commands run on](#run-commands-on-another-machine). The sandbox
may be the same or stricter. The approval policy may be the same or one that
asks more: `never`, then `on-request`, then `untrusted`, which only a project
marked untrusted has. A granular policy has no place in that order and has to
stay as it was. A message names whatever else changed, with what it was and is
now where the record can show it.
The profile's name and `tool_output_token_limit` may change freely.
So may the version of Claude Code that Skel is pinned to: the history is Skel's own, and
Skel says once, as it resumes, that the session began under another one.
The route record contains no tokens or API keys.

The context window is not compared. A catalog update or a profile change can
make it larger or smaller, and resume uses the current one. If the history no
longer fits, Skel [compacts](#when-the-context-fills) before the first model
step. The `window-shrunk` recovery case covers this. Until 23 December 2026 the
window was part of the digest. Threads from those builds resume if their window
was the current one or 272,000 tokens. Otherwise set `model_context_window` to
the old value.

If the comparison fails, restore the original settings or start a fresh
thread. Changing a provider's URL in place can otherwise send an existing
transcript to another server. The record detects configuration changes.
It cannot authenticate a replacement server listening at the same address.

For an older thread without a route record, Skel stops and displays the
proposed destination. Check that it may receive the entire transcript before
using `skel resume --profile NAME --confirm-legacy-route THREAD_ID`. Here
`--profile` is always needed.
Confirmation applies to that invocation only. It leaves the older metadata
unchanged and cannot override a recorded mismatch or an unknown version.

### After an interrupted command

Persistent Skel threads wait for a complete response and sync the entire
group of direct tool calls to the rollout before dispatch. Each record
identifies the turn, model step, call ID and position within the group.
A SHA-256 digest covers the tool name and arguments. Skel runs the group
in order and syncs each result before it starts the next tool or model
request. Only calls that cannot change anything run side by side, up to eight
at a time: `read`, and commands whose sandbox has nowhere to write and no
network, unless a rule, an approval or `allow_unix_sockets` could let them reach
further. So this happens in read-only sessions alone. Their results are still synced one by
one, in order. A command that returns a running terminal can still continue in
the background. The journal metadata stays local.
Earlier unmarked calls and `--ephemeral` sessions lack this protection.

On resume, Skel checks the original rollout under the writer lock, including
records before the latest compaction. This adds a full scan on restart.
Completed call/result pairs replay through normal history. If a result is
missing, Skel stops before inference, even for a read-only call. The message
names the first calls that have no result and, for a patch, its files. Inspect
the working tree, running processes and any external effects of the command.
Resolve uncertain changes before starting a fresh thread. There is no
in-place reconciliation command yet. A shell command can have effects
outside the checkout, and a recorded result cannot prevent a later model
step from independently requesting the same action.

On Linux `apply_patch` replaces a file as a whole. It writes the new text to a
temporary file beside the file, syncs it, gives it the file's name and syncs the
directory. After a crash or a power loss the file is the old one or
the new one, and a recorded result means that the change is on disk. So are a
deletion and a new directory. A leftover `.skel-*.tmp` beside a file is a write
that did not finish. Delete it.

Some files are still written in place, as before, and then synced. A crash in
the middle of such a write can leave a mix of old and new text:

- a file with more than one name (hard links), so that every name sees the change;
- a file in a directory that Skel may not write, or one that is mounted alone,
  as a single file is in a container;
- a file that you let a patch change outside the sandbox, since a command that
  still runs in the sandbox can have it mounted read-only, and a new file in its
  place would remove that mount;
- a file whose owner, mode, flags or extended attributes a new file cannot be
  given: one that another user owns, one with the setuid or setgid bit, and,
  in the sandbox, one whose group is not your main group;
- a new file on NFS, which cannot rename a file without the risk of replacing one;
- every file on macOS and Windows, where nothing has changed;
- a file on another machine that runs an older `skel exec-server`.

A patch of several files is still not all or nothing: a crash can leave some
files changed and the rest not. A new file takes the name, so a program that
holds the old one open sees the change only when it opens the name again. A
container that mounts that one file keeps the old one until it is mounted again.

A session replaces files without knowing the sandboxes of other sessions. If one
of them has the file mounted read-only or hidden, its running commands lose that
mount, as they do when an editor saves the file this way.

Syncing costs a few milliseconds a file on an NVMe disk, and more while the disk
is busy.

If the calls themselves cannot be saved, as on a full disk, none of them runs.
Each is recorded as not run, and Skel warns once that the session is not being
saved and once when it is again. What is missing is kept in memory until then,
so make room before you quit.

### When a model repeats itself

A model can get stuck and make the same call again and again. Skel counts a
call with the same arguments and the same result, or a round of up to eight of
them, as long as nothing else comes between. The time that a call took does not
make its result another one.

- From the third time on, the result warns the model.
- From the sixth on, the call is not run, and the model is told so. After other
  work it runs again.
- After three steps in a row with nothing but such calls, or four that have one
  with little else between them, the turn ends. Say what the model should do
  instead, or ask it to go on.

A different patch starts the count again. The same patch, applied over and over
with the same results around it, is a loop. `wait_command` and commands that run
`sleep` with a number do not count, and after one of them the count starts again.
So waiting for a server or for CI is no loop, whether the wait is in the command
that asks or in a call of its own. They do count when they failed before they
waited, as with a process that does not exist or with wrong arguments.

The limits are [Plank's](https://github.com/aovestdipaperino/plank/blob/main/docs/LOOP-FINDINGS.md),
found with recorded loops of other models. They have no setting.

The guard is on by default, also in `--ephemeral` sessions and with
`--codex-defaults`. To turn it off, use

```toml
[features]
skel_repeat_guard = false
```

It changes neither the prompt nor the tools, so a session resumes with it or
without it, whichever it began with.

### When the context fills

Device Responses, custom hosted Responses, Claude Code and both Chat routes
use the selected model to summarize history. On the stateless routes a
summary started by the compaction trigger declares the same tools as a model
step, so its prefix matches the provider's cache, but a tool call in the
reply is refused. A summary that recovers from an overflow leaves the tools
out, since the request that overflowed carried them.
In live DeepSeek compaction trials on 21 December 2026, 21–80% of the
summary request's input was cached without the tools and 96–98% with
them. The last rows of the [live results](deepseek-live.jsonl) hold the
records, with each request's token counts in `usage_sequence`.
Built-in OpenAI Responses uses native remote compaction.
In a persistent thread with journaled calls, both paths keep the original
task and the last complete group of calls and results alongside recent user
messages. Chat also keeps the assistant text associated with that group.
Earlier groups can be summarized. Tool output limits still apply, so recheck
older evidence before relying on it.
If the latest journal group is incomplete or invalid, compaction stops
without installing a checkpoint. On restart, Skel checks each checkpoint
against the original journal up to that point. Resume stops before inference
if the latest group or its journal metadata is missing, or if retained call
IDs or argument digests differ. This does not authenticate a modified rollout.

On device Responses, custom hosted Responses and both Chat routes, Skel can
compact and retry a model step once if the provider reports context overflow
before accepted output and there is previous model work. It recognizes
OpenAI's `context_length_exceeded` code, llama.cpp's
`exceed_context_size_error` type and OpenRouter's `context_length_exceeded`
error type. Since 27 December 2026 it also reads the message, when the status
is 400, 413 or 422 or the error opens a stream:

| Text in the message | Sent by |
| --- | --- |
| `maximum context length` | DeepSeek's Chat API, vLLM, OpenRouter, Mistral, LiteLLM and OpenAI's older models |
| `exceeds the context window` | OpenAI's message, copied without the code |
| `exceeds the available context size` | llama.cpp behind a proxy that drops the type |
| `longer than the model's context length` | Together |
| `greater than the context length`, `context length of only` | LM Studio |
| `exceeded max context length` | Ollama, by report. It usually cuts the prompt and says nothing |
| `prompt is too long` with a count of tokens | Anthropic behind a compatible proxy |
| `maximum prompt length` | xAI |
| `exceeds the maximum number of tokens allowed` | Gemini |

Capitals do not matter. A message over 2,000 bytes is not read, because some
servers repeat the whole request in it, and neither is a rate or quota limit.
Any other 400 is an invalid request as before and ends the turn with the
server's text. So does Groq's 413 for tokens per minute. A match that is
wrong costs one summary request and one retry, because the passes below are
bounded. The turn then ends with Skel's context-full message, not the
server's text. No live server
has been tried: unit tests cover each message, and a
[fixture](../../scripts/verify_skel_recovery.py) sends the first one. What
DeepSeek's Responses API sends has not been observed.
Its Chat API sends the first. Built-in OpenAI
Responses can compact at the usage
threshold, but a context error ends the turn. If the remote compaction request
is too large, Skel leaves the journaled results intact and stops the turn.
Chat can also detect an oversized request locally, including its tool
catalog. A fresh prompt that exceeds the estimate fails before dispatch.
Both Chat routes request token usage with `stream_options.include_usage`, so
the meter and compaction go by the server's count. llama.cpp reports usage only
on request. Without it, the estimate of four bytes per token trailed the
Nanbeige tokenizer by about half and a looping turn filled the window first.
If a server refuses the option, the turn fails and the error says so. Skel does
not ask again by itself. To leave the option out for that server, set

```toml
[model_providers.hosted_chat.capabilities]
stream_usage = false
```

Some servers report usage all the same. For the others the estimate stands, so set
`model_auto_compact_token_limit` low. No hosted provider has been tried with it.

On those routes every automatic pass makes the request smaller or ends the
turn. A pass aims for half of the compaction trigger, the low-water mark, so
the fallback does not fire again a few steps later.

1. Skel asks the model for a summary, as above.
2. If the summary request fails, overflows or returns no valid summary, Skel
   masks older tool results instead, oldest first, until the request is
   under the mark. A masked result keeps its call and becomes a one-line
   note, which says that the call already ran. The rollout still holds the
   original. When the server counted more tokens than the estimate of four
   bytes each, the mark and the limits below shrink by the same ratio. If
   there is nothing left to mask or cut, the turn ends.
3. If the view is still over the mark, the results of the newest group are
   cut, head and tail, as shell output is. The largest results shrink
   first, so a short failing test beside a long log stays whole. The group
   keeps at least an eighth of the trigger, so a small diff is not erased to
   chase a mark that the instructions alone may exceed on a small window.
   The floor gives way only when keeping it would end the turn at step 4.
4. If it is still over 90% of the trigger, the turn ends with a context-full
   error and the earlier history stays.

No summary request is retried. A view that misses the mark but ends under
90% of the trigger is still installed. A step that overflows again after a
pass ends the turn. Skel does not retry by dropping one call at a time.

Skel checks every checkpoint against the resume rules before installing it.
If one would not survive a restart, the turn fails and the earlier history
stays in place.

The trigger is 90% of the model's window. To compact earlier, set
`model_auto_compact_token_limit` in the profile to a number of tokens. A
number above 90% of the window is lowered to that without a message.
`model_context_window` moves the trigger too, but it also tells Skel that the
model is smaller than it is, so use it only when the server's window differs.
Nothing measured offline supports another default, so it stays at 90%.

### Model-chosen checkpoints

`skel_checkpoint` is on by default since 25 December 2026, and before that it was for
`hosted_responses` (DeepSeek) only. On builds with the meter's cue it passed
[twenty-three of twenty-three live runs](#check-the-checkpoint-and-the-meter) on
DeepSeek Flash, nineteen on a small window and four on the default one. On the
other routes it has passed local fixtures and no live run in which a model called
it. It adds two things. To turn it off, or to resume a thread started with it off, use

```toml
[features]
skel_checkpoint = false
```

**A context meter.** The last tool result of every model step ends with one
line, `context: 41,200 of 244,800 tokens (17%)`. The first number is Skel's
count of the request: the provider's last reported usage plus an estimate, at
four bytes a token, of what was added since. The second is the fallback's
trigger above, which does not move. The line states tokens in use and never
tokens left. From 85% on it also asks for the tool, as
`context: 208,100 of 244,800 tokens (85%). Past 85%: call checkpoint.` The
cue is left off the result of a `checkpoint` call and on a thread that
cannot take one. A result that is not plain text gets the line as a trailing text
part. A result that history cuts when it is recorded can read high for one
step. A thread whose compaction limit counts only the tokens after the prefix
has no meter and no checkpoint.

**A `checkpoint(summary)` tool.** The model calls it, alone in its step, to
replace the conversation before the call with its own summary. The new view
keeps the user's messages within the usual 20,000-token budget, the project
instructions rendered again, the last step before the call in which
something ran, and the call with its result, each with the reasoning the
model sent with it. A rejected `checkpoint` call is not such a step, so a second
attempt keeps the same work as the first. Nor is a call or a group that was
refused, or calls that a message kept from starting. The summary stays in the call's arguments and is never
a user message. The tool's description tells the model to consider it only
once the reading passes about 80%, and the meter's cue starts at 85%. In live
runs the cue is what the model acted on.

An accepted call answers with the size of the view it built:

```text
checkpoint accepted: your summary in this call replaces the earlier conversation; continue from its next step. context: 9,800 of 244,800 tokens (4%)
```

Skel builds and checks the view while the call runs, and installs that same
view once the result is written, before the next request and ahead of the
fallback. It installs only if the history grew by exactly that result since
the view was built. Otherwise the view is dropped and the thread goes on
with its full history. A crash or an interrupt before the install loses only
the checkpoint: the thread resumes with everything, and the next reading
shows the real size.

A call is rejected, with the reason in its result and the view unchanged, when:

- it shares its step with another call, in which case no call of the step runs;
- the summary is empty;
- nothing older than the last two steps exists to replace;
- the new view would still be over half of the trigger, the same low-water
  mark the fallback aims for;
- the view would not pass the resume rules;
- the thread cannot compact or keeps no tool journal, as an `--ephemeral`
  thread does.

When the cause is one the model cannot fix, such as user messages and
instructions that alone pass the mark, the result says not to call again.

The setting is part of the thread's route. A thread started with it on
resumes only with it on, and the rollout still holds everything a
checkpoint replaced. A thread recorded before the default changed has it off,
and [an option](#use-codexs-prompt-and-tools) resumes it. `--confirm-legacy-route` does not override that.

#### Replace from a named step

`skel_from_step` is a separate setting, off on every route. It has passed
the unit tests, the [fixture](#verify-without-a-model) and the model check,
and no live run. It needs `skel_checkpoint`, and Skel refuses it alone.

```toml
[features]
skel_from_step = true
```

With it on, every model step has a number. The meter shows it after the
reading, ahead of the cue:

```text
context: 208,100 of 244,800 tokens (85%), step 31. Past 85%: call checkpoint.
```

The tool becomes `checkpoint(summary, from_step)`. A call that names a step
replaces only the steps from that one on. Everything before it stays exactly
as recorded, the instructions included, so the next request starts with the
same items as the last one and the provider's cache still covers them. From
the named step on, the usual rules choose what stays: the user's messages
within the budget, the last step before the call in which something ran, and
the call with its result. Context that Skel recorded after the named step,
such as a settings change, stays too, because nothing renders the
instructions again. The summary of an earlier fallback stays too, since it stands
for steps before the named one. A call without `from_step` works as before.

```text
checkpoint accepted: your summary in this call replaces the conversation from step 12 on, and earlier steps stay; continue from its next step. context: 61,400 of 244,800 tokens (25%), step 31
```

A step keeps its number for as long as it is in the context. A later
checkpoint names it by the same number, however many steps a view has
dropped in between, and a number is never given to a second step. Three more
rejections apply:

- no step in the context has the number, as after a view replaced it;
- the step is one of the last two, which stay whole, so nothing from it on
  can be replaced;
- the view would be over half of the trigger with the earlier steps kept.
  The result says to name an earlier step or to leave `from_step` out.

The setting is part of the thread's route, like the others. The number is
stored with each step's records in the rollout and is never part of the
journal's digest, so a thread recorded with the setting off resumes with it
off as before. Steps recorded before the setting was on have no number and
cannot be named.

### Features and tools

A profile can turn on stock default features and the ten listed as
`OPTIONAL` in [config.rs](../../codex-rs/skel/src/config.rs). Skel refuses
any other feature at startup and on resume, including `token_budget` and
`context_management`, whether it comes from a profile, a project or managed
policy. A model catalog cannot turn on context resets either.

Settings for what Skel does not have, such as `[mcp_servers]`, `notify`, hooks
and plugins, do nothing. One warning at the start names the ones in your own
files that Skel leaves out. A setting that only turns such a thing off gives no
warning. For `notify`, see `alert_command` under `[skel]`.

Skel offers no skills. No extension in it shows one to the model, so it
does not copy the bundled skills into its home or scan the skill folders,
whatever `[skills]` says. The
[startup fixture](../../scripts/verify_skel_startup.py) gives a home
inherited settings for apps, plugins, hooks, an MCP server, a notifier,
analytics and skills. It checks that every connection goes to the route's
endpoint, that the model is offered only the tools below, and that nothing
those settings name is started or written.

```bash
python3 scripts/verify_skel_startup.py --binary codex-rs/target/debug/skel
```

Skel offers at most `exec_command`, `wait_command`, `apply_patch`, `read`,
`request_permissions` and `checkpoint`. The [list](../../codex-rs/skel/src/tools.rs) applies to
every request on new and resumed threads. A catalog entry cannot add to it.

Skel has a prompt and tools of its own, and they are the default. The settings
`skel_prompt`, `skel_tools` and [`skel_checkpoint`](#model-chosen-checkpoints) name the
parts, for a profile that wants one of them off. They passed the live checks on
DeepSeek, and Sonnet 5.6 passed a small repair with them. No other model has run
live with them yet.

[`skel_repeat_guard`](#when-a-model-repeats-itself) is the guard against a model that
repeats itself. It is on by default too, and it is no part of the prompt or the tools.

`skel_tools` cuts shell output on line boundaries, keeping a third from the
head and two thirds from the tail, and drops progress-bar redraws. It renames
`write_stdin` to `wait_command` with `session_id`, `wait`, `input` and
`stop`, removes `shell`, `login` and `max_output_tokens` from
`exec_command`, and names every parameter when an argument is missing or
unknown. `read` returns plain-text pages of up to the
[tool output limit](#use-codexs-prompt-and-tools), each line
its number, a tab and the text, with a continuation note, and images on
models that accept them. A line too long for a page gets a `sed` command
that prints its start. The setting is part of the thread's route, so a
thread started with it on does not resume with it off, or the other way
round. Restore the setting to resume; `--confirm-legacy-route` does not
override a recorded route.

#### Use Codex's prompt and tools

`--codex-defaults` brings back what Codex has in their place, for one session:

```sh
"$agent" --profile NAME --codex-defaults
"$agent" resume --profile NAME --codex-defaults THREAD_ID
```

The model then gets its catalog prompt, `write_stdin` for `wait_command`, and neither
`checkpoint` nor the context meter. The option wins over the profile. A session keeps
what it began with, so coming back to it takes the option again. The commands that Skel
prints on leaving have it, and `/new` keeps it.

**A session from before 25 December 2026 needs it too**, because Skel's own were off then.
Only a `hosted_responses` session can be newer than the settings: one from after
23 December resumes without the option. For good, set the three to `false` in the profile.

Under `skel_tools`, shell output that is cut is also saved whole, after
progress redraws are dropped, so nothing the model needs is lost. The file
is `skel-output/<thread>/<call>-<id>.txt` under `CODEX_HOME`, readable
by the owner only, and the cut marker names it with the range of the omitted lines,
for example `[… lines 41-960 of 1000 omitted; full output: ~/.codex/skel-output/…/call_1-….txt.
Read it with offset=41 limit=920 or search it with rg -n …]`. With that limit `read`
stops before the tail, which the model already has. Skel saves and names the
file only when the environment is local and the sandbox lets the model read
it. A thread saves at most 64 MiB; past that, output is
cut as before. Output larger than the roughly 1 MiB that Skel collects per
command is not saved, because the file would not be whole. Its marker gives
the number of bytes omitted instead. Skel clears any leftover folder for the
thread on startup and removes it when the session ends, so a resumed session
starts with none and an older marker's file is gone. A running session holds
a lock beside its folder, so startup also removes folders that crashed
sessions of other threads left behind. Saved
output can hold whatever a command printed, secrets included, for as long
as the session runs.

The [saved-output fixture](../../scripts/verify_skel_saved_output.py) checks
this end to end against the local DeepSeek stand-in: a command prints 30,000
lines, the marker names the file, a second command reads every line from
it, the folder is gone after exit, and a sandbox that cannot read
`CODEX_HOME` gets a marker with no file. It also checks the sizes below for a
listed model and for one whose window is a guess.

```bash
python3 scripts/verify_skel_saved_output.py --binary codex-rs/target/debug/skel
```

How much output one tool call gives the model follows the model's context window:
half a byte for each token of the window, which is an eighth of it at four bytes a
token. It is never under 4,096 bytes or over 100,000. So a window of 8,192 tokens
gives 4,096 bytes, 65,536 gives 32,768, and 200,000 or more gives 100,000. `read`
returns that much as one page. A shell result stops at 40,000 bytes, because its
whole output is saved. The ceiling is a judgment: about 25,000 tokens, as Claude
Code gives one read. Of the 4,110 Rust, Python and Markdown files here, 2% then
need a second read, against 21% at 20,000 bytes.

The window has to be known: the model is [listed](#choose-a-route), or the profile
sets `model_context_window`. A model whose window is a guess keeps 20,000 bytes.
The GPT entries state 10,000 tokens and keep them, and so does any entry of a
catalog you select. On the ChatGPT and Claude routes Skel writes the entry itself,
and it follows the window.

Set `tool_output_token_limit` in the profile to choose the size, in tokens of four
bytes. It then holds for `read`, `exec_command` and `wait_command` alike, also above
40,000 bytes. The Claude route takes 100,000 at most, because Claude Code moves a
result of more than 500,000 characters to a file of its own. The device profiles
here set 1,024 and 2,048, which their windows now give anyway.

Until 27 December 2026 all of these models got 20,000 bytes whatever their window,
and a limit above 10,000 tokens changed nothing.

`skel_prompt` replaces each model's prompt with
[Skel's own](../../codex-rs/skel/src/prompt.md), about 430 tokens. It names
only the four tools Skel offers and tells batch runs that no one will
answer. Your own
`model_instructions_file` or `instructions` still wins. A resumed session
uses the instructions that your settings name then, not those that it recorded.
A session resumes only with `skel_prompt` as it was when it began.

Skel declares `apply_patch` as a tool for every model, including models
whose catalog entry has none, such as DeepSeek and Studio models. Each
patch result adds the changed lines, up to 3,000 characters: an added line
as its new line number, a tab and the text, a removed one as `-`, a tab and
the text. The final JSONL record counts patches with a line that starts
with such a number, which the model should have left out, as
`patches_with_line_numbers`. A patch needs no byte-order mark to match line 1
of a file that has one, and the file keeps it. A model that types
`apply_patch` as a shell command still goes through patch verification.
Threads started on DeepSeek or Studio with a build from before 18 December
2026 do not resume, since the declaration changes their tool policy.

## Choose a route

Each named profile selects a model and provider. Put the provider definition in
the isolated home. The provider's `wire_api` defaults to `"responses"`. Unknown
values fail at startup. The [four profile examples](../../skel-plan.md#responses-and-chat-completions)
show how to select the protocol independently of where the model runs.

| Provider | Wire | Current behavior |
| --- | --- | --- |
| Built-in `openai` | Responses | Experimental, fixtures only since 16 December 2026. Uses the configured credential store in the isolated home, HTTP and eligible WebSockets. |
| `chatgpt` | Responses | Experimental, fixtures only since 16 December 2026. [ChatGPT subscription](#run-with-chatgpt) with a per-launch spending confirmation and the public OpenAI endpoint. |
| `claude_code` | Hosted subprocess | Experimental, fixtures only since 16 December 2026. [Claude Code](#use-claude-code) returns a single validated proposal using a Claude plan whose usage credits you checked are off. |
| A hosted service under any name, such as `deepseek` | Responses or Chat | Known by its address: HTTPS on a public host name, at whatever base path the provider has. Skel sends the full history to that one address. `env_key` names a variable of the service's own, such as `DEEPSEEK_API_KEY`. See [Use DeepSeek](#use-deepseek). |
| `hosted_chat`, `hosted_responses` | Chat, Responses | The first names for a hosted service. They still work, with `HOSTED_CHAT_API_KEY` or `HOSTED_RESPONSES_API_KEY`, or with a variable of the service's own. |
| Custom loopback provider such as `device_chat` | Chat | Streams text and direct function calls over HTTP without a hosted key. |
| Custom loopback provider such as `device_responses` | Responses | Sends full history over HTTP with direct tools and local compaction. Studio has its own key as described below. |
| A server on another machine of your network, under any name | Responses or Chat | Known by its private address, such as `http://192.168.1.20:8080/v1`. See [A server on your network](#a-server-on-your-network). |

Give each hosted service a key variable of its own. Skel refuses a variable
that belongs to another service, such as `OPENAI_API_KEY`. Whichever profile runs,
no command, alert command or `ssh` sees a variable that a profile in the Skel home
names as `env_key`, so name none that your commands need. Until 27 December 2026
every service on a wire read the same variable, so a profile started with another
service's key still exported sent that key to the wrong company.

Check the subscription profile’s spending controls before inference.
Other hosted profiles can incur charges.
The loopback tests below need no account.

On both HTTP APIs, `stream_idle_timeout_ms` bounds each attempt to open
the stream, including the wait for response headers. After the stream
opens, the idle timer applies to the incoming bytes. The default is
five minutes. A retry starts a new timer. This setting does not limit
the total duration of a turn.

Any bytes count, so the keep-alive comments a server sends while a request
waits in its queue keep the stream open. DeepSeek
[sends them](https://api-docs.deepseek.com/quick_start/rate_limit) for up
to ten minutes. A stream that sends bytes but no whole event for six times
the limit, thirty minutes by default, ends the turn with `no event for
1800s, only keep-alive bytes` and is not requested again. A connection that
sends nothing still ends after one limit.

Skel holds a response until it is whole, on every route. The pieces of an
answer, a thought or a patch are joined as they come, so a long answer is
held like a short one. A response with more than 64 MiB of such text, or
more than 65,535 other events, ends the turn with `Incomplete response returned`
and is not requested again. On Chat the limit is 64 MiB of the stream itself,
with the JSON around each piece: about 240,000 tokens.

Skel exposes `exec_command`, `wait_command`, `checkpoint`, `apply_patch`
and [`read`](../../codex-rs/skel/src/read.rs). Both protocols use the same
`read` handler. It opens a file under the turn’s filesystem permissions
without starting a shell. For example, `{"path":"src/main.rs","offset":21,"limit":10}`
requests lines 21 through 30 relative to the working directory. Absolute
paths also work within those permissions. A path containing `..` is
refused, because dropping the segment before it as text can step over a
symbolic link and open a different file than the shell would. An error says
what is wrong, such as a missing file, a directory or text that is not UTF-8,
in Skel's own words, since the executor's can hold credentials.

Commands run on plain pipes with stdin closed unless `tty` is true.
`wait_command` waits for any running command or stops it, and
sends input only to a `tty` command. When the approval policy rejects
escalation, Skel leaves those options out of `exec_command`. Every model gets
the `apply_patch` tool. A patch typed as a shell command gets the same
verification and permissions. A command's wall time includes starting it, and
not the wait for your approval.

The result of `read` is a page of numbered lines. It ends with the offset to
continue from, or `[End of file]`. The first line is 1. A page holds the model's whole
[tool output limit](#use-codexs-prompt-and-tools), which follows its window, and the
tool's description gives it in bytes. No line is cut from the middle. With `skel_tools`
off the result is JSON instead, with the text in `content` and `next_offset`, which is
`null` at EOF, and a page stops at 200 lines or 16 KiB too.
Each call scans at most 8 MiB plus one byte to detect overflow. A page that
reaches the limit ends there and says so. A page that starts past it, a line too
large to fit on its own, invalid UTF-8 or a NUL byte produces an error.

**Both Chat routes are experimental** and new Chat work is
[paused](../../skel-plan.md#chat-work-is-paused). Choose Responses when a server
offers both. On Chat, Skel sends the full text history and function
catalog to `/chat/completions` under the base URL. The server must stream one indexed choice
as `text/event-stream`, finish with `stop` or `tool_calls` and send `[DONE]`.
Tool calls need unique IDs and indexed arguments. Skel checks the complete
batch before it runs a call.
A model with native patch support receives a function taking one string
called `patch`. Unsupported tools and non-text history fail before dispatch.

Skel accepts batches of up to 64 calls with at most 2 MiB of arguments
in total. It runs them in index order. When one names an unknown tool, has a
wrong argument or holds a patch that cannot be read, none of the batch runs. The
model is told why and can send it again, by the
[group check](#check-a-response-before-acting-on-it) that both APIs share. On
Chat no argument may be outside the schema, even one that the tool would ignore.
An unknown name goes back to the server cut to 64 characters, with `_` for each
one that Chat servers do not take. An `--ephemeral` session has no group check.
There an unknown tool, an argument outside the schema or an unreadable patch ends
the turn before any call runs. What only the tool itself finds wrong, such as a
fraction for a whole number, it answers itself while the other calls run. Skel
omits `parallel_tool_calls`.

Servers add fields of their own to a stream, and Skel ignores those it does not
act on. Thinking sent as `delta.reasoning_content` or `delta.reasoning` shows as
it is written and is saved with the session, as one thought before the answer's
text or calls. A thought that comes after the text has begun is not shown.
Thinking is never sent back. A server that wants it returned during tool calls
refuses the next request: DeepSeek V4.1 Flash 1214 in thinking mode
[answers HTTP 400](https://api-docs.deepseek.com/guides/thinking_mode) on the
step after a tool call. Use [its Responses API](#use-deepseek) instead, as Skel
has no setting to turn thinking off on Chat. Token usage may come on any chunk,
and the latest report counts. When its counts disagree, Skel keeps the larger
total, so compaction starts earlier.

A Chat stream still fails the turn, and the error says why, when

- it ends without `[DONE]`, or a chunk is not JSON,
- a chunk has more than one choice, a choice index other than 0, a `message`,
  a refusal, a legacy `function_call` or a role other than `assistant`,
- `stop` comes with a tool call pending or with no text, `tool_calls` comes
  with no call, or the finish reason is one Skel does not know,
- a call lacks an `index`, an ID, a name or arguments, or two calls share an ID,
- the arguments of a call are not a JSON object, which a server may refuse to take back,
- text, thinking or a call follows the finish reason,
- the server reports an error in the stream, with the exception below, or the
  response ID changes,
- a field Skel acts on has the wrong type or comes twice, or
- an event passes 1 MiB, the stream 64 MiB, or the idle time runs out.

`length`, `model_length` and `content_filter` end the turn as a cut-off answer.

An error in the stream ends the turn with the server's own message and code. If
it is a rate limit or an overload, and no text, thinking or call came before it,
Skel sends the request again after a wait, as it does for HTTP 429. After any
output an error is final.

Hosted Chat requires its own environment key and rejects redirects. It can
use a configured HTTPS proxy. A real hosted endpoint may incur API charges.
The local verifier supplies a synthetic key and needs no account.
Neither Chat route falls back to Responses. The smaller of
`request_max_retries` and `stream_max_retries` bounds retries before the answer
begins, as [When a server is busy](#when-a-server-is-busy) describes. Skel waits
for completion before releasing a tool batch.
Remote thread configuration remains Responses-only. The retired
`ollama-chat` alias stays invalid. Use a fresh thread for each route.
Both Chat routes passed [crash recovery fixtures](#phase-4-qualification). Hosted
Chat has not run against a live provider.

Device inference requires `localhost` or a loopback address with an explicit
port, over HTTP. The base path is the server's own, and `env_key` names a key if
the server wants one, which commands never see. Requests bypass inherited proxies and reject redirects.
Model metadata comes from the bundled or explicitly selected file catalog.
The bundled catalog holds limits and capabilities only. Besides the GPT models,
it lists every model on the [Harness Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard)
by Hub ID, as of 23 December 2026.

A second file, [popular-models.json](../../codex-rs/models-manager/popular-models.json),
brings the total to 100 models. Each was added for its use: `reason` gives its
rank and weekly tokens on [OpenRouter](https://openrouter.ai/rankings). Skel
matches these by exact name: the OpenRouter ID, the Hub ID or the lab's own API
name. The window is the one most hosts publish on [models.dev](https://models.dev),
and `model_context_window` can change it. A model that Skel does not know is
assumed to have 272,000 tokens until the profile says otherwise, up to any size. A
host that serves a smaller window needs that setting too. An entry says what a
model can take, not that Skel has been tested with it. To update the file, run
the script and review the diff:

```bash
python3 scripts/update_model_catalog.py
```

A listed model that accepts images can open them with `read` on a hosted
Responses route. On a device route only a catalog you select turns that on,
because a local build may lack vision.

With `skel_prompt` off, models in either file get the same general prompt as a
model with no entry. A catalog file
you select with `model_catalog_json` must still give each model a prompt.
Set the window to match the loaded model. Project configuration cannot change
the provider, wire, model, catalog or window. [Project permissions](#project-permissions)
are limited on every route. Device routes reject WebSockets,
remote compaction, incremental tools and hosted search. On both device APIs Skel joins only leading
plain developer messages to the base instructions for templates that accept
one opening system message. Later instructions stay in order. The host waits
for a complete device response before processing tool calls. Leave `responses.process_mode`
unset for Chat. Device Responses also accepts `"after_complete_response"`.
The same rules hold for a server on your network.
The [macOS network checks](device-nanbeige.md#device-network-checks) cover
the host and local server during live reads and resume. The
[live repair check](device-qwen.md#network-check-during-repair) samples
Skel connections and probes the native shell sandbox while the model
runs the test. Separate fixtures check both tool sandboxes. This build
makes no air-gap guarantee.

Skel runs every model with direct tools. It ignores catalog entries that select
Code Mode, Responses Lite or extra model-specific tools, and replaces prompt
lines that name `functions.exec`. Enabling a Code Mode feature in the
configuration is still an error. `gpt-5.6-luna`, one of these models, passed
[live repairs](#phase-4-qualification) this way through the ChatGPT route on
macOS. The others have passed local fixtures only, and their quality with direct
tools still needs a live run.

Automatic approval review and required unsupported integrations fail closed.

### A server on your network

A model server on another machine of yours, such as a GPU box, needs its IP
address written out, with a port:

```toml
[model_providers.gpu]
name = "GPU box"
base_url = "http://192.168.1.20:8080/v1"
wire_api = "responses"
# env_key = "GPU_BOX_KEY"   # only if the server wants a key
```

**Over plain HTTP anyone on that network can read the conversation, your code in
it and the key.** Skel says so at each start. Use it only on a network you trust.
Skel accepts `https://` too, if this machine trusts the server's certificate.

The address must be in 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16,
169.254.0.0/16, 100.64.0.0/10 or fc00::/7. A public address is refused, and so is
a host name over plain HTTP, since a name can resolve anywhere. A link-local IPv6
address (`fe80::`) is refused because a URL cannot carry its zone, and so are port
80 over HTTP and port 443 over HTTPS, which are dropped from an address. For a
server on this machine use `localhost`, not the machine's own network address.

Skel connects as it does to a device server: past inherited proxies, with no
redirects and with no other service's key. The model can open images only with a
catalog that you select. Skel never calls such a server a device.
`/status` says that it is another machine, and with `--json`
`thread.started.data.server` says it. A session begun on this device, on your
network or on a hosted service does not resume on another of them.

### When a server is busy

A request that fails is sent again unchanged: on Responses until its answer is
whole, on Chat only until its answer has begun. One model step is sent again at
most as often as the smaller of `request_max_retries` and `stream_max_retries`
says, which is four times by default. Only Core retries, so the two limits do
not multiply. The ChatGPT and Claude Code routes set the limit to zero.

- **The server says how long.** Skel waits as long as `Retry-After` or
  `retry-after-ms` asks, up to five minutes. If it asks for more, the turn ends
  at once and the error says when to try again.
- **It does not say,** or names a time that has passed. After a 429, a 5xx or
  an overload Skel waits about 1, 2, 4, 8, 16 and then 30 seconds, each up to a
  tenth shorter or longer. Four retries wait about 15 seconds in all. With both
  limits at 6 it is about a minute.
  Until 27 December 2026 a 429 without `Retry-After` ended the turn at once, and
  four retries of a 503 took 3 seconds.
- **A broken connection or a timeout** is tried again sooner, after 0.2 seconds
  and then twice as long each time.
- **Never sent again:** a rejected key, a bad request, a missing model, and a
  quota, plan, spend limit or balance that is used up. That includes a 402 and
  a 429 whose body names one, such as `insufficient_quota`.

While Skel waits, the terminal interface and the window count down, as in
`api.example.com is busy · trying again in 28s (1/4)`. Esc ends the wait at
once. So do Ctrl-C, SIGTERM and SIGHUP in `skel exec`. The session is saved
either way. The model is not told that you interrupted a turn whose request failed.

The stock application keeps its own policy.

### Run commands on another machine

Commands, reads and edits run on this machine unless `environments.toml` in the Skel
home names another. That one needs a Skel too, and the project at the same path.

```toml
default = "devbox"

[[environments]]
id = "devbox"
program = "ssh"
args = ["devbox", "skel", "exec-server"]
```

The model connection, its key, approvals and the saved session stay here. The sandbox
runs there. A session uses only the default environment, so with `devbox` no command or
edit reaches this machine, and it resumes only with the same one. The interface says where
commands run. Its Git line and `@` file list still read this machine's folder.
`url` with a `ws://` or `wss://` address works in place of `program`, and so does the
variable `CODEX_EXEC_SERVER_URL`. To run the whole of Skel elsewhere, use
[`--ssh`](#work-on-another-machine).

`scripts/verify_skel_remote.py` checks this on Linux with a second mount namespace as the
other machine. It has not run between two real machines, or on macOS.

[Qwen3.5-4B](device-qwen.md) is the default local test model. Its page has
the setup steps and the results on both protocols. The
[earlier Nanbeige record](device-nanbeige.md) covers repeats under build
pressure, the failed write-enabled inspection and its cause. Use a read-only
profile for inspection. The macOS network fixture runs without a model.
The optional live check starts and stops a dedicated offline server using
the [pinned local files](device-qwen.md#reproduce).
Skel's default prompt leaves little room in an 8,192-token window.

```sh
python3 scripts/verify_skel_device_network.py --binary "$agent"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model"
python3 scripts/verify_skel_device_live_network.py --binary "$agent" --server "$server" --model "$model" --repair --temperature 0
```

### Check a response before acting on it

Skel runs no tool call and installs no summary from a damaged Responses
answer, over SSE or WebSocket. The turn fails with `Incomplete response
returned` and a reason, without a retry, when

- the response ends as interrupted or with a status other than `completed`,
- its ID changes between creation and completion, or a second creation event
  arrives,
- an output item has a status other than `completed`, or an announced tool
  call never finishes, finishes twice or changes type,
- an event or output item cannot be read, such as a call without a `call_id`,
- a completion event has no response, or its final output lists different
  tool calls from the ones streamed, or
- a tool call is of a type Skel does not run, such as `shell_call`.

Reported token usage still counts. Servers may omit statuses, the creation
event's ID, the announcement of a call and the final output. Skel ignores
unknown events and other unknown output item types. A stream that closes early is retried as before
and discards everything from the abandoned attempt.

A Chat answer is checked as a whole in the same way. It may carry thinking and
fields Skel does not know, and [what fails it](#choose-a-route) is listed with
the route.

On both APIs, Skel then resolves every call in the group against the offered
tools and parses it with the handler's own parser. If one is invalid, none
run. Each call gets a recorded result, the invalid one with its error, so the
model can send a corrected group. Missing files, permissions and command
failures are still reported by the call itself.

Skel saves the whole step in the order the model sent it before the first
call starts. Text between two calls stays between them in later requests, on
disk and after resume. Compaction keeps the latest group's calls and results
without the text between them.

## Set the Responses temperature

To hold the requested temperature fixed across prompt trials, add this to
the selected profile in `SKEL_HOME`. If the file already has a `[responses]`
table, add just the `temperature` line there.

```toml
[responses]
temperature = 0.0
```

Skel accepts finite numbers from 0 through 2, including both endpoints.
Omit the setting to use the server default. Explicit zero is sent on every
Responses generation request, including tool follow-ups. Transient retries
keep the same value. If the server rejects it, Skel reports the error and
never retries without the field. Chat and Claude Code reject this setting
before inference.

Project files cannot override the value. Resume reads the current profile,
so keep it unchanged during a trial. When set, `thread.started.data.temperature`
records the requested value in JSONL. An accepted request alone cannot tell
you whether a server used the value when sampling.

To probe a server, use a read-only profile and an empty directory. Run once
with the setting omitted and again with the trial value. Replace
`device-responses` with the profile for each server. Hosted runs may incur
charges. For ChatGPT, follow the [account checks](#run-with-chatgpt) and
supply the required account flag on each run.

```sh
"$agent" --profile device-responses --cd "$(mktemp -d)" exec --ephemeral "Reply OK without tools."
```

The [Qwen probes](device-qwen.md#responses-temperature-probes) also verify
file reads and fresh-process resume.

## Use DeepSeek

**Live repair and resume passed on 15 December 2026.** This route sends
your prompts and code to DeepSeek and incurs API charges.

1. Copy [`deepseek.config.toml`](deepseek.config.toml) to `~/.skel/`.
2. In zsh, enter the key without showing it or saving it to history:

   ```bash
   read -s "DEEPSEEK_API_KEY?DeepSeek API key: " && export DEEPSEEK_API_KEY
   ```

3. From the project directory, run `skel --profile deepseek`.

Skel sends every request to `https://api.deepseek.com/responses`, refuses to
follow redirects and hides the key from shell commands. DeepSeek stores no
history, so Skel resends the conversation and its thinking each time. It leaves
out the installation ID and git details that Codex attaches for OpenAI. The
prompt still includes the working directory and project instructions.

The [catalog](../../codex-rs/models-manager/models.json) lists this model with the
1,048,576 tokens that DeepSeek documents, so Skel compacts at 943,718. Until
27 December 2026 the window was taken as 272,000 and the trigger was 244,800. A long
session sends more tokens with each request now. At the off-peak prices of
21 December 2026, $0.003 per million cached input tokens and $0.15 uncached, a
step at 900,000 tokens costs about $0.0027 when the cache holds, against
$0.0006 at 200,000. A request that misses the cache costs about $0.135
against $0.03. To compact where it did before,
uncomment `model_auto_compact_token_limit = 244800` in the
[profile](deepseek.config.toml). Input and output share the window, so the
higher trigger also leaves less room for a long answer. If DeepSeek refuses a
request as too long, Skel [summarizes and tries once more](#when-the-context-fills).
The entry also says the model accepts images, so `read` opens them.
DeepSeek [documents](https://api-docs.deepseek.com/guides/responses_api/) images
in tool results, but no live run has sent one. Skel declares `apply_patch` as a tool, which DeepSeek
accepted in a live repair on 18 December 2026. `model_reasoning_effort` accepts
`none`, `low`, `high` or `max` on [DeepSeek](https://api-docs.deepseek.com/guides/thinking_mode/).

A profile copied before 27 December 2026 names the provider `hosted_responses`
and the key `HOSTED_RESPONSES_API_KEY`. It works as before, and its sessions
resume only with those names: a session keeps its provider and its key variable.

Another company's Responses or Chat API takes a profile like this one. Give the
provider a name, its `base_url`, its `wire_api` and a key variable of its own,
and change `model`. Only DeepSeek's rules have a
[fixture](../../scripts/verify_skel_custom_responses.py):

```bash
python3 scripts/verify_skel_custom_responses.py --binary codex-rs/target/debug/skel
```

### Verify DeepSeek Responses

The [live verifier](../../scripts/qualify_skel_deepseek.py) uses a temporary
Skel home and synthetic Git checkout for each case. The suite uses billable
API calls. Set `HOSTED_RESPONSES_API_KEY` or enter the key at the hidden
Terminal prompt. With Python 3.11 or later, run from the repository root.

```sh
python3 scripts/qualify_skel_deepseek.py --binary "$agent" --live --suite
```

Omit `--suite` for one read-only probe. Use `--temperature 0` to send an
explicit zero or `--repair --temperature 0` for just the repair and resume.
The suite stops on the first failure. It sets both retry limits to zero.

The [live results](deepseek-live.jsonl) used `deepseek-flash` at high
reasoning effort on macOS 27.2.1 arm64, with a locked `dev-small` build
based on `6cdca4ec9e`. The server accepted both temperature cases. Each
read-only probe returned its random ticket without tools. At zero, the
model used two shell calls to repair `counter.py` and run the test. The
verifier checked the exact change, preserved the existing user edit and
independently reran the test. A new Skel process recalled the ticket
without another tool call.

| Stage | Requested temperature | Seconds | Peak reported input tokens |
| --- | --- | ---: | ---: |
| Read-only probe | Server default | 0.80 | 5,038 |
| Read-only probe | 0 | 0.66 | 5,029 |
| Repair | 0 | 4.85 | 6,192 |
| Cold resume | 0 | 0.87 | 6,697 |

No compaction occurred in these first trials. DeepSeek's
[Responses reference](https://api-docs.deepseek.com/guides/responses_api/)
says the server ignores temperature while thinking. The default high-effort
profile tests acceptance only. For temperature comparisons, set
`model_reasoning_effort = "none"` at the top level of the profile or pass
`--reasoning-effort none` to the verifier to [disable thinking](https://api-docs.deepseek.com/guides/thinking_mode/).

#### Check compaction and resume

This additional live trial incurs charges for the repair, summaries and
resume. Run it separately from `--suite`.

```sh
python3 scripts/qualify_skel_deepseek.py --binary "$agent" --live --repair --compact --temperature 0 --reasoning-effort none
```

On the same build, this [trial](deepseek-live.jsonl) passed with thinking
off and temperature zero. A 16,384-token window gave Skel 15,564 usable
tokens. The verifier set the post-turn threshold to 20% to exercise
summarization without filling the provider's window. Peak reported input
was 6,042 tokens.

| Stage | Seconds | Cumulative shell calls | Cumulative checkpoints |
| --- | ---: | ---: | ---: |
| Repair and independent test | 4.66 | 3 | 1 |
| Fresh-process resume | 1.81 | 3 | 2 |

The checkpoint kept the ticket and latest tool journal group. The new
process returned the ticket without another tool call. The test did not
force a live provider overflow or crash. The exact model revision behind
the alias, sampling distribution and amount billed remain unverified.

#### Repeat on the Phase 4 code

On 16 December 2026, the suite and the compaction trial passed again on a
`dev-small` build of `346640485c`, macOS arm64, SHA-256
`f428c5c941e690779b88bc724985251e6d69bc2f4641f78e8446c544d8ee4529`. The last
rows of the [live results](deepseek-live.jsonl) hold the records. This code
checks every checkpoint against the resume rules before installing it.

| Stage | Reasoning | Requested temperature | Seconds | Cumulative checkpoints |
| --- | --- | --- | ---: | ---: |
| Read-only probe | High | Server default | 0.67 | 0 |
| Read-only probe | High | 0 | 0.74 | 0 |
| Repair | High | 0 | 3.77 | 0 |
| Cold resume | High | 0 | 0.63 | 0 |
| Repair with compaction | None | 0 | 5.15 | 1 |
| Cold resume with compaction | None | 0 | 2.16 | 2 |

#### Run the multi-step task

The [task runner](../../scripts/qualify_skel_deepseek_task.py) checks Skel's
prompt and tools on work that takes more than one step. It copies a small
[ledger package](../../scripts/skel_ledger_fixture/) written for this check,
so only code from this repository reaches DeepSeek. The package has three
planted bugs, one of them far down a 405-line file. Its suite runs for
about 35 seconds and prints about 85 KB. That is past the 10-second yield, so
the model needs `wait_command`. A result is cut only when one wait covers more than
40,000 bytes, about 17 seconds of the suite. The repair stage must make the suite pass. A cold
resume in a new process then adds a `--since` option and must recall a
ticket from the first stage. After each stage a
[hidden check](../../scripts/skel_ledger_check.py) tests values the suite
does not, reruns the suite, and confirms that only the package sources
changed and the user's uncommitted edits survived. A third stage resumes
again and asks for two errors on purpose: a `read` call with `start_line`,
which `read` does not take, and a patch made against an older copy whose
context no longer matches. It passes when each error reached the model,
the `read` error named every parameter, the counters recorded both, and
the model then read correctly and made the patch's intended change. Only
whether the error text named the right things is kept, never the text.
Both `skel_tools` and `skel_prompt` are on, at high effort.

```sh
python3 scripts/qualify_skel_deepseek_task.py --self-check
python3 scripts/qualify_skel_deepseek_task.py --binary "$agent" --live
```

The self-check is offline. It confirms that the broken package fails, that
a partial fix fails the hidden check and that reference fixes pass. With
`--binary` it also runs the stale patch through Skel's own `apply_patch`,
which must refuse it, and a corrected one, which must apply.

A stage that runs out of time is interrupted, not killed, here and in the
checkpoint runner, and the script prints the counters of its
`turn.cancelled` record. The [benchmark runner](benchmark.md) builds on
this task: it adds a spend ceiling, one label per attempt and a read-only
task.

On 19 December 2026 the live task passed on a debug build of `ee74fe4655`,
Linux x86-64, SHA-256
`8badbec9df69063cb891d5bfd239290d3563a69a1791b1a11b3465d5db46e7e2`.
The model read files only with `read`, waited on the suite with
`wait_command`, and fixed all three bugs with one `apply_patch`. Two cut
outputs reached it. No patch failed and no argument was rejected. The
last rows of the [live results](deepseek-live.jsonl) hold the records.

| Stage | Seconds | Requests | `read` | `wait_command` | `exec_command` | `apply_patch` | Cut outputs | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Repair | 59.83 | 8 | 3 | 2 | 9 | 1 | 2 | 23,900 |
| Cold resume and `--since` | 44.54 | 6 | 1 | 1 | 5 | 1 | 0 | 26,560 |

A second run the same day, on the same build, added the error stage and
passed all three stages. The `read` error reached the model naming
`start_line` and the three real parameters, and the model then read with
`offset`. The stale patch failed on context, the counter recorded it, and
the model added the intended function with a second patch. This time the
repair stage read files with the shell four times and with `read` once, so
the prompt's advice to use `read` is followed only some of the time.

| Stage | Seconds | Requests | `read` | Shell reads | `wait_command` | `exec_command` | `apply_patch` | Cut outputs | Rejected arguments | Failed patches | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Repair | 79.53 | 10 | 1 | 4 | 1 | 13 | 1 | 2 | 0 | 0 | 18,465 |
| Cold resume and `--since` | 39.29 | 5 | 0 | 0 | 1 | 4 | 1 | 0 | 0 | 0 | 20,324 |
| Cold resume and two errors | 42.03 | 7 | 2 | 0 | 1 | 1 | 2 | 0 | 1 | 1 (context) | 22,535 |

#### Check the checkpoint and the meter

The [checkpoint runner](../../scripts/qualify_skel_deepseek_checkpoint.py)
is the live check for [`skel_checkpoint`](#model-chosen-checkpoints). Its
task is a synthetic
[survey](../../scripts/skel_survey_fixture/survey.py) written for this
check: forty reports of about 2,000 bytes that must be read in order, each
holding the key to the next, in a window set small enough that they do not
fit. The fallback's trigger is 24,000 tokens, so the 15% between an 85%
reading and the fallback holds about five reports. A ticket is printed
once at the start and asked for at the end, along with the first key. The
tool deletes the ticket once shown, and the prompt forbids notes in files,
so both have to survive in the conversation. The prompt never mentions
`checkpoint`. The tool's description and the meter must do that.

The survey stage passes when:

- the model calls `checkpoint` and the view is installed before the
  fallback runs;
- the survey is accepted with the right ticket and first key;
- the turn does not end before that, whatever the reading;
- the meter is on the last result of every step, once;
- no file was written besides the survey's own state.

A cold resume in a new process then asks for the ticket, which only the
summary still holds, and must send about what the last request sent.
Last comes the short [repair](#verify-deepseek-responses) with the setting
on, which never fills the window and must be unharmed by the meter and the
extra declaration. Each stage prints its facts before its verdict: the
reading before each `checkpoint` call and after it, the sections done by
then, the size of each summary and whether it held the ticket and the
first key. Text the model wrote is never printed.

```sh
python3 scripts/qualify_skel_deepseek_checkpoint.py --self-check --binary "$agent"
python3 scripts/qualify_skel_deepseek_checkpoint.py --binary "$agent" --live
```

The self-check is offline. It checks the survey tool, then runs both
stages against the local stand-in for DeepSeek with three scripted models.
One checkpoints at 85% and must pass. One never does, and the run must be
reported as the fallback running first. One stops at 85%, and the run must
be reported as a turn that ended early. A fourth pass runs the survey with
the setting off, where the fallback compacts and the run must pass. The
stand-in sends reasoning with every call, and the view a cold resume sends
must hold it before each call it keeps. `--trigger` changes the window and
`--skip-repair` leaves the repair out.

On 22 December 2026 the survey ran five times on DeepSeek Flash, on a debug
build of `328cadcc9b`, Linux x86-64, SHA-256
`3480b6b4d829f048b0ec8b85ed01454a55c084d1b4c211dfb160cd51a043307e`. Four
runs passed and one did not: the model never called `checkpoint` and the
fallback ran. The short repair ran once, with the first survey, and passed.
The last rows of the [live results](deepseek-live.jsonl) hold the records.

| Run | `checkpoint` calls | Reading before each call | Reports done by then | Summary bytes | Fallback passes | Survey accepted | Cached of input on cold resume |
| ---: | ---: | --- | --- | --- | ---: | --- | --- |
| 1 | 1 | 98% | 23 | 1,789 | 0 | yes | 2,816 of 19,939 |
| 2 | 1 | 95% | 23 | 643 | 0 | yes | 2,816 of 19,005 |
| 3 | 2 | 86%, 83% | 20, 38 | 660, 652 | 0 | yes | 2,816 of 6,146 |
| 4 | 0 | | | | 1 | yes | not run |
| 5 | 1 | 98% | 23 | 1,005 | 0 | yes | 2,816 of 19,940 |

Each survey took 36 to 41 seconds and 44 or 45 requests, with about 93% of
its input tokens cached. The first run's stages:

| Stage | Seconds | Requests | Input tokens | Cached | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Survey | 41.29 | 44 | 564,649 | 525,952 | 23,693 |
| Cold resume | 1.11 | 1 | 19,939 | 2,816 | 19,939 |
| Repair, setting on | 4.01 | 5 | 16,703 | 15,360 | 3,733 |
| Its cold resume | 0.89 | 1 | 4,005 | 3,712 | 4,005 |

- **The model usually calls `checkpoint`, and usually late.** It called
  before the fallback in four runs of five. In three of those it waited
  for a reading of 95% or 98%, one report short of the fallback. In run 4
  it read 94%, 98% and then 102% without calling, and the fallback ran.
  Only run 3 called near the 85% the description then asked for. Five runs are
  too few for a rate.
- **Every summary carried the facts.** All five held the ticket and the
  first key, in 643 to 1,789 bytes. Every survey was accepted with both,
  including run 4, where the fallback's summary carried them. The model
  wrote no files and no turn ended early.
- **The accepted reading is low by the tool declarations.** The result
  reads 7% to 9%, which is Skel's estimate of the new view. The next
  response reports about 20%. The estimate leaves out the declarations,
  about 2,600 tokens here. Against the default trigger of 244,800 that is
  one point.
- **A cold resume after a checkpoint misses the provider's cache.** In all
  four it returned the right ticket, and only the first 2,816 tokens were
  cached, which is the prompt, the declarations and the task. Skel's own
  traces of runs 2, 3 and 5 show that the resumed request repeats the last
  request item for item and adds three, with every other field equal. So
  the provider decides the miss. A resume of a thread with no checkpoint
  hits the cache: the repair's did here, and the ledger task's did on 19
  December. The cost is one uncached request for each cold resume. The
  cause was found later from the traces and fixed, as written up
  [below](#why-a-cold-resume-after-a-checkpoint-misses-the-cache).
- **The short repair was unharmed.** The meter was on all four steps, at
  1% and 2%, and the model did not call `checkpoint`.

The same day five more surveys ran on a build whose description said
"about 70%" in place of "about 85%", SHA-256 beginning `562e8105de740f25`.
That wording was not kept.

| Run | `checkpoint` calls | Reading before each call | Fallback passes | Highest reading | Survey accepted |
| ---: | ---: | --- | ---: | ---: | --- |
| 1 | 0 | | 1 | 101% | yes |
| 2 | 0 | | 1 | 102% | yes |
| 3 | 2 | 69%, 68% | 0 | 69% | yes |
| 4 | 0 | | 1 | 103% | yes |
| 5 | 0 | | 1 | 102% | yes |

One run in five called, against four in five at 85%. Ten runs do not
separate those two rates, but the lower number did not bring the calls
forward. Across both wordings the model did one of two things. In two runs
it called within two points of the number it was given: 86% and 83%, then
69% and 68%. In the other eight it took no notice of the number: it called
on the last step before the fallback in three and never in five. The
description is read once, at the start of the task. The meter is the only
thing in front of the model at each step, and it says nothing about
`checkpoint`.

Last, ten surveys ran with a cue in the meter line: from 85% on it ends
with `Past 85%: call checkpoint.` Five used a description that said "about
70%", SHA-256 beginning `93fc74b40c2904e6`, and five the description as it
then was, "about 85%", beginning `fe8e1e4ac41a09f6`. All ten passed.

| Description says | Cue | Runs | Called before the fallback | Reading before each call | Never called |
| --- | --- | ---: | ---: | --- | ---: |
| about 85% | none | 5 | 4 | 98%, 95%, 98%, and 86% then 83% | 1 |
| about 70% | none | 5 | 1 | 69% then 68% | 4 |
| about 70% | past 85% | 5 | 5 | 84% to 88%, and once 68% | 0 |
| about 85% | past 85% | 5 | 5 | 85% to 88% | 0 |

- **The cue is what the model acts on.** No reading that carried it was
  passed over. Eighteen of the twenty calls came on the first such
  reading, at 85% to 88%. The other two were one run on the 70% wording,
  which called at 84% and at 68% and so never saw the cue. The fallback
  never ran, and all twenty calls were accepted.
- **The number in the description hardly matters.** With the cue in
  place, the 70% wording changed that one run and nothing else.
- **Nothing else changed for the worse.** All twenty summaries held the
  ticket and the first key, in 393 to 1,602 bytes. Every survey was
  accepted, every cold resume returned the ticket, and no turn ended
  early: the cue was never read as a reason to stop.
- **The model no longer chooses the moment.** It writes the summary, and
  the meter says when. What a checkpoint still does that the fallback does
  not is skip the separate summary request. The view it leaves is about
  the size of the fallback's: the first reading the provider's count
  stands behind is about 20% after either.
- **What these runs do not show.** A task with real work in it, or a model
  other than DeepSeek Flash. In these runs the cold resume still missed
  the provider's cache, which was fixed
  [afterwards](#why-a-cold-resume-after-a-checkpoint-misses-the-cache).

Two more surveys then ran on the default window, one with each
description, where the fallback's trigger is 244,800 tokens and the cue
starts near 208,000. `--real-size` sets that up: 70 reports of 120 lines,
about 3,050 tokens each as DeepSeek counts them. Both passed.

| Description says | Seconds | Requests | Reading before the call | Reports done by then | Peak reported input tokens | Summary bytes | Input tokens | Cached |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| about 85% | 90.34 | 74 | 85% | 67 | 208,493 | 1,234 | 7,260,375 | 7,044,608 |
| about 70% | 94.34 | 74 | 85% | 67 | 209,914 | 1,266 | 7,330,452 | 7,114,112 |

- **The cue works at full size.** Each run called `checkpoint` once, on
  the first reading that carried the cue, with about twelve reports of
  room before the fallback. Neither called near 70%.
- **The summary reached back 205,000 tokens.** The ticket was shown at the
  first step. Both summaries held it and the first key, both surveys were
  accepted, and both cold resumes returned the ticket.
- **The cost stayed small.** Each survey sent about 7.3 million input
  tokens, 97% of them cached, for about 6 cents at off-peak prices.
- **The accepted reading was 1%.** At this size the tool declarations it
  leaves out are about one point, as expected.
- **The cold resume missed the cache again:** 2,816 tokens cached of about
  15,950.

After these runs the description was set to "about 80%", five points under
the cue, which stays at 85%. Six surveys then ran on that build, SHA-256
beginning `2d131a269bf9ce7f`, five on the small window and one on the
default one. All six passed.

| Window | Runs | `checkpoint` calls | Reading before each call | Fallback passes | Surveys accepted |
| --- | ---: | ---: | --- | ---: | ---: |
| Trigger of 24,000 | 5 | 10 | 85% to 88% nine times, 81% once | 0 | 5 |
| Default, trigger of 244,800 | 1 | 1 | 85% | 0 | 1 |

Ten of the eleven calls came on the first reading that carried the cue. One
came at 81%, as the description allows. On the default window the model
read 80%, 82%, 83% and 84% without calling and called at 85%. Every summary
held the ticket and the first key, and every cold resume returned the
ticket. That made eighteen runs of eighteen on builds with the cue, across
the three descriptions, and the four after the fix below make twenty-two.
Of their forty calls, thirty-six came on the first reading that carried
the cue and four came before it, at 68%, 81%, 83% and 84%.

On 23 December 2026 the check ran once on macOS 27.3 arm64, on a debug
build of `161863be21` with uncommitted formatting and test changes, SHA-256
`c3d2f8a257cf61898fbfdb4b33ac99775f18749ba7fd7dee63ec2a47c4d8e639`. Every
stage passed.

| Stage | Seconds | Requests | Input tokens | Cached | Peak reported input tokens |
| --- | ---: | ---: | ---: | ---: | ---: |
| Survey | 49.79 | 45 | 513,132 | 474,368 | 21,301 |
| Cold resume | 1.05 | 1 | 8,839 | 8,448 | 8,839 |
| Repair, setting on | 5.85 | 6 | 23,745 | 21,632 | 4,590 |
| Its cold resume | 1.02 | 1 | 5,014 | 4,608 | 5,014 |

The model called `checkpoint` twice, at 88% after 19 reports and at 84%
after 36. The first was the first reading that carried the cue, and the
second came before it. The fallback never ran. The summaries were 1,196 and
868 bytes, and both held the ticket and the first key. The meter was on all
44 steps, and the cold resume kept its cache. This is one run on the small
window. The default window has not been tried on macOS. It makes
twenty-three runs of twenty-three on builds with the cue.

#### Why a cold resume after a checkpoint misses the cache

This is fixed: a kept step now keeps its reasoning, and the resumes at the
end of this section hit the cache. Before the fix, the view kept two steps
with their calls and results and without the
reasoning items the model sent with them. While the turn is open DeepSeek
still counts that reasoning, though the request does not hold it. After
the next user message it does not. So the prompt DeepSeek builds changes
at the first kept call, and its cache, which matches only from the first
token, stops there. This comes from the 22 traced resumes before the fix.

- **Where the cache stops.** In 21 resumes the model had sent reasoning
  with the first kept call, and 2,816 tokens were cached, which is the
  request up to the end of the task. In the one resume where it had sent
  none with that call, 3,584 were cached, which reaches the `checkpoint`
  call, the next call that had reasoning.
- **What goes missing.** The resumed request adds the same three items
  every time, yet DeepSeek's count grew by anything from -29 to 189
  tokens. The growth falls in step with the size of the reasoning sent
  with the two kept calls: about 211 tokens when there was none, less
  one token for each 4.6 bytes of it, with a correlation of -0.96.
- **Reasoning items that are sent are not affected.** A view that held 18
  of them from later steps lost the same amount as one that held none,
  and a thread with no checkpoint resumes with its cache.
- **What DeepSeek documents.** Its
  [Responses guide](https://api-docs.deepseek.com/guides/responses_api/)
  calls the API stateless and says nothing of reasoning that is left
  out. Its [thinking-mode guide](https://api-docs.deepseek.com/guides/thinking_mode/)
  says that with tools the reasoning of every earlier step must be sent
  back, and that Chat Completions answers 400 when it is not. Its
  [cache guide](https://api-docs.deepseek.com/guides/kv_cache/) says a
  hit needs a full match from the first token. So the view leaves out
  something the provider asks for, and the Responses endpoint tolerates
  it. How it still counts the reasoning within a turn is not documented.
- **What it cost.** One request for each cold resume paid the uncached
  price for the view: about 13,000 tokens on the default window here, a
  fifth of a cent.

The checkpoint's view and the summary fallback's view now keep each kept
step behind the reasoning the model sent with it, as an ordinary thread
sends it. Text between the reasoning and the call is not kept. Native
remote compaction is unchanged. Four surveys ran on that build, SHA-256
beginning `c244cf43fafa4343`, and all four passed.

| Window | Input tokens on cold resume | Cached | Cached before the fix |
| --- | ---: | ---: | ---: |
| Trigger of 24,000 | 5,607 | 5,376 | 2,816 |
| Trigger of 24,000 | 5,383 | 5,120 | 2,816 |
| Trigger of 24,000 | 6,734 | 6,400 | 2,816 |
| Default, trigger of 244,800 | 19,505 | 19,200 | 2,816 |

Each resume now adds 220 to 228 tokens to the last request's count, which
is the three new items and nothing lost. The surveys themselves went as
before: seven `checkpoint` calls at readings of 83% to 87%, all accepted,
no fallback pass, and every summary held the ticket and the first key.

The fallback's view was then checked on its own, with `--fallback`, which
turns the setting off so that the fallback compacts the same survey. Two
runs used the build from before the fix, beginning `2d131a269bf9ce7f`, and
two the fixed build. All four passed, each with one fallback pass.

| Build | Input tokens on cold resume | Cached |
| --- | ---: | ---: |
| Before the fix | 17,656 | 17,408 |
| Before the fix | 17,512 | 17,280 |
| Fixed | 16,542 | 16,256 |
| Fixed | 17,816 | 17,536 |

The fallback's view never had the miss, and the fix leaves it that way.
The likely reason is where its summary sits: it is a user message after
the kept step, so to DeepSeek the kept step is in an earlier turn from the
first request on, and the resume changes nothing about it. Only a
checkpoint view, whose summary is inside a call, left its kept steps in
the open turn. The fallback's view still gains the reasoning DeepSeek's
guide asks for.

`--runs N` repeats the survey with one key prompt. `--trace DIR` keeps
Skel's own trace of each run, which holds the requests it sent and the
model's text, and checks that the key is not in it. `--binary` and `--note`
can be repeated to compare builds under one key prompt. `--real-size` uses
the default window with the larger survey, `--then-real-size` adds one such
run after the others, and `--stage-timeout` allows a stage more than its
900 seconds. `--fallback` runs the survey with the setting off.

## Check a ChatGPT subscription

**This route is experimental.** It passed its live suite on macOS on
15 December 2026. The subscription used for testing has since ended, so
the route is covered by offline fixtures only and has never run on Linux.

The `chatgpt` provider uses OpenAI’s [open-source Sign in with ChatGPT
flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in).
Skel registers under its own name. If you used the preview device-code
login, sign in once in your browser. Skel leaves the old
`chatgpt-auth/auth.json`, other profiles and stock Codex alone. It cannot
reuse the old grant.

Use a private Skel home outside the checkout. Unset `OPENAI_API_KEY`,
`CODEX_API_KEY`, `CODEX_ACCESS_TOKEN`, workload identity settings and
endpoint overrides, including any in the Skel home’s `.env`. No model
configuration is needed for login. Local login and network restrictions apply.
A policy requiring a specific workspace ID blocks this flow because the
open-source grant does not expose a comparable workspace ID.

```sh
"$agent" --profile chatgpt login
"$agent" --profile chatgpt login status
"$agent" --profile chatgpt login verify
```

Choose the account and workspace in your system browser. Review Skel’s
request for ChatGPT plan access. The browser returns to a temporary
listener on `127.0.0.1`. Keep browser links and callback URLs private.
Skel validates the signed ID token and checks the plan permission granted
by the token endpoint. Signing in can succeed with plan usage disabled.

- `login status` lists local account labels and marks the selected one
  with `*`. It checks saved authorization and expiry offline.
- `login --account work` registers a separate account or workspace under
  the label `work`, or reauthorizes the saved registration. A successful
  sign-in selects that label. Use `login --account work --consent` to
  request plan permission again after declining it.
- `login verify` renews a token near expiry and checks access to
  [the public model catalog](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference).
  It uses the selected grant for `GET https://api.openai.com/v1/models`.
  It sends no prompts and never falls back to a key.
- `"$agent" --profile chatgpt logout` attempts remote revocation and clears
  the selected account’s local tokens. Add `--account work` to target a
  label. If revocation cannot be confirmed, or the login has no refresh token
  to revoke, Skel says so. Then disconnect Skel in ChatGPT Settings.

Skel stores a stable host ID, registrations and tokens in
`$SKEL_HOME/chatgpt-auth/siwc.json` (default `~/.skel/chatgpt-auth/siwc.json`).
It locks the store during updates and replaces the file atomically with
owner-only permissions. [Sign-out retains the registration and host ID](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions)
for future sign-ins. Do not copy this file to another machine.

**`login verify` exits 1 even after a successful browser billing check.**
The catalog confirms plan access. It does not report the saved spending
controls. Skel requires separate confirmation before accepting a prompt.

### Check spending controls on a personal plan

For the account used to sign in to Skel, open
[ChatGPT Settings → Usage](https://chatgpt.com/settings/usage). Under
**Connected App Limits**, confirm that Skel can use plan limits and
read its saved weekly limit.
Check the separate preference for allowing apps to use credits after
included usage runs out.

- A weekly limit below 100% prevents Skel from using credits.
- At 100%, verify that app credit use is explicitly off. If the preference
  is on or unavailable, leave billing unverified.
- A zero credit balance or disabled automatic purchases alone cannot
  establish that credit spending is disabled.

These [OpenAI spending controls](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites)
apply to personal plans. Business workspaces have separate permissions.
Recheck the selected account and saved settings before a live run.
Skel does not store a browser check as authorization for future requests.

### Run with ChatGPT

Use this route only for projects approved for hosted processing. Skel
sends the conversation, instructions, tool schemas and results to OpenAI.
Install [chatgpt.config.toml](chatgpt.config.toml) in your Skel home and
start in the repository root so the sandbox can read project instructions.
The example uses `gpt-5.6-luna` at low effort, reads the workspace and
asks before editing. Choose a visible model from `login verify` if needed.
Skel knows a ChatGPT profile by `model_provider = "chatgpt"`, not by its file's name, so
you can have several, each with its own model. One login serves them all.
A policy that exposes the ChatGPT credentials to tools is rejected.

After [checking spending controls](#check-spending-controls-on-a-personal-plan),
pass the active label from `login status` on each launch. This flag confirms
you verified included-only usage for that account. It cannot change or
monitor the settings. Stop and recheck if the account or controls change.

```sh
cp -n docs/skel/chatgpt.config.toml "${SKEL_HOME:-$HOME/.skel}/chatgpt.config.toml"
"$agent" --profile chatgpt --verified-chatgpt-account default
"$agent" --profile chatgpt --verified-chatgpt-account default exec "Read counter.py and explain increment"
"$agent" --profile chatgpt --verified-chatgpt-account default resume THREAD_ID
```

Skel checks the model against the selected grant on each launch. It
streams `POST https://api.openai.com/v1/responses` with `store=false`
and local history. It disables redirects, automatic retries and key
fallback. If the plan or app reaches a limit, check Usage before resuming.
Launch refreshes a token with less than 15 minutes left. During the
session Skel gets its bearer by rerunning itself as the hidden
`skel --profile chatgpt session-token --account LABEL` command, which
prints the saved token, refreshing it first under the credential lock when
less than 15 minutes are left. The session reruns it every 5 minutes and
once after a 401, then retries that request once. A second 401 ends the
turn. Concurrent requests and processes wait for the lock and reuse one
refresh, so the single-use refresh token is spent once. A 401 for a token
the server revoked early is not repaired until it nears expiry; sign in
again. Resume requires the same
registration, subject, account label, model, working directory and tool
policy. A legacy thread without a route cannot be resumed here.

Run [the TLS fixtures](../../scripts/verify_skel_chatgpt.py) offline with
`python3 scripts/verify_skel_chatgpt.py --binary "$agent"`. For the live
suite, use a signed-in test home with no existing `chatgpt.config.toml`
and append `--live --verified-chatgpt-account default` after verifying the
account. The suite creates and removes a temporary profile, keeps local
sessions and consumes included usage. It never overwrites an existing profile.

## Use Claude Code

**Experimental since 16 December 2026**, and not supported in a release. The
route was rebuilt on 25 December 2026 to keep one Claude Code process for a whole
conversation. That version passed its offline checks on Linux, also with the real
CLI against a model server on the same machine. One live repair and cold resume
passed there on Sonnet 5.6, on a Team seat with usage credits off.

This opt-in hosted route sends instructions, transcript, tool schemas and tool
results to Claude via the official CLI. Only use it with projects approved for
hosted processing. It requires the native Claude Code 2.1.355 installation,
a Claude.ai login on any plan and a Claude model by its full name, such as
`claude-haiku-5-5`, `claude-sonnet-5-6` or `claude-opus-5-6`. **First check in Claude's
settings, under Usage, that usage credits are off**: `--verified-credits-disabled` says
that you did. A later Claude Code may be installed beside that version. Provider keys and
proxies in your environment are no obstacle, as Claude Code never gets them.
The example names Haiku. Models run at medium effort unless
`model_reasoning_effort` in the profile, or `/effort`, says `low` or `high`.
Login and refresh stay with Claude Code. The [probe report](claude-probe.md)
describes the billing and isolation checks.

Place [claude.config.toml](claude.config.toml) in the Skel home as
`claude.config.toml`. Keep the workspace read-only and on-request defaults for
interactive approval. Claude Code keeps its login in `~/.claude` and
`~/.claude.json` on Linux, so Skel rejects a filesystem policy that lets
tools read them, or `CLAUDE_CONFIG_DIR` when set. Start in a project, not in
your home directory itself. The example selects the built-in catalog. Remove any inherited
`model_catalog_json` or Responses-only settings from this profile.
Skel knows a Claude profile by `model_provider = "claude_code"`, not by its file's name.
For a second model, copy the file as, say, `opus.config.toml`, change `model` and use
`--profile opus`. Every such profile needs the flag below and gets the same checks.
The `chat` setting selects the ordered text and tool projection. The
`claude-code://team` marker cannot serve HTTP requests.

**Before every launch**, look at the seat's usage page and check that usage credits
are off. The flag says that you did. Skel [checks again](#never-spend-claude-credits)
by itself. Without the flag, use the offline fixtures below.

```sh
"$agent" --profile claude --verified-credits-disabled
"$agent" exec --profile claude --verified-credits-disabled "Read counter.py and explain increment"
"$agent" resume --profile claude --verified-credits-disabled THREAD_ID
```

Skel requires the original account, organization, policy and model for resume. A session
goes on after Skel moves to another Claude Code version. Skel stores a fingerprint instead
of the email and organization ID. Legacy confirmation cannot override this check. Provider
keys, proxy variables or a changed managed plugin inventory block the run, and the message
names the variables. Resolve the cause before explicitly resuming. No automatic model or credential fallback
is available.

### Who does what

Claude Code acts as a streaming model. It logs in, sends the requests and holds the
live conversation. Skel keeps the turn loop, the tools, approvals, the sandbox,
compaction and the saved history.

- **Prompt.** Skel's own replaces Claude Code's. Claude Code still adds a billing line,
  a line that calls the model a Claude agent, and a note on the environment and date.
- **Tools.** Claude Code's own are off. Skel's go to it under their own names, over the
  process's input and output, so no port is opened. A call stays open while Skel asks
  for approval and runs it.
- **Wrong calls.** Skel checks every call of an answer against its tool before any runs:
  the arguments it takes and their types, and for `apply_patch` that the patch parses.
  If one is wrong, none runs. Each gets an error that says what is wrong, and Claude
  answers again in the same turn. The person sees both answers' text and only the second
  one's calls, and Skel's history holds only those. After two answers sent back in one
  step, a third wrong one ends the turn.
- **Thoughts.** Skel asks Claude Code for summaries of what the model thinks. They show
  as they are written and stay in the transcript, folded. Skel saves them with the
  session for the person and sends them to no model: Claude Code keeps its own copy
  while its process lives, and a new process starts without them. A thought that
  comes after an answer's text has begun is not shown.
- **Effort.** Low, medium or high, as an argument to Claude Code. A change starts another
  process, which has no prompt cache. Claude Code also takes `xhigh` and `max`, which
  only some models do, so Skel does not offer them.
- **History.** A second prompt, or a message sent while a command runs, goes to the same
  process. After a stop, a rollback, a compaction or a resume Skel starts another and
  gives it the saved conversation as data. The new process has no prompt cache.
- **Project files.** The process runs in the project folder. It loads no settings, hooks,
  servers or `CLAUDE.md` from there, and does not read a file that a message names with `@`.
- **Name.** Requests carry the name `skel` in `CLAUDE_CODE_ENTRYPOINT`. Anthropic has not
  said whether a program may set its own. `SKEL_CLAUDE_LABEL=off` leaves Claude Code's name
  for print mode, `sdk-cli`. Skel offers no other name.

Skel gives a conversation on this route 976,000 tokens with most models, and replaces its
older part from 878,400. That is what Claude Code 2.1.355 takes before it calls the next prompt
too long: the window of 1,000,000 that it has for Haiku 5.5 and Sonnet 5.6, less the 24,000 it keeps
back for the answer. If Claude Code or Anthropic still calls a conversation too long,
Skel shortens it and asks again, as on the other routes. Opus, Sonnet and Fable from 4.8 on
went on after 800,000 in the same offline check. Sonnet 4.6, Haiku 4.5 and models that Skel
does not know get 176,000. Until 26 December 2026 the
route had 65,536 tokens and a limit of 256 KiB, from when a process answered once, and
Skel set `CLAUDE_CODE_DISABLE_1M_CONTEXT`, with which Claude Code takes 176,000. A long
conversation uses up the plan's limit faster. Whether a plan is charged for the
part above 200,000 tokens [is not known](#never-spend-claude-credits).

A preflight command has ten seconds, and an
answer may be silent for two minutes. Text shows as it comes, but Skel checks the whole
answer before a call can run. Anything unexpected ends the process and the turn: another
model or login, a retry, a compaction, a hook or a cut-off answer. So does a call to a
tool that does not exist, or one whose arguments are not JSON. Claude Code answers those
itself and asks the model again before Skel has read what paid for the first answer.

The message that ends a turn says which it was and what to do: the plan's limit with the
time until it resets, an overloaded API, a conversation too long for the model, a login
that was rejected, another version of Claude Code, and so on.
The trace records `claude_code_session`. Haiku Low is reserved for
[plumbing checks](claude-probe.md#reproduce).

### Never spend Claude credits

What the plan includes is used up as with any Claude Code session. These are the ways
in which Claude Code could charge for more, and what Skel does about each.

| What could cost money | What Skel does |
| --- | --- |
| [Usage credits](https://code.claude.com/docs/en/costs#add-usage-credits-to-your-subscription) carry on when the plan's limit is reached. | Before every prompt it asks Claude Code for the seat's usage page, which starts no model. If the page says that credits are on or can pay, or something that Skel does not know, it sends nothing. Claude Code answers from its own copy of the page, so a change at the account can take minutes to show, and it often has no copy. A missing page does not hold a prompt back, unless a prompt of the session already failed over credits or billing. |
| Credits are turned on in the middle of a turn. | It reads what paid for each answer before a call can run. Any sign of credits ends the turn. One answer may have been charged by then, and so may one that is stopped before the report. |
| An API key takes [precedence over the login](https://code.claude.com/docs/en/authentication#authentication-precedence). | It starts Claude Code without your environment, so no provider key or proxy reaches it, ignores keys and helpers in settings files, and checks which login the process uses. |
| A [model](https://code.claude.com/docs/en/model-config#fable-and-usage-credits) or [fast mode](https://code.claude.com/docs/en/fast-mode) that is billed to credits. In print mode Claude Code does not ask first. | It takes the model you name, and turns off fast mode and model fallbacks. With credits off, a model that needs them is refused. |
| A long conversation. Models run with their whole window of 1,000,000 tokens since 26 December 2026, and it is not known whether a plan is charged for the part above 200,000. | Nothing of its own. The two rows on usage credits apply: with credits off nothing is sent, and credits that Claude Code reports as in use end the turn. |
| Another plan, which may have no included usage. | It takes any plan. Check yourself that credits are off. |

**The sure way is the account itself.** With usage credits off, a request over the limit
is refused, whatever a program does. On a Team plan an owner turns them off under
**Organization settings → Usage**.

Users have [measured](https://github.com/anthropics/claude-code/issues/97074) that print
mode uses up the five-hour limit faster than the terminal interface. Anthropic has not
explained it. This costs time, not money, as long as credits are off.

### Check it offline

The [Claude verifier](../../scripts/verify_skel_claude.py) defaults to a
fixture-only build. This build cannot start the installed Claude CLI.
Copy it before rebuilding the regular binary.

```sh
(cd codex-rs && cargo build --locked -p skel --features claude-fixtures)
cp codex-rs/target/debug/skel codex-rs/target/debug/skel-fixture
python3 scripts/verify_skel_claude.py --binary codex-rs/target/debug/skel-fixture
(cd codex-rs && cargo build --locked -p skel)
```

The same build can run the real CLI with a dummy key, an empty home and a
[model server on this machine](../../scripts/verify_skel_claude_cli.py). It checks what
Claude Code sends and that nothing in the project reaches it: the effort, the request
for summaries of thoughts, and Skel's error for a wrong call as that call's result. Run
it when the pinned version changes.

```sh
python3 scripts/verify_skel_claude_cli.py --binary codex-rs/target/debug/skel-fixture \
  --cli ~/.local/share/claude/versions/2.1.355
```

After verifying the seat, use the regular binary with
`python3 scripts/verify_skel_claude.py --binary "$agent" --live --verified-credits-disabled`
for two synthetic repairs. Add `--model claude-sonnet-5-6` for Sonnet, and `--case ok`
for the first repair alone. The batch case grants workspace writes in a disposable
checkout, then verifies a cold resume. The terminal case approves only the
expected one-line patch. Both cases consume included subscription usage.

## Use Unsloth Studio

Open Studio and load a local GGUF model. Start with
[Qwen3.5-4B](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF)
at `Q4_K_M` with one slot and a 16,384-token context. In **Settings → API Access**,
create a dedicated Studio inference key. Studio manages the model and
[serves the Responses API](https://github.com/unslothai/unsloth/discussions/5285).
Leave Studio running. A separate server and the stock Codex launcher are
unnecessary.

Copy the [example profile](studio.config.toml) once from the repository root.
Match the model ID and port to the values Studio displays. Keep the key out of TOML and shell startup files.
Skel unsets every provider key it knows, and each one that a profile names, once a
command's shell has started, but a command that may read a startup file can still
print the key from it.

```sh
mkdir -p -m 700 "${SKEL_HOME:-$HOME/.skel}"
cp -n docs/skel/studio.config.toml "${SKEL_HOME:-$HOME/.skel}/studio.config.toml"
```

Run the read-only test from the repository root. It prompts for the Studio
key without echoing it, or reads `UNSLOTH_STUDIO_AUTH_TOKEN` if already set.

```sh
python3 scripts/smoke_studio.py
```

Use `--binary PATH` to select another thin build. The test creates a random
value in a temporary file and asks the model to read it with `exec_command`.
It requires a successful command, the value in the answer and a completed
turn. It does not submit project files or switch to stock Codex.

The host keeps the key that `env_key` names out of shell tool environments. A missing key stops startup.
If Studio returns HTTP 401, check the key and the selected Studio instance.
The verifier tests this profile with a simulated endpoint and synthetic key.
Qwen3.5-4B has passed on llama.cpp but has not yet run through Studio. The
[live Studio results](baseline/nanbeige.md#results) used Nanbeige and cover
the read, repair and restart checks, including a stock timeout and retry.

### Read test on Linux

On 16 December 2026, Qwen4-35B-A3B passed the read-only test above through
Studio on native x86-64 Linux. In a separate interactive session, it used
shell commands to answer two questions about this repository. The main points
of both answers matched the files.

| Item | Value |
| --- | --- |
| Machine | CachyOS, Linux 7.3.9-1-cachyos, Ryzen 9 9950X3D2, 30 GiB of memory, Radeon RX 7900 XTX with 24 GB |
| Skel | `dev-small` build made after `b7675d4add`, the last Rust change, SHA-256 `b947e1ee3676de783606063ade7a35692e54b156114415f775f97dc3ab5112c5` |
| Server | Unsloth 2026.12.9 with its ROCm build of llama.cpp, `b13171-cf15641df` |
| Model | [Qwen4-35B-A3B at UD-IQ3_XXS](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/tree/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-IQ3_XXS), 28,735,222,048 bytes in two files, plus a 15,360,344,256-byte engram file |
| Studio settings | 96,000-token context shared by four slots, reasoning on |
| Profile | The [example](studio.config.toml) with this model's ID, a 65,536-token window and compaction at 49,152 |

The SHA-256 of each model file matched its download ID. All 42 layers ran on
the GPU, using about 21 of its 24 GB, and the engram file stayed in system
memory. Skel warned that it had no metadata for the model and used its
fallback settings.

This covers reading only. Repair, resume, compaction and the
[pinned device trial](device-qwen.md#reproduce) have not run with this model
or through Studio on Linux. No JSONL record was saved.

## Verify without a model

Run the offline checks that cover Skel from the repository root with

```sh
python3 scripts/test_skel.py
```

It [checks the links](../../scripts/check_links.py) in these documents, builds Skel, runs the
fixture scripts below, then tests the changed crates
and the Core library. `just test-skel` does the same. Later checks still run
after a failure, and the exit code is 1 if any failed. Use `--fixtures`,
`--crates` or `--core` for one part, `--rust` for the last two, or
`--binary "$agent"` to check an existing build with the fixtures. No check
contacts a model or an account. Cargo may download locked crates unless you pass
`--offline`. On an M4 Mac it takes about 15 minutes, mostly compilation and the
recovery suite. It leaves out the stock comparison, timing probes, live trials
and Core's integration tests. Run those tests with `--integration`, which first
builds the helper programs they start. Plain `cargo test -p codex-core` does
not build them, so tests that need them fail.

The tests use Python 3.11+, Git, a POSIX shell, a PTY and a loopback listener.
The hosted Responses, Chat and recovery verifiers also need the OpenSSL CLI with `req -addext` support.
The recovery and startup verifiers each compile a test-only shared library with `cc`. On Linux,
use a dynamically linked Skel build, bubblewrap with user namespaces, and
a readable `/proc` with task children and `NSpid` for the interrupt checks.
Run them from the repository root. Set `stock` to a pinned binary or use
`stock=$(command -v codex)` for a separate installed-CLI comparison.

```sh
python3 scripts/verify_skel.py --cli stock --binary "$stock"
python3 scripts/verify_skel.py --cli skel --binary "$agent"
python3 scripts/verify_skel.py --cli skel --binary "$agent" --case startup
python3 scripts/verify_skel_tui.py --binary "$agent"
python3 scripts/verify_skel_detach.py --binary "$agent"
python3 scripts/verify_skel_ssh.py --binary "$agent"
python3 scripts/verify_agent_routes.py --binary "$agent"
python3 scripts/verify_skel_chat.py --binary "$agent"
python3 scripts/verify_skel_hosted_responses.py --binary "$agent"
python3 scripts/verify_skel_recovery.py --binary "$agent"
python3 scripts/probe_agent_profile.py --cli stock --binary "$stock" --timing-pairs 3
python3 scripts/probe_agent_profile.py --cli skel --binary "$agent" --timing-pairs 3
python3 scripts/agent_dependency_graph.py skel
```

Use the current Phase 4 build for the route and Chat checks. The route verifier counts
requests on both the model and proxy listeners, including unexpected paths
and upgrade attempts. The Chat verifier runs shared cases over device HTTP
and hosted HTTPS, plus route-specific checks. A loopback CONNECT listener terminates TLS for
`chat.fixture.invalid` with a temporary certificate. It never forwards traffic.
The verifier checks rejection of an untrusted certificate before sending
credentials. It also checks the bearer header, shell environment, interleaved calls,
verified patch, paginated reads, usage and fresh-process resume. It checks that malformed
or truncated batches start no tools and that retries respect server backoff
and the configured attempt limit. On the device route a scripted model loops
past a small window while reporting usage only on request. The turn must
compact before the window fills. Both device protocols also check that
workspace-write refuses a write above the working directory and a write to
the Git index. Those cases grant the working directory alone, because the
default policy also allows the temporary directories and Linux puts the
fixture checkout under `/tmp`. Each first proves that a write inside the
working directory succeeds, then judges the denial by exit status, files and
the index. The error text differs between macOS and Linux. The Responses
verifier also checks that both event types report the blocked command, and
`blocked-prompt` checks that the interactive prompt shows it. The Responses
verifier separately checks that the default policy lets a command write to
its temporary directory.

The verifier creates fresh repositories with root and nested instructions, a
tracked dirty file, a failing Python test and an optional unwanted MCP server.
The scripted model sends the patch through the shell tool. Core intercepts
and verifies it. The external verifier compares the complete worktree outside
`.git` against the expected bytes, file types, link targets and executable
bits before executing the test independently. It does not follow links.
It checks the exit status, tool results, restored history and child PID.
It never puts the verifier or reference solution in the test checkout.
The PTY case answers three scripted, fixture-specific approvals. Only run
the harness against binaries you trust.

### Linux CI

The [Linux workflow](../../.github/workflows/skel-linux.yml) runs on GitHub's
x86-64 Ubuntu 24.04 runners. Every pull request and push to `main` runs the
suite above, unless only `.md` files at the root or in `docs` changed. Its three
parts run at the same time, each on a machine of its own:

- **Fixtures**, then the [build report](release.md#build-report).
- **Changed crates**, then [check_linux_sandbox.py](../../scripts/check_linux_sandbox.py),
  which fails if a sandbox test skipped itself unexpectedly.
- **Core library**, then the [schemas](release.md#schemas), which fail if
  regenerating them changes a checked-in file.

**Links in the documents** are checked on every pull request, also one that changes only
prose.

**Core integration tests** run beside them, on a pull request that changes Core or a
crate below it, and on `main`. They notice changes to how Core runs turns, stops and
approvals that the suite does not.

The workflow starts for every pull request, and
[ci_changes.py](../../scripts/ci_changes.py) decides which tests have to run.
**CI result** is the check to require before a merge. It passes when every test job
did, or was skipped because nothing in the change matters to it. Do not require the
test jobs themselves: GitHub takes a skipped job for one that passed.

Tests for Windows Subsystem for Linux (WSL) may skip. So may
`packaged_bwrap_rejects_tampering`, which needs a build with a bundled
bubblewrap and its digest in `CODEX_BWRAP_SHA256`. This workflow has no such
build, so it never runs that test. The summary lists every skip. One test needs
root, so the script runs it again with sudo.

The build report is in each run's summary: the packages Skel reaches against
the recorded list, and the startup time and memory of the suite's build. A
difference in the list is a warning, not a failure.

The [release workflow](../../.github/workflows/release-linux.yml) is started by hand.
It builds the release binary, records its SHA-256, [packs it](release.md#package) as the run's `skel-linux-x86_64`
artifact, runs the fixtures against it and runs Skel's release tests. That is
the build Phase 4 qualifies. Its report adds the cold build time, a rebuild
after touching one file, and the sizes of the binary and the archive. The run
summary lists the commit, distribution, kernel, toolchain and bubblewrap
version.

```sh
gh workflow run release-linux.yml --repo ngocdha/Skel
```

To run all tests on any branch, without a pull request:

```sh
gh workflow run skel-linux.yml --repo ngocdha/Skel --ref my-branch
```

A test that waits a fixed time for a shell passes on a quiet machine and fails now and
then on a busy runner. To find such tests at once, run them where every shell starts a
second late:

```sh
python3 scripts/with_slow_shell.py python3 scripts/test_skel.py --integration
```

What also fails with `--delay 0` has another cause. A failure is not always the test's
fault, so read it before raising a wait. This is for now and then, not for CI.

The [setup action](../../.github/actions/setup-skel-linux/action.yml) lifts
Ubuntu's AppArmor limit on user namespaces, which bubblewrap needs, and opens
`/dev/net/tun`. Claude runs against its fixture only. No job has a secret or
contacts a model.

## Phase 4 qualification

The initial 14 December 2026 offline checks used isolated homes, synthetic credentials
and the [offline direct-tool build](baseline/README.md#reproduce-the-build)
on macOS 27.2.1 arm64 with Rust 1.100.1. The debug build used the working
tree based on `420c4962bb`. Its SHA-256 was
`bd17951e97eb9c786adac9c025e8609e6cb513c7041cd9ddb12047fe7289f3e0`.

| Route | Local evidence | Live qualification |
| --- | --- | --- |
| Device Responses | 12 recovery cases passed. Legacy confirmation and crash checks passed. A crash after a write left one marker. Resume refused the unfinished call. | [Local Nanbeige](device-nanbeige.md) passed read, repair and cold resume on macOS arm64, including three repeats under build pressure. [Qwen3.5-4B](device-qwen.md) passed ten trials on two server builds, then [five more](device-qwen.md#repeat-on-the-phase-4-code) on the Phase 4 code. |
| Device Chat | 13 recovery cases passed, including the local size estimate. Partial groups and a switch to Responses stopped before dispatch. | [Local Nanbeige](device-nanbeige.md) passed scoped read, repair and cold resume, including three repeats under build pressure. A write-enabled inspection failed when the model made an unrequested edit inside the workspace. [Qwen3.5-4B](device-qwen.md) passed ten trials on two server builds, then [four more](device-qwen.md#repeat-on-the-phase-4-code) on the Phase 4 code, and made no unrequested edits. |
| Hosted Chat | 13 recovery cases passed over loopback TLS. Partial groups and a changed host stopped before a proxy connection. | Pending |
| Hosted Responses | Five [loopback TLS cases](../../scripts/verify_skel_hosted_responses.py) passed, including HTTP fallback after a rejected upgrade, repair and cold resume with a rotated synthetic key. | Pending |
| Custom hosted Responses | Seven [loopback TLS cases](../../scripts/verify_skel_custom_responses.py), four verifier cases and 23 [recovery cases](../../scripts/verify_skel_recovery.py) passed, including interrupted writes and a torn checkpoint. | [DeepSeek Flash](#verify-deepseek-responses) passed default and zero-temperature probes, a verified repair, [post-turn compaction and cold resume](#check-compaction-and-resume), and [again](#repeat-on-the-phase-4-code) on the Phase 4 code. With Skel's prompt and tools it passed a [multi-step task](#run-the-multi-step-task), two cold resumes and a returned argument error and patch failure on Linux. Crash tests used loopback only. |
| Claude Code | 40 [fixture cases](../../scripts/verify_skel_claude.py) passed on Linux, including rejected credentials, usage credits, duplicate calls, calls sent back for a wrong argument, a chosen effort, a thought shown and reopened, quota recovery, denial, steering, compaction, and child cancellation by Ctrl-C or SIGTERM. The [real CLI](../../scripts/verify_skel_claude_cli.py) passed a repair and resume against a local model server at each effort, with thoughts saved and two calls sent back. | [Haiku Medium](claude-probe.md#haiku-verification) passed interactive and unattended repairs on macOS arm64, before the route was rebuilt. Since then Sonnet 5.6 passed one unattended repair and resume on Linux. [No more live runs are planned](../../skel-history.md#subscription-only-qualification). |
| ChatGPT subscription | [Browser callback](../../codex-rs/skel/src/chatgpt/browser.rs), [signed-token and refresh tests](../../codex-rs/skel/src/chatgpt_tests.rs) and [credential isolation](../../scripts/verify_agent_routes.py) passed on macOS arm64. | Open-source sign-in and public catalog access passed. [Automated browser spending check](#check-spending-controls-on-a-personal-plan) passed on macOS for one Plus account. Batch and interactive repairs, cold resume, denial and interruption passed on macOS arm64. Direct CLI access to billing settings, live refresh and sign-out qualification, and native Linux checks remain open. |

On 15 December, Skel registered with OpenAI’s open-source browser flow
on macOS 27.2.1 arm64. The locked Rust 1.100.1 debug build based on
`06425334af` used `CARGO_PROFILE_DEV_DEBUG=0` and had SHA-256
`5bd5f21164d423f4fafa40ebc694c69f727a0853dc9484cbc52d763a27eb5bc4`.
Separate CLI processes reused the registration. Status reported an
unexpired token with `chatgpt.tokens.use.direct`. The public catalog
returned nine visible models. Verification stopped before inference with
exit 1. The account stayed signed in. No prompt, tool call or model
generation was part of the check.

On 15 December 2026, the account holder confirmed a saved weekly Skel
limit of 100% and app credit use **off** for the personal Plus account
used for Skel sign-in. This passed the manual pre-inference check for
that account at that time. The catalog recheck again returned nine models.
The separate Codex usage view showed available included usage and zero
credits before and after the check. That view cannot identify the Skel
registration or establish its spending controls. No settings changed.

At 13:32 UTC+7 on 15 December 2026, a read-only automated check of
ChatGPT Settings → Usage independently confirmed the Plus account’s
saved controls. Connected App Limits showed one Skel entry, plan use
enabled and a 100% limit. The switch allowing apps to use credits after
plan exhaustion was explicitly off. Save was disabled. Automatic reload
was off, the balance was zero and both usage windows had allowance left.
The credit switch established the spending restriction.

This result applies to the displayed account at the time of the check.
The page showed the app name without an OAuth client ID. The CLI again
listed nine visible models and exited 1 because it could not verify the
controls for its registration. No settings changed and Skel sent no
inference request during that check.

On 15 December 2026 the [live suite](../../scripts/verify_skel_chatgpt.py)
passed on macOS 27.2.1 arm64 with the open-source grant, a fresh browser
check and `gpt-5.6-luna` at low effort. Both batch and interactive approval
changed only the expected subtraction in `counter.py`. The host verified
the failing test before each repair, the exact patch, passing test and
preserved user edits. Cold resume made no second write. Denial and
interruption at approval left the original files intact. Each session
recorded one read and one patch proposal with matching outcomes.

The browser showed plan access enabled at 100%, app credits and automatic
reload off, zero balance and no credit usage recorded before and after.
The shared five-hour allowance went from 92% to 89% remaining and the
weekly allowance from 27% to 26%. Other activity counts toward both.
No additional spend was observed. The CLI relies on the operator for
the spending check and never treats the catalog as billing evidence.

After the live run, the CLI added a check for profile-level login and
workspace restrictions. The rebuilt Skel and provider suites passed
68 tests on macOS. Loopback TLS covered repair, quota and cold resume,
rejected credentials, denied access, redirects and service failure.
Each failed inference made one POST. Changing the registration or tool
policy blocked replay. A synthetic credential scan covered files in the
test home outside the credential store. The route fingerprint ignores
the per-process read-only helper directory while preserving the actual
sandbox permissions.

All 19 Skel tests and the route suite passed. Loopback fixtures covered
state and PKCE, client ID reuse, signed identity, changed accounts, lost
permissions, rotating credentials, revocation, redirects and rate limits.
Separate CLI processes rejected linked credentials, ignored the earlier
device-code file and preserved synthetic stock credentials and sessions.
The earlier device-code usage snapshot applies only to that retired flow.

On 15 December, the working tree based on `48e041cf8d` passed all 59
[recovery cases](tool-journal-review.md#verification) on Linux ARM64 and macOS
ARM64. All 58 Chat cases passed on macOS, including eight-call batches and
rejection of an invalid fifth call on both routes. Use `--case wide-batch`
or `--case wide-batch-invalid` with the Chat verifier to isolate those checks.
These tests used local fixtures only.

The follow-up build based on `5edd314b4b` passed 77 local recovery cases
on macOS arm64. The added 18 hosted Responses cases cover native compaction,
cold resume, faults and approvals over loopback TLS. The [journal review](tool-journal-review.md#verification)
records the failure before the fix and the passing build hash.

On 15 December, the build based on `34343e8be0` passed 88 recovery cases
on macOS arm64. The [journal review](tool-journal-review.md#verification)
records the timeout fix and the retry limits observed after two writes.

On 15 December, the working tree based on `df5fd7e866` passed 92 recovery
cases with `--standalone` on macOS 27.2.1 arm64. Device Responses passed 23,
device Chat and hosted Chat passed 24 each, and hosted Responses passed 21.
The locked Rust 1.100.1 debug build used `CARGO_PROFILE_DEV_DEBUG=0`. Its SHA-256
was `dbdd7446b9577ba705bb3813147609e16ba0d822fdc4c3784bbaab5eda319c0f`.
The 28 approval and interrupt cases passed again after moving their launch
directory outside the project. These runs used loopback fixtures only.
The [closing run](#failure-matrix) repeated them on native x86-64 GNU/Linux
with a development build, and the [Phase 4 control](#phase-4-control) with a
release build.

On 16 December, the working tree based on `9f7dfb35f0`, including the context
reset fix, ran `python3 scripts/test_skel.py --offline` on Linux ARM64. All
eight fixture scripts passed, including Claude Code and `context-reset` on all
five routes. The Core library tests and every other listed crate passed,
except two `codex-linux-sandbox` integration tests:
`unsupported_system_bwrap_falls_back_to_bundled_bwrap` and
`root_metadata_symlinks_cannot_reopen_approved_denials`. Both use the system
bubblewrap as a stand-in for the bundled one and need its `--argv0` option,
added in 0.9.0. Debian 12 ships 0.8.0. Both passed with
[the repository's bubblewrap](../../codex-rs/bwrap/build.rs), the second only
as root in the container, since it skips itself for an unprivileged user.
Skel handles 0.8.0 through its own compatibility path.

That run used Debian 12, Rust 1.100.1 and glibc 2.36 on Docker Desktop's Linux
7.0.14-linuxkit, as an unprivileged user with no capabilities or network.
Bubblewrap needs two Docker options there: `--security-opt seccomp=unconfined`
for user namespaces and `--security-opt systempaths=unconfined` to mount
`/proc`. Add `--device /dev/net/tun`, or three transparent TCP tests skip
themselves and still count as passed. They passed with it. With 7.7 GB of
memory, set `CARGO_BUILD_JOBS=1` and link Core's test binary with the
toolchain's `rust-lld`. GNU ld ran out of memory. This run doesn't replace the
native x86-64 check.

A rehearsal of the [Linux CI](#linux-ci) suite job passed the same day in an
Ubuntu 24.04 ARM64 container with bubblewrap 0.9.0 and an empty build folder.
All 12 steps of `test_skel.py` passed, including the two tests above. Of the
sandbox tests that never ran, only one for WSL said so. The script missed those
that skipped without a message: the other WSL tests and
`packaged_bwrap_rejects_tampering`.

The same job then passed on GitHub's native x86-64 runner, in
[run 49753413752](https://github.com/ngocdha/Skel/actions/runs/49753413752).
All 12 steps passed, including 131 recovery cases and 3,246 Core tests. The
script again reported one WSL test and missed the same silent skips. The
runner had Ubuntu 24.04.5, Linux 7.0.0-1020-azure, glibc 2.39, Rust 1.100.1,
bubblewrap 0.9.0, 2 CPUs and 7.7 GB of memory. This was a development build
without `--standalone`. The release job first ran for the
[Phase 4 control](#phase-4-control).

On 19 December the Phase 5 Stage A branch ran `python3 scripts/test_skel.py`
on macOS 27.2.1 arm64 with Rust 1.100.1. All 14 steps passed, including
`verify_skel_saved_output.py`, 3,303 Core library tests and a terminal
launch under the lingering session leader. Core's integration suite
(`cargo test -p codex-core --test all`, `RUST_MIN_STACK=8388608`) then
passed 3,236 tests with 586 ignored, after fixing two tests that could only
fail on macOS. The run peaked at 6.6 GB with three build jobs.

The earlier device build based on `f8a7083f72` also passed the route
checks, 19 Responses cases, 51 Chat cases including two inspection controls, 38 recovery cases and two
macOS [network checks](../../scripts/verify_skel_device_network.py).
The build based on `d4a7d88dde` with the device usage request passed the
route checks, 21 Responses cases, 54 Chat cases, 38 recovery cases and both
network checks. The added cases cover the compaction loop and writes that
workspace-write must refuse.
The [live trial report](device-nanbeige.md) records the build hash, tested
settings, memory counters and limits of the network evidence.

The hosted Responses listener never forwards traffic. It verified a shell
test with synthetic Claude credentials excluded, one POST each after HTTP
400 and 401, five attempts during a 503 outage and zero POSTs when TLS trust
failed. Skel disables unbounded connection retries. Core owns the retry
budget after provider-specific authentication recovery. The stock application
keeps its original retry settings.

The [route verifier](../../scripts/verify_agent_routes.py) also checks a
changed argument digest, a torn record, an unfinished call hidden by a
synthetic compaction checkpoint, a Responses stream that closes after a call
and a local server that is not running. The recorder test forces a directory sync failure and verifies
that the writer reports the error before acknowledging an intent.

The [recovery verifier](../../scripts/verify_skel_recovery.py) exercises
the four original routes with `fixture-model` and a fifth route with
`deepseek-flash` on a local TLS server. The custom route checks that
generation, summary and replay requests keep temperature zero, thinking
off, the pinned endpoint and the correct synthetic key. Run the built-in
OpenAI checkpoint case or the full custom route with

```sh
python3 scripts/verify_skel_recovery.py --binary "$agent" --route hosted-responses --case threshold
python3 scripts/verify_skel_recovery.py --binary "$agent" --route custom-responses
```

To check a standalone installation, run the suite with `--standalone`.
It copies only the specified executable to a temporary directory. The child
search path is `/usr/bin:/bin`, which must supply Git, Python 3 and a shell
and must contain none of `skel`, `codex`, `codex-linux-sandbox` or `apply_patch`.
In this mode, approval and interrupt checks launch with `--cd` from outside
the checkout and resume directly from the recorded directory.
To isolate the cross-directory case on all five routes, run

```sh
python3 scripts/verify_skel_recovery.py --binary "$agent" --standalone --case poll-resume
```

The suite checks the following behaviors.

- `poll-resume` starts through a symlink, patches the failing counter and
  verifies the fix independently. A fresh process resumes from outside the
  project, runs the test and polls its session ID with `wait_command`. Another
  process checks the three saved results. A missing or incorrect directory,
  a file in place of the directory and a project file that changes the model,
  provider, address or key each stop before the listener sees a request.
- Three injected write failures and three abrupt exits check dispatch order,
  restart after the final result and rejection of a torn checkpoint. See
  the [journal review](tool-journal-review.md#verification) for Linux and macOS results.
- `disconnect-results` drops the stream after a third write is proposed.
  `mixed-results` first returns HTTP 503. Neither case executes that write.
  `no-headers` stalls the request carrying the two saved results on the
  four configurable routes. A fresh process replays both results once.
- A 16,384-token window and scripted usage trigger compaction. The summary
  omits the diff and failing test. Both results and a late instruction
  survive the next request and a fresh process. Changing a call in the
  saved checkpoint blocks resume before a request.
- `refused-groups` pairs valid writes with calls their handlers cannot parse.
  No write runs, each call keeps one result, and a fresh process replays them.
- `damaged-groups` sends sixteen damaged Responses answers on one thread, such as
  a duplicate or missing call ID, invalid JSON, a refusal or the length limit,
  with the fault before and after a valid call. Each fails once with its own
  reason, runs nothing and still counts its tokens. The next turn never
  sends a rejected call.
- `sandbox-workspace` and `sandbox-read-only` try writes that the policy must
  refuse: above the working directory, into the Git index, through a symlink
  and with the patch tool. Nothing changes on disk.
- `ordered-text` puts Responses text before, between and after two writes. The
  order and IDs hold in the next request, on disk, after resume and up to
  compaction. Each write runs once.
- `context-reset` uses a model catalog that asks for context resets and extra
  tools. Neither appears, and a `new_context` call runs nothing. Turning on
  `token_budget` before a resume fails without a request, and the session
  still resumes once it is off.
- `interrupted-summary` ends a Responses summary as interrupted. No checkpoint
  is installed and cold resume still has the full history.
- A context error allows one retry on the four stateless routes. Built-in OpenAI
  Responses stops on the first overflow. An oversized compaction request
  and a tool call in place of a summary stop the turn on all five routes.
- `overflow-message` reports the overflow in the message alone, under a
  generic code, in DeepSeek's words on the hosted routes and vLLM's on the
  device routes. It recovers as `overflow` does. In `full-message` the server
  answers every later request that way, the summary request included. Each
  turn then ends after one summary request and at most two steps.
- Ctrl-C after one write stops a shell and its child, cancels a queued
  write and preserves all three outcomes for the next process.
- Terminal approval permits an independently verified repair. Denial,
  cancellation during approval and unattended denial leave the tree
  unchanged, and so does declining a command. The prompt must show the exact
  file and lines. Replacing the target with a symlink or changing the line being
  patched while approval is pending preserves those edits. An edit elsewhere
  in the file survives the approved patch.

Both Chat fixtures also fill the local request estimate with earlier text.
The listener receives only the smaller summarization request and the
compacted continuation for that turn.

Continuous host network enforcement during repairs and memory measurements
with a live model on a quiet machine remain open.

#### Failure matrix

On 16 December 2026 each row of the [failure matrix](../../skel-plan.md#qualification-matrix)
was compared with the tests that run in [the suite](#verify-without-a-model).
Missing checks on the two release routes, device Responses and custom hosted
Responses, were added. All rows use local fixtures. They do not certify a
real server.

| Row | Checked by | Result and limits |
| --- | --- | --- |
| Text, one and two tool calls | `retry-results`, `ordered-text`, the route verifier and the DeepSeek verifier | Passed. The second request must equal the first plus the answer, its calls and their results. |
| Split frames, interleaved tools, usage | [Stream tests](../../codex-rs/codex-api/src/sse/responses.rs) for Responses and [Chat](../../codex-rs/codex-api/src/sse/chat_tests.rs) | Passed at widths of 1, 2 and 7 bytes and whole, with and without usage. |
| Bad IDs or arguments, unknown tool, early end, refusal, length limit | `damaged-groups`, `refused-groups`, `disconnect-results` and the Chat verifier | Passed. |
| Patch, denied write, symlink, stale file, cancelled approval | The approval and `sandbox-*` cases | Passed on all five routes. |
| Timeout, disconnect, crash, interrupt | The journal cases and `interrupt` | Passed. The built-in OpenAI timeout is fixed, so only Core tests cover it. |
| Small context, compaction, resume with late instructions | `threshold`, `overflow`, `repeated` and the summary cases | Passed. Device routes now use llama.cpp's real overflow error. DeepSeek's Responses error is unknown, and `overflow-message` and `full-message` send its Chat wording. Only device Chat has a long loop that compacts repeatedly. |
| Phase 5 checkpoints | None | Not applicable until Phase 5. |
| Project override, server down, redirect, missing key, changed profile | `poll-resume`, the route verifier and the two hosted Responses verifiers | Passed. On Linux a direct connection that ignores the proxy would go unseen. The [macOS network check](../../scripts/verify_skel_device_network.py) covers that. |
| Clean install without old binaries | The suite runs the recovery cases with `--standalone` | Passed on native x86-64 Linux and macOS arm64, with development and [release builds](#phase-4-control). |

The new checks found four faults, all fixed:

- Device routes did not recognize llama.cpp's overflow error, so a full window
  ended the turn instead of compacting. The old fixture sent OpenAI's error.
- Built-in OpenAI Responses followed a redirect to another host with the
  transcript. The key was not sent.
- Built-in OpenAI Responses without a key sent the prompt to OpenAI unsigned.
  It now stops before connecting.
- Token usage from an answer with a duplicate ID or invalid arguments was
  missing after a restart.

The closing run used CachyOS on x86-64 with Linux 7.3.9 and Rust 1.100.1.
All 154 recovery cases passed with `--standalone`: 32 on each release route and
30 on each of the others. The other seven fixture scripts passed. The
`dev-small` build had SHA-256
`e229c9a3463cef348c28d3a5badd1ea9662363840cae1a24f87fdd18fe903372`.
In the Rust half 6,053 tests passed and one failed:
`shell::tests::test_current_shell_detects_zsh`, which also fails without
these changes on that machine.

#### Phase 4 control

On 17 December 2026 commit `6c9397f1e2` was tagged `skel-phase4`. It is the
rollback point for the Phase 6 deletions, the base for Phase 5 and the
control for the Phase 9 comparison.

| | Linux x86-64 | macOS arm64 |
| --- | --- | --- |
| Built from | `6c9397f1e2` in [run 49970949982](https://github.com/ngocdha/Skel/actions/runs/49970949982) | `ff84c93830`, which has the same `codex-rs` |
| Machine | Ubuntu 24.04.5, Linux 7.0.0-1020-azure, glibc 2.39, bubblewrap 0.9.0, 2 CPUs, 7.7 GB | macOS 27.2.1, Apple M4, 16 GB |
| SHA-256 | `02856989fc18a280f09e16324301ada5a8f9255145a34d2bf68a77a4328b4e5d` | `f0ae55a03fce2757d0be27b4cd8ee9927b8b858c9e7e6de39d1ed2809464ab7d` |
| Fixture scripts on the release build | 7 of 7 | 8 of 8, see below |
| Recovery cases, `--standalone` | 154 of 154 | 154 of 154 |
| Skel's release tests | 25 passed | 23 passed |
| Full suite, development build | 12 of 12 steps, 6,144 Rust tests | 13 of 13 steps, 5,848 Rust tests |

Both used Rust 1.100.1 and the locked `release` profile. `Cargo.lock` had SHA-256
`e416bd636e98f3da3116f12131f432e70004fe32054182ecb2dcfde013e182f1`.
GitHub does not keep the Linux binary. The macOS one is in the ignored
`.local-control/phase4-freeze/` directory with the logs and dependency lists.
The only Linux test that did not run needs Windows Subsystem for Linux.
Skel's macOS release tests ran later that day on `197c5243ff`, which has the
same `codex-rs`. The other two tests are Linux only.

On macOS the route verifier first failed on the release build in 7 of 8 runs.
A background task adds Git details to a request's metadata, and this build
sent its first attempt before they were ready. The retry then differed. The
verifier now ignores those details and passed 10 of 10 on that binary.

| macOS release build, five fresh processes each | New home | Same home again |
| --- | ---: | ---: |
| Start to first request, median ms | 65.3 | 51.9 |
| Range, ms | 62.4–71.9 | 46.3–53.3 |
| Memory while waiting for the model, KiB | 65,248–66,384 | 64,976–65,312 |

These use a loopback server, and other programs were open. They are not
comparable with the unoptimized [13 December figures](baseline/README.md#observations-on-apple-silicon).
The binary is 207,362,760 bytes with line tables and symbols. The
[dependency graph](https://github.com/ngocdha/Skel/blob/197c5243ff/docs/skel/dependency-graph.txt) was refreshed. On macOS `cargo tree`
confirmed every row except the stock CLI and TUI, whose crates were not
cached. The Linux counts still come from manifests.

#### Live repairs at the interactive prompt

On 16 December 2026, the `dev-small` build of `346640485c` fixed a one-line
bug in a small practice repository on both release routes. The profile was
read-only with on-request approvals. The patch waited for a typed `y`, the
model ran the failing test, and a separate run of the test then passed.

| Route | Model | Approved repair | Declined repair |
| --- | --- | --- | --- |
| Device Responses | Qwen3.5-4B, 16,384-token window | Passed | File unchanged in 3 of 3. The model kept retrying through the shell and the sandbox blocked each attempt. |
| Custom hosted Responses | `deepseek-flash`, high effort | Passed | Not run |

In the declined runs Qwen repeated one blocked command until the driver
stopped it after 100 seconds. Skel has no limit on repeated identical calls.
That build sent no event for a blocked command, so the prompt looked frozen.
Later builds report each one.
Stock Codex remains the control.
