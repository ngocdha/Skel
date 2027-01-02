# Extensions

Part of [Skel Documentation](README.md) · Next: [Skills](skills.md)

An extension adds capabilities to Skel—either instructions for the model, external tools, or a live status panel in the desktop window. Extensions are supported on Unix systems (Linux and macOS). There are three kinds:

| Kind | What it adds | What it can do |
| --- | --- | --- |
| [Skill](skills.md) | Instructions and files for the model | Nothing by itself. If the model runs one of its scripts, that is a command like any other, with the sandbox and your approvals |
| [MCP server](mcp.md) | Tools for the model | It is a program that Skel starts, in the sandbox and without network access unless you allow more |
| [Panel](desktop.md#panels) | A few lines in the desktop window | If you allow it, it sees what its session used and your limits. It never sees the conversation |

Skel loads an extension only if you approved it exactly as it is. If one of its files changes, Skel asks
again. It looks for extensions only in the Skel home, so a project can't add one.

## Add one

Put it into a folder of its own in the Skel home:

```text
~/.skel/extensions/skill/NAME/
~/.skel/extensions/mcp/NAME/
~/.skel/extensions/panel/NAME/
```

`NAME` has up to 64 characters from `a-z`, `0-9`, `-` and `_`, and starts with a letter or a digit.
[Skills](skills.md#add-one) have a stricter rule.

If the extension needs permissions, list them in `extension.toml` in the same folder:

```toml
# ~/.skel/extensions/mcp/tracker/extension.toml
description = "Issues from our tracker"
may = ["run ./server --stdio", "variable TRACKER_TOKEN", "tool issue_find"]
```

`description` is a single line of up to 200 characters, and `may` takes up to 40 permissions (each permission value up to 200 characters; `tool NAME` up to 128 characters). A server needs
`run` and can ask for [several others](mcp.md#permissions). A panel can only ask for `session`, to see the
tokens, requests and money that its session used, and your limits. A skill can't ask for any. Skel refuses an
extension with anything else in this file.

If the extension comes with a program, make that file executable before you approve it, as with
`chmod u+x ~/.skel/extensions/mcp/tracker/server`. Doing it later counts as a change.

## Approve it

```sh
skel extensions                        # list them, and say which need your approval (same as `skel extensions list`)
skel extensions approve mcp/tracker    # show one, then ask
skel extensions show mcp/tracker       # show it without asking
skel extensions revoke mcp/tracker     # take the approval back (works even if the folder was already deleted)
skel extensions import [FILE]          # import MCP server entries from Claude Code, Codex, or a JSON file
```

You can leave out the kind if no other extension has the same name.

`approve` reads directly from `/dev/tty` (discarding any typed-ahead or pasted input) and accepts only `yes`. No option answers for you. After any other answer,
without a terminal, on a non-Unix platform, or in a command that a session runs, it approves nothing and exits with 3. This only
prevents mistakes, since a program can open a terminal of its own and type into it. What stops a session's
commands is the sandbox, where they can't write an approval.

`revoke` also works if the extension's folder has already been deleted (removing its lingering approval record), and exits with 0 if the extension was not approved.

You see all files of a new extension and what it may do. If you approved an earlier version, you see what is
different. Once an extension is approved as it is, `show` only says so. You find its permissions in its
`extension.toml`.

What it may do comes last, right above the question. Read these lists as well:

- **`not shown`** names files that you don't get to see, because they aren't text or are too much to read:
  over 64 KB of changes in a file, 256 KB in all, or 100 files. `extension.toml` has priority, then programs
  and `SKILL.md`, then the rest. The question itself says how many files are missing.
- **`look closely`** points out what is easy to miss, such as a line that looks the same as before but isn't,
  different line endings, invisible characters, very long lines, text after many empty lines, words that mix
  two alphabets, and file names that aren't plain ASCII.
- **`elsewhere`** names files outside the extension that a server's `run` line uses, except those that only
  root can change. You see their size, or where your link leads, but not their contents.

### In a session

When a session opens, the [desktop window](desktop.md#panels) and the terminal interface ask about extensions
that need your approval. They show the same, and a yes there counts the same.

The window asks about each panel first, and a no is only for that panel. Both then ask about skills, if you
[turned them on](skills.md#add-one), and after that about servers, one at a time in alphabetical order. A no
ends the questions about that kind until the next session. If you don't want an extension at all, delete its
folder.

"No" is selected at first. If a server asks for `unsandboxed`, `network` or `network HOST`, a number key only
selects an answer and Enter gives it, because the model could have made you press the same key for something
else right before.

`skel exec` and the plain prompt never ask. Approve what they need in a terminal beforehand.

## What an approval covers

An approval covers the extension's kind, name and permissions, and the path, contents and mode of every file.
Hidden files count too, so a backup that your editor leaves in the folder makes Skel ask again. Empty folders
don't count. For a server, the approval also covers [files elsewhere](mcp.md#what-holds-a-server) that its
`run` line names.

**Skel uses a copy.** It reads the folder once, shows you that, and after your yes saves it in
`~/.skel/extension-approvals`. From then on it loads this copy, after checking its SHA-256, and never the
folder. Programs find their files in `~/.skel/extension-files`, where Skel restores them at each start and
deletes everything else.

**After a change,** Skel loads neither the old nor the new version until you approve again. It doesn't load an
extension whose folder is gone or whose approval is damaged. A session looks at the folders only when it
starts, so a change affects the next one. If you revoke an extension or approve another version, sessions that
are running lose the old one: a panel with its next numbers, a skill at the model's next step, and a server
within seconds.

**It is valid for you on this machine.** If you clone the Skel home or copy it to another machine, approve the
extensions there again. Many containers have no machine ID, and Skel can't tell those apart. An approval from
one also counts in another that has a copy of the home and the same user ID.

If an update of Skel changes what a permission means, Skel asks again about every extension of that kind.

## What Skel refuses

Skel doesn't load an extension, or even ask about it, if it finds one of these. `skel extensions` says what is
wrong.

- a link, a hard link, or a special file such as a socket
- a file with a set-user, set-group or sticky bit, or one that everyone on the machine can write to
- a name that isn't UTF-8, contains invisible or misleading characters, or differs from another only in case
  or accents
- more than 2,000 files and folders, a path over 1,024 bytes, a file over 8 MB, or more than 32 MB in all

A skill also needs [a proper `SKILL.md`](skills.md#add-one). A panel consists of `panel.js`, up to 64 KB of
text, and can have an `extension.toml`, but no other files. The `run` line of a server has [rules of its
own](mcp.md#permissions).

Your group may have write access to these files, but not to the Skel home. If your group or everyone can write
there, no approval counts.

## What it does not protect against

- **Programs outside the sandbox.** They can do what you can, including writing an approval. These are the
  commands that you or a rule let out of the sandbox, every command under `danger-full-access`, MCP servers
  with `unsandboxed`, and any other program you start. A patch that you approve can write an approval too, and
  a command that you let write in `~` can change what your own programs do, for example in `~/.bashrc`.
- **What an extension does with its permissions.** Skel shows you what it asks for, and you decide whether to
  trust it. `description` is only what the author says.
- **What a program loads or downloads.** For a server, the approval covers its own files, the `run` line and
  the files that this line names. What these load later, such as the modules of an interpreter, can change
  without another question.
- **Another way to the Skel home.** A command that can write to the home under a path that Skel [can't
  recognize](sandbox.md#what-stays-unprotected), for example in an overlay, can write an approval there. That
  includes a `~/.skel` that doesn't exist yet: if you set `SKEL_HOME`, a session that works in `~` can create
  one, and a Skel that you start without the variable uses it. Create an empty `~/.skel`, or work in a folder
  below `~`.
- **A copy of the Skel home.** If you point `SKEL_HOME` at a snapshot or backup on the same machine, its
  approvals count.
