# Skel's terminal client and opencode-native

Research of 26 December 2026. It compares Skel at `19fca708f3` with
[opencode-native 0.1.0-preview.10](https://github.com/anomalyco/opencode/releases/tag/cli-rs-v0.1.0-preview.10)
(`3e8f3b9d5a`, MIT), from the source and side by side on screen: both ran in a sandbox without a
network, against one local stand-in for a model that gave both the same answers and tool calls.

It is not kept up to date. Skel now also has a [desktop window](desktop.md) with tabs, several sessions, panels and
pictures. See the [design note](terminal-interface-design.md) for the terminal interface as it is.

## Two different things

| | Skel then | opencode-native |
| --- | --- | --- |
| What it is | The agent itself, with its interface in the same process | A client of the TypeScript OpenCode server, which it ships |
| Interface | One, in the terminal's own scrollback | A full screen one, and `mini` in the scrollback |
| Interface code, with tests | 19,000 lines | 178,000 lines, on OpenTUI's native library |
| Program | One | Two, 386 MB unpacked |
| Tool calls | Each is shown, with the end of its output and each change | Hidden by default, but for the answer |
| Colours | Five that mean something, and the terminal's own | A catalogue of themes, and tree-sitter grammars |
| Plugins, tabs, sessions beside each other, media | None | Yes |

## What was taken over

| Quality | In Skel |
| --- | --- |
| Formulas are drawn, not shown as TeX | Its code, in [`skel-draw`](../../skel/draw/src/lib.rs). `mini` does not have this. |
| Mermaid diagrams are drawn | Its code for flowcharts and sequence diagrams. A reply and a dotted edge are dashed, since it tells them apart by colour alone or not at all. |
| `@file#2-4` names lines, and folders are offered | Its behaviour. The lines go to the model as `file:2-4`. |
| Letters that begin words find a file | Its idea. On 22 searches among Skel's own 5,945 files, its scorer put the file wanted at a mean reciprocal rank of 0.70, Skel's old rule at 0.75 and the new one at 0.81. |
| Earlier prompts are kept for the next session | Its behaviour, for each folder. |

**The copied code was checked twice.** It draws 320 of the 324 flowcharts and sequence diagrams in
OpenCode's own fixtures as they expect, and all 458 formulas. The other four are half written, and
stay source here. Then mangled input made it walk without end when a subgraph's ID came twice, and index
what was not there. Skel's copy has a budget of work for each diagram and a fix for the second. After
that, 1.3 million mangled sources, 386,000 of which drew, made no fault, and the slowest took 49 ms.
One more thing differs: a fraction in a line stands apart from its factors, so ½·mv² reads as `1/2 mv²`
and not as `1/2mv²`.

## What was left out

- **State diagrams, Gantt charts, Git graphs and timelines.** They are rare in answers about code and are
  5,000 more lines. They stay source.
- **The full screen, tabs, side panels, mouse and themes.** The [design note](terminal-interface-design.md)
  says why Skel prints into the scrollback.
- **Hiding tool calls**, or folding several into a count. What Skel did is what the person has to judge.
- **Tree-sitter grammars.** They colour code better, with 35 grammars in C. Skel now follows a
  `/* … */` comment over lines, which showed most.
- **Shell commands with `!`.** They would run outside the sandbox and the journal of tool calls.
- **Plugins**, a stash of drafts, and a leader key.
