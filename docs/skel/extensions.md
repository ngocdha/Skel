# Extensions

Part of [Skel's guide](README.md).

An extension is something you add to Skel: a [panel](desktop.md#panels) for the window, a
[skill](skills.md) or an [MCP server](mcp.md).

Skel loads an extension only if you approved it, byte for byte. Any change asks again.

## Add one

Put it in a folder of its own in the Skel home:

```text
~/.skel/extensions/panel/NAME/
~/.skel/extensions/skill/NAME/
~/.skel/extensions/mcp/NAME/
```

A name has `a-z`, `0-9`, `-` and `_`. If the extension needs to do more than its kind does, the file
`extension.toml` in its folder says so:

```toml
description = "Issues from our tracker"
may = ["run ./server --stdio", "variable TRACKER_TOKEN", "tool issue_find"]
```

| For | In `may` | What it allows |
| --- | --- | --- |
| A panel | `session` | See the tokens, requests and money that the session of its window used, and its limits. Nothing that was said in it |
| An MCP server | `run PROGRAM ARGUMENTS` | Start this program in the sandbox of the session's commands, without the network. Name it by its whole path, or as `./FILE` in the extension. Skel looks it up nowhere else and starts it in the folder of the approved copy. No shell reads the line, so there are no quotes, and code as in `sh -c` is refused |
| An MCP server | `network` | Use the network from there, to any host |
| An MCP server | `network HOST` | Reach this host alone, or all below it as in `network *.example.com`, [by Skel's proxy](mcp.md#add-one) |
| An MCP server | `unsandboxed` | Start outside the sandbox. **It can then do whatever you can** |
| An MCP server | `variable NAME` | Get the value of this environment variable. Without it the program gets the usual ones alone, such as `HOME` and `PATH`. The keys of your models are refused |
| An MCP server | `tool NAME` | Offer the model this tool. [Each call asks you](mcp.md#each-call-asks-you) |

A skill can ask for nothing. A script in it runs only as a command that the model writes, in your
sandbox and with your approvals. Skel refuses an extension that asks for anything else. There is no right
for one folder, since nothing would hold a program to it.

## Approve it

```sh
skel extensions                  # what there is, and what waits for you
skel extensions show NAME        # what it may do and what is in it
skel extensions approve NAME     # the same, then the question
skel extensions revoke NAME      # forget the yes
```

Where two kinds have the same name, write `skill/NAME`. `approve` asks on your terminal and takes only
`yes`. No option answers for you. Without a terminal, or in a command of a session, it approves
nothing and exits with 3. That is there against mistakes: a program can open a terminal of its own
and type in it. What stops a command of a session is the sandbox, in which it cannot write an
approval.

What matters most is right above the question: what the extension may do, and how many of its files
you are not shown. If you approved an earlier version, you see what is different.

- **`not shown`** names what is not text, or too much to read here: over 64 KB of changes in a file,
  256 KB in all, or 100 files. `extension.toml` comes first, then programs and `SKILL.md`, then the
  rest.
- **`look closely`** names what is easily missed: a line that reads as before and is not, other line
  ends, characters that do not show, a very long line, text behind many empty lines, and letters of
  another alphabet in a word or a name.
- **`elsewhere`** names the files outside the extension that the command of a server names. Skel shows
  their sizes and not what is in them.

The [desktop window](desktop.md#panels) asks the same about whatever waits, once the session is there,
and the terminal interface about skills and MCP servers. What matters most is at the top there, and a yes
counts as one at a terminal does. The skills come first and then the servers, one question at a time. A
no ends those of its kind alone, and the next session asks again. For one that may leave the sandbox or
use the network a digit only marks an answer, and Enter gives it: the model can ask for something with
the same key right before.

## What a yes covers

- **Everything.** The kind, the name, the rights, and each file's path, permission bits and bytes.
  No file is skipped, hidden ones included. Empty folders are not part of an extension.
- **What the command of a server names elsewhere**, by its bytes: a program, a script, a settings file,
  and the interpreter in the first line of a script. [Skel looks at them](mcp.md#what-holds-a-server) at
  each start of the server, unless only root can change them.
- **A copy.** Skel reads the folder once, shows you that, and keeps those bytes in
  `~/.skel/extension-approvals`. It loads this copy, checked against its SHA-256, and never the folder.
  A program finds its files in `~/.skel/extension-files`. Skel puts them right at each start, and
  whatever was written beside them is gone then.
- **Until something changes.** A changed extension is not loaded, in its old version either, until you
  approve the new one. One whose folder is gone is not loaded. A damaged approval is none. A session
  looks at the folder once, as it starts, so a change counts from the next one on. What you revoke
  goes sooner: a panel with the next numbers that it would get, a skill with the model's next step, an
  MCP server within seconds.
- **You, on this machine.** A home that you clone, or copy to another machine, brings no approvals
  along. Approve them again there. Many containers have no machine ID: a yes that you give in one
  counts in every other place without an ID.

Skel refuses a skill [without a proper `SKILL.md`](skills.md#add-one), and any extension with a link, a
hard link, a socket or another special file, a set-user or set-group bit, a file that others can write
to, or a name that is not UTF-8, has invisible characters or differs from another only in case or
accents. It also refuses more than 2,000 files and folders, a file over 8 MB or 32 MB in all, and `run`
with `..`, with a program such as `env`, which only starts another one, with code for an interpreter, or
with a file elsewhere over 512 MB. Your group may write to the files, but not to the Skel home: approvals
do not count if anyone else on the machine can write there.

**A project has no say.** Skel looks for extensions in your home only.

## What it does not protect against

- **What runs outside the sandbox has your own rights.** It can write an approval as you can. That is
  a command or a patch that you let out of the sandbox, every command under `danger-full-access`, any
  other program you start, and an MCP server with the right `unsandboxed`. A command that you let
  write in `~` can change what such a program does, as in `~/.bashrc`.
- **What an extension does with its rights.** Skel shows you what it asks for. Whether to trust it is up
  to you, and `description` is only its own word.
- **What a program loads and fetches.** With `run`, the approval covers the extension's own files, the
  words you saw and the files that they name. What these load or download by themselves can change
  without asking again, such as the modules of an interpreter.
- **A `~/.skel` that is not there.** If you set `SKEL_HOME`, a session that works in `~` can make one,
  and a Skel that you start without the variable takes it. Work in a folder below `~`.
- **A name of the home that Skel does not find.** It follows links and, on Linux, other mounts of the
  same file system. An overlay, or a file system that a program or a server offers, such as `bindfs`,
  can show the same files as files of its own. Nothing keeps commands from them there.
- **A second mount of the home made while a command runs.** Skel reads the mounts at each launch, so a
  mount you or the system add after a command has begun is not kept from that command until the next one.
- **A copy of the home on the same machine.** A snapshot or backup of the home is a readable copy of its
  keys, as it is not where the home is, and pointing `SKEL_HOME` at it brings the approvals along.
