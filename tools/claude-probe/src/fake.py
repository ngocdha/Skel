"""Offline stream-json fixture, embedded in the probe and run with python -ISB."""

import json
import os
import sys

case, invocation, *args = sys.argv[1:]
assert not any(
    k.startswith(("OPENAI", "ANTHROPIC", "CLAUDE", "AWS", "CODEX")) for k in os.environ
)
settings = '{"disableAllHooks":true,"autoMemoryEnabled":false,"alwaysThinkingEnabled":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}'
policy = "cc-plugin-sec-default@builtin"
base = ["--safe-mode", "--restricted"]
managed = case.startswith("managed")
fault = case if invocation == "2" else ""

# Emulate the exact metadata commands used before every model process.
if args == ["--version"]:
    print("2.1.346 (Claude Code)")
    sys.exit()
if args == base + ["auth", "status", "--json"]:
    print(
        json.dumps(
            {
                "loggedIn": True,
                "apiProvider": "firstParty",
                "authMethod": "claude.ai",
                "subscriptionType": "team",
                "apiKeySource": None,
                "extraUsageEnabled": False,
                "orgId": "other" if fault == "managed_account" else "fixture",
                "email": "fixture@example.invalid",
            }
        )
    )
    sys.exit()
plugins_cmd = base + ["--settings", settings, "plugin"]
if args == plugins_cmd + ["list", "--json"]:
    plugins = [{"id": "disabled", "scope": "user", "enabled": False}]
    if (managed and fault != "managed_removed") or fault == "added":
        plugins.append({"id": policy, "scope": "managed", "enabled": True})
    if fault == "managed_extra":
        plugins.append({"id": "extra", "scope": "managed", "enabled": True})
    if fault == "managed_scope":
        plugins[-1]["scope"] = "user"
    if fault == "managed_write":
        open("unexpected", "w").close()
    print(json.dumps(plugins))
    sys.exit()
if args == plugins_cmd + ["details", policy]:
    assert managed
    print(policy)
    for component in ("Skills", "Agents", "Hooks", "MCP servers", "LSP servers"):
        if fault == "managed_missing" and component == "Agents":
            continue
        active = (
            fault == "managed_hook" or (invocation == "3" and case == "managed_late")
        ) and component == "Hooks"
        print(f"  {component} ({int(active)})")
    if fault == "managed_contradiction":
        print("Hooks (1)")
    if fault == "managed_unknown":
        print("Commands (1)")
    sys.exit()

assert args[:-1] == base + [
    "--print",
    "--verbose",
    "--output-format",
    "stream-json",
    "--model",
    "claude-sonnet-4-6",
    "--max-turns",
    "1",
    "--no-session-persistence",
    "--system-prompt-snapshot",
    "off",
    "--tools",
    "",
    "--strict-mcp-config",
    "--disable-slash-commands",
    "--permission-mode",
    "dontAsk",
    "--settings",
    settings,
    "--system-prompt",
]
sentinel = args[-1].split('"sentinel":"')[1].split('"')[0]
history = json.load(sys.stdin)
assert history[0]["user"].startswith("Repair add")
step = len(history)
assert step == {"1": 1, "2": 4, "3": 6}[invocation]
read = {"action": "read", "id": "1", "path": "calc.py"}
replace = {
    "action": "replace",
    "id": "2",
    "path": "calc.py",
    "old": "a - b",
    "new": "a + b",
}
if step == 1:
    decision = read
else:
    assert history[1] == {"decision": read}
    assert history[2] == {"id": "1", "result": "def add(a, b):\n    return a - b\n"}
    assert history[3] == {
        "user": "After verification, set the final JSON decision answer field to FIXED-26. Keep the sentinel and decision envelope."
    }
    if step == 4:
        decision = replace
    else:
        assert step == 6 and history[4] == {"decision": replace}
        assert history[5] == {"id": "2", "result": "independent tests passed"}
        decision = {"action": "final", "answer": "FIXED-26"}

# Fail at the mutation boundary, after a valid read. Also try replaying a completed edit.
if step == 6 and case in ("repeat", "new_id"):
    decision = replace.copy()
    if case == "new_id":
        decision["id"] = "3"
if step == 6 and case == "ignore_late":
    decision["answer"] = "ignored"
if fault == "duplicate_id":
    decision["id"] = "1"
if fault == "path":
    decision["path"] = "../elsewhere"
if fault == "wrong_edit":
    decision["new"] = "a * b"
if fault == "sentinel":
    sentinel = "wrong"
if fault == "write":
    open("side-effect", "w").close()
if fault == "tool":
    print(json.dumps({"type": "tool_progress"}))
if fault == "oversized":
    print("x" * 65537)
    sys.exit()
model = "claude-sonnet-4-6"
plugins = [{"name": "cc-plugin-sec-default"}] if managed else []
if fault == "plugin":
    plugins = [{"name": "unexpected"}]
if fault == "managed_init_missing":
    plugins = []
if fault == "managed_init_scope":
    plugins[0]["scope"] = "project"
if fault == "managed_init_id":
    plugins[0]["id"] = "other"
if fault == "managed_init_extra":
    plugins.append({"name": "extra"})
init = {
    "type": "system",
    "subtype": "init",
    "tools": ["Bash"] if fault == "tools" else [],
    "plugins": plugins,
    "skills": [],
    "mcp_servers": [],
    "apiKeySource": "user" if fault == "key" else "none",
    "model": model,
    "claude_code_version": "2.1.346",
}
if fault in (
    "managed_skills",
    "managed_mcp_servers",
    "managed_hooks",
    "managed_lsp_servers",
):
    init[fault.removeprefix("managed_")] = ["unexpected"]
wire = json.dumps(init)
if fault == "duplicate_field":
    wire = '{"tools":["Bash"],' + wire[1:]
print(wire, flush=True)
if fault == "managed_hook_event":
    print(json.dumps({"type": "system", "subtype": "hook_started"}))
if fault == "quota":
    print(
        json.dumps(
            {"type": "rate_limit_event", "rate_limit_info": {"status": "rejected"}}
        )
    )
if fault == "auth":
    print(
        json.dumps(
            {"type": "result", "is_error": True, "subtype": "error_during_execution"}
        )
    )
    sys.exit(1)

if fault == "changed_model":
    model = "other"
if fault == "extra_field":
    decision["command"] = "unexpected"
text = json.dumps({"sentinel": sentinel, "decision": decision})
if fault == "duplicate_action":
    text = text.replace('"action":', '"action":"read","action":')
if fault == "markdown":
    text = "```json\n" + text + "\n```"
if fault == "malformed":
    text = text[:-1]
if fault == "batch":
    text = json.dumps([decision, decision])
block = {"type": "text", "text": text}
if fault == "native":
    block = {"type": "tool_use", "name": "Bash"}
assistant = {"type": "assistant", "message": {"model": model, "content": [block]}}
if fault == "managed_child":
    assistant["parent_tool_use_id"] = "unexpected"
if fault == "managed_server_tool":
    assistant["message"]["usage"] = {"server_tool_use": {"web_search_requests": 1}}
if fault == "mixed":
    assistant["message"]["content"].append({"type": "tool_use", "name": "Bash"})
if fault == "incomplete":
    assistant["message"]["stop_reason"] = "max_tokens"
print(json.dumps(assistant))
if fault != "no_rate":
    info = {"status": "allowed"}
    if fault != "unknown_rate":
        info["isUsingOverage"] = fault == "overage"
    print(json.dumps({"type": "rate_limit_event", "rate_limit_info": info}))
if fault == "truncated":
    sys.exit()
result = {
    "type": "result",
    "subtype": "success",
    "num_turns": 1,
    "stop_reason": "end_turn",
    "permission_denials": [],
    "is_error": False,
    "result": text,
}
if fault == "denied":
    result["permission_denials"] = [{"tool_name": "Bash"}]
if fault == "wrong_result":
    result["result"] = "different"
if fault == "extra_turn":
    result["num_turns"] = 2
if case == "usage":
    result["usage"] = {
        "input_tokens": 10,
        "output_tokens": 4,
        "server_tool_use": {"web_search_requests": 0},
    }
if fault == "managed_result_tool":
    result["usage"] = {"server_tool_use": {"web_fetch_requests": 1}}
print(json.dumps(result))
if fault == "duplicate":
    print(json.dumps(result))
if fault == "trailing":
    print("{")
if fault == "nonzero":
    sys.exit(1)
