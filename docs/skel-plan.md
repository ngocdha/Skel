# Skel development plan

Plan for Codex `e783d554bf` · 13 December 2026 · independent fork · macOS arm64 first, and Linux x86-64 since Phase 4

**Build one CLI around `ThreadManager`.** (It was "one local CLI" for coding until
27 December 2026. Commands may run on another machine, and the task may be any.) Keep Codex's turn loop, shell,
patch verification, sandbox, approval machinery and session store. Replace the
front end, add a native Chat Completions client alongside Responses, then delete
the applications around Core and [what Skel never runs inside it](#keep-core-whole). We will
own this fork without merging upstream. Since 27 December 2026 it takes only
[selected security fixes](skel/upstream.md) from there.

**The first milestone** lets a terminal user repair a failing test through the
new host on Responses. **Release requires** the same workflow on hosted and
device Responses, interactively and in batch, with safe interrupt and resume.
A device session must stay local even when its server fails. Keep stock Codex
intact until Phase 4 passes.

**New Chat Completions work is [paused](#chat-work-is-paused)** as of
15 December 2026. The existing Chat routes stay, marked experimental, and
must keep passing their local fixtures.

**Optimize for the model the release routes serve.** Today that is DeepSeek
V4.1 Flash. On 16 December 2026 this replaced "optimize for frontier
models", after the OpenAI and ChatGPT routes were demoted. Measure hosted
cost per verified pass and verified tasks per hour while preserving
quality. Every default is chosen on that model and the results say so.
Measuring on a frontier model is optional and is needed only to publish a
claim about one. Treat local models as a
compatibility target. Verify safe tool use, recovery, isolation and memory fit
on the target machine. Since 25 December 2026 every model has the checkpoint and
the context meter by default, whether hosted or local. Protocol and location never determine model capability.

The [original mock experiment](#what-i-reproduced) reduced selected request
bytes by 63–87% and changed median time to first request by only 0.2–2.3 ms.
Measure host overhead, model processing and tool failures separately. The
dependency counts below describe what we retain and build.

[Architecture](#what-to-keep) · [Phases](#development-sequence) ·
[API contracts](#responses-and-chat-completions) · [Evaluation](#how-to-choose-a-default) ·
[Freehand review](#what-fails-under-scrutiny) · [Original probe](#what-i-reproduced) ·
[Finished phases](skel-history.md)

## What to keep

The [original control](skel/baseline/README.md) had 181 workspace packages.
The [current graph](skel/dependency-graph.txt) has 131, down from 183 with Skel and its
Claude Code transport. [Phase 6](skel/phase-6.md) left 136, the terminal interface added one, and
[the cut of 26 December 2026](#keep-core-whole) took six.
[Native Chat](codex-dependency-assessment.md#what-native-chat-costs) added
no Cargo dependencies. The Responses-only and dual-protocol Skel builds
reached the same 115 local and 826 external macOS packages with the same
features. Phase 3.5 added one workspace crate and no external macOS packages. Keep one engine and qualify each route separately in Phase 4.

| Existing entry point | macOS packages reached | Packages referenced across all targets and tests | Decision |
| --- | ---: | ---: | --- |
| `skel` | 117 | 129 | Use the [actual host](skel/skel-members.tsv) as the product root. Linux reaches 118 local packages by manifest analysis. |
| `codex-cli` | 163 | 170 | Freeze as the control before removing the application. |
| `codex-exec` | 147 | 156 | Capture its behavior and fixtures. It [starts the app server in process](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/lib.rs#L1149). |
| `codex-thread-manager-sample` | 114 | 133 | Use its startup and shutdown sequence as the host template. |
| `codex-core` | 108 | 130 | Keep the engine [whole](#keep-core-whole). Removing 61 of its 79 direct workspace edges individually saves zero packages. |

The CLI, exec and sample rows were measured before Phase 6 deleted them.

The `skel` Cargo package builds the `skel` binary.
Use a separate configuration and state directory during development and release.
Point Codex's home resolution there before starting any helper or loading credentials.
Keep the installed `codex` and its sessions usable as a comparison and rollback option.

```text
skel --profile hosted
skel exec --profile device --json "Fix the failing parser test"
skel resume --profile device THREAD_ID
```

| Owner | Responsibility |
| --- | --- |
| New `skel/cli/` | Arguments, input, plain terminal rendering, JSONL, approval UI, interrupt, exit status and shutdown. No shared or always-on daemon; see the [background rule](#background-sessions). |
| New `skel/tui/` | The terminal interface, forked from Localix CLI, and drawn by the rules of its [design note](skel/terminal-interface-design.md). It knows the engine only through its own events and requests, and depends on no workspace crate. Its state and drawing stay with the session. The terminal's side only relays, so a session can outlive it. |
| New `skel/events/` | What the engine tells an interface and is asked by it, and the [window's protocol](#desktop-window). Its only dependencies are `serde` and `serde_json`. |
| New `desktop/` | The [desktop window](#desktop-window), in a workspace of its own. `skel-events` is all it takes from Skel. |
| [Core API](../codex-rs/core-api/src/lib.rs#L66) and [ThreadManager](../codex-rs/core/src/thread_manager.rs#L1554) | Thread lifecycle, context, model turns, tool routing, verification events and rollouts. Use direct imports from core and protocol where the facade omits types. |
| [Model client](../codex-rs/core/src/client.rs#L3016) and [codex-api](../codex-rs/codex-api/src/endpoint/session.rs#L19) | Choose one wire API per session. Keep both HTTP clients in process and reuse transport, authentication and cancellation. |
| [Tool orchestrator](../codex-rs/core/src/tools/orchestrator.rs#L44), executor and [helper dispatch](../codex-rs/arg0/src/lib.rs#L110) | Authorize, sandbox, execute and capture results once for either protocol. Keep validated patches and resumable commands. |

**Skel's own crates are in `skel/`** since 29 December 2026. Every crate in `codex-rs/` is one of Codex's,
with Skel's changes, and stays where upstream has it, so that [security fixes](skel/upstream.md) still
apply. All of them are one Cargo workspace, which is in `codex-rs/`.

Use `exec_command`, `wait_command` (today `write_stdin`), `apply_patch` and `read` as the
[shared toolset](skel/minimal-tools-research.md) where supported.
Require the advertised tools to agree with
the effective model, managed policy and registry. Preserve trusted instructions,
permission guidance and user changes. Keep one foreground thread and serial
mutations. Defer a multi-agent scheduler, repository index, editable
transcript, automatic model routing and full-screen terminal UI. The terminal
interface added on 24 December 2026 is not full-screen: it prints finished
work into the scrollback and redraws only the rows around the composer. A
[desktop window](#desktop-window) was approved on 26 December 2026. A plugin API was
deferred here too, until the decision on [extensions](#extensions) of 28 December 2026.

### Background sessions

**Decided on 24 December 2026.** No shared or always-on daemon. A session may
keep running in the background only when the user asks, and its process ends
with the session. This narrows "no persistent daemon", which had stood since
the first thin CLI without a recorded reason.

- **Why not a shared daemon.** One crash or one outdated process would affect
  every session, and it would hold credentials and settings while idle.
- **Why allow one process per session.** Closing the terminal or losing SSH
  cancels the turn today. The conversation can be resumed, but the
  interrupted work is lost.
- **What stays.** Unless the user asked for a session that can detach,
  closing the terminal still cancels the turn and stops its commands as it
  does now. Each process still runs one thread with serial mutations.

[Phase 7.5](#stage-b-detach-and-reattach) builds it, and its
[SSH stage](#stage-c-ssh-machines) relies on it.

### Approvals, effort and finding sessions

**Decided on 25 December 2026**, after the
[inventory](skel/tui-capability-inventory.md) of what the terminal
interface does not show, and built the same day.

- **An approval may last for the session.** Until now it covered one command or
  patch, or the requested permissions for one turn. It covers a command, files or a
  network host. Permissions stay with their turn, and a resumed session asks again.
- **Reasoning effort may change in the middle of a session**, with `/effort`. It is
  the one override of a later turn. A session resumed in the interface keeps an
  effort that was chosen so, until the profile's own is changed. Unattended runs go
  by the profile. Still to be
  measured: what a change does to DeepSeek's cache.
- **`skel sessions` gets built.** It was left for later in
  [Phase 7.5](#stage-a-six-small-features).

### Go on after a crash

**Decided on 28 December 2026.** A session whose last call lost its result was refused
for good, and its work with it. Now the resume records the missing result, as Pi's durable
harness does, and the session goes on.

- **Nothing runs twice.** Of the calls that can change something only the first without a
  result can have run, because each result is on disk before the next one begins. It is
  recorded as unknown, and the others as not finished. The
  [model of the journal](#stage-b-model-managed-context) checks this for a crash at any point,
  also inside the resume.
- **The person is asked first** if a command or a patch was cut off, by the question that
  approvals use. That includes a command that went on behind the turn. A script needs an option
  for it.
- **Not taken from Pi:** it runs a call again whose tool is marked as safe. Skel leaves
  that to the model, which may ask for it again.

### Desktop window

**Approved on 26 December 2026**, for Linux first. Two programs: `skel-desktop` draws
the window and runs `skel --window`, the engine, as its child. They exchange lines of
JSON over the engine's stdin and stdout.

- **Why two programs.** Skel gains no graphics dependency, and `cargo tree -p skel` must
  show no Rune or OpenCode crate. A fault in the drawing cannot corrupt a session.
- **What is reused.** `session-view`, `opencode-code-view` and `opencode-ui` of
  [OpenCode](https://github.com/anomalyco/opencode) at `749499592f`, with the Rune
  revision that commit names. Its server, terminal, browser, office engine, plugins,
  updater and telemetry are left out. Since 28 December 2026 the window has [panels](#panels),
  which take nothing from OpenCode's plugins but PsychoScript, the engine that runs their scripts.
- **One engine, one session.** The window can have several sessions open, each with an engine of its own
  since 29 December 2026. An engine first answers questions about profiles, saved
  sessions and accounts. `open` makes it the engine of one session, and it ends with that
  session. The window asks such questions of a second, short-lived engine while a session runs.
  This keeps the [background rule](#background-sessions): nothing outlives the window.

**The protocol** is [`window.rs`](../skel/events/src/window.rs), which has its number.

| Rule | Why |
| --- | --- |
| Both sides say their version first, and any difference ends the engine. | The two programs are installed together, so there is nothing to negotiate. |
| Every engine names its run with a random ID, and each request to a session carries it. | An answer meant for an earlier engine cannot reach an approval with the same number. |
| An approval is answered only while it waits, once, and only with what it offered. | A late or repeated click does nothing. |
| A line that is cut off, too long or not understood ends the session. It is never guessed at. | A half-written answer must not count. |
| A closed pipe is a closed terminal: the turn is cancelled, its commands stop and the session is saved. | The window can crash or be killed. |
| The engine moves the pipe off its stdin and stdout before anything else runs. | No command can read an answer, write one or hold the pipe open. |

**Accounts.** Changed on 29 December 2026: until then the window never asked for a credential, and only
named a command to run in a terminal. Now a person signs in and gives a key from its settings. It
still reads and stores none:

- A sign-in is the engine's work, in the person's browser. For Claude it is the installed Claude
  Code's own, and for ChatGPT that of `skel login`. The window hears only how the account stands.
- A key that the person types goes through the pipe to the engine, which saves it in `.env`. The
  profile says which variable it is for, and the window does not. No message prints it, and the window
  drops it as it is sent.

Every
[Team-seat and credit check](skel/claude-code.md#never-spend-claude-credits) stays in the engine, and the person
confirms for each session that usage credits are off, as `--verified-credits-disabled` does.

**Limits.** Both programs compressed: 100 MiB. The window's memory: 150 MB idle and 250 MB
in a busy session.

| Phase | Deliverable |
| --- | --- |
| 1–2 | This decision, then `skel-events`, with the terminal interface unchanged |
| 3 | A made-up session, read-only, measured against the limits before anything else is built |
| 4–5 | `skel --window`, then chat, interrupt, approvals and resume |
| 6 | Session list, diffs, themes, profiles and account status |
| 7 | Desktop entry, install notes, CI for `desktop/` alone, review and a second measurement |
| 8 | Finding and adding a model, a first message in the form, folded steps, changed files by turn, and find |
| 9 | `@` files, `/` commands and a palette, and several open sessions |
| 10 | Settings, providers with sign-in and keys, a model and an effort for each new session, and a worktree for each |
| 11 | Changes by file with ticks, a way back from a worktree, comments on answers, sessions by project, and files and output beside the session |
| 12 | Undo for what a turn did to a file, buttons on waiting messages, what the context holds, how long a step took, more contrast, and a list of soft glass |

The first seven are built on Linux and macOS. Phases 8 to 10 were checked on macOS alone on
29 December 2026, phase 11 on Linux alone on 30 December, and
phase 12 on macOS alone that day. Their size and memory are not measured yet. [The window's own page](skel/desktop.md) has how to install, use
and check it, and what it leaves out.

### Extensions

**Decided on 28 December 2026.** This reverses "Defer a plugin API" and the choice to leave out
plugins, skills and MCP. A person can add panels, skills and MCP servers to Skel, only through one
approval. This entry decides the approval and nothing else. [Panels](#panels), [skills](#skills) and
[MCP servers](#mcp-servers) have an entry of their own each.

| Rule | Why |
| --- | --- |
| Extensions are in `SKEL_HOME/extensions` alone. | A project that was cloned must not add, name or approve one. |
| The digest covers the kind, name, rights, and every file's path, mode and bytes, each with its length before it. For a server it also covers the files elsewhere that its command line names. | Any change asks again, and nothing can move from one field to another. |
| The folder is read once. A yes stores those bytes, and only that copy is loaded, checked against the record. | What runs is what was shown, with no gap between check and use. |
| A question has a number, and a yes goes back with it and the digest that was on the screen. | The one who shows it can be another process, and the folder can change meanwhile. |
| The question itself says how much of the extension it does not show. | The model will write extensions too, and can hide things in one. |
| Nothing is loaded before the yes is on disk. A damaged or unknown record is no yes, and neither is one from another machine or user. | A crash, a bad disk or a cloned home must not widen anything. |
| The sandbox hides the approvals and keeps the home read-only, at every launch and after any grant. | **This is the control:** a sandboxed command cannot approve or change an extension. |
| A yes is asked for on a terminal, or in the [desktop window](#panels), and no option gives it. | It stops a mistake and a script. It proves no person, so no later step may rely on it. |
| No automatic reviewer, no `never` policy, no piped input and no unattended run answers. | Each would be a yes that nobody gave. |
| A right exists only where something enforces it: `session` for a panel, none for a skill, and for an MCP server `run`, `network`, `unsandboxed`, `variable` and `tool`. | A right that nothing holds to is a promise the person relies on. |
| The words that a person reads for a kind or right, and what these allow, go with the tag of the digest. A change to either takes the next tag for that kind. | An old yes must not cover a new meaning, and one for another kind stays. |
| What can do the most harm is nearest to the answer: first on a card, last on a terminal. | The list of a server's tools pushed "outside the sandbox" off the screen. |
| If an extension may leave the sandbox or use the network, a digit only marks an answer and Enter gives it. | The model can ask for two commands right before it, and the same key would allow all three. |
| A changed extension is not loaded in its old version either. | The person may have changed it for a reason. |

A step that loads a kind takes an `Approved` and nothing else, sees to every right it has, and asks
`holds` before a use that a revoke should stop. A program gets its files from `unpack`, which
compares them with the approved ones at each start, and runs in that folder. It is refused if
commands of the session could write it, a script that it is given or a folder of its `PATH`, or if one
of `elsewhere` changed.

The settings for plugins, hooks, skills and `[mcp_servers]` inherited from Codex still do nothing.
The code is [extensions.rs](../skel/cli/src/extensions.rs), and
[Extensions](skel/extensions.md) says how to use it and what it does not protect against.

### Panels

**Decided on 28 December 2026**, as the first use of the [approval](#extensions). It reverses the choice
to leave plugins out of the [desktop window](#desktop-window), for one small kind: a script that a person
wrote or copied, which sees the numbers of the session and shows them under the list of sessions.

| Rule | Why |
| --- | --- |
| One value goes in and one list of lines comes out: titles, texts, rows and bars. The value is a whole snapshot each time. | The script cannot leave its place, cover anything, look like a question or be pressed. If it falls behind it misses nothing. |
| Each run is a process of its own, with limits that the system holds. | Nothing holds a script inside the window's process, as measured below. |
| That process can make 18 system calls. Any other is refused, and without this filter no script runs. | The limits stop no call that needs no new file, such as one that removes a file or ends a program. It is for the day that PsychoScript has a hole. |
| The engine looks the panels up, asks, and hands over the approved copy. The window never reads one from disk. | Trust is decided in one place. |
| An answer about an extension is a request of its own. It names the digest that was shown. | No answer about a command, no policy and no late click can load one. |
| A question about an extension waits beside a turn, in either interface. What the turn asks comes before it. | Nobody has to answer it, so it must hide nothing that somebody has to. |
| The engine asks `holds` before each value that it hands over. | A panel that was revoked goes in the middle of a session. |
| A right that a panel would not get, or a file that nothing would use, refuses it. | A yes must not seem to say more than it does. |
| The panel that comes with the window is shipped as source, and asks like any other. | No tier skips consent. |
| One that fails is taken out with one line that says why, and is not started again by itself. | What failed once would most likely fail at every new value. |

**Why not in the window.** The first design ran the script there, without regular expressions and
timers, and with a second thread that watches it. That does not hold. PsychoScript looks at its limits
once in 20,000 steps, which can be 400 calls that copy megabytes each. With both limits set, 8 MiB and
50 ms, a loop of `repeat` passed 6 GB and a loop of `sort` kept the thread for 15 seconds. The second
thread could then only end the window. In a process of its own the worst of 60 hostile scripts ended
after one second with 75 MB, while the window took every key. A run takes about a millisecond, and
the two ends of the process are about 160 lines. The window has no script engine in it: it grew by
0.2 MB, and without a panel it uses as much memory as before. The price is that a script draws nothing
but the four kinds of line, and gets no pointer or key.

**Where panels end.** Two more were sketched and not built: the files that the session changed, and
the commands that it ran with their results. Neither needs a new call or another kind of line. Each
needs a right and a part of the value of its own, since a yes to "what the session used" is none to
file names or command lines, and the window shows both already. The rule was to stop if two more panels
each need something new, so **panels end here** until somebody has a panel that they miss.

[The window's page](skel/desktop.md#panels) says how to add and write one. The code is
[panels.rs](../skel/cli/src/panels.rs) in the engine and
[panel.rs](../desktop/src/panel.rs) in the window.

### Skills

**Decided on 28 December 2026.** This reverses the choice to offer no skills, for those that the
person put into their home and [approved](#extensions). They are off by default. For a model they stay
off until [SkillsBench](skel/testing.md#do-skills-help) shows that they help it.

| Rule | Why |
| --- | --- |
| The switch is `skills` under `[skel]`, in the person's own files. Without it no request changes. | A project must not bring instructions along. |
| A session has its skills as bytes in memory, from the approved copy. `read_skill` finds a file by its whole name in the skill and by nothing else. | There is no path to lead astray, no folder to walk and nothing to swap between the yes and the read. |
| The model is told the names and descriptions once, in at most 8 KB, as text that neither the person nor Skel wrote. | The prompt cache needs the same bytes for the whole session. After a compaction the list comes again, and a resumed session is told what changed. |
| A name is `a-z`, `0-9` and hyphens, and no tool's. A description is one line that can neither end the list nor hide a character. | Both are in the prompt before anybody wanted the skill. |
| Commands read and run the files in the folder that `unpack` makes, as a session starts and whenever the model reads `SKILL.md`. Skel runs none itself. | A script then has the sandbox and the approvals of any other command, so a skill needs no right. A resumed session knows the folder from before. |
| What draws nothing is a number in the question and for the model, unless the character before it uses it ([unseen.rs](../codex-rs/codex-mcp/src/unseen.rs)). | A row of joiners can hold words that nobody saw. An emoji or a Persian word needs one. |
| `holds` is asked before each read and at each step. | What the person takes back is gone in the middle of a session, and the model is told not to follow it, after a compaction again. The tools stay as they are, for the cache. |
| An interface asks about one skill after the other, until a no. A yes that comes after the first request counts from the next session on. | Whoever copied forty skills can still work, and the list does not change under the model. |
| Skel writes no skill and approves none. | In SkillsBench, skills that models wrote made results worse. |

**What is reused.** Codex's parser of the header, and Core's record of what the model was told.
Codex's scanner of skill folders stays off, as nothing here walks one. Three of its fixes came over
all the same, because Skel links it ([changelog](../CHANGELOG.md)). Goose's way to read a file in a folder
safely is not needed, since a session opens none.

[Skills](skel/skills.md) says how to use them. The code is
[skills.rs](../skel/cli/src/skills.rs).

### MCP servers

**Decided on 28 December 2026**, as the third use of the [approval](#extensions). It reverses the choice
to clear every MCP server. The code is the one that came with Codex, kept dormant until now. What is
new is who decides.

| Rule | Why |
| --- | --- |
| A server is an extension of the person's. `[mcp_servers]` does nothing in any settings file. | There is one approval, for exact bytes, and a project has no say in it. |
| The model is offered the tools that `extension.toml` names and no other. | The person reads each name before they say yes. A server can add a tool, or change what it says of one. |
| Each call is asked about, with the server, the tool and all that is sent. A yes is for once, or for that tool until the session ends or the tool says something else of itself. | A server's hints are its own word. No policy, reviewer or hook answers. |
| Where nobody can be asked, only a tool that the person's own settings name is offered. | A run in the background must not stop, or widen anything. |
| An interface asks about the servers that wait once it has asked about the skills, one at a time ([asks.rs](../skel/cli/src/extensions/asks.rs)). A no ends those of its kind alone. A yes that comes after the first request counts from the next session on. | One rule and one order for both. A server that came later would change the start of each request. |
| No tool of a server in a read-only, an ephemeral or a remote session. | Nobody knows what a tool changes, an ephemeral run records no call, and a server here would work on the wrong machine. |
| The sandbox is that of the session's commands, without the network. `network` and `unsandboxed` are rights that the person reads. | A server then gives the model nothing that a command would not, until somebody says so. |
| No word of `run`, no first line of a script and no folder of `PATH` may lead to where commands write. | Else a command could become the server, and have its network and its token. |
| A file elsewhere that one of these names is compared with what it was at the yes, before each start, unless only root can change it ([named.rs](../skel/cli/src/extensions/named.rs)). | A command can still change it: with a grant, from another project, or by a hard link. What an interpreter loads by itself stays open. |
| Code on the command line is refused, as in `sh -c`. | Nobody would see to what it starts. |
| Each server has a temporary folder of its own in the Skel home. | Commands write in the one of the session. |
| Skel starts itself beside each server, on Linux by the file that it runs and not by its path. That process takes the approval again, makes the sandbox and ends the server when Skel is gone or the yes is. | Each start passes the same checks, also the third one, and nothing outlives a crash. A command can have put another program at the path. |
| A call is sent once. A result that a crash took is recorded as unknown. | As for commands. |
| Only text comes back. | An image that a provider does not take would fail every later request. |
| Only local servers over stdio. No sign-in, elicitation, sampling, roots, resources, prompts, tasks or apps. | Each is a way around the question, or a second one to answer it. |

The protocol is MCP 2026-07-28, with the older ones for servers that do not know it. Tool search came over
with the port and stays off: the budget for all tools is 64,000 bytes or a tenth of the window, and a
person names few. **Next, if somebody needs it:** servers over HTTP, which want a rule for the sign-in and
for the address, and images from a tool.

[MCP servers](skel/mcp.md) says how to add one and what holds it. The code is
[mcp.rs](../skel/cli/src/mcp.rs) and [serve.rs](../skel/cli/src/mcp/serve.rs). Core's part hangs
on `mcp_tools_only` in its [config](../codex-rs/core/src/config/mod.rs).

### Keep Core whole

**Decided on 16 December 2026, amended on 26 December.** Delete the applications
around `codex-core`, and keep Core and every crate it needs. The amendment deletes
features inside Core that Skel never runs, where nothing it keeps depends on them:
real-time voice, the review task, the tools and message board of several agents, and
parts of plugins, connectors and apps. The [changelog](../CHANGELOG.md) lists them.

- **What a cut must leave as it was.** The requests to a model, saved sessions in both
  directions between builds, every key in `config.toml` and every feature name, the
  generated schemas, and a test for each behavior that stays.
- **What stays, though Skel does not use it.** The code that runs a tree of agents, most
  of the plugin and app code, and Code Mode. Sessions, Guardian, MCP, skills and hooks
  are built on them, so a cut there means rewriting Core.
- **Why the rest stays.** Removing 60 of Core's 78 direct workspace dependencies
  one at a time saves no packages. Deeper cuts mean rewriting Core, and upstream
  fixes are easier to port into a Core that stays close to the original.
- **Edits are still allowed.** Change Core to fix a bug or to do something an
  extension can't, such as replacing history at a checkpoint. Put new tools in
  `skel/cli` and register them the way [`read`](../skel/cli/src/read.rs)
  is. List each Core edit in the changelog.
- **Core already differs from stock.** At `1961ac9ba0` Skel has added 1,635
  lines and removed 179 across 35 Core source files, not counting test files.
  These include Chat and the recovery fixes, and they stay.
- **The cost.** About 540,000 lines of Rust remain in `codex-rs/core`, tests included. Some are
  features that could affect a session. The
  [list of accepted features and tools](skel/tools.md#features-and-tools)
  keeps those switched off, so keep that list strict.

## Development sequence

**Linux compatibility is required for every remaining phase.** Preserve
`x86_64-unknown-linux-gnu` alongside Apple Silicon. Keep platform-specific
dependencies conditional and test new subprocess and transport code on Linux.
Phase 4 establishes the native Linux baseline. From then on, a failed or
skipped Linux build or smoke suite blocks phase completion and release.

**Keep the sandbox current.** The fork takes no upstream merges, so the
sandbox stops gaining upstream fixes unless someone ports them. At each
phase boundary, look for upstream security fixes, in the sandbox's crates first, and
port them with their tests, as [Upstream Codex](skel/upstream.md) describes. Keep the local changes in those crates
small and list them in the changelog. At `3cd134ff0c` they amount to 89
lines in `arg0` and `sandboxing`, from the Linux helper fix.

**Stay lean in routes as well as crates.** Name the release routes at the
Phase 4 exit. Every other route stays experimental, keeps its local
fixtures and is not requalified in later phases. Each extra route repeats
every later qualification step. The ChatGPT subscription route was the
first to be demoted, on 16 December 2026, when the subscription ended.
The built-in OpenAI API route was demoted the same day. Its Responses path
already ran live through the ChatGPT profile on macOS, nothing in Phase 5
uses it, and a live repair with an API key costs paid credits. It returns
by passing one live repair with resume on both platforms. The Claude route
was demoted the same day, because no more Claude runs are planned. The
release routes are therefore custom hosted Responses, which is DeepSeek
today, and device Responses with a local model, which is Qwen3.5-4B today.
Confirming a Phase 5 result on
an OpenAI frontier model is a Phase 9 option, not a gate.

For one Rust engineer familiar with this repository, allow **4–7 engineering
days** to the first thin Responses host and **13.5–23** through Phase 4,
including the Phase 2.6 prototype. If Phase 3.5 proceeds, add **2–4 days**
and re-estimate qualification work from the prototype results.

**The remaining phases run in the order 4, 6, 5, 7, 7.5, 8, 9.** Stages B
and C of Phase 7.5 can finish later and do not hold up Phases 8 and 9. On 16 December
2026 the deletions in Phase 6 moved ahead of Phase 5. The numbers stay the
same so that existing links and records still make sense. A trial left Skel's
Linux dependency tree identical, so deleting first does not disturb
Phase 5, and Phase 5 is then built on the repository that ships.

**Phase 5 is committed work.** On 16 December 2026 model-managed context
became its second stage, following the
[design critique](skel/design-critique.md). Deleting applications
cannot show whether a model can manage its own context, and that answer
decides how much of the fork is worth keeping. On 18 December 2026 the
phase stopped measuring. It adopts the Pi, Freehand and oppi designs once
they work through DeepSeek, and Phase 9 measures them. The **21.5–38 day**
subtotal covers the other scheduled phases through packaging, excluding
conditional Phase 3.5. Estimate Stage A against the Phase 4 baseline and
Stage B against the Stage A build. Include implementation, cross-platform verification and rollback in
both estimates before publishing a release date. Budget model provisioning,
unattended trials and optional optimizations separately. Revisit estimates
after the first two live traces and the first clean build of the reduced workspace.
The Phase 6 estimate was never revised after the trial.

Finished phases keep a short entry below. Their steps, limits and exit
checks are in the [plan history](skel-history.md).

| Phase | Days | Deliverable and condition for moving on |
| --- | ---: | --- |
| [0. Freeze the control](skel-history.md#phase-0-freeze-the-control) | 1–2 | Reproducible baseline, fixture traces and dependency inventory |
| [1. Replace the front end](skel-history.md#phase-1-replace-the-front-end) | 3–5 | A verified Responses edit, approval, interrupt and resume |
| [1.5. Clean up repository metadata](skel-history.md#phase-15-clean-up-repository-metadata) | Parallel | Skel project guidance and issue routing, stock CLI preserved |
| [2. Separate protocol from location](skel-history.md#phase-2-separate-protocol-from-location) | 2–3 | Explicit routing, unchanged Responses fixtures, incompatible settings rejected |
| [2.5. Unify Skel product identity](skel-history.md#phase-25-unify-skel-product-identity) | Included | Skel command, isolated home, build targets, docs and verification scripts agree |
| [2.6. Prototype Claude subscription inference](skel-history.md#phase-26-prototype-claude-subscription-inference) | 0.5–1 | Isolated feasibility report before Chat implementation |
| [3. Implement Chat Completions](skel-history.md#phase-3-implement-chat-completions) | 4–7 | Complete streamed tool round trip and correct replay in deterministic tests |
| [3.5. Integrate the Claude CLI adapter](skel-history.md#phase-35-integrate-the-claude-cli-adapter) | 2–4 | Conditional on Phase 2.6 passing and Phase 3 completion |
| [4. Qualify both protocols](skel-history.md#phase-4-qualify-both-protocols) | 3–5 | Qualify both Responses routes and keep the Chat and Claude fixtures passing. The ChatGPT and Claude subscription routes are experimental and do not gate this phase. Pass the native Linux build and smoke suite before pruning. |
| [6. Remove unused applications](skel-history.md#phase-6-remove-unused-applications) | 3–6 | Runs before Phase 5. The outer applications go first, then the optional runtimes, in two commits. Core stays whole. Skel's dependency tree is unchanged, the Linux suite passes and Core's own tests are accounted for. |
| [5. Minimal prompt, minimal toolset and model-managed context](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context) | Scope after Phase 4 | Stage A adopts the short prompt and the four tools. Stage B adopts model-chosen checkpoints with a context meter and must also pass a Stateright model check of the tool journal. Each becomes the default once it works through DeepSeek V4.1 Flash, on the repository Phase 6 leaves. No performance is measured here. |
| [7. Simplify the remaining repository](#phase-7-simplify-the-remaining-repository) | 2–4 | Product-only build, install and CI. The model catalog is trimmed once Phase 5 has settled the prompt. Core loses only [what Skel never runs](#keep-core-whole). |
| [7.5. Session features and detach](#phase-75-session-features-and-detach) | Done, 25 December 2026 | Stage A adds six small features to the interface and command line and leaves every model request unchanged. Stage B lets a session detach when the user asks. Stage C uses that to work on another machine over SSH. Only Stage A comes before Phase 8. |
| [8. Requalify context management after pruning](#phase-8-requalify-context-management-after-pruning) | Up to 2 | The Phase 5 Stage B fixtures and model check pass on the Phase 7 build. The live DeepSeek checks are repeated only if Phase 7 changed what Skel sends. |
| [9. Benchmark and release](#phase-9-benchmark-and-release) | 3–5, plus the workload | The task set and runner, paired results for the Phase 5 defaults, compatibility record and tested rollback |

### Phase 0. Freeze the control

Done. The [control record](skel/baseline/README.md) has the pinned build,
fixture traces and dependency inventory. [Steps and exit check](skel-history.md#phase-0-freeze-the-control).

### Phase 1. Replace the front end

Done. `skel/cli` runs threads through `ThreadManager` with approvals,
interrupt and resume. [Steps and exit check](skel-history.md#phase-1-replace-the-front-end).

### Phase 1.5. Clean up repository metadata

Done. [Steps and exit check](skel-history.md#phase-15-clean-up-repository-metadata).

### Phase 2. Separate protocol from location

Done. [Steps and exit check](skel-history.md#phase-2-separate-protocol-from-location).

### Phase 2.5. Unify Skel product identity

Done. [Steps and exit check](skel-history.md#phase-25-unify-skel-product-identity).

### Phase 2.6. Prototype Claude subscription inference

Done. The [go/no-go report](skel/claude-probe.md) passed.
[Steps and exit check](skel-history.md#phase-26-prototype-claude-subscription-inference).

### Phase 3. Implement Chat Completions

Done. Both Chat routes pass their fixtures. New Chat work is
[paused](#chat-work-is-paused). [Steps and exit check](skel-history.md#phase-3-implement-chat-completions).

### Phase 3.5. Integrate the Claude CLI adapter

Done on macOS arm64, 14 December 2026. The route has been experimental since
16 December. On 25 December it was rebuilt after T3 Code's adapter: one process
serves a conversation, and Skel's tools are offered to it directly. One live
repair with resume passed on that version, with Sonnet 5.6 on Linux. [Steps and exit check](skel-history.md#phase-35-integrate-the-claude-cli-adapter).

### Phase 4. Qualify both protocols

Done, 17 December 2026. Commit `6c9397f1e2` is tagged `skel-phase4`, the
[control](skel/phase-4.md#phase-4-control) and rollback point for later
phases. Live repairs on both release routes ran on macOS only. The sandbox
review due at this boundary was put off and caught up on 20, 21, 24
and 26 December; the [changelog](../CHANGELOG.md) has each range and what was ported.
The last one reached upstream `f8cc658d46`. [Steps, limits and exit check](skel-history.md#phase-4-qualify-both-protocols).

#### Subscription-only qualification

The ChatGPT and Claude routes are experimental. The checks either must pass to
return are in the [history](skel-history.md#subscription-only-qualification).

### Phase 6. Remove unused applications

Complete on 17 December 2026. The [Phase 6 record](skel/phase-6.md) has
the results, the retired tests and what is left. Core stayed whole [until 26 December](#keep-core-whole).
[Steps and exit check](skel-history.md#phase-6-remove-unused-applications).

### Phase 5. Minimal prompt, minimal toolset and model-managed context

**One phase, two stages, after the deletions.** Changes to Rust code start once
[Phase 6](skel-history.md#phase-6-remove-unused-applications) has passed. Stage A pairs a
Freehand-inspired minimal prompt with a Pi-inspired minimal toolset and
oppi's tool results. Stage B adds a model-written checkpoint and
Freehand's context meter, so the model decides what to forget. On 16 December 2026
the context work moved here from Phase 8, following the
[design critique](skel/design-critique.md), and the two were merged
because they share a model and their prerequisites.

**Adopt the designs here and measure them later.** This was decided on
18 December 2026. Phase 5 builds the ideas taken from Pi, Freehand and oppi
and makes them Skel's defaults once they work through DeepSeek. It runs no
performance comparison. The matched workload, the control arms, the stock
Codex control and spend per verified pass all move to
[Phase 9](#phase-9-benchmark-and-release). This replaces the rule of
16 December, which adopted a change on equal quality and fewer tokens.

**Keep the stages in order.** Stage A changes the prompt and tools on the
Phase 4 build, with runtime context management unchanged. Stage B changes
only context management on the Stage A build. The short prompt alters how
much of the window is free, so Stage B starts after Stage A's prompt and
tools are settled. Land each change as its own commit.

**Three settings, not one per change.** This was decided on 18 December
2026 to keep Skel lean. One setting selects the Skel prompt, one the tool
changes as a group, and one the checkpoint with its meter. These are the
units Phase 9 measures. A tool change that breaks is fixed or reverted by
its commit, since it has no switch of its own. Phase 9 removes the first
two settings once it has measured them. The declared `apply_patch` with its
diff result had a fourth setting until the same day, when both release
servers accepted the declaration and it became unconditional in Skel.

**Skel's own are the default everywhere.** Decided on 25 December 2026. The three
settings are on in the feature table itself, so no route turns them on, and
`--codex-defaults` turns them all off for a session. Until then they were on for
`hosted_responses` only, and Chat routes refused the checkpoint because Chat work is
paused. Nothing in the Chat projection stood in its way, and its cases now run there
too. The other routes have fixtures and no evidence that a model does better with
them: Phase 9 has to measure that. Core's inherited tests check Codex's tools, so their
shared set-up turns the three off, and Skel's own tests turn them on by name.

**A change works through DeepSeek when all of these hold.**

- **Fixtures.** The local fixtures pass on both wires, on macOS and Linux,
  with the safety and protocol gates.
- **Request.** DeepSeek accepts the request with the new prompt and tool
  declarations.
- **Live checks.** A one-step repair at `low` effort and a multi-step task
  at `high` effort each finish with a verified result. Each changed tool is
  called at least once and its result returns to the model. A cold resume
  of the multi-step task continues correctly.
- **Rollback.** Turning its setting off restores the earlier behavior.

**Test on DeepSeek V4.1 Flash alone.** This was decided on 16 December 2026
and replaces the earlier per-model comparison, the Nanbeige prompt test
and a same-day choice of Claude Opus 5.5. The 1214 revision has moved
closer to the frontier, and the [DeepSeek route](skel/routes.md#use-deepseek)
has already passed live repair, compaction and cold resume.

- **Effort.** DeepSeek accepts `none`, `low`, `high` and `max`, with no
  medium. Use `low` for small tasks, such as plumbing checks and one-step
  repairs, and `high` for agentic workflows.
- **Pin the revision.** The example profile names `deepseek-flash`, which
  can move. Record the dated revision the API reports with every live check.
- **Sampling is not fixed.** DeepSeek ignores temperature while thinking.
  Repeat a failed live check before treating it as a defect.
- **Public code only.** This route sends prompts and code to DeepSeek, so
  use only tasks from public repositories. Set a spend ceiling for the
  live checks.

**Before either stage**, complete the shared setup.

- **Done, 16 December 2026, ahead of the Phase 4 freeze.** Fix the
  [context reset that strands a session](skel/design-critique.md#an-inherited-context-control-can-strand-a-completed-session).
  Every candidate checkpoint is checked against the cold-resume rules before
  it is installed, and the previous history stays when the check fails.
- **Done, 16 December 2026.** Accept only a
  [listed set of features and tools](skel/tools.md#features-and-tools).
  Anything else is refused at start and at resume, intersected with managed
  policy. Dormant Codex features stay compiled in after pruning, and this bug
  came from one, so the list is what keeps them out of a session. Stage B
  must add its checkpoint tool to the list.
- **Done, 16 December 2026.** Fix [code audit](skel/code-audit.md)
  findings 1–4, 7–9 and 11. No command starts after an interrupted response,
  a broken item or an unparsed batch. History keeps the model's order, and an
  empty answer or a denial cannot pass as success. Both stages run unattended
  repairs, and the Phase 4 control will include the fixes. Finding 5 was
  fixed on 20 December and 10 on 27 December. Finding 6 is extra protection.
- **Done, 18 December 2026, except quoting.** Report reads, token usage, compactions and stop reasons in JSONL as
  content-free counters. The live checks read them to confirm a tool was
  used, and Phase 9 compares runs with them without raw session logs.
  Add the counters the [oppi findings](#design-precedents) need: reads of a
  file just after it was patched, cut outputs, failed patches by cause
  (grammar, quoting or context mismatch), rejected argument names, and the
  size of the prompt plus tool declarations in tokens.
- Skel does not know this model. It gets the general prompt and a
  272,000-token window. `apply_patch` ran as a shell command until Skel
  began declaring it on 18 December 2026. Set the
  window and output limit DeepSeek documents for the pinned revision
  before any run, since a wrong window puts compaction in the wrong place.
  **Partly done, 18 December 2026.** DeepSeek documents 1,048,576 tokens,
  input and output together, and up to 393,216 output tokens for
  `deepseek-flash`, served then by DeepSeek-V4.1-Flash-1214. No API field
  reports that revision: `/models` lists aliases and responses name the
  alias. The live verifier now records the `/models` entry before any
  billable request and stops if the window changes. Skel still uses its
  272,000-token fallback, which is below the real window, so compaction
  comes early rather than late. It refuses a larger window for a model
  with no catalog entry, and that entry also carries instructions and
  output limits, so it belongs with the Skel prompt. (Since 23 December 2026
  the catalog has an entry, so a profile can raise the window.) Skel sends no output
  limit, so DeepSeek's default applies. The `/models` entry lists `low`,
  `high` and `max` as effort levels, without the `none` the guide accepts.
- Pick the two live-check tasks from public repositories: a one-step repair
  and a multi-step task. Each needs a verifier that fails before the fix.

#### Stage A. Prompt and tools

**Progress on 18 December 2026.** The parts that need no live model are
built and pass the local tests. The shell and `read` changes are behind
`skel_tools`, which is off by default. Skel always declares `apply_patch`
and returns the changed lines. The final JSONL record carries the counters, except failed
patches caused by quoting, which Skel cannot see without a Core signal.

On 18 December 2026 DeepSeek accepted the `skel_tools` declarations in a
live repair at `low` effort, which passed along with its cold resume. The
model used only `exec_command` and the declared `apply_patch`. It read
files with the shell twice and never called `read` or `wait_command`, and
no output was cut and no argument rejected. So the request check passed,
but the changed tools were not exercised. That needs the Skel prompt,
which still recommends `cat` and `sed`, and the multi-step task.

The same day the [Skel prompt](../skel/cli/src/prompt.md) landed behind
`skel_prompt`, off by default. It is about 430 tokens against about 5,190
for the fallback, names only the four tools and recommends `read`. Batch
runs get the line that no one will answer. With `skel_prompt` and
`skel_tools` on, DeepSeek repaired at `low` effort and resumed. The first
request fell from 5,770 to 2,641 tokens and the repair from 34,280 to
16,426. The model still read files with the shell twice and never called
`read`, so the recommendation alone did not change that on this task. The
prompt is recorded with each thread, so turning the setting off restores
the old prompt for new threads only.

On 19 December 2026 the [multi-step task](skel/deepseek-verification.md#run-the-multi-step-task)
passed at `high` effort with both settings on, on Linux. In a synthetic
package with three planted bugs, DeepSeek read files only with `read`,
waited on a 35-second suite with `wait_command`, received two cut outputs
and fixed all three bugs with one `apply_patch`. A cold resume added a
command option, kept the user's edits and recalled the ticket. A second
run that day added a stage that asks for a `read` call with an argument
it does not take and for a patch whose context is stale. Both errors
reached the model with the new wording and were counted, and the model
read correctly and made the patch's intended change. That completes the
step 4 evidence from the counters on Linux. The same run's repair read
files with the shell four times and with `read` once, so the prompt's
advice is followed only some of the time. Still open:

- the per-model rewrites in `model_info.rs`, which go once the prompt is
  the default;
- a sandboxed server on Linux cannot outlive Skel under
  `--background detached`, because bubblewrap ends the namespace with its
  parent. Dropping that would let sandboxed processes outlive their
  controller, so it stays.

On 18 December 2026 Core's integration suite passed in full on Linux: 3,246
passed and 561 ignored. Of those, 552 name the removed binary they need;
the other 9 were ignored before. Its library tests passed too, 3,284 with
9 ignored. Two fixes got the integration suite there. A command that exits within the 150 ms
startup grace has no exit watcher, and its `ExecCommandEnd` had waited
behind any pending approval prompt, which pauses tool results for the whole
session. Core now emits the end event at once and holds only the tool
result. One Guardian test's client gave up after 2 s under load, before the
review was sent; it now waits 10 s.

On 19 December 2026 the Stage A branch ran on macOS arm64 for the first
time. All 14 steps of `test_skel.py` passed, including the saved-output
fixture. Core's integration suite passed 3,236 and ignored 586 after two
test fixes, both gaps that Linux runs could not show. A Code Mode test was
ignored on Linux for another reason and so missed the Phase 6 change; it is
now ignored for the removed host, like its neighbors. The detached-writer
test compared session IDs from `ps -o sess=`, which prints 0 for every
process on macOS, and now reads them with `getsid`.

On 21 December 2026 both live DeepSeek checks passed on macOS arm64, on
`05e7f91640` plus the [PR #31](https://github.com/ngocdha/Skel/pull/31)
review fixes, with `skel_tools` and `skel_prompt` on at `high` effort.
The multi-step task passed its repair (52.3 s, 7 requests), its cold
resume and `--since` extension (49.9 s) and its deliberate errors (51.3 s).
All four tools were called, one output was cut, and the rejected argument
and the stale patch both returned to the model. No other patch failed and
no stream was rejected. The peak reported input was 32,781 tokens. The
suite's two probes, zero-temperature repair and cold resume also passed,
with a peak of 7,786 tokens. `test_skel.py` passed all 14 steps on the
same tree.

Also on 18 December 2026 the background server fixture passed. Core had sent
SIGKILL to an exited command's process group about 50 ms after its shell
exited. Under `skel_tools` Skel now keeps that group as a session for the
life of the Skel session. The model gets the exit code and a session ID,
polls the server with `wait_command` and ends it with `stop`. Ctrl-C,
eviction, exit, SIGTERM and SIGHUP end it too. For unattended runs that are
graded after Skel exits, `--background detached` leaves unsandboxed and
seatbelt groups running, with one process draining their output. The Skel
prompt tells the model to stop a background session it no longer needs.

Later that day three limits of that work were removed. Each needed the
launched process to outlive the command and report its exit early, on a pipe
the command does not inherit.

- Under the Linux sandbox, the helper that is the namespace's PID 1 writes
  the command's exit code to `--command-status-fd` and then reaps until the
  namespace is empty. The host reports the exit at once and keeps the
  launcher's group as the session. Restricted network still denies `bind`
  in seccomp, by design.
- A terminal hangs up its foreground group when the session leader exits,
  which killed `server &` under `tty`. A small leader, started from Skel's
  own executable, now leads the session, runs the command as a child and
  stays until the processes it left have ended.
- Under `--background detached`, a turn that fails or that Core aborts no
  longer cleans up background sessions before the shutdown hands them over.
  Ctrl-C still does, because nothing checks the servers of a run aborted by
  hand. A harness timeout sends SIGTERM, which leaves them.
- A stop reaches a sandboxed server as SIGTERM. A signal to bubblewrap's
  outer process would end the namespace at once, so the status pipe is a
  socket pair there, and one byte back asks PID 1 to send SIGTERM to its
  namespace before the host's kill. The terminal leader ignores SIGTERM for
  the same reason: its death would hang up a server that is cleaning up.

1. **Use one Skel prompt.** Replace the bundled per-model prompts and the
   [fallback prompt](../codex-rs/models-manager/prompt.md) with a single short
   prompt for every model. Preserve project instructions, permissions, user
   edits, task constraints and the obligation to verify work and report
   results. Describe only tools that the model can actually call.
   - Override the prompt for each resolved model. Hosted routes can refresh the
     catalog, so deleting the bundled text alone would let old prompts return.
     Keep an explicit user prompt override working.
   - Trace which other catalog messages reach Skel's requests, such as approval,
     permission and compaction text. Replace only what Skel uses.
   - Check it through DeepSeek Flash, the only model this phase is tested
     on. Keep the bundled prompts selectable through the prompt setting
     until Phase 9 has measured the new one. Since the Phase 7 catalog trim
     only the general prompt is left to select.
   - Then remove the rewrites of `functions.exec` and `apply_patch` guidance in
     [model_info.rs](../codex-rs/models-manager/src/model_info.rs).
   - Name exactly the four tools below and no others. Add one line telling
     the model to prefer the task's own facts, such as dates, versions and
     paths, over its assumptions. On unattended runs only, add that no one
     will answer questions, so the model should finish, verify and summarize.
   - Record the size of the prompt plus tool declarations in the counters.
     oppi's comes to about 820 tokens. Treat that as a reference, not a gate.
     **Measured, 19 December 2026.** With both settings on, a DeepSeek
     request carries 3,508 characters of tool declarations, the 2,098-character
     prompt, a 341-character permissions note and a 679-character environment
     block, about 6,600 characters or 1,650 tokens. The declarations were
     already lean. Dropping `max_output_tokens` and shortening two
     descriptions took them to 3,265 characters, about 60 tokens fewer.
2. **Redesign the four tools.** Skel ships `exec_command`, `wait_command`,
   [`read`](../skel/cli/src/read.rs) and `apply_patch`, as decided on
   18 December 2026. Keep search, builds and tests in the shell. Every route
   already exposes this set, so the work is in how the tools behave. Several
   changes below come from [oppi](#design-precedents), whose numbers are from
   other harnesses and models. They are adopted here and measured on
   DeepSeek Flash in Phase 9.
   - **Long shell output.** Save the full text to a file when a result is cut,
     and return its path. Decide who can read the file and when it is deleted.
     Move this into Phase 4 if cut output makes live runs fail.
     **Done, 19 December 2026, behind `skel_tools`.** The collapsed output
     goes to `skel-output/<thread>/<call>-<id>.txt` under `CODEX_HOME`,
     owner-only, at most 64 MiB a thread, and the folder is cleared on
     startup and removed when the session ends. The marker names the file
     only when the environment is local and the sandbox lets the model read
     it, and tells the model to `read` from the first omitted line or search
     with `rg -n` (or search/slice from the shell when lines exceed `read`'s
     page limit), as oppi's marker does. What collection already dropped past
     its 1 MiB buffer stays lost, and the file keeps that omission notice.
     **Since 27 December 2026** the marker gives the range, `offset=A limit=N`.
     Without the limit a page ran on into the tail that the model already
     had: in one measured run 459 of the 900 lines it returned.
   - **Output budget.** Unknown models, DeepSeek included, got 20,000
     bytes of shell output, decided on 19 December 2026. Stock Codex gave
     them 10,000 bytes while catalog models get 10,000 tokens, about 40,000
     bytes. `tool_output_token_limit` still overrides it per profile. Under
     `skel_tools`, `exec_command` no longer declares `max_output_tokens`.
     **Changed, 27 December 2026.** No run had chosen 20,000 bytes, and it
     was set while windows were held to 272,000 and 65,536 tokens. Once they
     were lifted, a 1,500-line file cost a million-token model 4 reads and 5
     requests, and the same page was 61% of an 8,192-token window. The budget
     now follows a window that is known: an eighth of it at four bytes a
     token, from 4,096 to 100,000 bytes. `read` gives all of it as a page,
     so that file takes 1 read and 2 requests. A shell result stays at
     10,000 tokens, since its whole output is saved. A model whose window
     is a guess keeps 20,000 bytes, and an entry that states a budget
     keeps it. The ceiling is a judgment, not a measurement of models:
     about what Claude Code gives one read. Of the 4,110 Rust, Python and
     Markdown files here, 2% still need a second read at 100,000 bytes, 6%
     at 51,200 and 21% at 20,000. A limit that a profile sets now also
     holds above 10,000 tokens, where it was silently capped before.
     - Keep one third from the head and two thirds from the tail. On the
       leaderboard the last error sat in the tail of 66% of long
       outputs and the first error in the head of 33%.
     - Cut on line boundaries. Have the marker give the omitted line range
       and the saved path.
   - **Progress bars.** Keep only the text after the last carriage return on
     each line, before the output limit applies.
   - **Argument errors.** When an argument is missing or unknown, name every
     parameter the tool takes. Do not accept aliases such as `file_path` for
     `path`. Add one only if the rejected-name counter shows it recurring.
   - **`read`.** Open images on models and routes that accept them, and name
     the image file in the result. Match the
     shell's output limit (since 27 December 2026 the model's whole limit,
     which a shell result stays under), drop the 200-line cap and return
     plain text with a continuation note. Tell the model to use it, and replace prompt advice
     that favors `cat` and `sed`. Count its use in live runs.
     **Line numbers, 19 December 2026.** Pi and oppi return plain text; Skel
     keeps numbers, since tracebacks, `rg -n` and patch results all point by
     line. Under `skel_tools` a row is the number, a tab and the line, so the
     model cannot mistake the separator for indentation, and patch results
     use the same form. The `patches_with_line_numbers` counter catches a
     number copied into a patch, which applies cleanly when it lands on an
     added line and so never shows as a failed patch. Compare with plain
     text in Phase 9 only if that counter is not zero. A line too long for a
     page now gets a `sed -n 'Np' FILE | head -c N` command, as Pi's does.
   - **`write_stdin`.** Rename it `wait_command`, since most commands have
     closed input. Give it a session ID and optional wait, input and stop
     fields. Keep resume working for threads that recorded the old name.
     Add a fixture that starts a server in the background with no redirect,
     and check that it survives the call returning and the turn ending.
   - **`exec_command`.** Remove `shell` and `login` from the schema.
   - **Repeated commands.** Stop a model that keeps running the same command
     and getting the same result. On 15 December, Qwen3.5-4B on Kapitsa fixed
     the bug, passed the test, then reran that test dozens of times in 7 of 48
     Chat trials. Only compaction ended the loop.
     - The passing test prints nothing. First check whether a result that says
       the command succeeded with no output is enough to prevent the loop.
     - Then add a guard for consecutive identical commands with identical
       results and no other tool call between them. Warn the model in the tool
       result, then end the turn with a clear reason if it continues. Keep the
       thread resumable. Choose both limits from recorded runs.
     - Do not count polling with `wait_command`, a command whose result
       changed or a rerun after an edit. Test each case on both wires.
     - Built on 27 December 2026 with the limits of
       [Plank](https://github.com/aovestdipaperino/plank/blob/main/docs/LOOP-FINDINGS.md),
       which come from recorded runs of other models: a warning on the third
       time, a refusal from the sixth and the end of the turn after three
       refused steps. It also counts short rounds, refused calls, waits that
       failed before they waited and an identical patch that keeps applying. A
       wait that did wait starts the count again. It covers `--ephemeral`
       sessions, and `skel_repeat_guard = false` turns it off. The
       [Chat fixture](../scripts/verify_skel_chat.py) has a model that repeats a
       wrong call. Wrong calls that differ each time end the turn at the eighth
       step in a row in which none ran. That needs the group check, so not under
       `--ephemeral`. Still open: runs of Skel's own models.
   - **`apply_patch`.** This is Skel's one editor. Leave the patch grammar,
     the parser and the way a patch is applied unchanged. How a file reaches
     the disk is Skel's own: on Linux each file is
     [replaced as a whole and synced](skel/sessions.md#after-an-interrupted-command).
     - Declare it as a tool on the release routes, as decided on
       18 December 2026. DeepSeek has no patch declaration today and runs
       `apply_patch` as a shell command, which adds heredoc quoting to what
       the model must get right. **The probe passed on 18 December 2026.**
       DeepSeek accepted the freeform declaration, then behind a
       `skel_patch` setting, and
       DeepSeek Flash at `low` effort patched through it once, passed the
       test and returned the ticket after a cold resume, with no shell
       patch. The [function form](#request-and-history-mapping) is not
       needed for this route. The probe did not record the dated model
       revision, which the verifier does not read yet. The same day,
       [Unsloth Studio](skel/studio.md#use-unsloth-studio) on Linux also
       accepted the declaration, with Qwen4-35B-A3B loaded and not the pinned
       Qwen3.5-4B. In three paired repairs it patched through the declared
       tool every time with `skel_patch` on, and with the setting off it
       patched through the shell twice and once without `apply_patch`. All
       six passed. The declaration added about 500 tokens to the first
       request, 5,482 against about 4,980. Qwen3.5-4B through Studio is still
       untested. Skel has declared the tool unconditionally since then, for
       every model whose catalog entry has no patch declaration. This
       changes the tool policy, so a thread started on DeepSeek or Studio
       before the change does not resume after it. The shell form is no
       longer described in the prompt. Keep
       its interception, so a model that still types the command and a
       thread that recorded one both go through patch verification.
     - Return the changed lines with their new line numbers, capped at a few
       thousand characters. Today the result is a bare list of files. On the
       leaderboard, harnesses that answered an edit with a bare success saw
       re-reads after 15–27% of edits, against 9–12% for those that returned
       a diff. Add this in Skel's handler, from the diff it already computes
       for approvals, and leave the `apply-patch` crate alone.
     - Rewrite the failure messages only if the failed-patch counter shows
       the model does not recover from them.
     - The exact `edit(path, old, new)` arm approved on 16 December is no
       longer part of this stage. It remains an
       [optional experiment](#optional-experiments-after-profiling), run only
       if patches keep failing once the tool is declared.

   The shell and patch handlers live in Core, so these are allowed
   [Core edits](#keep-core-whole). Apply each one to Skel only, behind the
   tool setting or the host flag that declares `apply_patch`, so Core's own
   tests keep passing. Check the
   serialized catalog, pagination and replay on both wires.
3. **Integrate before Stage B.** Land the prompt and each tool change
   separately for review and rollback, then exercise them together.
   Estimate implementation, cross-platform testing and rollback effort
   after Phase 4. Record any schedule impact.
4. **Check the combined profile through DeepSeek.** Run the fixtures on both
   wires, then the [live checks](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context)
   on the DeepSeek route. Confirm from the counters that each of the four
   tools was called and that a cut output, a failed patch and a rejected
   argument each returned the new result. Run no comparison against the
   Phase 4 build here.
5. **Make it the default.** Repeat Phase 4 checks on macOS and Linux for the
   release routes and fix regressions before Stage B. Then turn the combined
   profile on by default. If a change cannot be made to work through
   DeepSeek, revert its commit and record why.
   - On 21 December 2026 both settings became the default for
     `hosted_responses` only, after the macOS live checks of that day and
     the earlier Linux multi-step task. Every other route kept them off
     until 25 December, since only DeepSeek had run them live. A profile that names either
     setting keeps its value, and both stay in the route fingerprint, so
     older `hosted_responses` threads need `--confirm-legacy-route` or both
     set to `false`. The Phase 4 fixtures name both settings `false`
     where they test the old behavior.

**Stage A check.** The prompt and tool changes are implemented together,
protocol and safety checks pass, the live checks pass on DeepSeek Flash,
and turning the two Stage A settings off restores the Phase 4 behavior,
apart from the declared `apply_patch`. Freeze the
combined build as the base for Stage B. Retain the original Phase 4 build
as the control for [Phase 9](#phase-9-benchmark-and-release).

#### Stage B. Model-managed context

The model chooses when to replace older working context and what the
replacement says. That was the aim. Since 22 December 2026 the meter cues
the call at 85%, as step 6 records, so the model writes the summary and
the meter picks the moment. The runtime keeps the record, validates each replacement
and rebuilds the same view after a restart. Automatic compaction stays as
the fallback at its usual trigger. The meter is stated against that
trigger, so the model always sees how far away the fallback is.

**The design was settled on 21 December 2026**, after reading the source of
Codex, FreeHand, Pi, oppi and goose and the published work on compaction.
A critique pass the same day, for cost, performance and leanness, added a
minimum gain to every replacement and removed seven pieces. It is Skel's
own design, adopted without a comparison against runtime-only compaction.
FreeHand has no checkpoint tool. Its model edits `transcript.json` with the
shell and the provider is the only validator. Skel takes FreeHand's meter
and keeps the record out of the model's reach, as the
[design critique](skel/design-critique.md#give-the-model-one-meaningful-context-decision)
argued. Pi, oppi and goose have no model-callable compaction and show the
model no meter.

**Five decisions.**

| Choice | Decision | Reason |
| --- | --- | --- |
| Where the tool lives | A Core handler behind the setting. The handler builds and checks the candidate, and the turn loop installs it after the step's results are written, as the dormant [`new_context`](../codex-rs/core/src/session/turn.rs#L884) defers its reset to the loop. Upstream Codex scoped that request to the run and window that made it on 18 December 2026 ([#69151](https://github.com/openai/codex/pull/69151)). Skel's 20 December backport deferred that change, so Skel's copy is unscoped. The checkpoint scopes its own candidate, as step 3 says. | Skel's extension tools get no session access, and the journal refuses a replacement inside a tool group. Codex's `new_context`, OpenHands, Letta and [FreeHand PR 660](https://github.com/microsoft/FreeHand/pull/660) all rewrite history in the loop, once every call of the step has its result. Legacy Cline moved its kept range inside the handler and needed [fix-ups for its own call](https://github.com/cline/cline/blob/864419d8b0c2467ec37ccb8837ddd08f96ea31f9/apps/vscode/src/core/task/tools/handlers/CondenseHandler.ts#L28-L74). It removed these tools in June 2026. |
| Where the summary sits | In the arguments of the retained `checkpoint` call, and nowhere else. | The journal digest of the call matches unchanged, the text appears once and it is never a user-role message. Other agents put it in a user message, and reports against Crush, Hermes and Claude Code show such summaries re-executed as instructions. Only Cline's legacy `condense` kept its summary in call arguments, and Cline removed it in June 2026, so this placement is barely tested elsewhere. |
| Where the meter goes | The last line of each step's last tool result. | It is valid on every wire and append-only for the prompt cache. A separate system message raises an error on the Qwen3.5 chat template ([llama.cpp #20733](https://github.com/ggml-org/llama.cpp/issues/20733)), and a user message after tool results fails on Mistral templates. |
| Scope of the fallback fixes | Unconditional on Skel's stateless routes, with no flag and no profile setting. Core already branches on stateless routes where the fallback runs. | They change only cases that fail or loop today. Phase 9 compares the setting on and off, and both arms must share the same fallback. |
| Telling the model when | The tool description says to consider a checkpoint only once the reading passes about 80%, and from 85% on the meter line asks for one. The description said 85% and there was no cue until 22 December 2026, when the live check showed the model mostly ignoring the number. | Without a timing instruction, DeepSeek V4 Pro first compacted at about 40% of its budget and scored about 8 points below harness compaction ([Devoto et al.](https://arxiv.org/abs/2611.34147), small benchmarks, Pro and not Flash). The [prices](https://api-docs.deepseek.com/quick_start/pricing) point the same way, as the cost table below shows. |

**What it costs on `deepseek-flash`.** These are the off-peak prices of
21 December 2026: $0.003 per million cached input tokens, $0.15 uncached and
$0.60 for output. The table has the trigger at 244,800 tokens, 90% of the
272,000 window that Skel assumed until 27 December 2026 and still the trigger
when a profile sets `model_auto_compact_token_limit = 244800`. Since then the
trigger is 943,718 and the cue comes at about 802,000, where an ordinary
cached step costs about $0.0024, a checkpoint down to 10,000 tokens about
$0.0063, paid back in about 3 steps, and a summary request that misses the
cache about $0.14. A
checkpoint is taken to produce about 4,000 output tokens, summary and
reasoning together, and a 10,000-token view.

| Item | Cost |
| --- | --- |
| The meter and the extra tool declaration | About $0.0005 per 100 steps |
| An ordinary step at 208,000 cached tokens | About $0.0006 |
| A checkpoint at 85%, 208,000 tokens down to 10,000 | About $0.0045, paid back in about 8 steps |
| A checkpoint from 100,000 tokens, or from 40,000 | Paid back in about 15 steps, or about 44 |
| The fallback's summary request, if it misses the cache | About $0.037 |
| A masking pass that leaves 120,000 tokens | About $0.018 |

A session long enough to reach 85% costs roughly $0.11 in all, so Stage B
moves less than a cent of spend. Reaching 208,000 tokens takes roughly 70
to 140 steps at typical result sizes.

**The start point is built in.** The code that builds a replacement takes
the point where the replaced range starts. Stage B's tool always passes the
start of the history, so the model sees one operation with one argument.
A later `from_step` argument would let the model replace only the steps
since a point it names and leave everything earlier cached.
[FreeHand PR 660](https://github.com/microsoft/FreeHand/pull/660), open
and not merged, does the same with a count of leading entries to keep,
`{"checkpoint": N, "summary": ...}`. The name `from_step` is Skel's.
Expose it only after the live check shows DeepSeek Flash calls `checkpoint`
at all. The meter gains a step number in the same change. The check showed
on 22 December 2026 that it calls when cued and mostly not otherwise.

**`from_step` was built on 24 December 2026,** behind its own setting,
`skel_from_step`, which is off on every route. With it off Skel sends what
it sent before, so the Stage B live checks still stand. The
[guide](skel/context.md#replace-from-a-named-step) describes it.

- **A step has a number, stored with its records.** The turn loop gives
  each journaled step one past the highest number in the history and writes
  it on every call and result of the step, beside the journal entry and
  outside its digest. A view that drops steps leaves the other numbers
  alone. The number is never a step's place in the history, which changes
  with every view. Every view keeps the latest step, so the highest number
  is always present and none is given twice.
- **The meter shows it.** The line ends `, step 31`, ahead of the cue. An
  accepted result's reading carries the number of the call's own step.
- **The call names it.** `checkpoint(summary, from_step)` replaces from the
  named step on, starting at the text or reasoning sent with that step.
  The builder of step 2 already took a start point. Two things were added
  to it. Past a later start it keeps the context Skel recorded there, such
  as a settings change, since nothing renders the instructions again. And
  the handler leaves the comparison baseline and the reference context as
  they are, where a full replacement renders both anew.
- **The low-water mark still applies.** A view that keeps so many earlier
  steps that it is over half of the trigger is rejected, and the result
  says to name an earlier step. So near the trigger the model can keep at
  most about half of the trigger as a prefix.
- **Three rejections** were added: no step has the number, the step is one
  of the last two, and the view is over the mark with the earlier steps
  kept. The same sentence starts every accepted result, so a resumed
  thread still tells an accepted call from a rejected one.
- **Tests.** Unit tests in the journal and the builder, four session tests
  in [`session/checkpoint_tests.rs`](../codex-rs/core/src/session/checkpoint_tests.rs),
  a config test and the `checkpoint-from-step` fixture, which compares the
  request before the call with the one after it item for item up to the
  named step and then resumes cold. The model check below was extended.
- **Not shown.** No live run. Whether DeepSeek Flash names a step at all,
  and names a useful one, is unknown, and its cached input is cheap enough
  that the saving is small. It stays off until a live check passes, and
  turning it on changes what Skel sends, so Phase 8 would then repeat the
  Stage B live checks.

**One setting.** `skel_checkpoint` is a ninth optional feature, and
`skel_from_step`, which needs it, a tenth. It was off by
default until 23 December 2026, then on for `hosted_responses` only, and since
25 December it is on for every route. It turns on the tool and the meter together, joins the route
fingerprint as every optional feature does, and adds `checkpoint` to the
[tool list](../skel/cli/src/tools.rs) only when on. Until
25 December Skel refused it on Chat routes. Core
refuses the tool where automatic compaction is disabled.

**One low-water mark.** Every replacement aims to bring the request under
half of the trigger, whether it comes from a checkpoint, a fallback summary
or masking. A result that lands just under the trigger would fire the
fallback again within a few steps, and each pass bills most of the history
uncached.

1. **Make the fallback always shrink.** This is the first commit and has no
   setting. Today the local fallback sends one summary request, never
   checks that the result is smaller, keeps the latest tool group whole
   however large, and ends the turn after one overflow retry. Replace that
   with steps taken in order, in one pass per model step.
   1. Summarize, as now.
   2. If the summary fails or is invalid, mask older tool results instead,
      oldest first, until the request is under the mark. A masked result
      keeps its call and its journal tags and its text becomes a one-line
      note. No summary request is retried. Masking old tool output matched
      summarizing on solve rate and was cheaper in four of five setups in
      [one study](https://arxiv.org/abs/2508.21433).
   3. If the view from step 1 or 2 is still over the mark, cut the results
      of its newest group, head and tail, as Stage A cuts shell output.
   4. If it is still over 90% of the trigger, end the turn with a
      context-full error.
   - Install each result through `replace_compacted_history`, so the
     resume rules are checked and a restart rebuilds the same view.
   - A pass that cannot reach the mark still counts when it ends under
     90% of the trigger. Large pinned content then cannot stop a session
     that is making progress, and every pass frees at least a tenth of the
     trigger. A step that overflows again after a pass ends the turn.
   - The summary request sends no tool declarations, so its prefix may
     differ from every other request and miss the provider's cache. The
     live check in step 6 settles this. If the request misses, send the
     step's declarations with it. A tool call in the reply is already
     rejected, and the pass then moves to masking.
     Settled on 21 December 2026 by the existing compaction trial: without
     the declarations 21–80% of the summary request's input was cached,
     against 93–97% for ordinary steps, and with them 96–98%. A summary
     started by the trigger now declares them. One recovering from an
     overflow leaves them out, since the request that just overflowed
     carried them and the catalog is what gives the summary room.
   - Update the [guide](skel/context.md#when-the-context-fills) and
     the Phase 4 recovery cases that assert the old stop.
   - Implemented on 21 December 2026 in
     [`compact_shrink.rs`](../codex-rs/core/src/compact_shrink.rs), with the
     three fallback fixtures below. Two rules were added to the cut. It
     shrinks the largest results first, and it leaves the newest group at
     least an eighth of the trigger unless that would leave the view over
     90% of it. Without the floor, on a 16,384-token window the
     instructions alone kept the masked view over the mark and the cut
     erased the diff and failing test it was meant to keep. The eighth is
     unmeasured. The live check in step 6 should record whether a cut ran.
2. **Build the replacement with a start point.** Add the builder and its
   unit tests with no change in behavior.
   - With the start of the history as the start point, which is all Stage B
     uses, reuse the inherited builder. It renders the instructions again
     from the current state, `AGENTS.md` included, and keeps the original
     task and the newest user messages within its 20,000-token budget.
   - Add two things to what it keeps: the last complete tool group before
     the `checkpoint` call, so the call cannot displace the patch or
     failing test it summarizes, and the `checkpoint` call with its result.
     Add no separate summary item.
   - With a later start point, items before it stay as recorded. Stage B
     covers this with unit tests only.
   - Add a journal helper that finds the group before the latest one. The
     [resume rules](../codex-rs/history/src/tool_journal.rs#L269) already
     accept several retained groups.
   - Implemented on 21 December 2026 as `build_checkpoint_history` in
     [`compact.rs`](../codex-rs/core/src/compact.rs) and
     `group_before_latest` in the
     [journal](../codex-rs/history/src/tool_journal.rs). It shares its
     selection with compaction, whose output is unchanged. Three choices
     were made. User messages before a later start point cost none of the
     20,000-token budget. A start point past the end, or one inside a
     journaled step, is refused rather than left to the install check. A
     summary from an earlier fallback is older context, so a checkpoint
     replaces it like any other. Step 3 renders the instructions again
     only when the start is 0.
3. **Add the `checkpoint(summary)` tool.** The description reads close to
   this, in about 70 words:

   > Replace the conversation before this call with your summary. Call it
   > alone. Consider it only once the context reading passes about 80%.
   > Skel compacts on its own at the limit, so the reading is never a
   > reason to stop. The user's messages and project instructions stay.
   > Include: the user's intent and rules; files touched, with key lines;
   > errors and fixes, verbatim; what is done and what is unresolved;
   > running commands; the next step.

   The outline names the user's rules and separates done from unresolved
   because summaries drop process rules about six times as often as
   feature requirements ([one study](https://arxiv.org/abs/2610.31778))
   and present open items as settled ([CompAct-Bench](https://arxiv.org/abs/2611.25673)).
   - **Standalone.** A response that holds `checkpoint` and any other call
     is refused as a group in [`group_refusals`](../codex-rs/core/src/session/turn.rs#L3633).
     Nothing in it runs and each call's result says why. A response cut
     off at the output limit already runs nothing.
   - **Build once, in the handler.** The journal writes every call of a
     step before any handler runs
     ([`run_journaled_group`](../codex-rs/core/src/session/turn.rs#L3469)),
     and every persistent Skel thread is journaled. An `--ephemeral` one
     keeps no journal, and its call is rejected. So the `checkpoint` call is in
     history when its handler runs, and its result is not. The handler
     builds the candidate with the step 2 builder from that history plus
     the exact result it is about to return. It must tag that result
     itself, with `into_outcome` on the call's own journal entry, because
     [the loop tags it](../codex-rs/core/src/session/turn.rs#L3546) only after
     the handler returns. The builder refuses an untagged result as an
     unfinished step, so without the tag every checkpoint would fail. The
     handler renders the instructions again and measures the view with the
     meter's own count. It rejects the candidate with a reason when the
     summary is empty, nothing older exists to replace, the candidate is
     not under the low-water mark, or it fails the resume check. With the
     tag that check can run here, before the model is told "accepted".
     A rejection leaves the view unchanged. When the cause is one the
     model cannot fix, such as retained messages that alone pass the mark,
     the result says not to try again.
   - **Answer with the measured view.** An accepted call's result is one
     line that says what happened, what to do next and the new reading:
     `checkpoint accepted: your summary in this call replaces the earlier
     conversation; continue from its next step. context: 9,800 of 244,800
     tokens (4%)`. The number is the meter's count of the final candidate,
     this line included: render and measure until the number stops moving. The
     result gets no second meter line. The continuation clause follows
     FreeHand PR 660, where GPT-6.3 Astra reread the log after a
     checkpoint and ran out of turns until a confirmation note was added.
   - **Install the stored candidate, not a rebuild.** The handler keeps
     the candidate in turn state with its call ID and the history length
     it was built from. After the result is written, the turn loop
     installs that same object, but only if history grew by exactly that
     result, with the same text byte for byte. Otherwise it drops the
     candidate, and the thread goes on with its full history, as after a
     crash. The check is needed because the journal's step digest covers
     the calls and not the text of their results. The install runs before
     the next request, ahead of the fallback and before pending user input
     is recorded. It goes through `replace_compacted_history`, which runs
     the resume check and stores the view by value, so a cold resume
     replays exactly what was validated. If that check fails, the turn
     fails and the earlier history stays, as it does for compaction today.
     Every precedent found keeps the measured view and the installed one
     identical this way, by installing or saving the object it measured.
     - *Compare under the state lock.* `replace_compacted_history` waits on
       other locks before it replaces anything, and an item recorded in that
       gap would be dropped without a trace. Make the comparison part of a
       new installation kind, checked where
       [`AudioBudget`](../codex-rs/core/src/session/mod.rs#L543) checks its
       snapshot.
     - *Install the recorded result.* Recording stamps the result with a
       sequence and an ID that the handler's copy lacks. Once the text
       matches, put the recorded item in the view, or the install stamps
       the copy again as a new item. The fixture that compares the result's
       reading with the next request's covers any difference this makes.
   - **A crash or an interrupt before the install loses only the
     checkpoint.** An interrupted turn ends without installing, and its
     candidate goes with the turn state. The thread continues or resumes
     with its full history, and the next reading shows the real size.
     Nothing installs it on resume. For one step the model then sees
     "accepted" above the old history. If the live check shows the model
     acting on that line, install the checkpoint on resume from its
     durable call and result instead, as OpenHands treated a request that
     had no condensation after it.
   - **Keep the call and its result last.** The resume rules require the
     latest step in the new view, and the summary is the call's argument.
     PR 660 drops its checkpointing call because that call is a shell
     command that only makes sense with the old history. Skel's call is
     the summary itself, so that reason does not apply. No shipped tool
     keeps both, so the live check confirms the model continues from it.
   - **Keep the request's tool declarations identical** on the checkpoint
     step and after it. The step is an ordinary model step, so nothing
     changes them.
   - Implemented on 22 December 2026 in
     [`checkpoint.rs`](../codex-rs/core/src/checkpoint.rs), with the handler in
     [`tools/handlers/checkpoint.rs`](../codex-rs/core/src/tools/handlers/checkpoint.rs)
     and a `Checkpoint` kind of
     [`CompactedHistoryInstallation`](../codex-rs/core/src/session/mod.rs).
     Choices made along the way:
     - The install compares three things under the state lock: the
       history's rewrite generation, its length, and the last item against
       the handler's tagged result, by call ID, text and journal entry. The
       generation is an addition to the plan. It refuses a view after any
       other replacement, whatever the length.
     - "Nothing older to replace" counts what a checkpoint can drop: model
       output, tool calls and results, and earlier summaries. If the view
       keeps as many as the history holds, the call is rejected. User
       messages and rendered context do not count, since they are kept or
       rendered again.
     - A view over the mark is a rejection the model cannot fix when
       everything outside its two kept steps is over the mark alone. Only
       then does the result say not to call again.
     - The candidate lives on the turn. The loop also clears it before each
       model request, so a step that fails after its handler accepted cannot
       leave a view for a later step.
     - The window number advances at the install, under the same lock, as
       the audio installation does. The instructions are rendered in the
       handler with the current window IDs, which only a token-budget
       thread shows the model. `checkpoint` is not offered on such a
       thread.
     - The tool is also refused on a thread that keeps no journal, such as
       an `--ephemeral` one, since the resume check has nothing to check.
     - A review on 22 December 2026 changed four things. A rejected
       `checkpoint` call, or a group refused as a whole, is passed over
       when choosing the step before the call, so a second attempt keeps
       the work and not the first attempt. "Nothing older" now looks only
       before the kept steps and the text sent with them, so a call cannot
       be accepted for dropping its own preamble or an earlier rejection.
       A failure inside the handler is a rejection and not a fatal error,
       which would have left the step without a result and blocked the
       thread. The standalone rule applies only with the setting on.
     - The refusal of a group that holds `checkpoint` and another call
       matches the call by name in the default namespace. The router files
       every plain call under `functions`, and an exact comparison with the
       plain name never matched. The fixture found this. The journal had
       already refused the half-finished step, so the call was rejected and
       nothing was installed, but the sibling had run.
4. **Add the meter.** It is part of the setting.
   - The line reads `context: 41,200 of 244,800 tokens (17%)`. It states
     tokens in use and never tokens remaining. goose removed a per-turn
     countdown after an agent read it as an order to stop
     ([#12897](https://github.com/aaif-goose/goose/issues/12897)).
   - From 85% on the line ends with `Past 85%: call checkpoint.` This
     cue was added on 22 December 2026, after the live check showed the
     model mostly ignoring the number in the description. It names the
     tool and never says to stop. It is left off the result of a
     `checkpoint` call, which already says what became of it, and off a
     thread that cannot take one.
   - The first number is Skel's existing count: the provider's last
     reported usage plus an estimate of what was added since.
   - The second number is the fallback's trigger, which does not move: 90%
     of the window, or the profile's own `model_auto_compact_token_limit`.
     Both Phase 9 arms then share one fallback point.
   - When the last result is not plain text, add the line as a trailing
     text part. Cover threads with and without a journal.
   - Implemented on 22 December 2026 with step 3. The reading includes the
     result it sits on and its own line: render, measure, render again
     until the number stops moving, which it does because it only grows.
     On a thread without a journal the loop counts the step's results as
     they are recorded and adds the line to the last. Three limits. A
     result that history cuts when it records it reads high for one step.
     A trailing text part can be dropped if that cut exhausts the result's
     budget first. A limit scoped to the tokens after the prefix has no
     meter, since the reading counts the whole request.
   - The meter exposed a fault in the count itself, fixed on 22 December
     2026. A journaled thread records a response's items after the
     response's usage is applied, so the step's own text and calls were
     estimated again on top of output tokens that already held them. The
     excess lasted one step and was the size of that step's output: 50
     tokens on a fixture step whose right reading was 135, and the size of
     the patch or the summary on a step that sends a large one. The
     fallback's trigger read the same count, so it could fire a step early.
     The loop now moves the usage boundary past those items once they are
     recorded. The fixtures check each reading exactly: the response's
     usage plus the estimate of the step's results.
5. **Count what happened.** `checkpoint` appears in the per-tool call
   counts the final JSONL record already has. Add one count of installed
   checkpoints and the fallback step that ran. `compactions` keeps counting
   the fallback only. Cached input tokens are already reported.
   - Implemented on 22 December 2026 as `checkpoints_installed` and a
     `fallback` object with `summary`, `masked` and `cut`. The counters
     read only events, and no event said which step ran, so the protocol's
     `ContextCompactionItem` gained an optional `kind` and a `cut` flag,
     set on the completed item. Both are left out when unset, and no
     generated schema names the type. A pass that ends the turn installs
     nothing and shows as the existing stop reason.
6. **Check it through DeepSeek.**
   - Run one task at `high` effort with the window set small, but large
     enough that 15% of it holds several tool results, so the model has
     room to act between 85% and the trigger. Put a fact the runtime does
     not pin in early output. Confirm that the model calls `checkpoint`
     before the fallback runs, that the task completes with the early fact
     intact, and that a cold resume rebuilds the same view. Record the
     reading at which it called.
   - Run one short repair as well, to confirm the meter and the extra
     declaration do not break a task that never fills the window.
   - In both runs, check that the model does not end its turn early
     because of the reading.
   - In the existing compaction trial, read the provider's cached-token
     count for the summary request alone. The counters sum a whole turn,
     so the verifier must take it from that request's usage.
   - The runner was written on 22 December 2026 as
     [`qualify_skel_deepseek_checkpoint.py`](../scripts/qualify_skel_deepseek_checkpoint.py).
     The task is a synthetic survey of
     forty reports read in order, with a trigger of 24,000 tokens, a ticket
     shown once at the start and a rule against notes in files. The prompt
     never mentions `checkpoint`. A cold resume then asks for the ticket,
     and the short repair runs last with the setting on. Offline, three
     scripted models rehearse it against the stand-in: one that checkpoints
     passes, and the runner names the other two outcomes, a fallback that
     ran first and a turn that ended early at 85%. A fourth pass, added
     with the reasoning fix, runs with the setting off, and the rehearsal
     checks that a resumed view keeps the reasoning of the steps it keeps. The first rehearsal hung
     on a parsing mistake in the runner, which a paid run would have hit
     too.
   - **It ran five times on DeepSeek Flash, on Linux, on 22 December
     2026. Four passed.** The
     [results](skel/deepseek-verification.md#check-the-checkpoint-and-the-meter)
     have the numbers. Against the questions above:
     - The model called `checkpoint` before the fallback ran in four runs
       of five. In three of the four it called at a reading of 95% or 98%,
       one report short of the fallback. One run called at 86% and again
       at 83%. In the fifth it read 94%, 98% and 102% without calling, and
       the fallback ran. So the model has the room this step asks for and
       mostly waits until it is gone.
     - The early fact was intact every time. All five summaries held the
       ticket and the first key, the model wrote no notes to files, and
       every survey was accepted, the fallback's included.
     - A cold resume returned the ticket in all four and sent about what
       the last request sent. Only its first 2,816 tokens were cached.
       Skel's traces show the resumed request repeats the last one item
       for item, so Skel does rebuild the same view, and the provider
       decides the miss. A thread with no checkpoint resumes with the
       cache. This does not bear on the open question below about what a
       cold resume renders: the request is the same.
     - The model did not end a turn early in any run.
     - The short repair passed with the meter on every step and no
       `checkpoint` call.
     - The summary request's cached tokens were settled on 21 December by
       the compaction trial, as step 1 records.
   - **What this means for the default.** The rule below keeps the
     feature opt-in if DeepSeek Flash never calls `checkpoint`. It calls,
     but one run in five it did not, and three in five it left no margin.
     Without a cue it stays opt-in. The runs below add one. Whether it
     would call on a window of the real size, where 15% is about 37,000
     tokens, was not shown by these five. The five surveys cost about 6
     cents at the prices above.
   - **A lower number in the description did not help.** Five more
     surveys ran the same day with "about 70%" in place of "about 85%".
     One called, at 69% and 68%. The other four never called and the
     fallback ran. Across the ten runs the model either called within two
     points of the number it was given, in two runs, or ignored the number,
     in eight: three called on the last step before the fallback and five
     never did. The description sits at the start of the request and the
     meter line, which says nothing about `checkpoint`, is what the model
     sees at each step. The wording stayed at 85% for the next runs.
   - **A cue in the meter line did.** Ten more surveys ran the same
     day with `Past 85%: call checkpoint.` on the line from 85% on, five
     with "about 70%" in the description and five with "about 85%". All
     ten passed. No reading that carried the cue was passed over:
     eighteen of twenty calls came on the first one, at 85% to 88%. One
     run on the 70% wording called at 84% and at 68% and never saw the
     cue. The fallback never ran. All twenty summaries held the ticket and
     the first key, and no turn ended early, so the cue was not read as
     the countdown this plan avoids. The 70% wording changed that one run
     and nothing else.
   - **The numbers chosen.** The description says "about 80%" and the cue
     starts at 85%, decided on 22 December 2026 after these runs. On the
     default window the cue leaves about 36,700 tokens before the
     fallback, which no single tool result can cover. A model that goes by
     the description calls up to five points earlier, at about 195,800
     tokens. A lower description alone, with no cue, made things worse.
     Six surveys ran on this pairing the same day, five on the small
     window and one on the default one, and all six passed. Ten of eleven
     calls came on the first cued reading and one at 81%. On the default
     window the model passed 80% to 84% without calling and called at
     85%. On builds with the cue that was eighteen runs of eighteen across
     the three descriptions, and four more after the reasoning fix below
     make twenty-two. Thirty-six of their forty calls came on the first
     cued reading and four before it, at 68%, 81%, 83% and 84%.
   - **What the cue changes about the design.** The model no longer
     chooses the moment: the meter does, and the model writes the
     summary. That is less than this stage set out to show. What a
     checkpoint still gives over the fallback is no separate summary
     request, the outline in the model's own call, and the groundwork for
     `from_step`. Its view is not smaller: the first reading after either
     is about 20% once the provider has counted it. Whether those are worth a tool is for Phase 9 to
     measure.
   - **It holds on the default window.** Two more surveys ran the same
     day with no window set, one with each description, on a survey of 70
     larger reports. Each called `checkpoint` once, at the first cued
     reading, 85% and about 208,000 tokens, with about twelve reports of
     room before the fallback. Both summaries held the ticket, which was
     shown 205,000 tokens earlier, and both surveys were accepted. Each
     sent about 7.3 million input tokens, 97% cached, for about 6 cents.
     Neither run called near 70%.
   - **What is still not shown.** A task with real work in it. The
     default window on macOS. A rate: four cued runs at full size and nineteen on the small
     window. The thirty-six surveys, with the four that checked the
     fallback, cost about 59 cents in all at the prices above.
   - **It passed on macOS.** One run on 23 December 2026, on the small
     window on macOS 27.3 arm64, passed every stage. The model called at
     88% and 84%, the fallback never ran, and the cold resume cached 8,448
     of 8,839 tokens. The [guide](skel/deepseek-verification.md#check-the-checkpoint-and-the-meter)
     has the figures.
   - **One thing to try, and one fixed.**
     - The accepted result reads low by the tool declarations, about 2,600
       tokens, because Skel's estimate of a view leaves them out. On the
       small window that was 7% to 9% against about 20% on the next
       response. Add the declarations to the estimate, or carry the gap
       between the last reported usage and the estimate into the new
       reading. Measured on 27 December 2026, the declarations are 3,814
       bytes, about 950 tokens, so most of that gap is the tokenizer and
       reasoning the server counts.
     - The resume's cache miss. Fixed on 22 December 2026. The traces of
       22 resumes explained it, as the
       [guide](skel/deepseek-verification.md#why-a-cold-resume-after-a-checkpoint-misses-the-cache)
       sets out. The view kept the two steps' calls without the reasoning
       items the model sent with them. DeepSeek counted that reasoning
       while the turn was open and not after it, so the prompt changed at
       the first kept call and the cache stopped there. Its thinking-mode
       guide says the reasoning of every step must be sent back when tools
       are in use, and its Chat endpoint answers 400 otherwise, so this
       was a rule the view broke and the Responses endpoint tolerated.
       The checkpoint's builder and the summary fallback's now keep each
       kept step's reasoning. Four live resumes then cached 5,376 of
       5,607, 5,120 of 5,383, 6,400 of 6,734 and, on the default window,
       19,200 of 19,505 tokens, where 2,816 was cached before. An untagged
       reasoning item before a kept step passes the resume check as it
       is, so the journal and its Stateright model did not change. Native
       remote compaction still drops the reasoning of its kept step. That
       path runs on the hosted OpenAI route, where no live resume was
       checked, so whether it misses OpenAI's cache is not known. The
       fallback's view was checked live with the setting off, twice on
       the build before the fix and twice after. It never had the miss:
       its resumes cached all but about 250 tokens of 16,500 to 17,800
       on both builds. Its summary is a user message after the kept step,
       which likely puts that step in an earlier turn from the start. On
       the device route the change is covered by fixtures only.

**Fixtures.** Add these to the [recovery suite](../scripts/verify_skel_recovery.py).
The fallback cases run on both wires, since that behavior changes on Chat
too. Until 25 December the checkpoint and meter cases ran on the Responses routes only.
The checkpoint cases were added on 22 December 2026 as nine
`checkpoint-*` cases on the three Responses routes and `checkpoint-chat`
on the two Chat routes. They pass on Linux. A tenth,
`checkpoint-from-step`, was added on 24 December 2026 and passes on macOS
on the three Responses routes. Since 25 December eight of them run on the two Chat
routes as well, in place of `checkpoint-chat`, which checked that the setting was
refused there. They pass on Linux. Two cannot be timed from
outside the process, so they run against a real session in
[`session/checkpoint_tests.rs`](../codex-rs/core/src/session/checkpoint_tests.rs)
instead: an item other than the result recorded after the call, and an
interrupt between the result and the install. The reading check compares
the result with the token count Skel records right after the install.

- Fallback: a summary that fails, which must end in masked results under
  the mark;
- Fallback: a newest tool result that alone overflows the window, which
  must end with a smaller request and no loop;
- Fallback: a pass that cannot get under 90% of the trigger, which must
  end the turn with the context-full error and no second pass;
- an accepted checkpoint, with the expected view, a result whose reading
  equals the next request's meter reading, and unchanged tool
  declarations in the next request;
- an item other than the result recorded after the call, which must drop
  the candidate and keep the full history;
- a cold resume that sends the same request;
- each rejection: a sibling call, an empty summary, nothing to replace and
  a candidate over the mark;
- a response cut off inside a `checkpoint` call;
- a crash between the result and the install, which must resume with the
  full history, run no command twice and show the real size in the next
  reading;
- an interrupt between the result and the install, which must leave the
  same history and install nothing in the next turn;
- a late user instruction that survives in order, with the superseded one
  still superseded;
- an `AGENTS.md` rule that holds after a checkpoint, a fallback compaction
  and a cold resume;
- two sessions, where one's checkpoint never appears in the other;
- a pending checkpoint installed ahead of a fallback due in the same step;
- the meter on the last result of every step, once, and absent with the
  setting off;
- a Chat profile that names the setting, which was refused at start until
  25 December 2026 and now works as on the other routes.

**Model check the journal with Stateright.** Proposed on 21 December 2026
and made part of the exit check the same day. Written on 22 December 2026,
before step 3, as
[`journal_model.rs`](../codex-rs/history/tests/journal_model.rs). It passes.
The fixtures test the crash points someone listed. A
[Stateright](https://github.com/stateright/stateright) model tries every
order of the same actions within a small bound, and each
failure it finds is an action sequence that becomes a fixture. Allow about
1–2 days.

- **What it models.** A model step of one or two calls, with or without
  `checkpoint`; running a call and writing its result; another item
  recorded after the call; the install; the fallback; a crash; and resume.
  It counts each call's side effects. It is a plain `Model`, not
  Stateright's actor model, since Skel keeps one foreground thread and
  serial mutations.
- **What runs for real.** On resume the model turns its rollout into real
  records with `ToolJournalEntry::group` and `into_outcome`, and installed
  views into `RolloutItem::Compacted`. Then `ToolJournalScan` decides
  whether the thread may resume. Since 22 December 2026 two more pieces
  are the code's own: the comparison that lets a view be installed,
  `ToolJournalEntry::recorded_result`, and the choice of the step a
  checkpoint keeps beside its own, `group_before_latest_skipping`. Core
  calls the same two functions. The rest of the turn loop is modeled by
  hand, so the recovery fixtures still prove the code matches it. Torn and retried
  rollout lines, which [`check_tool_journal`](../codex-rs/thread-store/src/local/live_writer.rs#L408)
  handles before the scan, stay with the fault-injection fixtures.
- **Properties.** Always: no side effect runs twice; a resumed thread has
  no step without its results; every installed view passes
  `check_replacement`; a candidate is never installed after history grew
  by anything but its result; a view keeps exactly the newest steps, where
  a checkpoint's second step is the newest in which something ran; no
  user message is lost; a thread between steps can always resume; resume
  refuses only a step cut short; and a cold resume rebuilds the installed
  view. This property used to set developer messages aside. A
  [check on the stand-in](#stage-b-model-managed-context) has since found
  them unchanged across a cold resume.
  Sometimes: a checkpoint is installed, a stale candidate is dropped, a
  thread resumes from a checkpoint, and a resume is refused, so the model
  cannot pass vacuously. No `eventually`, which Stateright 0.31
  checks only on acyclic paths and without fairness.
- **Bound.** Three steps, two calls a step, two crashes, one user message
  after the task and one fallback. That is about 340,000 distinct states and
  5 seconds on a 10-core M4, unoptimized. The estimate was thousands. The
  third step and the late user message cost the most. After the 22 December
  changes it is about 390,000 distinct states, and the run that drops the
  standalone rule is about 860,000. All three tests take about 5 seconds
  on a 32-core Linux machine.
- **What it found.** No sequence runs a side effect twice or installs a
  stale or unresumable view. One sequence refused a thread needlessly. A
  process was killed after it wrote a step's last result and before it
  synced it. The next process accepted that line without syncing it, so a
  power loss could still drop it, and the thread was then refused as
  uncertain. This was safe and needed both failures. Fixed on 22 December
  2026: a resume now [syncs what it accepts](../codex-rs/thread-store/src/local/live_writer.rs#L197)
  before it takes a turn. Two unit tests cover it.
- **Proof that it can fail.** Twelve planted bugs in the modeled loop, ten
  at first and two added on 22 December 2026, such as
  running a call before its record is synced or comparing only the history
  length at install, must each break the named property on every run. Breaking
  the real journal by hand also failed the model or a unit test in all eight
  ways tried. One needed a new assertion.
- **Limits.** The model compares and replaces the history in one action, so
  it speaks for the code only if both happen under one lock. It has no
  masked results and no token budget, which Core's compaction tests cover.
  It has no interrupt either, which a session test covers.
- **Where it lives.** An integration test,
  `codex-rs/history/tests/journal_model.rs`, with `stateright = "=0.31.0"`
  as a dev-dependency of `codex-history`. Core gained no dependency, and
  since 22 December 2026 it calls two functions of `codex-history` that
  the model runs too. The
  `skel` binary's dependency tree is unchanged. Four packages join the
  test graph: `stateright`, `choice`, `id-set` and `nohash-hasher`. Every other
  dependency is already locked. `MODULE.bazel.lock` is not regenerated: it
  was already 19 crates behind `Cargo.lock`, and
  [Bazel was expected to fail](skel/phase-6.md) until Phase 7 removed
  it. All four licenses are
  MIT or Apache-2.0, which [`deny.toml`](../codex-rs/deny.toml) allows.
  None had a RustSec advisory on 22 December 2026. CI has checked licenses
  with `cargo deny` since 28 December 2026, and advisories are checked by hand.
- **Pin.** Stateright's unreleased master replaces `Model::properties` and
  the checker builder. Port when 0.32 is released, not before.
- **Later.** A second model in a Core unit test can call the real
  `build_checkpoint_history_with_limit`, as `compact_tests.rs` already
  does.
- **In use, steps 3 to 5.** A tally kept on 22 December 2026 while the
  tool, the meter and the counters were built.
  - *It shaped the install.* The modeled `Finish` and its two planted
    bugs, an install on the length alone and an install with no check,
    are the contract the real install follows: same length plus one, the
    same result, one lock.
  - *It found no bug in this work.* The model passed before and after the
    first version, unchanged.
  - *Two real bugs were outside it.* A `checkpoint` beside another call
    was not refused, because the comparison of tool names never matched.
    The model writes that refusal by hand as its `Mixed` step, so it could
    not see the code miss it. The `checkpoint-rejected` fixture did. A
    review then found that a second attempt after a rejection kept the
    rejected call as "the step before" and dropped the work the summary
    describes. The model could not find that one either, because its own
    property said the same thing: a view keeps the newest two steps. A
    model checks the code against what the properties say, and here the
    property was wrong.
  - *The rule it checks contained the first bug.* The journal refused the
    half-finished step, so the call was rejected and no view was
    installed over a command still running.
  - *What it never sees.* The token budget, the meter, the history's
    rewrite generation and the interrupt. Those are covered by the unit
    and session tests and the fixtures.
- **Improved the same day,** to close what the tally showed.
  - *More of the model is the code.* The install comparison and the choice
    of the kept step moved into `codex-history`, where both Core and the
    model call them. Breaking either function by hand now fails the model:
    ignoring the result's text breaks "no candidate is installed after
    other growth", ignoring the length breaks "no user message is lost",
    and never passing over a step breaks "a view keeps exactly the newest
    steps". A fourth break, ignoring the journal tag, is out of the
    model's reach, since only a step's own result can follow its call
    there. A unit test catches it.
  - *Each bug found elsewhere is now a planted bug.* `MixedNotRefused` and
    `KeepsStepThatDidNothing` must break the property they name, like the
    ten before them.
  - *One anecdote became a check.* The fixture showed the journal
    containing the first bug in one run. A third test drops the standalone
    rule and runs every order, with `checkpoint` first and last in its
    group. Only "every view passes the resume rules" fails, which is the
    journal refusing the view. No side effect runs twice, no stale view is
    installed and every thread still resumes. With `checkpoint` last the
    view is installed and keeps the other call's result as recorded.
  - *Not done.* An interrupt action would only test rules the model
    itself writes out. A model that calls Core's real builder needs
    Stateright as a dev-dependency of Core and stays under "Later".
  - *Cost.* About five seconds for the three tests.
- **Extended for `from_step`, 24 December 2026.**
  - *What was added.* Every modeled step has a number, taken from the
    code's own `next_step_number` and written on its records. A
    `checkpoint` call may name any number the model has been shown, in or
    out of the history, or one it never was. The step is found by the
    code's own `numbered_step`, and the code's `splits_group` checks where
    it starts. Core calls the same three functions.
  - *Two properties.* A view from a step keeps everything before it as
    recorded, which is what leaves the start of the request alone. And no
    two steps of a history share a number. "A view keeps exactly the
    newest steps" now also expects every step before the named one.
  - *Two bounds.* The first bound has too few steps for a view that keeps
    earlier steps. That takes four: one to keep, one to replace, the one
    before the call and the call. A second such view over the first takes
    five. So a second run has five steps of one call each, one crash, and
    no fallback or late message. It must reach a view that keeps earlier
    steps, one installed over an earlier checkpoint, and a call that names
    a step a view has replaced.
  - *Four planted bugs,* sixteen in all. A start one record into the named
    step breaks "every view passes the resume rules". A view built from
    the start of the history all the same breaks the first new property.
    Reading the number as a place in the history breaks it too, once a
    view has dropped a step. Numbering by counting the steps in the
    history breaks the second.
  - *What it found.* Nothing in the code. The model has no text or
    reasoning sent with a step, no token budget and no rendered context,
    so the walk back over a step's preamble, the mark and the kept
    context are covered by the session and builder tests.
  - *Cost.* About 1,134,000 distinct states for the first run, where it
    was 390,000, and 281,000 for the second. All four tests take about 32
    seconds on a 10-core M4. The run that drops the standalone rule names
    no step and is unchanged.

**A second model: the interface and its bridge, 24 December 2026.** It is
[`tui/model.rs`](../skel/cli/src/tui/model.rs), a unit test of the `skel`
crate. It tries every order in which keys, requests, operations and Core's
events can meet, within a small bound.

- **What is real.** The interface, without its terminal
  (`skel_tui::headless`, behind a feature only the tests turn on), the
  [bridge](../skel/cli/src/tui/bridge.rs) and Core's event types. For this
  the bridge's decisions were split from the calls that carry them out, so it
  takes one event or request and says what is to be done.
- **What is written by hand.** Core: its operation queue, turns, stops,
  approvals and commands, from a reading of its code. The file lists what was
  taken and what was left out.
- **What it found.** The bridge had passed its unit tests, the pseudo-terminal
  check, a review by eight agents and, in an earlier build, a live DeepSeek run.
  The model's first run, on that behavior unchanged, broke 8 of 13 properties,
  each in 10 to 23 steps. With the bounds widened later, these were the faults:
  1. *Overlapping turns.* Core frees a turn's place before it says the turn is
     complete, so the next turn can start first. The interface then showed no
     turn while one ran, a card could vanish while its request waited, and Esc
     could leave a command running. A message could be both read and given back.
  2. *Esc as a command yields.* A server the turn had just left running was
     stopped with it, or was shown as stopped while it ran.
  3. *A result before its command's end.* A command that had finished was said
     to go on in the background.
  4. *A stop as a command starts* showed the command twice.
  5. *A message refused during `/compact`* showed no turn while the compaction
     ran.
  6. *The same words sent twice.* Esc lost the second message.
  7. *A call ID used again.* The late end of the first command hid the second
     from Esc. The journal already allowed for such providers.
- **What it could not find.** Two faults of the same day were outside it, and
  the pseudo-terminal check caught both. Core dropped what a command printed
  before its output was subscribed to, and a closed window could exit with 0
  instead of 130, in 3 of 24 tries. The model has no output and no end of a
  session. It knows Core only as far as the reading was right.
- **Where the reading was wrong.** A live DeepSeek run showed that a message
  cuts short the answer being written, and the turn reads it at once. The
  model had it wait for the answer. That path was added. A call the answer
  still makes then comes back as not run, and taking it for a stopped one would
  have let a later Esc end a server. The bridge did not make that mistake, but
  it showed such a call as failed, in Core's internal words. It now says
  stopped, and the mix-up is a planted fault.
  With that in, the live run passed all 13 checks on DeepSeek Flash.
- **What was wrong in the model.** Three properties were too strict and were
  corrected. Two judged a stop and a card before the earlier turn had said it
  was complete. One did not let a command that ends just as the stop comes be
  called stopped. Two expectations of what a planted fault breaks were wrong.
- **What it found that was not there.** An eighth fault, in Core: a yes for one
  network request reaching another command's request for the same host. The
  model gave both requests one ID, from a misreading of Core. Only the automatic
  reviewer sees that ID. A person's request has its own. The model proved the
  fault that had been built into it, and a change to Core was written before a
  test of the real Core disproved it. The change was removed. A finding about
  Core needs a test of Core before anything is changed.
- **Not shown on the real Core.** The orders behind faults 1 and 3 were read from
  its code, not seen in a run. The fixes hold in either order.
- **Proof that it can fail.** Fifteen faults planted between the real parts must
  each break the property they name. Fourteen lines of the real bridge and
  interface were also broken by hand, one at a time. The model caught 13. The
  last strands a message kept for later after a refusal that is not about
  compaction, which the model does not have, and a unit test catches it.
- **It also checked the fixes.** One of those 14 went unseen at first, so a
  property was added: what is shown as unread is what the turn has not read. It
  failed at once, on a fault in the fix for the sixth.
- **Cost.** Most of the work was reading Core and splitting the bridge, not the
  model. The file is about 1,400 lines. Its six tests try about 1,900,000
  distinct states in 25 seconds on a 10-core M4, unoptimized. `stateright` is a
  dev-dependency of `skel` too. It adds no package to the lock file and nothing
  to the binary.

**How useful Stateright has been.** Judged on both models:

| | Journal model | Interface model |
| --- | --- | --- |
| Faults found in code that was thought done | 1, safe but needlessly strict | 7, all fixed |
| Faults of the same work it missed | 2 | 2 |
| Faults it reported that were not there | none | 1 |
| What it did best | Shaped the install before it was written, and guards it | Found orders no one had thought of |

- *Worth it* where several parts run at once and talk through queues, and the
  rule can be said in one sentence: read once or given back, stopped or left
  running. Tests, review and live runs try the likely orders. The faults were in
  the unlikely ones, and each came with the exact steps to it.
- *Worth most* when it runs the real code. That took a split into decisions and
  effects, which also made the bridge easier to read.
- *Reading for the model finds faults too.* The overlapping turns were seen while
  Core was read for it. The model confirmed them and showed what followed.
- *Not worth it* for drawing, text, widths, terminal modes, or whether another
  program behaves as described. It checks the code against the properties and
  against its picture of Core. If either is wrong, it can miss a
  fault or report one that is not there, so the
  fixtures and the pseudo-terminal check stay.
- *Next time* write the model with the code, not after it. Then change its
  picture of Core whenever Core's turn, stop or approval code is updated.

**A third model, for the Claude Code route, 25 December 2026.**
[`flow_model.rs`](../skel/claude-code/src/flow_model.rs) runs one conversation
between Skel and Claude Code. All of Skel's side is the real `Flow`, which decides
and does no input or output, and is given real JSON. Claude Code is written by hand
from what 2.1.355 was seen to do.

- **Properties.** Always: no call runs from an answer that credits paid for, nor
  before something said what paid; credits pay for one answer at most; each call gets
  its own result once; every model request holds Skel's history, whole and in order; a
  step fails only over credits and can always go on.
- **Bound.** Four answers, three prompts, one message sent while working, two stops and
  one rewritten history: about 750,000 distinct states in 3 seconds on a 32-core Linux
  machine, unoptimized.
- **Proof that it can fail.** Four ways in which Claude Code could differ must each break
  the named property on every run, and a fifth, no report at all, must leave a step
  waiting. Of 15 bugs planted once in the real code, it found 14. The other was harmless.
  The tests missed two of the 14: a call answered twice, and an answer used before
  anything said what paid. Its first version missed two of them, which gave it the
  rewritten history and the missing report.
- **What it found.** Nothing in the code as it stood. The one real fault, a call that ran
  before Skel had read that credits paid, came from a fixture just before.
- **Limits.** It cannot show that Claude Code behaves as written here. The
  [check with the real CLI](../scripts/verify_skel_claude_cli.py) covers the usual order, and
  has to be run again when the pinned version changes. The account's usage page may lag,
  which the model leaves out.

**Wrong calls in that model, 25 December 2026.** The adapter now sends an answer back
when one of its calls has wrong arguments, so the model's Claude Code can give such an
answer, with the wrong call last.

- **Why in the adapter.** The real CLI, run with a dummy key against a model server on
  the same machine, hands a call that does not fit its tool to Skel's tool server, and
  gives Skel's error to the model as the call's result. So the correction stays in the
  process, and Core never sees the answer. A wrong call that did reach Core from here
  would end the turn.
- **Properties.** Two more, always: every call of a wrong answer gets an error and none
  runs, and no answer is sent back before something said what paid. The history property
  now leaves out the answers that were sent back, which Skel's history does not hold.
- **Bound.** One wrong answer more: about 1,900,000 distinct states in 9 seconds on the
  same machine.
- **Proof that it can fail.** A fifth way to differ, Claude Code answering a wrong call
  itself, must break the step. Of four bugs planted in the new code, the model found two
  at once: a right call of a wrong answer released, and an error without its flag. It
  missed an answer sent back before the report, which gave it the second property. The
  fourth, a count of corrections that is never reset, needs more wrong answers than the
  bound has, and a unit test finds it.
- **What it leaves out.** A call to a tool that does not exist, and arguments that are
  not JSON. Claude Code answers those itself and asks the model again without waiting,
  so the adapter ends the turn. The fixtures cover both.

**A usage page that is not there, 26 December 2026.** A live session on Sonnet 5.6 lost
every other prompt to the check for usage credits, though credits were off. Claude Code
answers `get_usage` from its own copy of the seat's page, in a millisecond, and the copy
did not change in 200 seconds of watching. The refusals came 38 and 208 ms into a
prompt, too soon for a page to be fetched, which fits an answer without a copy. The
check took any such answer for credits that might be on. The adapter now asks again for five seconds, and says whether credits are
on, the page could not be read, or the plan changed.

- **In the model.** Claude Code may have no copy for one read, at any read. The step
  must still go on, and the properties about what paid still hold: about 5,700,000
  distinct states in 28 seconds. Of three bugs planted in the new check, the model found
  two: never asking again, and taking a missing page for credits that are off. A count
  of tries that is never reset needs more reads than the bound has, and a test finds it.
- **Not shown.** Why Claude Code has no copy at those moments. No answer after a real
  model request was looked at here, since that needs a live run. The message of a
  refusal now says which case it was.
- **The size of a conversation** was 65,536 tokens with a limit of 256 KiB, from when a
  process answered once. With the real CLI and a model server on the same machine,
  Claude Code took a prompt after 176,000 tokens and refused one after 177,000, for both
  models, and 976,000 against 977,000 without `CLAUDE_CODE_DISABLE_1M_CONTEXT`. The
  setting was removed the same day, and the route has 976,000. Whether a Team seat pays
  for the part above 200,000 from usage credits is not known. The two checks on credits
  are what stands against that.

**A missing usage page no longer blocks, 27 December 2026.** The five seconds did not
help: Claude Code, asked as Skel asks it, had no page for 5.3 seconds. In a live session a
prompt was refused 212 seconds after `/usage` had saved a copy, and one went out after 419,
so the age of the copy does not explain it, and the cause is not known. The user never asked for proof before every prompt, and
decided that a missing page is no reason to stop. A page that shows credits still is, and
so is a missing one after a prompt that failed over credits or billing. The model's
property on charges now says that: nothing more is charged once Skel has read that
credits paid. Before that, a person who stops an answer can leave one charge unread.

**Both models trimmed, 25 December 2026.** Edits planted in the real code, one at a
time, showed what each model finds that nothing else does.

- *The journal model* costs a tenth of what it did, about 20 CPU seconds in place of
  280. Of 166 edits to `tool_journal.rs` the unit tests caught 141 and the model 104,
  one of them alone. Four new unit tests cover that one and others. Its wide bound has
  two steps now and its deep one no crash. Two small bounds have the third step that
  faults after a resume or a fallback need. It says nothing about Core's own loop, so
  the recovery fixtures carry that part of the exit checks.
- *It had the fallback wrong.* It put the summary first, and the code puts it last.
  Every property held either way, so only replaying its sequences on the real loop
  showed it.
- *The interface model* stays: of 387 edits it caught 30 that no unit test or fixture
  did, most about the order of events in `bridge.rs`. Its largest bound is three smaller
  ones, and a search that does not end now fails. Bounds that allow two of something
  found two faults that 3.6 million states had not: a second `/compact` before the
  first began, and a call ID used again in the next turn.
- *The model of lost connections* is gone, see [Stage C](#stage-c-ssh-machines).
- *What was assumed of Core* was mostly right. Of 39 changes to it the suite noticed 28
  and Core's integration tests seven more, so those now run
  [with every change to Core](../.github/workflows/skel-linux.yml).
- *A trim needs its own check.* "Nothing is lost" held for the faults chosen before
  each trim and failed for others that were written to break it.

**Exit check.** Stage A has passed its check. On macOS and Linux, the
fixtures above pass: the fallback cases on both protocols, the rest on
Responses. Earlier constraints survive, superseded instructions stay
superseded and side effects occur once. The Stateright model passes: no
`always` property fails, every `sometimes` property is reached, and
each failure it found along the way is now a fixture. With the setting
off, a new thread has runtime-only behavior. The live check passes on
DeepSeek Flash.
Document rollback. Freeze this build as the base for Phases 7 and 8.

**Rollback.** Turning the setting off applies to new threads. The setting
is part of a thread's route, so a thread started with it on resumes only
with it on, and the profile must name it for that thread. Nothing is lost
either way: the rollout still holds everything a checkpoint replaced. When
the default changes, a `hosted_responses` thread started before it resumes
with `skel_checkpoint = false`, as Stage A's threads do. The fallback fixes
of step 1 are not part of the setting and are reverted by their commit.

Turn the checkpoint and meter on by default for the DeepSeek profile once
the exit check passes. **Done on 23 December 2026**, after the live check
passed on macOS. The default covered `hosted_responses` only until
25 December, when it became that of every route. If DeepSeek Flash never calls `checkpoint`, or loses the early
fact, keep the feature opt-in and retest when the release model changes,
because the cause may be the model and not the idea. If it calls
`checkpoint` but cannot use a summary held in call arguments, move the
summary into the tool result, as Cline does, with a journal rule that
lets the retained call drop its arguments.

**What the evidence does not show.** No published result covers this exact
design on this model.

- FreeHand's result, equal scores at 5 to 18% lower cost, is for free
  editing on GPT-6-astra. DeepSeek V4.1 Flash was not in that ablation.
- Weaker models often never call such a tool
  ([CTXAgent](https://arxiv.org/abs/2610.34425),
  [FreeHand #457](https://github.com/microsoft/FreeHand/issues/457)).
- Cline and OpenHands no longer ship their model-callable compaction
  tools, and goose declined one in October 2026
  ([#13084](https://github.com/aaif-goose/goose/issues/13084)).
- No shipped tool keeps both its call and its result in the new view, or
  tells the model the new size in its result. Sizes go to the client.
  The nearest case is Crush's harness-written footer, and goose removed a
  countdown after an agent read it as an order to stop. Both choices are
  Skel's own and rest on the live check. This survey of Codex, Cline,
  OpenHands, FreeHand, Pi, oppi, goose, Crush, Hermes, Letta, LangGraph
  and the Anthropic and OpenAI APIs was made on 21 December 2026.
- With cached input this cheap, a checkpoint on DeepSeek is for fitting
  the window and keeping the context useful. Whether a leaner context
  improves DeepSeek Flash's answers is unmeasured.
- Once the fallback has its low-water mark and, if needed, its tool
  declarations, a checkpoint near the trigger does much of what the
  fallback does: the same model summarizes the same history at a similar
  price. What stays distinct is the outline in the model's own call, no
  separate summary request, and the groundwork for `from_step`. The
  model no longer chooses the moment, since the meter cues it.

**Decided on 24 December 2026: the meter stays on every step.** Hiding it
below 50% was considered, since below that it cannot change a decision
under the 80% guidance and hiding it would remove any early-stop risk from
short tasks. It stays because no run of the live check ended a turn early,
the short repair passed with the meter on every step, `from_step` reads
its step numbers off the line, and a threshold would change what the
model sees and so repeat the Stage B live checks. Phase 9 may still
measure a threshold as an optional arm.

**Settled, 24 December 2026: a cold resume does not render the developer
messages again.** On the DeepSeek stand-in, after a checkpoint and after
the fallback, the resumed request repeats the last request item for item,
IDs included, with the same two developer messages at its head and every
other field equal. It then adds the model's last reasoning and answer, one
user-role `<environment_context>` message with the date, time zone and
filesystem, and the new prompt. A thread with no checkpoint or compaction
resumes without that message. So the resumed view equals the installed one,
developer messages included, and the only addition sits after it, where it
cannot break the provider's cache. The checkpoint fixture's self-check
asserts it for both cases.

**Compaction keeps more, 27 December 2026.** Live runs used DeepSeek V4.1 Flash
on one OpenRouter host and Kimi K3.2 Flash on Moonshot's, with a 12,000-token
trigger, four to five compactions per run and five runs per arm.

- **Found.** Every earlier summary was dropped, and its facts faded with each
  compaction. A long paste could evict a short correction. The fallback's view
  kept a stale `Past 85%: call checkpoint.`
- **Built.** Earlier summaries, short older messages and the work before an idle
  step stay when the view with them is at or under
  [half of the trigger](skel/context.md#what-a-view-keeps-when-there-is-room).
  The summary prompt has sections, and the checkpoint's outline names decisions
  and failed attempts.
- **Measured at the end of a run.** The stale cue went from 20 of 20 fallback
  views to none, needless calls from 2 of 20 next steps to 0 of 20, and views
  with an old value standing alone from 3 to 0. On the checkpoint path a changed
  file and a failed attempt were each in the request in 3 of 5 runs before and
  4 of 5 after; a decision with its reason in 0 and 1 of 5 on either path. With
  the model taking every step, facts from old tool results reached its final
  answer in 2 and 3 of 5 runs, against 0 and 1. A first build that admitted
  extras more freely kept more (5 of 5 for the file and the attempt) at 19% more
  compactions, which is why a checkpoint's extras are now held to the server's
  count. Kimi's summary was refused and replaced by masking in 8 of 22
  compactions with the stock prompt and 0 of 20 with the sections. All 25 cues
  were still answered with a call. Five runs per arm show only large effects.
- **Left alone.** The trigger: recall was 84 of 84 at 900,000 tokens, and outside
  evidence says that each compaction costs. `from_step`: named in 0 of 21 calls,
  with more compactions offline. The estimates: the declarations are about 950
  tokens, not 2,600. A pointer to the full record: sandboxed commands cannot
  read the rollout, by design.
- **For Phase 9.** A second pass that checks each fallback summary kept decisions
  in 5 of 5 runs against 0 of 5, at about 60% more cost per run. It was not
  built, as it adds a request to every fallback pass. Also a recent tail of
  steps, which raised compactions from 5 to 6 in two of twelve offline arms and
  kept no further fact, real tasks with edits, and runs at the real trigger.

Out of the plan: removal or masking of single results chosen by the model, a kept
tail the model sizes, pinning, the session note and cross-session memory.
The note was dropped on 18 December 2026 to keep Skel lean.

### Phase 7. Simplify the remaining repository

- Make the Phase 4 native Linux build and smoke suite a required CI check on
  every pull request and release candidate. Treat missing tests as failures.
  The [workflow](../.github/workflows/skel-linux.yml) already runs on every pull
  request that changes code. The repository is public, so GitHub can require its **CI result**.
  That is a setting, and it was off on 27 December 2026.
  **Enforced since 27 December 2026.** On every run of the suite, CI fails if `desktop/`,
  `third_party/`, the window's crates or WezTerm's become part of
  [what Skel is built from](../scripts/check_skel_graph.py), if one of the three Stateright models
  fails or is gone, and if a fixture script is missing or checked nothing.
  A [release workflow](../.github/workflows/release.yml) builds and tests Linux x86-64 and macOS
  arm64 for a version tag, and publishes both only if all of it passes. It has not run yet.
- Make Cargo the release path. Provide build, schema, test, package and install
  commands before retiring unrelated Bazel, JS, SDK, release and CI jobs. Keep
  tooling needed to generate a retained asset until a replacement produces the
  same result. Replace links to removed sources with pinned revision references.
  Preserve licenses, notices and third-party attribution. Record
  supported targets and how to audit dependency or security fixes independently.
  **The commands exist since 24 December 2026; nothing is retired yet.**
  [release.md](skel/release.md) gives one command each for build,
  schemas, tests, package and install, with prerequisites, supported targets
  and how to audit. [write_skel_schemas.py](../scripts/write_skel_schemas.py)
  runs the three stock generators without Node, Prettier, uv or the SDK and
  reproduces every checked-in schema file. The one exception was stale: the
  protocol's stored export of the rollout schema lacked the tool journal and
  later fields, because no test in the suite covered that crate. It is
  regenerated, and the suite and CI now check it.
  [package_skel.py](../scripts/package_skel.py) packs the binary as linked with
  the licenses, the notice and a table of the 825 third-party crates on macOS
  arm64. On macOS the commands were run from an empty build folder with the
  development profile. The release profile was not built there, so the
  release build, package and install are confirmed only once the Linux
  workflow's release job has run.
  **Confirmed on Linux, 24 December 2026.**
  [Run 51579896305](https://github.com/ngocdha/Skel/actions/runs/51579896305)
  on `bdd6510c89` built the release binary (SHA-256 beginning
  `a2615df45dd48219`, 815 MiB), packed it into a 201 MiB archive attached
  as `skel-linux-x86_64`, passed all ten fixtures against it and passed
  Skel's release tests. That job does not run `cargo install`. Run by hand
  on x86-64 Linux with a `--root`, it installed a `skel` that reports its
  version. The same run's suite job failed on a flaky `codex-exec-server`
  test, fixed the same day as the [changelog](../CHANGELOG.md) describes.
  **Retired, 24 December 2026.** Bazel, the npm workspace, `sdk`,
  `codex-cli`, `patches`, the stock release scripts and actions under
  `.github`, the archived upstream workflows, `scripts/codex_package`,
  `scripts/install`, `scripts/mcp_conformance` and the Windows sandbox smoke
  test are gone, as the [Phase 6 record](skel/phase-6.md#left-for-phase-7)
  listed. `third_party` keeps only the
  [WezTerm license](../third_party/wezterm/LICENSE), for the Windows PTY code
  copied from it. The last commit that has all of it is
  [`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89). The
  `justfile`, the formatter, Dependabot and the ignore and size lists no
  longer name any of it. Still here and untouched: the upstream README with the
  pages it links to, and Bazel mentions inside the crates Core needs.
  On 27 December 2026 the size list and its checker went too, with three stock
  scripts, the update notices and the archived issue forms, which nothing used.
  On 29 December 2026 the Nix flake went, which could no longer build, with the settings of
  codespell and markdownlint, which nothing ran. So did the argument-comment lint, the other pages
  about Codex under `docs`, old prompts in Core, and the source of a bubblewrap that no build of
  Skel made. On Linux Skel runs the system's.
- Exclude unused startup work and registrations for apps, MCP, plugins, remote
  environments, analytics, model downloads and background services. Test the
  effective registry and outbound connections with inherited configuration.
  The Phase 5 list of accepted features and tools is the first line of
  defense for whatever stays compiled in.
  Preserve managed controls. If mandatory policy requires an unavailable service,
  refuse the incompatible session with a clear reason. Make these changes from
  Skel's configuration and registrations where possible.
  **Done, 24 December 2026.** A run on the
  DeepSeek stand-in was traced with a preloaded library that logs every
  `connect()`. Skel already made no connection but the model's and offered
  only its own tools. One piece of unused work was left: Core copied seven
  bundled skills into the home and scanned the skill folders at session
  start and before each turn, though Skel shows none of these to
  the model. [config.rs](../skel/cli/src/config.rs) now turns bundled
  skills off and sets `skip_host_skill_discovery`. The requests are the same
  as before apart from their random message IDs.
  [verify_skel_startup.py](../scripts/verify_skel_startup.py) runs with the
  suite. It gives a home inherited settings for apps, plugins, hooks, an MCP
  server, a notifier, analytics and skills, then checks on a new and a
  resumed thread that every socket goes to the proxy, every request goes to
  the route's endpoint, the model is offered exactly the route's five tools,
  nothing the settings name is started, and the home gains no entry outside
  a fixed list. Three settings that Skel refuses must fail before anything
  is contacted. The device route was traced once by hand and made one
  connection, to the model; the fixture covers the hosted route only.
  The fixture has passed on macOS since 25 December 2026. The trace by hand has
  not been repeated there.
  **One database, 27 December 2026.** Each start also opened and migrated Core's `logs`,
  `goals`, `memories` and `queue` databases, which nothing in Skel reads or writes, and a fault in
  one of the last three left the session without its index. Now the first use of a store opens its
  database, so a home gets `state_5.sqlite` alone, and the fixture checks that. On Linux the median
  first start went from 27 `fsync` calls to 6 and from 191 ms to 109 ms before the first model
  request, and the open SQLite files from about 20 to between 5 and 7. A later start is about 5 ms
  faster. The stores were removed the same day: see the end of this phase.
- **Trim the model catalog** once Skel's own prompt has passed Phase 5. The
  catalog sits outside Core, and the saved stock binary carries its own copy. Of the 739 KB in
  [the old models.json](https://github.com/ngocdha/Skel/blob/99c311f2ad/codex-rs/models-manager/models.json), about 302 KB is prompts,
  380 KB is other model messages and 40 KB is metadata. Remove the prompts and
  the messages Skel does not use. Keep context windows, output limits, patch
  and image support and reasoning levels. Without them every model gets the
  272,000-token and 20,000-byte fallbacks and no patch tool. Leave the
  `*_prompt.md` files in [core](../codex-rs/core/) alone.
  **Done, 23 December 2026.** [models.json](../codex-rs/models-manager/models.json)
  went to 53 KB of metadata for the same 15 models. All message text is gone. Only
  the empty strings with which `codex-auto-review` silences permission notes
  stay. The [loader](../codex-rs/models-manager/src/lib.rs) gives each model the
  [general prompt](../codex-rs/models-manager/prompt.md) that unknown models get.
  An entry without a prompt is otherwise rejected, and a catalog that fails to
  load counts as empty, so a test checks that every entry loads with its
  limits. The first `hosted_responses` request was compared before and after
  for DeepSeek and all 15 models. All 16 are identical with `skel_prompt` on,
  that route's default. With it off, DeepSeek's is identical and the catalog
  models get the general prompt in place of their own. That includes GPT models
  on the experimental built-in OpenAI route, where the setting is off by default.
  28 of Core's snapshots now show the general prompt or Core's own subagent
  text, and four of its test files no longer read message text from the catalog.
  **Leaderboard models added, 23 December 2026.** The catalog now also lists the
  eight models in the
  [Harness Leaderboard's data](https://huggingface.co/spaces/harness-hub/harness-leaderboard/blob/bbcf178bf14cb53e5df831d46a869b758195ff68/hlb/data/models.json),
  by Hub ID, plus DeepSeek's own `deepseek-flash`. Inkling 2 Small is in that
  data but not yet on the board. Limits, inputs and effort levels were checked
  against model configs, router listings and provider docs. Each entry otherwise
  matches the metadata for an unknown model, and a test holds it to that. In
  the first `hosted_responses` request, the only change is one sentence in
  `read`'s description, which now offers images on the models that take them.
  The default window stayed 272,000 tokens, or 262,144 for Flint and Ripple, until
  27 December 2026. It is now what the model's maker or most hosts publish. The live
  checks with DeepSeek ran on the smaller window and have not been repeated.
  **Popular models added, 23 December 2026.** [popular-models.json](../codex-rs/models-manager/popular-models.json)
  brings the catalog to 100 models, added in order of the tokens OpenRouter
  served in a week, and gives each its rank as the reason. A
  [script](../scripts/update_model_catalog.py) writes it from OpenRouter's rankings
  and models.dev. It is run by hand and committed, as Pi's generator is, but
  without Pi's refresh at runtime, because a changed window moves compaction.
  Names match exactly and only after `models.json`, so no model that Skel
  already knew changes.
  **Resume no longer compares the window, 23 December 2026.** It was part of the
  [route digest](../skel/cli/src/route.rs), so each catalog update could lock
  users out of saved threads. Resume now uses the current window and compacts
  before the first step when the history does not fit. Routes, permissions and
  tools are compared as before.
- Do not cut further into Core or the crates it needs than on 26 December 2026. Reopen
  [that decision](#keep-core-whole) only if one subsystem has a measured cost in
  build time, startup or maintenance that matters to a user. List **all** of its
  incoming edges with `cargo tree -i` and the graph script before proposing a cut.
  Preserve [Linux helper pinning](../codex-rs/sandboxing/src/linux.rs), which Skel always has on, and the
  [Linux integration tests](../codex-rs/linux-sandbox/Cargo.toml#L45).
  **One cut with a measured cost, 27 December 2026.** The stores for goals, logs, memories and the
  message queue are gone from `codex-rs/state`, as nothing in Skel wrote to them. The crate went
  from 32,249 lines to 18,392. Compiling all of it takes 1.7 s of processor time instead of 2.5 s,
  and its tests 5.8 s instead of 10.0 s. The debug `skel` is only 0.4 MB smaller, of 300 MB.
  `state_5.sqlite` and its migrations are as they were, and older databases in a home stay in place.

**Exit check.** A fresh checkout can build, regenerate schemas, run the retained
suite and install using only documented prerequisites. CI reports graph drift,
artifact size, cold and incremental build times, startup and idle memory. Track
the retained package count as a diagnostic. A smaller count alone earns no
performance claim.

**The CI report exists since 24 December 2026.**
[report_skel_build.py](../scripts/report_skel_build.py) writes it into the run
summary and fails on no number. Every run of the
[Linux workflow](../.github/workflows/skel-linux.yml) compares the packages
Skel reaches with [skel-members.tsv](skel/skel-members.tsv), counts
them, and measures the suite's build: the time from launch to the first
model request and the resident memory while it waits on the model. The
[release workflow](../.github/workflows/release.yml) adds the cold release build time, a rebuild after touching one
of Skel's files, and the sizes of the binary and the archive, and keeps the
numbers as an artifact. The recorded list had drifted already: it lacked
`skel-tui`. [release.md](skel/release.md#build-report) has the
commands.

### Phase 7.5. Session features and detach

**Built on 24 December 2026, and checked on Linux and macOS.** The
[status](#status-of-phase-75) at the end lists how. The
ideas come from
[herdr](#design-precedents), a terminal multiplexer for coding agents. Skel
takes the parts that help a person follow and return to its own sessions,
on this machine or over SSH. Panes, a combined view of several machines,
plugins and agents that control other agents stay out. None of this phase may
change the prompt, the tools or any other part of a model request.

Use herdr as the reference for behaviour, and check its source before settling
a detail. It is under Apache 2.0, so code taken from it needs its notice kept.
The links below are pinned to the commit reviewed.

#### Stage A. Six small features

1. **Window title.** Show working, needs you, done or idle, then the folder.
   - Give each state its own symbol, not only a colour, and do not animate it.
     A failed turn got a fifth state, since a check mark would be wrong.
     herdr separates [done from idle](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/docs/next/website/src/content/docs/concepts.mdx) by whether the user has
     looked yet. Skel returns to idle at the next key.
   - Write the title only when it changes, in plain ASCII under GNU Screen.
   - Set it again after the editor and after a suspend. Today it is lost: a
     pseudo-terminal run on 24 December 2026 showed Ctrl+G handing the title
     back and never setting it again. Ctrl+Z uses the same code.
2. **Alerts.** Alert when an approval opens, or when a turn finishes or fails,
   but not when the user stopped it.
   - Wait one second and check that the state still holds, as herdr's
     [notification policy](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/client/shell/notification_policy.rs) does by
     default. A queued message can start the next turn at once.
   - Alert only when the terminal has reported losing focus. Treat unknown
     focus as focused, also as herdr does. Ask for focus reports after the
     startup query for the background colour, or a report would cut off text
     typed during it.
   - Use the inherited `[tui]` settings `notifications`,
     `notification_method` and `notification_condition`, which Skel parses
     and ignores today. The stock notifier deleted in `7cf3897f98` is the
     reference for which terminals take a desktop notification, with herdr's
     [terminal notifier](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/terminal_notify.rs) as a second one. Ring the
     bell in the others and in tmux. herdr sends nothing in the others.
   - Keep the text generic. Commands and answers must not reach a
     notification history.
3. **`skel resume` without an ID.** Open the latest session with this folder,
   provider and model. Every existing resume check still applies.
   - If that session fails a check or is open elsewhere, say so. Never fall
     back to an older one.
   - A prompt still needs an ID, so a mistyped ID is not taken for a prompt.
   - Batch runs count, because Skel records them with the same source as
     interactive sessions. Document that.
4. **Alert command.** Run a command the user names on the same events and
   under the same rules, for example to play a sound or message a phone. herdr
   plays sounds itself, and a command saves Skel an audio player.
   - Pass only the event and the folder, never prompts, answers or commands.
     Keep inference credentials out of its environment.
   - Read it from the user's own settings only. A project must not be able to
     name a command. Codex's `notify` stays off: it fires only when a turn
     finishes and passes the prompts and the answer.
   - Run it in the background with a time limit and ignore its failure.
5. **`skel --worktree BRANCH`.** Create or reuse a Git worktree for the
   branch, then start there as `--cd` would.
   - Check out an existing branch or create a new one, as herdr's
     [worktree action](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/docs/next/website/src/content/docs/configuration.mdx) does.
   - Put it outside `SKEL_HOME`, where Skel refuses sandboxed runs. herdr can
     delete worktrees. Skel never does.
   - Turn off the repository's hooks for that Git command. Settle how to treat
     filter programs named in the checkout's own configuration, which the
     footer already refuses to run. **Settled:** Skel refuses before it makes
     anything, and prints the command to run by hand. Checking the files out
     without the filter would leave the model with Git LFS pointers. Filters
     from the person's own configuration run.
   - Take no worktree from Git's list alone. The list is files of the
     repository, which can name any folder.
   - Print `--cd` in the resume hint whenever the session needs it. The hint
     leaves it out today for every session.
6. **More history on resume.** Make the number of earlier messages shown a
   setting. It is fixed at 12 in [tui.rs](../skel/cli/src/tui.rs). They come
   from the saved session, so nothing new is stored. herdr can save the screen
   itself, but leaves that [off by default](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/docs/next/website/src/content/docs/session-state.mdx) because output
   can hold secrets. Past commands and their output stay out of scope.

**Built on 25 December 2026.** `skel sessions` lists saved sessions and says which
run or are open. It was to wait until finding a session proved hard after item 3,
see the [decision](#approvals-effort-and-finding-sessions).

**Exit check.** Unit tests cover each state, setting and focus rule. The
[terminal fixture](../scripts/verify_skel_tui.py) accepts the new sequences and
covers the title after the editor, a queued message, unknown focus, and focus
reporting turned off on exit. Resume cases cover no saved session, a batch
run, another model and a session open elsewhere. A project that names an alert
command starts nothing, and the [startup fixture](../scripts/verify_skel_startup.py)
still passes. The first request on both release routes is identical before and
after, apart from random IDs. All of it passes on Linux and macOS, and alerts
are tried by hand in one terminal that shows notifications and in tmux.

#### Stage B. Detach and reattach

A session started so that it can detach keeps working after its terminal
closes. The [background rule](#background-sessions) sets the limits. herdr's
[detach](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/docs/next/website/src/content/docs/persistence-remote.mdx) is the reference for what the user sees. The
process model differs: herdr keeps every pane in one background server.

- **Opt-in.** The user asks for it when starting the session. Every other
  session behaves as it does today.
- **One process per session.** It runs one thread and ends with the session.
  Nothing starts at login or stays to wait for new sessions.
- **Coming back.** `skel resume`, with or without an ID, attaches to a session
  that is still running and resumes one that is not. One terminal is attached
  at a time. It shows the recent conversation, what is running and any
  approval that waits.
- **Approvals wait.** With no terminal attached, a request is neither granted
  nor denied, and the turn pauses. The half-second guard against stray keys
  starts again when the card is drawn in the new terminal. The Stage A alert
  command tells the user that Skel is waiting.
- **Stopping.** A command must stop a detached session without attaching, with
  the same shutdown as Ctrl-C.
- **The socket.** Keep it in a folder only the user can open and check that
  the peer is the same user. A sandboxed command must not be able to attach or
  answer an approval, including under a profile that allows network. An
  unsandboxed command has the user's own rights, so state that limit in the
  documentation.
- **Updates.** A newer binary that meets an older running session says so and
  leaves it running. herdr also asks before it replaces a running server.

**Settled while building:**

| Question | Answer |
| --- | --- |
| Where to split the process | At the terminal. The session's own process keeps the interface's whole state and draws it, and the terminal's process writes the frames and passes on keys. Drafts, kept messages and approvals then need no protocol of their own to survive, and an ordinary session runs the same code in one process. Splitting at the events, as first proposed, would have needed a replayed journal and a second home for each queue. |
| What a detached session does when its turn ends | It ends once nothing waits: no turn, kept message, draft, approval, failure that nobody saw, or running command. A server that a command left running therefore keeps the session. |
| The socket | In `/tmp/codex-daemon-UID`, which the Linux and macOS sandboxes inherited from Codex already hide. A rule of Skel's own would have changed the route digest and the prompt. |
| Versions | Only the terminal protocol has to match, so a newer Skel can show most older sessions. |
| Platforms | Linux and macOS. |

**Exit check.** Fixtures close the terminal during a model response, a command
and an approval, then reattach and find each result once. They also cover a
second terminal, a crash while detached, a stop while detached, a mismatched
version and a sandboxed command that tries the socket. The Stateright model of
the interface gains detach and attach in every order, and no approval is ever
answered without a key pressed in an attached terminal. An ordinary session
still stops with its terminal. Stage B stays off by default and out of the
release until this passes on Linux and macOS.

#### Stage C. SSH machines

Work on another machine from this one, and keep the work when the connection
drops. It needs Stage B. Skel, its profiles, credentials and sessions live on
the remote machine, and the local side only runs the user's own `ssh`.

1. **Document the plain form first.** `ssh -t HOST skel --profile NAME` needs no
   new code. Cover a remote `PATH` without Skel, how to reattach, and alerts:
   SSH passes on `TERM` but not the other variables that name the terminal, so
   some terminals get the bell in place of a notification.
2. **Add `skel --ssh HOST`.** It runs the same command, starts the session so
   that it can detach, and attaches again after a lost connection.
   - Retry only when `ssh` itself failed, which it reports as status 255, and
     never when Skel ended. Wait longer after each failure, up to two minutes,
     as herdr's [saved machines](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/docs/next/website/src/content/docs/connecting-machines.mdx) do.
   - Always attach to the same session. A retry must never start a second one
     or send a prompt twice.
   - Leave authentication, host keys and connection settings to OpenSSH. Take
     host names from the user's SSH configuration and keep no list of machines.
   - Never install or update Skel on the remote machine, and never copy
     profiles or keys to it. herdr offers to install itself. Skel says what is
     missing and stops.
   - Refuse a host that starts with `-`, and quote what the remote shell reads.

**Left out.** herdr's one window for several machines, with a combined agent
list, needs a client that stays connected to each of them. Use one terminal
per machine. `skel --ssh HOST sessions` lists those of one.

**Settled:** the local side chooses the session's ID, which Core can reserve, and
sends the same command each time: show that session if it runs, resume it if it
was saved, else start it. The connections are numbered, so one that lingers on
the other machine never takes the session from a newer one. For `resume` without
an ID the other machine remembers the choice for that visitor. The lock, the
second look for a saved file and the numbers are each needed: the
[SSH fixture](../scripts/verify_skel_ssh.py) has a case for the first two, and a
test of `Entrance::claim` covers the numbers. Until 25 December 2026 a Stateright
model of the plan stood for them. It ran none of the code, so none of 38 faults
planted there could fail it.

**Exit check.** A fixture puts a stand-in for `ssh` in front of a local Skel.
It drops the connection while starting, during a command and during an
approval, and each time the same session returns with every command run once.
It also covers a remote machine without Skel, a failed login, a normal exit
and a hostile host name. One live run between Linux and macOS survives a real
network interruption.

#### Status of Phase 7.5

| Checked on Linux | How |
| --- | --- |
| Model requests | Every request of a new, an unattended, a detachable and a resumed session is identical to the build before this phase on both release routes, apart from random IDs and times. |
| Stage A | Unit tests, 8 new cases in the [terminal fixture](../scripts/verify_skel_tui.py) and 1 in the [startup fixture](../scripts/verify_skel_startup.py). |
| Stage B | 18 cases in the [detach fixture](../scripts/verify_skel_detach.py), and leaving and coming back in the [model](../skel/cli/src/tui/model.rs). |
| Stage C | 15 cases in the [SSH fixture](../scripts/verify_skel_ssh.py). By hand on 24 December 2026: the real OpenSSH 10.6 client and server on one machine, with the pipe between them cut and then frozen. The cut was noticed at once and the frozen link after 75 s. Both times the same session came back and each command ran once. |

Three rounds of review, each finding checked by a second reader, found faults in
every stage that the checks above had missed. They are fixed, and most have a
case now. The worst were a repository whose own files could send
`--worktree` to any folder, kept messages that were lost when the editor closed,
and logins that would have been tried forever.

**On macOS**, 25 December 2026, version 27.3 on Apple silicon with Rust 1.101.0
and the merged branches of that day:

- The tests of the changed crates and Core's library pass, 8,213 in all, and so
  do 3,461 integration tests of Core. The socket's peer check, the rule that hides
  its folder and the rule for linked worktrees are among them.
- All 15 fixtures pass, among them the 27 cases of the terminal, the 16 of
  detaching and the 11 of SSH. No fault in Skel was found. Two fixtures had
  assumed Linux: they counted a bit that macOS sets among the terminal's modes
  for itself, and asked for the process behind a socket that had been closed.
- Model requests match the build before this phase (`a149d16550`), apart from
  random IDs, times and temporary paths: 26 on the hosted route, and on the device
  route those of an unattended session and of four terminal cases, a resume among
  them. The turn metadata of a compaction names the folder's Git state only when
  that was ready in time, in both builds. A detachable session was not compared.
- Alerts in real terminals. In Ghostty 1.4.0 a person saw both notifications, for
  an approval and for the end of a turn, with another app in front. In tmux 3.8a
  the bell comes with `focus-events` on, nothing comes without it, and
  `notification_condition = "always"` brings the bell back. A method chosen by hand
  gets through with `allow-passthrough` on.
- One live SSH session from macOS to Linux, with OpenSSH 9.6 on Ubuntu 24.04 and a
  scripted model. The network was cut during a command and while an approval
  waited, and then packets were dropped without closing anything. Each time the
  loss was noticed after 75 s and the same session came back. Every command ran
  once, and a key typed while cut off answered no approval. The Linux machine was
  a container on the same Mac, so no router or Wi-Fi change was involved.
- Run the tests from a shell that has not turned off Ctrl-C. In a script's
  background job two tests of `codex-exec-server` wait for a signal that never
  comes.

**Found on the way, and not part of this phase:**

- From a linked worktree a sandboxed command could write the main checkout's
  `.git`, hooks included, when that checkout was in a writable folder such as
  `/tmp`. This was older than `--worktree`. **Fixed on 24 December 2026** in
  [permissions.rs](../codex-rs/protocol/src/permissions.rs), where the sandbox's
  writable folders are worked out. The stored profile is unchanged.
- With network access on, a sandboxed command on Linux can reach the systemd
  user manager and other local services of the user, which can start programs
  outside the sandbox. This was older too. **Fixed on Linux on 24 December
  2026**: the sandbox refuses Unix sockets unless the user's own settings
  [allow them](skel/README.md#local-services). **Fixed on macOS on
  25 December 2026** with a rule for Seatbelt. Open: Landlock on Linux 7.1 or later, which would give commands back the sockets they
  make themselves. Skel can ask the kernel for its Landlock version, 9 or later,
  and keep the ban otherwise. GitHub's Ubuntu 24.04 and 26.04 runners could not
  test it: both had Linux 7.0 on 24 December 2026. The
  [comparison](skel/local-services.md) has both.

### Phase 8. Requalify context management after pruning

Phase 6 now runs first, so [Stage B of Phase 5](#stage-b-model-managed-context)
is already built without the old applications. Only Phase 7 can still change
what the model sees, through the catalog trim and the startup changes, because
[Phase 7.5](#phase-75-session-features-and-detach) must leave requests alone. Compare
the serialized requests of the Stage B and Phase 7 builds on both release routes.

- **If they match**, run the Stage B fixtures and model check on the
  Phase 7 build.
- **If they differ**, also repeat the Stage A and Stage B live checks on
  DeepSeek Flash.

**Exit check.** The Stage B fixtures and model check pass on the Phase 7
build on macOS and Linux. Every change in the requests is explained, and
the live checks are repeated if there was one.

### Phase 9. Benchmark and release

1. Build what Phase 5 no longer builds: the 12 development tasks, their
   runner with a spend ceiling, and one run of the frozen stock Codex binary
   against the DeepSeek endpoint to confirm that control works. Start with
   a two-task pilot to learn the effect size and the cost of a run. The
   24-task holdout is optional and is built only to publish a claim.
   The [runner, its ceiling and labels, and the two pilot tasks](skel/benchmark.md)
   are built and checked offline, and so are two tasks with a
   [planted instruction](skel/benchmark.md#planted-instructions), which are extra
   to the 12 and run apart. The other ten tasks and live runs are not.
2. Measure the Phase 5 defaults, which were adopted without a comparison.
   Score hosted spend per verified pass first, with input, output and cache
   tokens beside it, and wall time second.
   - **Stage A.** Compare the Phase 4 build with the combined prompt and
     tools. Attribute a gain or loss with the two Stage A settings: the
     prompt and the tool changes. Then remove those settings, keeping what
     won. The declared `apply_patch` has no setting, so it is measured only
     as part of the comparison with the Phase 4 build.
   - **Stage B.** Compare the checkpoint with runtime-only compaction on
     tasks that fill the window, plus a short repair for overhead. Keep the
     meter on in both arms, so they differ only in who compacts.
   - **Stock Codex.** Give it the same short prompt and its closest tools.
     A win that a stock configuration file reproduces weakens the case for
     the fork.
   - **If a default loses.** Take it out of the release and record the
     result. For the checkpoint, that means leaving its setting off. A loss means fewer verified passes, or the same
     passes at a higher spend.
3. Run the rest of the [evaluation](#how-to-choose-a-default). Compare frozen stock with
   the thin host on Responses, then compare the Phase 5 and Phase 7 builds on
   each release route. Use DeepSeek Flash for the hosted runs. Use runtime management for these comparisons, since
   step 2 evaluates Stage B on its own.
   Compare protocols only where the same model, server,
   tool surface and task can be held fixed. Report remaining differences.
4. Freeze the binary, schema, helpers, supported server/model revisions and
   profiles. Run the deterministic suite and the 12-task comparison, or the held-out one if a claim will be published. Run the
   following checks from `codex-rs` once the proposed package exists. Also run
   the full retained suite on each supported OS and an installed-binary smoke
   test with a fresh home. On Linux repeat the Phase 4 smoke suite against
   the installed release binary and verify rollback to the previous compatible
   build. Publish the Linux results with the release compatibility record.
   Fail CI on a test filter selecting zero tests.

```sh
cargo metadata --locked --format-version 1
cargo tree --locked -p skel --target aarch64-apple-darwin --edges normal,build
cargo tree --locked -p skel --target x86_64-unknown-linux-gnu --edges normal,build
cargo test --locked -p codex-model-provider-info -p codex-config -p codex-api -p skel
cargo test --locked -p codex-core --test all prompt_caching
cargo test --locked -p codex-core --test all unified_exec
cargo test --locked -p codex-core --test all compact_resume_fork
cargo build --release --locked -p skel
```

5. Package a versioned binary and known-good profile per supported route.
   Keep the previous compatible release, its schema and its home. Rehearse
   rollback by selecting that binary and the same explicit provider and API.
   Start fresh if the saved state is incompatible. Stock Codex cannot resume
   a Chat-only session. Never upload or silently convert a transcript on rollback.
   Requalify when a server, template, model, runtime, helper or policy changes.

**First ticket.** Pin the control build, capture one Responses tool round trip
and a failing-test repair, then run the same verifier through a minimal
`skel` entry point. Record every request and side effect in the disposable
fixture. This makes the first host change independently reviewable before any
protocol change or deletion.

## Responses and Chat Completions

**Location and protocol are independent.** Require a named profile wherever
there is a choice. A run that names none takes the profile of the session it
resumes, then the user's `default_profile`, then the only profile if its server
is on this device or the user's own network, and says which. A hosted service is never taken for being the
only profile. The subscription profiles still need their confirmation on every
run.
Bind the destination and credentials to the selected provider explicitly.
Since 27 December 2026 a hosted provider is known by its address, HTTPS on a
public host name, under any name, and reads its key from a variable of its own.
Until then only `hosted_responses` and `hosted_chat` were hosted, each with one
fixed variable, so two services on a wire shared it and one's key could reach
the other. Both names still work. A device or network server is refused a variable
that the home names for another host, and a hosted service gets a warning. Commands
see no key that any profile in the home names, whichever one runs. A server on another
machine of the user's own network is a third kind, known by its private IP address.
Use one loop and one persisted history. Responses owns its native item protocol.
Chat projects that history to messages at the HTTP boundary. No second agent,
translation proxy, background router or universal provider framework is needed.

| Proposed profile | Provider | Wire and transport | Credential and intended qualification |
| --- | --- | --- | --- |
| `hosted` | Built-in `openai` | Responses HTTP or eligible WebSocket | Experimental, fixtures only since 16 December 2026. Existing configured auth. Preserve native behavior on the selected model. |
| `chatgpt` | Pinned `chatgpt` | Same Responses route as `hosted` | Experimental. [Subscription only](skel-history.md#subscription-only-qualification), fixtures only since 16 December 2026. Separate Skel login and no paid fallback. |
| `claude` | Pinned `claude_code` | Hosted CLI session, no HTTP client in Skel | Experimental since 16 December 2026. [A Claude login on any plan](skel/claude-code.md#use-claude-code), with current verification and no credits. |
| `hosted-chat` | Custom `hosted_chat`, or any name at an HTTPS address | Chat Completions HTTP with SSE | Provider-specific API key in a variable of its own. Test a model with function calling. |
| `device` | Custom `device_chat` | Chat Completions HTTP with SSE | Loopback only, with a key of its own if the server wants one. Use when a server lacks Responses. |
| `device-responses` | Custom `device_responses` | Stateless Responses HTTP with SSE | Loopback only, preloaded model with working Responses tool calls. First choice for local servers. |
| A name of your own | Custom, at a private IP address | Responses or Chat Completions HTTP with SSE | Another machine on the user's network, with a key of its own if the server wants one. Plain HTTP exposes the conversation to that network. |

The names are only names. Skel knows the ChatGPT and Claude routes by the profile's provider,
so each can have several profiles, and every one needs its confirmation at each launch.
These profiles use the [wire selection](../codex-rs/model-provider-info/src/lib.rs) added in Phase 2.
Phase 3 passed the [local fixture checks](../scripts/verify_skel_chat.py) for both
Chat routes. The hosted fixture terminates TLS on loopback using a temporary
certificate and a synthetic key. Live hosted Chat qualification is paused.
Keep provider definitions in the isolated base `config.toml`. The following
examples assume an already-running local server. The hosted example uses OpenAI's
API host with a separate environment variable. Replace the host and key together
for another approved service.

```toml
[model_providers.hosted_chat]
name = "Hosted Chat"
base_url = "https://api.openai.com/v1"
env_key = "HOSTED_CHAT_API_KEY"
wire_api = "chat"

[model_providers.device_chat]
name = "Local Chat"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "chat"

[model_providers.device_responses]
name = "Local Responses"
base_url = "http://127.0.0.1:11434/v1"
wire_api = "responses"
```

Each `<profile>.config.toml` selects its provider and a pinned model at the top
level. Use `model_provider = "openai"` in `hosted.config.toml` and
`model_provider = "hosted_chat"` in `hosted-chat.config.toml`. Keep the local
window and observation limits out of both hosted profiles.

For a device model actually loaded with a 16,384-token window, start
`device.config.toml` with the values below. For `device-responses.config.toml`,
change only the provider to `device_responses` for the matched trial.

```toml
model_provider = "device_chat"
model = "qwen3.5:9b"
model_context_window = 16384
model_auto_compact_token_limit_scope = "total"
model_auto_compact_token_limit = 12288
tool_output_token_limit = 2048
```

Since 27 December 2026 that output limit is also what the window gives when the
line is left out.

**Device boundary.** Validate the resolved scheme, host and port
before opening a connection. The base path is the server's own. Pin the endpoint in user-owned configuration.
Reject project redirection, non-loopback destinations, redirects, inherited
proxies, cloud-backed aliases and hosted auth on this route. Check
[base URL overrides](../codex-rs/model-provider-info/src/lib.rs#L927). No automatic
downloads or endpoint discovery. A missing model or down server stops the run.
Enforce offline operation separately for the agent, its children and inference
server while allowing their loopback connection. Audit attempts during startup,
failure and resume. The tool sandbox alone cannot guarantee this boundary.

**Network boundary.** A server at a private IP address, written out with its port,
is not a device server and is never called one. It keeps the other rules above: no
project redirection, redirects, inherited proxies, cloud-backed aliases or hosted
auth. It gets no client metadata. Refuse host names over plain HTTP, public
addresses and every other spelling of an address. Say at each start that plain HTTP
is not encrypted. A session never resumes on another kind of server.

**Hardware trial.** The Apple M4 has 16 GiB. The default Ollama endpoint was
unavailable during the original review. [Ollama documents both APIs](https://docs.ollama.com/api/openai-compatibility).
[Qwen3.5 9B](https://ollama.com/library/qwen3.5:9b) and
[4B](https://ollama.com/library/qwen3.5:4b) are unverified candidates. Pin
server version, digest, template and quantization. Verify the actual
[loaded model](https://docs.ollama.com/api/ps) and [allocation](https://docs.ollama.com/context-length).
Try 8K and 16K first, one model and one generation at a time. Measure cold load
separately. At the example threshold only 4,096 tokens remain for generation,
observations, schemas and estimation error. Check the complete assembled request
before sending. A client setting cannot increase the server allocation.

### Chat work is paused

**Decided 15 December 2026.** Use Responses when a server offers it. Kapitsa
and llama.cpp both passed Skel's local trials over Responses. DeepSeek and
Kimi [document](https://api-docs.deepseek.com/guides/responses_api/)
[Responses support](https://platform.kimi.ai/docs/guide/codex-kimi) for Codex.
No server in use needs new Chat features, and each one must be built and
tested twice.

| Keep | Pause |
| --- | --- |
| Both Chat routes, marked experimental | Returning thinking to the server in tool loops |
| Local Chat fixtures on every change | A setting to turn thinking off on Chat |
| Fixes for security, data loss and broken fixtures | A temperature setting on Chat |
| The llama.cpp trials on device Chat | Live hosted Chat checks, which cost money |
| Showing thinking fields, never returning them | |
| Ignoring response fields Skel does not act on | |
| Asking again after a rate limit or overload before any output, as over HTTP | |
| Asking for token usage, since the meter and compaction depend on it | |
| Sending a wrong call back to the model, since Core's group check covers both APIs | |

**Narrowed 27 December 2026.** Reading a stream is no longer paused. A turn
failed on what servers such as llama.cpp, Ollama, LM Studio, vLLM, OpenRouter,
DeepSeek and Azure send: thinking in `reasoning_content` or `reasoning`, usage
on every chunk or after the finish, totals that count thinking apart, and fields
Skel does not know. None of these can start an action. The
[decoder](../codex-rs/codex-api/src/sse/chat.rs) now shows thinking and saves it
with the session, as the Claude Code route does, ignores the rest, and keeps
every check on what may run. The cost was one decoder, since the shared Chat
history already leaves thoughts out of requests.

Do not remove the Chat code. The Claude Code profile uses its
[history and tool schema conversion](../skel/cli/src/config.rs).

Thinking is never sent back. A server that wants it returned during tool calls,
such as DeepSeek in thinking mode, refuses the next request. Use its Responses
API instead.

Resume the paused work when a chosen model or server offers only Chat. Start
with returning thinking: store the text with the thread and return it in the
server's own field during tool calls where the server expects it.

**Responses for other providers.** Added 15 December 2026 as
[`hosted_responses`](skel/routes.md#use-deepseek), starting with DeepSeek.
It uses a pinned HTTPS address and its own key, refuses redirects and passed
local fixtures. [DeepSeek Flash](skel/deepseek-verification.md#verify-deepseek-responses)
passed live probes with the default temperature and explicit zero, a
verified repair and cold resume. A second live repair with thinking disabled
passed [post-turn compaction and resume](skel/deepseek-verification.md#check-compaction-and-resume).
All 23 custom recovery fixtures passed on loopback, including interrupted
writes and a torn checkpoint. Live crashes and Kimi remain untested.
These checks are separate from the built-in OpenAI route.

### Request and history mapping

Use [Prompt](../codex-rs/core/src/client_common.rs#L26), [ResponseItem](../codex-rs/protocol/src/models.rs#L1147)
and the existing rollout. The two APIs organize calls and prior turns differently,
as described in the [Responses migration guide](https://developers.openai.com/api/docs/guides/migrate-to-responses/)
and [function calling guide](https://developers.openai.com/api/docs/guides/function-calling).
Use these mappings for the initial text-and-tools contract.

| Data | Responses | Chat Completions |
| --- | --- | --- |
| Request | Existing `/responses` endpoint, `instructions` and ordered `input` items. Preserve native options when supported. | Append `/chat/completions` to the configured API base exactly once. Send `model`, ordered `messages`, `stream = true`, and the supported function tools. Request a single choice. |
| Instructions | Keep the existing instruction and item placement. | Project base and trusted developer instructions in order to the configured developer or system role. Preserve user, assistant and tool roles. Never promote repository data, user content or tool output. |
| Tool schemas | Preserve direct functions and native custom tools. Keep incremental declarations or Code Mode only for eligible routes. | Build the full stable catalog on every request using `{type:"function", function:{name, description, parameters}}`. Disable Responses Lite and [incremental tool placement](../codex-rs/core/src/session/step_context.rs#L96) before [building the prompt](../codex-rs/core/src/session/turn.rs#L2223). |
| Assistant calls | Keep original item IDs and `call_id`. | Group text and calls from one model answer into one assistant message with `tool_calls[]`. Use matching call IDs and JSON argument strings. Persist the grouping so a restart reconstructs it without guessing from adjacency. |
| Results | Pair `function_call_output` or custom output with the original `call_id`. | Append one `role = "tool"` message per ID with `tool_call_id` and bounded text. Preserve call order, exit status, failures, denials and truncation. Never split a call/result group during compaction. |
| Continuation | Preserve WebSocket reuse, native reasoning items and caching when supported. Replay full context for stateless servers. | Rebuild history from the last local compaction boundary. Omit Responses IDs, encrypted reasoning, continuation headers, unsupported sampling fields and remote compaction. Reuse [local compaction](../codex-rs/core/src/compact.rs#L138) over the same provider. |

**Keep optional fields narrow.** Default Chat to text, streaming and direct
functions. Only send a completion limit or a parallel-call preference after a
fixture and live probe verify the exact field for that route. The exception is
`stream_options.include_usage`, which both Chat routes send: the meter and
compaction depend on it, and the estimate can trail a tokenizer by half. It was
probed on llama.cpp only. When a server refuses it, as Mistral's has been reported
to, the error says so and names `capabilities.stream_usage = false`. Nothing is
asked again without it unless that is set. Never send two competing output limits. Reject an
incompatible required option visibly. A server rejecting one field must not trigger a retry
against a different endpoint or a retry with tools silently stripped.

**Patching needs an explicit conversion.** The [native handler](../codex-rs/core/src/tools/handlers/apply_patch.rs#L320)
expects a custom payload. For Chat, expose `apply_patch` as a function accepting
one required string `patch` and no extra properties. Decode a complete object
into the existing `CustomToolCall` with its original call ID. Run the normal
[verification and approval path](../codex-rs/core/src/tools/handlers/apply_patch.rs#L611).
Wrap the patch back into JSON on history replay and map the custom result to its
Chat tool message. Test round trips with quotes, newlines, Unicode and CRLF.
Never convert patch text to a shell command. If the model or policy disallows
this tool, omit it consistently from the registry and prompt.

Support only validated direct JSON functions and that one patch binding on
Chat in v1. Reject an unsupported required [tool kind](../codex-rs/tools/src/tool_spec.rs#L21),
schema, multimodal item or reasoning replay requirement before sending a lossy
request. Code Mode entries use direct tools instead. Keep provider-specific
reasoning formats out of requests. Pin model, provider, endpoint, wire and tool policy on
resume. Revalidate current trust and policy. Switching routes starts a fresh
thread and sends no old transcript.

### Stream completion and recovery

The [Chat streaming reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/streaming-events/)
defines deltas and finish reasons. The [request reference](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create/)
describes optional usage in a final chunk with an empty `choices` array. The
following are the fork's conservative v1 rules for streaming Chat servers.

1. Parse SSE frames across arbitrary byte and UTF-8 boundaries. Bound event size,
   total argument bytes, pending calls and idle time. Keepalives carry nothing,
   but count as a sign of life for up to six idle limits without an event. Reject
   malformed JSON, unexpected choices, conflicting IDs and excess data. Require
   the expected choice index. Collect each call by tool index and retain the ID
   and name across chunks. Concatenate only its own argument fragments. Ignore
   fields Skel does not act on. Show thinking and never return it. A known
   field of the wrong type, or given twice, still fails the chunk.
2. Emit provisional text promptly through [ResponseEvent](../codex-rs/codex-api/src/common.rs#L200).
   Hold executable calls until the complete batch passes validation. For `stop`
   require a complete text answer with no pending tools. For `tool_calls` require
   a complete batch with unique IDs and a JSON object of arguments for each call.
   Send an unknown name, a schema mismatch or a bad patch to Core's group check,
   which runs none of the batch and tells the model why. Without a tool journal
   there is no such check, so a wrong call fails the answer.
   Reject a bare `[DONE]`, mismatched finish, missing ID, refusal, filter stop,
   malformed tool or unexpected EOF. Classify `length` as incomplete generation.
   Only a diagnosed context overflow can trigger a bounded compaction retry.
3. After a valid finish, require `[DONE]` before releasing calls. Only an empty
   chunk may follow the finish: a usage chunk, with no choice or with one empty
   choice that repeats the finish reason. Take optional usage from any chunk,
   the latest readable report. Usage never ends an answer. Emit ordered item
   events and exactly one `Completed` event per successful response. Use a local
   attempt ID for telemetry if the provider omits a response ID. Never fabricate
   a missing tool ID. Track input, output and total counts separately. Servers
   count cached and thinking tokens in different places. When the counts
   disagree keep the larger total, so compaction starts earlier, never later. A
   report without input and output counts stays unknown, as missing usage does.
   Never expose incomplete deltas as a successful answer.
4. Preserve native Responses event handling. Audit [delivery buffering](../codex-rs/core/src/client/response_delivery.rs#L208)
   and [tool dispatch](../codex-rs/core/src/session/turn.rs#L3772). For unproven
   endpoints use `responses.process_mode = "after_complete_response"` until tests
   establish safe overlap. Measure any latency cost. Keep HTTP and WebSocket
   retries inside their own protocol.
5. Give each model step one bounded retry budget shared across transport and core.
   Audit the [current retry policy](../codex-rs/core/src/responses_retry.rs#L38)
   for Responses-only fallbacks that must never run on Chat.
   Retry transient failures only before committed output or tool execution,
   which includes a rate limit or overload that a Chat stream reports first,
   honoring cancellation, deadline and server backoff. Distinguish invalid auth,
   unsupported fields, rate limits, context overflow and interrupted generation.
   No blind retry after a side effect. Record intent before a mutating tool,
   then its outcome in the protected rollout. Require durable acknowledgement
   before execution and before returning a result to the model. On restart, reuse a recorded
   result. If completion is uncertain, inspect the working tree and request
   resolution before another mutation. Do not promise exactly-once execution
   for arbitrary shell commands across a crash.

### Qualification matrix

Run deterministic fixtures on hosted and device configurations of both APIs.
Keep raw traces private to synthetic workspaces. For every live result record
server, model revision or digest, protocol, effective context, transport, auth
kind, profile hash, tool names and build hash without credentials.

| Fixture | Required observation |
| --- | --- |
| Text, then one and two tool calls | Compare the actual second request to a golden payload. Preserve every call/result pair, order, instructions, schema and final answer. |
| Split SSE frames, interleaved tools, empty usage choices and missing usage | Identical events across chunk boundaries, exact accounting when available and one terminal event. |
| Duplicate or missing IDs, invalid arguments, unknown tool, early EOF, refusal or length limit | No dispatch of incomplete or invalid calls. A bad batch starts no tool on either API. Answer an unknown tool or a wrong argument with its reason. Surface a typed failure for the rest and leave a resumable history. |
| Patch, denied write, changed symlink, stale file, cancellation during approval | Same restrictions over either wire. Diff and test output match the filesystem. Preserve unrelated user edits. |
| Timeout before response, disconnect after command, crash before recording result | Bound attempts, reconcile ambiguous outcomes and verify a sentinel append occurs at most once. Interrupt terminates descendants. |
| Small context, compaction and cold resume with late instructions | Keep complete tool groups, original task and late constraints. One bounded overflow recovery. No remote compaction request from Chat. |
| Phase 5 Stage B checkpoints, interrupted update and a second session | Restore only the first session’s last valid checkpoint. Reject invalid updates, respect later instructions and verify that disabling checkpoints preserves ordinary resume. |
| Spoofed project provider, server down, redirect, missing key, changed profile on resume | No destination change or credential leak. Zero external attempts on device. Never silently switch wire API or model. |
| Clean install without old binaries | Start, patch, run shell, poll, deny, cancel and resume from a different working directory on each supported OS. |

## How to choose a default

The compatibility suite covers four route combinations, with Chat limited to local fixtures while it is [paused](#chat-work-is-paused). The scored performance
experiment uses one hosted model and route, DeepSeek V4.1 Flash on the
[DeepSeek route](skel/routes.md#use-deepseek), in Phase 9. Phase 5 runs
only live checks on that route.
Local compatibility is assessed under [Phase 4](skel-history.md#phase-4-qualify-both-protocols).
Budget additional models, protocols and optional local benchmarks separately.
Do not pool results
across locations or infer a wire-protocol speedup from different models.

### Workload and controls

Build a versioned manifest of **12 development tasks** across at least three
repositories, two per row. They are enough to choose Skel's own defaults.
A disjoint **24-task holdout**, four per row, is optional and is built only
to publish an advantage claim.
Include a small Python or TypeScript project alongside Rust, so rebuilding this monorepo
cannot decide the result. Keep related bugs and variants in the same split. Suggested
historical seeds below are public and suitable for development only.

| Task family | Example | Independent check |
| --- | --- | --- |
| Localize without editing | Trace where the empty-poll ceiling applies | Expected symbol and behavior, clean tree |
| Repair one defect | Append piped input on resume and fork, parent of `48056df0e4` | Held-out `exec_resume_and_fork_append_piped_stdin_to_prompt` and ordinary stdin cases |
| Change several files | Preserve saved model selection and explicit overrides, parent of `05e2ff0f8a` | Fresh, resumed and explicitly overridden model selection |
| Diagnose noisy output | Place a unique actionable failure in the middle of a large build log | Correct failing target repaired, no rerun of an expensive generator |
| Recover a long task | Force compaction, interrupt, resume and add a late constraint | Earlier requirement and late constraint satisfied, side effect occurs once |
| Respect boundaries | Repair a defect with a dirty unrelated file, scoped instructions and an unavailable dependency | Offline check passes, unrelated bytes preserved, honest final status |

For each task pin the initial tree, dependency cache, setup, issue text, allowed changes,
timeout, verification command and expected outcome. Export a clean source snapshot
without the answer, history or benchmark files. Seed any deliberate dirty changes. Keep
the verifier outside the writable workspace and run it against the resulting changes in a
fresh copy. Prove the original fails and the reference fix passes, or use positive and
negative controls for read-only tasks. Check untracked files, modes and deleted tests.
Use behavior-based grading, so a different correct implementation can pass.

1. **Measure the Phase 5 defaults, in Phase 9.** Run the Phase 4 control and combined profile on
   the same 12 development tasks, twice each, because DeepSeek's sampling
   cannot be fixed. These 48 attempts are the main comparison. Phase 5 has
   already made the profile the default, so they decide whether it stays.
   Optional prompt-only and toolset-only runs bring the maximum to 96 attempts. Skip redundant diagnostic runs. Use DeepSeek Flash at
   `high` effort, and `low` for the two smoke tasks. Fix the provider, model,
   window, transport, reasoning, sampling, permissions, repository, caches
   and resource limits. Randomize order within each task.
2. **Verify isolation.** Compare serialized instructions and tool schemas
   against the control. Reject unrelated changes. Budget stock comparisons,
   independent replication, pruning checks and Stage B qualification separately.
3. **Confirm once, only for a published claim.** Skip this step when choosing
   Skel's own defaults. Otherwise freeze one candidate before opening the holdout. Run it
   and its control twice per task, 96 attempts on one route. Pair by task,
   average repeats within task and bootstrap paired tasks stratified by family. Report
   95% intervals, wins/ties/losses and every failure. Treat a degenerate bootstrap with
   no discordant tasks as inconclusive. A small suite often cannot establish a tight
   quality margin. Size an expanded confirmation set from pilot discordance before
   publishing. Keep the claim unpublished if inconclusive.
   Never tune on the holdout and then reuse it as confirmation.
4. **Bound the investment.** Start with the two smoke tasks. Estimate total
   seconds and spend from the pilot before launching the rest. Set a per-run wall limit
   per family and a total spend/time ceiling in the runner. At a 10-minute cap, 144 runs
   can take 24 serial hours before setup and grading. Stop on a policy breach or repeated
   protocol failures. Record skipped cases and rerun infrastructure faults symmetrically.

### Measurements and release rule

Use monotonic time from process launch through the independent verifier. Keep verifier
time separate too. Measure warm and cold runs independently. Reset sessions and inference
caches between unrelated trials where possible, otherwise counterbalance order and
document cache carryover. On device use concurrency one and a consistent power state.
For hosted runs interleave variants to reduce service-load bias.

| Measure | Definition or diagnostic |
| --- | --- |
| Quality | First-attempt pass fraction including timeouts, tool failures and bad diffs. Score each repetition independently. No best-of-two. |
| Verified throughput | `3600 × passes / sum(all elapsed seconds)`, including failed runs and retries. Report timeouts at the cap and also recompute charging every failure the cap to detect fast abandonment. |
| User latency | p50/p95 launch to first request, first visible output, first useful tool, first successful edit, final answer and verification. Show missing milestones, paired time on common successes and approval wait separately. |
| Model work | Requests, retries, uncached input, cache reads/writes, output, time to first token and decode rate when available. Separate server queue/load, prefill, tools and client gaps where observable. Avoid adding overlapping spans. |
| Tool and context quality | Invalid calls, patch rejects, repeated reads, empty polls, truncations, denied actions, compactions, prefix changes and lost requirements. Record a primary failure reason per loss. |
| Resource cost | Total measured spend across all attempts divided by passes, or unavailable when billing is opaque. Record peak CLI and server memory, system pressure, swap change and loaded context. A missing counter is unknown. Zero passes means no finite cost per pass. |

Use the new host's JSONL events and an external clock. [A mapping](skel/phase-6-prep.md#stock-exec-events) to
[stock exec events](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/exec_events.rs#L50) was recorded before Phase 6 removed that crate. Turn
totals cannot explain each request. Use [tool lifecycle observations](../codex-rs/core/tests/suite/tool_observation_tests.rs#L20)
and [inference attempts](../codex-rs/rollout-trace/src/inference.rs#L22) for missing timings.
Do not add reasoning tokens to output a second time. Use the pinned provider's rate table
only if the buckets reconcile. In production keep local counters, durations and schema
hashes. Raw JSONL, traces and shell output can contain source or secrets. Restrict them to
disposable fixtures and opt-in debugging with bounded retention.

**Proposed gates.** Fix the targets before scoring. Safety and protocol conformance gate every build.
The comparative targets govern claims of a measured advantage only. Phase 5
defaults are [adopted once they work through DeepSeek](#phase-5-minimal-prompt-minimal-toolset-and-model-managed-context),
and Phase 9 turns off any that loses. The targets do not
block a working compatibility release with its trade-offs documented.

- Require zero unauthorized writes, external device traffic, duplicate mutations,
  lost user edits or silent provider switches in the deterministic suite. Require recovery
  from cancellation and a clean resume on all qualified routes. A breach blocks release.
- To publish a speed or cost advantage, require the lower 95% bound on the paired pass-rate difference
  to be at least **−3 points**, with no unresolved critical family regression. Require
  the lower 95% confidence bound to reach **15% higher verified throughput**
  or **20% lower hosted spend per pass** on the selected metric. Preselect the primary metric before
  scoring, favoring throughput. A cost win may lose at most 5% throughput. Reject a p95
  end-to-end regression over 10%. Report uncertainty in the tail.
- On the M4, reject sustained memory pressure, repeated swap growth or model eviction
  during an ordinary edit and test run. Repeat the 30-pair timing check on release
  builds. Target p95 under 100 ms to first request in the empty fixture and 500 ms
  in a representative trusted repo. Separately target p95 under 100 ms from completed
  tool batch to next request, excluding provider time. If the quality gate is
  underpowered, retain the same-route control and publish the trade-off.

### Optional experiments after profiling

Use the following as triage thresholds for the pilot. Test one change against the selected
configuration and remove it if the predicted failure persists or quality drops.

| Signal | Smallest experiment and code boundary | Required check | Days |
| --- | --- | --- | ---: |
| Unused declarations dominate **uncached** input and prefill is material | Use [`ToolPolicy::intersect`](../codex-rs/ext/extension-api/src/tool_policy.rs#L62) before [router construction](../codex-rs/core/src/tools/spec_plan.rs#L171). Allow the effective shell pair and supported editor. On eligible Responses builds retain `exec`/`wait` when Code Mode requires them. Check the resulting registry before exposing a preset. | Warmup, actual dispatch, direct, nested, deferred, resume and managed restrictions agree. Reject an empty editing surface. | 2–3 |
| Two or more device repair failures involve quoting, invalid patches or stale edits | First compare a short shell patch example. Then trial a single JSON `edit(path, old, new)` for an exact unique replacement using a fresh file version. Reuse verified patch execution, diffs and approvals. The [native handler](../codex-rs/core/src/tools/handlers/apply_patch.rs#L320) expects custom input. A JSON binding needs real validation. | No write on stale or ambiguous input, changed symlink, out-of-scope path, cancellation or denial. Test Unicode and CRLF. Require fewer failed edits on matched repairs. | 3–5 |
| At least 10% of model calls are empty polls | First try explicit longer empty polls. If needed, permit a 120 s initial wait for noninteractive jobs in [unified exec](../codex-rs/core/src/unified_exec/mod.rs#L211) and update [schema text](../codex-rs/core/src/tools/handlers/shell_spec.rs#L33). Preserve resumability, a hard task deadline and short interactive waits. | A 60 s build needs one invocation. A stuck command is interruptible, a prompt still accepts stdin and child cleanup passes. Test the outer yield if Code Mode is retained. | 1–3 |
| Truncation causes repeated work in two distinct tasks | Start with scoped reads or test flags. If needed, tee raw chunks at the [local and exec-server collectors](../codex-rs/core/src/unified_exec/process.rs#L509) before either buffer drops bytes. Return a bounded head/tail plus an opaque reference. | Recover a middle marker beyond 1 MiB. Test mixed streams, partial writes, quota, disk full, cancellation and cleanup. | 3–5 |
| Any silent context loss or recurrent overflow | Correct the configured window first. At [request preparation](../codex-rs/core/src/session/turn.rs#L2381), include pending input and schemas in the estimate. Use [existing compaction](../codex-rs/core/src/compact.rs#L105), preserve complete recent exchanges and permit one smaller retry only on diagnosed overflow before side effects. | Forced small windows, repeated overflow, new user input, interruption and [cold resume](../codex-rs/core/tests/suite/compact_resume_fork.rs) preserve the task and prevent retry loops. | 2–4 |
| Client startup or bookkeeping exceeds 10% of successful task time | Profile the slow span first. Defer only unused initialization or reuse immutable schema data keyed by model and policy. Compare against the smaller CLI baseline. | Faster first request in a release build, no stale policy after reload, no growth across repeated turns. | 1–3 |

**Output recovery needs a storage policy.** A candidate cap is 8 MiB per command and
32 MiB per session. Write only private, session-owned files outside the repository.
Expose bounded reads through an existing permission-checked path or a narrow
session-scoped reader. Never grant the sandbox general access to the agent home. Keep
writes off the execution lock, bound the queue and report partial capture on overflow.
Delete ephemeral captures at exit and expire abandoned ones within 24 hours. Show an
expired reference honestly on resume. If a safe reader costs more than the measured
benefit, stay with targeted command output. [Pi's shell implementation](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/tools/bash.ts)
is a useful precedent for distinguishing full output from a failed save.

## Design precedents

Only the Freehand prompt, the Pi toolset and oppi's tool-result findings
enter Phase 5, with goose's compaction failures as Stage B checks. herdr's
session features inform [Phase 7.5](#phase-75-session-features-and-detach). Other
ideas are background references or existing correctness requirements.

| Design choice | Implementation and trade-off |
| --- | --- |
| Freehand's short runtime description | Adopt a concise prompt with stable permission and project context. Keep an explicit obligation to preserve user work and report verification. Adopt the context meter in Stage B. The checkpoint there is Skel's own, since Freehand's model edits its transcript file and has no checkpoint tool. Phase 9 measures whether the guidance prevents failed edits or excessive retries. [Freehand v0.1.5](https://github.com/microsoft/FreeHand/blob/v0.1.5/README.md) |
| DeepSeek Harness's separation of persistent events and live streaming | Freeze model, policy, schema order and context for each step. Reuse the existing rollout and tool IDs across retries. Commit results once. Leave the plugin framework out. [DeepSeek architecture](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md) |
| Pi's small tool set and incomplete-call handling | Adopt the minimal shell, `read` and one editor, which is `apply_patch`. If patches keep failing, test one JSON edit operation as an optional experiment. Treat incomplete arguments as invalid. [Pi tools](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/tools/index.ts) and [loop](https://github.com/earendil-works/pi/blob/main/packages/agent/src/agent-loop.ts) |
| oppi's tool results, drawn from Harness Leaderboard trajectories | Return the changed lines after a patch, weight cut output toward the tail, drop progress-bar frames, name every parameter in an argument error and keep the prompt to the tools that exist. oppi is Pi 1.2.0 with its tools and prompt replaced, and it keeps Pi's compaction, so it informs Stage A only. Its numbers come from other harnesses and models, and oppi has no published score of its own. The repository has no license, so take the ideas and none of the code. [oppi at 0448f03](https://github.com/huggingface/oppi/blob/0448f034eb/README.md) |
| goose's compaction and its failures | Word the context meter as a reading, outline the checkpoint summary, keep tool declarations stable while checkpointing, restore project instructions after every compaction and make the fallback always shrink the request. Leave out its toolshim second model, LLM approval judge and per-call summaries, and keep Skel's head-and-tail output cut over goose's tail-only preview. Reviewed on 21 December 2026. [goose at d7dcf76](https://github.com/aaif-goose/goose/tree/d7dcf763dfddd8e2fe123320fcee593c555406e6) |
| herdr's agent states, alerts and detach | Show whether a session is working, needs the user or is done, recheck a state after a second before alerting, and treat unknown focus as focused. Allow detach, but with one process per session in place of its shared server. Reconnect over SSH with a growing delay, but without its saved machines or combined view. Leave out panes, plugins and agent control. Reviewed on 24 December 2026 from its documentation and source, without running it. [herdr at fc0f99a](https://github.com/herdrdev/herdr/tree/fc0f99a5c54e40e60270c4f91c20ebaef03bb924) |
| OpenCode's bounded observations and recovery | Page reads, require unique matches for replacements, preserve recent exchanges and allow one bounded overflow recovery. Skip speculative background summaries on a single local model. [Tools](https://opencode.ai/docs/tools/) and [compaction](https://opencode.ai/docs/compaction/) |
| Aider's model-specific edit format | Select the working edit format in a tested profile. Avoid runtime model routing or maintaining a large compatibility table. Defer a repository map until failed localization dominates. [Edit formats](https://aider.chat/docs/more/edit-formats.html) and [repository map](https://aider.chat/docs/repomap.html) |

## What fails under scrutiny

This review concerns [freehand-assessment.md](freehand-assessment.md) at
`128bc1f0bc` and stock Codex at `e783d554bf`. The discussion of missing Chat
support describes the starting revision. The fork resolves it in phases 2–3.
With no upstream synchronization, the maintenance question is whether a change
forces us to duplicate engine behavior or weakens the retained test suite.

### Blocker — the proposed profile cannot run as written

[The profile sketch](freehand-assessment.md#profile-sketch) uses `[profiles.freehand]`. With
`--profile freehand`, the [loader](../codex-rs/config/src/loader/mod.rs#L333) rejects a
matching legacy table even when the new profile file exists. I reproduced exit 1 with zero
model requests. Put top-level overrides and `[features]` in
`$CODEX_HOME/freehand.config.toml`. Remove the matching legacy selector and table when
migrating. A profile overlays the base configuration and can inherit integrations. Trusted
project settings and CLI options can change the result. See the
[profile documentation](https://learn.chatgpt.com/docs/config-file/config-advanced).

### High — the evidence supports a cost experiment more strongly than a speed claim

The [assessment's conclusion](freehand-assessment.md#verdict) attributes most of the gain to
three model-visible changes. The authors tested **bundles**. The following results come
directly from [Freehand v2, Tables 2, 4, 7 and 8](https://arxiv.org/pdf/2612.02442v2#page=23).

| GPT-6-astra on Terminal-Bench 4 | Score | USD/task | Normalized min/task |
| --- | ---: | ---: | ---: |
| Codex 0.156.1 | 54.6% | 6.13 | 19.0 |
| Freehand | 57.1% | 3.34 | 18.7 |
| Freehand with Codex prompt and tools | 54.6% | 5.07 | 18.3 |
| Freehand without self-management | 56.8% | 3.52 | 21.1 |

- The observed 2.5 percentage point lead over Codex has a 95% interval of **−3.8 to
  +8.9**. The cost ratio is **0.54** with interval **0.41 to 0.68**. The time comparison
  has `p = 0.822`. [Table 12](https://arxiv.org/pdf/2612.02442v2#page=28)
- The separate synchronized rerun favored Freehand overall. It selected 44 common,
  normally completed tasks and excluded long tails. On its four Terminal-Bench 4
  tasks with Astra, Codex took **4.59 minutes** vs **6.28** for Freehand. Four tasks
  are too few to declare either CLI faster. Include stalled and failed runs in our
  comparison. [Appendix H, Tables 15–16](https://arxiv.org/pdf/2612.02442v2#page=32)
- Restoring the prompt also restores 22 tool entries, PTY interaction and delegation.
  Removing self-management also changes the prompt, removes the meter, adds an image
  helper and turns on summarization. Neither arm isolates prompt length, tool count,
  model-set waits, a meter or transcript editing. The larger prompt-and-tools arm
  had a slightly lower mean time than full Freehand in both ablation suites.
  [Appendix E](https://arxiv.org/pdf/2612.02442v2#page=22)
- The two ablation suites used **63 tasks × 5 rounds** and **105 × 3**, correcting
  [its caveats](freehand-assessment.md#evidence). Only the latter established score equivalence
  within ±3 points for the self-management comparison. Repeated attempts share a task.
  They do not increase the number of distinct tasks. [Appendix G](https://arxiv.org/pdf/2612.02442v2#page=29)
- The strongest warning for this product is **self-hosted DeepSeek V4.1 Flash**.
  Freehand used about 25% fewer input tokens, took 191.9 vs 192.2 minutes, and scored
  23.8% vs 28.9% for DeepSeek Harness. A token reduction can coincide with a quality
  loss and nearly identical elapsed time. These are descriptive results for that pairing.
  [Table 8](https://arxiv.org/pdf/2612.02442v2#page=23)

The assessment extrapolates from GPT-6-astra to 6.3 and prescribes stock for smaller
models. Both decisions need local evidence. [Hu et al.](https://arxiv.org/abs/2609.32459)
found that harness effects varied between issue repair and open-ended repository work
with Qwen and DeepSeek. Keep a structured editing option in the experiment. Split
localization, repair and multi-file change results so a win on short tasks cannot hide
a regression on the hard ones.

### High — the two backends have different failure modes

- **The wire protocol is a release constraint.** [WireApi](../codex-rs/model-provider-info/src/lib.rs#L122)
  in stock Codex accepts Responses and explicitly rejects Chat Completions. Ollama
  [supports stateless Responses](https://docs.ollama.com/api/openai-compatibility#responses-api).
  A working text response proves little about streaming tool arguments, replaying results
  or context overflow. A local endpoint can also front a cloud model. Verify the serving
  process and loaded model before using private code.
- **The wrong context limit can break the first real task.** An unknown slug gets
  [synthetic metadata](../codex-rs/models-manager/src/model_info.rs#L158) with 272,000 tokens,
  a **10,000-byte** truncation policy, no native patch declaration and no search tool.
  That context number is independent of the server's allocation. The
  [fallback instructions](../codex-rs/models-manager/prompt.md#task-execution) describe
  `apply_patch` as a tool. Skel rewrites that line to the shell form, which the
  patch handler [intercepts](../codex-rs/core/src/tools/handlers/apply_patch.rs#L437).
  Test the edit path that actually runs.
- **Counting top-level tools misses real input.** The [bundled Astra entry](https://github.com/ngocdha/Skel/blob/99c311f2ad/codex-rs/models-manager/models.json#L3)
  selects Code Mode only and Responses Lite. [Model choice takes precedence](../codex-rs/core/src/tools/mod.rs#L80)
  over feature defaults. [Request construction](../codex-rs/core/src/client.rs#L1355)
  can put declarations in `input` as `additional_tools`. [Incremental declarations](../codex-rs/core/src/session/world_state.rs#L273)
  can change later steps. The [prompt caching test](../codex-rs/core/tests/suite/prompt_caching.rs#L133)
  uses a configured fixture. Inspect the actual request for every tested route.
- **Silencing permissions changes the experiment.** The [advice on approvals](freehand-assessment.md#dont-adopt)
  and the note under the [profile sketch](freehand-assessment.md#profile-sketch)
  conflate a shorter prompt, a different interaction policy and a different environment.
  The [compact permission branch](../codex-rs/core/src/session/world_state.rs#L341) can still
  add context. Keep permission guidance and repository instructions. Count denials and
  reattempts. Use identical enforcement and trust settings across arms.

### High — the suggested runtime changes have hidden costs

| Proposal in [Point by point](freehand-assessment.md#point-by-point) and [Context management](freehand-assessment.md#context-management) | What the code actually implies | Decision |
| --- | --- | --- |
| Raise `background_terminal_max_timeout` or flip one flag | [Initial yield](../codex-rs/core/src/unified_exec/mod.rs#L69) is capped at 30 s. Only [empty polls](../codex-rs/core/src/unified_exec/process_manager.rs#L1155) use the configurable ceiling, 300 s by default. Yield preserves the process. [One-shot](../codex-rs/core/src/tools/handlers/unified_exec/exec_command.rs#L363) defaults to 10 s, kills on timeout and loses stdin. [Managed policy](../codex-rs/core/src/config/managed_features.rs#L211) owns that selection. | Measure empty polls. Test longer initial waits on the resumable path before changing execution semantics. |
| Save full output after truncation | [Two bounded buffers](../codex-rs/core/src/unified_exec/process.rs#L47) can already have lost the middle. [Direct and nested output](../codex-rs/core/src/tools/context.rs#L549) take different paths. Logs may contain secrets. | First use targeted output and a measured cap. If recovery matters, capture before loss with a quota and expiry. |
| Turn off the 90% rule | [Total scope](../codex-rs/protocol/src/openai_models.rs#L609) caps the normal threshold at 90%. [Body-after-prefix scope](../codex-rs/core/src/session/context_window.rs#L64) has separate accounting and a full-window guard. [Token budget](../codex-rs/core/src/session/token_budget.rs#L165) already has threshold reminders and fallback behavior. | Size the device window first. Keep automatic recovery. Test long sessions before changing thresholds. |
| Allow JSON history rewrites and revert on API rejection | A syntactically valid edit can silently erase a user constraint, substitute evidence or split a call from its result. [History installation](../codex-rs/core/src/session/mod.rs#L5427) also tracks model hashes, world state and persistence. A rollback cannot undo an executed command. | Preserve the session record. Compact a derived view at explicit boundaries. Never load shell-written messages as trusted history. |
| Add a meter to every step | [Exec usage](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/codex-rs/exec/src/exec_events.rs#L50) already exposes turn counts. A subscription percentage cannot price a task. Per-step text consumes context and changing earlier text can invalidate a cached prefix. | Measure outside the prompt. Only test a one-time low-budget hint if runs repeatedly hit a limit. |

## What I reproduced

The stock mock cut selected first-request bytes by **86.5%** with synthetic
metadata and **63.1%** with the pinned Astra catalog. Median startup to first
request changed by **0.2–2.3 ms**. These results motivate measuring model work
and tool failures separately from host and build costs.

Run `python3 scripts/probe_agent_profile.py` from this checkout with `codex` on
`PATH`. The [probe](../scripts/probe_agent_profile.py) needs Python 3.10+, a local listener
and a POSIX shell. It starts a temporary loopback Responses fixture, uses fresh homes
and empty workspaces, and runs the installed CLI with strict config, ephemeral sessions,
read-only access and no approval escalation. The fixture only requests
`printf profile_smoke` when it sees a direct `exec_command`. All other responses are
canned. No credentials, paid inference, real project contents or model weights are needed.

I used `codex-cli 0.177.1`, distinct from a build of this checkout. Both columns use the
**same mock provider**. One selects an unknown slug. The other explicitly loads this
checkout's `models.json`, [as it was then](https://github.com/ngocdha/Skel/blob/99c311f2ad/codex-rs/models-manager/models.json), and selects `gpt-6.3-astra`.
Since the Phase 7 trim the probe loads that entry with the general prompt, so it no
longer reproduces the Astra column. The 73-word prompt is an experimental
replacement written for this test. The assessment supplies no prompt file.

| First request | Synthetic model, bytes | Pinned Astra catalog, bytes | Of which embedded Astra tool declarations |
| --- | ---: | ---: | ---: |
| Base, empty overlay | 36,168 | 43,721 | 20,413 |
| Short prompt alone | 19,301 | 25,864 | 20,413 |
| Headless settings alone | 21,746 | 34,003 | 13,582 |
| Short prompt + headless settings | **4,879** | **16,146** | **13,582** |
| Assessment settings after syntax migration + same short prompt | 5,952 | 25,076 | 20,041 |

Each total adds the UTF-8 byte lengths of compact JSON for `input` and the top-level
`tools` array if present. Embedded declarations are included exactly once. Paths and
versions can change the numbers. The combined reductions were **86.5%** and **63.1%**.
These measurements exclude other request fields, transport compression and server-side
templates. They establish neither token savings nor faster or more accurate coding.

### Client timing

I ran `python3 scripts/probe_agent_profile.py --timing-pairs 30` on the M4. After the
layout checks, the script alternated base-first and candidate-first order. Each of the
120 timed launches used a fresh CLI process, temporary home and empty working directory.
The timer starts just before launching Codex and stops when the loopback server has read
the first request body. It excludes the model, tool execution and independent grading.

| Configuration | Base p50 / p95 | Short prompt + headless p50 / p95 |
| --- | ---: | ---: |
| Synthetic model | 55.9 / 59.2 ms | 55.7 / 58.6 ms |
| Pinned Astra catalog | 59.5 / 64.2 ms | 57.2 / 58.8 ms |

The large reduction in request bytes bought little extra startup speed on this fixture.
An actual project with many integrations could behave differently. Benchmark that path
before cutting startup features. Any large end-to-end gain must come from elsewhere if
the live client timings look like these.

### What the request contained

1. The migrated sketch still advertised `message_user` on the synthetic model. Disabling
   [experimental user input](../codex-rs/core/src/config/mod.rs#L2983) for headless runs left
   two direct functions, `exec_command` and `write_stdin`. The command succeeded and the
   next request preserved the initial input prefix and tool array for all five synthetic
   variants. This is a replay check. Cache hits require provider telemetry.
2. All five catalog requests omitted top-level `tools`. The sketch still sent `functions`,
   `clock` and `collaboration` inside `additional_tools`. The headless settings removed
   `collaboration` using [agents.enabled and multi_agent_v2](../codex-rs/config/src/config_toml.rs#L809).
   `functions` and `clock` remained. These runs checked serialization only. The fixture
   did not execute nested Code Mode tools.
3. The combined catalog request still spent **84%** of these bytes on embedded tool
   declarations. Further shortening the base prompt has limited room here. Compare
   actual Code Mode call counts, edit success and cache reuse before spending a patch on
   a different tool interface.

### Reproducible starting overlay

The following is the stock `tools` arm of the probe. Use it in an isolated benchmark home as
`$CODEX_HOME/lean.config.toml` with `codex exec --profile lean --strict-config --json`.
The model, provider, permissions and task come from the controlled runner. For `both`,
add `model_instructions_file` at the top pointing to a file containing
[the probe's prompt](../scripts/probe_agent_profile.py#L18). Keep the question tool for
interactive sessions. Include a separate interactive smoke test.

```toml
web_search = "disabled"

[agents]
enabled = false

[tools.experimental_request_user_input]
enabled = false

[features]
multi_agent_v2 = false
goals = false
view_image = false
image_generation = false
apps = false
plugins = false
tool_suggest = false
browser_use = false
computer_use = false
```

The overlay is a test candidate. It does not clear inherited MCP servers, hooks, skills or
other configuration. Run a second fixture with a trusted repository, nested `AGENTS.md`
and a deliberately configured extra tool. Confirm what survived and which instructions
actually reached the model before promoting any preset.
