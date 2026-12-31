# Proptest, Shuttle, Kani and Miri

26 December 2026 · Linux x86-64 · `main` at `60ae453c51`

This is a record. It is not kept up to date: see [Testing](testing.md) for how the suite is now.

Four tools were tried on Skel's own code and judged as the
[Stateright models](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) were: by what each found in
code that was thought done, and by faults planted one at a time. **None is added to the suite.**
What a tool found or caught, a plain test now catches without it. No model or account was used,
and nothing ran on macOS.

**The trials cover the interface, `skel-tui`, the pipe code of `codex-utils-pty` and one rule of
`codex-apply-patch`.** They were the cheapest to run. The `skel` crate, `codex-claude-code`, the journal, the stream decoders, the
sandbox and Skel's edits to Core were not tried, so this says nothing of how well those are
tested.

| Tool | Tried on | What came of it | Why it is not kept |
| --- | --- | --- | --- |
| [Proptest](https://github.com/proptest-rs/proptest) 1.9.0: random inputs, shrunk to the smallest that fails | The pace of an answer. The whole interface, in 60,000 random sessions of text that would drive a terminal | Showed a fault in the pace on its tenth input. Found no panic in the interface, and missed two raw texts that the plain sweep then found | One plain test pins the pace. The plain sweep notices more missing escapes than the random sessions did |
| [Shuttle](https://github.com/awslabs/shuttle) 0.9.12: runs threads in every order, or in random ones | The hand-over of the keys to the person's editor | Found a stall in 0.1 s | Four plain tests catch all 12 planted faults, and it catches 10. It cannot see a timeout, and brings 14 packages |
| [Kani](https://github.com/model-checking/kani) 0.69.0: proves a function for every input | The pace of an answer | Proved its arithmetic in 0.04 s. Had no result for texts of up to four bytes after 25 minutes and 4.7 GB | Skel's own code works on text, lists and files, where it does not scale. It needs a toolchain of its own, 460 MB |
| [Miri](https://github.com/rust-lang/miri), nightly of 25 December 2026: runs tests and stops at undefined behaviour | The pipe code of `codex-utils-pty` | Runs three of its tests. Caught two of four planted memory errors, where an ordinary run caught one | Nearly all of Skel's `unsafe` calls the system in ways it cannot run. It needs a nightly toolchain |

## What was found

Fixed in [`skel-tui`](../../skel/tui/src), each with a plain test that fails without the
fix:

- **An answer in a script of more than one byte a letter was not paced.** A frame's share is
  counted in bytes. Where it ended inside a letter, all that had come was shown at once. The one
  test of such text only asked that a cut fall between two letters, which the end of the text does.
  Seen while the property was written, and confirmed by it.
- **A second editor right after the first waited a second.** The thread that reads the keys gave
  way to the editor it was waiting for, and not to the next one, which then waited out its limit.
  With real threads and nothing between the two, that was 20 runs of 20. In the program a message
  goes to the interface and back between them, so the reader is mostly back first. How often it
  stalls there was not measured. Found by Shuttle.
- **The command that begins a new session named a folder that a terminal cannot show.** A full
  context shows that command. The one that resumes already left such a name out. Found by the
  plain sweep.
- **A tab in the name of a code block was drawn as a tab,** which makes a row wider than it is
  counted. Found by the plain sweep.

Found and left as it is:

- A call to a tool whose name is nearly as wide as the window has a row two columns too wide, and
  its detail one letter to a row. How to cut such a name is a choice of design.
- The first letter of a diff's line is drawn as its sign, unescaped, whatever it is. The engine
  writes `+`, `-`, a space or `\` there.

Reported, and no fault: a line break in the title of a card or the name of a fact, which are
Skel's own words, the name of the key in the advice after a refused one, which the person set, and
a live row wider than the window, which the screen breaks.

## What was measured

**The hand-over, 12 planted faults.** The plain tests start a reader on a thread of its own and
time the editor, which waits up to 30 seconds there and not one, so that a slow machine is not
taken for a fault. They caught all 12.
Shuttle caught 10. It missed an editor that waits for ever, since its locks never time out, and a
reader that goes on after a wake-up that says nothing. Its search of every order took 89 seconds
for two hand-overs and did not end for three.

**Escapes, 81 places.** Each call that escapes text before it is drawn was taken away in turn.

| What ran | Noticed |
| --- | --- |
| The tests as they were | 11 |
| 3,000 random sessions with Proptest | 28 |
| The plain sweep, [`nothing_from_outside_skel_is_drawn_as_more_than_text`](../../skel/tui/src/app_tests.rs) | 37 |
| All tests now | 43 |

The sweep sends text that would drive a terminal through every event, card, panel and form of
Markdown, and through the names of files, and fails if a control character is drawn. Of the 38
places that nothing notices, 31 escape Skel's own words or what the person set or typed, 5 escape
a second time or only measure, and 2 write the last words after the interface is over.

**Miri's reach.** A probe called each system function that Skel's `unsafe` code uses. Miri runs
`pipe2`, `socketpair`, `read`, `write`, `send`, `poll`, `fcntl`, `fstat`, `openat`, `unlinkat` and
`dup2`. It does not run `fork`, `waitpid`, `kill`, `signal`, `sigaction`, `raise`, `setpgid`,
`getpgrp`, `getppid`, `prctl`, `tcgetattr`, `tcflush`, `fdopendir`, or `mkdirat` with another
mode than `0o777`. That leaves out the saved output, the sandbox, the terminal and every test that
starts a process.

## When to look again

- **Shuttle,** when a second protocol is written by hand with locks and a condition. It reads
  `std`'s names, so the code needs no change. Loom, which is in the lock file already, has no
  `wait_while`.
- **Miri,** when `unsafe` code does more than call the system, or before the pipe code changes:

  ```sh
  rustup toolchain install nightly --component miri
  cd codex-rs && MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test -p codex-utils-pty \
    --lib -- both_ends_are_close_on_exec written_codes_read_back short_reads_carry_no_code
  ```

- **Kani,** when a number that a model sends is used in arithmetic that does not saturate.
- **Proptest,** for a rule about every input that no list of cases covers. One such rule was
  tried afterwards: an [accepted patch](test-gap-research.md#ranked-test-ideas) changes the files
  as its preview said. Of 600,000 random patches on three small files, 129,734 were accepted,
  35,915 of them with several hunks and 11,451 with a move, and all did. With the check for two
  operations on one file turned off, it failed at once. Nothing of it was kept.
