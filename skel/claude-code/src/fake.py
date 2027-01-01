"""Offline Claude Code fixture, run with python -ISB. This part answers the metadata
commands. `fake_step.py` follows it for one step, or `fake_session.py` for a session."""

import json
import os
import sys

case, invocation, logs, *args = sys.argv[1:]
assert not any(
    k.startswith(("OPENAI", "ANTHROPIC", "AWS", "CODEX")) for k in os.environ
)
settings = '{"disableAllHooks":true,"autoMemoryEnabled":false,"fallbackModel":[],"fastMode":false,"enabledPlugins":{"cc-plugin-agents-md@builtin":false,"cc-plugin-flag@builtin":false,"cc-plugin-flag-gate@builtin":false,"cc-plugin-plugin-authoring@builtin":false,"cc-plugin-privacy@builtin":false,"cc-plugin-telemetry@builtin":false,"cc-plugin-verbs@builtin":false}}'
policy = "cc-plugin-sec-default@builtin"
base = ["--safe-mode", "--restricted"]
if case.startswith("skel_"):
    # Each start of the CLI by Skel, the checks before a session too.
    with open(f"{logs}/fixture-starts", "a") as log:
        print(*args[:4], file=log)
case = case.removeprefix("skel_")
managed = case.startswith("managed")
fault = case if invocation == "2" else ""

# Emulate the exact metadata commands used before every model process.
if args == ["--version"]:
    print("2.1.355 (Claude Code)")
    sys.exit()
signed_out = f"{logs}/fixture-signed-out"
if args == ["auth", "logout"]:
    if case != "stays":
        open(signed_out, "w").close()
    if case == "leaves":
        print("It may still work until you revoke it at example.invalid", file=sys.stderr)
    sys.exit(case == "stays")
if os.path.exists(signed_out):
    case = "signed_out"
if args == base + ["auth", "status", "--json"]:
    print(
        json.dumps(
            {
                "loggedIn": case != "signed_out",
                "expired": case == "expired",
                "apiProvider": "firstParty",
                "authMethod": "claude.ai",
                "subscriptionType": {"personal": "max", "api_plan": None}.get(case, "team"),
                "apiKeySource": "user" if case == "api_key" else None,
                "extraUsageEnabled": case == "credits",
                "orgId": "other"
                if fault == "managed_account" or case == "other_seat"
                else "fixture",
                "email": "fixture@example.invalid",
            }
        )
    )
    # As the real one does.
    sys.exit(case == "signed_out")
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
