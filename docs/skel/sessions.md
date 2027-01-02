# Sessions

Part of [Skel Documentation](README.md) · Next: [Scripts and `skel exec`](exec.md)

Skel saves every session continuously as it runs, so you can [resume it](README.md#resume-a-session) at any time or recover cleanly after a crash. This guide covers desktop/terminal notifications, isolated Git worktrees, detachable background sessions, `--ssh` remote sessions, pruning/exporting, and crash recovery.

<a id="get-called-back"></a>
## Notifications

Skel notifies you when an approval is waiting and when a turn finishes or fails. By default it does so only
while the terminal window is out of focus, and only if the state has lasted a second. A turn that you stopped
sends no notification, and neither does one that is followed at once by a queued message. The text names the
folder, and never a command or an answer.

Ghostty, iTerm2, kitty, WezTerm and Warp show a desktop notification. Other terminals, tmux, Zellij and GNU
Screen ring the bell. To change this, use Codex's settings under `[tui]`:

| Setting | Values |
| --- | --- |
| `notifications` | `true` (default), `false`, or a list of `"approval-requested"` and `"agent-turn-complete"`, which includes failed turns |
| `notification_method` | `"auto"` (default), `"osc9"`, `"osc777"` or `"bel"` |
| `notification_condition` | `"unfocused"` (default) or `"always"` |

If no notification comes, Skel may not know whether the window has the focus, and then it stays silent. Some
terminals report the focus only when it changes, so switch to another window once and back. tmux reports it
only if you ran `set -g focus-events on` before you attached. If that doesn't help, set
`notification_condition = "always"`. In tmux, a `notification_method` that you choose yourself also needs
`set -g allow-passthrough on`.

To play a sound or message your phone, name a command in `config.toml` or a profile in the Skel home:

```toml
[skel]
alert_command = ["sh", "-c", "notify-send Skel \"$SKEL_ALERT in $SKEL_ALERT_FOLDER\""]
```

`SKEL_ALERT` is `needs-approval`, `finished` or `failed`, and `SKEL_ALERT_FOLDER` is the whole path. The
program has to be an absolute path or a name on `PATH`. It runs in the Skel home and is stopped after ten
seconds, or when Skel exits. It doesn't get the keys that your profiles use for models, but it does get other
variables, such as `GITHUB_TOKEN`.

The command follows the same settings, with two differences. It still runs with `notifications = false`, so
you can have it alone; `notifications = []` turns off both. It also runs while your editor is open with
Ctrl+G, when Skel can't send a notification to the terminal.

Only your own files can set the command. Skel ignores `[skel]` in a project's `.codex/config.toml`, with a
warning, and in `/etc/codex`, without one. A trusted project can change the `[tui]` settings, and so when your
command runs.

The desktop window sends [its own notifications](desktop.md#approvals) and doesn't run the command. `exec`,
`--json` and `--plain` send none.

## Work in a worktree

To keep a session's changes apart from your checkout, start it in a Git worktree:

```sh
skel --profile NAME --worktree BRANCH
```

Skel uses the worktree that has `BRANCH` checked out, and starts in the same subfolder you are in. If there is
none, it makes one in `~/.skel-worktrees`, or next to `SKEL_HOME` if you moved that. It also creates the
branch if it doesn't exist: from the remote that has it, or else from the current commit. If several remotes
have it, Skel stops, and you create the branch yourself.

The worktree and its branch stay until you delete them or [prune](#list-prune-and-export-sessions) them. The
desktop window can [apply the changes to your checkout](desktop.md#apply-to-my-checkout).

**Commits need your approval**, as they do in the main checkout, because the sandbox keeps Git's own folder
read-only. That includes the main checkout's `.git`, even if the checkout is in `/tmp` or another folder that
commands may write to, and it also holds when you start below the top of a checkout. To let commands commit
without asking, name the folders in [`writable_roots`](sandbox.md#what-commands-can-do). For the main
checkout, that is its `.git`. For a worktree, name `.git/worktrees/NAME` in the main checkout as well, or
`git commit` still fails.

**Hooks and filters.** The repository's hooks don't run while Skel makes the worktree. If the repository's own
Git configuration names a filter program that the checkout would run, as `git lfs install --local` does, Skel
stops and prints the `git worktree add` command for you to run. Filters from your own Git configuration run as
usual.

**What doesn't work:** starting inside a submodule, repositories whose `.git` is kept elsewhere, and files
that a partial clone hasn't fetched yet. Git 2.36 or later is needed.

## Leave a session running

With `--detachable`, a session keeps running when you close its window, lose the SSH connection or press
Ctrl+Q:

```sh
skel --profile NAME --detachable
```

Other sessions stop with their terminal. To resume or end this one:

| Command | What it does |
| --- | --- |
| `skel resume --profile NAME [ID]` | Resume it, with the last messages, your draft and any approval. Without an ID, Skel takes the latest session of the folder |
| `skel resume --profile NAME --take-over [ID]` | Move it here from another terminal. Only one terminal shows it at a time |
| `skel stop [ID]` | End it, as Ctrl+C would. Without an ID, it has to be the only one running in this folder, or in the one that `--cd DIR` names |

While no terminal shows the session, approvals wait. Nothing can answer one except a key in the terminal that
shows it. Your [`alert_command`](#notifications) still runs.

**When it ends.** The session ends by itself once its turn is done, no message or draft is waiting and every
command it started has exited. `skel resume` then continues from what was saved. After a failed turn it stays,
because only the screen shows why. A server that a command started also keeps it running, since ending the
session would stop the server. Use `skel stop` when you no longer need it.

- The environment stays as it was at the start. A new SSH login forwards its agent through another socket, so
  a `git push` that uses the agent can fail.
- After an update, a running session continues with the Skel it was started with. If the new version can't
  show it, it says so and leaves the session running. `/copy FILE` is refused if either version doesn't know
  it.
- If `logind.conf` has `KillUserProcesses=yes`, the session ends when you log out. Start it with
  `systemd-run --user --scope` there.

Each of these sessions is one process, `skel --host`, and nothing else stays in the background. Its error
output goes to `detached/ID.log` in the Skel home, which is removed when the session ends normally.

**Who can reach it.** Terminals connect through a socket in `/tmp/codex-daemon-UID`. Only your user can open
that folder, and the sandbox hides it from commands. A command that runs outside the sandbox, because you or a
rule approved it, has all your permissions and can reach the socket too. So can a sandboxed command on macOS
if network access is on, as with [other local services](sandbox.md#local-services).

## Work on another machine

To run a session on another machine from this terminal:

```sh
skel --ssh HOST --profile NAME --cd project
```

Skel, its profiles, keys and sessions have to be on that machine. This one only runs your `ssh`. `HOST` is
what you would give `ssh`, and `--cd` is a folder there, relative to your home. Without `--profile`, the Skel
there picks a profile as it would for someone at that machine, and shows which one. An older one may ask for
the option and list its profiles.

If the connection drops, the session [keeps running](#leave-a-session-running) and Skel reconnects: after half
a second at first, then after longer and longer waits of up to two minutes. Press Enter to retry at once, or
Ctrl+C to give up. You return to the same session. No command runs twice, and no prompt is sent twice. For
that reason you type the prompt once the session is open, and not on the command line.

To return later or end the session:

```sh
skel --ssh HOST --profile NAME resume [ID]
skel --ssh HOST stop [ID]
```

Without an ID, name the folder with `--cd`. `skel --ssh HOST sessions` lists the sessions of every folder
there, or of the one that `--cd` names.

- **Keys.** A command over SSH doesn't read your interactive shell's files, so `export DEEPSEEK_API_KEY=…` in
  `.bashrc` may have no effect. Put the variable in `.env` in the Skel home there. [Sandboxed commands can't
  read that file](sandbox.md#secrets).
- **Finding Skel.** Skel is looked for in `PATH`, `~/.local/bin`, `~/.cargo/bin`, `/opt/homebrew/bin` and
  `/usr/local/bin`. Nothing is installed, updated or copied to the other machine.
- **Plans.** Options such as `--verified-chatgpt-account` are about the account on the other machine, and are
  sent again with each connection.
- **Files.** `/copy FILE` writes on the other machine, relative to your home there, and says so.
  `scp HOST:FILE .` brings it here. `/copy` alone uses the clipboard of your own terminal.
- **Unattended runs.** `exec`, `--json` and `--plain` don't work with `--ssh`. Use `ssh HOST skel …`.

Skel doesn't retry if the login fails before the session was first reached, if there is no Skel on the other
machine, or if the session itself ends.

Logins, host keys and other connection settings are those of `ssh`. Skel adds three things unless you have set
them: a keepalive that notices a dead network in little over a minute, a 20-second limit for connecting, and a
local command that tells it when the login is done. It overrides settings that would keep the session from
being shown, such as `RemoteCommand` or `SessionType`. If you share connections (`ControlPath`) without a
`ServerAliveInterval`, Skel opens one of its own, because a shared connection wouldn't notice a dead network.

You can also connect yourself with `ssh -t HOST skel --profile NAME --detachable`, and run it again with
`resume` after a drop. SSH passes on `TERM` but no other variable that identifies the terminal. So only
Ghostty, kitty and a WezTerm that sets its own `TERM` get [notifications](#notifications), and others get the
bell.

## List, prune and export sessions

```sh
skel sessions [list] [--all] [--most N] [--find TEXT]
skel sessions prune [--older-than DAYS] [--all] [--branches] [--apply]
skel sessions export ID (--patch [--recorded] | --trace | --markdown | --atif) [--out FILE]
```

`list` and `prune` look at the sessions of exactly the folder you are in, without its subfolders. `--all`
covers every folder. Sessions that you [archived in the window](desktop.md#several-sessions) are neither
listed nor pruned, and can't be resumed until you unarchive them there. `export` takes a session's ID from any
folder.

`--find TEXT` lists the sessions in which you or the model wrote that text. Case doesn't matter, but spaces
do. It doesn't search commands or their output.

### Prune

`skel sessions prune` only shows what it would remove. Read that list, then add `--apply`: removing can't be
undone. It covers:

- **Sessions** last used more than 30 days ago, or `DAYS`, with their logs and other files. Without `--all`,
  only those of this folder. A session that is running stays, and so does one that a fork still needs. What
  you typed stays in `prompts.jsonl`, which all sessions share and Ctrl+R searches.
- **Leftovers** of ended sessions in any folder, such as logs, saved output and sockets.
- **Worktrees** that Skel made, in any folder. One goes only if no remaining session has its folder there,
  archived ones included, all its files are committed, and a local branch has the commit. Files that Git
  ignores, such as build output or an `.env`, are deleted with it, and the list says how many there are. Other
  worktrees are never touched. While a session is running whose folder Skel can't find out, as before its
  first message, no worktree is removed.
- **Branches** of those worktrees, with `--branches`. This is whatever branch the worktree has checked out,
  even if you created it yourself. It goes only if `git branch -d` accepts it as merged, and never if it is
  the main branch. Skel prints the command that recreates it.

Without `--apply`, the list can include a session that has to stay because a fork needs it. A line below the
list says so. The exit code is 1 if something couldn't be removed.

### Export

| Option | What it writes |
| --- | --- |
| `--patch` | The session's changes, for `git apply` |
| `--markdown` | What you and the model said, with a line for each command and each edited file |
| `--atif` | The instructions, messages, thoughts, calls, results and token counts, for tools |
| `--trace` | The session's record as JSON lines, for a bug report |

**Only `--trace` removes keys and names.** Read any export before you share it. Without `--out` it goes to
stdout. With it, Skel creates a file that only you can read, and refuses one that already exists.

**`--patch`** normally compares the session's folder with the commit that the session started at. It includes
new files, but none that Git ignores. In a worktree of its own, that is the session's work. In a checkout that
you share with it, your own later changes are in the patch too.

If the session didn't start at a commit, or its folder is gone, Skel says so and builds the patch from the
session's record. It also does that if Git took more than two seconds to answer as the session started,
because the record then has no commit, branch or remote. `--recorded` always does it. Such a patch has only the
edits that Skel made with its patch tool, and nothing that commands changed, such as `sed -i` or a formatter.
If a command moved lines between two of those edits, a hunk can land in the wrong place: `git apply --check -v`
reports an offset for it. Where the session replaced a file of yours as if it were new, Git refuses the patch
while your file is still there.

**`--markdown`** leaves out what commands printed, the model's thoughts, and its calls to `read` and to MCP
servers.

**`--atif`** writes [ATIF](https://docs.harborframework.com/agents/atif) version 1.7, which tools such as
Harbor read. It works for a session that was cut off too. The tool declarations aren't in it, and pictures
become `[not text]`.

**`--trace`** replaces the keys that Skel recognizes, your home, the session's folder, your user name and the
machine's name. It can miss a key. The conversation stays, with prompts, code and command output, so read the
file before you send it.

## After an interrupted command

If Skel or the machine crashed while a command, a patch or a tool of an [MCP server](mcp.md) was running,
nobody knows how far it got. When you resume, Skel names what was cut off and asks whether to continue. This
includes a command that was still running in the background of an unfinished turn.

1. Look at the files, at what is still running, and at anything else the command changes.
2. Say yes. Skel doesn't run anything a second time. It tells the model that the outcome is unknown and that
   it should check first.

Until you answer, nothing goes to the model, and messages you type are queued. In the terminal interface and
the window you can also tell Skel what to do instead: that goes to the model, and the queued messages come
back to you. At the plain prompt, anything but `y` or `yes` is a no. After a no, Skel closes the session and
asks again next time.

An unattended run has nobody to ask, so it ends with exit code 2 and changes nothing. Once you have checked,
resume it with `--confirm-cut-off` and the session's ID:

```sh
skel resume --profile NAME --json --confirm-cut-off THREAD_ID "Go on."
```

The option works with `--json`, `--plain` or redirected input. In the terminal interface and with `--ssh` it
is refused, because Skel asks you there.

Even so, the model can ask for the same action again in a later step. If the record itself is damaged, which a
power loss can cause but the end of a process cannot, the session can't be resumed. Start a new one.

### Leftover `.skel-*.tmp` files and folders

A crash can leave something named `.skel-*.tmp` in your project. What to do depends on whether it is a file or
a folder, so check with `ls -ld`:

- **A file** next to one of yours is a patch that wasn't finished. Delete it once no session is working there.
- **A folder** at the top of a checkout comes from the desktop window, which moves your files there while it
  applies, undoes or rewinds changes or switches branches. After a crash it can hold the only copy of them.
  **Don't delete it.** The files are named by number, so look inside each one, compare it with `git status`,
  and move it back.

### If the disk is full

When a session can't be saved, Skel warns you once, and once more when saving works again. Until then it runs
no tool calls and tells the model so, and the turn ends if the results can't be saved either. What is missing
is kept only in memory, so free some space before you quit.

### What is saved, and when

Skel waits for the model's complete response. If it contains tool calls, Skel writes all of them to the
session file and syncs it to disk before it runs the first. It then runs them in order and syncs each result
before it starts the next one. So after a crash the file shows which calls had finished. This doesn't apply to
`--ephemeral` sessions, or to calls saved by versions that didn't record them this way.

Up to eight calls run at the same time if none of them can change anything. These are commands with nowhere to
write, no network and nothing that lets them out of the sandbox, such as a rule, an approval or
`allow_unix_sockets`, and also `read` if the profile itself is read-only. A command that is moved to the
background keeps running beside later calls.

When you resume, Skel reads the whole session file, including what was compacted since, and adds a result for
each call that has none:

- **Outcome unknown** for a command, a patch or an MCP tool that may have run completely, partly or not at
  all.
- **Not finished** for a call that never started or can't change anything, such as `read`. The model may send
  it again.

### How patches are written

On Linux, `apply_patch` replaces a file as a whole: it writes the new text to a temporary file, syncs it and
renames it. After a crash or a power loss you have either the old file or the new one, and once the result is
recorded, the change is on disk. Deleted files and new folders are synced too.

A patch of several files isn't all or nothing. A crash can leave some of them changed and the rest not.

In these cases Skel overwrites the file in place and then syncs it, so a crash in the middle can leave **a mix
of old and new text**:

- any file on macOS and Windows;
- a file with several names (hard links), so that all of them get the change;
- a file in a folder that Skel may not write to, or one that is mounted on its own, as in a container;
- a file that you approved a patch for outside the sandbox;
- a file whose owner, mode, flags or extended attributes Skel can't copy: one that belongs to another user,
  has the setuid or setgid bit or, inside the sandbox, belongs to a group other than your main one;
- a new file on NFS;
- a file on another machine that runs an older `skel exec-server`.

A program that has the old file open sees the change only after it opens the file again, and a container that
mounts that single file only after the next mount. If another session hides the file from its commands or
mounts it read-only, the commands that are already running lose that protection, as they also do when an
editor saves this way.

## When a model repeats itself

A model can get stuck and make the same call again and again. If Skel ends a turn for that reason, tell the
model what to do instead, or ask it to go on. The counts start again with each turn.

**The same call with the same result.** Only calls in a row count, with no other call between them. A group of
up to eight calls that repeats as a whole counts too:

- From the third time on, the result warns the model.
- From the sixth time on, Skel doesn't run the call and tells the model so. It runs again after other work.
- The turn ends after three steps in a row with nothing but refused calls. It also ends at the fourth step
  that contains one, unless there were two steps in a row without any in between.

Results count as the same if they differ only in times, process IDs, hashes, long random IDs or the names of
temporary files. Any other number, a version or a date makes them different. A different patch starts the
count again.

Waiting isn't a loop, so `wait_command` and commands that run `sleep` with a number reset the count. They do
count if they fail before they wait, for example because of wrong arguments or a process that doesn't exist.

**Calls that can't run.** The turn also ends after eight steps in a row in which a wrong call, such as an
unknown tool, kept everything from running. A call that runs, or an answer without a call, starts that count
again. `--ephemeral` sessions don't check calls before they run, so they don't have this limit.

The limits for repeated calls come from
[Plank](https://github.com/aovestdipaperino/plank/blob/main/docs/LOOP-FINDINGS.md), which found them with
recorded loops of other models. They have no settings, but you can turn off the guard:

```toml
[features]
skel_repeat_guard = false
```

This has to be in your own settings, because a [project](sandbox.md#project-settings) can't turn it off. The
guard is on by default, also for `--ephemeral` and `--codex-defaults`. You can change it between resumes,
since it affects neither the prompt nor the tools.
