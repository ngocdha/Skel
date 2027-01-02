# Settings Reference

Part of [Skel Documentation](skel/README.md) · Next: [Model Providers](skel/routes.md)

Skel reads its configuration from TOML files inside the **Skel home** directory (`~/.skel` by default, or the absolute path set in `SKEL_HOME`). Skel ignores `CODEX_HOME` (and overrides both `CODEX_HOME` and `CODEX_SQLITE_HOME` for child helpers), and rejects any `SKEL_HOME` inside `~/.codex`, so any stock Codex installation stays completely separate.

---

## Configuration Files and Precedence

When Skel starts, settings are layered in this order (later layers override earlier ones):

1. **Global user config** (`~/.skel/config.toml`) — Defaults shared across every profile.
2. **Profile config** (`~/.skel/NAME.config.toml`) — Selected via `--profile NAME` (or `[skel] default_profile`). Overrides `config.toml`.
3. **Project config** (`.codex/config.toml` inside a trusted repository) — Strictly contained: can only tighten sandboxes or adjust a small allowlist of harmless keys. `[skel]` settings, non-Skel features, `.codex/rules/*.rules`, and file-reading/writing paths (`model_instructions_file`, `experimental_compact_prompt_file`, `log_dir`) are blocked or ignored. See [Sandbox and Secrets — Project Settings](skel/sandbox.md#project-settings).
4. **CLI flags** (such as `--read-only`, `--max-requests`, `--max-tokens`, `--max-spend`, `--codex-defaults`) — Override profile and config values for the current run.

| File in `~/.skel/` | Purpose |
| --- | --- |
| `config.toml` | Global settings shared by every profile |
| `NAME.config.toml` | A named [profile](skel/README.md#profiles) selected with `--profile NAME` |
| `.env` | [API keys](skel/routes.md#api-keys) loaded by Skel and hidden from sandboxed commands |
| `AGENTS.md` | Your personal [instructions](skel/sandbox.md#project-instructions) applied across every project |
| `environments.toml` | Remote machines where [commands can run](skel/routes.md#run-commands-on-another-machine) |

Run `skel doctor` to validate all of your TOML files, profiles, and key permissions without sending any model requests. The full underlying Codex schema is in [`codex-rs/core/config.schema.json`](../codex-rs/core/config.schema.json).

> [!NOTE]
> Most settings come from Codex. Settings for Codex features that Skel deliberately removes—such as `notify`, hooks, plugins, apps, and `[mcp_servers]`—[do nothing](skel/tools.md#other-features-and-settings) (and Skel warns if your files configure them).

---

## Core Model and Sandbox Settings

These top-level keys normally live in a profile (`~/.skel/NAME.config.toml`), though defaults can also be placed in `config.toml`:

| Setting | Example | What it controls |
| --- | --- | --- |
| `model` | `"qwen3.5-4b"` | Model ID sent to the provider. See [Model providers](skel/routes.md). |
| `model_provider` | `"local"` | Key under `[model_providers.<name>]` defining the server URL, wire API, and optional `env_key`. |
| `model_context_window` | `32768` | Context window size in tokens. **Always set this for local models** to match your server's actual context size. |
| `model_reasoning_effort` | `"medium"` | Reasoning depth (e.g. `low`, `medium`, `high`). Can be changed mid-session with `/effort`. |
| `model_auto_compact_token_limit` | `24000` | Compact earlier than Skel's default threshold (90% of window, or smaller on local servers for answer headroom). See [Context](skel/context.md). |
| `tool_output_token_limit` | `10000` | Maximum output size per tool call (in 4-byte tokens). Defaults scale with the context window; see [Tools](skel/tools.md#how-much-output-a-call-gives). |
| `sandbox_mode` | `"workspace-write"` | OS sandbox policy: `"read-only"`, `"workspace-write"`, or `"danger-full-access"`. See [Sandbox and secrets](skel/sandbox.md). |
| `approval_policy` | `"on-request"` | `"on-request"` asks before leaving the sandbox or editing outside the project; `"never"` refuses without asking. |
| `network_access` | `true` | Under `[sandbox_workspace_write]` (only with `workspace-write`): allows sandboxed commands to use the network. |
| `writable_roots` | `["/home/me/notes"]` | Under `[sandbox_workspace_write]` (only with `workspace-write`): extra folders commands may write to. |

### Example Profile (`~/.skel/local.config.toml`)

```toml
model = "qwen3.5-4b"
model_provider = "local"
model_context_window = 32768
sandbox_mode = "workspace-write"
approval_policy = "on-request"

[model_providers.local]
name = "Local llama.cpp"
base_url = "http://127.0.0.1:8080/v1"
wire_api = "responses"

[skel]
max_requests = 80
keep_awake = true

[skel.sampling]
temperature = 0.2
top_p = 0.95
```

---

## Skel's Own Settings (`[skel]`)

These settings live under `[skel]` in `~/.skel/config.toml` or a profile. Project `.codex/config.toml` files cannot set them (Skel ignores `[skel]` in project configs with a warning).

| Setting | Default | What it does |
| --- | --- | --- |
| `default_profile` | *(none)* | Default [profile](skel/README.md#profiles) when `--profile` is omitted. Valid **only** in `config.toml`. |
| `commands_may_see` | `[]` | [Secrets](skel/sandbox.md#secrets) commands are explicitly allowed to read: env variable names or whole login paths (e.g. `["GH_TOKEN", "~/.aws"]`). |
| `commands_may_use` | `[]` | `["github"]` proxies your `gh` login into `git`/`gh` inside the sandbox without exposing the token. Experimental; see [GitHub login](skel/sandbox.md#use-your-github-login). |
| `sites` | *(all hosts)* | Allowlist of hostnames that sandboxed commands with `network_access = true` may reach. MCP servers have their own permission rules. See [Sites](skel/sandbox.md#sites). |
| `allow_forced_rm` | `false` | Allows `rm -f` / `rm -rf` inside throwaway containers when both `sandbox_mode = "danger-full-access"` and `approval_policy = "never"` are set. See [Forced deletes](skel/sandbox.md#forced-deletes). |
| `allow_unix_sockets` | `false` | Allows sandboxed commands to connect to [local Unix sockets](skel/local-services.md). |
| `max_requests` | *(none)* | Hard ceiling on model requests **per run** (including failed requests). See [Limits](skel/exec.md#limits). |
| `max_tokens` | *(none)* | Hard ceiling on total tokens across the **entire session** (carries over on resume). |
| `max_spend` | *(none)* | Hard ceiling in USD across the **entire session** (carries over on resume; requires `[skel.price]`). |
| `images` | *(auto)* | Overrides whether the [model accepts images](skel/routes.md#models-that-skel-knows). Self-hosted servers default to `false` unless set here or declared in an explicit catalog. `images = true` is rejected on `claude_code` and `antigravity` profiles. |
| `skills` | `false` | Enables approved [skills](skel/skills.md) (`<external_skills>` catalog and `read_skill` tool). Requires `features.skel_tools = true` (has no effect with `--codex-defaults`). |
| `mcp_unattended` | `[]` | Approved [MCP tools](skel/mcp.md#each-call-asks-you) allowed to run without prompting in unattended runs, formatted as `"SERVER/TOOL"`. |
| `alert_command` | *(none)* | External [notification command](skel/sessions.md#notifications) run when Skel needs approval, finishes, or fails. |
| `keep_awake` | `true` | Prevents OS idle sleep (`caffeinate` on macOS, `systemd-inhibit` on Linux) while a turn is running. |
| `earlier_messages` | `12` | Number of previous messages displayed when resuming a session. |
| `theme` | `"auto"` | Terminal [color theme](skel/README.md#appearance): `"auto"`, `"dark"`, `"light"`, or `"terminal"`. |

### Pricing (`[skel.price]`)

Required whenever `--max-spend` or `[skel] max_spend` is used. Values are in US dollars per million tokens:

```toml
[skel.price]
input = 0.15
cached_input = 0.015   # optional: defaults to `input` if omitted
output = 0.60          # reasoning tokens count as output
```

If a provider reports cache-write tokens, Skel automatically prices them at `1.25×` the `input` rate.

### Local Sampling Controls (`[skel.sampling]`)

Forwards validated sampling parameters to [local and LAN servers](skel/routes.md#what-a-server-of-your-own-is-sent):

```toml
[skel.sampling]
temperature = 0.2        # 0.0..=2.0 (cannot also set [responses] temperature)
top_p = 0.95             # 0.0..=1.0
top_k = 40               # non-negative integer
min_p = 0.05             # 0.0..=1.0
presence_penalty = 0.0   # -2.0..=2.0
frequency_penalty = 0.0  # -2.0..=2.0
repeat_penalty = 1.0     # 0.0..=2.0
thinking = true          # forwarded as chat_template_kwargs.enable_thinking
```

---

## Feature Flags (`[features]`)

Skel rejects any non-default feature outside its narrow `OPTIONAL` allowlist (see [Tools — Other features](skel/tools.md#other-features-and-settings)). Every configurable feature flag is listed below:

| Feature | Default | What it controls |
| --- | --- | --- |
| `skel_prompt` | `true` | Uses Skel's concise ~480-word system prompt instead of Codex's catalog prompt. |
| `skel_tools` | `true` | Uses Skel's simplified tool schemas (`wait_command`, plain-text `read`, saved shell output, clean errors). |
| `skel_checkpoint` | `true` | Enables the `checkpoint` tool and per-step context-usage meter (with the 85% checkpoint cue). |
| `skel_from_step` | `false` | Adds optional `from_step` to `checkpoint` so earlier steps stay intact for prompt caching. Requires `skel_checkpoint = true`. |
| `skel_repeat_guard` | `true` | Stops a model that gets stuck [repeating itself](skel/sessions.md#when-a-model-repeats-itself). Enabled by default; neither `--codex-defaults` nor project configs can disable it. |
| `request_permissions_tool` | `false` | Allows the model to request extra permissions for the rest of a turn (attended, non-read-only sessions only). |
| `exec_permission_approvals` | `false` | Enables granular command-execution permission approvals. |
| `shell_snapshot_v2` | `false` | Uses Codex's v2 shell snapshot mechanism (note: on Linux, stdout/stderr ordering may differ). |
| `network_proxy` | `false` | Enables Codex's network proxy mode (cannot be combined with conflicting `[permissions.network]` domain rules when `[skel] sites` is set). |
| `respect_system_proxy` | `false` | Honors system proxy variables on hosted routes (disabled and refused on local/LAN self-hosted routes). |
| `use_legacy_landlock` | `false` | Uses legacy Landlock sandboxing rules on Linux. |

---

## Terminal and History Settings (`[tui]` and `[history]`)

Codex's terminal notification and prompt-history settings work in `config.toml` or a profile:

```toml
[tui]
notifications = true                   # true, false, or ["approval-requested", "agent-turn-complete"]
notification_method = "auto"           # "auto", "osc9", "osc777", or "bel"
notification_condition = "unfocused"   # "unfocused" or "always"
animations = true                      # set false to disable terminal motion

[history]
persistence = "save-all"               # set "none" to stop saving prompt history in prompts.jsonl
max_bytes = 1048576                    # drops older half when prompts.jsonl reaches this size
```

See [Notifications](skel/sessions.md#notifications) and [Earlier messages](skel/README.md#earlier-messages) for details.
