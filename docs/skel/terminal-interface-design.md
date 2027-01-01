# How the terminal interface is drawn

Part of [Skel's guide](README.md).

These are the rules behind [Skel's terminal interface](README.md#use-the-terminal-interface). They were
settled on 25 December 2026, after a review of every state in the [gallery](#how-the-interface-is-built), a
walk through it as a first-time user, and a look at other agents and terminals. An older [research
note](terminal-interface-research.md) has the sources from before. If a change breaks a rule here, change the
rule first, or drop the change.

```text
╱ Fix the failing test

✓ Read src/parse.rs · 212 lines
✓ Edit src/parse.rs +1 −1
     9 -     let end = 0;
     9 +     let end = text.len();

✗ Run cargo test · exit 101 · 2.8s
  │ test parse ... FAILED

░░╲ Working 12s░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░
╱░Send a message while Skel works░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░░
  edits this folder · asks for more access                 esc stop
  ~/skel on main · 1 changed      deepseek-flash · high  context 12%
```

## The rules

1. **Three edges.** The first two columns hold one sign or nothing. What Skel or you say starts at the third
   column, and command output at the fifth, behind a `│`. Only the model's own prose and code start at the
   first column, so that they copy cleanly. Nothing that the model asks for or a command prints may start in
   the first two columns, so a command can't imitate a choice in an approval. The choices have their number on
   the second edge and their text on the third. `/help` and `/status` share one column for their descriptions.
2. **No frames, and one band.** A band of the same shade is behind what you type, what you sent and the row
   that Enter takes. The message box has a row of it above your words for the state of the session. Only an
   approval has a full-width line, with what it asks, so a line always means that Skel waits for you. Where a
   terminal can't draw the band, the message box has a quiet line instead. Below the message box are two quiet
   rows that start at the third column and end at the window's edge. The first
   says what Skel may do and what the keys do now, and the second is the footer. This way your words stay in
   the same column when they move from the message box into the transcript. A blank row stands above the box,
   except in windows with fewer than 16 rows.
3. **One sign for each state, everywhere**, including the window title.

   | Sign | Meaning |
   | --- | --- |
   | `╱` | yours: what you type, sent or have queued |
   | `›` | the selected row, which Enter takes |
   | `○` | still running |
   | `▲` | needs you |
   | `✓` | done |
   | `✗` | failed |
   | `□` | stopped or refused |

   They are drawn with a thin stroke. Only `▲` is solid, because it is the one that waits for you. An aside,
   such as a thought or a note, has no sign. Words don't repeat a sign: a failed call has `✗` and doesn't also
   say "failed", and the summary of a turn has its sign and its time. A turn that only answered has no
   summary.
4. **One place for each fact.** The first row of the message box has the state. The row below it has what Skel
   may do and what the keys do now. The footer has the folder, what runs in the background, the model and the
   context. How long a turn took and what it did stands under that turn. Everything else, such as the tokens,
   is in `/status`. The header next to the logo has only the profile and the address it sends to.
5. **One thing moves** once the logo has been drawn: the axis in the first row of the message box. It never
   moves in the first two columns, where `╱` means yours.
6. **Colour is for signs and single words**, and each colour keeps its meaning: rust for you and for what
   runs, moss for done, ochre for waiting, brick for failed, slate for names and code. They are five different
   hues. Brick leans to crimson and ochre to gold, so that a failure isn't mistaken for the brand colour in a
   single sign. They also differ in lightness, for people who confuse red and green. The line over an
   approval has a colour, because that waits. Secondary text has a
   shade of its own, because a terminal's faint text is often too faint to read. No shade may go below a
   contrast of 4.5 to 1.
7. **A key means one thing.** Arrows select, Enter takes, Esc leaves the innermost thing. A letter is always
   text: it never approves or stops anything, and it never gets lost. A number answers only an approval and
   means the same on each one, so the yes that lasts is always the fourth. For an extension that may leave the
   sandbox or use the network, a number only selects and Enter answers. Only a bare key counts: Enter or a
   number with Ctrl or Alt answers nothing, because Esc and the key after it can arrive as one.

   While a draft waits, the approval shows it, and Enter and the numbers answer nothing until an arrow key was
   pressed. Esc still says no, and Ctrl+C says no and stops. An approval that would remove a safeguard opens
   with "No" selected and names the safeguard in brick: a command that leaves the sandbox or runs in a wider
   one, a change to a file outside the folder, a request for more permissions, a question after a crash. The
   question whether to stop commands as read-only is turned on opens with "No" too, because Enter pressed by
   habit must not end your server. All others open with "Yes".

   Enter also never costs you what you were reading: a message sent while an answer is being written waits
   until the answer is complete. Messages are read in the order they were sent, and Up takes back the last one
   that Skel still holds.
8. **Every hint is true at that moment** and names the next step. Its keys have the terminal's own colour and
   the rest is quiet, so that a key is found at a glance. A message about something that is over goes
   with it.
9. **What may never count looks unfinished.** A response that is still arriving is drawn only in the live
   area. It goes into the transcript once Skel has all of it, or with `□ cut off` under it if it never will.
10. **When space is short, details go first:** output under running calls, then thoughts, queued messages, the
    footer and the blank rows. The lines, the row you type in, the heads of running calls, the request and its
    choices stay. An approval first loses the middle of a long request, then the model's reason, and says
    where.
11. **No row repeats its neighbour.** The context is a number until it is half full, and then gets a bar. A
    `read` that returned the whole range has no line count. Once something has been printed, the row below the
    message box names a single key, `?`, which lists the others.
12. **A drawing is part of the model's answer.** Formulas and diagrams start at the first column without a
    frame around them, and any box in a diagram is the model's. Names are slate, other text has the terminal's
    own colour, and lines are quieter. Arrowheads have the colour of text, because faint ones would hide where
    an arrow leads. They are thin, because the solid `▲` means something else. Nothing depends on colour
    alone: a reply is dashed. What can't be drawn completely is shown as source, never in part.

## The words

Skel is the one that acts, and "the model" only appears with its name or its settings. Plain words come first,
and the profile's own words, such as `workspace-write`, stand next to them in `/status`. Hints are lower case.
Questions and errors are sentences. Never promise more than there is: with full access Skel "asks if
dangerous", not "asks for more access".

## Left out, and why

- **Thoughts open by default.** They fold to one line with the key that opens them, and the time where it is
  known, as [users of Claude Code asked](https://github.com/anthropics/claude-code/issues/36006). In [one
  study](https://arxiv.org/html/2605.25856v1), showing the full trace raised trust while people got fewer
  answers right, though the models differed too. Models also [leave things
  out](https://www.anthropic.com/research/reasoning-models-dont-say-think) of what they show. Whether a
  setting should keep them open is undecided.
- **The lasting yes as the second choice**, as in other agents. A `2` that means no in one approval and a
  lasting yes in the next would be pressed by habit.
- **A pager for older output.** `/open` prints it into the scrollback instead, which also works over SSH and
  needs nothing from the terminal.
- **Switches that loosen the sandbox, the network or the approvals, or change the model.** They are part of
  what a session records, and it would not resume. `/read-only` only makes them stricter, and the record keeps
  what the profile allows.
- **A full screen with tabs and a sidebar.** It would give up the terminal's own scrolling, selection and search.
- **Calls folded into a count.** What Skel did is what you have to judge.
- **A leader key and a catalogue of themes.** Both are more to learn and to choose.
- **Links to files.** A click would open something that the model may have just written, in whatever program
  opens that kind of file. Only web addresses are links.

## Worth doing later

- Marks that let a terminal jump from one message to the next (OSC 133). They have to be tried first in the
  terminals that support jumping, such as kitty, Ghostty, WezTerm and iTerm2, because some of them erase or
  redraw what is marked as a prompt when the window changes.
- Showing what the model writes into a call while it writes it. The parser of the Responses stream drops those
  pieces, so the interface only says that a change or a command is being written.

## How the interface is built

The interface is the [`skel-tui`](../../skel/tui/src/lib.rs) crate, which knows the engine only through the
events and requests in that file. Its state and its drawing stay with the session. Only
[`relay.rs`](../../skel/tui/src/relay.rs) runs at the terminal: it writes what it is sent and passes on keys.
In an ordinary session both are threads of one process. In a [background
session](sessions.md#leave-a-session-running), a socket connects them
([`detach.rs`](../../skel/cli/src/detach.rs)).

[`bridge.rs`](../../skel/cli/src/tui/bridge.rs) translates between the interface and Core, and
[`tui.rs`](../../skel/cli/src/tui.rs) carries out what the interface asks.
[`preview.rs`](../../skel/cli/src/preview.rs) shows a response before Core has it: it looks at the provider's
events on their way to Core and changes none of them. Formulas and diagrams are laid out by the
[`skel-draw`](../../skel/draw/src/lib.rs) crate.

A [model](../../skel/cli/src/tui/model.rs) checks the interface and the bridge in every order in which
messages, stops, compactions, commands and their approvals can meet, also while the terminal disconnects and
returns. It leaves out reads, patches, permissions, checkpoints, MCP tools, `/effort`, `/read-only`, a stop
from `/ps`, a lasting yes, and what a command leaves behind with `&`. Run it from `codex-rs` after a change to
either, or to how Core runs turns, stops, approvals or commands:

```sh
cargo test --offline --locked --profile dev-small -p skel tui::model
```

### See a change

The [demo](../../skel/tui/examples/demo.rs) shows how the interface looks and moves without building Skel. It
plays a script in place of the engine, so it asks no model, runs no command and changes no file. Run it from
`codex-rs`:

```sh
cargo run --offline --locked --profile dev-small -p skel-tui --example demo -- tools
```

Name a scene (`answer`, `drawings`, `tools`, `approval`, `background`, `compact` or `error`) on the command
line or as a prompt. Any other prompt plays them all. `DEMO_STILL=1` stops all motion, and `DEMO_THEME` takes
a [theme](README.md#appearance).

The [gallery](../../skel/tui/examples/gallery/main.rs) shows the states side by side. Run it from the
repository root:

```sh
python3 scripts/tui_gallery.py --watch
```

It serves one page on this machine, by default at `http://127.0.0.1:8737/`, with the demo's scenes, the
message box, the lists, `/status`, risky requests, errors and more, in six themes and five window sizes. When
you save a source file of the interface, it draws the page again and marks what changed. If the build fails,
the page shows the compiler's message. Without `--watch` the script writes the page to
`codex-rs/target/tui-gallery/index.html` and exits. `just gallery` does the same.

The interface runs on a clock that the scenes control, so the same sources always give the same page. The
browser draws the text, though, and terminals differ in fonts, dim text and their sixteen colours, so check a
colour in the demo too. Only the demo shows motion. A dashed line marks the top of the window, above which a
terminal has scrolled. To add a state, put it into `SHOTS` in the gallery, or into the
[scenes](../../skel/tui/examples/scenes/mod.rs), which the demo plays too.

For what other interfaces do, and what of it suits Skel, see the [research
note](terminal-interface-research.md) and the [comparison with
opencode-native](opencode-native-comparison.md).
