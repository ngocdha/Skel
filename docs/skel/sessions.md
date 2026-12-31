# Sessions

Part of [Skel's guide](README.md).

## Get called back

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

## Work in a worktree

```sh
skel --profile NAME --worktree BRANCH
```

This starts the session in the Git worktree that has `BRANCH` checked out, in
the same subfolder you are in. If there is none, Skel makes one under
`~/.skel-worktrees`, or beside `SKEL_HOME` if you moved that. A branch that
does not exist is made too: from the one remote that has it, else from the
current commit. A worktree and its branch stay until you delete them, or until
you [prune](#list-prune-and-export-sessions) and nothing needs them. The
[desktop window](desktop.md#changes) can bring the work into your checkout.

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

## Leave a session running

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
[other local services](README.md#local-services).

## Work on another machine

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
  [cannot read that file](README.md#run-the-host).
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

## List, prune and export sessions

```sh
skel sessions [list] [--all] [--most N] [--find TEXT]
skel sessions prune [--older-than DAYS] [--all] [--branches] [--apply]
skel sessions export ID (--patch [--recorded] | --trace | --markdown | --atif) [--out FILE]
```

**`list`** shows the sessions of this folder, or of every folder with `--all`.

**`prune`** only says what it would remove, until you add `--apply`. That cannot
be undone, so read the list first. It removes:

- **Sessions** that were last used more than 30 days ago, or `DAYS`, with their
  logs and other files. Without `--all` only those of this folder. One that runs
  stays, and so does one that a fork still needs. Their prompts stay in
  `prompts.jsonl`, which all sessions share and Ctrl+R searches.
- **What ended sessions left behind**, whatever their folder: logs, saved output
  and sockets.
- **Worktrees** that Skel made, whatever their folder, if no remaining session
  has its folder there, all files are committed and a branch has the commit. What
  Git ignores there, such as build output or an `.env`, goes too, and the list
  says so. No other worktree is touched. While a session runs that has said
  nothing yet, all of them stay, since it could be in any.
- **Branches** of those worktrees with `--branches`, if Git calls them merged,
  and never the main one. The command that makes one again is printed.

The exit status is not 0 if something could not be removed.

**`export --patch`** writes a patch for `git apply`:

- **From Git**, where the session began at a commit and its folder is still there:
  all that differs in the folder since then, new files included. In a worktree of
  its own that is the session's work. In a checkout you share with it, your own
  later changes are in it too.
- **From the session's record** otherwise, and always with `--recorded`: what its
  own patches come to. What commands changed, such as `sed -i` or a formatter, is
  not in it. If one of them moved lines that a later patch changed, a hunk can
  land in the wrong place: `git apply --check -v` names those with an offset. A
  "new" file that replaced one of yours is refused where yours is still there.

**`export --markdown`** writes the whole conversation, to read or to share. Nothing is taken out of it.

**`export --atif`** writes a trajectory in [ATIF](https://www.harborframework.com/docs/agents/trajectory-format),
which tools such as Harbor read: each answer of the model with its thought, calls, results and tokens, and
all that the model was told. Nothing is taken out of it. A run that was cut off has one too.

**`export --trace`** writes the session's record as JSON lines for a bug report.
Keys that Skel recognizes, your home, the session's folder, your user name and the
machine's name are taken out. The conversation stays, with prompts, code and
command output, so read the file before you send it.

## After an interrupted command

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
Completed call/result pairs replay through normal history.

**After a crash the session goes on, and Skel runs nothing twice.** If a result is
missing, the resume records one in its place:

- **Outcome unknown**, for a command, a patch or a tool of an [MCP server](mcp.md) that may have
  run in whole, in part or not at all. The model is told so, and to look before it repeats anything.
- **Not finished**, for a call that never began or could change nothing, as a `read`.
  The model may send it again.

**You are asked first if one of these was cut off**, in the terminal, in the
window and at the plain prompt. That includes a command that still ran in the background
of an unfinished turn. The question names it. Look at the working tree, at what still runs
and at anything the command changes elsewhere, then say yes. Until then the model gets no
request, and what you type waits. Words in place of a yes go to the model instead, and
what you typed before comes back to you. After a no the session stays as it is and asks
again the next time.

An unattended resume has nobody to ask, so it ends with exit code 2 and changes nothing.
Once you looked, add the option:

```sh
skel resume --profile NAME --confirm-cut-off THREAD_ID "Go on."
```

A shell command can have effects outside the checkout, and a recorded result cannot
keep a later model step from asking for the same action. A damaged record still ends the
resume. A power loss can leave one, the end of a process cannot.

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

## When a model repeats itself

A model can get stuck and make the same call again and again. Skel counts a
call with the same arguments and the same result, or a round of up to eight of
them, as long as nothing else comes between. Another time in the result, or
another ID such as a hash or the name of a temporary file, does not make it
another one. A number, a version or a day does.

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

Wrong calls that differ each time are no repetition, but nothing runs either.
After eight steps in a row in which a wrong call kept everything from running,
the turn ends too. A call that runs, or an answer without a call, starts that
count again. `--ephemeral` sessions do not check a group of calls before it
runs, so they have no such count.

The limits for repeated calls are
[Plank's](https://github.com/aovestdipaperino/plank/blob/main/docs/LOOP-FINDINGS.md), found with
recorded loops of other models. No limit has a setting.

The guard is on by default, also in `--ephemeral` sessions and with
`--codex-defaults`. To turn it off, use

```toml
[features]
skel_repeat_guard = false
```

in your own settings. A [project's](README.md#project-permissions) cannot turn it
off. It changes neither the prompt nor the tools, so a session resumes with it or
without it, whichever it began with.
