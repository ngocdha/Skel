use crate::function_tool::FunctionCallError;
use crate::sandboxing::SandboxPermissions;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnEnvironment;
use crate::shell::Shell;
use crate::shell::ShellInvocation;
use crate::shell::get_shell_by_model_provided_path;
use crate::tools::context::ToolEnvironments;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolOutput;
use crate::tools::context::ToolPayload;
use crate::tools::handlers::parse_arguments;
use crate::tools::hook_names::HookToolName;
use crate::tools::registry::PostToolUsePayload;
use crate::unified_exec::SKEL_YIELD_TIME_MS;
use codex_protocol::models::AdditionalPermissionProfile;
use codex_shell_command::shell_detect::detect_shell_type;
use codex_tools::ToolSpec;
use codex_utils_path_uri::PathUri;
use futures::future::BoxFuture;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::Arc;

mod exec_command;
pub(crate) mod preparation;
mod write_stdin;

pub use exec_command::ExecCommandHandler;
pub(crate) use exec_command::ExecCommandHandlerOptions;
pub use write_stdin::WriteStdinHandler;

use preparation::ExecCommandLifetime;
use preparation::ParsedExecCommand;

/// Whether `exec_command` with these arguments cannot change anything. See
/// [`preparation::PreparedExecCommand::changes_nothing`].
pub(crate) async fn changes_nothing(
    arguments: &str,
    session: &Session,
    step: &StepContext,
) -> bool {
    // With several executors a call can choose one that is not looked at here.
    let Ok(environment) = step.environments.resolve_env(/*target*/ None) else {
        return false;
    };
    let prepared = ParsedExecCommand::parse(arguments, session, step, environment)
        .and_then(|parsed| parsed.prepare(ExecCommandLifetime::Interactive));
    match prepared {
        Ok(prepared) => prepared.changes_nothing(session, step).await,
        Err(_) => false,
    }
}

#[derive(Deserialize)]
struct TerminalSessionArgs {
    session_id: i32,
}

/// Terminal tools expose the unified-exec process ID as `session_id`.
pub(crate) fn terminal_session_for_input(
    invocation: &ToolInvocation,
) -> BoxFuture<'_, Result<ToolEnvironments, FunctionCallError>> {
    Box::pin(async move {
        let ToolPayload::Function { arguments } = &invocation.payload else {
            return Err(FunctionCallError::Fatal(
                "expected function arguments for terminal session".to_string(),
            ));
        };
        let args: TerminalSessionArgs = parse_arguments(arguments)?;
        let snapshot = &invocation.step_context.environments;
        if snapshot.environments.len() <= 1 {
            snapshot.resolve_env(/*target*/ None)?;
        }
        let terminal = invocation
            .session
            .services
            .unified_exec_manager
            .resolve_terminal(args.session_id)
            .await
            .map_err(|err| {
                FunctionCallError::RespondToModel(format!(
                    "{} failed: {err}",
                    invocation.tool_name.name
                ))
            })?;
        snapshot.resolve_env(Some(&terminal.environment_id))?;
        Ok(ToolEnvironments::Terminal(terminal))
    })
}

#[derive(Debug, Deserialize)]
pub(crate) struct ExecCommandArgs {
    pub(crate) cmd: String,
    #[serde(default)]
    shell: Option<String>,
    #[serde(default)]
    login: Option<bool>,
    #[serde(default = "default_tty")]
    tty: bool,
    #[serde(default)]
    yield_time_ms: Option<u64>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<usize>,
    #[serde(default)]
    sandbox_permissions: Option<SandboxPermissions>,
    #[serde(default)]
    additional_permissions: Option<AdditionalPermissionProfile>,
    #[serde(default)]
    justification: Option<String>,
    #[serde(default)]
    prefix_rule: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct ExecCommandWorkdirArgs {
    // Keep this raw until after environment selection; relative paths must be
    // resolved against the selected environment cwd, not the process cwd.
    #[serde(default)]
    workdir: Option<String>,
}

impl ExecCommandWorkdirArgs {
    /// Share cwd resolution between hooks and execution after environment selection.
    fn resolve_cwd(&self, environment: &TurnEnvironment) -> Result<PathUri, FunctionCallError> {
        self.workdir
            .as_deref()
            .filter(|workdir| !workdir.is_empty())
            .map_or_else(
                || Ok(environment.cwd().clone()),
                |workdir| environment.cwd().join(workdir),
            )
            .map_err(|err| FunctionCallError::RespondToModel(err.to_string()))
    }
}

/// Parameter order for argument errors; any others follow alphabetically.
const PARAMETER_ORDER: &[&str] = &[
    "cmd",
    "session_id",
    "workdir",
    "tty",
    "yield_time_ms",
    "timeout_ms",
    "wait",
    "input",
    "stop",
    "max_output_tokens",
    "environment_id",
    "sandbox_permissions",
    "justification",
    "prefix_rule",
    "additional_permissions",
];

/// Under Skel's `skel_tools` setting, reject a missing or unknown argument with
/// an error that names every parameter the tool's schema declares. No aliases.
pub(crate) fn check_declared_arguments(
    spec: &ToolSpec,
    arguments: &str,
) -> Result<(), FunctionCallError> {
    let ToolSpec::Function(tool) = spec else {
        return Ok(());
    };
    let declared = tool.parameters.properties.as_deref();
    let required = tool.parameters.required.as_deref().unwrap_or_default();
    let mut names = declared
        .map(|properties| properties.keys().map(String::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    names.sort_by_key(|name| {
        (
            !required.iter().any(|required| required == name),
            PARAMETER_ORDER
                .iter()
                .position(|known| known == name)
                .unwrap_or(PARAMETER_ORDER.len()),
        )
    });
    let parameters = names
        .iter()
        .map(|name| {
            if required.iter().any(|required| required == name) {
                format!("{name} (required)")
            } else {
                (*name).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    let tool_name = &tool.name;
    let fail = |problem: String| {
        FunctionCallError::RespondToModel(format!(
            "{tool_name}: {problem}; parameters: {parameters}"
        ))
    };
    let arguments = if arguments.trim().is_empty() {
        "{}"
    } else {
        arguments
    };
    let value: serde_json::Value = serde_json::from_str(arguments)
        .map_err(|err| fail(format!("arguments are not valid JSON ({err})")))?;
    let Some(object) = value.as_object() else {
        return Err(fail("arguments must be a JSON object".to_string()));
    };
    let mut problems = Vec::new();
    let missing = required
        .iter()
        .filter(|name| !object.contains_key(name.as_str()))
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let noun = if missing.len() == 1 {
            "parameter"
        } else {
            "parameters"
        };
        problems.push(format!("missing {noun} {}", missing.join(", ")));
    }
    let mut unknown = object
        .keys()
        .filter(|key| !names.contains(&key.as_str()))
        .map(|key| format!("`{key}`"))
        .collect::<Vec<_>>();
    unknown.sort();
    if !unknown.is_empty() {
        let noun = if unknown.len() == 1 {
            "parameter"
        } else {
            "parameters"
        };
        problems.push(format!("unknown {noun} {}", unknown.join(", ")));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(fail(problems.join("; ")))
    }
}

fn default_exec_yield_time_ms(skel_tools: bool) -> u64 {
    match skel_tools {
        true => SKEL_YIELD_TIME_MS,
        false => 10_000,
    }
}

fn default_write_stdin_yield_time_ms() -> u64 {
    250
}

fn default_tty() -> bool {
    false
}

#[derive(Debug)]
pub(crate) struct ResolvedCommand {
    pub(crate) command: Vec<String>,
    pub(crate) shell: ShellInvocation,
}

fn post_unified_exec_tool_use_payload(
    invocation: &ToolInvocation,
    result: &dyn ToolOutput,
) -> Option<PostToolUsePayload> {
    let ToolPayload::Function { .. } = &invocation.payload else {
        return None;
    };

    let tool_input = result.post_tool_use_input(&invocation.payload)?;
    let tool_use_id = result.post_tool_use_id(&invocation.call_id);
    let tool_response = result.post_tool_use_response(&tool_use_id, &invocation.payload)?;
    let committed_tool = result.committed_tool_name();
    Some(PostToolUsePayload {
        tool_cwd: result.post_tool_use_cwd(),
        tool_name: match committed_tool {
            Some("apply_patch") => HookToolName::apply_patch(),
            Some(name) => HookToolName::new(name),
            None => HookToolName::bash(),
        },
        tool_use_id,
        parent_tool_use_id: committed_tool.map(|_| invocation.call_id.to_string()),
        tool_input,
        tool_response,
    })
}

pub(crate) fn get_command(
    args: &ExecCommandArgs,
    session_shell: Arc<Shell>,
    allow_login_shell: bool,
) -> Result<ResolvedCommand, String> {
    let use_login_shell = match args.login {
        Some(true) if !allow_login_shell => {
            return Err(
                "login shell is disabled by config; omit `login` or set it to false.".to_string(),
            );
        }
        Some(use_login_shell) => use_login_shell,
        None => allow_login_shell,
    };

    let shell = match args.shell.as_deref() {
        Some(requested) if detect_shell_type(requested) != Some(session_shell.shell_type) => {
            get_shell_by_model_provided_path(&PathBuf::from(requested))
        }
        _ => Arc::unwrap_or_clone(session_shell),
    };
    Ok(ResolvedCommand {
        command: shell.derive_exec_args(&args.cmd, use_login_shell),
        shell: ShellInvocation {
            shell,
            use_login_shell,
        },
    })
}

#[cfg(test)]
#[path = "unified_exec_tests.rs"]
mod tests;
