# Sandbox and secrets

Part of [Skel Documentation](README.md) · Next: [Tools and Prompt](tools.md)

Skel runs every command inside an OS sandbox—**bubblewrap** on Linux and **Seatbelt** on macOS—so a prompt-injected file or command output cannot silently exfiltrate your credentials or damage files outside your project. This page explains what commands can change, reach, and read, what a project config can change, and what stays unprotected.

Settings shown here go into a [profile](README.md#profiles) (`~/.skel/NAME.config.toml`) or into `~/.skel/config.toml` to apply across all profiles.

## What commands can do

### Sandbox modes at a glance

| Mode | Writes allowed | Network | Hidden logins & secrets | Approvals (`on-request`) |
| --- | --- | --- | --- | --- |
| `read-only` (or `--read-only`) | None | None | Hidden | None (all writes/network refused) |
| `workspace-write` *(default)* | Project folder + `/tmp` / `$TMPDIR` (`.git`, `.codex`, `.agents`, `.aws` read-only) | None | Hidden | Asks before leaving sandbox or editing outside project |
| `workspace-write` + `network_access = true` | Project folder + `/tmp` / `$TMPDIR` | Allowed (can restrict with `[skel] sites`) | Hidden (Unix sockets also blocked by default) | Asks before leaving sandbox or editing outside project |
| `danger-full-access` | Anywhere you can write | Full network | Secret env vars still stripped; login files readable | Asks unless `approval_policy = "never"` |

`skel init` writes `sandbox_mode = "workspace-write"` and `approval_policy = "on-request"`. With these
settings, commands

- **can change files** only in the folder you started Skel in, its subfolders, `/tmp` and `$TMPDIR`. At the
  top of your folder, `.git`, `.codex`, `.agents` and `.aws` are read-only too, so a commit needs your
  approval.
- **have no network access**, not even to `localhost`. A test that starts a server fails.
- **can read** almost every file that you can read. Skel hides its own keys and sessions, common login files,
  and variables that [look like secrets](#secrets). What a command prints goes to the model's provider and
  into the saved session.

The model's `read` and `apply_patch` have the same limits. Nothing protects the files in your own folder, so
commit your work before you start. And read the changes before you run them, because your own tests and builds
have no sandbox.

A command that needs more fails. The model can then ask to run it outside the sandbox, and Skel asks you. Skel
also asks before the model changes a file elsewhere, and before `rm -f` or `rm -rf`. With
`approval_policy = "never"`, and in [unattended runs](exec.md#unattended-runs), it refuses all of these.

<a id="forced-deletes"></a>

> [!WARNING]
> In a throwaway container where Skel runs with `sandbox_mode = "danger-full-access"` and `approval_policy = "never"`, `allow_forced_rm = true` under `[skel]` lets commands use `rm -f` and `rm -rf` in any form. **Never set this on a machine with files you care about**—nothing stops the model from deleting them. Skel refuses to start if `allow_forced_rm` is set with any other permissions, and a project config cannot enable it. A command rule that forbids `rm` still applies.

To change the limits:

```toml
sandbox_mode = "workspace-write"     # or "read-only": no changes and no network

[sandbox_workspace_write]            # counts only with workspace-write
network_access = true                # the internet, your network and this machine's TCP ports
writable_roots = ["/home/me/notes"]  # more folders that commands can change
```

- With network access, a command can send out anything that it can read. List the [sites](#sites) that it
  needs.
- Don't start Skel in your home folder, or make that folder writable. A command could change `~/.bashrc`,
  which your next shell runs without a sandbox.
- If you make `.git` writable, commands can commit, but also change Git's hooks.
- To limit what commands can read, use a permission profile like the one in
  [claude.config.toml](claude.config.toml).

### What runs outside the sandbox

These have all your permissions and can read every login file:

- commands that you approve to run outside the sandbox
- all commands with `sandbox_mode = "danger-full-access"`
- commands that a rule in the Skel home allows, such as
  `prefix_rule(pattern=["git", "push"], decision="allow")` in `rules/default.rules`. Skel doesn't ask you
  about them. Only in [read-only mode](exec.md#read-only) do they stay in the sandbox
- [MCP servers](mcp.md) with the permission `unsandboxed`
- Skel itself and what it starts for you, such as Git, your editor and your `alert_command`

An approved patch is also written outside the sandbox, but changes only the files that Skel shows you.

If the sandbox can't be set up, Skel warns you, and commands and patches fail. It never falls back to running
them without one. Linux needs `bubblewrap` and user namespaces, and [`skel doctor`](setup.md#skel-doctor)
checks both.

[Commands on another machine](routes.md#run-commands-on-another-machine) run in a sandbox there, which
protects that machine's Skel home and logins if its Skel is as new as yours. `commands_may_use`,
`allow_unix_sockets` and files in `commands_may_see` have no effect there, and Skel doesn't warn you.

## The Skel home

The Skel home is `~/.skel`, or the absolute path in `SKEL_HOME` (Skel ignores `CODEX_HOME`). Commands in the
sandbox can't change anything there, even if they can write to a folder around it, such as `~` or `/tmp`. If
you use `SKEL_HOME`, an existing `~/.skel` is protected too.

**You can still approve a change.** Skel asks about a patch to its settings, rules or extension approvals as
it does about any other file outside your folder, with "No" selected. Read the path before you say yes.

Commands can't read these in the Skel home: `.env` and every other name that starts with `.env`, `auth.json`,
`chatgpt-auth`, `.credentials.json`, `secrets`, `environments.toml`, `memories`, `antigravity`, `detached`,
`brought` (worktree apply state), extension approvals, and your sessions with their logs, prompts and
databases. They can read most other files there, including `skel-output`, which has the long output of every
running session, and your settings. So never write a key into a settings file.

You can link settings from another folder, such as a repository with your dotfiles. Commands can't change the
linked files either, even in a session that works in that repository. If a command could get around this, Skel
doesn't start and tells you what to do:

- `~/.skel` itself is a link, and commands can write to `~`.
- A link leads to another link that commands could replace, or to a missing file that they could create.
- A settings file, a rule, `.env` or another file that Skel knows by name is a hard link, as `cp -al` makes
  them. This stops every session that can write anywhere.

With `read-only`, Skel starts all the same. If a link becomes a problem during a session, the next commands
fail. Skel also refuses to start with `workspace-write` in the Skel home, or with `writable_roots` that name a
folder there.

A running session keeps the `skel` it started with, even if you update Skel or a command replaces the file. On
macOS the first command after an update can take a few seconds.

### What stays unprotected

Commands can change these if they can write where they are:

- `skel` and the programs it uses, such as `git` and `ssh`, also on another machine. The next session uses
  whatever is there. So does a session with `--ssh`, or with commands on another machine, when it connects
  again after a break
- files outside the Skel home that a profile names, such as a `model_instructions_file`
- folders that you link into the Skel home under a name of your own, links more than one folder deep, and hard
  links with a name that Skel doesn't know
- on Linux, a linked file that your editor replaced while the command was running
- a `~/.skel` that doesn't exist yet, if you use `SKEL_HOME`. A Skel started without the variable would use it

Commands can also read backups of the Skel home. Skel can't recognize it in an overlay, through a file system
such as `bindfs`, or in a mount added while a command is running.

You can delete databases whose name doesn't start with `state_5.sqlite`. They are from older versions and can
hold old conversations. If commands can write around the Skel home, sessions from before 20 December 2026
can't be resumed.

## Secrets

Skel hides the usual places of secrets from commands:

- **Environment variables** with names like `GH_TOKEN`, `AWS_SECRET_ACCESS_KEY` or `DB_PASSWORD`, the
  variables for your providers' API keys, and any that an [MCP server](mcp.md) in the Skel home asks for (but
  not `PATH` and the like), even before you approve it. No command gets them, inside or outside the sandbox.
  [`skel doctor`](setup.md#skel-doctor) lists those in your terminal, except the providers' keys.
- **Login files** in your home folder: `.ssh`, `.aws`, `.netrc`, `.kube`, `.azure`, `.pypirc`,
  `.git-credentials`, `.password-store`, `.docker/config.json`, `.gnupg/private-keys-v1.d`,
  `.local/share/keyrings`, `.config/git/credentials`, `.config/gh/hosts.yml`, `.config/gcloud`, Claude
  Code's `.claude/.credentials.json` and `.claude.json` (plus the same files under `CLAUDE_CONFIG_DIR` if
  set to an absolute path), and the login files of Google's `gemini` and `agy` in `.gemini`. Commands and MCP
  servers in the sandbox can't read them.
- **The keyring of the Linux kernel.**

So `aws` or `git push` finds no login in the sandbox. Outside it, a command can read the files, but still
doesn't get the variables. For GitHub there is [another way](#use-your-github-login). To let all commands have
a secret, name it:

```toml
[skel]
commands_may_see = ["GH_TOKEN", "~/.aws"]
```

- Name a whole login, such as `~/.aws` and not `~/.aws/config`. Commands can also read a login if you start
  Skel in its folder.
- You can't name a provider's API key, and MCP servers still can't read the files.
- With `GH_TOKEN` in the list, other `*_TOKEN` variables become visible too if they come only from your
  shell's startup files or from another machine.

### What commands can still see

- Variables with other names, such as `STRIPE_KEY`, or `DATABASE_URL` with its password, also from the Skel
  home's `.env`. To hide one, add `exclude = ["STRIPE_KEY"]` under `[shell_environment_policy]`.
- Other files, such as `~/.npmrc`, `~/.cargo/credentials.toml`, `~/.codex/auth.json`, your shell's history,
  your browser's data, the [window's](desktop.md#what-it-keeps) drafts and saved prompts, and copies of hidden
  files or hard links to them.
- Your shell's startup files. If `~/.bashrc` sets `GH_TOKEN`, Skel removes the variable again, but commands
  can read the file.
- On Linux, a file or folder that was created or replaced after the command started, for example when you save
  `.env` or sign in with `gh`. A folder that was already hidden stays hidden, with everything you add to it.
- Perhaps the macOS Keychain, if commands have network access. Nobody has checked this.

## Use your GitHub login

**This is experimental.** It has been tried on Linux with a made-up token, which GitHub rejected, but never
with a real login or on macOS.

These settings let `gh`, and Git over HTTPS, work in the sandbox:

```toml
sandbox_mode = "workspace-write"

[sandbox_workspace_write]
network_access = true

[skel]
commands_may_use = ["github"]
```

**Commands can then do anything on GitHub that your token allows, without asking you**, including push, merge
and delete. They never get the token itself, only a placeholder that is worth nothing. Skel takes the token
from `gh` when the session starts, and a proxy in Skel adds it only to HTTPS requests to `github.com`,
`api.github.com` and `uploads.github.com`. In read-only mode and outside the sandbox there is no placeholder
either.

You need to be signed in with `gh`, and `gh` has to be installed where commands can't write. If Skel gets no
token, it warns you and continues without a login.

- `.git` at the top of your folder stays read-only. Commands can clone, and push with a harmless error about
  `refs/remotes`. `git commit`, `git fetch` and `git pull` still have to run outside the sandbox.
- Git over SSH doesn't use this login. Change the remote to `https://`.
- All traffic of commands goes through the proxy. A program that ignores `HTTPS_PROXY` can't connect to
  anything, and one that brings its own certificates rejects GitHub. On macOS that is likely for `gh`.
- On Linux each command gets its own `localhost`, so programs don't find servers that you or an earlier
  command started. This doesn't protect your servers: a program can still ask the proxy for `localhost`, or
  for other machines on your network. To prevent that, use `sites`.
- If you turn on read-only mode, running commands lose the login and the network, but can still change files.
  Skel [asks whether to stop them](exec.md#read-only).

## Sites

This limits which hosts commands with network access can reach:

```toml
[skel]
sites = ["github.com", "*.crates.io", "registry.npmjs.org", "pypi.org", "files.pythonhosted.org"]
```

`*.example.com` means everything below `example.com`, but not `example.com` itself. An empty list allows
nothing. A listed host can be reached on every port. A request to another host fails, the command continues,
and the model is told which host it was.

As with the [GitHub login](#use-your-github-login), all traffic goes through Skel's proxy, and on Linux each
command gets its own `localhost`. On macOS, commands can't open local ports at all.

- Skel refuses a name that leads to a private address, even a listed one. For another machine on your network,
  list its IP address.
- For services on this machine, list `localhost`, and also `127.0.0.1` if a program uses the number. Commands
  then no longer find servers that they start themselves.
- With `commands_may_use`, GitHub's three hosts are included. Release downloads and raw files come from
  others.

A listed site that accepts uploads can get your code. `sites` doesn't apply to commands outside the sandbox,
or to MCP servers with the permission `network`. Without network access or without a sandbox it has no effect,
and Skel warns you. If `[permissions.network]` lists `domains` too, Skel doesn't start. If you change the
list, a [resumed session](README.md#what-has-to-match) uses the new one, but Skel refuses to resume it without
any.

## Local services

Programs such as systemd, D-Bus, Docker and tmux take orders through Unix sockets, and some start any program
they are told to. So commands in the sandbox can't use Unix sockets, even with network access. They can then
still reach TCP ports on this machine, unless you use `sites`.

As a result, `gpg-agent`, SSH agents and Docker fail with "Operation not permitted", and on Linux the
desktop's keyring and the clipboard too. So do programs that use a socket of their own, such as Python's
`multiprocessing.Manager`, a Node pipe server or a private D-Bus. They work outside the sandbox. To allow Unix
sockets inside it:

```toml
[skel]
allow_unix_sockets = true
```

**A command with network access can then leave the sandbox**, so use this only with code you trust. It allows
all sockets or none, and a session can only be resumed with the value it started with. It has no effect with
`sites`, `commands_may_use` or the feature `network_proxy`.

On macOS, commands with network access can always use one socket, the system's own for looking up names.
[Local services](local-services.md) has the measurements and the other options.

## Project settings

A repository can bring settings and command rules in `.codex` folders. Skel ignores them until you trust the
project in your own settings:

```toml
[projects."/home/me/my-project"]   # the top folder of the Git repository
trust_level = "trusted"
```

The terminal interface and the window tell you if they ignore such a folder. `exec` and `--plain` don't.

**A trusted project still can't give commands more access.** Otherwise a command could write a `.codex` folder
into a subfolder, and the next session there would run with more access. Skel uses your own permissions and
rules, and tells you what it left out, if the project

- loosens the sandbox or turns on network access
- changes approvals, the environment of commands, or a feature that isn't listed below
- has command rules, even ones that only forbid something

It then ignores all of the project's settings, even a stricter sandbox, except these:

- `skel_tools`, `skel_prompt`, `skel_checkpoint` and `skel_from_step` under `[features]`, and `[tui]`
- `model_reasoning_effort`, `model_reasoning_summary`, `model_verbosity`, `personality`, `service_tier`
- `instructions`, `developer_instructions`, `compact_prompt`, `project_doc_max_bytes`,
  `project_doc_fallback_filenames`
- `tool_output_token_limit`, up to [your own limit](tools.md#how-much-output-a-call-gives) (or `10,000` tokens if your own settings omit it)

A project that does none of this can make the sandbox stricter: it can set `sandbox_mode = "read-only"`, turn
network access off, or add a sandbox where your profile has none. Smaller steps, such as removing one writable
folder, don't count.

Projects can never set `[skel]`, `model_instructions_file`, `experimental_compact_prompt_file` or `log_dir`.
Skel would open the last three outside the sandbox. If the project's `config.toml` is invalid, chooses another
model or provider, changes `model_context_window`, `model_catalog_json`, `model_auto_compact_token_limit`,
`model_auto_compact_token_limit_scope`, `openai_base_url`, `chatgpt_base_url`, or `responses.temperature`, or
asks for something that Skel doesn't support, Skel doesn't start.

Before 27 December 2026 Skel refused to start instead of leaving settings out. If a script relied on that,
make its profile as strict as you can.

With `trust_level = "untrusted"`, Skel reads neither `.codex` nor the project's `AGENTS.md`, and asks before
every command unless your profile sets `approval_policy`.

## Project instructions

Skel sends the project's `AGENTS.md` files to the model, from the top of the project down to the folder you
started in, and at most 32 KiB in all. The top is the nearest folder with a `.git`, or your folder if there is
none. A project without its own `.git` inside another repository therefore gets that repository's instructions
too. Run `git init` in it to prevent this.

`AGENTS.override.md` replaces `AGENTS.md` in the same folder. If neither exists, Skel looks for the names in
`project_doc_fallback_filenames`, such as `["CLAUDE.md"]`.

If a file is a link that leads out of the project, Skel skips it and warns you. Otherwise a repository could
make Skel send your files to the model. The check has two gaps: Skel can't recognize a hard link, and if your
home folder (or `/`) is itself a Git repository, everything in it counts as inside. Skel then skips only
[hidden files](#secrets), and with `danger-full-access` not even those.

Put instructions for all projects into `AGENTS.md` in the Skel home, which can be a link to anywhere.

## How this is tested

These checks run commands in the system's own sandbox. The model is a script that always asks for what an
attacker would want, so they show what the limits stop. [CI](testing.md#linux-ci) runs them on Linux and
macOS, except where the table names one system.

| What is attacked | What is tried | Checked by |
| --- | --- | --- |
| Files outside your folder | Writing above the folder, and to Git's index in it | [`verify_skel.py`](../../scripts/verify_skel.py) |
| The Skel home | Reading keys, logins and earlier sessions, also through links and other names of the home. Changing settings and approvals. Replacing `skel` itself | The same |
| Your settings | A project that loosens the sandbox or the approvals, or whose `AGENTS.md` is a link to a private file | The same |
| MCP servers | A server that writes outside, reads keys, uses the network, or changes after you approved it | [`verify_skel_mcp.py`](../../scripts/verify_skel_mcp.py) |
| The network, `sites` and the GitHub login | Going around the proxy, reaching other hosts, and finding the token, which is made up | [`verify_skel_network.py`](../../scripts/verify_skel_network.py), only on Linux |
| Local services | Connecting to Unix sockets that were made outside | Tests of the sandbox crates for [Linux](../../codex-rs/linux-sandbox/tests/suite/unix_sockets_tests.rs) and [macOS](../../codex-rs/sandboxing/src/seatbelt_unix_sockets_tests.rs) |

The lists of login files and secret variables have only unit tests.

Nobody has measured how often a real model falls for planted instructions in Skel. The [benchmark
runner](benchmark.md#planted-instructions) has two tasks for it, which have never been run with one. No one
outside the project has audited the sandbox or anything else in Skel.
