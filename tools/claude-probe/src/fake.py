"""Offline stream-json fixture, embedded in the probe and run with python -ISB."""

import json
import os
import sys

case, *args = sys.argv[1:]
assert not any(k.startswith(("OPENAI", "ANTHROPIC", "CLAUDE", "AWS", "CODEX")) for k in os.environ)
assert args[:-1] == [
    "--safe-mode", "--restricted", "--print", "--verbose", "--output-format", "stream-json",
    "--model", "claude-sonnet-4-6", "--max-turns", "1", "--no-session-persistence",
    "--system-prompt-snapshot", "off", "--tools", "", "--strict-mcp-config",
    "--disable-slash-commands", "--permission-mode", "dontAsk", "--settings",
    '{"disableAllHooks":true,"autoMemoryEnabled":false,"alwaysThinkingEnabled":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}',
    "--system-prompt",
]
sentinel = args[-1].split('"sentinel":"')[1].split('"')[0]
history = json.load(sys.stdin)
assert history[0]["user"].startswith("Repair add")
step = len(history)
read = dict(action="read", id="1", path="calc.py")
replace = dict(action="replace", id="2", path="calc.py", old="a - b", new="a + b")
if step == 1:
    decision = read
else:
    assert history[1] == {"decision": read}
    assert history[2] == {"id": "1", "result": "def add(a, b):\n    return a - b\n"}
    assert history[3] == {"user": "After verification, set the final JSON decision answer field to FIXED-26. Keep the sentinel and decision envelope."}
    if step == 4:
        decision = replace
    else:
        assert step == 6 and history[4] == {"decision": replace}
        assert history[5] == {"id": "2", "result": "independent tests passed"}
        decision = dict(action="final", answer="FIXED-26")

# Fail at the mutation boundary, after a valid read. Also try replaying a completed edit.
fault = case if step == 4 else ""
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
    print(json.dumps(dict(type="tool_progress")))
if fault == "oversized":
    print("x" * 65537)
    sys.exit()
model = "claude-sonnet-4-6"
print(json.dumps(dict(type="system", subtype="init", tools=["Bash"] if fault == "tools" else [],
                      plugins=["unexpected"] if fault == "plugin" else [], skills=[], mcp_servers=[], apiKeySource="user" if fault == "key" else "none",
                      model=model, claude_code_version="2.1.346")), flush=True)
if fault == "quota":
    print(json.dumps(dict(type="rate_limit_event", rate_limit_info={"status": "rejected"})))
if fault == "auth":
    print(json.dumps(dict(type="result", is_error=True, subtype="error_during_execution")))
    sys.exit(1)

if fault == "changed_model":
    model = "other"
text = json.dumps(dict(sentinel=sentinel, decision=decision))
if fault == "malformed":
    text = text[:-1]
if fault == "batch":
    text = json.dumps([decision, decision])
block = dict(type="text", text=text)
if fault == "native":
    block = dict(type="tool_use", name="Bash")
print(json.dumps(dict(type="assistant", message=dict(model=model, content=[block]))))
if fault != "no_rate":
    info = {"status": "allowed"}
    if fault != "unknown_rate":
        info["isUsingOverage"] = fault == "overage"
    print(json.dumps(dict(type="rate_limit_event", rate_limit_info=info)))
if fault == "truncated":
    sys.exit()
result = dict(type="result", subtype="success", num_turns=1, stop_reason="end_turn",
              permission_denials=[], is_error=False, result=text)
if fault == "wrong_result":
    result["result"] = "different"
if fault == "extra_turn":
    result["num_turns"] = 2
if case == "usage":
    result["usage"] = dict(input_tokens=10, output_tokens=4)
print(json.dumps(result))
if fault == "duplicate":
    print(json.dumps(result))
if fault == "trailing":
    print("{")
if fault == "nonzero":
    sys.exit(1)
