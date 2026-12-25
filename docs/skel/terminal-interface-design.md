# How the terminal interface is drawn

The rules behind [Skel's terminal interface](README.md#use-the-terminal-interface),
settled on 25 December 2026. They came out of a critique of every state in the
[gallery](README.md#how-the-interface-is-built), a walk through it as someone who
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

─ ╲ Working 12s ─────────────────────────── deepseek-flash · high ─
╱ Add something while Skel works
─ edits this folder · asks before more ───────────────── esc stop ─
  ~/skel on main · 1 changed                 context ━━──────╱── 12%
```

## The rules

1. **Three edges.** The first two columns hold one sign or nothing. What Skel or
   the person says begins at the third column, and what a call printed at the
   fifth, behind a `│`. Only the model's own prose and code begin at the first
   column, so that they copy clean. Nothing that is asked for or printed may
   write in the first two columns, which also keeps a command from imitating a
   choice on a card.
2. **No boxes.** A full-width rule means "here you speak". There is one above and
   one below the composer or a card, and nowhere else. The same words so keep one
   column from typing to transcript.
3. **One sign for a state, everywhere**, the window's title included.

   | Sign | Means |
   | --- | --- |
   | `╱` | yours, or the marked row |
   | `●` | still going |
   | `▲` | needs you |
   | `✓` | done |
   | `✗` | failed |
   | `■` | stopped or refused |

   An aside, such as a thought or a note, has none.
4. **One place for a fact.** The upper rule has the state and the model. The lower
   one has what Skel may do and what the keys do now. The footer has the place,
   what runs in the background and the context. What a turn took stands under
   that turn, and everything else is in `/status`.
5. **One thing moves** once the logo has drawn itself: the axis in the upper rule.
6. **Colour sits on signs, rules and single words**, and each keeps its meaning:
   rust is the person and what runs, moss done, ochre waiting, brick failed, slate
   names and code. Text that says less has a shade of its own, because a
   terminal's faint text is often too faint to read.
7. **A gesture has one meaning.** Arrows mark, Enter takes, Esc leaves the
   innermost thing. A letter is text wherever it is typed: it never approves,
   stops or gets lost. A digit answers only on a card, and means the same on every
   card, so the yes that lasts is the fourth. Only a bare key answers, and none
   while a draft waits, until an arrow was pressed.
8. **Every hint is true at that moment**, and names the next step. A word about
   something that is over goes with it.
9. **What may never count looks alive, not done.** A response that is still coming is
   drawn in the live area only. It goes into the transcript once the engine has it
   whole, or with `■ cut off` under it when it never will be.
10. **When room is short, details go first:** output under running calls, then
    thoughts, waiting messages, the footer and the blank rows. The rules, the row
    typed in, the heads of running calls, the request and its choices stay. A card
    gives up the middle of a long request first, then the model's reason, and says
    where.

## The words

Skel is the one who acts, and "the model" is only its name or setting. Plain words
come first, and the profile's own words, such as `workspace-write`, stand beside
them in `/status`. A hint is in lower case, and a question or a failure is a
sentence. Never promise more than there is: with full access Skel "asks if
dangerous", not "before more".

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
