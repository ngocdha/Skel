# How the terminal interface is drawn

The rules behind [Skel's terminal interface](README.md#use-the-terminal-interface),
settled on 25 December 2026. They came out of a critique of every state in the
[gallery](#how-the-interface-is-built), a walk through it as someone who
never saw Skel, and a look at what other agents and terminals do. The older
[research note](terminal-interface-research.md) has the sources from before. When a
change breaks a rule here, change the rule first, or not at all.

```text
╱ Fix the failing test

✓ Read src/parse.rs · 212 lines
✓ Edit src/parse.rs +1 −1
     9 -     let end = 0;
     9 +     let end = text.len();

✗ Run cargo test · exit 101 · 2.8s
  │ test parse ... FAILED

─ ╲ Working 12s ───────────────────────────────────────────────────
╱ Add something while Skel works
  edits this folder · asks for other approvals             esc stop
  ~/skel on main · 1 changed      deepseek-flash · high  context 12%
```

## The rules

1. **Three edges.** The first two columns hold one sign or nothing. What Skel or
   the person says begins at the third column, and what a call printed at the
   fifth, behind a `│`. Only the model's own prose and code begin at the first
   column, so that they copy clean. Nothing that is asked for or printed may
   write in the first two columns, which also keeps a command from imitating a
   choice on a card. A card's choices have their number on the second edge and their
   words on the third, and `/help` and `/status` share one column for what they say.
2. **No boxes, and one rule.** A full-width rule means "here you speak". There is one,
   over the composer or a card, and nowhere else. It has one label, at its left: what
   the session is at, or what a card asks. Under what you type are two quiet rows
   that begin at the third column and end at the window's edge, so both edges are
   straight: what Skel may do and what the keys do now, then the footer. The same
   words so keep one column from typing to transcript. One blank row stands over the
   rule in every state.
3. **One sign for a state, everywhere**, the window's title included.

   | Sign | Means |
   | --- | --- |
   | `╱` | yours: what you type, said or have waiting |
   | `›` | the marked row, which Enter takes |
   | `○` | still going |
   | `▲` | needs you |
   | `✓` | done |
   | `✗` | failed |
   | `□` | stopped or refused |

   They are drawn with one thin stroke. Only `▲` is solid, because it is the one
   that waits for you. An aside, such as a thought or a note, has none. A sign is
   not said again in words beside it: a failed call has `✗` and no "failed", and a
   turn's tally has its sign and its time. A turn that only answered has no tally.
4. **One place for a fact.** The rule has the state. The row under the composer has
   what Skel may do and what the keys do now. The footer has the place, what runs in
   the background, the model and the context. How long a turn took and what it did
   stand under that turn, and everything else, the tokens too, is in `/status`. The
   header beside the logo has only the profile and where it sends: what Skel may do
   is under the composer, and is not said twice on the first screen. Those words
   stand at the middle of the logo, which keeps its full size.
5. **One thing moves** once the logo has drawn itself: the axis in the rule.
   It swings there and nowhere else, so it is never in the first two columns, where
   `╱` means yours.
6. **Colour sits on signs and single words**, and each keeps its meaning: rust is
   the person and what runs, moss done, ochre waiting, brick failed, slate names and
   code. The five are five hues, not shades of one: brick leans to crimson and ochre
   to gold, so that a failure is never taken for the brand at the size of one sign.
   They differ in lightness too, for someone who takes red for green.
   The composer's rule is quiet, and only a card's rule has a colour, because a
   card waits. Text that says less has a shade of its own, because a terminal's
   faint text is often too faint to read, and no shade may go under 4.5 to 1.
7. **A gesture has one meaning.** Arrows mark, Enter takes, Esc leaves the
   innermost thing. A letter is text wherever it is typed: it never approves,
   stops or gets lost. A digit answers only on a card, and means the same on every
   card, so the yes that lasts is the fourth. On one for an extension that may leave the
   sandbox or use the network it only marks, and Enter takes. Only a bare key answers, and
   none while a draft waits, until an arrow was pressed. That draft shows on the card.
   A card that takes a guard away opens with "No" marked and says which guard in
   brick, so Enter alone never gives one up: one for a command that leaves the
   sandbox or runs in a wider one, and one that asks for permissions beyond it. A
   request for one network address opens with "Yes". Enter also never
   costs what was read: a message sent while an answer is written waits until the
   answer is whole. Messages are told in the order they were sent, and Up takes
   back the last one that was not told yet.
8. **Every hint is true at that moment**, and names the next step. A word about
   something that is over goes with it.
9. **What may never count looks alive, not done.** A response that is still coming is
   drawn in the live area only. It goes into the transcript once the engine has it
   whole, or with `□ cut off` under it when it never will be.
10. **When room is short, details go first:** output under running calls, then
    thoughts, waiting messages, the footer and the blank rows. The rules, the row
    typed in, the heads of running calls, the request and its choices stay. A card
    gives up the middle of a long request first, then the model's reason, and says
    where.
11. **Nothing is said that the row beside it says.** The context is a number until it
    is half full, and then has its meter. A read of a range that came whole has no
    count of lines. Once a message was sent, the row under the composer names one key, `?`, which
    shows the others.
12. **A drawing is the model's prose, not Skel's furniture.** A formula and a diagram begin at the first column
    and stand bare, with no rule around them. The boxes in a diagram are the model's. Names have slate, words
    the terminal's own colour, and lines say less. A head has the colour of words, since faint ones would hide
    where an arrow leads. Nothing is told by colour alone: a reply is dashed. Heads
    are thin, because the solid `▲` waits for the person. What cannot be drawn whole is its source, never a
    part.

## The words

Skel is the one who acts, and "the model" is only its name or setting. Plain words
come first, and the profile's own words, such as `workspace-write`, stand beside
them in `/status`. A hint is in lower case, and a question or a failure is a
sentence. Never promise more than there is: with full access Skel "asks if
dangerous", not "asks for other approvals".

## Left out, and why

- **Thoughts open by default.** They fold to one line, with the time and the key that
  opens them, as [people asked of Claude Code](https://github.com/anthropics/claude-code/issues/36006).
  In [one study](https://arxiv.org/html/2605.25856v1) a full trace raised trust and not
  results, though its model differed too, and models
  [leave things out](https://www.anthropic.com/research/reasoning-models-dont-say-think)
  of what they show. A setting that opens them always is not decided.
- **The yes that lasts as the second choice**, as other agents have it. A `2` that
  means no on one card and a lasting yes on the next would be pressed by habit.
- **Older output in a pager.** `/open` prints it into the scrollback instead, which
  also works over SSH and needs nothing of the terminal.
- **A switch for the sandbox, the network, the approval policy or the model.** They
  are part of the recorded route, and the session would not resume.
- **A diff of the whole turn.** Each change is drawn as it is made, and `git diff`
  after Ctrl+Z also has what commands changed.

- **Links to files.** A click would open what the model may have just written with
  whatever its kind is opened with. Only web addresses are links.

## Worth doing later

- Marks that let a terminal jump from one message to the next (OSC 133). They have to be
  tried first in the terminals that jump, such as kitty, Ghostty, WezTerm and iTerm2:
  some erase or redraw what is marked as a prompt when the window changes.
- What the model writes into a call, as it writes it. The parser of the Responses stream
  drops those pieces, so the rule says only that a change or a command is written.

## How the interface is built

The interface is the [`skel-tui`](../../skel/tui/src/lib.rs) crate.
It knows the engine only through the events and requests in that file.
Its state and its drawing stay with the session, and
[`relay.rs`](../../skel/tui/src/relay.rs) is all that runs at the
terminal: it writes what it is sent and passes on keys. In an ordinary session
the two are threads of one process. In one that can detach a socket is between
them ([`detach.rs`](../../skel/cli/src/detach.rs)).
[`skel/cli/src/tui/bridge.rs`](../../skel/cli/src/tui/bridge.rs) translates
between them and Core, and [`skel/cli/src/tui.rs`](../../skel/cli/src/tui.rs)
carries out what it says. What is shown of a response before Core has it comes from
[`preview.rs`](../../skel/cli/src/preview.rs), which looks at the provider's
events on their way to Core and changes none. A
[model](../../skel/cli/src/tui/model.rs) checks both in every order in which
messages, stops, compactions, commands and their approvals can meet, also while
the terminal goes and comes. It leaves out reads, patches, permissions, `/effort`,
a stop from `/ps`, a yes that lasts and what a command leaves behind with `&`. After a change
to either, or to how Core runs turns, stops, approvals or commands, run it from `codex-rs`:

```sh
cargo test --offline --locked --profile dev-small -p skel tui::model
```

To see a change to how the interface looks or moves without building Skel, run
the [demo](../../skel/tui/examples/demo.rs) from `codex-rs`. It plays a
script in place of the engine: no model is asked, no command is run and no file
is changed. Name a scene (`answer`, `drawings`, `tools`, `approval`, `background`, `compact`
or `error`) on the command line or as a prompt. Any other prompt plays them all.
`DEMO_STILL=1` stops all motion, and `DEMO_THEME` takes a [theme](README.md#use-the-terminal-interface).
What other interfaces do, and what of it fits here, is in the
[research note](terminal-interface-research.md) and the
[comparison with opencode-native](opencode-native-comparison.md). Formulas and diagrams are laid out by the
[`skel-draw`](../../skel/draw/src/lib.rs) crate.

```sh
cargo run --offline --locked --profile dev-small -p skel-tui --example demo -- tools
```

To see its states side by side, draw the [gallery](../../skel/tui/examples/gallery/main.rs)
from the repository root:

```sh
python3 scripts/tui_gallery.py --watch
```

It serves one page on this machine, by default at `http://127.0.0.1:8737/`: the
demo's scenes, and the composer, the lists, `/status`, risky requests, failures
and more, in six themes and five window sizes. Save a source
file of the interface and the page is drawn again, in about two seconds. It
marks the stills that changed, and shows the compiler's message when the build
fails. Without `--watch` the script writes the page to
`codex-rs/target/tui-gallery/index.html` and ends. `just gallery` does the same.

State, keys and drawing are the interface's own, on a clock that the scenes
move, so the same sources always give the same page. The browser draws the text:
fonts, how dim text looks and the terminal's own sixteen colours differ between
terminals, so check a colour in the demo too. Motion shows in the demo only. A
dashed line marks the window's top, above which a terminal has scrolled. Add a
state to `SHOTS` in the gallery, or to the
[scenes](../../skel/tui/examples/scenes/mod.rs) that the demo plays too.
