use super::*;
use pretty_assertions::assert_eq;
use std::collections::BTreeMap;

fn windows_shell_guidance_description() -> String {
    format!("\n\n{}", windows_shell_guidance())
}

#[test]
fn exec_command_tool_matches_expected_spec() {
    let tool = create_exec_command_tool(
        ExecCommandHandlerOptions {
            include_windows_shell_guidance: cfg!(windows),
            has_powershell: crate::shell::default_user_shell().shell_type
                == crate::shell::ShellType::PowerShell,
            ..Default::default()
        },
        ShellToolContext::Direct,
    );

    let description = if cfg!(windows) {
        format!(
            "Runs a command in a PTY, returning output or a session ID for ongoing interaction.{}",
            windows_shell_guidance_description()
        )
    } else {
        "Runs a command in a PTY, returning output or a session ID for ongoing interaction."
            .to_string()
    };
    let yield_time_ms_description = if cfg!(windows) {
        "Maximum time to wait before returning a session ID for a still-running command. Commands that finish sooner return immediately. For ordinary commands, omit this parameter to use the 10000 ms default. Effective range on Windows is 10000-30000 ms."
    } else {
        "Wait before yielding output. Defaults to 10000 ms; effective range is 250-30000 ms."
    };

    let mut properties = BTreeMap::from([
        (
            "cmd".to_string(),
            JsonSchema::string(Some("Shell command to execute.".to_string())),
        ),
        (
            "workdir".to_string(),
            JsonSchema::string(Some(
                    "Working directory for the command. Defaults to the turn cwd."
                        .to_string(),
                )),
        ),
        (
            "shell".to_string(),
            JsonSchema::string(Some(
                    "Shell binary to launch. Defaults to the user's default shell.".to_string(),
                )),
        ),
        (
            "tty".to_string(),
            JsonSchema::boolean(Some(
                    "True allocates a PTY for the command; false or omitted uses plain pipes."
                        .to_string(),
                )),
        ),
        (
            "yield_time_ms".to_string(),
            JsonSchema::number(Some(yield_time_ms_description.to_string())),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                    "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy.".to_string(),
                )),
        ),
        (
            "login".to_string(),
            JsonSchema::boolean(Some(
                    if crate::shell::default_user_shell().shell_type == crate::shell::ShellType::PowerShell {
                        "Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit."
                    } else {
                        "Request login-shell startup. Omit to inherit."
                    }.to_string(),
                )),
        ),
    ]);
    properties.extend(create_approval_parameters(
        /*exec_permission_approvals_enabled*/ false,
    ));

    assert_eq!(
        tool,
        ToolSpec::Function(ResponsesApiTool {
            name: "exec_command".to_string(),
            description,
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                properties,
                Some(vec!["cmd".to_string()]),
                Some(false.into())
            ),
            output_schema: Some(unified_exec_output_schema().into()),
        })
    );
}

#[test]
fn login_description_follows_the_reported_shell() {
    for (has_powershell, expected) in [
        (false, "Request login-shell startup. Omit to inherit."),
        (
            true,
            "Login-shell startup. In PowerShell, false skips profiles. Keep them enabled for profile-defined commands, even unattended. Omit to inherit.",
        ),
    ] {
        let ToolSpec::Function(tool) = create_exec_command_tool(
            ExecCommandHandlerOptions {
                has_powershell,
                ..Default::default()
            },
            ShellToolContext::Direct,
        ) else {
            panic!("expected a function tool")
        };
        let schema = serde_json::to_value(tool.parameters).unwrap();
        assert_eq!(schema["properties"]["login"]["description"], expected);
    }
}

#[test]
fn write_stdin_tool_matches_expected_spec() {
    let tool = create_write_stdin_tool(ShellToolContext::Direct);

    let properties = BTreeMap::from([
        (
            "session_id".to_string(),
            JsonSchema::number(Some(
                "Identifier of the running unified exec session.".to_string(),
            )),
        ),
        (
            "chars".to_string(),
            JsonSchema::string(Some(
                "Bytes to write to stdin. Defaults to empty, which polls without writing.".to_string(),
            )),
        ),
        (
            "yield_time_ms".to_string(),
            JsonSchema::number(Some(
                "Wait before yielding output. Non-empty writes default to 250 ms and cap at 30000 ms; empty polls wait 5000-300000 ms by default.".to_string(),
            )),
        ),
        (
            "max_output_tokens".to_string(),
            JsonSchema::number(Some(
                "Output token budget. Defaults to 10000 tokens; larger requests may be capped by policy.".to_string(),
            )),
        ),
    ]);

    assert_eq!(
        tool,
        ToolSpec::Function(ResponsesApiTool {
            name: "write_stdin".to_string(),
            description:
                "Writes characters to an existing unified exec session and returns recent output."
                    .to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                properties,
                Some(vec!["session_id".to_string()]),
                Some(false.into())
            ),
            output_schema: Some(unified_exec_output_schema().into()),
        })
    );
}

#[test]
fn request_permissions_tool_includes_full_permission_schema() {
    let ToolSpec::Namespace(namespace) =
        create_request_permissions_tool(/*per_environment_context*/ true)
    else {
        panic!("expected permissions namespace");
    };

    let properties = BTreeMap::from([
        (
            "reason".to_string(),
            JsonSchema::string(Some(
                "Optional short explanation for why additional permissions are needed.".to_string(),
            )),
        ),
        (
            "environment_id".to_string(),
            JsonSchema::string(Some(
                "ID from <environment_context>. Required when more than one environment is attached.".to_string(),
            )),
        ),
        ("permissions".to_string(), permission_profile_schema()),
    ]);

    assert_eq!(
        namespace.tools,
        vec![ResponsesApiNamespaceTool::Function(ResponsesApiTool {
            name: "request_permissions".to_string(),
            description: "Request additional filesystem or network permissions from the user and wait for the client to grant a subset of the requested permission profile. `environment_id` is required when more than one environment is attached. Relative filesystem paths resolve against the selected environment cwd. Granted permissions apply automatically to later shell-like commands in the current turn, or for the rest of the session if the client approves them at session scope.".to_string(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                properties,
                Some(vec!["permissions".to_string()]),
                Some(false.into())
            ),
            output_schema: None,
        })]
    );
}

#[test]
fn direct_tools_describe_plain_pipes_and_hide_rejected_escalation() {
    let spec = |direct_tools, hide_escalation| {
        let ToolSpec::Function(tool) = create_exec_command_tool(
            ExecCommandHandlerOptions {
                direct_tools,
                hide_escalation,
                ..Default::default()
            },
            ShellToolContext::Direct,
        ) else {
            panic!("expected a function tool")
        };
        tool
    };
    let keys = |tool: &ResponsesApiTool| {
        let properties = tool.parameters.properties.as_ref().unwrap();
        properties.keys().cloned().collect::<Vec<_>>()
    };
    let stock = spec(false, false);
    let offered = spec(true, false);
    assert_eq!(offered.description, DIRECT_EXEC_COMMAND_DESCRIPTION);
    assert_eq!(offered.parameters, stock.parameters);
    let escalation = ["justification", "prefix_rule", "sandbox_permissions"];
    let expected: Vec<_> = keys(&stock)
        .into_iter()
        .filter(|name| !escalation.contains(&name.as_str()))
        .collect();
    assert_eq!(expected.len() + escalation.len(), keys(&stock).len());
    assert_eq!(keys(&spec(true, true)), expected);
}

#[test]
fn skel_tools_drop_shell_login_and_output_tokens_and_point_at_wait_command() {
    let spec = |skel_tools| {
        let ToolSpec::Function(tool) = create_exec_command_tool(
            ExecCommandHandlerOptions {
                direct_tools: true,
                hide_escalation: true,
                skel_tools,
                ..Default::default()
            },
            ShellToolContext::Direct,
        ) else {
            panic!("expected a function tool")
        };
        tool
    };
    let keys = |tool: &ResponsesApiTool| {
        let properties = tool.parameters.properties.as_ref().unwrap();
        properties.keys().cloned().collect::<Vec<_>>()
    };

    // Off: the direct-tools spec is unchanged.
    let stock = spec(false);
    assert_eq!(stock.description, DIRECT_EXEC_COMMAND_DESCRIPTION);
    assert_eq!(
        keys(&stock),
        [
            "cmd",
            "login",
            "max_output_tokens",
            "shell",
            "tty",
            "workdir",
            "yield_time_ms"
        ]
    );
    assert_eq!(
        stock.output_schema,
        Some(unified_exec_output_schema().into())
    );
    assert_eq!(
        stock.output_schema.as_ref().unwrap().clone().into_value()["properties"]["session_id"]["description"],
        "Session identifier to pass to write_stdin when the process is still running."
    );

    let skel = spec(true);
    assert_eq!(skel.description, SKEL_EXEC_COMMAND_DESCRIPTION);
    assert!(skel.description.contains("`wait_command`"));
    assert!(!skel.description.contains("write_stdin"));
    assert_eq!(keys(&skel), ["cmd", "tty", "workdir", "yield_time_ms"]);
    assert_eq!(skel.parameters.required, stock.parameters.required);
    // What is meant to run on is started so that no call waits for it.
    assert!(
        skel.description
            .contains("Start a server or a watcher with `&`")
    );
    let stock_properties = stock.parameters.properties.as_ref().unwrap();
    for (name, schema) in skel.parameters.properties.as_ref().unwrap().iter() {
        // Skel waits longer.
        let same = Some(schema) == stock_properties.get(name);
        assert_eq!(same, name != "yield_time_ms", "{name}");
    }
    let wait = &skel.parameters.properties.as_ref().unwrap()["yield_time_ms"];
    assert!(wait.description.as_ref().unwrap().ends_with(&format!(
        "{} by default and at most.",
        crate::unified_exec::SKEL_YIELD_TIME_MS
    )));
    let output = skel.output_schema.unwrap().into_value();
    assert_eq!(
        output["properties"]["session_id"]["description"],
        "Session identifier to pass to wait_command when the process is still running."
    );
}

#[test]
fn wait_command_tool_matches_expected_spec() {
    let ToolSpec::Function(tool) = create_wait_command_tool() else {
        panic!("expected a function tool")
    };
    assert_eq!(tool.name, "wait_command");
    assert_eq!(
        tool.description,
        "Waits for a command that is still running and returns its new output. Set `stop` to true to interrupt it. `input` requires a command started with `tty` true."
    );
    assert!(!tool.strict);
    assert_eq!(
        serde_json::to_value(&tool.parameters).unwrap(),
        serde_json::json!({
            "type": "object",
            "properties": {
                "session_id": {
                    "type": "number",
                    "description": "Session ID that exec_command returned for the running command."
                },
                "wait": {
                    "type": "number",
                    "description": "Milliseconds to wait for the command to end: 30000 by default, up to 300000. If it has ended and only left processes running: 5000 by default. With `input` or `stop`: 250 by default, up to 30000."
                },
                "input": {
                    "type": "string",
                    "description": "Text to write to the command's stdin. Requires a command started with `tty` true. Omit to only wait."
                },
                "stop": {
                    "type": "boolean",
                    "description": "True interrupts the command, like Ctrl-C. Cannot be combined with `input`."
                }
            },
            "required": ["session_id"],
            "additionalProperties": false
        })
    );
    assert_eq!(
        tool.output_schema,
        Some(unified_exec_output_schema_for("wait_command").into())
    );
}

#[test]
fn skel_tools_one_shot_exec_command_names_no_poller() {
    use crate::tools::handlers::ExecCommandHandler;
    use crate::tools::registry::ToolExecutor;

    let description = |skel_tools| {
        let ToolSpec::Function(tool) = ExecCommandHandler::one_shot(ExecCommandHandlerOptions {
            skel_tools,
            ..Default::default()
        })
        .spec() else {
            panic!("expected a function tool")
        };
        let properties = tool.parameters.properties.unwrap();
        assert!(!properties.contains_key("yield_time_ms"));
        assert!(properties.contains_key("timeout_ms"));
        tool.description
    };

    // Off: today's one-shot wording.
    assert_eq!(
        description(false),
        EXEC_COMMAND_DESCRIPTION.replacen(
            "Runs a command in a PTY, returning output or a session ID for ongoing interaction.",
            "Runs a command to completion and returns its output. The process is terminated on timeout or cancellation and cannot be resumed.",
            1,
        )
    );
    let skel = description(true);
    assert_eq!(
        skel,
        "Runs a shell command to completion and returns its output. The process is terminated on timeout or cancellation and cannot be resumed."
    );
    for stale in ["wait_command", "write_stdin", "yield_time_ms", "session ID"] {
        assert!(!skel.contains(stale), "{stale}");
    }
}
