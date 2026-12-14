"""Offline stream-json fixture, embedded in the probe and run with python -ISB."""

import json
import os
import sys

case, invocation, *args = sys.argv[1:]
assert not any(
    k.startswith(("OPENAI", "ANTHROPIC", "CLAUDE", "AWS", "CODEX")) for k in os.environ
)
settings = '{"disableAllHooks":true,"autoMemoryEnabled":false,"fallbackModel":[],"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}'
policy = "cc-plugin-sec-default@builtin"
base = ["--safe-mode", "--restricted"]
skel = case.startswith("skel_")
case = case.removeprefix("skel_")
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
                "loggedIn": case != "signed_out",
                "expired": case == "expired",
                "apiProvider": "firstParty",
                "authMethod": "claude.ai",
                "subscriptionType": "team",
                "apiKeySource": "user" if case == "api_key" else None,
                "extraUsageEnabled": case == "credits",
                "orgId": "other"
                if fault == "managed_account" or case == "other_seat"
                else "fixture",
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
    "claude-haiku-5-5",
    "--effort",
    "low" if case == "plumbing" else "medium",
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
if skel:
    import time
    from pathlib import Path

    assert history["transport"] == "claude_code_proposal"
    assert history["model"] == "claude-haiku-5-5"
    functions = {
        t["function"]["name"]: t["function"]["parameters"] for t in history["tools"]
    }
    assert "path" in functions["read"]["properties"]
    assert "patch" in functions["apply_patch"]["properties"]
    messages = history["messages"]
    assert messages[0]["role"] == "system"
    replies = [m for m in messages if m["role"] == "tool"]
    step = len(replies)
    logs = Path.cwd().parent
    with (logs / "fixture-invocations").open("a") as log:
        print(invocation, file=log)
    if fault == "cancel":
        if os.fork() == 0:
            (logs / "fixture-child").write_text(str(os.getpid()))
            time.sleep(15)
            (logs / "orphan").touch()
            sys.exit()
        time.sleep(15)
    if step == 0:
        decision = {
            "action": "tool",
            "id": "1",
            "name": "read",
            "arguments": {"path": "counter.py"},
        }
    elif step == 1:
        assert "return n - 1" in replies[0]["content"]
        decision = {
            "action": "tool",
            "id": "2",
            "name": "apply_patch",
            "arguments": {
                "patch": "*** Begin Patch\n*** Update File: counter.py\n@@\n-    return n - 1\n+    return n + 1\n*** End Patch\n"
            },
        }
        if fault == "unknown":
            decision["name"] = "not_a_tool"
        if fault == "schema":
            decision["arguments"]["extra"] = True
    else:
        assert step == 2 and replies[1]["tool_call_id"] == "2"
        decision = {
            "action": "final",
            "answer": "REPLAY-35"
            if "REPLAY-35" in messages[-1]["content"]
            else "FIXED-35",
        }
else:
    assert history[0]["user"].startswith(
        "Return" if case == "plumbing" else "Repair add"
    )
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
    if case == "plumbing":
        decision = {"action": "final", "answer": "READY"}
    elif step == 1:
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
model = "claude-haiku-5-5"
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
if fault == "thinking":
    print(
        json.dumps(
            {
                "type": "system",
                "subtype": "thinking_tokens",
                "estimated_tokens": 10,
                "estimated_tokens_delta": 10,
            }
        )
    )
    for kind in ["thinking", "redacted_thinking"]:
        print(
            json.dumps(
                {
                    "type": "assistant",
                    "message": {"model": model, "content": [{"type": kind}]},
                }
            )
        )
print(json.dumps(assistant))
if fault != "no_rate":
    info = {"status": "allowed"}
    if fault.startswith("warning"):
        info["status"] = "allowed_warning"
        if fault != "warning_missing":
            info["overageEnabled"] = fault == "warning_overage"
    if fault == "credits_required":
        info["errorCode"] = "credits_required"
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
