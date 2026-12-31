# Features and tools

Part of [Skel's guide](README.md).

A profile can turn on stock default features and the ten listed as
`OPTIONAL` in [config.rs](../../skel/cli/src/config.rs). Skel refuses
any other feature at startup and on resume, including `token_budget` and
`context_management`, whether it comes from a profile, a project or managed
policy. A model catalog cannot turn on context resets either.

Settings for what Skel does not have, such as `notify`, hooks and plugins, do
nothing, and neither does `[mcp_servers]`, since an MCP server is an
[extension](mcp.md). One warning at the start names the ones in your own
files that Skel leaves out. A setting that only turns such a thing off gives no
warning. For `notify`, see `alert_command` under `[skel]`.

Automatic approval review and required unsupported integrations fail closed.

[Skills](skills.md), [MCP servers](mcp.md) and [panels](desktop.md#panels) of the desktop window come
as [extensions](extensions.md) that you approve. Those of these settings stay off.

Skel shows the model none of Codex's skills. It does not copy the bundled ones into its home or
scan the skill folders, whatever `[skills]` says. The
[startup fixture](../../scripts/verify_skel_startup.py) gives a home
inherited settings for apps, plugins, hooks, an MCP server, a notifier,
analytics and skills. It checks that every connection goes to the route's
endpoint, that the model is offered only the tools below, and that nothing
those settings name is started or written.

```bash
python3 scripts/verify_skel_startup.py --binary codex-rs/target/debug/skel
```

Skel offers at most `exec_command`, `wait_command`, `apply_patch`, `read`,
`checkpoint`, in a session with [skills](skills.md) `read_skill` and, in a profile that turns on the
feature `request_permissions_tool`, `request_permissions`. To these come the tools of
[MCP servers](mcp.md) that you approved and named, as `mcp__SERVER__TOOL`. The
[list](../../skel/cli/src/tools.rs) applies to every request on new and resumed threads. A catalog
entry cannot add to it, and neither can a server.

Skel has a prompt and tools of its own, and they are the default. The settings
`skel_prompt`, `skel_tools` and [`skel_checkpoint`](context.md#model-chosen-checkpoints) name the
parts, for a profile that wants one of them off. They passed the live checks on
DeepSeek, and Sonnet 5.6 passed a small repair with them. No other model has run
live with them yet.

[`skel_repeat_guard`](sessions.md#when-a-model-repeats-itself) is the guard against a model that
repeats itself. It is on by default too, and it is no part of the prompt or the tools.

`skel_tools` cuts shell output on line boundaries, keeping a third from the
head and two thirds from the tail, and drops progress-bar redraws. It renames
`write_stdin` to `wait_command` with `session_id`, `wait`, `input` and
`stop`, removes `shell`, `login` and `max_output_tokens` from
`exec_command`, and names every parameter when an argument is missing or
unknown. `read` returns plain-text pages of up to the
[tool output limit](#how-much-output-a-call-gives), each line
its number, a tab and the text, with a continuation note, and images on
models that accept them. A line too long for a page gets a `sed` command
that prints its start. The setting is part of the thread's route, so a
thread started with it on does not resume with it off, or the other way
round. Restore the setting to resume; `--confirm-legacy-route` does not
override a recorded route.

## Use Codex's prompt and tools

`--codex-defaults` brings back what Codex has in their place, for one session:

```sh
"$agent" --profile NAME --codex-defaults
"$agent" resume --profile NAME --codex-defaults THREAD_ID
```

The model then gets its catalog prompt, `write_stdin` for `wait_command`, and neither
`checkpoint` nor the context meter. The option wins over the profile. A session keeps
what it began with, so coming back to it takes the option again. The commands that Skel
prints on leaving have it, and `/new` keeps it.

**A session from before 25 December 2026 needs it too**, because Skel's own were off then.
Only a `hosted_responses` session can be newer than the settings: one from after
23 December resumes without the option. For good, set the three to `false` in the profile.

## What each tool does

Both protocols use the same [`read`](../../skel/cli/src/read.rs) handler.
It opens a file under the turn’s filesystem permissions
without starting a shell. For example, `{"path":"src/main.rs","offset":21,"limit":10}`
requests lines 21 through 30 relative to the working directory. Absolute
paths also work within those permissions. A path containing `..` is
refused, because dropping the segment before it as text can step over a
symbolic link and open a different file than the shell would. An error says
what is wrong, such as a missing file, a directory or text that is not UTF-8,
in Skel's own words, since the executor's can hold credentials.

Commands run on plain pipes with stdin closed unless `tty` is true.
`wait_command` waits for any running command or stops it, and
sends input only to a `tty` command. When the approval policy rejects
escalation, Skel leaves those options out of `exec_command`. Every model gets
the `apply_patch` tool. A patch typed as a shell command gets the same
verification and permissions. A command's wall time includes starting it, and
not the wait for your approval.

The result of `read` is a page of numbered lines. It ends with the offset to
continue from, or `[End of file]`. The first line is 1. A page holds the model's whole
[tool output limit](#how-much-output-a-call-gives), which follows its window, and the
tool's description gives it in bytes. No line is cut from the middle. With `skel_tools`
off the result is JSON instead, with the text in `content` and `next_offset`, which is
`null` at EOF, and a page stops at 200 lines or 16 KiB too.
Each call scans at most 8 MiB plus one byte to detect overflow. A page that
reaches the limit ends there and says so. A page that starts past it, a line too
large to fit on its own, invalid UTF-8 or a NUL byte produces an error.

## Saved output

Under `skel_tools`, shell output that is cut is also saved whole, after
progress redraws are dropped, so nothing the model needs is lost. The file
is `skel-output/<thread>/<call>-<id>.txt` in the Skel home, readable
by the owner only, and the cut marker names it with the range of the omitted lines,
for example `[… lines 41-960 of 1000 omitted; full output: /home/me/.skel/skel-output/…/call_1-….txt.
Read it with offset=41 limit=920 or search it with rg -n …]`. With that limit `read`
stops before the tail, which the model already has. Skel saves and names the
file only when the environment is local and the sandbox lets the model read
it. A thread saves at most 64 MiB; past that, output is
cut as before. Output larger than the roughly 1 MiB that Skel collects per
command is not saved, because the file would not be whole. Its marker gives
the number of bytes omitted instead. Skel clears any leftover folder for the
thread on startup and removes it when the session ends, so a resumed session
starts with none and an older marker's file is gone. A running session holds
a lock beside its folder, so startup also removes folders that crashed
sessions of other threads left behind. Saved
output can hold whatever a command printed, secrets included, for as long
as the session runs.

The [saved-output fixture](../../scripts/verify_skel_saved_output.py) checks
this end to end against the local DeepSeek stand-in: a command prints 30,000
lines, the marker names the file, a second command reads every line from
it, the folder is gone after exit, and a sandbox that cannot read
the Skel home gets a marker with no file. It also checks the sizes below for a
listed model and for one whose window is a guess.

```bash
python3 scripts/verify_skel_saved_output.py --binary codex-rs/target/debug/skel
```

## What a result says beside the output

- `grep` and `rg` that find nothing, and `diff` and `cmp` that find a difference, exit with 1. The result says that
  this is no failure, where it is sure which command it was.
- When the output is cut, the first line that tells of an error is kept, with its number.
- When a patch without a header after `@@` fits another place of the file too, the result names both.
- A command that goes on in the background is told as a second one if the same one runs there already.
- `read` says how to get the text of a PDF.
- If the system ran out of memory meanwhile and stopped a program, the result says so.

## How much output a call gives

How much output one tool call gives the model follows the model's context window:
half a byte for each token of the window, which is an eighth of it at four bytes a
token. It is never under 4,096 bytes or over 100,000. So a window of 8,192 tokens
gives 4,096 bytes, 65,536 gives 32,768, and 200,000 or more gives 100,000. `read`
returns that much as one page. A shell result stops at 40,000 bytes, because its
whole output is saved. The ceiling is a judgment: about 25,000 tokens, as Claude
Code gives one read. Of the 4,110 Rust, Python and Markdown files here, 2% then
need a second read, against 21% at 20,000 bytes.

The window has to be known: the model is [listed](routes.md#models-that-skel-knows), or the profile
sets `model_context_window`. A model whose window is a guess keeps 20,000 bytes.
The GPT entries state 10,000 tokens and keep them, and so does any entry of a
catalog you select. On the ChatGPT and Claude routes Skel writes the entry itself,
and it follows the window.

Set `tool_output_token_limit` in the profile to choose the size, in tokens of four
bytes. It then holds for `read`, `exec_command` and `wait_command` alike, also above
40,000 bytes. The Claude route takes 100,000 at most, because Claude Code moves a
result of more than 500,000 characters to a file of its own. A trusted project
can set it up to your own limit, or up to 10,000 if you set none: Skel cuts a
larger one to that and warns. The device profiles here set 1,024 and 2,048, which
their windows now give anyway.

Until 27 December 2026 all of these models got 20,000 bytes whatever their window,
and a limit above 10,000 tokens changed nothing.

## Skel's prompt

`skel_prompt` replaces each model's prompt with
[Skel's own](../../skel/cli/src/prompt.md), about 600 tokens. It names
only four of the tools, which are `exec_command`, `wait_command`, `read` and
`apply_patch`, and tells batch runs that no one will
answer. Your own
`model_instructions_file` or `instructions` still wins. A resumed session
uses the instructions that your settings name then, not those that it recorded.
A session resumes only with `skel_prompt` as it was when it began.

## Patches

Skel declares `apply_patch` as a tool for every model, including models
whose catalog entry has none, such as DeepSeek and Studio models. Each
patch result adds the changed lines, up to 3,000 characters: an added line
as its new line number, a tab and the text, a removed one as `-`, a tab and
the text. The final JSONL record counts patches with a line that starts
with such a number, which the model should have left out, as
`patches_with_line_numbers`. A patch needs no byte-order mark to match line 1
of a file that has one, and the file keeps it. A model that types
`apply_patch` as a shell command still goes through patch verification.
Threads started on DeepSeek or Studio with a build from before 18 December
2026 do not resume, since the declaration changes their tool policy.
