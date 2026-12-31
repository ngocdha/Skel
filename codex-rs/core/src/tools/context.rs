use crate::original_image_detail::sanitize_original_image_detail;
use crate::session::session::Session;
use crate::session::step_context::StepContext;
use crate::session::turn_context::TurnContext;
use crate::session::turn_context::TurnEnvironment;
use crate::tools::executed_tool_calls::PendingResultBody;
use crate::turn_diff_tracker::TurnDiffTracker;
use crate::unified_exec::output::CapturedStream;
use crate::unified_exec::resolve_max_tokens;
use codex_code_mode::CodeModeToolResult;
use codex_extension_api::ToolCallOutcome;
use codex_protocol::ResponseItemId;
use codex_protocol::ThreadId;
use codex_protocol::mcp::CallToolResult;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::models::ResponseItem;
use codex_protocol::models::ToolResultMetadata;
use codex_protocol::models::function_call_output_content_items_to_text;
use codex_tool_call_id::ToolCallId;
use codex_tools::LoadableToolSpec;
use codex_tools::ToolName;
use codex_utils_audio::estimate_tool_audio_tokens;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::collapse_carriage_returns;
use codex_utils_output_truncation::truncate_function_output_payload;
use codex_utils_output_truncation::with_serialization_allowance;
use codex_utils_path_uri::PathUri;
use serde::Serialize;
use serde_json::Value as JsonValue;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

pub use codex_tools::ToolOutput;
pub use codex_tools::ToolPayload;

pub(crate) fn boxed_tool_output<T>(output: T) -> Box<dyn ToolOutput>
where
    T: ToolOutput + 'static,
{
    Box::new(output)
}

pub type SharedTurnDiffTracker = Arc<Mutex<TurnDiffTracker>>;

/// Host-observed state for one call, owned outside its abortable dispatch task.
/// Delivery does not finish the call: post-tool hooks can still be cancelled.
#[derive(Default)]
pub(crate) struct ToolCallState {
    pub(crate) terminal_outcome: OnceLock<ToolCallOutcome>,
    pub(crate) handler_started_at: OnceLock<Instant>,
    pub(crate) delivered_assistant_message: OnceLock<String>,
    pub(crate) invocation: crate::agent::host::InvocationReservation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolCallSource {
    Direct,
    DirectPlaintextMessage,
    CodeMode {
        /// Runtime cell that issued the nested tool request.
        cell_id: String,
        /// Code-mode's per-cell tool invocation id. This is useful for
        /// debugging the JS/runtime bridge, but it is not the Codex tool call id
        /// because the runtime id only needs to be unique within one cell.
        runtime_tool_call_id: String,
    },
}

/// Targets captured from the original call. Environments follow the order declared by the tool.
#[derive(Clone, Default)]
pub(crate) enum ToolEnvironments {
    #[default]
    All,
    Terminal(crate::unified_exec::TerminalSession),
    Arguments(Vec<(&'static str, Arc<TurnEnvironment>)>),
    Mcp {
        server: Option<String>,
        owner: Option<String>,
    },
}

impl ToolEnvironments {
    pub(crate) fn single_executor(env: &TurnEnvironment) -> Self {
        Self::Arguments(vec![("environment_id", Arc::new(env.clone()))])
    }

    pub(crate) fn single_id(&self) -> Option<&str> {
        match self {
            Self::Arguments(args) => {
                let mut ids = args
                    .iter()
                    .map(|(_, env)| env.selection.environment_id.as_str());
                let first = ids.next()?;
                ids.all(|id| id == first).then_some(first)
            }
            Self::Terminal(terminal) => Some(&terminal.environment_id),
            Self::Mcp { owner, .. } => owner.as_deref(),
            Self::All => None,
        }
    }

    pub(crate) fn hook_ids(&self) -> Vec<&str> {
        if let Some(id) = self.single_id() {
            return vec![id];
        }
        match self {
            Self::Arguments(args) => args
                .iter()
                .map(|(_, env)| env.selection.environment_id.as_str())
                .collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Clone)]
pub struct ToolInvocation {
    pub session: Arc<Session>,
    // TODO(sayan): Remove this compatibility field once handlers use `step_context.turn`.
    pub turn: Arc<TurnContext>,
    pub(crate) step_context: Arc<StepContext>,
    pub cancellation_token: CancellationToken,
    pub tracker: SharedTurnDiffTracker,
    pub call_id: ToolCallId,
    pub tool_name: ToolName,
    pub source: ToolCallSource,
    pub payload: ToolPayload,
    /// Original function-call evidence owned by this invocation, independent of live history.
    pub native_call: Option<Arc<ResponseItem>>,
    /// Captured before PreToolUse and retained across input rewrites.
    pub(crate) environments: ToolEnvironments,
}

impl codex_tools::ToolInput for ToolInvocation {
    type Call<'a> = Self;
}

/// Identity of the model call that started a tool invocation, retained across code-mode waits.
#[derive(Clone)]
pub(crate) struct ToolCallOrigin {
    /// Best-effort lookup: invocations without a matching history item still
    /// retain their known window ID.
    pub(crate) item_id: Option<ResponseItemId>,
    pub(crate) window_id: String,
}

impl ToolInvocation {
    /// Returns the item and window that requested this call or started its code-mode cell.
    pub(crate) async fn originating_call(&self) -> Option<ToolCallOrigin> {
        if let ToolCallSource::CodeMode { cell_id, .. } = &self.source {
            return self
                .session
                .services
                .code_mode_service
                .cell_originating_call(&codex_code_mode::CellId::new(cell_id.clone()));
        }

        let item_id = self
            .session
            .clone_history()
            .await
            .raw_items()
            .rev()
            .find_map(|item| match item {
                ResponseItem::FunctionCall { id, call_id, .. }
                | ResponseItem::CustomToolCall { id, call_id, .. }
                    if call_id == self.call_id.as_str() =>
                {
                    id.clone()
                }
                _ => None,
            });
        Some(ToolCallOrigin {
            item_id,
            window_id: self.session.current_window_id().await,
        })
    }
}

#[derive(Clone, Debug)]
pub struct McpToolOutput {
    pub result: CallToolResult,
    pub tool_input: JsonValue,
    // Keep the original metadata for hooks; this flag only controls analytics capture.
    pub(crate) result_metadata_capture_allowed: bool,
    pub(crate) result_capture: Option<Arc<PendingResultBody>>,
    pub wall_time: Duration,
    pub original_image_detail_supported: bool,
    pub truncation_policy: TruncationPolicy,
}

impl ToolOutput for McpToolOutput {
    fn output_budget_applied(&self) -> bool {
        true
    }

    fn log_output(&self) -> String {
        // Logging has its own budget; do not first apply the model-context budget.
        let output = self.result.log_output();
        let wall_time_seconds = self.wall_time.as_secs_f64();
        let header = format!("Wall time: {wall_time_seconds:.4} seconds\nOutput:");
        if output.is_empty() {
            header
        } else {
            format!("{header}\n{output}")
        }
    }

    fn success_for_logging(&self) -> bool {
        self.result.success()
    }

    fn fallback_token_limit_override(&self) -> Option<usize> {
        Some(with_serialization_allowance(self.truncation_policy).token_budget())
    }

    fn to_response_item(&self, call_id: &str, _payload: &ToolPayload) -> ResponseInputItem {
        ResponseInputItem::FunctionCallOutput {
            call_id: call_id.to_string(),
            output: self.response_payload(),
        }
    }

    fn code_mode_result(&self, payload: &ToolPayload) -> CodeModeToolResult {
        self.result.code_mode_result(payload)
    }

    fn mcp_result(&self) -> Option<&CallToolResult> {
        Some(&self.result)
    }

    fn tool_result_metadata(&self) -> ToolResultMetadata {
        if !self.result_metadata_capture_allowed {
            return ToolResultMetadata::default();
        }
        let result_id = self
            .result_capture
            .as_ref()
            .filter(|_| self.result.success())
            .and_then(|capture| capture.accept());
        self.result
            .without_auth_challenge()
            .meta
            .as_ref()
            .map(ToolResultMetadata::new)
            .unwrap_or_default()
            .with_result_id(result_id)
    }

    fn post_tool_use_input(&self, _payload: &ToolPayload) -> Option<JsonValue> {
        Some(self.tool_input.clone())
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        serde_json::to_value(&self.result).ok()
    }
}

impl McpToolOutput {
    fn response_payload(&self) -> FunctionCallOutputPayload {
        let mut payload = self.result.as_function_call_output_payload();
        if let Some(items) = payload.content_items_mut() {
            sanitize_original_image_detail(self.original_image_detail_supported, items);
        }

        let wall_time_seconds = self.wall_time.as_secs_f64();
        let header = format!("Wall time: {wall_time_seconds:.4} seconds\nOutput:");

        match &mut payload.body {
            FunctionCallOutputBody::Text(text) => {
                if text.is_empty() {
                    *text = header;
                } else {
                    *text = format!("{header}\n{text}");
                }
            }
            FunctionCallOutputBody::ContentItems(items) => {
                items.insert(0, FunctionCallOutputContentItem::InputText { text: header });
            }
        }

        // History receives this budget in tokens. Code Mode keeps the raw result.
        truncate_function_output_payload(
            &mut payload,
            with_serialization_allowance(self.truncation_policy),
            estimate_tool_audio_tokens,
        );
        payload
    }
}

#[derive(Clone)]
pub struct ToolSearchOutput {
    pub tools: Vec<LoadableToolSpec>,
}

impl ToolOutput for ToolSearchOutput {
    fn log_output(&self) -> String {
        let tools = self
            .tools
            .iter()
            .map(|tool| {
                serde_json::to_value(tool).unwrap_or_else(|err| {
                    JsonValue::String(format!("failed to serialize tool_search output: {err}"))
                })
            })
            .collect();
        JsonValue::Array(tools).to_string()
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, _payload: &ToolPayload) -> ResponseInputItem {
        ResponseInputItem::ToolSearchOutput {
            call_id: call_id.to_string(),
            status: "completed".to_string(),
            execution: "client".to_string(),
            tools: self
                .tools
                .iter()
                .map(|tool| {
                    serde_json::to_value(tool).unwrap_or_else(|err| {
                        JsonValue::String(format!("failed to serialize tool_search output: {err}"))
                    })
                })
                .collect(),
        }
    }
}

pub struct FunctionToolOutput {
    pub body: Vec<FunctionCallOutputContentItem>,
    pub success: Option<bool>,
    pub post_tool_use_response: Option<JsonValue>,
}

impl FunctionToolOutput {
    pub fn from_text(text: String, success: Option<bool>) -> Self {
        Self {
            body: vec![FunctionCallOutputContentItem::InputText { text }],
            success,
            post_tool_use_response: None,
        }
    }

    pub fn from_content(
        content: Vec<FunctionCallOutputContentItem>,
        success: Option<bool>,
    ) -> Self {
        Self {
            body: content,
            success,
            post_tool_use_response: None,
        }
    }
}

impl ToolOutput for FunctionToolOutput {
    fn log_output(&self) -> String {
        function_call_output_content_items_to_text(&self.body).unwrap_or_default()
    }

    fn success_for_logging(&self) -> bool {
        self.success.unwrap_or(true)
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        function_tool_response(call_id, payload, self.body.clone(), self.success)
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        self.post_tool_use_response.clone()
    }
}

pub struct ApplyPatchToolOutput {
    pub text: String,
}

impl ApplyPatchToolOutput {
    pub fn from_text(text: String) -> Self {
        Self { text }
    }
}

impl ToolOutput for ApplyPatchToolOutput {
    fn log_output(&self) -> String {
        self.text.clone()
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        function_tool_response(
            call_id,
            payload,
            vec![FunctionCallOutputContentItem::InputText {
                text: self.text.clone(),
            }],
            Some(true),
        )
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        Some(JsonValue::String(self.text.clone()))
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> CodeModeToolResult {
        CodeModeToolResult::from(JsonValue::Object(serde_json::Map::new()))
    }
}

pub struct AbortedToolOutput {
    pub message: String,
}

impl AbortedToolOutput {
    pub(crate) fn by_user(tool_name: &ToolName, secs: f32) -> Self {
        if tool_name.is_default_namespace() && tool_name.name == "exec_command" {
            return Self::exec_command(secs);
        }
        Self::user(secs)
    }

    pub(crate) fn user(secs: f32) -> Self {
        Self {
            message: format!("aborted by user after {secs:.1}s"),
        }
    }

    pub(crate) fn exec_command(secs: f32) -> Self {
        Self {
            message: format!("Wall time: {secs:.1} seconds\naborted by user"),
        }
    }
}

impl ToolOutput for AbortedToolOutput {
    fn was_aborted(&self) -> bool {
        true
    }

    fn log_output(&self) -> String {
        self.message.clone()
    }

    fn success_for_logging(&self) -> bool {
        false
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        match payload {
            ToolPayload::ToolSearch { .. } => ResponseInputItem::ToolSearchOutput {
                call_id: call_id.to_string(),
                status: "completed".to_string(),
                execution: "client".to_string(),
                tools: Vec::new(),
            },
            _ => function_tool_response(
                call_id,
                payload,
                vec![FunctionCallOutputContentItem::InputText {
                    text: self.message.clone(),
                }],
                /*success*/ None,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExecCommandToolOutput {
    pub event_call_id: String,
    pub chunk_id: String,
    pub wall_time: Duration,
    /// Output retained by collection, before model-facing truncation.
    pub(crate) raw_output: CapturedStream,
    pub truncation_policy: TruncationPolicy,
    pub max_output_tokens: Option<usize>,
    pub process_id: Option<i32>,
    pub exit_code: Option<i32>,
    pub original_token_count: Option<usize>,
    pub hook_command: Option<String>,
    /// Effective execution cwd retained for PostToolUse, independent of the collecting
    /// turn. Hook dispatch retains the host fallback for remote tools' local hooks.
    pub tool_cwd: Option<PathUri>,
    /// Skel's `skel_tools` setting: collapse progress lines, cut long output on
    /// line boundaries and name an empty successful result. Logs stay raw.
    pub skel_tools: bool,
    /// Whether `raw_output` holds everything the command printed (exec_command),
    /// rather than only what arrived since the last poll (write_stdin).
    pub complete_output: bool,
    /// Under `skel_tools`, the file holding this result's whole output when
    /// the model's copy is cut. The cut marker names it.
    pub full_output_path: Option<String>,
    /// What the exit code means, where it would mislead.
    pub exit_note: Option<&'static str>,
    /// The session ID under which the same command runs already.
    pub twin: Option<i32>,
    /// The hosts that Skel's proxy kept the command from since the last result.
    pub kept_from: Vec<String>,
}

/// Replaces the bare `Output:` line when a command exited 0 and printed nothing.
const SKEL_EMPTY_SUCCESS_OUTPUT: &str =
    "Output: (none, the command succeeded without printing anything)";

/// Replaces the bare `Output:` line when a poll finds the command exited 0
/// with nothing new; earlier calls may already have returned output.
const SKEL_NO_NEW_OUTPUT: &str = "Output: (no new output since the last call)";

impl ToolOutput for ExecCommandToolOutput {
    fn log_output(&self) -> String {
        // The telemetry budget must not inherit the model's output-token limit.
        let output = self
            .raw_output
            .render(/*policy*/ None, self.original_token_count);
        format!("{}\n{output}", self.response_header())
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, payload: &ToolPayload) -> ResponseInputItem {
        function_tool_response(
            call_id,
            payload,
            vec![FunctionCallOutputContentItem::InputText {
                text: self.response_text(),
            }],
            Some(true),
        )
    }

    fn post_tool_use_id(&self, call_id: &str) -> String {
        if self.event_call_id.is_empty() {
            call_id.to_string()
        } else {
            self.event_call_id.clone()
        }
    }

    fn post_tool_use_input(&self, _payload: &ToolPayload) -> Option<JsonValue> {
        self.hook_command
            .as_ref()
            .map(|command| serde_json::json!({ "command": command }))
    }

    fn post_tool_use_cwd(&self) -> Option<PathUri> {
        self.tool_cwd.clone()
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<JsonValue> {
        if self.process_id.is_some() || self.hook_command.is_none() {
            return None;
        }

        Some(JsonValue::String(
            self.truncated_output_with_policy(self.model_output_policy()),
        ))
    }

    fn code_mode_result(&self, _payload: &ToolPayload) -> CodeModeToolResult {
        #[derive(Serialize)]
        struct UnifiedExecCodeModeResult {
            #[serde(skip_serializing_if = "Option::is_none")]
            chunk_id: Option<String>,
            wall_time_seconds: f64,
            #[serde(skip_serializing_if = "Option::is_none")]
            exit_code: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            session_id: Option<i32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            original_token_count: Option<usize>,
            output: String,
        }

        let result = UnifiedExecCodeModeResult {
            chunk_id: (!self.chunk_id.is_empty()).then(|| self.chunk_id.clone()),
            wall_time_seconds: self.wall_time.as_secs_f64(),
            exit_code: self.exit_code,
            session_id: self.process_id,
            original_token_count: self.original_token_count,
            output: match self.max_output_tokens {
                Some(max_tokens) => self.truncated_output(max_tokens),
                None if self.skel_tools => {
                    collapse_carriage_returns(&self.raw_output.text).into_owned()
                }
                None => self.raw_output.text.clone(),
            },
        };

        let value = serde_json::to_value(result).unwrap_or_else(|err| {
            JsonValue::String(format!("failed to serialize exec result: {err}"))
        });
        CodeModeToolResult::from(value)
    }
}

const SKEL_OUTPUT_DIR_NAME: &str = "skel-output";

/// Under `skel_tools`, cut command output is saved here, one folder per
/// thread under `codex_home`. The Skel host removes the thread's folder when
/// the session ends.
pub fn skel_output_dir(codex_home: &std::path::Path, thread_id: &ThreadId) -> std::path::PathBuf {
    codex_home
        .join(SKEL_OUTPUT_DIR_NAME)
        .join(thread_id.to_string())
}

/// Advisory exclusive lock guarding one thread's saved output directory.
/// Dropping removes the lock file while still holding the lock so concurrent
/// sessions and stale-output sweeps never unlink or wipe a live directory.
pub struct SkelOutputLock {
    #[cfg(unix)]
    _inner: private_fs::ThreadOutputLock,
    #[cfg(not(unix))]
    path: std::path::PathBuf,
    #[cfg(not(unix))]
    _file: std::fs::File,
}

#[cfg(not(unix))]
impl Drop for SkelOutputLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Acquires an exclusive, non-blocking lock for `thread_id`'s saved output
/// directory under `codex_home`. Returns `None` if another live session holds
/// the lock or if the saved-output directory is not a private directory owned
/// by the current user.
pub fn acquire_skel_output_lock(
    codex_home: &std::path::Path,
    thread_id: &ThreadId,
) -> Option<SkelOutputLock> {
    let thread_name = thread_id.to_string();
    #[cfg(unix)]
    {
        private_fs::acquire_thread_lock(codex_home, SKEL_OUTPUT_DIR_NAME, &thread_name)
            .map(|_inner| SkelOutputLock { _inner })
    }
    #[cfg(not(unix))]
    {
        let base = codex_home.join(SKEL_OUTPUT_DIR_NAME);
        std::fs::create_dir_all(&base).ok()?;
        let path = base.join(format!("{thread_name}.lock"));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .ok()?;
        file.try_lock().ok()?;
        Some(SkelOutputLock { path, _file: file })
    }
}

/// Removes the thread's saved cut output folder under `codex_home` without
/// following symlinks or deleting anything not owned exclusively by this user.
pub fn remove_skel_output_dir(
    codex_home: &std::path::Path,
    thread_id: &ThreadId,
) -> std::io::Result<()> {
    let thread_name = thread_id.to_string();
    #[cfg(unix)]
    {
        private_fs::remove_thread_dir(codex_home, SKEL_OUTPUT_DIR_NAME, &thread_name)
    }
    #[cfg(not(unix))]
    {
        let dir = skel_output_dir(codex_home, thread_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

/// Whether `policy` lets local tools (`read` and `exec_command`) read `path`,
/// checking both exact path entries and glob read-denials (failing closed on
/// malformed deny globs).
pub(crate) fn skel_can_read_saved_output(
    policy: &codex_protocol::permissions::FileSystemSandboxPolicy,
    path: &std::path::Path,
    cwd: &std::path::Path,
) -> bool {
    policy
        .local_read_path_matcher(cwd)
        .is_ok_and(|can_read| can_read(path))
}

/// Most bytes one thread's saved output may hold. Collection already caps
/// each file near 1 MiB; past this, outputs are cut as before with no file.
const SKEL_SAVED_OUTPUT_QUOTA: u64 = 64 * 1024 * 1024;
const SKEL_CALL_ID_PREFIX_MAX: usize = 64;

fn saved_output_filename(call_id: &str) -> String {
    let prefix: String = call_id
        .chars()
        .take(SKEL_CALL_ID_PREFIX_MAX)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if prefix.is_empty() { "call" } else { &prefix };
    let suffix = rand::random::<u64>();
    format!("{stem}-{suffix:016x}.txt")
}

impl ExecCommandToolOutput {
    /// Under `skel_tools`, when the model's copy of the output will be cut,
    /// saves the whole collapsed text under `dir` as a unique owner-only file
    /// so the cut marker can name it. Checks `readable` before reserving quota
    /// or creating any directory or file, and runs disk I/O off the async
    /// worker thread.
    pub(crate) async fn save_full_output_for_skel(
        &mut self,
        dir: std::path::PathBuf,
        call_id: &str,
        used_bytes: Arc<AtomicU64>,
        readable: impl FnOnce(&std::path::Path) -> bool,
    ) {
        // Collection already dropped part of the output, so a file would not
        // be the full output. The cut marker reports the omitted bytes instead.
        if !self.skel_tools || self.full_output_path.is_some() || self.raw_output.omitted_bytes > 0
        {
            return;
        }
        let text = collapse_carriage_returns(&self.raw_output.text);
        // The smaller of the two budgets `response_text` cuts to.
        let serialized = with_serialization_allowance(self.truncation_policy)
            .byte_budget()
            .saturating_sub(self.response_header().len().saturating_add(1));
        if text.len() <= self.model_output_policy().byte_budget().min(serialized) {
            return;
        }
        let path = dir.join(saved_output_filename(call_id));
        if !readable(&path) {
            return;
        }
        let len = text.len() as u64;
        if used_bytes
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                let next = used.checked_add(len)?;
                (next <= SKEL_SAVED_OUTPUT_QUOTA).then_some(next)
            })
            .is_err()
        {
            return;
        }
        let bytes = text.into_owned().into_bytes();
        let write_dir = dir;
        let write_path = path.clone();
        let written =
            tokio::task::spawn_blocking(move || write_private(&write_dir, &write_path, &bytes))
                .await;
        match written {
            Ok(Ok(())) => {
                self.full_output_path = Some(path.display().to_string());
            }
            _ => {
                used_bytes.fetch_sub(len, Ordering::Relaxed);
            }
        }
    }

    fn model_output_policy(&self) -> TruncationPolicy {
        let requested_policy = TruncationPolicy::Tokens(resolve_max_tokens(self.max_output_tokens));
        if requested_policy.byte_budget() < self.truncation_policy.byte_budget() {
            requested_policy
        } else {
            self.truncation_policy
        }
    }

    pub(crate) fn truncated_output(&self, max_tokens: usize) -> String {
        self.truncated_output_with_policy(TruncationPolicy::Tokens(max_tokens))
    }

    fn truncated_output_with_policy(&self, policy: TruncationPolicy) -> String {
        if self.skel_tools {
            return self
                .raw_output
                .render_for_skel(policy, self.full_output_path.as_deref());
        }
        self.raw_output
            .render(Some(policy), self.original_token_count)
    }

    fn response_header(&self) -> String {
        let mut sections = Vec::new();

        if !self.chunk_id.is_empty() {
            sections.push(format!("Chunk ID: {}", self.chunk_id));
        }

        let wall_time_seconds = self.wall_time.as_secs_f64();
        sections.push(format!("Wall time: {wall_time_seconds:.4} seconds"));

        if let Some(exit_code) = self.exit_code {
            let note = self.exit_note.map(|note| format!(" ({note})"));
            let note = note.unwrap_or_default();
            sections.push(format!("Process exited with code {exit_code}{note}"));
        }

        if let Some(process_id) = &self.process_id {
            // Skel's `skel_tools` setting keeps what an exited command left
            // running in the background under the same session ID.
            if self.skel_tools && self.exit_code.is_some() {
                sections.push(format!(
                    "Background processes still running with session ID {process_id}"
                ));
            } else {
                let twin = self.twin.map(|twin| {
                    format!(
                        ". The same command runs already with session ID {twin}: stop one of them, \
                         unless you need both"
                    )
                });
                let twin = twin.unwrap_or_default();
                sections.push(format!("Process running with session ID {process_id}{twin}"));
            }
        }

        if !self.kept_from.is_empty() {
            sections.push(format!(
                "The sandbox did not let it reach {}: the user's settings do not allow that site",
                self.kept_from.join(", ")
            ));
        }

        if let Some(original_token_count) = self.original_token_count {
            sections.push(format!("Original token count: {original_token_count}"));
        }

        sections.push("Output:".to_string());
        sections.join("\n")
    }

    fn response_text(&self) -> String {
        let header = self.response_header();
        let output_budget = with_serialization_allowance(self.truncation_policy)
            .byte_budget()
            .saturating_sub(header.len().saturating_add(/*rhs*/ 1));
        let mut policy = self.model_output_policy();
        let mut output = self.truncated_output_with_policy(policy);

        // History applies this same serialization budget to the complete response.
        // Reserve room for metadata, warning headers, and the truncation marker so
        // it does not truncate an already-truncated output a second time.
        while output.len() > output_budget && policy.byte_budget() > 0 {
            let excess_bytes = output.len() - output_budget;
            policy = match policy {
                TruncationPolicy::Bytes(bytes) => {
                    TruncationPolicy::Bytes(bytes.saturating_sub(excess_bytes))
                }
                TruncationPolicy::Tokens(tokens) => TruncationPolicy::Tokens(
                    tokens.saturating_sub(TruncationPolicy::Bytes(excess_bytes).token_budget()),
                ),
            };
            output = self.truncated_output_with_policy(policy);
        }

        if self.skel_tools && self.exit_code == Some(0) && output.trim().is_empty() {
            let header = header.strip_suffix("Output:").unwrap_or(header.as_str());
            let output_line = if self.complete_output {
                SKEL_EMPTY_SUCCESS_OUTPUT
            } else {
                SKEL_NO_NEW_OUTPUT
            };
            return format!("{header}{output_line}");
        }

        format!("{header}\n{output}")
    }
}

/// Creates `dir` (and its `skel-output` parent) owned by the current user
/// with mode `0700` without following symlinks, and exclusively creates `path`
/// with mode `0600`.
fn write_private(
    dir: &std::path::Path,
    path: &std::path::Path,
    bytes: &[u8],
) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        private_fs::write_private(dir, path, bytes)
    }
    #[cfg(not(unix))]
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        builder.create(dir)?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        if let Err(err) = std::io::Write::write_all(&mut file, bytes) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(unix)]
mod private_fs {
    use std::ffi::CStr;
    use std::ffi::CString;
    use std::ffi::OsStr;
    use std::io;
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::fd::FromRawFd;
    use std::os::fd::OwnedFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::Path;

    const MAX_REMOVE_DEPTH: usize = 32;

    fn c_name(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL byte"))
    }

    fn verify_private_dir(fd: &OwnedFd) -> io::Result<()> {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let rc = unsafe { libc::fstat(fd.as_raw_fd(), stat.as_mut_ptr()) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let stat = unsafe { stat.assume_init() };
        if (stat.st_mode & libc::S_IFMT) != libc::S_IFDIR {
            return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
        }
        let euid = unsafe { libc::geteuid() };
        if stat.st_uid != euid || (stat.st_mode & 0o077) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "saved output directory must be owned by current user with mode 0700",
            ));
        }
        Ok(())
    }

    fn open_root_dir(path: &Path) -> io::Result<OwnedFd> {
        let c_path = c_name(path.as_os_str())?;
        let fd = unsafe {
            libc::open(
                c_path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn open_private_child_dir(parent: &OwnedFd, name: &OsStr, create: bool) -> io::Result<OwnedFd> {
        let c_child = c_name(name)?;
        if create {
            let rc = unsafe { libc::mkdirat(parent.as_raw_fd(), c_child.as_ptr(), 0o700) };
            if rc != 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() != Some(libc::EEXIST) {
                    return Err(err);
                }
            }
        }
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                c_child.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        verify_private_dir(&owned)?;
        Ok(owned)
    }

    pub(super) fn write_private(dir: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
        let base = dir
            .parent()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing parent dir"))?;
        let grandparent = base.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing grandparent dir")
        })?;
        let base_name = base
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing base dir name"))?;
        let thread_name = dir.file_name().ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "missing thread dir name")
        })?;
        let file_name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing file name"))?;

        let root_fd = match open_root_dir(grandparent) {
            Ok(fd) => fd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(grandparent)?;
                open_root_dir(grandparent)?
            }
            Err(err) => return Err(err),
        };
        let base_fd = open_private_child_dir(&root_fd, base_name, /*create*/ true)?;
        let thread_fd = open_private_child_dir(&base_fd, thread_name, /*create*/ true)?;

        let c_file = c_name(file_name)?;
        let raw_fd = unsafe {
            libc::openat(
                thread_fd.as_raw_fd(),
                c_file.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw_fd) });
        if let Err(err) = file.write_all(bytes) {
            drop(file);
            unsafe {
                libc::unlinkat(thread_fd.as_raw_fd(), c_file.as_ptr(), 0);
            }
            return Err(err);
        }
        Ok(())
    }

    fn read_dir_entries(dir: &OwnedFd) -> io::Result<Vec<CString>> {
        let dup_fd = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { libc::fdopendir(dup_fd) };
        if stream.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(dup_fd);
            }
            return Err(err);
        }
        struct DirGuard(*mut libc::DIR);
        impl Drop for DirGuard {
            fn drop(&mut self) {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }
        let _guard = DirGuard(stream);
        let mut entries = Vec::new();
        loop {
            unsafe {
                set_errno(0);
            }
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().unwrap_or(0) != 0 {
                    return Err(err);
                }
                break;
            }
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            entries.push(name.to_owned());
        }
        Ok(entries)
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    unsafe fn set_errno(value: libc::c_int) {
        unsafe {
            *libc::__error() = value;
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe fn set_errno(value: libc::c_int) {
        unsafe {
            *libc::__errno_location() = value;
        }
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    unsafe fn set_errno(_value: libc::c_int) {}

    fn remove_dir_contents(dir: &OwnedFd, depth: usize) -> io::Result<()> {
        if depth > MAX_REMOVE_DEPTH {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "saved output directory nested too deeply",
            ));
        }
        for name in read_dir_entries(dir)? {
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            let rc = unsafe {
                libc::fstatat(
                    dir.as_raw_fd(),
                    name.as_ptr(),
                    stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc != 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::NotFound {
                    continue;
                }
                return Err(err);
            }
            let stat = unsafe { stat.assume_init() };
            if (stat.st_mode & libc::S_IFMT) == libc::S_IFDIR {
                let sub_fd = unsafe {
                    libc::openat(
                        dir.as_raw_fd(),
                        name.as_ptr(),
                        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    )
                };
                if sub_fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                let sub = unsafe { OwnedFd::from_raw_fd(sub_fd) };
                remove_dir_contents(&sub, depth + 1)?;
                let rc =
                    unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
                if rc != 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::NotFound {
                        return Err(err);
                    }
                }
            } else {
                let rc = unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) };
                if rc != 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() != io::ErrorKind::NotFound {
                        return Err(err);
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) struct ThreadOutputLock {
        base_fd: OwnedFd,
        lock_name: CString,
        // Still held while `Drop::drop` unlinks `lock_name`; closed after it.
        _file: std::fs::File,
    }

    impl Drop for ThreadOutputLock {
        fn drop(&mut self) {
            unsafe {
                libc::unlinkat(self.base_fd.as_raw_fd(), self.lock_name.as_ptr(), 0);
            }
        }
    }

    const MAX_LOCK_RETRIES: usize = 16;

    /// Opens and exclusively locks `<base_name>/<thread_name>.lock` without
    /// following symlinks, verifying with `fstatat` that the locked inode is
    /// still the entry at that path (defending against the `flock`+`unlink` race).
    pub(super) fn acquire_thread_lock(
        codex_home: &Path,
        base_name: &str,
        thread_name: &str,
    ) -> Option<ThreadOutputLock> {
        let root_fd = open_root_dir(codex_home).ok()?;
        let base_fd =
            open_private_child_dir(&root_fd, OsStr::new(base_name), /*create*/ true).ok()?;
        let lock_name = c_name(OsStr::new(&format!("{thread_name}.lock"))).ok()?;
        let euid = unsafe { libc::geteuid() };
        for _ in 0..MAX_LOCK_RETRIES {
            let raw_fd = unsafe {
                libc::openat(
                    base_fd.as_raw_fd(),
                    lock_name.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if raw_fd < 0 {
                return None;
            }
            let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(raw_fd) });
            let mut fd_stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            if unsafe { libc::fstat(file.as_raw_fd(), fd_stat.as_mut_ptr()) } != 0 {
                return None;
            }
            let fd_stat = unsafe { fd_stat.assume_init() };
            if (fd_stat.st_mode & libc::S_IFMT) != libc::S_IFREG || fd_stat.st_uid != euid {
                return None;
            }
            if file.try_lock().is_err() {
                return None;
            }
            let mut path_stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            let rc = unsafe {
                libc::fstatat(
                    base_fd.as_raw_fd(),
                    lock_name.as_ptr(),
                    path_stat.as_mut_ptr(),
                    libc::AT_SYMLINK_NOFOLLOW,
                )
            };
            if rc != 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::NotFound {
                    continue;
                }
                return None;
            }
            let path_stat = unsafe { path_stat.assume_init() };
            if path_stat.st_dev != fd_stat.st_dev || path_stat.st_ino != fd_stat.st_ino {
                continue;
            }
            return Some(ThreadOutputLock {
                base_fd,
                lock_name,
                _file: file,
            });
        }
        None
    }

    pub(super) fn remove_thread_dir(
        codex_home: &Path,
        base_name: &str,
        thread_name: &str,
    ) -> io::Result<()> {
        let root_fd = match open_root_dir(codex_home) {
            Ok(fd) => fd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(err),
        };
        let base_fd =
            match open_private_child_dir(&root_fd, OsStr::new(base_name), /*create*/ false) {
                Ok(fd) => fd,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err),
            };
        let thread_fd =
            match open_private_child_dir(&base_fd, OsStr::new(thread_name), /*create*/ false) {
                Ok(fd) => fd,
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(err) => return Err(err),
            };
        remove_dir_contents(&thread_fd, /*depth*/ 0)?;
        drop(thread_fd);
        let c_thread = c_name(OsStr::new(thread_name))?;
        let rc =
            unsafe { libc::unlinkat(base_fd.as_raw_fd(), c_thread.as_ptr(), libc::AT_REMOVEDIR) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::NotFound {
                return Err(err);
            }
        }
        Ok(())
    }
}

fn function_tool_response(
    call_id: &str,
    payload: &ToolPayload,
    body: Vec<FunctionCallOutputContentItem>,
    success: Option<bool>,
) -> ResponseInputItem {
    let body = match body.as_slice() {
        [FunctionCallOutputContentItem::InputText { text }] => {
            FunctionCallOutputBody::Text(text.clone())
        }
        _ => FunctionCallOutputBody::ContentItems(body),
    };

    if matches!(payload, ToolPayload::Custom { .. }) {
        return ResponseInputItem::CustomToolCallOutput {
            call_id: call_id.to_string(),
            name: None,
            output: FunctionCallOutputPayload { body, success },
        };
    }

    ResponseInputItem::FunctionCallOutput {
        call_id: call_id.to_string(),
        output: FunctionCallOutputPayload { body, success },
    }
}

#[cfg(test)]
#[path = "context_tests.rs"]
mod tests;
