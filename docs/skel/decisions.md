# Design decisions

What Skel holds to, and why. A dated entry was settled that day, and stands until another entry changes it.
What is planned is in the [plan](../skel-plan.md). The phases that these came from were dropped on
31 December 2026, and are [in the history](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md).

## What to keep

The [original control](baseline/README.md) had 181 workspace packages.
The [current graph](dependency-graph.txt) has 130, down from 183 with Skel and its
Claude Code transport. [Phase 6](phase-6.md) left 136, the terminal interface added one, and
[the cut of 26 December 2026](#keep-core-whole) took six.
[Native Chat](../codex-dependency-assessment.md#what-native-chat-costs) added
no Cargo dependencies. The Responses-only and dual-protocol Skel builds
reached the same 115 local and 826 external macOS packages with the same
features. Phase 3.5 added one workspace crate and no external macOS packages. Keep one engine and qualify each route separately in Phase 4.

| Existing entry point | macOS packages reached | Packages referenced across all targets and tests | Decision |
| --- | ---: | ---: | --- |
| `skel` | 116 | 129 | Use the [actual host](skel-members.tsv) as the product root. Linux reaches 117 local packages by manifest analysis. |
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
| New `skel/tui/` | The terminal interface, forked from Localix CLI, and drawn by the rules of its [design note](terminal-interface-design.md). It knows the engine only through its own events and requests, and depends on no workspace crate. Its state and drawing stay with the session. The terminal's side only relays, so a session can outlive it. |
| New `skel/events/` | What the engine tells an interface and is asked by it, and the [window's protocol](#desktop-window). Its only dependencies are `serde` and `serde_json`. |
| New `desktop/` | The [desktop window](#desktop-window), in a workspace of its own. `skel-events` is all it takes from Skel. |
| [Core API](../../codex-rs/core-api/src/lib.rs#L66) and [ThreadManager](../../codex-rs/core/src/thread_manager.rs#L1554) | Thread lifecycle, context, model turns, tool routing, verification events and rollouts. Use direct imports from core and protocol where the facade omits types. |
| [Model client](../../codex-rs/core/src/client.rs#L3016) and [codex-api](../../codex-rs/codex-api/src/endpoint/session.rs#L19) | Choose one wire API per session. Keep both HTTP clients in process and reuse transport, authentication and cancellation. |
| [Tool orchestrator](../../codex-rs/core/src/tools/orchestrator.rs#L44), executor and [helper dispatch](../../codex-rs/arg0/src/lib.rs#L110) | Authorize, sandbox, execute and capture results once for either protocol. Keep validated patches and resumable commands. |

**Skel's own crates are in `skel/`** since 29 December 2026. Every crate in `codex-rs/` is one of Codex's,
with Skel's changes, and stays where upstream has it, so that [security fixes](upstream.md) still
apply. All of them are one Cargo workspace, which is in `codex-rs/`.

Use `exec_command`, `wait_command` (today `write_stdin`), `apply_patch` and `read` as the
[shared toolset](minimal-tools-research.md) where supported.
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

[Phase 7.5](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-detach-and-reattach) builds it, and its
[SSH stage](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-c-ssh-machines) relies on it.

### Approvals, effort and finding sessions

**Decided on 25 December 2026**, after the
[inventory](tui-capability-inventory.md) of what the terminal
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
  [Phase 7.5](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-a-six-small-features).

### Read-only in the middle of a session

**Decided on 1 January 2027.** When you turn read-only on or off, each request keeps the tools that it had.
Before, `apply_patch`, `request_permissions`, the tools of MCP servers and the parameters that ask for approval
went away and came back. They stand at the start of a request, so the server read the whole conversation again
both times.

- **Core refuses each call instead**, by [a list of the tools that only read](../../skel/cli/src/tools.rs). A
  tool that nobody thought of is refused too. Core asks Skel right before a call starts, before it waits for a
  server and again before it sends one anything. So this also stops a call that the model made earlier.
- **Commands are held as before:** nowhere to write, no network, and no approval or rule that lets them out. A
  call that was still waiting when the mode was turned on doesn't run, and a yes to any question counts no more.
- **Skel asks about what already runs.** Nobody can take access away from a running command, and the model can
  act through one that only reads a pipe. So the mode is turned on first, and then the terminal interface names
  the commands that were started with more access and asks whether to stop them. One can be your server:
  the question opens with "No", and no answer means no. A command whose access Skel can't tell is named too.
- **No turn begins before the answer.** A message sent earlier waits in the queue. After a yes it also waits
  until the commands have ended, or were killed after two seconds. A turn that began under the question could
  use a command before you answer.
- **The model can't type into such a terminal**, whatever `write_stdin_approval` or an earlier approval says.
  When the model stops such a command, Skel ends it and sends no Ctrl+C, which a program could take as a key.
- **The model is told once**, at the end of the conversation, when the mode is turned on and when it is turned
  off.
- **A session that starts read-only doesn't offer these tools**, and starts no MCP server.

### Go on after a crash

**Decided on 28 December 2026.** A session whose last call lost its result was refused
for good, and its work with it. Now the resume records the missing result, as Pi's durable
harness does, and the session goes on.

- **Nothing runs twice.** Of the calls that can change something only the first without a
  result can have run, because each result is on disk before the next one begins. It is
  recorded as unknown, and the others as not finished. The
  [model of the journal](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) checks this for a crash at any point,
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

**The protocol** is [`window.rs`](../../skel/events/src/window.rs), which has its number.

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
[Team-seat and credit check](claude-code.md#never-spend-claude-credits) stays in the engine, and the person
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
phase 12 on macOS alone that day. Their size and memory are not measured yet. [The window's own page](desktop.md) has how to install, use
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
The code is [extensions.rs](../../skel/cli/src/extensions.rs), and
[Extensions](extensions.md) says how to use it and what it does not protect against.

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

[The window's page](desktop.md#panels) says how to add and write one. The code is
[panels.rs](../../skel/cli/src/panels.rs) in the engine and
[panel.rs](../../desktop/src/panel.rs) in the window.

### Skills

**Decided on 28 December 2026.** This reverses the choice to offer no skills, for those that the
person put into their home and [approved](#extensions). They are off by default. For a model they stay
off until [SkillsBench](testing.md#do-skills-help) shows that they help it.

| Rule | Why |
| --- | --- |
| The switch is `skills` under `[skel]`, in the person's own files. Without it no request changes. | A project must not bring instructions along. |
| A session has its skills as bytes in memory, from the approved copy. `read_skill` finds a file by its whole name in the skill and by nothing else. | There is no path to lead astray, no folder to walk and nothing to swap between the yes and the read. |
| The model is told the names and descriptions once, in at most 8 KB, as text that neither the person nor Skel wrote. | The prompt cache needs the same bytes for the whole session. After a compaction the list comes again, and a resumed session is told what changed. |
| A name is `a-z`, `0-9` and hyphens, and no tool's. A description is one line that can neither end the list nor hide a character. | Both are in the prompt before anybody wanted the skill. |
| Commands read and run the files in the folder that `unpack` makes, as a session starts and whenever the model reads `SKILL.md`. Skel runs none itself. | A script then has the sandbox and the approvals of any other command, so a skill needs no right. A resumed session knows the folder from before. |
| What draws nothing is a number in the question and for the model, unless the character before it uses it ([unseen.rs](../../codex-rs/codex-mcp/src/unseen.rs)). | A row of joiners can hold words that nobody saw. An emoji or a Persian word needs one. |
| `holds` is asked before each read and at each step. | What the person takes back is gone in the middle of a session, and the model is told not to follow it, after a compaction again. The tools stay as they are, for the cache. |
| An interface asks about one skill after the other, until a no. A yes that comes after the first request counts from the next session on. | Whoever copied forty skills can still work, and the list does not change under the model. |
| Skel writes no skill and approves none. | In SkillsBench, skills that models wrote made results worse. |

**What is reused.** Codex's parser of the header, and Core's record of what the model was told.
Codex's scanner of skill folders stays off, as nothing here walks one. Three of its fixes came over
all the same, because Skel links it ([changelog](../../CHANGELOG.md)). Goose's way to read a file in a folder
safely is not needed, since a session opens none.

[Skills](skills.md) says how to use them. The code is
[skills.rs](../../skel/cli/src/skills.rs).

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
| An interface asks about the servers that wait once it has asked about the skills, one at a time ([asks.rs](../../skel/cli/src/extensions/asks.rs)). A no ends those of its kind alone. A yes that comes after the first request counts from the next session on. | One rule and one order for both. A server that came later would change the start of each request. |
| No tool of a server in a session that starts read-only, an ephemeral or a remote one, and no call of one [while read-only is on](#read-only-in-the-middle-of-a-session). | Nobody knows what a tool changes, an ephemeral run records no call, and a server here would work on the wrong machine. |
| The sandbox is that of the session's commands, without the network. `network` and `unsandboxed` are rights that the person reads. | A server then gives the model nothing that a command would not, until somebody says so. |
| No word of `run`, no first line of a script and no folder of `PATH` may lead to where commands write. | Else a command could become the server, and have its network and its token. |
| A file elsewhere that one of these names is compared with what it was at the yes, before each start, unless only root can change it ([named.rs](../../skel/cli/src/extensions/named.rs)). | A command can still change it: with a grant, from another project, or by a hard link. What an interpreter loads by itself stays open. |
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

[MCP servers](mcp.md) says how to add one and what holds it. The code is
[mcp.rs](../../skel/cli/src/mcp.rs) and [serve.rs](../../skel/cli/src/mcp/serve.rs). Core's part hangs
on `mcp_tools_only` in its [config](../../codex-rs/core/src/config/mod.rs).

### Keep Core whole

**Decided on 16 December 2026, amended on 26 December and 1 January 2027.** Delete the applications
around `codex-core`, and keep Core and every crate it needs. The amendment deletes
features inside Core that Skel never runs, where nothing it keeps depends on them:
real-time voice, the review task, the tools and message board of several agents, and
parts of plugins, connectors and apps. The second amendment does the same for what only reaches a
program or service that Skel never uses: Code Mode's host and its tests, Amazon Bedrock and the
upload of feedback. The [changelog](../../CHANGELOG.md) lists them.

- **What a cut must leave as it was.** The requests to a model, saved sessions in both
  directions between builds, every key in `config.toml` and every feature name, the
  generated schemas, and a test for each behavior that stays.
- **What stays, though Skel does not use it.** The code that runs a tree of agents, most
  of the plugin and app code, and what sessions use of Code Mode. Sessions, Guardian, MCP,
  skills and hooks are built on them, so a cut there means rewriting Core. The OpenTelemetry
  exporter stays too, though nothing starts it.
- **Why the rest stays.** Removing 60 of Core's 78 direct workspace dependencies
  one at a time saves no packages. Deeper cuts mean rewriting Core, and upstream
  fixes are easier to port into a Core that stays close to the original.
- **Edits are still allowed.** Change Core to fix a bug or to do something an
  extension can't, such as replacing history at a checkpoint. Put new tools in
  `skel/cli` and register them the way [`read`](../../skel/cli/src/read.rs)
  is. List each Core edit in the changelog.
- **Core already differs from stock.** At `1961ac9ba0` Skel has added 1,635
  lines and removed 179 across 35 Core source files, not counting test files.
  These include Chat and the recovery fixes, and they stay.
- **The cost.** About 540,000 lines of Rust remain in `codex-rs/core`, tests included. Some are
  features that could affect a session. The
  [list of accepted features and tools](tools.md#features-and-tools)
  keeps those switched off, so keep that list strict.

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
| `chatgpt` | Pinned `chatgpt` | Same Responses route as `hosted` | Experimental. [Subscription only](../skel-history.md#subscription-only-qualification), fixtures only since 16 December 2026. Separate Skel login and no paid fallback. |
| `claude` | Pinned `claude_code` | Hosted CLI session, no HTTP client in Skel | Experimental since 16 December 2026. [A Claude login on any plan](claude-code.md#use-claude-code), with current verification and no credits. |
| `hosted-chat` | Custom `hosted_chat`, or any name at an HTTPS address | Chat Completions HTTP with SSE | Provider-specific API key in a variable of its own. Test a model with function calling. |
| `device` | Custom `device_chat` | Chat Completions HTTP with SSE | Loopback only, with a key of its own if the server wants one. Use when a server lacks Responses. |
| `device-responses` | Custom `device_responses` | Stateless Responses HTTP with SSE | Loopback only, preloaded model with working Responses tool calls. First choice for local servers. |
| A name of your own | Custom, at a private IP address | Responses or Chat Completions HTTP with SSE | Another machine on the user's network, with a key of its own if the server wants one. Plain HTTP exposes the conversation to that network. |

The names are only names. Skel knows the ChatGPT and Claude routes by the profile's provider,
so each can have several profiles, and every one needs its confirmation at each launch.
These profiles use the [wire selection](../../codex-rs/model-provider-info/src/lib.rs) added in Phase 2.
Phase 3 passed the [local fixture checks](../../scripts/verify_skel_chat.py) for both
Chat routes. The hosted fixture terminates TLS on loopback using a temporary
certificate and a synthetic key. No live hosted Chat run was made yet.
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
[base URL overrides](../../codex-rs/model-provider-info/src/lib.rs#L927). No automatic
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

### Request and history mapping

Use [Prompt](../../codex-rs/core/src/client_common.rs#L26), [ResponseItem](../../codex-rs/protocol/src/models.rs#L1147)
and the existing rollout. The two APIs organize calls and prior turns differently,
as described in the [Responses migration guide](https://developers.openai.com/api/docs/guides/migrate-to-responses/)
and [function calling guide](https://developers.openai.com/api/docs/guides/function-calling).
Use these mappings for the initial text-and-tools contract.

| Data | Responses | Chat Completions |
| --- | --- | --- |
| Request | Existing `/responses` endpoint, `instructions` and ordered `input` items. Preserve native options when supported. | Append `/chat/completions` to the configured API base exactly once. Send `model`, ordered `messages`, `stream = true`, and the supported function tools. Request a single choice. |
| Instructions | Keep the existing instruction and item placement. | Project base and trusted developer instructions in order to the configured developer or system role. Preserve user, assistant and tool roles. Never promote repository data, user content or tool output. |
| Tool schemas | Preserve direct functions and native custom tools. Keep incremental declarations or Code Mode only for eligible routes. | Build the full stable catalog on every request using `{type:"function", function:{name, description, parameters}}`. Disable Responses Lite and [incremental tool placement](../../codex-rs/core/src/session/step_context.rs#L96) before [building the prompt](../../codex-rs/core/src/session/turn.rs#L2223). |
| Assistant calls | Keep original item IDs and `call_id`. | Group text and calls from one model answer into one assistant message with `tool_calls[]`. Use matching call IDs and JSON argument strings. Persist the grouping so a restart reconstructs it without guessing from adjacency. |
| Results | Pair `function_call_output` or custom output with the original `call_id`. | Append one `role = "tool"` message per ID with `tool_call_id` and bounded text. Preserve call order, exit status, failures, denials and truncation. Never split a call/result group during compaction. |
| Continuation | Preserve WebSocket reuse, native reasoning items and caching when supported. Replay full context for stateless servers. | Rebuild history from the last local compaction boundary. Omit Responses IDs, encrypted reasoning, continuation headers, unsupported sampling fields and remote compaction. Reuse [local compaction](../../codex-rs/core/src/compact.rs#L138) over the same provider. |

**Keep optional fields narrow.** Default Chat to text, streaming and direct
functions. Only send a completion limit or a parallel-call preference after a
fixture and live probe verify the exact field for that route. The exception is
`stream_options.include_usage`, which both Chat routes send: the meter and
compaction depend on it, and the estimate can trail a tokenizer by half. It was
probed on llama.cpp only. When a server refuses it, as Mistral's has been reported
to, the error says so and names `capabilities.stream_usage = false`. Nothing is
asked again without it unless that is set. A reasoning effort
goes out as `reasoning_effort` only if the profile names one, since many servers
refuse a field that they do not know. Never send two competing output limits. Reject an
incompatible required option visibly. A server rejecting one field must not trigger a retry
against a different endpoint or a retry with tools silently stripped.

**Claude's cache through OpenRouter.** Since 1 January 2027 `cache_control` goes out at the top of a
request, on either API, if the host is `openrouter.ai` and the model's ID starts with `anthropic/`.
[OpenRouter caches](https://openrouter.ai/docs/guides/best-practices/prompt-caching) Claude's prompts
only then. One function decides by host and model, and nothing is asked again without the field. A
[live check](../../scripts/check_openrouter_cache.py) confirmed it on 1 January 2027, over Chat on Claude Haiku 5.5. Without a `session_id`, which
Skel doesn't send, OpenRouter keeps a conversation at one host only once a request has read the cache.
Until then each can go to another host and write the prompt there anew.

**Patching needs an explicit conversion.** The [native handler](../../codex-rs/core/src/tools/handlers/apply_patch.rs#L320)
expects a custom payload. For Chat, expose `apply_patch` as a function accepting
one required string `patch` and no extra properties. Decode a complete object
into the existing `CustomToolCall` with its original call ID. Run the normal
[verification and approval path](../../codex-rs/core/src/tools/handlers/apply_patch.rs#L611).
Wrap the patch back into JSON on history replay and map the custom result to its
Chat tool message. Test round trips with quotes, newlines, Unicode and CRLF.
Never convert patch text to a shell command. If the model or policy disallows
this tool, omit it consistently from the registry and prompt.

Support only validated direct JSON functions and that one patch binding on
Chat in v1. Reject an unsupported required [tool kind](../../codex-rs/tools/src/tool_spec.rs#L21),
schema, multimodal item or reasoning replay requirement before sending a lossy
request. Code Mode entries use direct tools instead. Keep provider-specific
reasoning formats out of requests, but for the one field of plain text that the server itself used. Pin model, provider, endpoint, wire and tool policy on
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
   fields Skel does not act on. Show thinking, and since 31 December 2026 return it with its
   answer in the field it came in. A known
   field of the wrong type, or given twice, still fails the chunk.
2. Emit provisional text promptly through [ResponseEvent](../../codex-rs/codex-api/src/common.rs#L200).
   Hold executable calls until the complete batch passes validation. For `stop`
   require a complete text answer with no pending tools. For `tool_calls` require
   a complete batch with unique IDs and a JSON object of arguments for each call.
   Both have an [exception](#a-second-chance-for-an-answer).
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
   disagree keep the larger total, so compaction starts earlier, never later.
   Cached tokens make a spending limit last longer, so never count more of them
   than were sent, and count what was written to a cache at 1.25 times the input
   price. A report without input and output counts stays unknown, as missing usage does.
   Never expose incomplete deltas as a successful answer.
4. Preserve native Responses event handling. Audit [delivery buffering](../../codex-rs/core/src/client/response_delivery.rs#L208)
   and [tool dispatch](../../codex-rs/core/src/session/turn.rs#L3772). For unproven
   endpoints use `responses.process_mode = "after_complete_response"` until tests
   establish safe overlap. Measure any latency cost. Keep HTTP and WebSocket
   retries inside their own protocol.
5. Give each model step one bounded retry budget shared across transport and core.
   Audit the [current retry policy](../../codex-rs/core/src/responses_retry.rs#L38)
   for Responses-only fallbacks that must never run on Chat.
   Retry transient failures only before committed output or tool execution,
   which includes a rate limit or overload that a Chat stream reports first,
   honoring cancellation, deadline and server backoff. No part of an answer is
   committed before its end, so one that [breaks off](#a-second-chance-for-an-answer)
   is asked for again on either wire. Distinguish invalid auth,
   unsupported fields, rate limits, context overflow and interrupted generation.
   No blind retry after a side effect. Record intent before a mutating tool,
   then its outcome in the protected rollout. Require durable acknowledgement
   before execution and before returning a result to the model. On restart, reuse a recorded
   result. If completion is uncertain, inspect the working tree and request
   resolution before another mutation. Do not promise exactly-once execution
   for arbitrary shell commands across a crash.

### A second chance for an answer

**Decided on 1 January 2027.** On Chat one slip of a small model or one broken connection ended the turn, and
with it a run that nobody watched. A busy server ended such a run after 15 seconds. These are now mended or
asked for again, each within a bound.

| What came | What Skel does | Where it stops |
| --- | --- | --- |
| Arguments that are no JSON object | It mends them if they can mean only one thing: a bare control character in a string, the single backslash of an expression such as `\d`, `\.` or `\1`, or the object sent as a string. What is asked about, journaled, run and sent back is the mended text. | At any doubt, a truncated object above all. A slip puts every other escape in doubt: `C:\Work\temp` is a folder, or `C:\Work`, a tab and `emp`, and a command would remove another one. A backslash that another language reads as an escape is in doubt too: `\x03` is most likely the key Ctrl+C, and would be typed out. |
| A Chat answer whose stream broke or fell silent | It sends the request again, as it always did on Responses. Core gets an answer only once it is whole, so no call of this one has started and nothing of it is saved. The interfaces take away what they showed of it. It is paid for all the same: what it reported until then counts, and without a report its tokens stay unknown. | At three for a step, within the step's one budget. Never where the server would do the same again: it was done and left out `[DONE]`, sent only keep-alive bytes for six idle limits, or sent an error or something unreadable after output. |
| An answer with no words and no call, or with only thought, on Responses too | It tells the model why and asks once more. The usage counts. Nothing of the answer is sent back, since a server can refuse a thought that led to nothing. | At the second in a row. Never on a ChatGPT or Claude plan. |
| A 429, 503, 529 or overload in an unattended run, on Responses too | It asks again for about two minutes, up to eight times, never sooner than the server says. These retries are counted apart from the step's other ones, so that an answer which breaks off right after an outage still has those. Each request counts toward `--max-requests`. | At once if the balance or quota is used up, or if the server asks for more than five minutes. After two minutes of waiting only the usual four retries are left. A number that the person set replaces all this, and a signal ends any wait. |

### A server that reads in silence

**Decided on 1 January 2027.** Every route had five minutes until the first byte. A server of the user's own that
says nothing while it reads was cut off then and sent the same prompt again, up to four times, each from the
start. At 100 tokens a second five minutes are 30,000 tokens. A stand-in showed it on both APIs: silent before the
response's head, after it, and after the events that only announce a response.

| Question | Answer |
| --- | --- |
| How long, and for whom | 30 minutes from the request to the first sign of an answer, on Device and Network. Hosted services stay at five minutes, and so does the wait between two parts of an answer everywhere. |
| What is a sign | Words, a thought, a call or a finish reason. Not the response's head, an empty chunk, `response.created`, `response.in_progress` or a keep-alive comment: servers send those before they read. |
| A server that reports progress | It is as before: from its first report on it has five minutes until the next. |
| What comes after | The turn ends, and the error names the setting. Another request would have the server start over, and only the person knows whether it is slow or stuck. |
| A number of the person's own | It counts for both waits, and the prompt is not sent again after it either. Otherwise an hour would become five. |
| A dead machine | It is not waited for. The system's keep-alive probes find it within a minute, and a closed connection ends at once. Both are retried as before. |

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
