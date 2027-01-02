# The desktop window

Part of [Skel Documentation](README.md) · Next: [Sessions](sessions.md)

`skel-desktop` is Skel's native GUI for Linux and macOS. It is purely a frontend—it draws your sessions, diffs, approvals, and worktrees while delegating all model requests, sandboxing, and tool execution to `skel --window` child processes. See [Design Decisions — Desktop Window](decisions.md#desktop-window) for why the window and engine are separate programs, and [`desktop/README.md`](../../desktop/README.md) if you are building or hacking on the app.

## Install

Download `skel-desktop-*` for your system, a `.dmg` for macOS, and check it as for [Skel
itself](release.md#install-a-release). To build it into `dist/` instead, which needs Rust, a C compiler and
about 9 GB of memory:

```sh
just package --desktop          # or: python3 scripts/package_skel.py --desktop
```

The download has its own `skel`, because the window works only with one from the same build. After an update,
restart every open window: until then it can't start another session.

### On Linux

```sh
mkdir -p ~/.local
tar -xzf skel-desktop-*.tar.gz --strip-components=1 -C ~/.local
```

It needs glibc 2.35 or later, as in Ubuntu 22.04 and Debian 12, and [what Skel
needs](release.md#prerequisites) for its sandbox. The desktop entry works only if `~/.local/bin` is on the
`PATH` of your desktop session, which isn't always the one your terminal has.

A `skel` that you installed for the terminal stays as it is. If you have none, link to the window's:

```sh
ln -s ../lib/skel-desktop/skel ~/.local/bin/skel
```

To remove the window, delete:

- `~/.local/bin/skel-desktop`, `~/.local/lib/skel-desktop` and the link to its `skel`
- the files named `skel-desktop` in `~/.local/share/applications` and `~/.local/share/icons/hicolor`
- `~/.local/share/doc/skel-desktop`
- `skel-desktop.json` and `skel-desktop-prompts.json` in `~/.config`, and everything in `~/.local/state` whose
  name begins with `skel-desktop-`

Your Skel home, with its profiles, keys and sessions, stays until you delete it too.

The window has been tested on Wayland with a Vulkan driver. X11 and drawing without a graphics card are built
in, but nobody has tried them with Skel yet.

### On macOS

Open the `.dmg` and drag Skel to Applications. `Skel.app` is for Apple silicon and macOS 13 or later. macOS
blocks it if it came through a browser, because no known developer signed it. To allow it:

```sh
xattr -dr com.apple.quarantine /Applications/Skel.app
```

To use the same `skel` in a terminal, link to it:

```sh
ln -s /Applications/Skel.app/Contents/MacOS/skel ~/.local/bin/skel
```

To remove the window, delete the app and [the files it keeps](#what-it-keeps).

## Use

Start the window from your desktop, or with `skel-desktop [FOLDER]`, which on macOS is in
`Skel.app/Contents/MacOS`. Write what Skel should do and press Enter. With an empty message box, Enter just
opens the session.

Buttons in the message box choose the folder, a [new worktree](#worktrees), the model and its reasoning
effort. They start as you last left them, except that the window never suggests your home folder, because
logins are kept there.

If you have no profile yet, the window looks for model servers on this machine, at the [ports that `skel init`
knows](setup.md#skel-init), and lists their models. **Use this** writes a profile for one of them, as
`skel init` would. It never replaces a profile: if `local` is taken, the new one is `local-2`. The window also
offers a few [services](#providers).

It runs the `skel` next to it, or else the first one on the `PATH`. `--engine FILE` names another.

### Keys

On a Mac, use Command where the table says Ctrl (⌘N, ⌘⇧R), except with Tab.

| Key | What it does |
| --- | --- |
| Enter, Shift+Enter | Send, or start a new line |
| Ctrl+Enter | While Skel is answering, send now if Enter would queue the message, and the other way round |
| `@`, `/` | Name a file of the project, or run one of the window's commands |
| Ctrl+K | Find a command, a session or a message. The magnifying glass above the list does the same |
| Ctrl+, | Open the settings |
| Ctrl+J | Go to the next session that needs you |
| Esc | Close what is open, stop the turn, or say no to an approval |
| ↑ ↓ | Go through earlier messages, also those of other sessions in this folder. The first ↑ takes back a queued message |
| 1 to 4, or arrows and Enter | Answer an [approval](#approvals) that has the keyboard |
| Page Up, Page Down | Scroll the session, or the approval that has the keyboard |
| Tab, Shift+Tab | Go to the next or previous part of the window. In the list of sessions, use the arrows |
| Ctrl+N, Ctrl+B, Ctrl+D | New session, list of sessions, changes |
| Ctrl+Shift+D | Give the right side the full width, and back |
| Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+W | On the right side: next tab, previous tab, close the tab |
| ↑ ↓, `[` `]`, `v`, Enter | In the changes: line, file, viewed, comment. Shift with the arrows selects several lines |
| ↑ ↓, Space, Enter | In the list of changed files: file, viewed, show it |
| `←` `→`, F2, Delete, Menu | In the list of sessions: fold/unfold a project, rename, delete, or open the session menu |
| Ctrl+[, Ctrl+] | Go to your previous or next message, as do Ctrl+Page Up and Ctrl+Page Down |
| Ctrl+/ | Comment on the last answer, or on what you selected in one |
| Ctrl+F, Ctrl+G, Ctrl+Shift+G | Find in the session, next match, previous match |
| Ctrl+O | Show all steps and thoughts, or fold them |
| Ctrl+Shift+R | Turn [read-only](exec.md#read-only) on or off, between turns. If commands still run that can change files or use the network, you are asked whether to stop them |
| Ctrl+L, Ctrl+Q | Go to the message box, quit |
| Ctrl+=, Ctrl+-, Ctrl+0 | Larger, smaller, normal size |

You can change most of the shortcuts in the settings. `?` on its own in the message box lists the keys.

### Send messages

After an `@` the window lists matching files. The arrows select one, Tab or Enter inserts its path, and Esc
closes the list. You can add lines, as in `@parse#2-4`. A `/` at the start lists the commands that can do
something right now (such as `/compact`, `/effort`, `/changes`, `/commit`, `/read-only`, `/model`, `/ps`,
`/bookmark`, `/aside`, `/export`) and your [skills](skills.md): choosing a skill writes a message telling the
model to use it. Unlike the terminal interface, desktop `/` commands take **no arguments** (for example,
`/effort` opens the effort picker rather than taking `/effort low`). A command never goes to the model, and
neither does a mistyped one.

#### Desktop slash commands

| Command | Alias | What it does |
| --- | --- | --- |
| `/new` | `/clear` | Start a new session |
| `/next` | | Jump to the next session that needs your attention |
| `/model` | | Choose a model for a new session |
| `/effort` | | Choose the reasoning effort for the next turn |
| `/read-only` | | Turn read-only mode on or off |
| `/changes` | `/diff` | Show changed files in the right pane |
| `/commit` | | Open the commit form for changed files |
| `/files` | | Browse project files in the right pane |
| `/output` | | Show command output in the right pane |
| `/ps` | | List background commands in the overview |
| `/wide` | | Expand the right pane to full width (and back) |
| `/editor` | | Open the file on the right in its default app |
| `/open` | | Expand or fold all steps and thoughts |
| `/copy` | | Copy the last answer |
| `/bookmark` | | Add or remove a bookmark on the current message or last answer (empty `Ctrl+K` lists bookmarks) |
| `/find` | | Search inside the current session |
| `/follow` | | Follow the bottom of the session as it streams |
| `/aside` | | Open an ephemeral read-only forked side chat |
| `/status` | | Show session status, usage, and permissions |
| `/compact` | | Summarize older conversation to free context |
| `/rewind`, `/again` | | Rewind to an earlier turn or re-send |
| `/rename` | | Rename the current session |
| `/export` | | Export the conversation as Markdown |
| `/settings` | `/config` | Open Settings (including **Settings → About** for version, engine path, and Skel home) |
| `/help` | `/keys` | Show keyboard shortcuts |
| `/leave` | | Close this session (saved so you can resume later) |
| `/quit` | `/exit` | Close the desktop window |

While Skel is writing an answer, Enter queues your message until the answer is finished. The settings can have
it sent at once instead, which cuts the answer off, and Ctrl+Enter does whichever Enter does not. Queued
messages are listed above the message box, where you can edit, remove, reorder or send each one. If you stop
the turn or it fails, they go back into the message box unsent.

- **Pasted text** longer than about a dozen lines becomes a chip above the message, which you can open, change
  or remove. All of it is sent. Links and tables from rich text arrive as Markdown.
- **Pictures** can be pasted once the session is open: PNG or JPEG, up to 10 MB each and 10 in a message. The
  window keeps them in a private file until the session ends, and the message names it. The model has to
  [accept images](routes.md#models-that-skel-knows), and the profile has to let commands read
  `~/.skel/skel-output`.
- **Saved prompts.** "Save the message as a prompt" in Ctrl+K gives it a name, and `/name` then puts it into
  the message box. The settings list and remove them.
- **Drafts**, including unsent comments, come back with their session. A draft for a new session is kept only
  until the window closes.
- **Spelling.** The settings can mark words that your system's dictionary lacks. This is off at first, and on
  Linux it needs a Hunspell dictionary.

### Choose a model

The model button searches the models of all your providers by name, with the starred ones first. For hosted
services the names come from the [catalog](routes.md#models-that-skel-knows) built into Skel, so nobody is
asked. A server on this machine or your network is asked what it has. If a model isn't listed, write its ID.

A session keeps its model, also after you resume it, so in an open session the button starts a new session
with another one. When you pick a model different from the profile's default, Skel automatically adapts the
new session to that model:

- If the profile specifies `model_context_window`, Skel re-resolves the window for the picked model (from a
  live self-hosted server probe or Skel's bundled catalog) and refuses to start if the picked model's window
  is unknown.
- If the profile's `model_reasoning_effort` is not supported by the picked model, Skel replaces it with the
  model's default reasoning effort (or its middle supported level).

You can change the reasoning effort for the next turn at any time. Your last choice is
remembered for each profile.

### Worktrees

In a Git repository, a new session can work in a [worktree](sessions.md#work-in-a-worktree) of its own, on a
branch named after your first words, such as `skel/fix-the-parser`. That way several sessions can work on one
project. It starts from the last commit, so uncommitted changes aren't there. You can [apply the result to
your checkout](#apply-to-my-checkout) with one click. The worktree stays until you remove it: **Find
unused** under Settings → General lists those that no session needs, with their size, and asks before it removes them. The settings choose whether new sessions start in a worktree.

### Several sessions

Opening another session doesn't end the first one, which keeps working. Open sessions are at the top of the
list, with those that need you first. A moving grid means that a session is working. A yellow dot means that
it needs you, a blue one that it finished and you haven't looked yet, and a red one that it failed. A narrow
window says so in the header.

**Close session** in the session menu ends one. Up to four idle sessions stay open in the background. When
there are more, the one you left longest ago is saved and closed, and you can reopen it from the list. Each
open session is a process of its own, and all of them end with the window. Commands get the `PATH` of a login
shell, so on a Mac they find what `~/.zprofile` adds. Two sessions in the same folder change the same files,
and the window warns you when you start the second.

Saved sessions are listed by project, with a worktree under the checkout it belongs to. If you have several
projects, each shows its five newest sessions and a button for the rest. `+` starts a new session in that
project. Above eight sessions there is a filter, which searches the 100 newest by first message, name,
project, folder and profile.

- Right-click a session, or press the Menu key, to rename, pin, archive or delete it. While it is open you can
  only rename or pin it.
- An archived session leaves the list. **Undo** brings it back right away, and **Settings → Archived** later.
- Deleting asks first and is permanent. Your messages can still come up with ↑, and its worktree
  stays.
- Ctrl+K also searches what was said in your saved sessions: write three letters or more and choose the last
  row. It leaves out archived sessions, returns at most 50 and stops after ten seconds.
- `/export` writes the conversation as Markdown to a new file that you name.

**Closing the window** stops every turn and its commands, and saves each session. It asks first if something
is running. Closing a second time while it asks doesn't wait for your answer. Quit in the menu or the Dock of
a Mac also asks, but logging out does not.

### Read a session

Steps are folded into a row such as "Ran 2 commands · Read 1 file". Click it to see them, or press Ctrl+O to
see them all. A step that failed gets a row of its own, and one that took a second or more says how long.
While steps are folded, a command that takes a while shows its last line. After a turn the files that it
changed are listed, each with its diff. In a long run of edits, files after the twentieth come folded.

A line marks what is new since you last looked, with a button that goes there. It disappears a few seconds
after you have seen it. In a wide session, small lines at the right edge stand for your messages: point at one
to read it, or click to go there. You can bookmark a message or an answer. `/follow` makes the view follow new
output, or stay where it is.

Click a file that an answer names to open it on the right at that line. The button on a command opens
everything it printed, and `/output` does that for the last one. Only text files of up to 2 MB inside the
session's folder open. `/files` shows the folder as a tree, without what Git ignores. **Open in default app**
hands the file to your system's program for it, except files that could be run that way and web pages. There
is room for 12 tabs beside the changes. Drag the line between the two sides to resize them, or double-click it
for the default width.

Select words in an answer and press **Comment** to write about them, or use the button under an answer to
comment on all of it, once it is finished. Comments on answers and on [changes](#changes) are sent together as
one message that quotes what each is about.

Find looks through the messages and answers that the session shows, and not through what commands printed. A
link in an answer shows its whole address and asks before it opens. Long lines of code scroll sideways or
wrap: the settings decide, and a button on each block switches it.

### Context and usage

If Skel has to guess the size of a model's context, it says so over the message box. **Set size** saves the right
one in the profile, for new sessions.

Click the context figure at the end of the row under the message box to see what fills the context and how
much is left before older conversation is compacted. It also shows what the last turn and the session used,
and how fast the last answer came. **Compact now** does it at once. Servers don't say how much each part
takes, so those shares are estimates from the length of the text. With a ChatGPT or Claude plan it also shows
how much of the plan is used, if that is known. ChatGPT reports it with its answers. For Claude, Skel gets it
from the usage page that it asks Claude Code for before each turn.

`/status` opens an overview on the right: running commands with their output, the changed files, what Skel may
do, the instruction files, the model, the context and where the session is saved. A command in the background
has a button that stops it. **Copy diagnostics** copies versions, settings and counts for a bug report. It
leaves out messages, commands, project files and keys, but includes the session's ID, the server's address and
the model's name, which can be a file path.

The usage page in the settings shows requests, tokens and cost by model and day, for up to 90 days, from the
sessions saved on this machine. It shows a cost only for the model that a profile names together with a
[`[skel.price]`](exec.md#limits). Side chats aren't counted.

### Rewind

**Rewind** under one of your messages, or `/rewind`, goes back to before it. You choose whether that applies
to the conversation, the files or both. The dialog first lists what can't be undone, such as what commands
changed. The conversation continues in a new session, with your message back in the message box, and the old
session stays as it was. If you rewind only the files, the current session continues. `/again` has the last
message answered again.

### Side chats

To ask about something without adding it to the session, select words in an answer and press **Ask in side
chat**, or use `/aside`. The side chat knows the finished turns of the session and can only read. Nothing in
it reaches the session, and it is gone when you close its tab. It uses the same model, so it costs tokens like
any other question.

### Approvals

Approvals follow the same rules as in the [terminal interface](README.md#use-the-terminal-interface). An
answer counts only once the request has been on the screen for half a second, and a yes only once you have
scrolled to its end. If you are writing, searching, or going through the changes or the sessions, the keyboard
stays there until you click an answer or press Tab until the approval has it. With a draft in the message box,
press an arrow key before you answer.

Esc says no, unless something else is open or you are writing a comment or a filter. The number 4 is there
only where a yes can last for the session. For an [extension](extensions.md#approve-it) that may leave the
sandbox or use the network, a number only selects the answer, and Enter gives it.

An approval in another session waits. No key or click answers it before you have gone there and it has been on
the screen for half a second.

Notifications tell you that Skel needs you, is done or stopped on an error while the window is out of focus.
They name only the folder. `notifications` and `notification_condition` under `[tui]` set them, as in the
terminal, but your `alert_command` isn't run. On macOS only the app sends them, and the first one is lost
while the system asks for your permission.

### Appearance and accessibility

- **Size.** The window follows your system's text size (on GNOME, `text-scaling-factor`). The keys add 80 to
  200 percent to that, and stop where fewer than 320 by 380 points would be left, so that an approval stays in
  view.
- **Style.** The theme defaults to **System** (following your OS), with **Light** and **Dark** overrides, and two styles. In the default one, a faint light circles the
  message box while Skel works. It stops when an approval waits, and holds still if your system asks for less
  motion. The minimal style has no light, and uses colour only for what is done, waiting or failed.
- **Contrast.** If your system asks for more contrast (Increase Contrast on a Mac, High Contrast in GNOME),
  text and edges are stronger in both styles.
- **Translucency.** What is behind the window shows faintly through the list of sessions. The list is solid in
  the minimal style, in full screen, in a narrow window, and where your system asks for more contrast or less
  transparency. On Linux this needs a Wayland desktop that can blur, and nobody has checked it there.
- **Without a pointer.** Everything works from the keyboard except the buttons that copy or fold one part of a
  session. What a key opens gets the keyboard, and closing it gives the keyboard back.
- **Screen readers.** On Linux the window describes itself to AT-SPI, which screen readers use. A program has
  read that back, but no screen reader has been tried. On macOS it uses the system's own interface, which
  nobody has checked.

The settings also change the shortcuts, whether steps start **Folded** or **Shown** by default (`Settings → General`), the font for code, and the width of the text. **Settings → About** shows the version, engine binary path, and Skel home folder.

## Changes

Ctrl+D shows how the files in the session's folder differ from when the session started, also after you resume
it. This includes what commands changed and, in a folder that you share with the session, what you changed.
Files that Git ignores are left out. Files that aren't text, or are too large, are only named. A file that
became a link or can now be run says so.

**Skel's edits** in the menu above lists each edit that Skel made since you opened the session here. The
window switches to that by itself where there is nothing to compare with, such as outside Git, and says why.

- **Viewed.** Tick a file to fold it. If the file changes again, the tick goes.
- **Comments.** Point at a line and click its `+`, or press Enter on it. To comment on several lines, select
  their numbers first. A comment stays with its lines while the file changes. If they are gone, it moves to an
  entry called "earlier".
- **Filter** shows only new, changed or deleted files, or those with certain words in their name, and can hide
  changes that are only white space. A file with a comment always stays.
- **Git.** The line under the session counts changed, new, staged and conflicting files, and the commits that
  the branch is ahead or behind. Click it to show or hide the changes.

### Undo a turn's changes

The bent arrow beside a file under a turn puts the file back as it was before that turn. It asks first, and
works only while Skel is idle.

It undoes Skel's own edits, not what commands changed. If the lines that the turn left are no longer there, it
says so and does nothing. A file that the turn created is deleted, unless it is in a commit. For a file that
the turn deleted there is no such button. The session has to have started at a commit, in a Git checkout on
this machine. The model isn't told: it finds out when it reads the file again, or when you tell it.

### Apply to my checkout

For a session in a [worktree](#worktrees), **Apply to my checkout** copies its work into the checkout that the
worktree was made from. If you are looking at Skel's edits, the button first shows you all the changes. It
then asks, and names the folder, its branch and the number of files.

It changes files and commits nothing, so you can review and commit them as usual. Work that was committed in
the worktree comes too, and what Git ignores does not. Either everything is applied or nothing is. It never
overwrites uncommitted work of yours: if both sides changed a file, it says so, and you commit or stash yours
first. If your commits and the session's conflict, it tells you to commit the work in the worktree and shows
the `git merge` that lets you resolve them. Later on it applies only what is new.

### Commit

**Commit** takes the files that you tick, exactly as they are shown. If one has changed since, nothing is
committed. You can commit to a new branch, or switch to another one from the menu beside it. Hooks don't run
and the commit isn't signed, because a command could have written the hook or the program that signs. The form
says so where it matters. Skel doesn't push, but shows you the command.

## What it keeps

| Where | What |
| --- | --- |
| `$XDG_CONFIG_HOME/skel-desktop.json` (or `~/.config/skel-desktop.json`) | Theme, sizes, step folding, the last folder and profile, your choices and stars, the other settings, and the panels you switched off |
| `~/.config/skel-desktop-prompts.json` | Saved prompts |
| `~/.local/state/skel-desktop-drafts.json` | The 24 newest drafts |
| `~/.local/state/skel-desktop-seen.json` | Which files you marked as viewed, as digests without names or text |
| `~/.local/state/skel-desktop-bookmarks.json` | Bookmarks, as digests without text |
| `~/.local/state/skel-desktop-tmp` | What you drag out of the window, until it starts again. In `/tmp`, a sandboxed command could choose where that is written |

Only you can read any of them but the first. With `persistence = "none"` under `[history]`, drafts, viewed
marks and bookmarks aren't saved.

## Providers

**Settings → Providers** lists your [profiles](README.md#profiles), the state of each and the next thing it
needs. Below them it offers the services that you have no profile for:

| Service | What it needs |
| --- | --- |
| Claude | You sign in to Claude in your browser. It needs the [version of Claude Code that Skel works with](claude-code.md). If you have another version, the window shows the command that installs it |
| ChatGPT | You sign in to ChatGPT in your browser |
| Antigravity | Google's program [`agy`](antigravity.md), signed in. The window shows the commands that install it and sign you in |
| DeepSeek | An API key |
| OpenRouter | The ID of a model that can use tools, and an API key |
| Other service | A name, an address, a model and its API: any service with Chat Completions or the Responses API, or a server of your own. A service on the internet needs `https://` and a key |

Each writes a `NAME.config.toml` into the Skel home, and never over an existing one. You can edit that file,
which also says [what commands may do](README.md#profiles).

- **Keys.** Skel saves a key in `.env` in the Skel home, where only you can read it and sandboxed commands
  cannot. The window shows it as dots and keeps no copy. If `.env` is a link, or Skel can't change it safely,
  you have to edit it yourself. A session that is already open keeps using the key it started with.
- **Sign-in.** The login goes from your browser to Claude Code or to `skel`. The window never sees it. For
  each session you confirm that paid usage is off, and Skel still makes its [own
  checks](claude-code.md#never-spend-claude-credits).
- **Sign out** and **Remove key** ask first, and name the other profiles that lose the login or key too.
  Signing out of Claude runs Claude Code's own sign-out, which affects every account on this machine, in your
  terminal too. It also deletes the MCP server logins and plugin secrets that Claude Code saved.
- Removing a key only deletes Skel's copy: end the key itself on the provider's website. If your environment
  has the same variable, Skel uses that one from then on. It isn't Skel's to remove.

## Panels

A panel is a small script that shows something about the session, under the list of sessions. It has no
buttons and changes nothing. The window comes with one, `usage`, which shows the tokens, the context and the
money that the session used against your [limits](exec.md#limits). Like any other panel, it runs only once you
have added and approved it:

```sh
mkdir -p ~/.skel/extensions/panel
cp -r ~/.local/share/doc/skel-desktop/panels/usage ~/.skel/extensions/panel/
```

On macOS it is in `/Applications/Skel.app/Contents/Resources/panels/usage`, and in this repository in
[`desktop/panels`](../../desktop/panels/usage/panel.js).

The next session asks whether to load it, and shows its permissions and all of its files. A yes counts once
you have read to the end, and holds until the panel changes. Then the window asks again, and shows what is
different. After a no, the next session asks again, until you delete the folder.

You can leave the question open and keep working, since approvals come first. While a turn runs, Esc in the
message box stops the turn and doesn't answer the question. Otherwise Esc says no. The button with the panel's
name switches it off and on, and the window remembers that. You can also approve and revoke panels in a
terminal, even while a window shows them. [Extensions](extensions.md) has the rules.

### Write a panel

Make a folder with two files. `extension.toml` says `may = ["session"]`, the only permission a panel can ask
for. `panel.js` returns a list of at most 40 lines:

```js
const { used, limit } = session.context;
const lines = [{ title: "Context" }];
// Of some models nobody knows the limit.
if (limit) {
  lines.push({ row: ["Tokens", `${used} of ${limit}`] }, { bar: used / limit });
} else {
  lines.push({ row: ["Tokens", `${used}`] });
}
return lines;
```

| A line | What it is |
| --- | --- |
| `{ title: "…" }`, `{ text: "…" }` | Text |
| `{ row: ["name", "value"] }` | A name, and a value at the end of the row. Both are text |
| `{ bar: 0.4 }` | A share from 0 to 1. From 0.85 on it has a warning colour, and from 0.95 on it is red |

| In `session` | What it is |
| --- | --- |
| `tokens` | `input`, `cached`, `output` and `thinking`, for the whole session |
| `context` | The tokens `used` now, and the `limit` at which older conversation is compacted, or `null` |
| `used` | `tokens`, for the whole session. If you set a [limit or a price](exec.md#limits), also `requests` since this start, and with a price `spend_usd` |
| `limits` | Your limits for `tokens`, `requests` and `spend_usd`, but only those that are set |

The script runs again whenever the session has used more, at most once a second and only while the list of
sessions is open. It gets nothing but that value and remembers nothing between runs. It has no access to
files, the network, other programs, a clock, timers or random numbers. Each run gets 50 ms, 8 MB of memory and
16 KB for what it returns. A panel that fails is switched off, with a line that says why, until you switch it
on again or start another session. The language is [PsychoScript](https://github.com/anomalyco/psychoscript),
which is JavaScript without a few parts such as `eval`.

## Not in the window

Use the terminal interface for its other `/` commands, for `--detachable`, `--ssh` and `--codex-defaults`, and
for sessions that have no profile on record.

## Test it

```sh
(cd desktop && cargo test --locked)
(cd desktop && cargo test --locked --bin skel-desktop frame_times -- --ignored --nocapture)
(cd desktop && cargo build --locked)
python3 scripts/verify_skel_window.py --binary codex-rs/target/debug/skel
python3 scripts/verify_desktop.py --window desktop/target/debug/skel-desktop \
    --binary codex-rs/target/debug/skel --pictures pictures
python3 scripts/measure_desktop.py desktop/target/release/skel-desktop \
    desktop/target/release/skel-panel codex-rs/target/release/skel
```

`frame_times` measures how long a frame takes to compute while something comes in, without a screen or a
graphics card. It covers a patch of 300 files, 300 patches, 300 changed files and 100 sessions, and each may
take only so many times as long as a short session on the same machine. CI runs it on Linux and macOS.

`verify_desktop.py` clicks and types in the real window against a scripted model, and does one whole task
without a pointer. CI doesn't run it, because on Linux it opens a display of its own with `kwin_wayland` and
`dbus-run-session`. It checks the notification only where PyGObject is installed. On macOS the windows open on
your own display, behind the others, and take no key from you, and the notification isn't checked. With
`--claude` it takes a [fixture build](claude-code.md#check-it-offline) and shows every state of an account.

These figures are from 28 December 2026, on Linux with an AMD graphics card, before the right side had tabs.
Memory is Pss, in MB:

| | Limit | Measured |
| --- | --- | --- |
| All three programs, compressed | 100 MiB | 67.7 MiB, of which `skel-panel` is 3 |
| Window at rest | 150 | 73; up to 102 on the first run, which compiles for the graphics card |
| Window, long made-up session streaming | 250 | 90; up to 175 on the first run |
| Window, ten turns with a real engine | 250 | 118 afterwards, with a panel or without, and up to 170 meanwhile. The engine has 66 |
| One run of the `usage` panel | 64 | 13, for less than a millisecond |

On the same day the window took 58 to 72 MB at rest on an Apple M4 with macOS 27.3, as Activity Monitor counts
it, and 90 MB with the long session streaming. That was the `quick` build, behind other windows, where it
draws less. The size of a release wasn't measured there.

## How it is built

`desktop/` is a workspace of its own, and [`skel-events`](../../skel/events/src/lib.rs) is all it shares with
Skel. The timeline, the message box, the diffs and the widgets are OpenCode's crates, unpatched. The
[Rune](https://github.com/anomalyco/rune) under them is the revision that the same commit names, from [Skel's
fork](https://github.com/ngocdha/rune/tree/skel). Its `skel` branch adds one change: a picture of a covered
window shows fading and sliding parts as they are, not as they first were. To change Rune, commit to that
branch and set the new revision under `patch` in `desktop/Cargo.toml`.

| Dependency | Why |
| --- | --- |
| `session-view`, `opencode-code-view`, `opencode-ui`, `opencode-kit`, `opencode-i18n` | The parts above. `opencode-kit` brings an HTTP client, which nothing here starts |
| `opencode-feature-find`, `opencode-kernel` | Find in the session, and the few traits it is written for |
| `rune`, `rune-kit`, `rune-knobs`, `rune-theme-opencode` | The toolkit they are written for, its controls and fonts |
| `rune-notify` | Notifications through D-Bus, or macOS itself. It adds only crates that Rune already used |
| `libc` | Signals, and a limit on glibc's heaps |
| `serde`, `serde_json` | The transcript's format, and what a panel returns |
| `psychoscript` | Runs the scripts of panels, only in `skel-panel`. It brings about 50 crates, none of them in C |
| `ring`, `zstd` (C) | Only through `opencode-kit`'s HTTP client. They can go once it has a feature to leave that out |

**No script runs in the window itself.** Each run of a panel is a separate process, the small program
`skel-panel`, with limits that the system enforces: one second of processor time, two seconds in all and 64
MB. PsychoScript's own limits [aren't enough to hold a script](decisions.md#panels). The window contains
nothing of that engine.

PsychoScript gives a script no way out of its process. In case it has a hole, the system refuses the process
all but 18 system calls: those for its memory and clock, to write its answer and to end. So it can't open,
change or remove a file, start or end another program, or use the network. This filter exists for x86-64 and
64-bit ARM. **On ARM nobody has tried it yet**, and on any other processor no panel runs. On macOS the
system's own sandbox does the same, with a slightly longer list of calls. There the program's own allocator
holds ordinary memory requests to the 64 MB, and the system holds what goes past that.

**The window starts `skel` and `skel-panel` only as they were when it opened.** Both run outside the sandbox,
and a session's command can write their folder if it is in the project or you allowed it. So the window looks
at each file right before it starts it, and refuses one that was replaced or written to since, with a message
to restart the window. This doesn't cover a change between the look and the start, or one from before the
window opened.

OpenCode's `composer-input` isn't used, because it handles uploads and menus for OpenCode's server. The
message box is in `session-view`.

To move to another OpenCode commit, change the revision in [`Cargo.toml`](../../desktop/Cargo.toml), take the
Rune revision from its `packages/desktop/Cargo.toml` and the PsychoScript revision from Rune's `Cargo.toml`,
start from its `Cargo.lock`, and run the tests above.
