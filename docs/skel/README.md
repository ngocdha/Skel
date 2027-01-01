# Skel guide

Skel is a coding agent for the terminal. It reads files, runs commands in a sandbox and edits code, with a
model on your own machine or a hosted one. If you haven't installed it yet, start with [Try
it](../../README.md#try-it).

This page covers what you need every day: profiles, the terminal interface and resuming a session. The rest
has its own pages:

| Page | What it covers |
| --- | --- |
| [Setup](setup.md) | `skel init` and `skel doctor` |
| [Sandbox and secrets](sandbox.md) | What commands can change, read and reach, what a project can set, and how that is tested |
| [Model providers](routes.md) | Local servers, servers on your network, hosted services such as [DeepSeek](routes.md#use-deepseek), keys and retries |
| [ChatGPT](chatgpt.md), [Claude Code](claude-code.md), [Antigravity](antigravity.md), [Unsloth Studio](studio.md) | Setting up each of these |
| [Sessions](sessions.md) | Notifications, worktrees, background sessions, SSH, exporting and deleting, and what happens after a crash |
| [Scripts](exec.md) | `skel exec`, its JSON output, limits and exit codes, and the plain prompt |
| [Context](context.md) | What happens when the context window fills up |
| [Tools](tools.md) | The tools and the prompt that the model gets, and how to use Codex's instead |
| [Skills](skills.md), [MCP servers](mcp.md), [Extensions](extensions.md) | Adding instructions and tools for the model, and approving them |
| [Desktop window](desktop.md) | The same sessions in a window, on Linux and macOS |
| [Settings](../config.md) | Every setting that is Skel's own |

If you work on Skel itself, see [Build and install](release.md), [Testing](testing.md), [Benchmark
runner](benchmark.md), [Upstream Codex](upstream.md) and [How the terminal interface is
drawn](terminal-interface-design.md). [Where Skel stands](status.md) lists what has been tested, and links to
the records.

## Start Skel

Run `skel` in the folder you want to work in:

```sh
cd ~/my-project
skel --profile local
```

This opens the [terminal interface](#use-the-terminal-interface). `skel exec "…"` runs a [single
task](exec.md) without asking you anything. `--cd DIR` starts Skel in another folder.

Skel reads the project's `AGENTS.md` for [instructions](sandbox.md#project-instructions). Put your own
instructions for every project in `~/.skel/AGENTS.md`.

## Profiles

A profile names a model, the server that runs it, and what commands may do. It is a file called
`NAME.config.toml` in the Skel home, which is `~/.skel` unless `SKEL_HOME` names another folder. `skel init`
writes one for a local server:

```toml
# ~/.skel/local.config.toml
model = "qwen3.5-4b"           # the model that the server has loaded
model_provider = "local"
model_context_window = 32768   # the context size the server was started with
sandbox_mode = "workspace-write"
approval_policy = "on-request"

[model_providers.local]
name = "Local model"
base_url = "http://127.0.0.1:8080/v1"
wire_api = "responses"
```

- `sandbox_mode = "workspace-write"` lets commands change files in the folder you start Skel in, and in the
  temporary folders. With `read-only` they can't change anything. [Sandbox and secrets](sandbox.md) has the
  details.
- `approval_policy = "on-request"` means that the model can ask to run a command outside the sandbox, for
  example to use the network, and you decide.
- Set `model_context_window` for a local model. Without it, Skel assumes 272,000 tokens for any model that it
  [doesn't know](routes.md#models-that-skel-knows), and a long session can fail.

[Model providers](routes.md) has examples for other servers and services. Settings that every profile should
share go into `config.toml` in the same folder.

Without `--profile`, Skel uses the first of these that applies, and prints which one it took and why:

1. the profile of the session that you resume
2. the `default_profile` in your `config.toml`
3. the only profile there is, if its server is on this machine or your own network

A hosted service can cost money, so Skel never picks one just because it is the only profile. If you have
several profiles and no default, Skel stops and lists them. To set a default:

```toml
# ~/.skel/config.toml, and nowhere else
[skel]
default_profile = "local"
```

Claude and ChatGPT profiles need their `--verified-…` option on every run, however the profile was chosen.
With [`--ssh`](sessions.md#work-on-another-machine), the Skel on the other machine chooses by the same rules.

## Use the terminal interface

You type in the message box at the bottom. Finished work is printed into the terminal's normal scrollback, so
you can scroll, select and copy it as usual.

| Key | What it does |
| --- | --- |
| Enter | Send. While Skel works, it reads your message as soon as it can: right away if the model is thinking, or if it is waiting for a command, which then goes on in the background. An answer that is being written is finished first |
| Tab | While Skel works, queue the message until the turn is done |
| Ctrl+J, Alt+Enter, Shift+Enter | Start a new line. Ctrl+J works everywhere. Some terminals send Shift+Enter as Enter, so Skel suggests it only where the terminal can tell them apart. On a Mac, Alt+Enter may need Option set as Meta |
| Up, Down | Move through the lines of the message, then through [earlier messages](#earlier-messages). With nothing typed, Up first takes back a queued message |
| Ctrl+R | Search earlier messages for what you typed. Esc brings your draft back |
| Esc | Close a list, cancel a command or a search, or stop Skel and the command it is waiting for. Servers in the background keep running |
| Ctrl+C | Stop, or say no to an approval and stop. With nothing running it clears the message. Press it twice to leave |
| Ctrl+D | Leave. If something would be stopped, press it twice |
| Ctrl+O | Expand or fold the thoughts, long output, long changes and diagram sources of the last turn. If there are none, list older ones, as `/open` does |
| Ctrl+L | Clear the screen and redraw the last turn |
| Ctrl+G | Write the message in `$VISUAL` or `$EDITOR`, or in `vi` if neither is set |
| Shift+Tab | Turn [read-only](exec.md#read-only) on or off, between turns |
| Ctrl+Q | Leave a [background session](sessions.md#leave-a-session-running) running |
| Ctrl+Z | Suspend Skel until you run `fg`. This doesn't work with `skel --ssh`. To suspend `ssh` instead, press Enter, `~` and Ctrl+Z with nothing typed, but not while an approval is open, because Enter would answer it |

Commands are found by some of their letters too, and by what other tools call them: `/hlp` finds `/help`, and
`/resume` finds `/sessions`. After a match by letters, the first Enter only completes the name.

Type `@` to insert a project file or folder. A few letters of the path are enough: `@apptest` finds
`app_tests.rs`. You can add lines, as in `@apptest#20-40`, which the model reads as `app_tests.rs:20-40`. Type
`/` for the commands, or `?` alone for the main keys. To send a `?` by itself, press Esc and then Enter. The
message box also has the usual editing keys of a shell, such as Ctrl+W, Ctrl+K and Ctrl+Y.

| Command | What it does |
| --- | --- |
| `/help` | Shows all keys and commands |
| `/status` | Shows what Skel may do, what it used, what it is running and how to resume |
| `/effort` | Sets the reasoning effort from the next message on, from a list or directly, as in `/effort low`. It works with Responses providers, if Skel knows the model's levels or the profile sets one, with Chat Completions if the profile sets one, and with [Claude](claude-code.md). A resumed session keeps your choice until the profile's own value changes. `exec`, `--json` and `--plain` always use the profile's |
| `/read-only` | Turns read-only on or off, like Shift+Tab. Stop Skel first if it is working, because a turn keeps the permissions it started with. If background commands can still do more, Skel asks whether to stop them. `--read-only` starts a session this way |
| `/ps` | Lists the commands in the background. Enter shows the latest output, and Ctrl+X stops one |
| `/open` | Lists what was folded, newest first. Enter prints it in full |
| `/copy` | Copies the last answer as the model wrote it. If no clipboard tool works (`wl-copy`, `xclip` or `xsel` on Linux), or over SSH, Skel asks your terminal to copy it, up to 100,000 bytes. Some terminals refuse, so paste to check |
| `/copy FILE` | Writes the last answer to a new file. It never replaces a file. A relative name starts at the folder where you ran `skel`, and with `--ssh` the file is on the other machine |
| `/diff` | Shows how the folder differs from the commit that the session started at, whoever changed it, new files included. What was changed before the session and not committed counts too. Ctrl+O shows long changes in full. It runs no program that the repository names |
| `/compact` | Replaces the older conversation with a [summary](context.md) to free up context. Messages you send meanwhile are queued |
| `/sessions` | Lists the other sessions of this folder. Type to search by what was asked first, and press Enter to leave this session and continue that one. The next session is read-only if this one is, and has the same limits. If it can't be opened, Skel says why and you stay in this one. If commands still run in the background, it names them and waits for a second Enter. Not available where `/new` isn't |
| `/new` | Leaves this session and starts an empty one with the same profile and folder. Not available in background sessions, over SSH, or with a ChatGPT or Claude profile |
| `/detach` | Leaves a background session running |
| `/quit` | Leaves |

### Approvals

When a command or a change needs your approval, Skel shows the whole request and waits. The answers are yes,
no, no with a reason that the model gets to read, and often a yes that lasts until the session ends.

**Check which answer is selected before you press Enter.** "No" is selected where a yes would remove a
safeguard: when a command would run outside the sandbox or in a wider one, when a change is to a file outside
the folder you started in, when the model asks for more permissions, and in questions about extensions or a
[command that was cut off](sessions.md#after-an-interrupted-command). For everything else "Yes" is selected.

- **The keys 1 to 4 answer at once, whatever is selected:** 1 is yes, 2 is no, 3 is no with a reason, and 4 is
  the yes that lasts. Only for an [extension](extensions.md#in-a-session) that may leave the sandbox or use
  the network does a number just select.
- Skel ignores keys until the request has been on the screen for half a second without a key press.
- Letters go into your draft and answer nothing. Once you have typed one, or if a draft was waiting, numbers
  and Enter don't answer either until you press an arrow key.
- Esc says no. While you write a reason, it goes back to the answers. Ctrl+C says no and stops the turn.
- The request says when a command would run outside the sandbox, and which running command would get input. If
  a path is a link, it shows where the link leads, and your yes covers only that place.
- If the command appears word for word in a file, a page or an output that the model read, the request says
  so. That text may be what asked for the command.
- A request that is too long is printed in full above, and Skel says where it was cut.

A yes that lasts covers the same command in the same folder, any change to the same files, or one tool of an
MCP server. Skel doesn't offer it for input to a running command, for permissions that last a turn, or for a
change that comes with a reason. If you allow a script this way, you also allow whatever the script contains
later. `/status` lists what you have allowed. A resumed session asks again.

After a no, Skel continues without what you denied. Only a no to the question about a cut-off command closes
the session.

Skel doesn't ask about network addresses, unless your organization's managed policy has rules for them.
Commands with network access connect without asking, and [`sites`](sandbox.md#sites) refuses all other hosts.

### Answers, thoughts and errors

You see text and thoughts as the model writes them, but Skel acts on a response only once all of it has
arrived. No command runs and nothing is saved before that. If you stop an answer, the part you saw stays on
the screen, but Skel won't remember it. If the connection breaks, the answer is written again from the start.
If nothing arrives for 15 seconds, the status line says so.

While the model thinks, you see the last few lines. A finished thought folds to its first line, and Ctrl+O
shows the rest. Some providers send only a summary, and models leave things out, so a thought is not a full
account of how the model reached its answer.

A command that succeeded shows the last lines of its output, and one that failed shows more. Formulas in TeX
and Mermaid flowcharts and sequence diagrams are drawn as text. Ctrl+O shows a diagram's source. What Skel
can't draw, or has no space for, stays as the model wrote it. Web addresses are links in terminals that
support them, though not in tmux, Zellij or GNU Screen. File names never are, because a click could open
something that the model has just written.

When a request fails, Skel says what to do next where it can, and adds the server's own message. Your message
is kept, so "go on" is enough once the server is back. After changing an API key, leave and resume. For
another model, or if the context is full and can't be compacted, start a new session.

The row under the message box shows what Skel may do, and highlights anything that removes a safeguard, such
as network access. The context figure is the share of the limit at which Skel compacts. From half full a bar
is drawn beside it. Its mark at 85% is where Skel asks the model to [write a
checkpoint](context.md#model-chosen-checkpoints). If the repository's own Git configuration names a filter
program, the row shows only the branch, because counting the changes would run that program.

### Appearance

Skel picks its colours from `COLORTERM`, `TERM` and `NO_COLOR`, and asks the terminal whether its background
is dark or light. If that goes wrong, set the theme in the Skel home, in `config.toml` or a profile:

```toml
[skel]
theme = "light"
```

`auto` is the default. `dark` and `light` are Skel's colours for that background, and `terminal` uses your
terminal's own sixteen colours. Changes in files have coloured rows only with 24-bit colour and a background
that Skel knows. Set `animations = false` under `[tui]` to stop all motion.

The window title shows the state of the session and its folder: `○ working`, `▲ needs you`, `✓ done` or
`✗ failed`. A key press clears the last two.

If you use a screen reader or a very simple terminal, `--plain` gives you the [plain
prompt](exec.md#the-plain-prompt), without redrawing or motion.

### Earlier messages

Up and Ctrl+R also find what you wrote in this folder in other sessions, up to 200 messages. They are stored
in `prompts.jsonl` in the Skel home, which only you can read. The file drops its older half at 1 MB, or at the
size that `max_bytes` sets, and messages over 16 KB are left out. `exec`, `--json` and `--plain` add nothing.
To keep none, put this in your `config.toml` and delete the file:

```toml
[history]
persistence = "none"
```

Your messages are still in the saved sessions.

<a id="resume-safely"></a>

## Resume a session

```sh
skel resume              # the last session in this folder; /sessions switches from inside Skel
skel sessions            # the saved sessions of this folder, each with its resume command
skel resume THREAD_ID
```

Skel prints the whole command when you leave a session. A session belongs to the folder it started in, so run
it there, or name the folder with `--cd DIR`. A resumed session shows its last 12 messages. `earlier_messages`
under `[skel]` changes that number.

A session keeps the profile it started with. You need `--profile NAME` only for another one, or if that
profile's file is gone. Without an ID, `skel resume` continues the session last used in this folder, including
unattended runs. With `--profile`, it takes the last one that used that profile's provider and model. If that
session can't be resumed, Skel says why and stops, and never takes an older one instead. Outside the terminal
interface you always need an ID.

`skel sessions` lists 20 sessions of exactly this folder. `--all` covers every folder, `--most N` lists more,
and `--profile NAME` only those of one profile. `--find TEXT` searches what you and the model said, for that
exact phrase in any case. It doesn't search commands, their output or `AGENTS.md`. With `--ssh HOST` it lists
the sessions on the other machine. [Sessions](sessions.md#list-prune-and-export-sessions) explains how to
delete and export them.

### What has to match

A session records where its conversation was sent and what commands were allowed. When you resume, Skel
compares that with your settings, so that an edited profile can't quietly send an old conversation to another
server or, apart from the exceptions below, give its commands more access.

These have to be the same: the provider, its address, API and key variable, the model, the account, the trust
in the project, the environment of commands, the features that the profile turns on, `allow_unix_sockets`, and
the [machine that commands run on](routes.md#run-commands-on-another-machine).

- **The sandbox** may be stricter only in ways that are certain: no write access at all, network access turned
  off, or a sandbox where there was none. Removing just some of the writable folders is refused.
- **Approvals** may ask for more: `on-request` instead of `never`. A granular policy has to stay as it was.
- **Free to change:** the profile's name, `tool_output_token_limit`, the context size and the version of
  Claude Code. If the conversation no longer fits the context, Skel
  [compacts](context.md#when-the-context-fills) it first. Only a session from before 23 December 2026 may need
  its old `model_context_window` back.
- **[`sites`](sandbox.md#sites)** may be longer or shorter, and Skel names the ones you added. If you removed
  the list, so that commands could reach every host, Skel refuses.
- **Not compared:** `commands_may_use`, `commands_may_see` and the command rules in the Skel home. A resumed
  session uses them as they are now.

If something doesn't match, Skel names it, with the old and the new value where it can. Restore the setting or
start a new session. The check detects changed settings. It can't tell whether another server now answers at
the same address.

A very old session may have no such record. Skel then stops and shows where the conversation would go. If that
server may have all of it, run `skel resume --profile NAME --confirm-legacy-route THREAD_ID`. You need the
option each time.
