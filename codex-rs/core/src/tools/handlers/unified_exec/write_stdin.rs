use crate::function_tool::FunctionCallError;
use crate::tools::context::AbortedToolOutput;
use crate::tools::context::ToolEnvironments;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::context::skel_can_read_saved_output;
use crate::tools::context::skel_output_dir;
use crate::tools::handlers::parse_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::LiveEnvironmentResolver;
use crate::tools::registry::PostToolUsePayload;
use crate::tools::registry::PreToolUsePayload;
use crate::tools::registry::ToolExecutor;
use crate::tools::sandboxing::ToolError;
use crate::unified_exec::SKEL_YIELD_TIME_MS;
use crate::unified_exec::UnifiedExecContext;
use crate::unified_exec::UnifiedExecError;
use crate::unified_exec::WriteStdinInteractionEvent;
use crate::unified_exec::WriteStdinRequest;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use futures::future::BoxFuture;
use serde::Deserialize;

use super::super::shell_spec::DIRECT_WRITE_STDIN_DESCRIPTION;
use super::super::shell_spec::ShellToolContext;
use super::super::shell_spec::WAIT_COMMAND_TOOL_NAME;
use super::super::shell_spec::WRITE_STDIN_TOOL_NAME;
use super::super::shell_spec::create_wait_command_tool;
use super::super::shell_spec::create_write_stdin_tool;
use super::check_declared_arguments;
use super::post_unified_exec_tool_use_payload;

/// The interrupt that `chars: "\u0003"` sends today.
const INTERRUPT: &str = "\u{3}";

#[derive(Debug, Deserialize)]
struct WriteStdinArgs {
    #[serde(default)]
    chars: String,
    #[serde(default)]
    yield_time_ms: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<usize>,
}

/// `wait_command` arguments under Skel's `skel_tools` setting. `session_id` is
/// read by the terminal resolver, like `write_stdin`'s. Optional fields accept
/// an explicit null, which some providers send for omitted arguments.
#[derive(Debug, Deserialize)]
struct WaitCommandArgs {
    #[serde(default)]
    wait: Option<u64>,
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    stop: Option<bool>,
}

impl WaitCommandArgs {
    fn into_write_stdin(self) -> Result<WriteStdinArgs, FunctionCallError> {
        let input = self.input.unwrap_or_default();
        let stop = self.stop.unwrap_or(false);
        let chars = match (stop, input.is_empty()) {
            (true, false) => {
                return Err(FunctionCallError::RespondToModel(format!(
                    "{WAIT_COMMAND_TOOL_NAME}: pass `input` or `stop`, not both"
                )));
            }
            (true, true) => INTERRUPT.to_string(),
            (false, _) => input,
        };
        Ok(WriteStdinArgs {
            chars,
            yield_time_ms: self.wait,
            max_output_tokens: None,
        })
    }
}

#[derive(Default)]
pub struct WriteStdinHandler {
    pub(crate) direct_tools: bool,
    /// Skel's `skel_tools` setting: expose this handler as `wait_command`.
    pub(crate) skel_tools: bool,
}

impl WriteStdinHandler {
    fn name(&self) -> &'static str {
        if self.skel_tools {
            WAIT_COMMAND_TOOL_NAME
        } else {
            WRITE_STDIN_TOOL_NAME
        }
    }

    /// How long a call waits that names no time. What a finished command left running may never end,
    /// so that is looked at for the shortest time that the manager allows.
    fn default_yield_time_ms(&self, chars: &str, command_runs: bool) -> u64 {
        match self.skel_tools && chars.is_empty() && command_runs {
            true => SKEL_YIELD_TIME_MS,
            false => super::default_write_stdin_yield_time_ms(),
        }
    }

    fn parse_args(&self, payload: &ToolPayload) -> Result<WriteStdinArgs, FunctionCallError> {
        let ToolPayload::Function { arguments } = payload else {
            return Err(FunctionCallError::RespondToModel(format!(
                "{} handler received unsupported payload",
                self.name()
            )));
        };
        if !self.skel_tools {
            return parse_arguments(arguments);
        }
        check_declared_arguments(&self.spec(), arguments)?;
        parse_arguments::<WaitCommandArgs>(arguments)?.into_write_stdin()
    }
}

impl ToolExecutor<ToolInvocation> for WriteStdinHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(self.name())
    }

    fn spec(&self) -> ToolSpec {
        if self.skel_tools {
            return create_wait_command_tool();
        }
        let mut spec = create_write_stdin_tool(ShellToolContext::Direct);
        if self.direct_tools
            && let ToolSpec::Function(tool) = &mut spec
        {
            tool.description = DIRECT_WRITE_STDIN_DESCRIPTION.to_string();
        }
        spec
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        true
    }

    fn check_arguments(&self, payload: &ToolPayload) -> Result<(), FunctionCallError> {
        self.parse_args(payload)?;
        let ToolPayload::Function { arguments } = payload else {
            return Ok(());
        };
        parse_arguments::<super::TerminalSessionArgs>(arguments).map(drop)
    }

    fn handle(&self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'_> {
        Box::pin(self.handle_call(invocation))
    }
}

impl WriteStdinHandler {
    async fn handle_call(
        &self,
        invocation: ToolInvocation,
    ) -> Result<Box<dyn crate::tools::context::ToolOutput>, FunctionCallError> {
        let ToolInvocation {
            session,
            turn,
            step_context,
            cancellation_token,
            call_id,
            payload,
            environments,
            ..
        } = invocation;

        let ToolEnvironments::Terminal(terminal) = environments else {
            return Err(FunctionCallError::Fatal(format!(
                "{} requires a terminal session",
                self.name()
            )));
        };
        let args = self.parse_args(&payload)?;
        let yield_time_ms = args
            .yield_time_ms
            .unwrap_or_else(|| self.default_yield_time_ms(&args.chars, terminal.command_runs()));
        let started = std::time::Instant::now();
        // As for exec_command: save cut output only for a local environment,
        // and name it only when the sandbox lets the model read it.
        let save_full_output = step_context
            .environments()
            .into_iter()
            .map(|(environment, _)| environment)
            .find(|environment| environment.selection.environment_id == terminal.environment_id)
            .filter(|environment| !environment.environment().is_remote())
            .map(|environment| {
                (
                    environment
                        .permission_profile()
                        .file_system_sandbox_policy(),
                    environment.selection.cwd.to_path_buf(),
                )
            });
        let context = UnifiedExecContext::new(
            session.clone(),
            step_context,
            cancellation_token,
            call_id.into(),
        );
        let result = session
            .services
            .unified_exec_manager
            .write_stdin(
                &context,
                WriteStdinRequest {
                    terminal: &terminal,
                    input: &args.chars,
                    yield_time_ms,
                    max_output_tokens: crate::unified_exec::output_token_limit(
                        &context.step_context.turn.config,
                        args.max_output_tokens,
                    ),
                    truncation_policy: context
                        .step_context
                        .settings
                        .model_info
                        .truncation_policy
                        .into(),
                    interaction_event: Some(WriteStdinInteractionEvent {
                        session: &session,
                        turn: &turn,
                    }),
                },
            )
            .await;
        let name = self.name();
        let message = match result {
            Ok(mut response) => {
                if let Some((policy, cwd)) = &save_full_output {
                    let codex_home = session.codex_home().await;
                    let dir = skel_output_dir(codex_home.as_path(), &session.thread_id);
                    let used_bytes = std::sync::Arc::clone(&session.skel_saved_output_bytes);
                    response
                        .save_full_output_for_skel(dir, &context.call_id, used_bytes, |path| {
                            skel_can_read_saved_output(policy, path, cwd)
                        })
                        .await;
                }
                return Ok(boxed_tool_output(response));
            }
            Err(UnifiedExecError::Cancelled) => {
                let secs = started.elapsed().as_secs_f32().max(0.1);
                return Ok(boxed_tool_output(AbortedToolOutput::user(secs)));
            }
            Err(UnifiedExecError::StdinApproval(ToolError::Rejected(reason))) => {
                format!("{name} rejected: {reason}")
            }
            Err(UnifiedExecError::StdinApproval(ToolError::Codex(err))) => {
                format!("{name} approval failed: {err}")
            }
            Err(err) => format!("{name} failed: {err}"),
        };
        Err(FunctionCallError::RespondToModel(message))
    }
}

impl CoreToolRuntime for WriteStdinHandler {
    fn code_mode_spec(&self) -> Option<ToolSpec> {
        if self.skel_tools {
            return Some(create_wait_command_tool());
        }
        Some(create_write_stdin_tool(ShellToolContext::CodeMode))
    }

    fn live_environment_resolver(&self) -> Option<LiveEnvironmentResolver> {
        if self.skel_tools {
            return Some(wait_command_session_for_input);
        }
        Some(super::terminal_session_for_input)
    }

    fn matches_kind(&self, payload: &ToolPayload) -> bool {
        matches!(payload, ToolPayload::Function { .. })
    }

    fn pre_tool_use_payload(&self, _invocation: &ToolInvocation) -> Option<PreToolUsePayload> {
        // `write_stdin` is transport for an existing exec session. Empty writes
        // are background polls, and non-empty writes continue a command that
        // already ran PreToolUse as Bash, so do not emit a second pre hook here.
        None
    }

    fn post_tool_use_payload(
        &self,
        invocation: &ToolInvocation,
        result: &dyn crate::tools::context::ToolOutput,
    ) -> Option<PostToolUsePayload> {
        // A `write_stdin` poll can observe final completion for the original
        // `exec_command`; emit that command's matching Bash PostToolUse.
        post_unified_exec_tool_use_payload(invocation, result)
    }
}

/// Checks `wait_command` arguments before the terminal lookup, which runs
/// ahead of the handler and would otherwise report a bare serde error.
fn wait_command_session_for_input(
    invocation: &ToolInvocation,
) -> BoxFuture<'_, Result<ToolEnvironments, FunctionCallError>> {
    if let ToolPayload::Function { arguments } = &invocation.payload
        && let Err(err) = check_declared_arguments(&create_wait_command_tool(), arguments)
    {
        return Box::pin(async move { Err(err) });
    }
    super::terminal_session_for_input(invocation)
}

#[cfg(test)]
#[path = "write_stdin_tests.rs"]
mod tests;
