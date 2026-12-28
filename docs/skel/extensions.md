# Extensions

Part of [Skel's guide](README.md).

An extension is something you add to Skel: a panel for the window, a skill or an MCP server.
**This version only has the approval. Nothing loads an extension yet**; each kind follows with a
page of its own.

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
description = "What this session costs"
may = ["session"]
```

| In `may` | What it allows |
| --- | --- |
| `session` | See what the session used, and its limits |
| `run PROGRAM` | Run this program as you, outside the sandbox |
| `network HOST` | Connect to this host |
| `variable NAME` | Get the value of this environment variable |

Skel refuses an extension that asks for anything else.

## Approve it

```sh
skel extensions                  # what there is, and what waits for you
skel extensions show NAME        # what it may do and what is in it
skel extensions approve NAME     # the same, then the question
skel extensions revoke NAME      # forget the yes
```

Where two kinds have the same name, write `skill/NAME`. `approve` asks on your terminal and takes only
`yes`. It has no option that answers for you. Without a terminal, or in a command of a session, it
approves nothing and exits with 3.

If you approved an earlier version, you see what is different: the files that were added, removed or
changed, permission bits and, right above the question, what it may do now that it could not. Files that are not text or
are longer than 64 KB are named, not shown. So is the rest once 256 KB are shown.

## What a yes covers

- **Everything.** The kind, the name, the rights, and each file's path, permission bits and bytes.
  No file is skipped, hidden ones included. Empty folders are not part of an extension.
- **A copy.** Skel reads the folder once, shows you that, and keeps those bytes in
  `~/.skel/extension-approvals`. It loads this copy, checked against its SHA-256, and never the folder.
- **Until something changes.** A changed extension is not loaded, in its old version either, until you
  approve the new one. One whose folder is gone is not loaded. A damaged approval is none.

Skel refuses an extension with a link, a hard link, a socket or another special file, a set-user or
set-group bit, or a name that is not UTF-8, has invisible characters or differs from another only in case
or accents. It also refuses more than 2,000 files and folders, a file over 8 MB or 32 MB in all.
Approvals do not count if others on the machine can write to the Skel home.

**A project has no say.** Skel looks for extensions in your home only.

## What it does not protect against

- **A command you let run outside the sandbox has your own rights.** It can write an approval as you can,
  and so can any other program you run, and every command under `danger-full-access`.
- **What an extension does with its rights.** Skel shows you what it asks for. Whether to trust it is up
  to you, and `description` is only its own word.
- **What a program fetches.** With `run`, the approval covers the program's name and arguments, not the
  program itself or what it downloads.
- **A Skel home that is a link in a folder that commands can write**, such as `~/.skel` linked elsewhere
  in a session that works in `~`. A command can replace the link, and with it all of your settings. Work
  in a folder below it, or make the home a real folder.
