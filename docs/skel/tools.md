# Features and tools

Part of [Skel Documentation](README.md) · Next: [Context and Checkpoints](context.md)

Skel gives the model a small, unambiguous toolset so it spends fewer tokens on tool descriptions and makes fewer tool-call mistakes. By default the model gets five tools, a ~480-word system prompt, and a live reading of how full its context window is:

| Tool | What it does |
| --- | --- |
| `exec_command` | Runs a shell command |
| `wait_command` | Waits for a running command, sends it input or stops it |
| `read` | Shows numbered lines of a file, or a picture |
| `apply_patch` | Adds, changes, moves or deletes files |
| `checkpoint` | Replaces older conversation with [the model's own summary](context.md#model-chosen-checkpoints) |

It can get more only from you:
- **`read_skill`** — registered when `[skel] skills = true`, `features.skel_tools = true`, and the session has at least one approved [skill](skills.md).
- **`request_permissions`** — registered when a profile enables `features.request_permissions_tool = true`, the session is attended (not `skel exec`), and read-only mode is off.
- **Approved [MCP server](mcp.md) tools** — exposed as `mcp__SERVER__TOOL` (omitted or refused in read-only mode).

Neither a model catalog nor a server can add to
[this list](../../skel/cli/src/tools.rs). In [read-only mode](exec.md#read-only) the model can't use
`apply_patch`, `request_permissions` or any MCP tool.

You can change this in a profile, or for one session with [`--codex-defaults`](#use-codexs-prompt-and-tools):

| Setting | Default | What it does |
| --- | --- | --- |
| `skel_prompt` under `[features]` | `true` | Uses [Skel's prompt](#skels-prompt) |
| `skel_tools` under `[features]` | `true` | Uses Skel's form of the tools, as this page describes them |
| `skel_checkpoint` under `[features]` | `true` | Adds `checkpoint` and the reading of the context |
| `skel_repeat_guard` under `[features]` | `true` | Stops a model that [repeats itself](sessions.md#when-a-model-repeats-itself) |
| `tool_output_token_limit` | follows the window | Sets [how much output a call gives](#how-much-output-a-call-gives) |

A session resumes only with the first three as they were when it started, and `--confirm-legacy-route` doesn't
override that. They passed the live checks on DeepSeek. Sonnet 5.6 made a small repair with them, and Qwen3-4B
on a local server one-line repairs in five of six tries, of which no record was kept. No other model has run
live with them yet.

## Other features and settings

A profile can turn on Codex's default features and the ten listed as `OPTIONAL` in
[config.rs](../../skel/cli/src/config.rs). Others, such as `token_budget` and `context_management`, stop the
start and the resume, whether a profile, a project or managed policy turns them on. A model catalog can't turn
on context resets either.

Settings for things that Skel doesn't have do nothing. This includes `notify`, hooks, plugins and
`[mcp_servers]`, because an MCP server is an [extension](extensions.md) that you approve. If your own files
ask for one, Skel names it in a warning at the start. For `notify`, use
[`alert_command`](sessions.md#notifications). Two settings stop the start instead: automatic approval review,
and an MCP server marked as required.

Skel doesn't use Codex's skills. It neither copies the bundled ones nor looks in the skill folders, whatever
`[skills]` says.

To check this, the [startup fixture](../../scripts/verify_skel_startup.py) uses a home with settings for apps,
plugins, hooks, an MCP server, a notifier, analytics and skills. It checks that Skel connects only to the
provider, offers only the tools above, and starts or writes nothing that those settings name:

```sh
python3 scripts/verify_skel_startup.py --binary codex-rs/target/debug/skel
```

## Use Codex's prompt and tools

`--codex-defaults` turns off Skel's own for one session, whatever the profile says:

```sh
skel --profile NAME --codex-defaults
skel resume --profile NAME --codex-defaults THREAD_ID
```

The model then gets the prompt from its catalog entry, `write_stdin` instead of `wait_command`, and neither
`checkpoint` nor the reading of the context. You need the option again each time you resume that session. The
commands that Skel prints include it, and `/new` keeps it. To make it permanent, set `skel_prompt`,
`skel_tools` and `skel_checkpoint` to `false` in the profile.

**A session from before 25 December 2026 needs the option too**, because Skel's own prompt and tools were off
by default then. The exception is a session with the provider `hosted_responses` (DeepSeek) from after 23
December, which resumes without it. Sessions that were started with DeepSeek or Unsloth Studio on a build from
before 18 December 2026 can't be resumed.

## What each tool does

**Commands** run without a terminal and with no input, unless the model asks for a `tty`. `wait_command` can
wait for any running command or stop it, but sends input only to one with a `tty`. If the approval policy
never lets a command leave the sandbox, or nobody can be asked, the model isn't offered that option. The time
shown for a command includes starting it, but not the wait for your approval. On Linux, output and errors stay
in the order in which they were written, except on another machine or with the feature `shell_snapshot_v2`.

A command that still runs after 30 seconds goes on in the background, and the model can wait for it with
`wait_command`: for 30 seconds again, or for up to five minutes if it asks. The wait ends as soon as the
command does, and also when you stop Skel or write a message, which the model then reads at once. The model is
told to start servers with `&`, so that nothing waits for them. If a command ended and left something like
that running, `wait_command` waits for only 5 seconds, unless the model asks for more.

**`read`** opens a file with the session's own file permissions, without starting a shell.
`{"path":"src/main.rs","offset":21,"limit":10}` gives lines 21 to 30. Paths are absolute or relative to the
working directory, and a path with `..` is refused, because behind a symbolic link it could lead to another
file than in the shell. Errors are in Skel's own words, since the original ones can contain credentials.

- The result has numbered lines, up to the [output limit](#how-much-output-a-call-gives). It ends with the
  offset to continue from, or with `[End of file]`.
- No line is cut. If one is too long for a page, the model gets a `sed` command that prints its start.
- Skel reads at most the first 8 MiB of a file. The model needs the shell for the rest.
- Text has to be UTF-8 without NUL bytes. Pictures are shown to models that accept them.
- Every later request sends a picture again. So a photo of more than 1 MiB goes out as a JPEG, if that is at
  most half as large. Text, drawings, most screenshots and anything with transparency stay exact. The same
  goes for pictures that you attach. Your files don't change.

With `skel_tools` off, the result is JSON with `content` and `next_offset`, which is `null` at the end of the
file. A page then also stops at 200 lines or 16 KiB.

`skel_tools` also removes `shell`, `login` and `max_output_tokens` from `exec_command`, drops the redraws of
progress bars, and lists all parameters when an argument is missing or unknown.

## Saved output

If a command prints more than one result can hold, Skel cuts it between lines: about a third is kept from the
start and two thirds from the end. The whole output is saved in the Skel home, and the result says where:

```text
[… lines 41-960 of 1000 omitted; full output: /home/me/.skel/skel-output/…/call_1-….txt.
Read it with offset=41 limit=920 or search it with rg -n …]
```

**Saved output can contain secrets**, because it holds whatever the command printed. Only you can read the
files. Skel deletes them when the session ends, or at the next start after a crash, so a resumed session has
none.

A session saves at most 64 MiB. Output over about 1 MiB isn't saved, because Skel doesn't collect all of it,
and the result then says how many bytes are missing. Skel also saves nothing if commands run on another
machine, if the sandbox doesn't let the model read the Skel home, or with `skel_tools` off.

A [fixture](../../scripts/verify_skel_saved_output.py) checks this with a stand-in for DeepSeek and a command
that prints 30,000 lines:

```sh
python3 scripts/verify_skel_saved_output.py --binary codex-rs/target/debug/skel
```

## What a result says beside the output

- `grep` and `rg` exit with 1 when they find nothing, and `diff` and `cmp` when they find a difference. The
  result says that this is no failure, if Skel is sure which command it was.
- When output is cut, the first line that reports an error is kept, with its number.
- If a patch has no header after `@@` and also fits another place in the file, the result names both.
- If the model starts a command that is already running in the background, the result says so.
- For a PDF, `read` says how to get its text.
- If the memory of a Linux machine runs out, the system stops Skel's commands before your other programs. The
  result of a command that failed then says so.

## How much output a call gives

The limit follows the model's context window: half a byte for each token, or about an eighth of the window. It
is at least 4,096 and at most 100,000 bytes, and shell results stop at 40,000, because their whole output is
saved.

| Context window | `read` | Shell result |
| ---: | ---: | ---: |
| 8,192 tokens | 4,096 bytes | 4,096 bytes |
| 65,536 tokens | 32,768 bytes | 32,768 bytes |
| 200,000 tokens or more | 100,000 bytes | 40,000 bytes |
| Not known | 20,000 bytes | 20,000 bytes |

The window is known if the model is [listed](routes.md#models-that-skel-knows) or the profile sets
`model_context_window`. OpenAI's listed models and the entries of a catalog that you select have limits of
their own, which are 10,000 tokens for GPT models. With a ChatGPT or Claude plan the limit follows the window.

To choose the limit yourself, set `tool_output_token_limit` in tokens of four bytes. It then applies to
`read`, `exec_command` and `wait_command` alike, also above 40,000 bytes. With a Claude plan it can be 100,000
at most, because Claude Code moves results of more than 500,000 characters to a file. A trusted project can
set it up to your own limit, or up to 10,000 if you have none. Skel cuts a larger one to that and warns you.

The maximum of 100,000 bytes, about 25,000 tokens, is a judgment and matches what Claude Code gives for one
read. Of the Rust, Python and Markdown files in this repository, 2% are longer.

## Skel's prompt

[Skel's prompt](../../skel/cli/src/prompt.md) is about 440 words long and replaces the one that the model's
catalog entry has. It names four tools: `exec_command`, `wait_command`, `read` and `apply_patch`. In an
unattended run it adds that nobody will answer questions. If common programs such as `python3` or `rg` are not on
this machine, it names them, unless commands run on another one.

With it comes Skel's own text on [when to ask for your
approval](../../codex-rs/prompts/templates/permissions/approval_policy/skel_on_request.md). It has the same
rules as Codex's in less than a third of the length. In an unattended run [another
text](../../codex-rs/prompts/templates/permissions/approval_policy/skel_unattended.md) says that nobody can
approve anything, also with Codex's prompt.

Your own `model_instructions_file` or `instructions` takes its place. A resumed session uses the instructions
that your settings name at that time, and not the ones it started with.

## Patches

Every model gets `apply_patch`, also one whose catalog entry doesn't have it. If a model types a patch as a
shell command instead, it goes through the same checks and approvals.

Each result lists the changed lines, up to 3,000 characters. An added line has its new number, a tab and the
text, and a removed one `-`, a tab and the text. For a deleted file it only gives the number of lines. A model
sometimes copies such numbers into its next patch by mistake: the final JSONL record counts those patches as
`patches_with_line_numbers`.

If a file starts with a byte-order mark, a patch can match line 1 without it, and the file keeps it.

**If a patch doesn't fit**, Skel changes nothing, and the result names every hunk that misses, in all files. It
shows the closest lines where the file has some, and is about 10,000 bytes long at most if several miss. Of a
great many, the last are only counted.

Skel reads two patches in one text as one patch. It ignores a `@@` with no line under it if the file has
another change. Whatever could mean two things is refused, such as words between two patches, or two that
change the same file.

A new file whose lines all lack the `+` is written as it stands, and a blank line may always lack it. If only some
lines have one, or a line begins with `***` and could be another change, the patch is refused.
