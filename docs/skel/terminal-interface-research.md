# What other terminal interfaces do, and what fits Skel

Research of 24 December 2026, made before the changes of the same day to
[Skel's terminal interface](README.md#use-the-terminal-interface). The rules of the
interface as it is now are in the [design note](terminal-interface-design.md). This covers
other coding agents, general guides and accessibility. Contrast is measured by
the [WCAG](https://w3c.github.io/wcag/guidelines/22/) formula, which asks for 4.5
to 1 for text.

## Why a small set of colours

Skel prints finished work into the terminal's own scrollback. Text keeps the
terminal's foreground, and five colours carry meaning: the brand, done, waiting,
failed, and names. A catalogue of themes would add settings to that and little
else. What was missing is that the five be readable everywhere.

| On white | Before | After |
| --- | ---: | ---: |
| Brand | 3.8 | 5.7 |
| Done | 3.1 | 5.7 |
| Waiting | 3.2 | 5.9 |
| Failed | 4.5 | 5.8 |
| Names | 3.7 | 5.7 |

[Crush users](https://github.com/charmbracelet/crush/issues/755) ask for the same:
a light mode, or the terminal's own colours. `theme = "terminal"` gives the
second.

## Adopted

| Practice | Seen in | In Skel |
| --- | --- | --- |
| Shades by background | [WCAG](https://w3c.github.io/wcag/guidelines/22/) | A dark and a light shade, which a test holds to 4.5 to 1. Where the background is not known, a middle one that has less. |
| Tinted diffs, plain colours as the fallback | [Codex CLI](https://raw.githubusercontent.com/openai/codex/main/codex-rs/tui/src/diff_render.rs) | Tints in 24-bit colour only. The darkest green of the 256 colours is too light for coloured text on it. |
| Meaning never by colour alone | [WCAG](https://w3c.github.io/wcag/guidelines/22/) | `✗` for a failed call and `□` for a stopped or refused one. |
| Known terminals without `COLORTERM` | [termstandard](https://raw.githubusercontent.com/termstandard/colors/master/README.md) | kitty, Ghostty, Alacritty, foot and WezTerm by `TERM`, as over SSH. |
| `?` for the keys | [Gemini CLI](https://geminicli.com/docs/reference/keyboard-shortcuts/) | A list under the composer that leaves no trace in the scrollback. |
| Esc leaves the innermost thing first | [lazygit](https://raw.githubusercontent.com/jesseduffield/lazygit/master/VISION.md) | It closes the file list before it stops a turn. |
| Hints that get shorter, not lost | [Bubbles](https://raw.githubusercontent.com/charmbracelet/bubbles/main/help/help.go) | Hints have short forms, and labels are cut. |
| Queued messages can be taken back | [Claude Code](https://code.claude.com/docs/en/interactive-mode.md) | Up in an empty composer. |
| A key to redraw | [Claude Code](https://code.claude.com/docs/en/interactive-mode.md) | Ctrl+L. |

## Left out

- **`y` to approve.** A card can open while someone starts to type "you
  should…". A digit or Enter is harder to press by accident.
- **An alternate screen.** It would give up the terminal's own scrolling,
  selection and search.
- **A red and green palette for the colour-blind.** Signs and marks already say
  what the colours do.
- **Collapsing successful commands to a count.** Skel shows the command and the
  ends of its output. [Codex users](https://github.com/openai/codex/issues/70020)
  discuss how much to show.

## Since then

[opencode-native](opencode-native-comparison.md) was compared on 26 December 2026, on screen too. Drawn formulas
and diagrams, lines after an `@` name, and earlier prompts across sessions came from there.

On 26 December 2026 the palette was pulled apart. Rust, brick and ochre had been within
31 degrees of hue at one lightness, and the brand and a failure were hard to tell apart on
a single sign. Brick now leans to crimson, ochre to gold, moss is greener and slate bluer.
All still pass 4.5 to 1 on the grounds the test names, so the table above no longer has
the exact figures. Text that says less could not be made fainter for the same reason.

On 30 December 2026 the shades became clearer and their lightness was spread. They had all been about as light as
each other, so that with red-green colour blindness (simulated) done and failed looked the same on a dark ground.
They no longer do. On a light ground there is less room above 4.5 to 1, and the brand and waiting stay close there,
so the signs still count. The greys lost their warm tint, in the desktop window too.

`/copy` asks your terminal over SSH, and `/open` prints older folded output. What
is left to do is in the [design note](terminal-interface-design.md#worth-doing-later),
and one thing more: the background is asked for once, while terminals can
[report a change](https://contour-terminal.org/vt-extensions/color-palette-update-notifications/)
while Skel runs.
