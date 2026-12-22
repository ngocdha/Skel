//! The `checkpoint` tool of Skel's `skel_checkpoint` setting. The handler
//! builds and checks the replacement view. The turn loop installs it once the
//! call's result is written. See [`crate::checkpoint`].

use std::collections::BTreeMap;

use codex_tools::JsonSchema;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolName;
use codex_tools::ToolSpec;
use serde::Deserialize;

use crate::checkpoint::CHECKPOINT_TOOL_NAME;
use crate::function_tool::FunctionCallError;
use crate::tools::context::FunctionToolOutput;
use crate::tools::context::ToolInvocation;
use crate::tools::context::ToolPayload;
use crate::tools::context::boxed_tool_output;
use crate::tools::handlers::parse_arguments;
use crate::tools::handlers::unified_exec::check_declared_arguments;
use crate::tools::registry::CoreToolRuntime;
use crate::tools::registry::ToolExecutor;

/// The outline names the user's rules and separates done from unresolved:
/// summaries drop process rules far more often than feature requirements, and
/// present open items as settled. The timing is here because a model with no
/// instruction compacts much too early. It names a point five below the
/// meter's cue, which starts at 85%: a model that goes by the description
/// calls a little before the cue, and one that does not is cued.
const DESCRIPTION: &str = "Replace the conversation before this call with your summary. Call it \
alone. Consider it only once the context reading passes about 80%. Skel compacts on its own at \
the limit, so the reading is never a reason to stop. The user's messages and project \
instructions stay. Include: the user's intent and rules; files touched, with key lines; errors \
and fixes, verbatim; what is done and what is unresolved; running commands; the next step.";

#[derive(Deserialize)]
struct CheckpointArgs {
    summary: String,
}

pub(crate) fn create_checkpoint_tool() -> ToolSpec {
    let properties = BTreeMap::from([(
        "summary".to_string(),
        JsonSchema::string(Some("What replaces the earlier conversation.".to_string())),
    )]);
    ToolSpec::Function(ResponsesApiTool {
        name: CHECKPOINT_TOOL_NAME.to_string(),
        description: DESCRIPTION.to_string(),
        strict: false,
        defer_loading: None,
        parameters: JsonSchema::object(
            properties,
            Some(vec!["summary".to_string()]),
            /*additional_properties*/ Some(false.into()),
        ),
        output_schema: None,
    })
}

pub struct CheckpointHandler;

fn arguments(payload: &ToolPayload) -> Result<CheckpointArgs, FunctionCallError> {
    let ToolPayload::Function { arguments } = payload else {
        return Err(FunctionCallError::RespondToModel(format!(
            "{CHECKPOINT_TOOL_NAME} handler received unsupported payload"
        )));
    };
    check_declared_arguments(&create_checkpoint_tool(), arguments)?;
    parse_arguments(arguments)
}

impl ToolExecutor<ToolInvocation> for CheckpointHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(CHECKPOINT_TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        create_checkpoint_tool()
    }

    fn check_arguments(&self, payload: &ToolPayload) -> Result<(), FunctionCallError> {
        arguments(payload).map(|_| ())
    }

    fn handle(&self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'_> {
        Box::pin(async move {
            let args = arguments(&invocation.payload)?;
            let text = crate::checkpoint::prepare(
                invocation.session.as_ref(),
                &invocation.step_context,
                invocation.call_id.as_str(),
                &invocation.payload,
                &args.summary,
            )
            .await;
            let accepted = !text.starts_with("checkpoint rejected");
            Ok(boxed_tool_output(FunctionToolOutput::from_text(
                text,
                Some(accepted),
            )))
        })
    }
}

impl CoreToolRuntime for CheckpointHandler {}
