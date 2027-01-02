# MCP servers

Part of [Skel Documentation](README.md) · Next: [Local Services](local-services.md)

An MCP server is a local program that exposes extra tools to the model, such as an issue tracker or database query tool. MCP servers are supported on Unix systems (Linux and macOS). Skel starts only servers that you have reviewed and approved as [extensions](extensions.md). Each server runs inside the OS sandbox with no network access unless you explicitly grant more. The model sees only the tools you allowlist in `extension.toml`, and Skel asks for your approval before each call. Until you add a server, requests to the model stay unchanged.

## Add one

1. Make a folder for the server in the Skel home. If its program isn't installed on this machine, put it there
   and make it executable:

   ```sh
   mkdir -p ~/.skel/extensions/mcp/tracker
   cp ./server ~/.skel/extensions/mcp/tracker/
   chmod u+x ~/.skel/extensions/mcp/tracker/server
   ```

2. List what the server [may do](#permissions) in `extension.toml`, in the same folder:

   ```toml
   # ~/.skel/extensions/mcp/tracker/extension.toml
   description = "Issues from our tracker"
   may = [
     "run ./server --stdio",
     "network tracker.example.com",
     "variable TRACKER_TOKEN",
   ]
   ```

   For an installed program, write its whole path, as in `run /usr/bin/node /opt/tracker/index.js --stdio`.

3. Look at what Skel shows you, and approve the server:

   ```sh
   skel extensions approve mcp/tracker
   ```

4. Start a session. It names the tools that the server has, or the first 20 of them:

   ```text
   MCP server tracker is ready and speaks MCP 2025-06-18. The model may use none of its tools.
   Its extension.toml does not list issue_find, issue_get
   ```

5. Add those that the model should get to `may`. The file has changed, so approve the server again:

   ```toml
     "tool issue_find",
     "tool issue_get",
   ```

The terminal interface and the window also [ask you](extensions.md#in-a-session) about new and changed servers
when a session opens. After a yes the server starts at once. If the model has already been sent something, it
starts with the next session instead, so that the model's tools stay the same.

### Permissions

| In `may` | What it allows |
| --- | --- |
| `run PROGRAM ARGUMENTS` | Start this program, in the sandbox and without network access. It can read and write what the session's commands can. Every server needs this line, and only one |
| `network` | Use the whole network, including services on this machine |
| `network HOST` | Reach only this host. The rules are those for [sites](sandbox.md#sites): `*.example.com` stands for every host below `example.com`, and a server on your own network needs its address instead of a name. Each host has a line of its own. The server has to use Skel's proxy, as most programs do when `HTTPS_PROXY` is set |
| `unsandboxed` | Run without a sandbox. **The server can then do whatever you can.** Docker and other programs that use Unix sockets need this |
| `variable NAME` | Get the value of this environment variable. Without it, a server gets only the usual ones, such as `HOME` and `PATH`. Skel refuses the keys of your models |
| `tool NAME` | Offer this tool to the model, by the name that the server gives it |

There is no permission for a single folder, because Skel couldn't enforce it.

**The `run` line** can have up to 200 characters, with one space between its words. The program is a whole
path, or `./FILE` in the extension's folder, where the server also starts. Skel doesn't search `PATH` for it.
No shell reads the line, so `~`, `$HOME` and `*` stay as they are, and quotes are refused. Skel also refuses
`..`, programs that only start another one, such as `env`, and code for a shell or an interpreter, as in
`sh -c`, `python -c` or `node -e`. Put such code into a script in the folder. Skel recognizes only the common
shells and interpreters.

**The value of a `variable`** comes from `~/.skel/.env`, or else from the shell that started Skel. If it is
set in neither, the server starts without it and the session says so. As soon as the extension is in its
folder, approved or not, commands [can't see the variable](sandbox.md#secrets) any more.

### Tools that Skel leaves out

Skel doesn't offer a tool whose description and arguments take more than 8,000 bytes, whose arguments your
provider can't handle, or whose plain name duplicates a tool already exposed by an earlier MCP server. All MCP
tools together may take 64,000 bytes of a request, or a tenth of the context window if that is less. The
session names each tool that is left out, and warns if `extension.toml` lists a `tool NAME` that the server
doesn't expose or if `mcp_unattended` names a `server/tool` not listed in any starting server's
`extension.toml`.

### Import from Claude Code or Codex

`skel extensions import` takes the servers in `~/.claude.json` and `~/.codex/config.toml`, or in a file that
you name, such as `.mcp.json`. It writes an `extension.toml` for each, with a `run` line and its variables,
and starts nothing. Add `network` if the server needs it, and go on with step 3. Skel can still refuse a
server there, for example because it runs `bash -c`.

- Skel doesn't copy the values of variables, because they are often keys. Put them into `~/.skel/.env`.
- It names the servers that it leaves out: those over HTTP, and those whose program is missing or whose
  command has a space inside a word or seems to contain a key. Servers that Claude Code has for a single
  project are left out without a word.
- It ignores working folders, lists of tools and time limits, and copies a `${VAR}` as it stands.

Skel can also read a project's [`CLAUDE.md`](sandbox.md#project-instructions).

<a id="each-call-asks-you"></a>

## Skel asks before each call

The approval names the server and the tool, shows everything that is sent, and notes `runs: outside the sandbox`
for `unsandboxed` servers. You can say yes just this once, or for any use of this tool until the session ends.
The plain prompt offers only the first. The longer yes ends early if the server started again and the tool's
description or arguments are different. Nothing else answers for you: no `approval_policy`, no automatic
reviewer, and no claim by the server that a tool only reads.

**When nobody can be asked**—in `skel exec`, with `approval_policy = "never"`, or with a granular
`approval_policy` that disables rule approvals or MCP elicitations—the model gets only the tools that your own
settings name, and uses them without a question:

```toml
# In a profile or in ~/.skel/config.toml. A project can't set it.
[skel]
mcp_unattended = ["tracker/issue_find"]
```

The tool also has to be in the server's `extension.toml`. Where you can be asked, the setting does nothing.

**There are no MCP tools** in a session that starts [read-only](exec.md#read-only), in one whose [commands run
on another machine](routes.md#run-commands-on-another-machine), and with `--ephemeral`, which keeps no record
of the calls. If you turn on read-only with Shift+Tab, Skel refuses each call before it reaches a server.
Servers that are already running keep running.

<a id="what-holds-a-server"></a>

## What Skel checks and limits

A server runs from the [copy that you approved](extensions.md#what-an-approval-covers), and Skel checks that
copy at each start. It also checks and limits these:

- **Files elsewhere.** The approval covers files outside the folder that the `run` line names, and the
  interpreter in the first line of a script, even one that `env` finds. If one of them changed, is new or is
  gone, the server doesn't start until you approve it again. Files that only root can change, such as
  `/usr/bin/node`, don't count. If a link of yours leads to one, as in a virtual environment, only its target
  counts. Skel refuses a file of yours that has a hard link or is larger than 512 MB. If the server itself
  writes to such a file, for example a database, name the folder or pass the path in a `variable`. Otherwise
  it needs a new approval each time.
- **Files that commands can change.** Skel doesn't start a server if a path in its `run` line, or in the first
  line of a script that it runs, leads to where the session's commands can write, such as the project or
  `/tmp`. That includes paths inside an argument, as in `--config=PATH`, links and, on Linux, other mounts of
  the same files. The server's `PATH` leaves out such folders. What counts is what the profile lets commands
  write, not what you allow during the session. Under `danger-full-access` Skel doesn't check this, because
  commands could change the approval as well.
- **The sandbox.** The rules for files are those for commands, or stricter. A server can't read Skel's keys,
  its saved sessions or the logins of other programs, even if `commands_may_see` opens them for commands. In
  the Skel home it can write only its own temporary files. If commands can write anywhere, a server still
  writes only in the project and the temporary folders. Without a working sandbox it doesn't start.
- **Temporary files.** `TMPDIR` is a folder of the server's own, which Skel deletes when the server ends.
  Sandboxed commands and other servers can read it, but not write there.
- **The end.** A server ends with the session, even if Skel is killed. An `unsandboxed` one can leave a
  process behind on purpose, by giving it a session of its own. On macOS a sandboxed one may be able to do
  that too, which nobody has tested.
- **Time.** A server gets 30 seconds to start, or 60 if it never answers, and five minutes for a call. No
  setting changes that.

If a server ends by itself, Skel starts it again before the model's next request, up to three times in a
session. It doesn't repeat the call that was running, and tells the model that it failed. If Skel was killed
during a call, the resumed session [asks you before it continues](sessions.md#after-an-interrupted-command),
and the model reads that the outcome is unknown.

## What it does not protect against

The [limits for every extension](extensions.md#what-it-does-not-protect-against) apply here too. For a server
there is more:

- **What it does with its access.** With `network` and a token, a server can do whatever the token allows.
  `network HOST` limits where it connects, not what it does there. The approval of a call shows what is sent
  to the server, not what it does afterwards.
- **What its program loads.** The approval doesn't cover an interpreter's modules, the contents of a folder
  that `run` names, what a variable points to, or what `npx` and `uvx` download at each start. `pnpm` and `uv`
  may also hard-link such a module into the project, where a command can change it. Install a server first and
  name its program, or copy what must not change into the extension.
- **A change at the last moment.** Skel looks at a file right before it starts the program that reads it, and
  doesn't notice a change after that.
- **`/tmp`.** A server that writes there instead of in `TMPDIR` shares its files with commands.
- **What it tells the model.** Descriptions and results are the server's own words. Skel limits their length,
  passes on only text, and writes invisible characters as numbers for the model as it does for you. The text
  can still try to mislead the model. That is why each call needs your approval and each command has its
  sandbox.

## What is not supported

Skel uses only the tools of a server. It ignores instructions, resources, prompts, images and background
tasks, and a server can't ask you or the model anything. Servers over HTTP and their sign-in are not
supported.

`[mcp_servers]` in a settings file does nothing, whether the file is yours, a project's or on another machine.
Skel still reads yours, so a mistake in it keeps Skel from starting.

Skel speaks MCP 2026-07-28, and with older servers the versions back to 2024-11-05. An old server that doesn't
answer the new greeting takes up to ten seconds longer to start. Your first message waits until every server
is ready or has failed. Esc ends the wait and the turn.

To test this without a model, run the [fixture](../../scripts/verify_skel_mcp.py), which starts hostile
servers in the real sandbox:

```sh
python3 scripts/verify_skel_mcp.py --binary codex-rs/target/debug/skel
```
