# Settings

Skel reads its settings from TOML files in the Skel home, which is `~/.skel` unless `SKEL_HOME` names another
folder:

| File | What it holds |
| --- | --- |
| `config.toml` | Settings for every profile |
| `NAME.config.toml` | A [profile](skel/README.md#profiles), which `--profile NAME` selects. Its settings override `config.toml` |
| `.env` | [API keys](skel/routes.md) |
| `AGENTS.md` | Your own [instructions](skel/sandbox.md#project-instructions) for every project |
| `environments.toml` | [Another machine](skel/routes.md#run-commands-on-another-machine) that commands run on |

A trusted project can change a few settings in its own `.codex/config.toml`, but it [can't give commands more
access](skel/sandbox.md#project-settings). `skel doctor` checks your files, and
[config.schema.json](../codex-rs/core/config.schema.json) describes every setting.

Most settings come from Codex. Those for things that Skel doesn't have, such as hooks, plugins and
`[mcp_servers]`, [do nothing](skel/tools.md#other-features-and-settings).

## The model and what commands may do

| Setting | What it does |
| --- | --- |
| `model`, `model_provider` | The model, and the entry under `[model_providers]` for the server that runs it. See [Model providers](skel/routes.md) |
| `model_context_window` | The context size in tokens, as the server has it |
| `model_reasoning_effort` | How much the model reasons, such as `low`, `medium` or `high`. `/effort` changes it in a session |
| `model_auto_compact_token_limit` | [Compacts](skel/context.md) earlier than Skel would |
| `tool_output_token_limit` | How much [output](skel/tools.md#how-much-output-a-call-gives) one tool call gives the model |
| `sandbox_mode` | `read-only`, `workspace-write` or `danger-full-access`. See [Sandbox and secrets](skel/sandbox.md) |
| `approval_policy` | `on-request` asks before a command does more than the sandbox allows. `never` refuses it without asking |
| `network_access`, `writable_roots` under `[sandbox_workspace_write]` | With `workspace-write` only: gives commands network access, or more folders to write to |

## Skel's own settings

These go under `[skel]`, in `config.toml` or a profile. In a project's settings they are ignored.

| Setting | Default | What it does |
| --- | --- | --- |
| `default_profile` | | The [profile](skel/README.md#profiles) to use without `--profile`. Only in `config.toml` |
| `commands_may_see` | | [Secrets](skel/sandbox.md#secrets) that commands may read: variables by name, files and folders by path |
| `commands_may_use` | | `["github"]` lets commands [use your GitHub login](skel/sandbox.md#use-your-github-login) without seeing it. Experimental |
| `sites` | all | The only [hosts](skel/sandbox.md#sites) that sandboxed commands with network access can reach. MCP servers aren't limited |
| `allow_forced_rm` | `false` | Lets commands [use `rm -rf`](skel/sandbox.md#forced-deletes) in a throwaway container, without a sandbox and without asking |
| `allow_unix_sockets` | `false` | Lets commands use [local services](skel/sandbox.md#local-services). They can then leave the sandbox |
| `max_requests`, `max_tokens`, `max_spend` | none | [Limits](skel/exec.md#limits) on requests, tokens and money. `max_spend` needs a `[skel.price]` |
| `images` | | Whether the [model accepts images](skel/routes.md#models-that-skel-knows). Without it, Skel goes by its list of models, and shows none to a model on your own server |
| `skills` | `false` | Offers the model the [skills](skel/skills.md) that you approved |
| `mcp_unattended` | | Tools of [MCP servers](skel/mcp.md#each-call-asks-you) that an unattended run may call, as `SERVER/TOOL` |
| `alert_command` | | A [command](skel/sessions.md#notifications) to run when Skel needs you, finishes or fails |
| `keep_awake` | `true` | Keeps the machine from going to sleep while a turn runs |
| `earlier_messages` | `12` | How many messages a resumed session shows |
| `theme` | `auto` | The [colours](skel/README.md#appearance) of the terminal interface: `auto`, `dark`, `light` or `terminal` |

`[skel.price]` has the model's `input`, `cached_input` and `output` price in US dollars per million tokens.
`[skel.sampling]` sets how a [server of your own](skel/routes.md#what-a-server-of-your-own-is-sent) picks
words, such as `temperature` and `top_p`.

These are switches under `[features]`:

| Feature | Default | What it does |
| --- | --- | --- |
| `skel_prompt`, `skel_tools`, `skel_checkpoint` | `true` | Skel's own [prompt and tools](skel/tools.md) and the model's [checkpoints](skel/context.md#model-chosen-checkpoints) |
| `skel_from_step` | `false` | Checkpoints that [keep earlier steps](skel/context.md#replace-from-a-named-step) |
| `skel_repeat_guard` | `true` | Stops a model that [repeats itself](skel/sessions.md#when-a-model-repeats-itself) |
| `request_permissions_tool` | `false` | Lets the model ask for more permissions for the rest of a turn |

Codex's settings for the terminal also work: `notifications`, `notification_method`, `notification_condition`
and `animations` under `[tui]`, and `persistence` and `max_bytes` under
[`[history]`](skel/README.md#earlier-messages).
