# The desktop window

`skel-desktop` shows a Skel session in a window, on Linux and macOS. It only draws. The work is done by
`skel --window`, which it starts for each session and which ends with it. The
[plan](../skel-plan.md#desktop-window) has the decision and the protocol's rules.

## Install

```sh
just package --desktop          # or: python3 scripts/package_skel.py --desktop
```

The build needs Rust and a C compiler, and about 9 GB of memory.

### On Linux

```sh
tar -xzf dist/skel-desktop-*.tar.gz --strip-components=1 -C ~/.local
```

The archive holds `skel`, `skel-desktop`, `skel-panel`, the desktop entry, the icon and the
licenses. `~/.local/bin` has to be on the `PATH` of your desktop session for the entry to work. To
remove it, delete `skel-desktop` and `skel-panel` from `~/.local/bin`, `skel-desktop` from
`~/.local/share/applications` and `~/.local/share/icons/hicolor`, the folder
`~/.local/share/doc/skel-desktop`, and `~/.config/skel-desktop.json` and what begins with
`skel-desktop-` in `~/.local/state`.

It is tested on Wayland with a Vulkan driver. Rune also has X11 and drawing on the processor, which
nobody has tried with it yet.

### On macOS

```sh
tar -xzf dist/skel-desktop-*.tar.gz --strip-components=1 -C /Applications
```

The archive holds `Skel.app` for Apple silicon and macOS 13 or later, with `skel`, `skel-panel` and
the licenses in it. It has an ad hoc signature, which names no developer. An app that you built
opens without a question. One that came by a browser or a message does not, since Apple has not
checked it. To have the same `skel` in a terminal, link to it:

```sh
ln -s /Applications/Skel.app/Contents/MacOS/skel ~/.local/bin/skel
```

To remove it, delete the app and what is named [below](#what-it-keeps).

## Use

Start it from your desktop, or with `skel-desktop [FOLDER]`, which on macOS is in
`Skel.app/Contents/MacOS`. Write what Skel should do and press Enter. The folder,
where in it the session works, the model and its effort are buttons in the message box, as they were the
last time. Without a message Enter only opens the session. It runs the
`skel` beside it, or else the one on the `PATH`; `--engine FILE` names another. It offers the last
folder again, but not your home folder, where logins are kept.

**The first time**, without any profile, the window looks which model servers run on this device, at the
[ports that `skel init` knows](setup.md#skel-init), and lists their models. **Use this** writes the
profile, by the rules of `skel init`. It also offers the [services](#providers). It replaces no profile that is there: a second one is
called `local-2`.

On a Mac the keys with Ctrl are on Command: ⌘N, ⌘⇧R. Those with Tab stay on Ctrl.

| Key | Does |
| --- | --- |
| Enter, Shift+Enter | send, or begin a new line |
| Ctrl+Enter | send the other way: now, or once the answer is whole |
| `@`, `/` | name a file of the folder, or do one of the window's commands |
| Ctrl+K | find a command or a session; the magnifying glass above the list does too |
| Ctrl+, | settings |
| Ctrl+J | go to the next session that needs you |
| Esc | stop the turn, or say no to a question |
| ↑ ↓ | earlier messages, also from other sessions in this folder; the first ↑ takes back one that was not sent yet |
| 1 to 4, or arrows and Enter | answer a question, while its card has the keys. For an [extension](extensions.md#approve-it) that may leave the sandbox or use the network a number only marks the answer |
| Page Up, Page Down | read on in a question |
| Tab, Shift+Tab | the next part of the window, the one before; in the list of sessions use the arrows |
| Ctrl+N, Ctrl+B, Ctrl+D | new session, list of sessions, changes |
| Ctrl+Shift+D | give the right side the whole width, and back |
| Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+W | on the right side: the next tab, the one before, close it |
| ↑ ↓, `[` `]`, `v`, Enter | in the changes: line, file, seen, write a comment; with Shift the arrows mark several lines |
| ↑ ↓, Space, Enter | in the list of changed files: file, seen, show it |
| Ctrl+[, Ctrl+] | go to your previous message, or the next one; also Ctrl+Page Up and Ctrl+Page Down |
| Ctrl+/ | comment on the last answer, or on what is selected in one |
| Ctrl+F, Ctrl+G | find in what was said, the next match |
| Ctrl+O | show every step and thought, or fold them |
| Ctrl+Shift+R | [read-only](exec.md#read-only) on or off, between turns |
| Ctrl+L, Ctrl+Q | write, quit |
| Ctrl+=, Ctrl+-, Ctrl+0 | larger, smaller, normal size |

- **Files and commands.** After an `@` the window lists the files that match, by the rules of the
  terminal: the arrows mark one, Tab or Enter puts its path into the message, and Esc closes the list.
  Lines can follow, as in `@parse#2-4`. A `/` at the beginning lists the commands that have something to
  do now, such as `/compact` or `/effort`. A command never goes to the model, one that does not exist
  neither.
- **The model** is found by its name, among those of all your providers. Your own come first with the ones
  that you starred. The lists are in Skel's [catalog](routes.md), which asks nobody, and a server on this
  device or your network is asked itself. A model that is not listed goes by the name that you write. A
  session keeps its model, also when it is resumed, so the button in a session offers another one for a new
  session. How hard it thinks can change at any turn. What you picked last is remembered for each profile.
- **In a worktree** a new session has a folder and a branch of its own, called after your first words, as
  `skel/fix-the-parser`. So several can work on one project. It begins at the last commit: what is not
  committed stays behind. It is the [worktree of the command line](sessions.md#work-in-a-worktree), with
  the same limits, and stays until `skel sessions prune --apply` finds that nothing needs it. The settings
  say which way new sessions begin. The work comes back with [one click](#changes).
- **The folder** is found in a list: those that were used before, by any part of their path, or one that you
  write from `~` or `/`, where Tab goes into a folder and Enter takes it. **Browse** asks the system's own
  dialog.
- **Several sessions.** Another session does not end the one before. That one works on, and the open
  ones are at the top of the list with what they are at. One that needs you comes first, and in a narrow
  window the header says so. Its question waits: no key or click answers it before you went there and it
  was on the screen for half a second. **Leave the session** in its menu ends one. Up to four that have
  nothing to do stay open aside. Of more, the one you left first is saved and ended, and opens again from
  the list. Each open session is a process of its own, and all of them end with the window. Two
  sessions in one folder change the same files, which the form of a new session says.
- **Steps** are folded into a row such as "Ran 2 commands · Read 1 file", which opens with a click. One that
  failed is also told on a row of its own, and a command that takes long shows its last line until it
  ends. A step that took a second or more says how long. When a turn is over, the files that it changed are listed under it, each with its diff.
- **Messages that wait** for an answer to be whole are listed over the message box. Each can go back into the
  box, be removed, moved with the arrows or the pointer, or be sent now, which cuts the answer off. The settings say
  whether Enter waits for the answer or sends at once.
- **The context**, at the end of the row under the message box, opens to what fills it, what is left before older
  context is replaced, what the last turn and the session used, how fast the last answer came, and **Make room
  now**. No server says what each part takes, so those numbers are estimates from the length of the text. It also
  has how much of a ChatGPT or Claude plan is used, as told with your own requests: Skel asks no account for that.
- **Overview.** `/status`, or "running" under the message box, opens the session at a glance on the right: what
  runs, with its last line, its whole output and a button that stops it; the files that changed; what Skel may do;
  the instruction files, the model, the context and where the session is saved. **Copy diagnostics** copies
  versions, settings and counts for a fault report, without anything that was said, a path or a key.
- **New since you looked.** If something came while the window did not have the focus or another session was in
  front, a line shows where it begins, and a button goes there. It goes a few seconds after you saw it.
- **Going back.** **Go back** under a message of yours, or `/rewind`, goes to before it: with the conversation, the
  files, or both. What does not go back is listed first, such as what commands changed. The conversation goes on in
  a new session with your words in the message box, and the old one stays whole. `/again` has the last message
  answered once more.
- **Side chat.** Select words in an answer and press **Ask beside**, or use `/aside`. It knows what the session had
  by then, only reads, and nothing of it gets into the session. It is not saved and is gone with its tab.
- **What was said** in every saved session is found with Ctrl+K: write three letters or more and choose the last
  row. `/export` writes the conversation as Markdown to a new file that you name.
- **Pasting.** Long text becomes a chip over the message, which opens to read, change or remove it. All of it is
  sent. Links and tables of rich text come as Markdown. A PNG or JPEG of up to 10 MB is kept in a private file until
  the session ends, and the message names it. That takes a model with images and a profile whose commands may read
  `~/.skel/skel-output`.
- **Your messages** are small lines at the right edge of a wide session: point at one to read it, click to go
  there. Ctrl+K finds them by their words. A bookmark on a message or an answer stays with the session. `/follow`
  has the view follow new output, or stay where it is.
- **Kept prompts.** Ctrl+K, "Keep the message in the box under a name". After that `/name` puts it into the box.
  The settings list and remove them. `/` also offers the [skills](skills.md) of the session: the message then tells
  the model to use that one.
- **Files.** `/files` shows the folder as a tree, without what Git ignores. **Open in your editor** hands the file
  beside the session to your system's program for it, but none that could be run by that, nor web pages.
- **Name, pin, archive, delete.** The menu of a session in the list has them: right-click, or the Menu key. F2
  renames and Delete deletes. An archived one is out of the list, and **Settings → Archived** brings it back.
  Deleting asks first and is for good, though ↑ can still offer its messages. An open session can only be renamed or
  pinned. A worktree stays until `skel sessions prune` finds that nothing needs it.
- **Usage.** The settings show requests, tokens and cost by model and day, for up to 90 days, read from the sessions
  on this computer. A cost needs `[skel.price]` in the profile. Side chats are not in it.
- **Files and output beside the session.** A click on a file that an answer names opens it on the right, at
  the line that is named. So does the button of a command for all that it printed; `/output` shows the last
  one. Only text of up to 2 MB in the session's folder opens. There is room for 12 tabs beside the
  changes. Drag the line between the two sides, or press it twice for the usual width. A question always
  brings the session back into view.
- **Comments on answers.** Select some words and press **Comment**, or use the button under an answer for all
  of it. An answer that is still being written takes none. Comments on answers and on
  [changes](#changes) wait together and go out as one message, which quotes what each is about.
- **Find** looks through your messages and the answers of the session that are shown, not through what
  commands printed. A question that comes meanwhile waits: no key in the search answers it.
- **Without a pointer.** What a key opens gets the keys, and closing it gives them back. In a new
  window Enter starts the session. `?` alone in the message box shows the keys, as in the terminal,
  and so does `? keys` under the list. Esc leaves the changes. Tab goes from there to the buttons
  that remove and send comments. The session menu copies the last answer. For a pointer only are the
  buttons that copy or fold one part of a session.
- **Screen readers.** The window tells its parts and what has the keys to AT-SPI, the interface that
  Linux screen readers use. That was read back by a program; no screen reader was tried yet. On
  macOS it tells them to the system's own interface, which nobody has checked, with VoiceOver or
  without.
- **Questions** follow the rules of the [terminal interface](README.md#use-the-terminal-interface).
  An answer counts half a second after the question was on the screen, and a yes only once you have
  scrolled through all of it. If you are writing, or go through the changes or the sessions by key,
  the keys stay there. Click an answer, or press Tab until the question has the keys. Esc says no,
  except where you write a comment or a filter.
- **Size.** The window follows the text size of your system, which is GNOME's
  `text-scaling-factor`, or that of macOS. The keys go from 80 to 200 percent on top of that. A larger size never
  leaves a window fewer than 320 by 380 points, so that a question stays in view.
- **Sessions** are listed by project, below the open ones. A worktree is under the checkout that it belongs
  to. Each project shows its five newest, folds with a click, and has a `+` for a new session there. A list
  of more than eight has a filter. It keeps those of the 100 newest that have every word in what was
  asked first, the project, the folder or the profile. Esc empties it.
- **Large changes come folded**, also when every step is shown. Of the files that are changed in a row, 20
  stand open then. A patch that would make them more has its new files folded, and a click opens each.
  The [changes](#changes) show all of them.
- **Notifications** come when Skel needs you, is done or stopped on an error, while the window does
  not have the focus. They name the folder and nothing else. On macOS only the app has them, not
  `skel-desktop` alone, and the system asks you for permission at the first one, which is lost. The settings are the
  terminal's: `notifications` and `notification_condition` under `[tui]`. Your `alert_command` is
  not run.
- **Drafts.** What you wrote and did not send, comments too, comes back with its session. What you wrote
  for a new session, before you opened another one, is kept until the window closes.
- **Links** in an answer show their whole address and ask before they open.
- **Long lines of code** in an answer scroll sideways, or go on in the next row. The settings say which, and a
  button on each block that is too wide does the other one.
- **Look.** Beside light and dark, the settings and the commands have two looks. In the default one a faint light
  goes round the message box while Skel works. It stops when a question waits for you, and stands still if your
  system asks for less motion. The minimal look has no such light, and colour only for what is done, waits or failed.
- **More contrast.** If your system asks for it, words and edges are firmer in both looks. That is Increase
  Contrast on a Mac, and High Contrast in GNOME.
- **Keys, font and width.** The settings change the window's own keys, the font of code and the width of the text. Keys
  that something else has are refused.
- **Glass.** What is behind the window shows faintly through the list of sessions. The list is solid in the
  minimal look, in full screen, in a narrow window, and where your system asks for more contrast or less
  transparency. On Linux the glass takes a Wayland desktop that can blur, and nobody has looked at it there yet.
- **Spelling.** The settings can have the message box mark the words that your system's own dictionary lacks.
  It is off at first.
- **Marks in the list.** A moving grid is a session at work, a yellow dot one that needs you, a blue one that
  is done and that you have not seen, and a red one that failed. The label of the row says it in words.
- **Closing the window** stops every turn and its commands, and saves each session. It asks first if
  something runs, and waits for your answer even if that ends meanwhile. So does Quit in the menu or
  the Dock of a Mac. When you log out nothing waits for an answer.
- **The `PATH` of commands** is that of a login shell, so on a Mac they find what `~/.zprofile` adds.

### Changes

Ctrl+D shows what differs in the session's folder since the session began, with one entry for each file, also
after you resumed it. It has what commands changed too, and in a folder that you share with the session
your own changes. Files that Git ignores are left out, and those that are no text or too large are only
named. A file that became a link or can be run now says so. **Each edit** in the menu above lists
Skel's own edits one by one instead. The window shows that by itself where there is nothing to compare with,
as outside of Git, and says why.

- **Seen.** Tick a file to fold it. A file that changes again loses its tick.
- **Comments on lines.** Point at a line and click its `+`, or press Enter on it. For several lines, mark
  their numbers first. A comment stays with its lines while the file changes. If they are gone, it is on
  an entry called "earlier".
- **Git.** The line under the session counts the files that are changed, new, staged and in conflict, and
  the commits that the branch is ahead and behind. A click on it shows the changes.

**Undo**, the bent arrow in the list of files under a turn, makes a file what it was before that turn. It asks
first, and waits while Skel works.

- It takes back Skel's own edits, not what commands changed. The lines that the turn left have to be there, in
  their places. If they are not, it says so and does nothing. A file that is new goes, unless it is in a commit.
- The model is not told. It finds out when it reads the file again, or you tell it.
- A file that the turn deleted has no such button. It takes a session that began at a commit, in a Git
  checkout on this machine.

**Bring into my checkout** takes the work of a session [in a worktree](#use) into the checkout that the
worktree was made from. It asks first, and names the folder, its branch and the number of files.

- It changes files and commits nothing, so you look at them and commit as usual. What was committed in
  the worktree comes too, and what Git ignores does not.
- All of it comes or none. It never goes over work of yours that is not committed: where both changed a
  file, it says so, and you commit or stash yours first. If your commits and the session's do not fit
  together, it shows the `git merge` that lets you settle that.
- A second time it brings only what is new since.

**Filter** shows only new, changed or deleted files, those with some words in their name, or no changes in white
space. A file with a comment stays.

**Commit** takes the files that you tick, just as they are shown: if one changed since, nothing is committed. It
can go on a new branch, and the menu beside it goes to another one. Hooks do not run and nothing is signed, since a
command could have written them; the form says so where it matters. Skel does not push: it shows the command.

### What it keeps

| Where | What |
| --- | --- |
| `~/.config/skel-desktop.json` | The theme, the sizes, the last folder and profile, what you picked and starred, the other settings, and the panels you switched off |
| `~/.local/state/skel-desktop-drafts.json` | The 24 newest drafts |
| `~/.local/state/skel-desktop-seen.json` | Which files you ticked, as digests without a name or text |
| `~/.config/skel-desktop-prompts.json` | The prompts you kept |
| `~/.local/state/skel-desktop-bookmarks.json` | Your bookmarks, as digests without text |
| `~/.local/state/skel-desktop-tmp` | What you drag out of the window, until it starts again. In `/tmp` a sandboxed command could choose where that is written |

Only you can read all but the first. Drafts, ticks and bookmarks are not kept if `persistence` under `[history]` is
`"none"`.

## Providers

**Settings → Providers** lists your [profiles](README.md#choose-a-route), how each stands and the one thing it
needs next. Under them it offers the services that you have none for:

| Service | What it takes |
| --- | --- |
| Claude | A click, then you sign in to Claude in your browser. It needs the [version of Claude Code that Skel works with](claude-code.md), and the window says how to get it |
| ChatGPT | A click, then you sign in to ChatGPT in your browser |
| DeepSeek | An API key |
| OpenRouter | The ID of a model that can use tools, and an API key |
| Another one | A name, an address, a model and which API it has: any service with Chat Completions or the Responses API, or a server of your own. A service on the internet needs https:// and a key |

Each writes a `NAME.config.toml` into Skel's home, which you can change there, and none writes over one.
What a profile lets commands do is in its file; see [the routes](routes.md).

- **Keys.** Skel saves a key in `.env` in its home, for you alone, and sandboxed commands cannot read that
  file. The window shows it as dots and keeps none of it. A `.env` that is a link, or that Skel cannot
  change safely, is left for you to edit. A session that is open goes on with the key that it began with.
- **Sign-in.** The login goes from your browser to Claude Code or to Skel's engine, and the window never
  sees it. For each session you confirm that paid usage is off, and every
  [check of the engine](claude-code.md#never-spend-claude-credits) stays.

## Panels

A panel is a small script of yours that shows something of the session under the list of sessions. It
only shows: it has no buttons and changes nothing. One comes with the window, `usage`, with the
tokens, the context and the money that the session used against your [ceilings](exec.md#ceilings).
Like any other it is loaded only once you added and approved it:

```sh
mkdir -p ~/.skel/extensions/panel
cp -r ~/.local/share/doc/skel-desktop/panels/usage ~/.skel/extensions/panel/
```

On macOS it is in `/Applications/Skel.app/Contents/Resources/panels/usage`.

In this repository it is in [`desktop/panels`](../../desktop/panels/usage/panel.js). The next session
asks whether to load it, and shows what it may do and all of its files. A yes counts once you read to
the end, and holds until the panel changes. After a no the next session asks again, until you delete
the folder. You can also leave the question and work: what the session itself asks comes before it,
and Escape in the message box stops the turn and answers nothing. The button with its name switches a
panel off and on, and the window remembers that.
`skel extensions` approves and revokes panels in a terminal, also while a window shows one, and
[Extensions](extensions.md) has the rules.

**To write one**, make a folder with two files. `extension.toml` says `may = ["session"]`, which is
all that a panel can ask for. `panel.js` returns a list of at most 40 lines:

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
| `{ title: "…" }`, `{ text: "…" }` | Words |
| `{ row: ["name", "value"] }` | A name, and a value at the end of the row. Both are text |
| `{ bar: 0.4 }` | A share from 0 to 1. From 0.85 on it has the colour of a warning |

| In `session` | What it is |
| --- | --- |
| `tokens` | `input`, `cached`, `output` and `thinking`, for the whole session |
| `context` | The tokens `used` in it now, and the `limit` at which older context is replaced, or `null` |
| `used`, `limits` | `tokens`, and with a ceiling or a price also `requests` and `spend_usd`. `limits` has those that are set |

The script runs anew each time the session used more, at most once a second and only while the list
is open. It gets nothing but that value, and keeps nothing from one run to the next: there are no
files, network, programs, clock, timers or random numbers. It has 50 ms, 8 MB and 16 KB for what it
returns. One that fails is taken out, with a line that says why, until you switch it on again or
start another session. The language is [PsychoScript](https://github.com/anomalyco/psychoscript),
JavaScript without a few parts such as `eval`.

## Not in the window

The terminal's `/` commands beyond those that it lists, `--detachable`, `--ssh`, `--codex-defaults` and sessions of a profile that was not
recorded. Use the terminal interface for those.

## Check it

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

`frame_times` measures what a frame costs on the processor while something comes in, without a screen
or a graphics card: beside a patch of 300 files with every step
shown and with the steps folded, 300 patches in a row, 300 with words between, and one
more change with 100 in the list of changes, what differs in 300 files, and 100 sessions. Each may take only so many times what a short session does
on the same machine. CI checks it on Linux.

`verify_desktop.py` clicks and types in the real window against a loopback model, and does one whole
task without a pointer. On Linux it opens on a display of its own, which takes `kwin_wayland` and
`dbus-run-session`, so CI does not run it. The notification is checked where PyGObject is installed.
On macOS the windows open on your own display, behind the others, and take no key from you. There
the notification is not checked.
With `--claude` it takes a [fixture build](claude-code.md#check-it-offline) and shows every state of an
account.

Measured on 28 December 2026, before the right side had tabs, on an AMD graphics card (memory is Pss, in MB):

| | Limit | Measured |
| --- | --- | --- |
| All three programs, compressed | 100 MiB | 67.7 MiB, of which `skel-panel` is 3 |
| Window at rest | 150 | 73; up to 102 on the first run, which compiles for the graphics card |
| Window, long made-up session streaming | 250 | 90; up to 175 on the first run |
| Window, ten turns with a real engine | 250 | 118 afterwards, with a panel or without, and up to 170 meanwhile. The engine has 66 |
| One run of the `usage` panel | 64 | 13, for less than a millisecond |

On 28 December 2026 on an Apple M4 with macOS 27.3 the window's footprint, as Activity Monitor counts
it, was 58 to 72 MB at rest and 90 MB with the long session streaming. That was the `quick` build, and
the window was behind others, where it draws less. The size of a release was not measured there.

## How it is built

`desktop/` is a workspace of its own, and [`skel-events`](../../skel/events/src/lib.rs) is
all it shares with Skel. The timeline, the message box, the diffs and the widgets are OpenCode's
crates, unpatched. The [Rune](https://github.com/anomalyco/rune) under them is the revision of the same
commit, from [Skel's fork](https://github.com/ngocdha/rune/tree/skel), whose branch `skel` has Skel's changes on
top. There is one: a picture of a window that others cover shows what fades and slides as it is, and not as
it first was. To change Rune, commit to that branch and set the new revision under `patch` in `desktop/Cargo.toml`.

| Dependency | Why |
| --- | --- |
| `session-view`, `opencode-code-view`, `opencode-ui`, `opencode-kit`, `opencode-i18n` | The parts above. `opencode-kit` brings an HTTP client, which nothing here starts. |
| `opencode-feature-find`, `opencode-kernel` | Find in the session, and the few traits that it is written for |
| `rune`, `rune-kit`, `rune-knobs`, `rune-theme-opencode` | The toolkit they are written for, its controls and fonts |
| `rune-notify` | Notifications by D-Bus, or by macOS itself. It takes only crates of Rune that were there before. |
| `libc` | Signals, and a limit on glibc's heaps |
| `serde`, `serde_json` | The transcript's own format, and what a panel returns |
| `psychoscript` | Runs the scripts of panels, in `skel-panel` alone. 56 crates come with it, none of them in C |
| `ring`, `zstd` (C) | Only through `opencode-kit`'s HTTP client. They go when it has a feature to leave that out. |

**No script runs in the window.** Each run of a panel is a process of its own, the small program
`skel-panel`, with limits that the system holds: one second on a processor, two in all and 64 MB.
Those of PsychoScript itself [do not hold a script](../skel-plan.md#panels). The window has nothing of
that engine in it, and costs without a panel what it cost before there were any.

PsychoScript gives a script no way out of that process. For the day that it has a hole, the system
refuses the process every call but 18: for its memory and its clock, to write its answer and to end.
So it opens, changes and removes no file, starts and ends no other program, and has no network. This
filter is for x86-64 and 64-bit ARM. **On ARM nobody has tried it yet**, and on any other processor
no panel runs. On macOS the system's own sandbox does the same, with a list of calls that is a
little longer. The 64 MB are held there by the program's own allocator for what it asks for in the
usual way, and by the system for memory that it takes past that.

**The window starts `skel` and `skel-panel` only as they were when it began.** Both run outside the
sandbox, and a command of a session can write their folder if that is in the project or was granted. So
the window looks at the file right before each start. One that was replaced or written to since is
refused, with words that say to restart the window, which an update of Skel needs too. That does not
cover a change in the moment between the look and the start, or one from before the window began.

OpenCode's `composer-input` is not used: it holds uploads and menus for its server, and no message
box. That one is in `session-view`.

To move to another OpenCode commit, change the revision in [`Cargo.toml`](../../desktop/Cargo.toml),
take the Rune revision from its `packages/desktop/Cargo.toml` and the PsychoScript revision from
Rune's `Cargo.toml`, start from its `Cargo.lock` and run the checks above.
