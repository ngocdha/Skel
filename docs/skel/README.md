# Skel guide

Skel is a coding agent for the terminal. It reads files, runs commands in a sandbox and applies
patches, with a model on your own machine or a hosted one. It runs independently of stock Codex:
nothing installs over `codex` or migrates its sessions.

This page has what you need to use it. In its examples `$agent` is the Skel you built, which is
`skel` once it is [installed](release.md#install). The rest has pages of its own:

| Page | What is there |
| --- | --- |
| [Setup](setup.md) | `skel init` writes a profile for a server that runs, `skel doctor` checks what there is |
| [Sessions](sessions.md) | Alerts, worktrees, listing, pruning and exporting sessions, sessions that go on without their terminal, SSH, what happens after a crash and when a model repeats itself |
| [Scripts](exec.md) | The plain prompt, `skel exec`, its JSON records, background servers and exit codes |
| [Routes](routes.md) | Servers, keys, retries, commands on another machine, [DeepSeek](routes.md#use-deepseek) |
| [ChatGPT](chatgpt.md), [Claude Code](claude-code.md), [Unsloth Studio](studio.md) | Setting up each one |
| [Context](context.md) | What happens when the context fills, and checkpoints |
| [Tools](tools.md) | Features, tools, Skel's prompt and Codex's, output limits |
| [Skills](skills.md) | Instructions for one kind of task, which the model reads when it needs them |
| [MCP servers](mcp.md) | More tools for the model, from servers that you approved, with a question before each call |
| [Extensions](extensions.md) | Approving panels, skills and MCP servers |
| [Desktop window](desktop.md) | The same sessions in a window, on Linux and macOS, and [panels](desktop.md#panels) beside them |
| [Build and install](release.md), [testing](testing.md), [benchmark runner](benchmark.md), [upstream Codex](upstream.md) | For work on Skel itself, with [how the interface is built](terminal-interface-design.md#how-the-interface-is-built) |
| [DeepSeek](deepseek-verification.md), [Phase 4](phase-4.md), [Phase 6](phase-6.md), [Qwen](device-qwen.md), [Nanbeige](device-nanbeige.md) | Records of what was checked, when and how |

## Run the host

From the repository root, run the following commands. The subshell enters
`codex-rs` so rustup selects the pinned Rust 1.101.0 toolchain.

```sh
(cd codex-rs && cargo build --locked -p skel)
agent=codex-rs/target/debug/skel
```

[Build, test, package and install](release.md) covers the prerequisites,
the release build, the schemas, packaging and installing.

The host uses `~/.skel` by default. Set `SKEL_HOME` to another
absolute directory to isolate experiments. It overrides inherited
`CODEX_HOME` and `CODEX_SQLITE_HOME` for the process. Keep profiles and
credentials outside the project. When a sandboxed profile could write
the home, for example when Skel runs from `~` or the home sits under `/tmp`,
Skel keeps the home read-only to commands, as Codex does for `.codex`. A
profile that lists the home or a folder in it as writable is refused, and so
is a sandboxed run that starts in one. Threads saved in such a setup
before 20 December 2026 no longer match their recorded route.

**It stays read-only whatever you grant.** If you let a command write in `~` or on the whole
disk, the home in it is left out, and so is the usual `~/.skel` beside another `SKEL_HOME`. A
request for the home itself, or for the keys and logins below, is refused before you are asked.
On Linux this holds under every name that a second mount gives them, but for the
[few that Skel does not find](extensions.md#what-it-does-not-protect-against).
If `~/.skel` is a link, even one to the folder that `SKEL_HOME` names, a command that may write in
`~` could put another one in its place. So such a session does not start, and says what to do. In a
project's folder nothing changes.

**What a link in the home leads to is kept too.** Your `config.toml`, profiles, `AGENTS.md`, a file one
of them names and the `rules` can be links, as into a repository of dotfiles, and a rule file or a
profile reached that way is held under any name. Commands read what they lead to and never change it,
also in a session that works in that repository, where everything else is as ever. A patch to such a
file asks you first. Three things nothing can hold, and a session then does not start and says what to
do: a second link on the way that a command could replace, a link to a file that is not there and that
a command could make, and a hard link — the file has a second name, as a `cp -al` backup leaves one,
and a command could write the file there. The message says the one copy that puts it right.

**A session keeps to the `skel` it began with.** It starts its own file again for the sandbox
of each command, for patches, for [MCP servers](mcp.md), for `/new` and more, and that is the file that
runs, whatever is at its path by then. So an update leaves running sessions as they are, and a command
that can write the folder of `skel` puts nothing in its place there. macOS cannot start a file that is
no longer at its path, so there the home has a copy of each version, in `tmp/itself-macos`. On the same
disk it takes no space. macOS checks a new program at its first start, so the first command after an
update can take a few seconds. A copy goes once no session has used it for a day.

For DeepSeek, see [Use DeepSeek](routes.md#use-deepseek). To use a running local Responses server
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
model_context_window = 32768 # what the server gives the model
sandbox_mode = "read-only"
approval_policy = "on-request"
```

Without `model_context_window` a model that Skel [does not know](routes.md#models-that-skel-knows)
counts as one with 272,000 tokens. With `read-only` commands and patches change nothing unless
you allow it. `workspace-write` lets them change the project and the temporary folders. With
`on-request` Skel asks you before a command does more than that, such as use the network.

```sh
"$agent" --profile device-responses
"$agent" exec --profile device-responses --json "Explain the failing test"
printf '%s\n' "Explain the failing test" | "$agent" exec --profile device-responses --ephemeral
"$agent" resume --profile device-responses THREAD_ID
```

Without `--profile` Skel takes, in this order, the profile of the session that
`resume` goes on with, then `default_profile`, then the only profile in the home
if its server is on this device or your own network. It prints which one it took
and why. With several profiles and no default it stops and lists them. A hosted
service can cost money, so it is never taken just because it is the only
profile: name it with `--profile` or as the default.

```toml
[skel]
default_profile = "device-responses"
```

The default counts only in `$SKEL_HOME/config.toml`, never in a profile's or a
project's file. Every Claude and ChatGPT profile, whatever its name, still needs
its `--verified-…` option on every run, however the profile was chosen.
[Over SSH](sessions.md#work-on-another-machine) the other machine chooses by the same
rules. The desktop window always names the profile shown in its form.

In a terminal this opens the [terminal interface](#use-the-terminal-interface).
`--plain` selects the [line prompt](exec.md#the-plain-prompt) instead, and
`exec` runs [one unattended turn](exec.md#unattended-runs).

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
- `extension-approvals`, the [extensions you approved](extensions.md)
- `brought`, what was [brought back from worktrees](desktop.md#changes), so that a second time only the
  rest comes

Claude Code's login in `~/.claude/.credentials.json` and `~/.claude.json` is
kept the same way. Skel itself reads all of them as before, and commands still
read the settings, `extensions`, `extension-files`, `skel-output`, `shell_snapshots` and `tmp`.

Skel reads a project's `AGENTS.md` files itself, outside the sandbox. One counts
only if it really is inside the project, the folder that holds `.git`, or the
working folder without one. A link that stays inside is followed. One that leads
out, for example to `~/.ssh` or `/proc`, is skipped with a warning. To share
instructions between projects, put them in `AGENTS.md` in the Skel home, which
may be a link to anywhere, or copy them into each project.

The limits:

- A profile that gives commands the whole disk, such as `danger-full-access`,
  still gives the whole disk. A command you approve to run outside the sandbox
  has your own rights.
- Only the file is kept. The variables in `.env` are passed on to commands,
  except the key names Skel knows, every key that a profile in the home names, and what is named
  [like a secret](#secrets).
- On Linux a single file is hidden from the commands that start while it is
  there. One already running can read a file that was made or replaced since,
  such as an `.env` you just saved or a Claude Code login that was renewed.
  Folders such as `chatgpt-auth` stay hidden from it.
- The same goes for a file that a link in the home leads to. If you replace it, as many editors
  do when they save, a command that still runs can write the new one.
- A file that a profile names somewhere else, such as its `model_instructions_file`, is not kept from
  commands, and neither is a folder of your own that the home has a link to.
- The next `skel` that you start is whatever is at its path. So is the one that `--ssh` or
  [`environments.toml`](routes.md#run-commands-on-another-machine) starts on another machine, also
  after a lost connection, and any other program that Skel finds in your `PATH`, such as `git`. Keep
  them where no command writes.
- With [another machine for commands](routes.md#run-commands-on-another-machine), the
  Skel there keeps its own home this way, once it has this version too. This
  machine's files are not there.
- A project whose top is your own home, or `/`, holds everything below it, so
  there a linked `AGENTS.md` can still lead to `~/.ssh`. A folder without its
  own `.git` belongs to the nearest folder above that has one. Run `git init` in
  it to keep it apart. A hard link cannot be told from the file itself.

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
| Shift+Tab | Turn [read-only](exec.md#read-only) on or off, between turns: no edits, no network, nothing asked. `/read-only` does the same. |
| Ctrl+Q | Leave a [session that can detach](sessions.md#leave-a-session-running), which goes on. |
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
| `/effort` | How hard the model thinks, from the next message on. `/effort low` chooses without the list. Only on the Responses routes, for a model whose levels are known or whose profile names an effort, and with the [`claude` profile](claude-code.md#use-claude-code), which takes low, medium and high. A resumed session keeps the choice until the profile's own effort is changed. `exec`, `--json` and `--plain` go by the profile. |
| `/read-only` | Change nothing from the next turn on, whatever the profile allows, until you turn it off again. While Skel works, stop it first: a turn keeps the permissions it began with. `--read-only` starts a session so. |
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
  command or for the turn. It names the folder that a link leads to, and your yes is for that
  one. Ctrl+O, Ctrl+L and Ctrl+Z work while a card is open. The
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
  the model is asked for a [checkpoint](context.md#model-chosen-checkpoints).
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

## Secrets

A command in the sandbox does not see what usually holds a secret, since its output goes to the model and
into the saved session:

- **Variables** named like one, such as `GH_TOKEN`, `AWS_SECRET_ACCESS_KEY` or `*_PASSWORD`. A shell that sets
  one in its startup files forgets it, unless `commands_may_see` names another one like it. A variable that holds an address, as `DATABASE_URL`, stays.
- **Variables that an extension asks for** with `variable NAME`, whatever they are called and also before you
  approve it. `HOME`, `PATH` and the like stay.
- **Logins of other programs** in your home: `.ssh`, `.aws`, `.netrc`, `.kube`, `.azure`, `.pypirc`,
  `.git-credentials`, `.password-store`, `.docker/config.json`, `.gnupg/private-keys-v1.d`,
  `.local/share/keyrings`, and in `.config` those of `git`, `gh` and `gcloud`.
- **The kernel's keyring**, on Linux.

So `gh`, `aws` or `git push` in the sandbox find no login, also with network access. For GitHub, commands can
[use yours without seeing it](#a-login-that-commands-use-unseen). The model can ask
to run such a command outside the sandbox, where the logins are there, and the variables are not. To let every
command see one, name it in your own `config.toml` or a profile:

```toml
[skel]
commands_may_see = ["GH_TOKEN", "~/.aws"]
```

A login is let go as a whole. A session that works in one of these folders reads it. The key of a model is never let go. `skel doctor` tells which of
your variables are kept. MCP servers in the sandbox are held to the same files. This is a list of what is known, and
other secrets can be anywhere: a profile with the whole disk, and a command that you let out, read all that you can.

### A login that commands use unseen

**Experimental.** It was tried with a made-up token that GitHub refused, never with a real login,
and not at all on macOS.

```toml
[sandbox_workspace_write]
network_access = true

[skel]
commands_may_use = ["github"]
```

In your own settings, this lets `gh`, and Git over HTTPS, work in the sandbox. Skel takes your login from `gh` as a
session begins. A command gets a token that is worth nothing, and a proxy in Skel puts the real one in its
place, only on the way to `github.com`, `api.github.com` and `uploads.github.com`. Without the network, in read-only
mode and outside the sandbox there is no such token.

- **A command can then do on GitHub what you can**, as far as your token allows, and nobody asks you: push,
  merge, delete. It cannot take the token along.
- Git over SSH is not covered. Use an `https://` remote.
- All traffic of commands goes through the proxy. A program that ignores `HTTPS_PROXY` reaches nothing, and one that
  brings its own certificates refuses GitHub. On macOS that is likely so for `gh`.
- On Linux each command then has a loopback of its own: it reaches a server that it started itself, and none that
  another command or you started. Other machines of your network stay in reach, by the proxy.
- With `--read-only` or Shift+Tab, a command that still runs loses the login and the network too.

### Sites

```toml
[skel]
sites = ["github.com", "*.crates.io", "registry.npmjs.org", "pypi.org", "files.pythonhosted.org"]
```

Commands with network access then reach these hosts alone, also on every port of them. `*.example.com` is all below
`example.com` and not that itself. Another site is an error of that request, the command goes on, and the model is told which one it was. A
listed name that leads to a private address is refused; name `localhost` to let commands use services of this device.
With `commands_may_use`, GitHub's three hosts are among them. `sites` never turns the network on. In a
profile without a sandbox it has no effect, and Skel says so. Beside a list of `domains` under
`features.network_proxy` it is refused. On macOS commands then open no local port either.

The proxy looks at names, not at what is sent: a site that takes uploads takes your code too.

**If memory runs out**, Linux ends a command before your other programs, and the model is told of it.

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
`network_proxy` feature, `sites` or `commands_may_use`, the proxy's own socket settings count instead.

On macOS one socket stays open with network access, the system's own for looking
up names. The [comparison](local-services.md) has the measurements and the other
options.

## Project permissions

A trusted project cannot change what commands may do. On every route, Skel
starts with your own permissions and rules, and warns once, when the project's
`.codex` folder does one of the following:

- loosens the sandbox or turns on network access
- changes approvals, the command environment or any feature but `skel_tools`,
  `skel_prompt`, `skel_checkpoint` and `skel_from_step`
- adds command rules, even ones that forbid commands

The warning names the settings that were not applied and their files. Of several
rules files it names the first and counts the rest. `exec`, `--json` and
`--plain` print it on stderr, with no record in the JSON.

Skel then leaves out all of the project's `.codex` settings but these:
`model_reasoning_effort`, `model_reasoning_summary`, `model_verbosity`,
`personality`, `service_tier`, `instructions`, `developer_instructions`,
`compact_prompt`, `project_doc_max_bytes`, `project_doc_fallback_filenames`,
`tool_output_token_limit`, `[tui]` and those four features. A stricter setting
beside the others is left out too. The project stays trusted and its `AGENTS.md`
still counts. Its `tool_output_token_limit` is cut to
[what you allow](tools.md#how-much-output-a-call-gives).

A project also names no file for Skel itself to open: its `model_instructions_file`,
`experimental_compact_prompt_file` and `log_dir` never apply, and a warning names them. Skel runs
outside the sandbox, so the first two could send any file you can read to the model's server. Skel
has no agents, so it does not open a project's agent files either. Put project instructions in
`AGENTS.md`. One that is a link counts only if it leads to a file
[inside the project](#run-the-host).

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
the [machine that commands run on](routes.md#run-commands-on-another-machine). The sandbox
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
longer fits, Skel [compacts](context.md#when-the-context-fills) before the first model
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

A command or patch that was cut off [stops the resume](sessions.md#after-an-interrupted-command)
until you have looked at what it did.

## Choose a route

Each named profile selects a model and provider. Put the provider definition in
the isolated home. The provider's `wire_api` defaults to `"responses"`. Unknown
values fail at startup. The [four profile examples](decisions.md#responses-and-chat-completions)
show how to select the protocol independently of where the model runs.

| Provider | Wire | Current behavior |
| --- | --- | --- |
| Built-in `openai` | Responses | Experimental, fixtures only since 16 December 2026. Uses the configured credential store in the isolated home, HTTP and eligible WebSockets. |
| `chatgpt` | Responses | Experimental, fixtures only since 16 December 2026. [ChatGPT subscription](chatgpt.md#run-with-chatgpt) with a per-launch spending confirmation and the public OpenAI endpoint. |
| `claude_code` | Hosted subprocess | Experimental since 16 December 2026. [Claude Code](claude-code.md#use-claude-code) serves as the model of the whole conversation, in one process, on a Claude plan whose usage credits you checked are off. |
| A hosted service under any name, such as `deepseek` | Responses or Chat | Known by its address: HTTPS on a public host name, at whatever base path the provider has. Skel sends the full history to that one address. `env_key` names a variable of the service's own, such as `DEEPSEEK_API_KEY`. See [Use DeepSeek](routes.md#use-deepseek). |
| `hosted_chat`, `hosted_responses` | Chat, Responses | The first names for a hosted service. They still work, with `HOSTED_CHAT_API_KEY` or `HOSTED_RESPONSES_API_KEY`, or with a variable of the service's own. |
| Custom loopback provider such as `device_chat` | Chat | Streams text and direct function calls over HTTP without a hosted key. |
| Custom loopback provider such as `device_responses` | Responses | Sends full history over HTTP with direct tools and local compaction. Studio has [its own key](studio.md). |
| A server on another machine of your network, under any name | Responses or Chat | Known by its private address, such as `http://192.168.1.20:8080/v1`. See [A server on your network](routes.md#a-server-on-your-network). |

The two release routes are a Responses server on your own machine and DeepSeek.
[Routes](routes.md) has the rules for keys, addresses, retries and models.
