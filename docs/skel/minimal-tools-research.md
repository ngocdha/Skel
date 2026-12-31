# A shared minimal coding toolset for Skel

Research note · 14 December 2026 · Toolset for Phase 5

This is a proposal from before the tools were built. It is not kept up to date: see [Tools](tools.md) for how
they are now.

**Recommendation.** Keep four tools in the shared profile. Use
one definition of each action, one set of execution checks and a small adapter
for each supported protocol. Qualify individual model and server revisions.
A model can accept a function declaration yet repeatedly fail to produce a
valid edit. The research supports a shared implementation. It does not
establish one optimal editing format for every model.

## What can be shared

| Tool | Proposed minimal input | Contract |
| --- | --- | --- |
| `exec_command` | `cmd` string | Start a command in the approved workspace. Return bounded output and either an exit status or a live session ID. Use for search, builds and tests. |
| `write_stdin`, now `wait_command` | `session_id` integer, `chars` string | Continue an owned, live process. An empty string polls. Reject stale sessions. Never relaunch the command to poll it. |
| `apply_patch` | `patch` string | Propose a create, update or deletion. Parse the complete patch and use the existing verification, permissions and approval path. |
| [`read`](../../skel/cli/src/read.rs) | `path` string, optional integer `offset` and `limit` | Return numbered UTF-8 text under the turn’s filesystem permissions without shell quoting. Start at line 1 by default. Return the next line number or null at EOF. |

These are proposed minimal arguments for a portable profile. The existing
[shell schemas](../../codex-rs/core/src/tools/handlers/shell_spec.rs)
also expose optional controls. Keep host defaults for time and output limits.
Retain required approval and execution settings. Test interactive commands
separately since some require a PTY. A profile that needs more fields should
declare them explicitly. Send the final answer as a message.

Use flat objects with primitive fields. For adapters that require every field,
make the `read` defaults explicit (`offset` 1, `limit` 200). See the strict
schema rules in [OpenAI function calling](https://developers.openai.com/api/docs/guides/function-calling).
Reject unknown properties in Skel even if a provider cannot express the restriction. Preserve native call IDs, order and model-step boundaries.
Validate a complete batch against the tools advertised for that step before
dispatch. Keep denied, failed, truncated and still-running results distinct.

A small tool list does not constrain shell capabilities. A shell can edit
files and start other programs. The sandbox and approval policy remain the
authority for every command, including writes outside the patch handler.
A read-only profile must enforce read-only access independently.

## Where protocols differ

| Route | Required adapter behavior | Skel status on 14 December 2026 |
| --- | --- | --- |
| OpenAI Responses, including a qualified ChatGPT sign-in route | Pair function outputs by call ID and preserve required reasoning items. Keep the existing native patch representation where supported. [Function calling](https://developers.openai.com/api/docs/guides/function-calling) | Responses exists. [Subscription sign-in](https://developers.openai.com/codex/auth) and billing isolation in Skel still require Phase 4 checks. |
| Chat Completions | Reassemble argument strings, group assistant calls, return matching tool messages. Skel already [wraps patch text in JSON](../../codex-rs/core/src/client/chat.rs). [OpenAI tool calls](https://developers.openai.com/api/docs/guides/function-calling) | Local fixtures passed. Check each server's model template, IDs, finish and replay behavior. |
| Claude Messages | Declare client tools with input schemas. Return results linked to the original tool-use blocks. [Anthropic tool use](https://platform.claude.com/docs/en/agents-and-tools/tool-use/overview) | Technically feasible. Direct API access is outside the subscription-only experiment. |
| Claude Code with a Team seat | Keep built-in tools off and MCP empty. Accept a single validated proposal per process. The CLI's [structured output option](https://code.claude.com/docs/en/cli-reference) applies to the final result. It does not supply Skel's tool loop. | The [probe](claude-probe.md) uses a fixed read, replace and final sequence. It has no general shell or patch integration. Keep credentials with the official CLI and review [usage conditions](https://code.claude.com/docs/en/legal-and-compliance) before integration or distribution. |
| Gemini native | Map declarations and results to Gemini's API. For stateless Interactions replay, retain all returned model steps, including required signatures. [Google function calling](https://ai.google.dev/gemini-api/docs/function-calling) | Would need a native adapter or a separately qualified compatible endpoint. |
| Local servers | Check the actual model, chat template and parser. [vLLM](https://docs.vllm.ai/en/stable/features/tool_calling/) has model-specific parsers. [Ollama native streaming](https://docs.ollama.com/capabilities/tool-calling) can require replaying thinking and calls together. | A local server's native support does not establish compatibility with Skel's current Chat contract. |

If a model lacks native calling, an explicitly selected structured proposal
mode can work if it passes the same tests. Never extract commands from prose
or automatically switch providers after a malformed call. Models that cannot
meet the contract should remain text-only or unsupported.

## What the evidence shows

- [Pi's CLI](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/cli.md)
  defaults to read, bash, edit and write. Its [model layer](https://github.com/earendil-works/pi/blob/main/packages/ai/README.md)
  restricts chat support to tool-capable models and varies enforcement by
  provider. This is a useful implementation precedent, not a ranking of tools.
- [SWE-agent, section 5.1](https://arxiv.org/html/2405.15793v2) reported
  18.0% resolved on SWE-bench Lite with GPT-4 Turbo versus 10.3% without the
  editor. That supports retaining a dedicated edit operation. The study
  did not compare Skel patches with exact replacements on current models.
- [A Claude Code and Codex CLI ablation](https://arxiv.org/abs/2607.10569)
  tested default, shell-only and code-execution-only configurations. The
  cost advantage varied by harness and task. On SWE-bench Mini, the single
  code-execution tool saved cost with Codex while Claude's estimated cost
  increase was statistically inconclusive. This preprint does not establish
  a universal winner or measure subscription throughput.
- [Claude's editor](https://platform.claude.com/docs/en/agents-and-tools/tool-use/text-editor-tool)
  supports exact replacement. [OpenAI's patch tool](https://developers.openai.com/api/docs/guides/tools-apply-patch)
  accepts structured edit operations. Neither is identical to Skel's custom
  patch grammar. JSON wrapping resolves transport differences but leaves the
  model responsible for producing correct patch text.

## Implementation and decision test

1. Reuse [Core tool planning](../../codex-rs/core/src/tools/spec_plan.rs)
   and [patch handling](../../codex-rs/core/src/tools/handlers/apply_patch.rs).
   Patch registration depended on model metadata then. Every model has the
   patch tool now. Explicitly qualify
   a JSON binding before offering it on a new route. Never override policy.
   Avoid a new service. [MCP](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)
   can expose tool schemas to clients but still leaves model formatting and
   replay to the client.
2. Run equivalent local fixtures through each adapter. Compare the resulting
   actions, observed output, filesystem diff and exact invocation counts.
   Include fragmented and invalid batches, polling, cancellation, denials,
   stale files, Unicode, duplicate IDs, interrupted edits and cold resume.
   Retry no mutation whose outcome is uncertain.
3. During separately authorized qualification, keep the minimal prompt fixed.
   Measure verified repairs per hour, invalid calls, patch failures, repeated
   reads and timeouts per model. Compare against each route's Phase 4 control.
   If patch grammar is a recurring problem, test a shared
   `edit(path, old_text, new_text)` alternative on update tasks. Require a
   unique match, recheck the source and verify the resulting diff. Test
   creation and deletion separately before considering full replacement.
   Check page boundaries, long lines, Unicode and permission errors for `read`.

The Skel handler has local fixture coverage on Chat and Responses. The
[Claude CLI integration](claude-probe.md) also passed live read and repair checks on macOS arm64.
