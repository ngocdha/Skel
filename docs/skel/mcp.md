# MCP servers

Part of [Skel's guide](README.md).

An MCP server gives the model more tools: those of an issue tracker, a database, a program of
yours. Skel starts servers on your machine that you [approved as extensions](extensions.md), and asks
you before each call. It has none until you add one, and the model's requests are then as they were.

## Add one

A server is a folder in the Skel home with one file that says what it may do:

```toml
# ~/.skel/extensions/mcp/tracker/extension.toml
description = "Issues from our tracker"
may = [
  "run ./server --stdio",
  "network",
  "variable TRACKER_TOKEN",
  "tool issue_find",
  "tool issue_get",
]
```

`./server` lies in the same folder. A program that is installed elsewhere is named by its whole path,
as in `run /usr/bin/node /opt/tracker/index.js --stdio`. Put a small script into the folder instead of
`sh -c`, `python -c` or `node -e`, which Skel refuses. It knows the usual shells and interpreters only.
Then approve it:

```sh
skel extensions approve mcp/tracker
```

The terminal interface and the window also ask you, as a session begins, about each server that waits,
until you say no. With a yes it starts at once. If the model was asked something already, it starts
with the next session, so that the model's tools stay as they are.

| In `may` | What it allows |
| --- | --- |
| `run PROGRAM ARGUMENTS` | Start this program in the sandbox. It can read and write there what a command of the session can, and has no network. No shell reads the line, so there are no quotes |
| `network` | The network, all of it, also what listens on this device |
| `network HOST` | This host alone, or all below it as in `network *.example.com`. The server's only way out is a proxy of Skel's, so it has to go by `HTTPS_PROXY`, as most programs do. Name each host in a line of its own |
| `unsandboxed` | No sandbox. **The server can then do whatever you can.** Docker, a browser and what needs Unix sockets want this |
| `variable NAME` | The value of this environment variable, from the shell that started Skel or from `~/.skel/.env`. Without it a server gets the plain ones alone, such as `HOME` and `PATH`. The keys of your models are refused. Commands [no longer see it](README.md#secrets) |
| `tool NAME` | Offer the model this tool, by the name that the server gives it |

**Only the tools you name exist for the model.** You need not know the names at first: approve the
server without any, and the session says which it has. A tool whose arguments cannot be put in the way
the provider takes, or that says more than 8,000 bytes of itself, is left out, and the session names
it. All tools together may take 64,000 bytes of a request or a tenth of the model's window, if that
is less.

**From Claude Code or Codex.** `skel extensions import` takes the servers that these have in your home, or those
of a file such as `.mcp.json` that you name. Each then waits for your approval. It copies no value of a variable,
since that is often a key, and leaves out servers over HTTP. For the instructions of a project that has only a
`CLAUDE.md`, put `project_doc_fallback_filenames = ["CLAUDE.md"]` in your `config.toml`.

## Each call asks you

The question names the server and the tool and shows all that is sent. A yes is for this once, or for
any call of that tool until the session ends. That one is over as soon as the tool says something else
of itself, which can only be after the server started again. No `approval_policy`, no hint of the
server's that a tool only reads and no automatic reviewer answers for you.

**Where nobody can be asked**, as in `skel exec` and with `approval_policy = "never"`, only the tools
that your own settings name are offered, and they are called without a question:

```toml
# in a profile or in ~/.skel/config.toml. A project cannot set it.
[skel]
mcp_unattended = ["tracker/issue_find"]
```

With [`--read-only`](exec.md#read-only) and after Shift+Tab the model has no such tool. An
`--ephemeral` run, which records no calls, has none either, nor a session whose
[commands run on another machine](routes.md#run-commands-on-another-machine).

## What holds a server

- **What you approved.** It starts in the approved copy, checked against its digest at each start. Any
  change to the folder asks again. `skel extensions revoke` ends a running server within seconds.
- **The files that it names elsewhere.** The question shows each file outside the folder that the
  `run` line names, and the interpreter in the first line of a script, also one that `env` finds. If
  one changed since your yes, is new or is gone, the server does not start until you approve it again.
  Files that only root can change are left out, such as `/usr/bin/node`, and of a link of yours to one,
  as in a virtual environment, only where it leads counts. A file of yours with a hard link is refused.
  One that the server writes to, such as a database, would ask you each time: name its folder, or hand
  the path over in a `variable`.
- **No program that a command could have changed.** Skel refuses a server if a whole path in these
  lines, whatever stands before it, as in `--config=PATH` or `[PATH,PATH]`, leads to where commands of
  the session can write, such as the project or `/tmp`. It follows links and, on Linux, a second mount
  of the same files. Such folders are left out of the `PATH` that a server gets. What counts is what
  the profile lets commands write, and not what you grant one later.
- **The sandbox**, as strict as that of the session's commands: Skel's keys and logins stay out of
  sight, and nothing can be written in the Skel home. If the commands have the whole disk, a server
  still has the project and the temporary folders alone. If no sandbox can be made, it does not start.
  The Skel that runs makes it, whatever program is at its path by then.
- **A temporary folder of its own** as `TMPDIR`, where no command can write. It goes with the server.
  The session's commands and other servers can read what is in it.
- **Its end.** It ends with the session. Skel closes its input, and stops it if that is not enough,
  also when Skel itself was killed. Only what an `unsandboxed` server puts out of reach on purpose,
  in a session of its own, can stay.

A server that ended is started again, three times in a session, and no call is sent again. The model
reads that the call failed. If Skel was killed in the middle of a call, the session
[asks you before it goes on](sessions.md#after-an-interrupted-command), and the model reads that the
outcome is unknown.

## What it does not protect against

- **What a server does with what it gets.** With `network` and a token it can do what the token
  allows. `network HOST` holds it to the host, and not to what it does there. The question shows what is sent to it, not what it then does.
- **What a program loads.** The approval covers the extension's files, the words you saw and the files
  that they name. It does not cover what these load, such as the modules of an interpreter, what is in
  a folder that you name, what a variable leads to, or what `npx`, `uvx` and the like fetch at each
  start. `pnpm` and `uv` can give such a module a second name in the project by a hard link, and then
  a command can change it. Install a server first and name its program, or put what you want to be sure
  of into the extension.
- **A change at the very moment of the start.** Skel looks at a file right before it starts the
  program that reads it.
- **`/tmp` by its name.** A server that writes there, and not in `TMPDIR`, shares it with commands.
- **What it says to the model.** The words of a tool and its results are the server's. Skel bounds
  them, takes text alone and gives characters that draw nothing as numbers, as it shows them to you,
  but the text can still try to talk the model into something. Each call of a tool asks you, and each
  command has its sandbox.

## What Skel leaves out

Servers over HTTP with their sign-in, and everything of MCP that is not a tool: a server cannot ask
you or the model anything, and its instructions, resources, prompts, images and work in the background
are dropped. `[mcp_servers]` in a settings file does nothing, in yours, a project's or that of another
machine. Yours is still checked with the rest of the file, so a mistake in it stops the start.

Skel speaks MCP 2026-07-28, and the older protocols down to 2024-11-05 with a server that does not
know it. Such a server can take ten seconds longer to start, if it does not answer to the new one. The
first request waits until each server is ready or has failed, and Esc ends the wait.

The code is [mcp.rs](../../skel/cli/src/mcp.rs) for a session and
[serve.rs](../../skel/cli/src/mcp/serve.rs) for the process that stands beside each server.
[The fixture](../../scripts/verify_skel_mcp.py) drives hostile servers in the real sandbox:

```sh
python3 scripts/verify_skel_mcp.py --binary codex-rs/target/debug/skel
```
