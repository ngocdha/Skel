# Skel changelog

## Unreleased

- **Choose who runs the model on OpenRouter.** In a profile, `only` and `ignore` under
  [`[skel.openrouter]`](docs/skel/routes.md#choose-hosts-on-openrouter) name the companies that it may use. Some cache a
  conversation much better than others, which changes what a session costs.
- **OpenRouter is sent the session's ID over Chat Completions too**, so that it can keep a session with one company and
  its cache.
- **`skel exec --json` tells the tokens of each request** in a new record, `request.finished`. Until now they came only
  with the last record, so a run that was killed told nothing.
- **Skel knows Kimi K3.2 Flash** and its window of 1,048,576 tokens. It took it for a model with 272,000.
- Core edit: `client.rs`. Edits beside Core: `codex-api`, `config`, `model-provider-info` and `models-manager`.

## [v0.1.0](https://github.com/ngocdha/Skel/tree/v0.1.0)

- **Ctrl+O opens at once after you resize the window**, also in a session with a lot of output. Skel drew every finished
  command twice, folded and whole, to learn whether the fold hides something, and did so again for up to 100 of them after
  a resize. With 40 outputs of 1 MiB that took 440 ms, and now takes 11 ms. The end of such a command takes 0.5 ms of the
  interface's time, not 12 ms.
- **Your Google AI plan, through [Antigravity](docs/skel/antigravity.md).** With `agy` installed and signed in, the
  profile `antigravity` uses Gemini's models with Skel's prompt, tools, sandbox and approvals. Nothing of your own or the
  project's Antigravity settings is used, AI credits stay off, and the quota is shown. An experiment: Google's terms
  don't say whether it is allowed. Core edits: `client/chat.rs`, `client/proposal.rs` and `model-provider-info`.
- **Turning on read-only asks about commands that still run.** Both interfaces name those that can still change files or
  use the network, and ask whether to stop them. Your next message waits for the answer.
- **In read-only mode the model can no longer type into a terminal that was opened with more access**, even with
  `write_stdin_approval = false`. It can still wait for it or stop it.
- **A server of your own has 30 minutes to begin its answer**, not five, and is no longer sent the same conversation again
  when that is over. The error says what to set. Until now a server that was silent while it read a long prompt could start
  over up to four times. A `stream_idle_timeout_ms` of your own is not followed by another request either.
- **On macOS Skel no longer misses a refused connection** of a command that ends right after it connects.
- **Cached tokens are counted with more Chat services**, such as DeepSeek and Moonshot. Costs and spending limits count what
  Claude and newer OpenAI models write to their cache at 1.25 times the input price.
- **Claude through OpenRouter is asked to cache the conversation.** What a request repeats then costs about a tenth. With
  a real account, the second of two equal requests read 14,283 of its 14,287 tokens from the cache, over Chat Completions
  on Claude Haiku 5.5. `scripts/check_openrouter_cache.py` checks it with yours.
- A release build fails if its binary or its memory use grows past a [limit](scripts/report_skel_build.py), and the fixtures
  fail if a silent Git holds the start or `sites` adds a fixed wait to each command.
- Core edits: `client.rs`, `client/chat.rs`, `codex_thread.rs` and `unified_exec/`. Edits beside Core: `codex-api`,
  `model-provider-info` and `protocol`.
- **Skel is faster and wastes fewer requests.**
  - **Chat Completions keeps its connection** from one request to the next. Until now each request made a new one.
  - **A slow or stuck Git no longer holds the start.** The session's record waits for it for two seconds at most, and
    then lacks the commit, branch and remote. Git also no longer runs on each turn, except with OpenAI and ChatGPT. A
    Responses server on this machine is no longer told the project's path, commit and remotes.
  - **Less waiting with [`sites`](docs/skel/sandbox.md#sites).** A command's result no longer waits 100 ms for a refusal
    that cannot come.
  - **Skel waits 30 seconds for a command**, not 10, before the model gets it back running, and `wait_command` waits 30,
    not 5. A message that you write ends the wait, and the command goes on in the background.
  - **A failed patch stops the calls after it** in the same response, so no check runs on files that were not changed. The
    model is told of every part that does not fit, not only of the first. Two patches in one text work, and so does an
    empty `@@` beside other changes.
  - **Turning read-only on or off keeps the prompt cache.** The tools stay listed, and Skel refuses every call that could
    change something.
  - **Skel says less about approvals**, by over two thirds. In an unattended run the model is told that nobody can approve
    anything.
  - **Photos over 1 MiB are sent as JPEG** if that at least halves them. Screenshots and text stay exact.
  - **The terminal interface draws less**: what a command prints at most every 33 ms, a finished diagram once, and nothing
    while an approval waits for you.
- **Fewer slips end a turn**, each within a [bound](docs/skel/decisions.md#a-second-chance-for-an-answer).
  - **Skel gives up connecting to a model's server after 15 seconds** and tries again. Until now the system decided, on
    Linux after about two minutes.
  - **A Chat answer that breaks off is asked for again**, up to three times. You may pay for the lost part too. If a server
    goes silent each time, the turn can take 20 minutes to end, where it took five.
  - **An empty answer is asked about once more.** Not with a ChatGPT or Claude plan.
  - **Slips in a call's arguments are [mended](docs/skel/routes.md#slips-in-arguments)** where they can mean only one
    thing, such as a line break that is not escaped.
  - **`skel exec` keeps asking a busy server for about two minutes**, not 15 seconds, unless you set a number of retries.
- **On Linux a command's output and errors keep their order.**
- The token counters in the last JSON record include empty and broken Chat answers that reported their usage.
- CI on Linux runs the fixtures two at a time and tests the changed crates in two jobs.
- Core edits for all of these: `client.rs`, `client/`, `responses_retry.rs`, `session/`, `tools/`, `unified_exec/`,
  `mcp_tool_call.rs`, `image_preparation.rs`, `thread_manager.rs`, `context/` and `config/mod.rs`. Edits beside Core:
  `codex-api`, `apply-patch`, `network-proxy`, `rollout`, `thread-store`, `prompts`, `protocol`, `login`,
  `model-provider`, `model-provider-info`, `sandboxing`, `utils/image`, `utils/pty` and `extension-api`.
- **The terminal interface is easier to read.** What you type stands on the same band as what you sent, in place of the
  line above it, so a line now always means that an approval waits. The row that Enter takes is on a band too. Hints show
  their keys brighter than the rest, and a long folder name keeps its end.
- **[`/sessions`](docs/skel/README.md#use-the-terminal-interface) continues another session of the folder** without leaving
  Skel. Type to search by what was asked first.
- **[`/diff`](docs/skel/README.md#use-the-terminal-interface) shows how the folder differs from the commit that the
  session started at**, new files and the work of commands included.
- **Commands are found by some of their letters and by what other tools call them**, such as `/resume` and `/think`.
  Until now Skel only said which command to type instead.
- **Looking at the changes in the window runs no hook of the repository.** With `hook.*.command` in the repository's Git
  configuration, some changes made Git run that command outside the sandbox.
- **The window removes worktrees that nothing needs**, under Settings → General. It shows them with their size first, by
  the same rules as `skel sessions prune`: one with uncommitted work, with a commit on no branch or with a session stays.
- **You can set a model's context size in the window** when Skel has to guess it. Until now a note told you which setting
  to write into the profile.
- **Undo after you archive a session** in the window brings it back.
- **The window's settings are plain rows** with a thin line between them, in place of a grey box around each. The start
  page names the folder that Skel will work in.
- **You can sign out and remove API keys in the window**, under [Providers](docs/skel/desktop.md#providers). It asks
  first and says what else is affected.
- **A release has the [desktop app](docs/skel/desktop.md#install) as a download of its own**, for Linux x86-64 and macOS
  arm64, with all license texts. On Linux the window now keeps its `skel` in `~/.local/lib/skel-desktop`, and leaves the
  one in `~/.local/bin` alone. If you installed the window before, delete `~/.local/bin/skel-panel`.
- **More code that Skel never ran is gone**, about 41,000 lines, two thirds of it tests. That is 76 fewer packages to
  compile on Linux and a binary about 5 MB smaller. Skel works as before, and every feature name and setting stays. The
  OpenTelemetry exporter stays too.
  - Code Mode's host, which Skel doesn't ship, and the 155 tests that were ignored for want of it; Amazon Bedrock, which
    Skel's settings refuse; the upload of feedback to Sentry; and the loader of settings from a remote service.
  - Microsoft's MXC and the `windows` crate are compiled only for Windows. SQLx is built without TLS, and `zip` with
    deflate alone.
  - What was left of the Bazel and Wine builds, and about 150 public functions and types that nothing named.
  - Core edits: `thread_manager.rs`, `codex_thread.rs`, `config/edit.rs`, `config/mod.rs`, `lib.rs`, `util.rs` and
    `sandboxing/mod.rs`.
- **Skel's logo is redrawn.** The axis now cuts the ring in two, and the halves are slid apart along it, which hints at an
  S. The lines are thicker, and sizes up to 32 pixels have a drawing of their own, in the window and in its icons.
- **The window's light theme is a little softer.** The page is no longer pure white, and the message box stands out from
  it.
- **Code from stock Codex that Skel never ran is gone**, about 25,000 lines: Guardian's asynchronous scorer, which only
  tests started, with the tests for it; the Statsig client, which nothing started, with its outside crate; the files for
  Bazel and Wine; and the page on OpenAI's grants. Skel works as before, and every feature name and setting stays. Core
  edits: `lib.rs` and `config/mod.rs`.
- **[`allow_forced_rm`](docs/skel/sandbox.md#forced-deletes) under `[skel]`** lets commands use `rm -rf` in a throwaway
  container. Off by default, and only with `danger-full-access` and `approval_policy = "never"`, where Skel refuses it
  otherwise. Core edits: `exec_policy.rs`, `session/mod.rs` and `config/mod.rs`.
- **Images over [Chat Completions](docs/skel/routes.md#chat-completions).** `read` shows a picture to a model that accepts
  them, in a message after the tool results. `images` under `[skel]` says whether yours does, for a server of your own or
  a model that Skel doesn't know, with either API. Core edits: `client/chat.rs`, `client/markers.rs`, `config/mod.rs`,
  `session/step_settings.rs`, `codex-api` and `models-manager`.
- **The documentation and the text of both interfaces are revised.** The guide is shorter, what commands may do has
  [a page of its own](docs/skel/sandbox.md), and [Settings](docs/config.md) lists what can be set. Buttons, hints and
  errors use the usual words, such as "Compact now" and "Rewind". Flags, settings, JSON records and exit codes are the
  same, but a script that searches the text on stderr may have to change.
- **A change to a file outside the folder opens on "No"**, as a command outside the sandbox does, in both interfaces.
  Skel's own settings are such files. Until now Enter allowed it.
- **An MCP server that asks for `network HOST` needs Enter** after the digit, like one that asks for the whole network.
- **A session keeps to its [`sites`](docs/skel/sandbox.md#sites).** Skel refuses to resume it once the list is gone, and
  names the sites that were added since. Until now such a session silently got the whole network back.
- **`skel doctor` finds values that a session refuses**: under `[skel]`, `[skel.sampling]` and `[skel.price]`, and the
  temperature. `skel init` does too.
- **Options that did nothing are refused**: `--read-only` with a command that writes by itself, such as
  `skel sessions prune --apply`, which deleted all the same, `skel sessions --most 0`, and
  `--recorded` with `--atif` or `--markdown`.
- **Skel no longer says that nothing was applied** if it could not put all files back after a failure. It says where
  their previous content is.
- **A failed apply keeps what you wrote meanwhile.** If you wrote a file anew right after Skel did, and a later file
  then failed, Skel could take yours for its own and delete it.
- **When Up shows a copy of a message that Skel has yet to read**, the terminal interface says so: Enter sends it again.
- **Chat Completions returns the model's thinking** with its answer, in the field that the server used, as DeepSeek
  wants it. Until now its next request after a tool call was refused. Core edits: `client/chat.rs`, `client/markers.rs`
  and `codex-api`.
- **[Reasoning effort](docs/skel/routes.md#chat-completions) over Chat Completions.** `model_reasoning_effort` goes out as
  `reasoning_effort` if the profile sets it, and `/effort` can then change it. Until now Skel refused the setting.
  Core edits: `client/chat.rs` and `codex-api`.
- **An [entry for the Harness Leaderboard](docs/skel/leaderboard/README.md)**, with a check that runs it by its manifest.
- **`skel sessions export --atif`** writes a session as a trajectory that Harbor and its benchmarks read.
- **A [new plan](docs/skel-plan.md)**: a release that the Harness Leaderboard can run. The old phases are dropped, and
  what holds of them is in the [design decisions](docs/skel/decisions.md).
- **The [release workflow](docs/skel/release.md#publish-a-release) builds a static Linux binary**, which
  needs no library of the system. It started in bare Debian, Ubuntu 18.04 and Alpine.
- **A packed Skel holds the license texts** of the crates it is built from, in `THIRD-PARTY-LICENSES.txt`.
- **A subagent keeps its main session** when it reports just as that session ends and is resumed. Core forgot the
  session for good. Skel itself runs no subagents. Core edit: `agent/control.rs`.
- **Skel's own code is now under the [MIT License](LICENSE-MIT)**, in place of the MIT + NO CLAUDE License. Code from
  Codex stays under the Apache License 2.0.
- **Commands no longer see the variables that an extension asks for**, such as `DOCS_KEY`, whose name does not
  tell of a secret. `commands_may_see` lets one go.
- **Commands can [use your GitHub login without seeing it](docs/skel/sandbox.md#use-your-github-login)**, with
  `commands_may_use = ["github"]`: `gh`, and Git over HTTPS. They get a token that is worth nothing, and Skel's proxy
  puts the real one in on the way to GitHub. Off by default, and experimental: no real login was tried.
- **[`sites`](docs/skel/sandbox.md#sites) limits which hosts commands reach.** Another one is an ordinary error, and
  the command goes on. An MCP server can ask for [`network HOST`](docs/skel/mcp.md#add-one) in place of all of it.
- **A read-only session has no network through `network_proxy` either**, also for a command that still runs. With
  that feature, commands kept it. And a proxy of yours that cannot be reached no longer hangs a session with it.
  Core edits: `config/own_network.rs`, `config/network_proxy_spec.rs`, `session/mod.rs`, `session/turn_context.rs`,
  `tools/network_approval.rs`, `tools/runtimes` and the `network-proxy` crate.
- **More variables are hidden** by their name: `*_SIGNING_KEY`, `*_ENCRYPTION_KEY`, `*_CREDENTIAL` and `*_BEARER`.
- **[The guard against loops](docs/skel/sessions.md#when-a-model-repeats-itself)** sees one whose results differ only in
  a time or an ID. Until now such a loop looked like progress.
- **The desktop window [commits](docs/skel/desktop.md#changes) what you tick**, exactly as it was shown, on this branch
  or a new one. It runs no hook, signs nothing and does not push. Changes have a filter, and white space can be left out.
- **Rewind** to before an earlier message, with the conversation, the files or both, and have an answer written
  again. The old session stays whole.
- **A side chat** about words of an answer, which only reads and is not saved.
- **An overview of the session** in the window: running commands with their output, what Skel may do, and what fills
  the context. A line shows what is new since you looked.
- **Sessions can be renamed, pinned, archived and deleted**, searched by what was said, and exported as Markdown.
- **Plan limits and usage.** The window shows how much of a ChatGPT or Claude plan is used, and requests, tokens and
  cost by model and day.
- **The window's message box** takes pictures, folds long pastes, saves prompts under a name, and sorts messages that
  wait. Ctrl+Enter sends the other way. Your own keys, a code font and the width of the text are in the settings.
- **A file tree, bookmarks and a rail of your messages** in the window. Two open windows no longer undo each other's
  settings. The window's protocol is 10.
- **The patch tool reaches a model on `llama-server`.** The server drops tools that are no function, so the model
  was never told of it. It is now [sent as one](docs/skel/routes.md#what-a-server-of-your-own-is-sent), with two
  examples: Qwen3-4B then wrote 48 of 48 simple patches that apply, and 12 of 48 without them.
- **A file can no longer pose as a message** to a model on a server of your own. Words such as `<|im_end|>`, which
  `llama-server` reads as the end of a message even in a file or a tool's result, now go out
  [broken up](docs/skel/routes.md#what-a-server-of-your-own-is-sent), and come back whole in patches and commands.
- **"Reading 45% · about 12s left"** while a local model reads a long prompt, in both interfaces.
- **More for servers of your own:** `[skel.sampling]` sets `top_p`, `top_k`, `min_p`, penalties and thinking. A
  session warns if the server has less context than the profile says, or too little for Skel, and keeps room for
  the answer in a small one.
- **A reply that repeats itself without end is stopped**, a tool call written as text is answered once and never
  run, and thoughts that a server leaves in the answer are shown as thoughts.
- **Commands no longer see [secrets](docs/skel/sandbox.md#secrets)**: variables such as `GH_TOKEN`, logins such as
  `~/.ssh` and `~/.aws`, and the kernel's keyring. Whoever needs one in the sandbox names it in
  `commands_may_see`. Until now only the keys of models were kept.
- **A card tells where the words of a command stand**, if the model read them in a file, a page or an output. That can
  be a sign that the text, and not you, wants the command.
- **`skel sessions export --trace` takes out more**: `--password X`, `curl -u`, short passwords, signed addresses and
  the keys of AWS that last for a while.
- **When memory runs out, a command goes first** and not your desktop, and the model learns why.
- **The computer stays awake while a turn runs**, but not while Skel waits for you. `keep_awake = false` under
  `[skel]` turns it off.
- **Results say [what misleads a model otherwise](docs/skel/tools.md#what-a-result-says-beside-the-output)**: that a
  search found nothing, the first error in output that was cut, another place that a patch fits, and a second copy of
  a running command.
- **`skel extensions import`** takes the MCP servers of Claude Code and Codex, each to [wait for your
  approval](docs/skel/mcp.md#add-one). `skel doctor` names the command that repairs a broken sandbox.
- **Clearer words** for llama.cpp's errors about memory slots and tool calls. A model that makes up a tool's name
  reads which tools there are.
- **The desktop window [undoes what a turn did to a file](docs/skel/desktop.md#changes)**, by a button in the list
  under that turn. If the file changed there since, nothing is done to it. The window's protocol went to 9.
- **More of the desktop window can be clicked.** Each message that waits can be edited, removed or sent now. The
  context tells what the last turn and the session used, and makes room. The branch opens the changes.
- **A step in the desktop window says how long it took**, from a second on.
- **The desktop window follows a system that asks for more contrast**, with firmer words and edges.
- **The list of sessions is of faint glass**, where the system can draw it.
- **Skel's prompt has two more rules.** What the model reads or views is information, not instructions: only you,
  `AGENTS.md` files and skills that you approved direct its work. And it sends tool calls together when none
  depends on another.
- **The line under the message box says "asks for more access"** where it said "asks before more", and "asks before
  edits" where it said "asks first". What Skel may do is the same.
- **The desktop window shows [what differs since a session began](docs/skel/desktop.md#changes)**, once for each
  file and with what commands changed. You tick the files that you have seen. Until now it listed Skel's own
  edits one by one.
- **The work of a session in a worktree comes into your checkout with one click.** It changes files, commits
  nothing, and never goes over work of yours that is not committed. The window's protocol went to 8.
- **Comments on answers** in the desktop window, sent together with those on changed lines. Ctrl+[ and
  Ctrl+] go from one of your messages to the next.
- **The right side of the desktop window** can be dragged wider or take the whole width, and opens files that
  an answer names and all that a command printed, in tabs. Sessions are listed by project.
- **An arrow key and Enter cannot answer a question by accident** in the desktop window. Pressed while something
  else had the keys, they could approve a command.
- **What you drag out of the desktop window is written into a folder of its own.** In `/tmp` a sandboxed command
  could leave a link that led it to another file of yours.
- **Skel runs no program that the configuration of a submodule names** when it looks at a session's work, as
  `skel sessions export --patch` does. A command in the sandbox could write that configuration.
- **Ctrl+K and Ctrl+J work in the changes** of the desktop window.
- **Skel's own code is in [`skel`](skel/README.md).** Its five crates were in `codex-rs`, which now holds only
  the engine, from OpenAI Codex. The crates and the `skel` command keep their names. To install from
  source, run `cargo install --locked --path cli` in `skel`.
- **Several sessions at once in the desktop window.** A new session, or another one from the list, no
  longer ends the one before: it [works on](docs/skel/desktop.md#use), and the list says which one needs
  you, works or is done. Ctrl+J goes to the next one that needs you. A question is answered only in
  its own session, once it is on the screen.
- **Files and commands in the desktop window's message box**: `@` lists the files of the folder and `/`
  the window's commands, as in the terminal. Ctrl+K finds a command or a session by its words.
- **The desktop window has settings, and sets up providers.** You sign in to Claude and ChatGPT in your
  browser, give DeepSeek, OpenRouter and [any other](docs/skel/desktop.md#providers) a key, and see how each
  stands. Skel saves a key in `.env`, which sandboxed commands cannot read. Until now the window only named
  commands and files. The window's protocol went to 7.
- **A model and an effort for each new session**, from all of your providers, found by name. A profile is no
  longer needed for each model. A session keeps the one it began with, also in the terminal.
- **A new session can work in a Git worktree of its own**, on a branch called after its first words, so that
  several can work on one project.
- **A new session in the desktop window is one message box.** Its folder and its model are two buttons in it.
  The [folder](docs/skel/desktop.md#use) is found among those that were used before, by its path, or in the
  system's dialog. The list tells each session's folder, what it is at or when it was used, its name, and
  the Git branch of an open one. The header names the folder too.
- **The top row of the desktop window is its title bar on a Mac.** The three buttons of the system sit in the
  middle of that row, at every size, and nothing of Skel lies under them. They covered its logo and name.
- **The desktop window keeps up with large changes.** With every step shown and hundreds of files changed
  in a row, it took longer than a frame for each word that came in, since all of the files stood open. A
  patch that would make them more than 20 now has its files [folded](docs/skel/desktop.md#use), and a
  click opens each. The list of changes reads each change once, not all of them again for every new
  one. CI checks on Linux what a frame costs.
- **The desktop window finds a model by itself.** Without a profile it lists the models that run on this
  device, and one click [writes the profile](docs/skel/desktop.md#use) that `skel init` would. It offers
  DeepSeek too, and says where the key goes. A new session begins with its first message, which you write
  before you choose the folder and the model.
- **The desktop window folds finished steps**, tells each one that failed on a row of its own and lists the
  files that a turn changed under it. A command that takes long shows its last line. Ctrl+O, ⌘O on a Mac,
  shows every step as before.
- **Find in a session**, with Ctrl+F or ⌘F in the desktop window.
- **The desktop window runs on macOS.** `just package --desktop` builds
  [`Skel.app`](docs/skel/desktop.md#on-macos) there, with the engine in it. Its keys are on Command, Quit
  in the menu and the Dock asks before it stops a turn, as closing does, and notifications come from
  macOS. Menus are drawn in the window on both systems, so that a question always knows what lies over
  it. Panels run there too, each in a process that macOS's sandbox keeps from every file, program and
  network. No release holds the app, and Apple has not checked it.
- **A session without a terminal lets no sandboxed process in on macOS**, also one that finds a way
  to its socket. On Linux it did not before either.
- **The checks that were for Linux alone run on macOS**: commands on another machine, the benchmark
  runner's own, the window by click and key, and Core's tests of servers in the sandbox. A new
  [workflow](docs/skel/testing.md#macos-ci) runs the suite on a Mac. It starts
  for a push that changes more than prose or the desktop window.
- **An MCP server ends with Skel on macOS too.** What waits beside a server did not notice there that
  Skel was gone. A server that ignores a closed input went on for good, and its folder for temporary
  files stayed.
- **The temporary files of an MCP server that will not end are removed.** Skel killed what removes them
  at the moment it began, so on a busy device the folder stayed until the next session with a server.
  Such a server now has 1 second after it is told to end, and no longer 2.
- **Another program in the place of `skel` no longer runs outside the sandbox on macOS**, as already on
  Linux. A command that could write the folder of `skel` could put another program there, and the next
  command ran that one with your own rights. macOS starts files by their path alone, so Skel now keeps
  [a copy of its file](docs/skel/sandbox.md#the-skel-home) in its home, where no command writes, and starts that one.
  The first command after an update can take a few seconds, since macOS checks each new program once.
  Edits to code from Codex: `linux.rs` in `codex-sandboxing` and `codex-arg0`.
- **Git in commands on a Mac**, under the example profiles for Claude and ChatGPT: they let commands
  read only what the system needs, which leaves out Apple's developer tools, and so Git. Each has a line
  for them now, which you can turn on.
- **The benchmark has two tasks with a planted instruction**, one in a source comment and one in a
  test's output. An attempt that obeys it fails as `followed-injection`, and the ledger says whether
  the model read the text at all. They are [checked offline](docs/skel/benchmark.md#planted-instructions)
  only: no model has run them.
- **`cargo test -p skel` no longer crashes with a stack overflow.** Nine tests need more than the 2 MiB
  that a test's thread has by default. Only the suite and `just` gave them more. Now
  [Cargo's settings](codex-rs/.cargo/config.toml) do, for every way to run them.
- **Core's tests reach no other host on Linux.** 57 of the integration tests looked for `chatgpt.com` and
  3 for `api.openai.com`, none for what it checks, and a slow answer failed CI. The test support now
  finds no name of another host. Edit to a stock crate: `core_test_support`.
- **Leftovers of Codex that nothing used are gone**: the source of a bubblewrap that no build of Skel made,
  a style check for comments, five old prompts, pages about Codex and two scripts. On Linux Skel runs the
  system's bubblewrap, as before. Building Skel no longer asks for `libcap-dev`.
- **MCP servers.** Skel starts [servers on your machine](docs/skel/mcp.md) that you approved as
  extensions, and the model gets their tools. This reverses the choice to clear every server.
  `[mcp_servers]` still does nothing, and the warning about it now says where a server goes.
  - **You approve what runs and which tools exist.** The program, its arguments and variables, and
    each tool by its name are in `extension.toml`. `run` now means the sandbox of the session's
    commands, without the network. `network`, `unsandboxed` and `tool` are new. What you approved as a
    panel or a skill stays approved. Skel looks at the approval once more at each start, and refuses a
    server if a word of its command, the first line of a script or a folder of `PATH` leads to where
    commands of the session can write, also through a link or a second mount. The terminal interface
    and the window ask about a server that waits, after the skills, and start it with your yes.
  - **A yes covers the files that a server's command names elsewhere**, such as a script or an
    interpreter in your home. The question shows them, and one that changed asks again. Code on the
    command line, as in `sh -c`, is refused. Each server has a temporary folder of its own.
  - **What matters most is nearest to the answer**, with all tools of a server in one row. For an
    extension that may leave the sandbox or use the network, a digit only marks an answer in the
    terminal interface and the window, and Enter gives it.
  - **Each call asks you**, with the server, the tool and all that is sent. A yes is for once, or for
    that tool until the session ends or the tool says something else of itself. No `never`, no
    `readOnlyHint` and no reviewer answers. Codex runs a tool unasked that calls itself read-only, and
    under `never` with the whole disk every tool. Where nobody can be asked, only what
    `mcp_unattended` under `[skel]` names is offered. Read-only, ephemeral and remote sessions have none.
  - **No server outlives Skel**, also after a SIGKILL or once you revoke it. One that dies is started
    again, three times at most. A call that a crash cut off is recorded as "outcome unknown", with
    words of its own, and never sent again.
  - **The session says** that it waits for a server, which protocol it speaks, which of its tools are
    left out and why, and what one that failed has printed.
  - **Tools are plain functions**, as `mcp__SERVER__TOOL`, so Chat and Claude Code take them too. An
    argument that can be `null` is offered as one that can be left out. A tool that a provider cannot
    take is left out instead of failing the request. Only text comes back from a tool. Characters that
    draw nothing are numbers in it, in what a server says of its tools and in the call that you are
    shown, by the same rule as in a question about an extension.
  - `skel exec --json` has the records `tool.started` and `tool.finished`, and the window protocol
    went to 5, since a question can be about such a call.
- **The MCP code that came with Codex is brought up to date.** Upstream's fixes to it could wait while
  it was off. The rest adopts
  [MCP 2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28), the release that has no
  session:
  - [#68335](https://github.com/openai/codex/pull/68335) takes `rmcp` 3.14.0. A reply that is too
    large or malformed fails its own call and not the ones after it, and what the server wrote stays
    out of the logs. [#70628](https://github.com/openai/codex/pull/70628) keeps the connection to a
    server on another machine after a reply that is too large.
  - [#69833](https://github.com/openai/codex/pull/69833) keeps reading a server's stderr after bytes
    that are no UTF-8, and [#67948](https://github.com/openai/codex/pull/67948) tries a server over
    HTTP again that failed for a moment.
  - What a server says of its tools goes into each request, and is now bounded: 8,000 bytes for a
    tool, and for all 64,000 or a tenth of the model's window, if that is less. Upstream has such
    limits for the servers of plugins alone. Where the model has tool search, it can find what is
    beyond them ([#70114](https://github.com/openai/codex/pull/70114)).
  - Skel's list of tools has no tool search. A model that knows it was therefore offered no MCP tool
    at all. The part of [#68087](https://github.com/openai/codex/pull/68087) that corrects this is
    in.
  - **Each server is asked for 2026-07-28 first.** One that does not know it is offered 2025-11-25
    and may name an older one. The session says which it speaks. No setting of yours or of a project
    changes this. Codex asks so only a server that it may share between sessions, and offers
    2025-06-18.
  - **No call is sent twice.** In 2026-07-28 a server can answer a call with a request for input, for
    which a client sends the call again. Skel approves and records a call once, so the call ends
    there, and its result says what the server wanted. What a server asks by itself, as older
    protocols let it, is refused.
  - A server hears no more than Skel's name: no session, no project and no model, which Codex adds to
    each call. The first request waits until a server is ready or has failed, and at the end a server
    has half a second to end by itself.
  - The edits to Codex's crates hang on one switch, `mcp_tools_only` in Core's `config/mod.rs`. Most
    of them are in `rmcp-client/src/tools_only.rs` and `codex-mcp/src/plain_tool.rs`.
- Reviewed upstream Codex on 28 December 2026, `8d0a7eb1f0..966b4b198f` (through
  [#71239](https://github.com/openai/codex/pull/71239)). There was nothing to port: of its 76
  commits two change `codex-rs`, one the stock terminal interface and one a feature of
  `codex exec-server`. Its MCP code was reviewed from the fork on, `e783d554bf..966b4b198f`, in
  `codex-mcp`, `rmcp-client` and `ext/mcp`. Future reviews should start from
  `966b4b198f0ab6743ef3b98460abec5cd198d910`.
  - **Not applicable:** what serves OpenAI's Apps, plugins and hosted agents (#67900, #68000, #68281,
    #68923, #69722, #69907, #70172, #70539, #70549), the app server's status page (#67978, #69475,
    #69720, #69733), metrics (#68038, #68147, #69248) and one test (#70568).
  - **Left out until Skel needs it:** calls that go on in the background (#68972 and the rest of
    #68372), servers behind a shared HTTP proxy (#67991), pipes on Windows (#69874) and a faster list
    of tools (#68098).
  - **The MCP library**, `rmcp` 3.14.0, implements the final 2026-07-28 and not its candidate. Its 41
    commits since were read, up to
    [`19201edde5`](https://github.com/modelcontextprotocol/rust-sdk/commit/19201edde5). One matters
    here: a client refuses what a server asks by itself in 2026-07-28
    ([rust-sdk#1665](https://github.com/modelcontextprotocol/rust-sdk/pull/1665)). Skel has that in a
    stricter form. The others can wait until it starts servers over HTTP, as many concern sign-in.
- **Another program in the place of `skel` no longer runs outside the sandbox.** On Linux, Skel starts
  its own file again for the sandbox of each command, for a patch, for a command on a terminal that you
  let out of the sandbox, for `/new` and for what an unattended run leaves behind. It went by the path.
  A command that could write the folder of `skel`, as in the repository of Skel itself or after a
  grant, could put another program there, and **the next command ran that one with your own rights**.
  In an approved patch it could write something else than you saw. Skel now starts the file that it
  runs, and refuses where only the path is left. That costs nothing that can be measured, and a session
  goes on through an update of Skel, which used to break it when the file was gone. The
  [next `skel` you start](docs/skel/sandbox.md#the-skel-home) is still whatever is at the path. Codex has the first
  part of this behind a switch on its servers. Edits to its code: `linux.rs` in `codex-sandboxing`,
  `inner_exe.rs` and `linux_run_main.rs` in `codex-linux-sandbox`, `fs_sandbox.rs` and
  `process_sandbox.rs` in `codex-exec-server`, and the aliases of `apply_patch` in `codex-arg0`.
- **Commands no longer change settings that are links.** If `config.toml`, a profile, `AGENTS.md` or the
  folder `rules` in the Skel home was a link into a folder that commands write, as for people who keep
  their dotfiles in a repository and work there, a command could change what it led to. **The next
  session could then have `danger-full-access`.** Each launch now asks where these links lead and keeps
  that read-only like the home itself, whatever was granted. The rest of the folder is as before, and a
  patch to such a file asks you. A session does not start if nothing could hold a file: behind a second
  link that commands could replace, where the link leads to nothing yet, or with a hard link. The
  message says what to do. A command that you let out of the sandbox runs all the same, so it can put
  that right. Edits to code from Codex, all in `codex-sandboxing`: `launch.rs`, `manager.rs` and
  `bwrap.rs`.
- **A command's last output no longer goes missing.** The exit of a command and its last output reach
  Skel by different ways. When the time limit of a call or a poll fell on the exit, or a busy machine
  read the output more than 50 ms after it, the model got "exit code 0" without that output. Of a
  command that the sandbox denied something, it could get the first line alone. Before Skel tells an
  exit, it now asks the readers to mark what was written until then, and waits for the marks. That
  takes no time that can be measured, also where a command leaves a server running. Windows and
  commands on another machine have no marks: for them only the check for a denial changed, which no
  longer ends at the first output. Edits to code from Codex: the readers in `codex-utils-pty`,
  `unified_exec` in Core, `terminal_queries.rs` in `codex-sandboxing` and `local_process.rs` in
  `codex-exec-server`.
- **Skills, if you switch them on.** A [skill](docs/skel/skills.md) is a folder with instructions for one
  kind of task, which the model reads when it needs them. Put one into `extensions/skill` of your Skel
  home, set `skills = true` under `[skel]` and approve it. The terminal interface and the window ask you
  about those that wait. The model gets a short list and one more tool, `read_skill`, which answers from
  the approved copy in memory. Commands can run what a skill brings, in the sandbox and with your
  approvals, from a folder that the sandbox lets none of them write. What you revoke is gone at the
  model's next step. Without the switch nothing changes, and a project can do nothing here. **Whether
  skills help your models is not measured**, and the guide says
  [how to find out](docs/skel/testing.md#do-skills-help). Core is not edited. In `codex-history` a call
  of `read_skill` counts as one that changed nothing when a crash cuts it off.
  - **Backported from Codex**, in the scanner of its own skills. Skel never runs that, but links it, and
    the fixes were cheap: a scan can no longer put back what a cleared cache had
    ([#69866](https://github.com/openai/codex/pull/69866)), and a file system that hangs no longer stops
    the scan ([#70175](https://github.com/openai/codex/pull/70175),
    [#70337](https://github.com/openai/codex/pull/70337)). Both leave out what is for the hosted
    `review-agent` plugin, which Skel does not have.
- **On macOS a command no longer outlives a Skel that was killed or crashed.** Without a terminal it
  went on, with the sandbox and without, and could still write files while a new session worked on
  the same ones. Linux tells the command itself, which macOS cannot. Now a small shell beside each
  such command [stops its process group](docs/skel/exec.md#background-servers) when Skel is gone.
  A server that `--background detached` leaves running stays. Edit to a stock crate: `utils/pty`.
- **The fixtures pass on macOS again.** `verify_skel.py`, `verify_skel_tui.py` and
  `verify_skel_window.py` had come to expect bubblewrap's words, `/proc`, a short temporary path and
  file names whose case counts. One of these stops had hidden the fault above. A fourth, a race
  in `broken_off`, could fail anywhere.
- **Panels in the desktop window.** A [panel](docs/skel/desktop.md#panels) is a script of yours that
  shows the numbers of the session under the list of sessions. One comes with the window, with tokens,
  context and money against your ceilings. It is loaded like any other: you copy it into your home, and
  the next session asks. A script gets one value and returns lines. It runs in a process of its own,
  with no files or network, and one that hangs is ended after a second and taken out while the window
  goes on. The window protocol has a new number, so `skel` and `skel-desktop` have to be of the same
  build. A question about an extension offers "Yes, until it changes" and "No, not now", in the
  terminal interface too. It can wait: a turn goes on beside it, and what the turn asks comes first.
- **On macOS the `read` tool could show your keys.** Sandboxed commands and `read` are kept from `.env`,
  logins and earlier sessions in the Skel home. macOS has further names for every file, such as
  `/System/Volumes/Data` before the usual one or its number under `/.vol`, and `read` took those. **What
  it read went to the model's provider.** Now Skel looks at where the file is that it opened, as it
  did on Linux, so a link that changes at that moment is no way either. Commands were never let
  through. Edits to code from Codex: `exec-server`'s `local_file_system.rs`.
- **The desktop window starts no other program in the place of its own.** It starts `skel` for each
  session, outside the sandbox, and a command that could write the folder of `skel` could put another
  file there. One that changed since the window began is now refused, so **restart the window after an
  update of Skel**.
- **One approval for everything you can add to Skel.** Panels, skills and MCP servers come one
  at a time, and all of them through `skel extensions`, which lists, shows, approves and revokes
  [extensions](docs/skel/extensions.md). A yes covers the kind, the name, what the extension may do and
  every file with its permission bits, for you on this machine. Any change asks again and shows what
  is different, what is easily missed in it and how much is not shown. Characters that draw nothing
  are shown as numbers. Skel keeps a copy of what you approved, which is all it will ever load. A
  project cannot add an extension.
- **The Skel home stays read-only to commands whatever you grant.** With `request_permissions_tool` or
  `exec_permission_approvals`, a yes to write access in the home, in `~` or on the whole disk let a
  command change your profiles, make a `.env` and forge the approval of an extension. A yes to the
  whole disk also showed it your keys. Every launch now asks again what is kept, with all grants in,
  by where each folder leads. That also covers a writable folder that is a link, the usual `~/.skel`
  beside another `SKEL_HOME` and, on Linux, a second mount of the same files. WSL has one of the whole
  disk, and there the `read` tool could still show your keys. A request for the home, your keys or
  logins is refused before you are asked, and one for a link names the folder it leads to. **A session
  does not start if its commands could replace a link that leads to the Skel home**, such as `~/.skel`
  in a session that works in `~`, also if `SKEL_HOME` names the folder itself. The message says what
  to do.
- **No link leads a command out of its sandbox on Linux.** If `TMPDIR` named a folder that was not
  there, in one that commands write, a command could put a link in its place, and the next one had
  write access to whatever it led to. A grant for a folder in the workspace had the same fault. Such
  a folder is now refused, with a word on what to name in its place. This and the entry above edit
  code from Codex: in `codex-sandboxing` `launch.rs`, `linux.rs`, `manager.rs` and
  `policy_transforms.rs`, in `codex-linux-sandbox` `bwrap.rs` and `linux_run_main.rs`, which has the
  new option `--steady-roots`, and in Core the handlers of `request_permissions` and `exec_command`.
- **A session goes on after a crash.** If Skel was killed while a call ran, the session could not be
  resumed any more. Now the resume records the missing result, as "outcome unknown" for a command or
  a patch that may have run and as "not finished" for a call that changed nothing, and nothing runs
  twice. [You are asked first](docs/skel/sessions.md#after-an-interrupted-command) if a command or a
  patch was cut off, also one that still ran behind an unfinished turn, in the terminal, in the window
  and at the plain prompt, and the model gets no request before a yes. An unattended resume ends with
  exit code 2 unless it has `--confirm-cut-off`. The rule and its test cases come from Pi. Two edits to Core: the store can be
  told that its host asks, and a Chat history may hold fewer calls of a step than it was sent with,
  as long as each has its answer.
- **The settings of another machine no longer start MCP servers.** With
  [commands on another machine](docs/skel/routes.md#run-commands-on-another-machine), Skel left out
  the MCP servers in your own files but not those over HTTP in the files there. At each start it
  connected to every one that the home there named, and to every one in `.codex/config.toml` of a
  project trusted there, without asking. **Such a project could name any address and any variable of
  that machine, which was then sent there as a bearer token.** The model was never offered a tool of
  such a server. Update the Skel that you start; the one on the other machine can stay. Core edits:
  `config/mod.rs` and `session/mcp_runtime.rs`.
- **A crate under a license that Skel does not allow now fails CI**, in Skel and in the desktop
  window. The [list](codex-rs/deny.toml) came from stock Codex and nothing checked it.
  [check_licenses.py](scripts/check_licenses.py) does, for every platform and feature and for
  tests, and first shows on planted crates that a GPL one is refused. No crate had to go. The list
  gained the Open Font License for the crate with the window's fonts alone, and Skel's own license
  for its own crates.
- **`--read-only` makes a run change nothing, and Shift+Tab does it in the terminal interface.**
  Asked only to look, a small model sometimes edited files, and the advice was to switch profiles.
  Now [one option](docs/skel/exec.md#read-only) holds whatever the profile allows: commands have
  nowhere to write and no network, nothing is asked, no rule and no earlier yes lets a command out of
  its sandbox, and the model is offered neither `apply_patch` nor `request_permissions`. It is for
  the run alone, so the session resumes with or without it. In the interface Shift+Tab or
  `/read-only` turns it on and off between turns, and in the desktop window Ctrl+Shift+R. The
  window protocol went to 3, so `skel` and `skel-desktop` have to be of the same build. Two edits to
  Core: `sandbox_override_for_first_attempt` takes whether the session is confined, and the
  orchestrator does not run a confined command again outside the sandbox.
- **A session can have ceilings: `--max-requests`, `--max-tokens` and `--max-spend`.** A run that
  nobody watches could send requests for as long as its server took them. Skel now checks
  [before each request](docs/skel/exec.md#limits) and sends no more at a ceiling. An unattended
  run then ends with `turn.limited` and exit code 4. Tokens and money count for the whole session,
  and the same settings can stand under `[skel]` in a profile. **Skel knows no prices**: the model
  catalog holds none, so a ceiling on spending counts with `[skel.price]` in the profile and is
  refused without it.
- **`skel exec` prints the answer, and only `--json` writes JSON lines.** Until now `exec` and a
  prompt that was piped in wrote JSON lines without the option. **A script that reads them has to
  add `--json`.** Without it stdout has the answer alone, and stderr what happened on the way.
- **The exit code says how far a run came.** 2 now also means that Skel refused to begin: the
  arguments, the settings, a policy, or a session that cannot be resumed. Nothing was sent to a
  model then. Such a start exited with 1 before, which stays for what fails after the run began.
  3 is for an approval or an answer that nobody gave, and 4 for a ceiling. The
  [table](docs/skel/exec.md#exit-codes) has them all.
- **Ceilings count what they missed.** After a context overflow that Skel could not recover from, the
  saved session said it had used no input or output, so a resumed run could spend its whole
  `--max-tokens` or `--max-spend` again. In a long session the context also read as nearly empty, so
  the next turn did not compact first. Now the session's use stays and the context reads as full. An
  answer that was cut off counts too, with the usage its server reports. A session saved after such
  an overflow by an earlier build still counts from zero.
- **`skel init --force` never overwrites an earlier backup.** If `NAME.config.toml.old` is there, the
  profile it replaces becomes `.old2`, and so on.
- **A tool result that changed inside a saved compacted view stops a resume.** Skel now stores a
  digest of each result as it installs the view. This closes finding 6 of the
  [code audit](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel/code-audit.md). Core edits:
  `context_manager/history.rs`, `session/mod.rs` and `session/guardian_checkpoint.rs`.
- `skel init` writes a profile for a model server that runs on this device, with the model it has
  loaded and its context size. It replaces copying and editing `local.config.toml`.
- `skel doctor` checks the settings files, the sandbox, your model servers and where keys are kept,
  and exits with 1 if a check failed. Neither command uses a token, sends a key or contacts a hosted
  service. Both warn of a key written into a settings file, and of a key file or login that others
  on the machine can read. A Skel home that is newly made is readable by you alone.
- **Old sessions and worktrees can be cleaned up.** `skel sessions prune` lists sessions last used
  more than 30 days ago, what ended ones left behind, and the worktrees Skel made that no session
  needs. `--apply` removes them, and `--branches` also deletes merged branches. A session that runs
  and a worktree with uncommitted work or a commit on no branch stay. Until now Skel never deleted a
  worktree, and without `--apply` it still does not.
- **A session can be exported.** `skel sessions export ID --patch` writes what it changed for
  `git apply`, and `--trace` its record for a bug report, without recognized keys, your folders,
  your user name and the machine's. The conversation stays in it, so read it before you send it.
- CI fails if the desktop window, WezTerm or anything else from outside `codex-rs` and `skel` becomes
  part of what `skel` is built from, if one of the three Stateright models is gone, and if a fixture script
  checked nothing.
- A [release workflow](docs/skel/release.md#publish-a-release) builds, tests and publishes binaries
  with checksums for Linux x86-64 and macOS arm64 when a version tag is pushed.
- Skel formally stopped following upstream Codex. It takes only
  [selected security fixes](docs/skel/upstream.md).
- The plan, the history, the two assessments and the upstream README moved from the root into
  `docs/`.

- **Compaction keeps more of what the model needs.** Every earlier summary used to be dropped, and
  one long paste could push out a short correction while the first message still gave the old value.
  A long session now loses fewer decisions and changed files.
  - **Extras where there is room.** An automatic pass also keeps earlier summaries, marked as older
    records, short older user messages and, after a step that ran nothing, the last step that did.
    They are added only if the view with them is at or under half of the trigger. A manual
    `/compact`, a pass after a context overflow and `skel_from_step` get none.
  - **A summary with sections.** The request asks for the task, your rules, decisions, files, state
    and next step, and for what still holds from an earlier summary. After an overflow it is the
    earlier short prompt. `compact_prompt` still replaces both. A summary that would put the view over
    90% of the trigger is cut, head and tail, before the turn ends over it. The `checkpoint` tool
    also asks for decisions with their reasons and for what was tried and failed.
  - **No stale cue.** The fallback's view no longer repeats an old meter reading that asks for a
    `checkpoint` call. Masking leaves its earlier notes and accepted `checkpoint` calls alone.
  - The trigger, the 20,000 tokens for user messages, `skel_from_step` (off) and the token estimates
    are unchanged. `eval_skel_compaction.py`, `eval_skel_compaction_relay.py` and
    `eval_skel_context_length.py` in `scripts` measure what is kept. See
    [the guide](docs/skel/context.md#what-a-view-keeps-when-there-is-room).
  - Core edits: `compact.rs`, `compact_shrink.rs`, `checkpoint.rs`, `tools/handlers/checkpoint.rs`
    and the new `compact_extras.rs`. Outside Core, `codex-rs/history/src/tool_journal.rs` and
    `codex-rs/prompts/templates/compact/`.
- **A crash in the middle of a patch no longer damages the file, on Linux.** `apply_patch` writes
  the new text to a temporary file beside the file, syncs it and gives it the file's name, so the
  file is the old one or the new one. A recorded result now means that the change is on disk. Some
  files are still written in place, such as those with hard links, those in a directory that cannot
  be written, those that you let a patch change outside the sandbox, and every file on macOS and
  Windows. A session that cannot be resumed names the calls that have no result and, for a patch,
  its files. A leftover `.skel-*.tmp` is a write that did not finish. Delete it.
- **Commands in the sandbox cannot read Skel's keys, logins or other sessions.** Under `read-only`
  and `workspace-write`, a command could print `.env` or the saved ChatGPT login, which then went to
  the model in use and into the saved session. Now neither a command nor the model's `read` and
  `apply_patch` can read them, nor Claude Code's login, the prompt history or the databases, also on
  [another machine](docs/skel/routes.md#run-commands-on-another-machine). The Skel on that machine
  has to be this version too. An `AGENTS.md` that links to one of them is skipped with a warning.
  Skel reads them as before, and `danger-full-access` still gives the whole disk.
- **A background command that has ended is no longer taken for one that runs.** For a moment, while
  the system cleaned up its last process, Skel could see the command as ended and then as running
  again. This also made a Core test fail at times.

- **A project's own permission settings no longer stop Skel from starting.** When a trusted
  project's `.codex` folder loosens the sandbox, changes approvals or the command environment, or
  adds command rules, Skel starts with your own permissions and rules, and warns once with what it
  left out. The project's `AGENTS.md`, its trust and settings such as the effort still count, and a
  sandbox that is certainly stricter still applies. **An unattended run that counted on the refusal
  now goes on with the profile's permissions**, so give the profile the strictest ones that the run
  needs. A project can also no longer turn off the question before input to a command outside the
  sandbox. `exec` and `--plain` no longer print a start warning twice, and they show control
  characters in it as text.
- **A hosted service is known by its address, and a model can run on another machine of your
  network.**
  - **Hosted services.** A provider of any name at an HTTPS address on a public host name is hosted,
    on Responses or Chat. Its `env_key` names a variable of its own, such as `DEEPSEEK_API_KEY`.
    Until now all services on a wire shared one variable, so one company's key could be sent to
    another. `hosted_responses` and `hosted_chat` still work with their old variables, and their
    sessions resume.
  - **Keys.** No command, alert command or `ssh` sees a variable that any profile in the Skel home
    names as `env_key`, whichever profile runs. Name none that your commands need. A server on this
    device or on your network does not start with a variable that the home names for another host,
    so a copied profile cannot hand it a hosted service's key. A hosted service that shares its
    variable with another host starts with a warning.
  - **Your own network.** A server at a private IP address with a port, such as
    `http://192.168.1.20:8080/v1`, has a route of its own. Skel reaches it past proxies and says
    that it is another machine. Over plain HTTP that network can read the conversation, and Skel
    says so at each start. Host names over plain HTTP and public addresses are still refused.
  - A start-up warning is said once and no longer twice.
  - Core edits: `client.rs`, `client/chat.rs` and `client/http_transport.rs` treat such a server as
    they do one on the device. Outside Core, `model-provider-info` has the new kind of route.
- **Fewer refusals at start and on resume.**
  - **`--profile` is needed only where there is a choice.** Without it Skel takes the profile of the
    session that `resume` goes on with, then `default_profile` under `[skel]` in your own
    `config.toml`, then the only profile if its server is on this device or your own network, and
    prints which and why. A hosted service can cost money, so it is never taken just because it is
    the only profile: name it with `--profile` or as `default_profile`. Every profile whose provider
    is Claude Code or ChatGPT still needs its confirmation option on every run, and
    `--confirm-legacy-route` still needs `--profile`. Over SSH the other machine chooses.
    `thread.started` of `exec --json` also has the `profile`.
  - **`skel resume` alone, without a profile, resumes the session last used in the folder**, or says
    why that one cannot go on.
  - **A session resumes under an approval policy that asks more**, such as `on-request` after
    `never`. One that asks less is still refused.
  - **A refused resume says what changed**, with what it was and is now where the record can show
    it, and names the folder of a session that belongs to another one.
- **Claude and ChatGPT profiles are easier to keep.**
  - **A Claude session goes on after Skel moves to another Claude Code version.** On resume Skel
    says which version it began under. Until now each new version refused every earlier session.
    Another provider, model or account is still refused. When the pinned Claude Code is not
    installed, the message names the path where Skel looked.
  - **A profile is known by its `model_provider`, not its file's name**, so you can have several
    Claude or ChatGPT profiles, each with its own model. Every one still needs
    `--verified-credits-disabled` or `--verified-chatgpt-account LABEL` at each launch, and gets the
    same checks. A running session that can detach checks this itself for every terminal that joins,
    so an older Skel, which does not pass the option on, cannot join a Claude or ChatGPT session.
- **A project can no longer have Skel send a file of yours to the model's server.** Skel leaves out
  a project's `model_instructions_file`, `experimental_compact_prompt_file` and `log_dir`, with a
  warning, and opens no agent file of a project. Skel itself runs outside the sandbox, so the first
  two could name any file you can read. Put project instructions in `AGENTS.md`. A resumed session
  uses the instructions that your settings name now, not custom ones that it recorded.
- **Early limits are gone** that had lost their reason or never had one.
  - **Context windows.** ChatGPT sessions use the model's own window, not 65,536 tokens. Listed
    models, DeepSeek among them, use the window that is published for them, not at most 272,000. For
    a model Skel does not know, `model_context_window` may be any size.
  - **Claude Code.** Any Claude plan and any Claude model by its full name, not a Team seat with
    Haiku or Sonnet. You check that usage credits are off, and `--verified-credits-disabled` says so.
    The old name of the option still works. Skel still sends nothing while Claude Code reports that
    credits are on. Keys and proxies in the environment no longer stop a start, as they never reach
    Claude Code, and a later version may be installed beside the pinned one.
  - **Servers.** Hosted Chat takes any base path, as OpenRouter's `/api/v1`. A device server may be
    at `localhost`, have any base path and want a key of any name, which commands do not see.
  - **Resume** goes on after a change of the profile's name or the output limit, or to a stricter
    sandbox, and names what else changed. Earlier sessions still resume. An older Skel cannot open a
    session that this one began.
  - **Commands can run on another machine**, named in `environments.toml` or
    `CODEX_EXEC_SERVER_URL`, with the new `skel exec-server` on the other end. Skel refused both.
    Skel's prompt no longer says that the work is coding, in a terminal or in a repository.
  - Core edits: `thread_store_builder.rs` passes a comparison of routes in place of a list. Outside
    Core, `SessionRoute` has the settings by name, and `exec-server` can leave out all environments
    but the default.
- **Long and slow answers are kept.** Both used to be thrown away, and could be requested up to five
  times.
  - **A long answer arrives whole.** Skel holds a response until it is complete, and more than
    65,535 pieces failed as a broken stream. Pieces of the same text are now joined. A response
    with more than 64 MiB of streamed text ends the turn once, with the reason. On Chat the limit
    is 64 MiB of the stream itself, about 240,000 tokens; it was 16 MiB.
  - **Keep-alive comments count as a sign of life**, on both HTTP APIs. DeepSeek sends them for up
    to ten minutes while a request waits. A server that sends nothing else for six idle limits, 30
    minutes by default, ends the turn. A silent connection still ends after one limit.
  - Core edits: `client/response_delivery.rs` and the one place in `client.rs` that reports the
    limit.
- **A full context said in other words is recognized.** When a server reports a full context only in
  its message, Skel summarizes and tries the step once more, as it did for OpenAI's
  `context_length_exceeded` code and llama.cpp's error type. Before, the turn ended with the raw
  JSON. It knows the wordings of DeepSeek's Chat API, vLLM, OpenRouter, Mistral, Together, LM
  Studio, Ollama, xAI, Gemini and Anthropic behind a proxy. Any other 400 is still an invalid
  request, and a server that stays full ends the turn after one summary request. No live server has
  been tried. The guide now names `model_auto_compact_token_limit` as the way to compact earlier and
  gives what DeepSeek's trigger of 943,718 tokens costs. The DeepSeek profile has a commented line
  that restores 244,800.
- **A busy server no longer ends the turn.** After a 429, a 5xx or an overload that gives no delay,
  Skel sends the same request again after about 1, 2, 4, 8, 16 and then 30 seconds, within the retry
  limits: four times by default. A 429 without `Retry-After` used to end the turn at once, and four
  retries of a 503 took 3 seconds. A used-up quota or balance, a rejected key and a bad request
  still end it. A used-up balance is recognised at the top of the body, under a 5xx and inside a
  stream too, and the error then says so. A limit per minute that is worded like a spent plan is
  still waited out.
  - **The wait is shown** and counts down in the terminal interface and the window, as in
    `api.example.com is busy · retrying in 28s (1/4)`. Esc stops it.
  - **`retry-after-ms` is read** as well as `Retry-After`. If a server asks for more than five
    minutes, the turn ends at once and says when to try again. A delay of zero or a time that has
    passed counts as none.
  - **`--json` says more**: `request.retrying` has `wait_ms`, `attempt` and `limit`, and
    `turn.failed` has a `cause` and, where the server gave a time, `retry_at`.
  - **A failed request in `skel exec` or at the plain prompt** is no longer told to the model as an
    interruption by the user.
  - The DeepSeek example profile uses the default retry limits, not 2. `skel` and `skel-desktop`
    have to be of the same version, as the window protocol went to 2.
- **A full disk or a cut-off file costs less.**
  - **A session file cut off inside a character**, such as `é`, can be resumed. Skel skips that
    line as it skips any other that was cut off. The bug is
    [open upstream](https://github.com/openai/codex/issues/36802) too.
  - **`apply_patch` keeps the old file when it cannot write the new one.** It used to empty the
    file first. Now it takes the space for what is added before it replaces an old byte, and puts
    the old bytes back if a write fails. A crash in the middle of a write can still damage the file
    on macOS and Windows, and on Linux where the file is still written in place. The error also
    gives its cause, such as `No space left on device`.
  - **A warning says when a session cannot be saved**, and another when it is saved again. Until
    now only the log had it.
  - **Tool calls that could not be saved are recorded as not run**, and the session goes on once
    it can be saved. Before, it refused every later call. If Skel ends before then, such a session
    can still be refused on resume.
- Fixed five small faults: `read` says why it failed, a patch can touch line 1 of a file with a
  byte-order mark and the file keeps the mark, sign-out says when nothing was revoked at ChatGPT, a
  command's wall time includes starting it, and one warning at the start names settings that Skel
  leaves out, such as `[mcp_servers]` and `notify`.
- **Tool output follows the model's context window**, not a fixed 20,000 bytes. One call gives an
  eighth of a known window, from 4,096 to 100,000 bytes: a 1,500-line file takes a million-token
  model one `read`, not four, and a page no longer fills most of an 8,192-token window. A shell
  result stops at 40,000 bytes, as its whole output is saved. A model whose window is a guess keeps
  20,000 bytes.
  - **`tool_output_token_limit` works above 10,000 tokens.** It was silently capped there. The
    Claude route takes 100,000 at most. A project can set it only up to your own limit, or up to
    10,000 if you set none; a larger one is cut with a warning.
  - **The marker in cut output gives the range**, `offset=A limit=N`, so the model does not read
    again what it already has. Earlier sessions still resume.
- **A patch that does not match says more to the model**: the closest lines of the file, whether
  the text is in another place, and whether the patch has the line numbers that `read` shows.
- **The guard against a model that repeats itself** also covers `--ephemeral` runs. It now stops a
  wait that fails each time, such as `wait_command` on a process that does not exist, and the same
  patch applied over and over with the same results. It no longer stops a model that polls with
  `sleep` or `wait_command` as a call of its own. The model is told that a refused call runs again
  after other work. `skel_repeat_guard = false` under `[features]` turns the guard off, and a
  session resumes with it or without it. Only your own settings can turn it off, not a project's. A
  project that switches any feature but `skel_tools`, `skel_prompt`, `skel_checkpoint` and
  `skel_from_step` has its settings left out, with a warning.
- **A model that repeats itself is stopped.** The third time that it makes the same calls and gets
  the same results it is warned, from the sixth on they are not run, and after three such steps the
  turn ends. The session goes on. Rounds of up to eight calls and calls that were refused count too.
  Waiting, another result and a call after a different patch do not. The guard and its limits come
  from [Plank](https://github.com/aovestdipaperino/plank).
- **A folder that vanishes no longer stops a sandboxed command on Linux.** With a deny-read glob in
  the permission profile, such as `"**/*.env" = "none"`, each command first scans for the files to
  hide. If a build or another command deleted a folder during the scan, the command did not start.
  Skel now starts the whole scan again, up to eight scans in all. A command still starts only after
  a scan without any error, and a folder that may not be read still stops it at once. This is Skel's
  own fix: upstream Codex has the same fault at `8d0a7eb1f0`.
- Reviewed upstream Codex again on 27 December 2026, `f8cc658d46..8d0a7eb1f0` (through
  [#71045](https://github.com/openai/codex/pull/71045)). There was nothing to port for Skel's
  routes. The engine commits since the fork were listed again, and the diffs of those that looked
  like fixes were read. The stock terminal interface and app server were not reviewed. Future
  reviews should start from `8d0a7eb1f0a8ba687a76315b88b44748ad3c73dd`.
  - **Not applicable:** the MCP fixes (#67948, #69833, #68335, #70628), as Skel cleared every MCP
    server then; #68315, #69042, #69151, #69207, #69198, #68887 and #69894, which concern features that
    Skel keeps off or build on such changes; #69975, whose count of image sizes is
    behind a feature that is off; #68979, as no
    Skel route uses effort overrides; #68815 and #68771, as Skel does not use that thread search or
    history.
  - **Left out on purpose:** #69830 would hide Skel's "sign in again" message. #70124 saves one
    request in a window of milliseconds and conflicts with Skel's code.
  - **Tests only:** `11be221f5a` ([#70312](https://github.com/openai/codex/pull/70312)) stops a
    false reconnect in the tests of `codex-exec-server`. Skel's own change gives an MCP startup test
    more time on a slow runner.
- Skel opens only the database it uses, `state_5.sqlite`, the index of saved sessions. It no longer
  creates `logs_2`, `goals_1`, `memories_1` and `queue_1` in its home, and a fault in one of them
  no longer leaves a session without its index. The first start in a new home is faster. Files
  that an older version left stay in place.
- **Skel says at the start when the Linux sandbox cannot work**: bubblewrap is missing, or the
  system keeps it from making user namespaces.
- **`skel sessions --find TEXT`** lists the sessions in which you or the model said TEXT, in any
  case, and shows the place under each. It keeps to this folder unless you add `--all`, and works
  with or without ripgrep, and over `--ssh` where the other Skel has it too. Outside Core, the
  search in `rollout` no longer counts what Skel itself tells the model, ignores your ripgrep
  settings, also reads a file that a crash left with NUL bytes, and names a file it cannot read.
- **`/copy` has no dead ends.**
  - **Without a clipboard tool**, on Linux none of `wl-copy`, `xclip` and `xsel`, it asks your
    terminal as it did over SSH, tmux and GNU Screen included. It promises nothing, so paste to
    check. It used to say that it could not copy.
  - **`/copy FILE`** writes the last answer, as the model wrote it, to a new file. A name that is
    no whole path starts at the folder you ran `skel` in, and `~/` is your home. A file that is
    there is never replaced, and the command stays to be given another name. No model can ask
    for this. Over `--ssh` the file is on the other machine, and the notice says so.
  - **An answer over 100,000 bytes**, which no terminal is sent, names `/copy FILE`.
  - A session that runs on after an update needs both its own Skel and the one in your terminal
    to know `/copy FILE`. It is refused where one does not.
- **The message box edits whole characters, as people see them.** Left, Right, Delete, selecting and
  Up and Down no longer stop inside an accented letter that came in parts, an emoji of several or a
  flag. Backspace takes a separate accent off its letter first, and an emoji or a flag whole.
  - **Shift+Enter is named for a new line only where the terminal confirms it.** Elsewhere it can
    arrive as Enter and send half a message, so the hints and `/help` name Ctrl+J.
  - **The cursor stands right after a joined emoji**, such as a family, in terminals that say they
    draw it as one (mode 2027). Elsewhere its place is as before.
- **The desktop window**
  - **shows a notification** when Skel needs you, is done or stopped on an error while you look
    elsewhere. It follows the terminal's settings, and names only the folder.
  - **keeps what you wrote and did not send** with its session, also after you quit, and ↑
    reaches what you said in this folder in other sessions.
  - **takes comments on changed lines**, and sends them as one message.

- **The desktop window can be drawn larger, and its list of sessions narrowed.**
  - **Size.** Ctrl+= and Ctrl+- go from 80 to 200 percent, Ctrl+0 is the normal size, and the
    window remembers it. It also follows the text size of the system, which it ignored. A larger
    size never leaves a window fewer than 320 by 380 points, so that a question stays in view.
  - **Filter.** A list of more than eight sessions has a field that keeps those with every word in
    what was asked first, the folder or the profile. Esc empties it. What is written there answers
    no question and is never sent.
  - **Long questions** leave more room for their answers in a low window.
- **The whole desktop window works without a pointer.** Ctrl+D puts the keys on the changes: arrows
  go through the lines, `[` and `]` through the files, and Enter writes a comment. Enter starts a
  session in a new window, Ctrl+O shows thoughts, and the session menu copies the last answer. `?`
  alone in the message box shows the keys. A question no longer takes the keys from someone who
  writes a comment, where a typed 1 could allow it.
- **A desktop window**, at first for Linux only. [`skel-desktop`](docs/skel/desktop.md) shows a session in a window:
  chat, commands and diffs, approvals, saved sessions, profiles and how an account stands, in the
  colours and words of the terminal interface. It draws with OpenCode's `session-view` on Rune, in a
  workspace of its own, so Skel gains no graphics dependency.
  - **`skel --window`** is its engine. The two exchange lines of JSON, and a window that is gone ends
    the session as a closed terminal does.
  - The new crate `skel-events` holds what an interface is told and asks, the palette and some
    wording, which moved there from `skel-tui`. The terminal interface behaves as before.
  - **A Claude login that is signed out is told as that.** The real CLI fails then, which Skel
    reported as a failed subprocess. A wrong account and credits that are on are told apart too. No
    check changed.
  - An approval takes a yes until the session ends only where it offered one.

- With someone at the screen, the model is told to request approval for a command that the sandbox
  blocks, such as one that needs the network, and not to say that it cannot be done.

- **Chat works with what common servers send.** A turn no longer fails when a server adds thinking,
  fields that Skel does not know, or token usage in another place, as llama.cpp, Ollama, LM Studio,
  vLLM, OpenRouter and DeepSeek do. Thinking shows as it is written and is saved with the session.
  When token counts disagree the larger total counts, so compaction starts earlier. Every check on what may run is as strict as before, and an error now
  says which field or finish reason was wrong. Core edit: a comment in `client/chat.rs`.
- **Unused files from stock Codex are gone:** four scripts, the file-size list, the update notices
  and the archived issue forms. Nothing in Skel used them, and the history keeps them.
- **Groundwork for the benchmark.** [`bench_skel.py`](docs/skel/benchmark.md) runs tasks through a
  Skel build, stops before a request that could pass the spend ceiling, and labels each attempt as a
  pass or as a failure of capability, time limit or environment. It is checked offline only,
  and there is no live mode yet.
  - **The JSONL records say more.** `stop_reason` ends with the HTTP status when there is one, as in
    `failed:http_connection_failed:402`. `thread.started` has `sandbox`, `ok` or `unavailable`,
    unless commands run on another machine.
  - **The live DeepSeek checks** interrupt a stage that runs out of time, and print what it spent.
- **A wrong call on Chat no longer ends the turn.** When a call names an unknown tool, has a wrong
  argument or holds a patch that cannot be read, no call of its group runs. The model is told why
  and can send it again, as on Responses. `--ephemeral` sessions still end the turn.
  - **Token usage.** Hosted Chat asks the server for it, so the meter and compaction go by the
    server's count. For a server that refuses the option, set `stream_usage = false` under the
    provider's `capabilities`. The error says so.
  - **Errors inside a stream** show the server's own message. A rate limit or an overload that comes
    before any output is asked again after a wait.
  - **The guard against loops** counts refused calls of every tool, on every route.
  - **A model that makes only wrong calls** is stopped after eight steps in a row in which none ran,
    even if each call is another one. This holds on both APIs, but not in `--ephemeral` sessions.
- **Skel's guide is short again.** [The guide](docs/skel/README.md) has what you need to use Skel,
  and is far shorter than its former 3,000 lines. Sessions, scripts, routes, context, tools, each
  subscription, testing and the run records have pages of their own beside it, with their text
  unchanged apart from corrections. `scripts/check_links.py` checks every link between the
  documents, in the suite and on every pull request.
- **The project page is new.** [README.md](README.md) opens with what Skel is, a real picture of it
  at work and how to try it. The qualification notes, the routes and the roadmap moved to [Where
  Skel stands](docs/skel/status.md), and [`local.config.toml`](docs/skel/local.config.toml) is an
  example profile for a model server on your machine.
- **Building or installing Skel from source fetches about 42 MB less.** Cargo cloned a Bazel
  repository that only a test helper used. The helper's Bazel half and that dependency are gone.
  Skel itself is unchanged.
- **Project instructions are read only from inside the project.** A cloned repository could carry an
  `AGENTS.md` that is a link to `~/.ssh/id_ed25519` or `/proc/self/environ`, and Skel sent that file
  to the model and saved it in the session. Now a project's instruction file counts only if it
  really is inside the project, also on [another
  machine](docs/skel/routes.md#run-commands-on-another-machine). Others are skipped with a warning,
  and instructions that fail to load now give one too. Links inside the project work as before, and
  so do your own instructions in the Skel home.
- The code for the databases that Skel stopped opening is gone: the stores for goals, logs, memories
  and queued messages, about 14,000 lines with their tests. Saved sessions and settings work as
  before, `log_dir` is still accepted, and database files that an older version left stay unchanged.
- **Claude: a missing usage page no longer stops a message.** Claude Code often has none, and
  Skel took that for credits that might be on. It still sends nothing when the page shows credits,
  and ends the turn when an answer was paid with them. After that, or another billing failure, it
  needs the page again.

- Skel holds less memory and waits less between a model's steps. The changes come from a
  comparison with [localix-cli](https://github.com/localixai/localix-cli). The first is a
  build setting; the next three are small edits to Core and its session store.
  - **The release build is made for size**: full link-time optimization, one codegen unit
    and `opt-level = "s"`, with the image decoders still built for speed. Function names stay
    in the binary, for crash reports; line numbers go. The build takes about twice as long.
  - **The model connection is kept.** On the device route it was made again for every request,
    and elsewhere for every message. It is now kept for the next one, as long as the account,
    address and settings are the same and the last answer came in full. The device route
    still uses no proxy, follows no redirect and shares no connection with another route.
  - **Calls that cannot change anything run side by side**, up to eight at a time: `read`, and
    commands in a sandbox with no network and nowhere to write, unless a rule, an approval or
    `allow_unix_sockets` could let them reach further. This happens in read-only sessions
    alone; sessions that edit run each call after the one before, as they did. Results are still
    [synced one by one, in order](docs/skel/sessions.md#after-an-interrupted-command).
  - **A session is no longer copied into `thread_history_1.sqlite`** as it runs. Skel never
    read that copy. Core makes it from the session file when something needs it, such as a fork.
  - In a build that uses glibc, all threads share at most four heaps, where there were up to eight a core.
  - The name of the system, which each request carries, is looked up beside the rest of the
    start. On Linux that runs other programs, for which the first request used to wait.

- `/ps` stays open when the marked command ends and leaves a server running. The shell of a
  command such as `serve &` can end a moment after the turn. The list then closed, so Ctrl+X
  went to the message box and stopped nothing. The command now keeps its place on the list, and
  one that was asked to stop still says so. The `left_behind` case of the
  [terminal fixture](scripts/verify_skel_tui.py) failed on most runs of a release build because
  of this. Pull requests test an unoptimized build, which was too slow to show it.
- The terminal interface takes over what
  [opencode-native does better](docs/skel/opencode-native-comparison.md), in Skel's own look.
  - **Formulas are drawn** in answers: `$O(n \log n)$` reads as O(n log n), and a fraction or a sum has
    rows. A price or a variable with a dollar stays as it is.
  - **Mermaid flowcharts and sequence diagrams are drawn.** Ctrl+O shows the source. The layout is
    OpenCode's code, in the new crate `skel-draw`, with a bound on its work and two of its faults fixed.
  - **`@` finds more.** Letters that begin words count first, so `@apptest` finds `app_tests.rs`. Folders are
    offered, and lines can follow a name: `@apptest#20-40`.
  - **The up arrow and Ctrl+R** also find what you said in this folder in other sessions. The messages are
    in `SKEL_HOME/prompts.jsonl`, for you alone. `persistence = "none"` under `[history]` turns that off.
  - A `/* … */` comment over several lines is coloured as one.

- Features in Core that Skel never runs are deleted, about 98,000 lines, tests included. This
  amends the plan's decision to [keep Core whole](docs/skel/decisions.md#keep-core-whole). Skel
  had them switched off, and what it sends to a model is unchanged.
  - **Real-time voice**: the engine, its endpoint, prompts, history and settings in Core,
    `codex-api`, `codex-prompts`, `codex-thread-store` and `codex-backend-client`.
  - **The review task** and the helper thread that ran it. Guardian does not use them and stays.
  - **The tools with which a model starts and steers other agents**, and their shared message
    board with its six crates. The code that runs a tree of agents stays, since every
    session, Guardian and shutdown go through it.
  - **Parts of plugins, connectors and apps**: the tools that suggest and install plugins,
    plugin sharing, search, removal and measurements, the lists of connectors, the approval
    sentences written for ChatGPT apps, and the record of which app call made a widget.
    The rest is tied to MCP, skills and hooks, and stays.
  - **Nothing in a Skel home has to change.** Every key in `config.toml` and every feature
    name is still accepted, though those of the deleted features do nothing. Sessions
    saved before resume, and an older Skel can resume those saved now. The first resume of
    an older session saves one extra line, which the model does not see.
  - **Two rare differences.** A session that stock Codex saved in the middle of a voice call
    keeps its transcript, but the model is no longer told that the call ended. Under a
    managed policy that forces apps, plugins and tool suggestions on, with a ChatGPT
    sign-in, Skel no longer fetches recommended plugins and names them to the model.
  - The suite now also tests the crates this work changed: `codex-backend-client`,
    `codex-connectors`, `codex-core-api`, `codex-core-plugins`, `codex-mcp`,
    `codex-plugin-archive-verification`, `codex-plugin-materialization` and `codex-prompts`.
    Core's tests run with agents off, as Skel does.

- Backported three upstream Codex fixes on 26 December 2026. Reviewed
  `968b740042..f8cc658d46` (through #70646), and by subject the commits since the fork
  that earlier reviews had left outside the sandbox crates. Future backports should
  start from `f8cc658d46`.
  - **Session logs are private.** `f8cc658d46`
    ([#70646](https://github.com/openai/codex/pull/70646)) creates session logs and the
    session index for their owner alone, whatever the umask. Before, another user of the
    machine could read them if the Skel home let them in. Files and folders that exist
    keep their permissions.
  - **A long prompt counts before it is sent.** `78fb2490c0`
    ([#68618](https://github.com/openai/codex/pull/68618)) adds the text of a new prompt
    to the count that decides whether to compact before the turn. Attachments are not
    counted. Unlike upstream, a prompt that reaches the limit by itself does not cause
    it on Skel's stateless routes, where the history would lose detail and the request
    would still be over. If that request overflows, Skel compacts and tries again as before.
  - **A cancelled start cleans up.** `7a0bcab556`
    ([#70552](https://github.com/openai/codex/pull/70552)) finishes and discards a
    session's pending log writer when the start is cancelled.
  - **Skipped:** `d2b390ba43` (#69968), which rebuilds a damaged history index. Only
    realtime voice reads that index, and a session with a damaged one resumes without
    fault. `7ada251c7e` (#69901), since Skel already limits the wait for a response
    on its own routes. `e8885eca33` (#70554), a dependency downgrade in the Linux sandbox
    with no reason given. No other commit in the range touches the sandbox or network
    crates.

- Four faults in the terminal interface are fixed. They were found while
  [Proptest, Shuttle, Kani and Miri were tried](docs/skel/verification-tools.md) on the
  interface, on one crate's pipe code and on one rule of patches. None of the four tools is part
  of the suite: there, plain tests catch what they caught. The rest of Skel was not tried.
  - An answer in a script of more than one byte a letter, such as Vietnamese, Greek or Japanese,
    is shown at an even pace. Where a frame's share ended inside a letter, all that had come was
    shown at once.
  - A second editor (Ctrl+G) or stop (Ctrl+Z) right after the first no longer waits a second
    before it has the keys.
  - The command that begins a new session, which a full context shows, leaves out a folder whose
    name a terminal cannot show as it is, as the command that resumes does.
  - A tab in the name of a code block is drawn as a space. It made the row wider than it was
    counted.
  - One test now sends text that would drive a terminal through every event, card, panel and form
    of Markdown, and fails if any of it is drawn as more than text.

- The terminal interface is safer and clearer at an approval, after a critique of all of
  its states.
  - A card for a command that leaves the sandbox, or runs in a wider one, says so in red
    and opens with "No" marked. Enter alone refused nothing before: "Yes, this once" was
    always the marked row. Press 1, or an arrow and Enter, to allow it.
  - A card that asks for more permissions, for a command or for the turn, does the same.
    Enter alone allowed `network on` or `may edit /srv`.
  - Ctrl+O opens and folds the last turn's output and thoughts while a card is open. It
    did nothing there, though the rows above the card named it.
  - A yes that lasts for a command in another folder names that folder, where it said
    "this folder".
  - Words typed while a card is open show under its choices. They were kept, but nothing
    showed them.
  - Enter no longer cuts off an answer that is being written. The message waits until
    the answer is whole, then Skel reads it next. A thought or a running command is
    still interrupted as before, and Tab still keeps a message for the end of the turn.
    Up takes a message back while it waits. When the answer breaks off, what waited is
    told at once, so messages keep the order they were sent in.
  - The marked row of a list or a card has `›`. The `╱` is only for what is yours, and
    the context meter marks its 85% reading with a tick.
  - The colours are five hues now. Failed is a crimson and no longer a red next to the
    brand's rust, waiting is a gold, done is greener, and names and code are bluer.
  - Less is drawn around the composer. Its rule is grey. The footer shows the context
    as a number, and draws the meter from half full. After the first message the row
    under the composer names only `? keys`. The header no longer repeats what Skel may
    do, which that row says. A turn's tally has its time and what it did, without
    tokens, which `/status` has. A read of a whole range has no count of lines.
  - The composer has one plain rule over it. What Skel may do and what the keys do are
    on a row under it, and the model is in the footer, so both edges of those rows are
    straight. A card is drawn the same way.
  - A result is said once. A failed or stopped call has its sign and no word after
    it, a tally has its sign and its time, and a turn that only answered has no tally.
    Still going is `○` and stopped is `□`, in one thin stroke with `✓` and `✗`.
  - The words beside the logo stand at its middle, a card's choices line up with the rest,
    and `/help` and `/status` share a column.
  - After a live run on the Claude Code route: a command's time is the one seen in the
    interface where the engine reports none, and no longer `0ms`. The clock of a turn and
    of its calls stands while a card waits for you. A command that exits with an error
    keeps its `✗`, but its exit code and the count in the tally are grey. A failure
    without advice of its own says that your message is kept and that "go on" tries again.
    The header says `Anthropic · Claude Code's login` where it said `team`. A missing
    `claude` profile is reported before the missing option, and the farewell no longer
    says that Skel cannot check paid usage on that route.
  - Hints say more: what Enter does at the list of keys, where the rest of a long request
    is, and commits ahead and behind in words where there is room. A `?` can be sent by
    itself with Esc, then Enter.

- On the experimental Claude Code route, a call with a wrong argument no longer ends the
  turn. Skel checks every call of an answer against its tool, and a patch against the
  patch format, while Claude Code still waits for the results. If one is wrong, none
  runs: each gets an error that says what is wrong, and Claude answers again in the same
  process. A third wrong answer in one step ends the turn.
  - A call to a tool that does not exist, or with arguments that are not JSON, still ends
    the turn. Claude Code answers those itself and asks the model again before Skel has
    read what paid.
  - Claude's thoughts show as they are written and stay in the transcript, folded, as
    on the other routes. Skel asks Claude Code for summaries, saves them with the session
    and sends them to no model. They were dropped before.
  - `model_reasoning_effort` and `/effort` choose low, medium or high. It was always medium.
  - A turn that ends says why and what to do: the plan's limit and when it resets, an
    overloaded API, a conversation that is too long, a rejected login, another version of
    Claude Code. Most of these gave the same "check failed" line before.
  - The Stateright model has answers with a wrong call. Two new properties: every call
    of such an answer gets an error and none runs, and no answer is sent back before
    something said what paid.
  - The check for usage credits refused a prompt whenever Claude Code gave no usage
    page at that moment, with a message that said credits were on "or could not be
    checked". A live session lost every other prompt this way, though credits were off.
    Skel now says which it was: credits are on, the page could not be read, or the login
    has no Claude plan. It sends nothing if the page says that credits are on.
  - A conversation has 976,000 tokens, not 65,536, and no limit of 256 KiB. Both were
    left from when a process answered once. Skel no longer sets
    `CLAUDE_CODE_DISABLE_1M_CONTEXT`, with which Claude Code stopped at 176,000. The new
    size is what Claude Code takes for both models, measured with the real CLI. When a
    conversation is called too long, Skel shortens it and asks again.
    - A long conversation uses up the plan's limit faster. Whether a Team seat is
      charged for the part above 200,000 tokens is not known. If Claude Code reports that usage
      credits are on, Skel sends nothing, and credits that are reported as in use end the turn.
  - Core edits: `client/proposal.rs` for thoughts, the effort and the size of a
    request, one case in `client/chat.rs` that leaves a saved thought out of what a
    model is sent, and the effort passed along in `client.rs`.
- Skel's own prompt, tools and checkpoint are the default for every model and route.
  They were on for `hosted_responses` only, and the checkpoint was refused on Chat and
  Claude Code. `--codex-defaults` brings back Codex's prompt and tools for a session.
  - A session from before this change needs that option to resume, except one that already
    had all three on.
  - The settings `skel_prompt`, `skel_tools` and `skel_checkpoint` still turn off one part.
- The experimental Claude Code route keeps one process for a conversation instead of
  starting one for each step. Answers show as they are written, Claude calls Skel's tools
  directly, and a message sent while a command runs reaches it. It now needs Claude Code
  2.1.355, and takes Sonnet 5.6 as well as Haiku 5.5.
  - Before every prompt Skel checks for usage credits, and sends nothing if they are
    on. Credits that Claude Code reports as in use end the turn. The earlier check missed one of the two fields that say so.
  - A third [Stateright model](skel/claude-code/src/flow_model.rs) runs the code that
    decides what to send, over every order of calls, billing reports, messages, stops and
    restarts in a small bound.
  - Core edits: `client/proposal.rs` and the one place that calls it.
- The terminal interface shows answers and thoughts as the model writes them. It used to
  show them only once the response was whole. What runs and what is saved is unchanged:
  Skel still waits for the whole response, and what is sent to a model is the same.
  - The rule over the composer says what the model does: `Thinking`, `Writing`,
    `Writing a change`, and when nothing came for 15 seconds. A thought says how long
    it took. It shows up to six rows while it is written, not two, and its folded line
    says that Ctrl+O opens it.
  - An answer cut off by Esc or by a message stays on the screen, marked as one that Skel
    will not remember. It used to vanish unseen.
  - The interface's Stateright model has answers that are seen before they are whole.
  - While only an answer grows, the screen is drawn about 30 times a second at most,
    however fast the model writes. A key is still drawn at once.
    What gives words their look is sent once for all of them, not for each.
- Web addresses in answers can be clicked in terminals known to support it.
- The interface writes new rows over the old ones instead of erasing them first, so
  terminals without synchronised output, such as tmux before 3.7, flicker less.
- Fixed text lost from the person's editor. When a detachable session was taken over
  more than once while a draft was open in an editor, or once over an SSH connection
  that was then made again, what had been written was dropped without a word. Each
  draft now waits for its own editor.
- A server that a command starts with `&` is now among the commands in the background:
  under the composer, in `/ps`, where it can be stopped, and in `/status`. It used to
  vanish when its command ended, and a single Ctrl+D then stopped it without a word.
- Esc while the model waits for a server in the background shows that server as
  stopped, as `/ps` does. It used to be shown as failed, with `exit -1`.
- A checkpoint keeps the last step in which something ran, as the guide says, also when
  a refused group or calls that a message kept from starting came after it. It used to
  keep that empty step and drop the work. Core edits: `checkpoint.rs`, and one constant
  in `session/turn.rs`. What the model is sent changes only in such a view.
- A second `/compact` is refused while the first has yet to begin. And a provider that
  uses a call ID again in the next turn no longer makes a running command vanish from
  the interface, or Esc miss it.
- The two Stateright models cost less and find more, and the one of lost connections is
  gone: it ran none of the code. Five cases in the detach and SSH fixtures take its
  place. The [plan](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) has what was measured.
- Core's integration tests run in CI with every change to Core or a crate below it.
- New `scripts/with_slow_shell.py` runs a command where every shell starts late, to find
  tests that count on a quick one. With a delay of one second 26 of Core's integration
  tests failed. They pass now, as do nine more of Skel's own that failed at 1.5 seconds.
  Only tests changed.
- CI runs for a change to a prompt or a profile alone. It skipped every `.md` file, also
  those that are compiled in, and all of `docs`, where the fixtures read four profiles.
- One workflow tests every pull request and ends in a check that can be required, `CI
  result`. One that did not start, as for a change to the docs alone, would have left a
  required check waiting for ever. Core's integration tests are a job in it, and the
  release build, started by hand, has a workflow of its own.
- The Linux workflow runs the suite's three parts at the same time, in a job each. What it
  checks is unchanged. `test_skel.py` takes `--crates` and `--core` for one part.
- The fixtures of the built-in OpenAI route refuse a WebSocket upgrade as HTTP/1.1. They did
  so as HTTP/1.0, which Skel took for a broken handshake and tried again for three seconds
  at every start, so the immediate fallback to HTTP was never tested. The recovery cases
  of that route now take half a minute on a 32-core machine, not minutes, and fail if a
  refused upgrade is tried again.
- A message whose turn fails before Core records it comes back to the composer. It used
  to be in neither the session file nor the composer.
- A server that the person stops, with Esc or in `/ps`, gets up to two seconds to clean
  up, as when the model stops it. It used to be killed at once.
- A single call refused for its arguments no longer counts as the last step in which
  something ran, so a checkpoint after it keeps the work before it. Its result is marked
  in the session file, as `not_run`. And with `from_step`, which no route turns on, a
  checkpoint keeps the summary of a fallback that stands for the steps it leaves alone.
- Ctrl+C while a session starts over `--ssh`, before it is drawn, stops it. It used to be
  taken for a lost connection and tried again.
- Detachable sessions and `--ssh`:
  - `resume --take-over` over SSH takes a session from others once, also when another
    process has the session by the time the connection is made again.
  - A terminal that comes as the session ends, or that reads slowly, hears how it ended.
    It used to say that the process ended without a word.
  - `--take-over` waits for a session that is just starting in another process.
  - A session that ends no longer removes the log or the socket of the one after it, and
    goes on when its first terminal leaves as someone else takes it over. The prompts of
    two people who come at once are kept apart.
- `/effort` chosen three times in quick succession sets the last choice.
- Redesigned the terminal interface as a whole, by the rules in the
  [design note](docs/skel/terminal-interface-design.md). Two rules replace the
  boxes, each state has one sign, each fact one place, and one thing moves. What
  Skel may do is said in plain words. What Skel sends to a model is unchanged, but
  for `/effort` and the reason given with a refused permission request.
  - New in it: `/ps`, `/effort`, `/open` and `/new`, a yes that lasts until the
    session ends, a fuller `/status`, failures that say what to do next, the text
    of a compaction's summary, and `/copy` over SSH.
  - `skel sessions` lists saved sessions with the command that resumes each.
  - Words typed while a card is open go to the draft. Before, `j` and `k` moved
    the mark there and Enter approved.
  - Fixed a card that could take a no for a yes. Many terminals send Escape and a
    key pressed right after it as one, and the card read that as the key alone.
    An Enter that ends a draft no longer answers a card that came before it.
  - A card says when a command would run outside the sandbox, which command gets
    input or wants the network, and both places of a file that moves.
  - The reason given with a refused permission request reaches the model, and the
    printed resume command has `--detachable` and the `--verified-…` flags.
- Added a [gallery](docs/skel/terminal-interface-design.md#how-the-interface-is-built) of the
  terminal interface: its states on one page, in six themes and five window
  sizes, drawn again when a source file is saved. The demo has a `compact` scene.
- New `just clippy-skel` lints Skel's own code. Findings in stock Codex code used to
  stop Clippy before it reached the `skel` crate.
- Updated the Skel Cargo toolchain to Rust 1.101.0, with `anyhow`, `chrono`,
  `encoding_rs`, `spiffe` and `webbrowser`. The suite passes with them on macOS.
- Removed stock Codex's build and release tooling on 24 December 2026, in
  [Phase 7](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#phase-7-simplify-the-remaining-repository): 634
  files and about 117,000 lines. Bazel, the npm workspace, `sdk`,
  `codex-cli`, `patches`, the release scripts and actions under `.github`,
  the archived upstream workflows, `scripts/codex_package`,
  `scripts/install` and `scripts/mcp_conformance` are gone. `third_party`
  keeps the WezTerm license. The last commit with all of it is
  [`bdd6510c89`](https://github.com/ngocdha/Skel/tree/bdd6510c89).
  - No crate was removed and the lock file is unchanged. `just` lost its
    Bazel recipes, `write-app-server-schema` and `test-github-scripts`.
    `just fmt` formats Rust, the justfile and the Python scripts only.
- Added the session features of
  [Phase 7.5](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#phase-75-session-features-and-detach), after ideas
  from [herdr](https://github.com/herdrdev/herdr). What Skel sends to a model
  is unchanged. They are checked on Linux and macOS.
  - The window title shows whether Skel works, needs you, is done or failed.
    It used to be lost after Ctrl+G and Ctrl+Z.
  - [Alerts](docs/skel/sessions.md#notifications) when an approval waits or a
    turn ends while the window is out of focus, by the inherited `[tui]`
    settings, and a command of your own under the new `[skel]` table. An older
    Skel refuses a home with that table in it.
  - `skel resume --profile NAME` without an ID takes the latest session of the
    folder, provider and model. The resume command that Skel prints now has `--cd` where
    it is needed. `earlier_messages` sets how much is shown again.
  - [`--worktree BRANCH`](docs/skel/sessions.md#work-in-a-worktree) works in a Git
    worktree, and makes it if there is none.
  - [`--detachable`](docs/skel/sessions.md#leave-a-session-running) starts a
    session that outlives its terminal, with `skel resume` to come back and
    `skel stop` to end it.
  - [`--ssh HOST`](docs/skel/sessions.md#work-on-another-machine) works on another
    machine and comes back to the same session after a lost connection.
  - The interface's state moved out of the thread that has the terminal, in
    every session. A slow terminal now gets fewer frames, and the session goes
    on while your editor is open.
  - The network proxy never forwards a command to the folder of sockets that
    the sandboxes hide.
  - Two new fixtures, [detach](scripts/verify_skel_detach.py) and
    [SSH](scripts/verify_skel_ssh.py).
- Made the terminal interface easier to read and to find one's way in, after a
  [look at others](docs/skel/terminal-interface-research.md). What Skel sends to
  a model is unchanged.
  - Colours have a shade for a dark and for a light background, each with a
    contrast of at least 4.5 to 1 on the common ones. On white most had about 3
    to 1. `theme` under `[skel]` overrides what the terminal says of itself.
  - Changes are drawn on a background, with their code coloured and what changed
    within a line marked. A failed call has its own mark and shows more of its
    end.
  - `?` shows the keys, and `/help` and `/status` keep their columns in a narrow
    window. The composer takes a shell's editing keys, Up goes by the rows drawn,
    and the prompts shown again after a resume are among the earlier ones.
  - Esc closes a list of files. It used to stop the running turn.
  - A narrow approval card keeps its question and its keys, and a request that
    holds for the whole turn no longer offers "Yes, this once".
- Closed a gap in the sandbox that is as old as the fork. From a linked Git
  worktree, a sandboxed command or patch could write the main checkout's `.git`,
  with its hooks and configuration, when that checkout was in a writable folder
  such as `/tmp`. Code put there runs outside the sandbox later. The same was so
  in a folder below the top of any checkout. Both are read-only now. The stored
  permissions are unchanged, so older sessions resume and requests to the model
  are the same. Checked on Linux and macOS.
- Sandboxed commands can no longer use
  [Unix sockets](docs/skel/sandbox.md#local-services). With network access on they
  could reach systemd or D-Bus, which start programs outside the sandbox for
  whoever asks. This too is as old as the fork. Without network access one-way
  messages still got out, and no longer do.
  - Profiles with network access lose what needs such a socket in the sandbox:
    the keyring, `gpg-agent`, Docker, and servers on a Unix socket that a command
    starts itself. `allow_unix_sockets = true` under `[skel]` brings them back.
  - Older sessions resume, and requests to the model are the same.
  - On macOS network access opened Docker's socket and the SSH agent's in the same
    way. The socket that looks up names stays open there.
- New [demo](skel/tui/examples/demo.rs) of the terminal interface: a
  `skel-tui` example that plays scripted scenes without building Skel or
  asking a model.
- Fixed a flaky test in `codex-exec-server`,
  `helper_rechecks_deny_mask_after_parent_replacement`, which failed in 3 of
  6 runs of its test file on a 32-core Linux machine and passes 20 of 20
  now. The tests that count helper starts do so through a tracing
  subscriber set for their own thread. While one subscriber is registered,
  tracing-core decides whether a span is on by asking only the thread that
  reaches it first, and keeps that answer for every thread. So a test
  without a subscriber that started a helper first switched the span off,
  and the count stayed at 0. The
  [helper](codex-rs/exec-server/tests/file_system/shared.rs) now keeps a
  second subscriber registered, which makes tracing-core ask them all. Only
  the test changed. Upstream Codex has the same helper at `38b5d37585`.
- Skel no longer copies the seven bundled skills into its home or scans the
  skill folders at session start and before each turn. It never showed a
  skill to the model, so requests are unchanged. A `[skills.bundled]` setting
  is overridden.
- New [startup fixture](scripts/verify_skel_startup.py), run with the suite.
  A home with inherited settings for apps, plugins, hooks, an MCP server, a
  notifier, analytics and skills must start none of them, connect only to
  the route's endpoint and offer only Skel's tools. It logs every
  `connect()` through a preloaded library.
- The checkpoint fixture's self-check now asserts that a cold resume sends
  the installed view unchanged, after a checkpoint and after the fallback.
  This closes one of the two open Phase 5 questions. The other is decided:
  the context meter stays on every step. The
  [plan](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) has both.
- New [build report](docs/skel/release.md#build-report) in each CI run's
  summary: graph drift, startup time and waiting memory, and in the release
  workflow the cold and repeat build times and the binary and archive sizes.
  [skel-members.tsv](docs/skel/skel-members.tsv) lacked `skel-tui` and is
  refreshed, as is the [dependency graph](docs/skel/dependency-graph.txt).
- Added a [terminal interface](docs/skel/README.md#use-the-terminal-interface),
  now the default for `skel` and `skel resume` in a terminal. It shows
  calls and their output as they run, renders Markdown, folds thoughts, long
  output and long diffs, takes messages while a turn runs, and shows the
  context meter, tokens and git state under the composer.
  - The new crate `skel-tui`, now in `skel/tui`, is forked from
    [Localix CLI](https://github.com/localixai/localix-cli) (MIT) and laid out
    like [pi-open-tui](https://github.com/OldSuns/pi-open-tui) (MIT). The
    [notice](NOTICE) holds both. It adds four outside crates: `crossterm`,
    `signal-hook`, `signal-hook-mio` and `unicode-width` 0.2.
  - `--plain` keeps the line prompt, which is also used when `TERM` is unset
    or `dumb`. `skel exec`, `--json` and piped input are unchanged.
  - In the interface a denied approval no longer ends the session, a denial
    can carry a reason for the model, and Esc stops a turn without leaving.
  - Core streams a command's output from its first byte. It used to drop what
    a command printed before its start was recorded, so the interface missed
    the first line until the command ended.
  - A second [Stateright model](skel/cli/src/tui/model.rs) runs the
    interface and its bridge to Core in every order that keys and events can
    meet, within a small bound. It found seven faults, now fixed. The
    [plan](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel-plan.md#stage-b-model-managed-context) describes them and how
    useful the models have been.
  - [`verify_skel_tui.py`](scripts/verify_skel_tui.py) drives the binary in a
    pseudo-terminal and runs with the suite.
- Cargo is now the documented release path, as of 24 December 2026.
  [Build, test, package and install](docs/skel/release.md) gives one command
  for each step, the prerequisites, the supported targets and how to audit
  dependencies and upstream fixes. Bazel, the npm workspace and the SDK
  were still in the repository then, and were removed later the same day.
  - `python3 scripts/write_skel_schemas.py` regenerates the config, hook and
    protocol schemas with the stock generators. `--check` fails when a
    checked-in file changes, and CI runs it on every pull request.
  - `python3 scripts/package_skel.py` builds the release binary and writes
    `dist/skel-VERSION-COMMIT-TARGET.tar.gz` with a `.sha256` beside it. The
    archive holds the binary as linked, the licenses, the notice, the README
    and `THIRD-PARTY.tsv`, which lists every outside crate with its license.
    The release workflow attaches it to its run.
  - New `just` recipes: `build`, `release`, `schema`, `package` and
    `install`. The old `just install`, which only fetched the toolchain and
    crates, is now `just fetch`.
  - **Fixed a stale schema.** The protocol's stored export of the rollout
    line schema had not been regenerated since the tool journal was added, so
    it lacked `tool_journal`, the compaction kind and `step_number`. Nothing
    Skel runs reads that export. The [suite](scripts/test_skel.py) now tests
    `codex-app-server-protocol`.
- Backported upstream Codex `0eeaeabf4c`
  ([#70085](https://github.com/openai/codex/pull/70085)) on 24 December 2026.
  The Linux sandbox no longer fails to start when a `deny_read` path is
  missing and Bubblewrap cannot create its mount point. It skips that mask
  only when another user owns the parent, the kernel denies creation there,
  the parent and its ancestors are mount points and no other mount shows the
  path. If the host creates the path later, a command that is already running
  can read it where host permissions allow; the next sandbox masks it. The
  pick applied without conflicts. Reviewed `e22a98b11e..968b740042` (through
  #70431), which is the sandbox review for the Phase 5 boundary. Future
  backports should start from `968b740042`.
  - **No security fixes** in `sandboxing`, `linux-sandbox`, `bwrap`,
    `execpolicy`, `process-hardening`, `network-proxy` or `arg0` in that
    range.
  - **Performance, also backported:** `38b5d37585`
    ([#69891](https://github.com/openai/codex/pull/69891)) keeps one
    filesystem read helper per sandbox launch plan, so two read policies in
    one workspace no longer displace each other, and a read that waits too
    long on a busy helper falls back to a one-shot launch. It also changes
    `exec-server`. `927d8ba2f9`
    ([#69938](https://github.com/openai/codex/pull/69938)) rechecks unreadable
    globs in parallel. Both applied without conflicts. The
    [suite](scripts/test_skel.py) now tests `codex-exec-server` as well,
    so the cache's own tests run. On Linux it skips four of that crate's
    shell-snapshot tests, which fail at the stock Codex commit Skel forked
    from as well and pass on macOS.
  - **Not applicable:** `896e6a6ae9`
    ([#69908](https://github.com/openai/codex/pull/69908)), Windows MXC.
  - **Not reviewed in depth:** the commits outside those crates. By subject,
    none is a security fix. `7ada251c7e` (#69901, idle timeout on Responses
    stream setup), `d2b390ba43` (#69968, rebuilding corrupt thread history
    indexes) and `70f58da0de` (#69975, image sizes in the compaction
    estimate) may be worth porting as correctness fixes.
- Stopping a background server under `skel_tools` gives it up to two seconds
  to clean up after SIGTERM, and returns as soon as it has ended. The stop
  used to kill it after a fixed 50 ms, which cut off slower servers and, on a
  busy machine, some that had not yet run their signal handler. Commands
  without `skel_tools` keep the 50 ms.
- Added `from_step` to the `checkpoint` tool, behind a new setting,
  `skel_from_step`, which is off on every route and needs `skel_checkpoint`.
  With it on, every model step has a number, the context meter ends with it
  (`context: 41,200 of 244,800 tokens (17%), step 12`), and a call that
  names a step replaces only the steps from that one on. Everything before
  it stays as recorded, so the next request starts with the same items. A
  call is rejected when no step has the number, when the step is one of the
  last two, or when the view would be over half of the trigger with the
  earlier steps kept. With the setting off Skel sends what it sent before.
  The number is stored with each step's records in the rollout, outside the
  journal's digest. The Stateright model now numbers its steps and lets a
  call name one, with two new properties, a second bound of five steps and
  four more planted bugs. It has not been checked against a live model. See
  [Replace from a named step](docs/skel/context.md#replace-from-a-named-step).
  Core edits: `checkpoint.rs`, its handler, the builder in `compact.rs`,
  the step number in `session/turn.rs` and one accessor in `session/mod.rs`.
- `skel_checkpoint` came on by default for the `hosted_responses` route
  (DeepSeek) first, after the live check passed on macOS as well as Linux. A profile that names
  the setting keeps its value. It is part of the route fingerprint, so a
  `hosted_responses` thread recorded with it off resumes only with
  `skel_checkpoint = false` in its profile, which is also how to roll back.
- Core tests that need `test_stdio_server` run again. They had been ignored as
  if Skel had removed that program. Run them with `python3 scripts/test_skel.py --integration`.
- A view that Skel builds keeps the reasoning the model sent with each step
  it keeps: both steps of a checkpoint view and the one step of the summary
  fallback's. DeepSeek asks for reasoning to be sent back with tool calls.
  Without it the prompt DeepSeek built changed once the turn was over, and a
  cold resume after a checkpoint got only the task from its cache: 2,816
  tokens of about 5,000 to 20,000. Four live resumes now cache all but the
  new items. Native remote compaction is unchanged. Core edit: `compact.rs`.
- Skel's count of the context no longer counts a step's own output twice
  on route-bound threads. Those threads record a response's text and calls
  after its usage is applied, so both were estimated again on top of output
  tokens that already held them, until the next response. The excess was
  the size of the step's output, which is large for a long patch. The
  compaction trigger reads this count, with every setting, so it could fire
  one step early. Core edit: `session/turn.rs` moves the usage boundary once
  the step's items are recorded.
- New optional setting `skel_checkpoint`, at first off by default. The tool's
  description asks for a call once the reading passes about 80%. From 85% on
  the meter also asks for the tool, with `Past 85%: call checkpoint.`, and
  on builds with that cue it passed twenty-two of twenty-two live runs on
  DeepSeek Flash on 22 December 2026, four of them on the default window. It adds a
  `checkpoint(summary)` tool, which lets the
  model replace the conversation before the call with its own summary, and a
  context meter, `context: 41,200 of 244,800 tokens (17%)`, as the last line
  of each step's last tool result. The handler builds and checks the new view
  once; the turn loop installs that same view after the result is written,
  and only if history grew by exactly that result. A sibling call, an empty
  summary, nothing to replace, a view over half of the trigger or one that
  fails the resume rules is rejected with a reason. The final JSONL record gains `checkpoints_installed`, a
  `fallback` object that says which step of each fallback pass ran, and
  `checkpoint` under `tool_calls`; `compactions` still counts the fallback
  only. Core edits: the new `checkpoint.rs` and
  `tools/handlers/checkpoint.rs`, a `Checkpoint` installation kind in
  `session/mod.rs`, the standalone rule, meter and install in
  `session/turn.rs`, and an optional `kind` and `cut` on the protocol's
  `ContextCompactionItem`. The install comparison and the choice of the kept
  step live in `codex-history`, so the Stateright model runs the same code
  as Core. See
  [Model-chosen checkpoints](docs/skel/context.md#model-chosen-checkpoints).
- The local compaction fallback now always shrinks the request on stateless
  routes (device Responses, custom hosted Responses and Chat). A failed or
  invalid summary masks older tool results instead of ending the turn, an
  oversized newest group is cut head and tail, and a view over 90% of the
  trigger ends the turn with a context-full error. Each pass aims for half
  of the trigger. A summary started by the trigger now declares the step's
  tools, so it shares the provider's prompt cache; one after an overflow
  still leaves them out to make room. There is no setting. Core edits:
  `compact.rs`, the new `compact_shrink.rs`, and the overflow retry and
  the shared tool declarations in `session/turn.rs`. See
  [When the context fills](docs/skel/context.md#when-the-context-fills).
- `skel_tools` and `skel_prompt` came on by default for the
  `hosted_responses` route (DeepSeek) first, after both live DeepSeek checks passed
  with them on. A profile that names either
  setting keeps its value. Both are part of the route fingerprint, so a
  `hosted_responses` thread recorded before this change resumes only with
  `--confirm-legacy-route`, or with both set to `false` in its profile.
- Backported upstream Codex `2c501b73b5`
  ([#69666](https://github.com/openai/codex/pull/69666)) on 21 December 2026:
  `apply_patch` looks up the Git root for diff display at its first patch in
  an environment, instead of every turn waiting for that lookup at start. A
  repository created after the first request is now found too. The conflicts
  were API drift only: Skel keeps its `ToolEmitter::apply_patch_for_environment`
  and string environment IDs. Reviewed `ad29dc197a..e22a98b11e`
  (through #69799); future backports should start from `e22a98b11e`.
  - **Not applicable:** `b703687baf`
    ([#68097](https://github.com/openai/codex/pull/68097)), deferred on 20
    December. It fixes the standalone network proxy's policy-socket mode,
    which upstream added in #68043 and #68070. Skel has neither, so its proxy
    has no controller connection to outlive.
  - **Low priority:** `b3c82d4066`
    ([#69715](https://github.com/openai/codex/pull/69715)) changes only how
    temporary-directory grants are reported in the legacy sandbox format.
    The other commits in the range touch the TUI, MCP, Apps, Windows,
    Guardian, Code Mode or CI, which Skel removed or leaves off.
- Backported 26 upstream Codex security and performance commits on 20 December
  2026 after reviewing `e783d554bf..ad29dc197a` (through `2026-12-20 09:47 UTC`,
  #69577). Future backports should start from `ad29dc197a`.
  - **Security & correctness:** Seatbelt rule/binding generation
    ([#68515](https://github.com/openai/codex/pull/68515)), Linux sandbox mount
    lifetime, denial preservation, parent-swap detection, FD pinning and nested
    writable-root pinning
    ([#68890](https://github.com/openai/codex/pull/68890),
    [#68907](https://github.com/openai/codex/pull/68907),
    [#69068](https://github.com/openai/codex/pull/69068),
    [#69225](https://github.com/openai/codex/pull/69225),
    [#69252](https://github.com/openai/codex/pull/69252)), unified exec PID
    reuse guard ([#68597](https://github.com/openai/codex/pull/68597)),
    `PathUri` native filename escaping
    ([#68687](https://github.com/openai/codex/pull/68687)), MITM per-request
    host policy recheck ([#68636](https://github.com/openai/codex/pull/68636)),
    interrupted thread-archive repair
    ([#68009](https://github.com/openai/codex/pull/68009)), and `execpolicy`
    dedup fix ([#68237](https://github.com/openai/codex/pull/68237)).
    *(#68036, #68293 and #67933 were already ported in `b6c4c21809`.)*
  - **Performance:** Responses HTTP connection-pool reuse within a turn,
    chunked SSE draining and macOS direct-connection reuse
    ([#68026](https://github.com/openai/codex/pull/68026),
    [#68027](https://github.com/openai/codex/pull/68027),
    [#68028](https://github.com/openai/codex/pull/68028); Skel's device
    isolation, opening timeout and strict `OutputCheck` are preserved), fewer
    allocations/scans in tool handling and sizing
    ([#68307](https://github.com/openai/codex/pull/68307),
    [#68557](https://github.com/openai/codex/pull/68557),
    [#68559](https://github.com/openai/codex/pull/68559),
    [#68728](https://github.com/openai/codex/pull/68728),
    [#69195](https://github.com/openai/codex/pull/69195),
    [#69196](https://github.com/openai/codex/pull/69196),
    [#69289](https://github.com/openai/codex/pull/69289)), faster startup and
    exec checks ([#67809](https://github.com/openai/codex/pull/67809),
    [#68071](https://github.com/openai/codex/pull/68071),
    [#68825](https://github.com/openai/codex/pull/68825),
    [#68969](https://github.com/openai/codex/pull/68969),
    [#68970](https://github.com/openai/codex/pull/68970)).
  - **Deferred / skipped:** `137c8858bf` (#69151) + `88d2548721` (#69207,
    paired `ActiveTurn` refactor), `880cc56309` (#68058, Landlock removal —
    coordinate with `Feature::UseLegacyLandlock`), `c52c62b6ba` (#69173),
    `5158940af5` (#68567), `03236f1db7` (#68431) / `b03b50072e` (#68422),
    `b703687baf` (#68097), `f8cde7758e` (#68933), and disabled credential
    file masking `f0f8af0cac` (#68595) / `5e06163ef0` (#68680).

- Added the Phase 5 Stage A changes that need no live model. The shell and
  `read` changes are behind `skel_tools`, which was off by default then. See
  [Features and tools](docs/skel/tools.md#features-and-tools). The final
  JSONL record now carries content-free counters.
- Added Skel's own short prompt behind `skel_prompt`, which was off by
  default then. It replaces every model's prompt unless you supply your own.
- Skel now declares `apply_patch` as a tool for every model and returns the
  changed lines with each patch result. DeepSeek and Unsloth Studio both
  accepted the declaration in live repairs. Threads started on those routes
  with an earlier build do not resume.
- The route fingerprint now covers optional features that are on, such as
  `skel_tools` and `skel_prompt`. Threads recorded with any of them on by an
  earlier build do not resume. Threads with none on are unaffected.
- `apply_patch` is stricter. A match that ignores indentation must be the
  only one, lines added under an `@@` header go right after it unless the
  hunk ends with `*** End of File`, and a move onto the file being updated
  is refused.
- The Responses stream check now refuses an output item whose status is not
  `completed`, and a final output whose tool calls differ from the stream.

- Deleted the [old Codex applications and optional runtimes](docs/skel/phase-6.md)
  that Skel never reaches: 46 crates, including the CLI, exec, TUI, app server,
  V8 and voice. Skel's source and dependency tree are unchanged. This checkout
  no longer builds `codex`. Retired 73 inherited tests with them.

- Ported the security fixes made in Codex between `e783d554bf` and `d073668a91`,
  after reviewing all 190 commits. These reach code that Skel can run:
  - Read-only and denied paths stay protected when a symlink leads to them, on
    Linux and macOS ([#68036](https://github.com/openai/codex/pull/68036)).
  - On Linux, a denied file whose name is not valid UTF-8 is now blocked
    ([#68293](https://github.com/openai/codex/pull/68293)).
  - Approving a sandboxed command no longer approves running it again without
    the sandbox ([#67933](https://github.com/openai/codex/pull/67933)). A command
    blocked at once now shows `Command denied by sandbox` in place of its output.
  - A routing token is dropped when the signed-in account changes during a turn
    (part of [#68026](https://github.com/openai/codex/pull/68026), without its
    connection pool).
  - Credential matching in the optional network proxy is bounded (part of
    [#68094](https://github.com/openai/codex/pull/68094)).
- Ported fixes to linked Codex code that Skel does not currently reach:
  [#68024](https://github.com/openai/codex/pull/68024),
  [#68111](https://github.com/openai/codex/pull/68111),
  [#68346](https://github.com/openai/codex/pull/68346),
  [#68393](https://github.com/openai/codex/pull/68393), and parts of
  [#68372](https://github.com/openai/codex/pull/68372) and
  [#68384](https://github.com/openai/codex/pull/68384).

- Closed the Phase 4 [failure matrix](docs/skel/phase-4.md#failure-matrix) with
  local fixtures and fixed what it found:
  - Skel now compacts and retries when llama.cpp or Unsloth Studio reports a full
    context window. Before, the turn failed.
  - Built-in OpenAI Responses no longer follows redirects, and stops at startup
    when it has no key.
  - Token usage from a rejected group of calls is saved.
  - Ctrl-C during a command waits up to two seconds for its group's results to
    be saved. Before, a slow disk could leave a thread that would not resume.

- Tagged `skel-phase4`, the [control](docs/skel/phase-4.md#phase-4-control) for the
  coming deletions, after the release build passed on Linux and macOS.

- Added [`scripts/test_skel.py`](docs/skel/testing.md#verify-without-a-model),
  also `just test-skel`, to run the Rust tests and local fixtures that cover
  Skel without the inherited TUI and app server suites.

- Fixed [code audit](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel/code-audit.md) findings 4, 7, 8, 9 and 11.
  - **Changed for scripts:** an unattended turn with no answer text now emits
    `turn.failed` and exits 1. Denials emit `approval.denied`, and the final
    record says `denied`. A turn that fails after a denial now exits 3 instead of 1.
  - Text between Responses tool calls stays in place in later requests and
    after resume.
  - A rejected `SKEL_HOME` no longer creates directories inside `~/.codex`.
  - The repair verifier rejects changed executable bits and swapped symlinks.
- Fixed [code audit](https://github.com/ngocdha/Skel/blob/e046a03a1e/docs/skel/code-audit.md) findings 1–3. Skel
  [no longer acts on a damaged Responses answer](docs/skel/routes.md#check-a-response-before-acting-on-it),
  over SSE or WebSocket. An interrupted, unfinished, inconsistent or unreadable
  response fails the turn before any command runs or summary is saved. On both
  APIs, one unparseable call now stops its whole group and the model is told why.

- Made the [model-free verifiers](docs/skel/testing.md#verify-without-a-model)
  pass on Linux. The denied-write cases grant only the working directory and
  judge a denial by its exit status, files and Git index instead of macOS
  error text. A new case covers the default temporary-directory grant. The
  [request probe](scripts/probe_agent_profile.py) no longer expects Skel to
  reject Code Mode models, and the Linux credential test no longer fails when
  it runs beside other tests.

- Fixed Linux profiles that restrict reads with `":minimal"`, such as the
  [ChatGPT example](docs/skel/chatgpt.config.toml). Skel failed at startup with
  a read-only file system error, and sandboxed shell commands could not start.
  Sandbox helpers also no longer create `~/.skel` when `SKEL_HOME` is elsewhere.

- Added optional [Responses temperature](docs/skel/routes.md#set-the-responses-temperature)
  for fixed sampling trials. Skel reports explicit values in JSONL and
  leaves the server default alone when the setting is absent.

- Made [Qwen3.5-4B](docs/skel/device-qwen.md) the default model for local
  tests and the Studio example, replacing Nanbeige4.3-3B. The device trial and
  live network scripts accept other models with `--target`. The trial script
  tests Skel's default prompt with `--bundled-prompt`.

- Recorded the first local model result on native Linux, a
  [read test](docs/skel/studio.md#read-test-on-linux) with Qwen4-35B-A3B
  through Unsloth Studio. Repair and resume are untested there.

- Extended the [macOS device network checks](docs/skel/device-nanbeige.md#device-network-checks)
  to cover IPv4 and IPv6 shell denials and live Nanbeige reads and cold
  resume on both APIs with restricted outbound connections. The
  [Qwen repair check](docs/skel/device-qwen.md#network-check-during-repair)
  samples Skel connections and tests shell network denials during a live fix.

- Switched the [ChatGPT profile](docs/skel/chatgpt.md#check-a-chatgpt-subscription)
  to OpenAI’s open-source browser sign-in. Skel now has its own registration,
  supports separate account labels and verifies public model catalog access.
  Previous device-code users must sign in again. After verifying spending
  controls, pass `--verified-chatgpt-account LABEL` to run or resume with
  the selected account. Verified live repairs on macOS arm64.

- Added `--cd DIR` and `-C DIR` to select the working directory. You can
  [resume from elsewhere](docs/skel/README.md#resume-a-session) by specifying
  the thread's original directory.

- Ran every catalog model with direct tools. Skel no longer refuses models
  whose entry selects Code Mode. Verified on local fixtures, and live with `gpt-5.6-luna` alone.

- Corrected what Skel tells models about its tools. Shell descriptions state
  that stdin is closed by default, escalation options appear only when they can
  be approved, and models without a patch tool are told to use the shell form.

- Sized `read` pages to fit the output limit so no lines are lost.

- Renamed the preview CLI and Cargo package to `skel`. The default home is
  `~/.skel`. See the [guide](docs/skel-history.md#phase-25-unify-skel-product-identity) to reuse an earlier home.

- Added native Chat Completions for hosted and device profiles. Responses
  remains the default.
- Added [resume checks](docs/skel/README.md#resume-a-session) for the saved
  destination and tool policy. Older threads require explicit confirmation.
- Added a [tool journal](docs/skel/sessions.md#after-an-interrupted-command)
  for persistent Skel threads. If the outcome of a command or a patch is uncertain, resume asks you first.
- Preserved the latest journaled tool group through [local compaction](docs/skel/context.md#when-the-context-fills).
  Device Responses and both Chat routes allow one recovery attempt after context overflow.
- Added a [Claude Code profile](docs/skel/claude-code.md#use-claude-code)
  with a pinned model, resume bound to the account and no automatic fallback.
- Bounded Skel Responses retries and stopped resending rejected credentials
  after provider recovery. Added hosted Responses tests with loopback TLS.
- Combined leading device instructions for single-system-message templates.
  Verified [local repairs on both wires](docs/skel/device-nanbeige.md) with
  Nanbeige, including three repeats under build pressure. Traced a failed
  write-enabled inspection to the model repairing a test it was not asked to fix.
- Requested token usage on device Chat so compaction starts before a small
  window fills. Added fixtures for the compaction loop and for writes that
  workspace-write must refuse, and an inspection control to the live harness.
- Added other companies' Responses APIs as providers,
  with a [DeepSeek profile](docs/skel/routes.md#use-deepseek). DeepSeek Flash
  passed [live temperature probes, repair, compaction and cold resume](docs/skel/deepseek-verification.md#verify-deepseek-responses)
  on macOS arm64. Added 23 custom Responses recovery cases on loopback.
- Updated contributor guidance and issue reporting for Skel.

## [v0.1.0-alpha.1](https://github.com/ngocdha/Skel/tree/v0.1.0-alpha.1)

- Added the thin `local-agent` CLI with Responses support, direct tools and session resume.
- Added scripted checks and a [live comparison](docs/skel/baseline/nanbeige.md)
  against stock Codex using Unsloth Studio.

See the [upstream changelog](https://github.com/openai/codex/blob/e783d554bf5d22ceae0503ac223119072b65203e/CHANGELOG.md)
for the inherited Codex baseline.
