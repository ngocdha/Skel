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
instructions stay. Include: the user's intent and rules; decisions and their reasons; files \
touched, with key lines; errors and fixes, verbatim; what was tried and failed; what is done and \
what is unresolved; running commands; the next step.";

/// Added to the description under `skel_from_step`. The model reads step
/// numbers off the context readings, so the sentence says where they are.
const FROM_STEP_DESCRIPTION: &str = " Each context reading ends with its step number. With \
from_step, only the steps from that number on are replaced, and everything before them stays \
as it is.";

#[derive(Deserialize)]
struct CheckpointArgs {
    summary: String,
    #[serde(default)]
    from_step: Option<u32>,
}

/// The declaration, with the `from_step` argument under `skel_from_step`.
/// Without it the declaration is the one Stage B was checked with.
pub(crate) fn create_checkpoint_tool(from_step: bool) -> ToolSpec {
    let mut properties = BTreeMap::from([(
        "summary".to_string(),
        JsonSchema::string(Some("What replaces the earlier conversation.".to_string())),
    )]);
    let mut description = DESCRIPTION.to_string();
    if from_step {
        properties.insert(
            "from_step".to_string(),
            JsonSchema::integer(Some(
                "Optional. The first step to replace. Earlier steps stay.".to_string(),
            )),
        );
        description.push_str(FROM_STEP_DESCRIPTION);
    }
    ToolSpec::Function(ResponsesApiTool {
        name: CHECKPOINT_TOOL_NAME.to_string(),
        description,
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

pub struct CheckpointHandler {
    /// Whether the call takes `from_step`, which is Skel's `skel_from_step`.
    pub from_step: bool,
}

impl CheckpointHandler {
    fn arguments(&self, payload: &ToolPayload) -> Result<CheckpointArgs, FunctionCallError> {
        let ToolPayload::Function { arguments } = payload else {
            return Err(FunctionCallError::RespondToModel(format!(
                "{CHECKPOINT_TOOL_NAME} handler received unsupported payload"
            )));
        };
        // Without the setting `from_step` is an unknown parameter.
        check_declared_arguments(&create_checkpoint_tool(self.from_step), arguments)?;
        parse_arguments(arguments)
    }
}

impl ToolExecutor<ToolInvocation> for CheckpointHandler {
    fn tool_name(&self) -> ToolName {
        ToolName::plain(CHECKPOINT_TOOL_NAME)
    }

    fn spec(&self) -> ToolSpec {
        create_checkpoint_tool(self.from_step)
    }

    fn check_arguments(&self, payload: &ToolPayload) -> Result<(), FunctionCallError> {
        self.arguments(payload).map(|_| ())
    }

    fn handle(&self, invocation: ToolInvocation) -> codex_tools::ToolExecutorFuture<'_> {
        Box::pin(async move {
            let args = self.arguments(&invocation.payload)?;
            let text = crate::checkpoint::prepare(
                invocation.session.as_ref(),
                &invocation.step_context,
                invocation.call_id.as_str(),
                &invocation.payload,
                &args.summary,
                args.from_step,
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
