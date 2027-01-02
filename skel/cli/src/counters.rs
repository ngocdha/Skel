//! Content-free counters for the final JSONL record of each turn.
//!
//! Everything here is gathered from events Core already sends. The counters
//! hold numbers, tool names, error codes and argument names that look like
//! identifiers. They never hold message text, paths, commands or file
//! contents. Patches that fail because of shell quoting are not counted on
//! their own: such a command never reaches patch verification and fails as an
//! ordinary command, so telling it apart needs a signal from Core.
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Component;
use std::path::Path;
use std::path::PathBuf;

use codex_core_api::EventMsg;
use codex_protocol::items::ContextCompactionKind;
use codex_protocol::items::TurnItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ResponseItem;
use codex_protocol::parse_command::ParsedCommand;
use codex_protocol::protocol::CodexErrorInfo;
use codex_protocol::protocol::ExecCommandSource;
use codex_protocol::protocol::FileChange;
use codex_protocol::protocol::PatchApplyStatus;
use codex_protocol::protocol::RawResponseCompletedEvent;
use codex_protocol::protocol::TokenUsage;
use codex_protocol::protocol::TruncationPolicy;
use codex_utils_audio::estimate_tool_audio_tokens_without_cache;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::truncate_function_output_payload;
use codex_utils_output_truncation::with_serialization_allowance;
use serde_json::Value;
use serde_json::json;

use crate::skills;

const TOOLS: [&str; 6] = [
    "exec_command",
    "write_stdin",
    "wait_command",
    "read",
    "apply_patch",
    "checkpoint",
];

/// Parameters each tool declares. A key outside these is a rejected argument.
fn declared(tool: &str) -> Option<&'static [&'static str]> {
    Some(match tool {
        "read" => &["path", "offset", "limit"],
        "exec_command" => &[
            "cmd",
            "workdir",
            "tty",
            "yield_time_ms",
            "max_output_tokens",
            "shell",
            "login",
            "environment_id",
            "sandbox_permissions",
            "justification",
            "prefix_rule",
            "additional_permissions",
        ],
        "write_stdin" => &["session_id", "chars", "yield_time_ms", "max_output_tokens"],
        "wait_command" => &["session_id", "wait", "input", "stop"],
        "checkpoint" => &["summary"],
        skills::TOOL => &["skill", "file", "offset"],
        _ => return None,
    })
}

/// Markers Core writes into an output it shortened.
const CUT_MARKERS: [&str; 4] = [
    "tokens truncated",
    "chars truncated",
    "bytes omitted",
    // The cap on the changed lines Skel adds to a patch result.
    "Output capped at",
];

#[derive(Default)]
struct Tokens {
    input: i64,
    cached_input: i64,
    output: i64,
    reasoning: i64,
    total: i64,
}

impl Tokens {
    fn add(&mut self, usage: &TokenUsage) {
        self.input += usage.input_tokens;
        self.cached_input += usage.cached_input_tokens;
        self.output += usage.output_tokens;
        self.reasoning += usage.reasoning_output_tokens;
        self.total += usage.total_tokens;
    }

    fn to_json(&self) -> Value {
        json!({
            "input": self.input,
            "cached_input": self.cached_input,
            "output": self.output,
            "reasoning": self.reasoning,
            "total": self.total,
        })
    }
}

#[derive(Default)]
struct FailedPatches {
    grammar: u64,
    context: u64,
    apply: u64,
    other: u64,
}

/// Which step of a fallback pass built the installed view. A pass that also
/// cut the newest results counts under `cut` as well.
#[derive(Default)]
struct FallbackSteps {
    summary: u64,
    masked: u64,
    cut: u64,
}

/// Per-turn counters. Feed every event of the turn to [`Counters::observe`].
#[derive(Default)]
pub struct Counters {
    cwd: PathBuf,
    /// Under `skel_tools`, `exec_command` no longer declares `shell`, `login` or
    /// `max_output_tokens`.
    skel_tools: bool,
    /// The limit Core applies when it records a tool output in history. The
    /// output in the event is the full one, before that cut.
    history_limit: Option<TruncationPolicy>,
    calls: BTreeMap<&'static str, u64>,
    /// Tool name by call ID, to classify outputs.
    names: HashMap<String, &'static str>,
    read_tool: u64,
    shell_reads: u64,
    /// Files patched and not read since.
    patched: HashSet<PathBuf>,
    reads_after_patch: u64,
    model_requests: u64,
    tokens: Tokens,
    first_request_seen: bool,
    first_request_input: Option<i64>,
    compacting: bool,
    /// Passes of the automatic fallback. A checkpoint the model asked for is
    /// counted on its own.
    compactions: u64,
    checkpoints_installed: u64,
    fallback: FallbackSteps,
    cut_outputs: u64,
    failed_patches: FailedPatches,
    /// Patches with a line that starts with a `read` or patch-result line
    /// number, which the model should have left out.
    patches_with_line_numbers: u64,
    rejected: u64,
    rejected_names: BTreeSet<String>,
    parse_errors: u64,
    error_code: Option<&'static str>,
    /// The HTTP status that came with `error_code`, when there was one.
    error_status: Option<u16>,
    empty_answer: bool,
    /// Requests sent again after the connection broke or the server failed.
    reconnects: u64,
}

/// `read_skill` is counted only where it was called: most sessions do not have it.
fn tool_name(name: &str) -> &'static str {
    TOOLS
        .into_iter()
        .chain([skills::TOOL])
        .find(|known| *known == name)
        .unwrap_or("other")
}

fn identifier(name: &str) -> bool {
    (1..=40).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Finds `lines N-M of K omitted`, the line-cut marker.
fn has_line_cut(text: &str) -> bool {
    fn number(s: &str) -> Option<&str> {
        let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
        (end > 0).then(|| &s[end..])
    }
    text.match_indices("lines ").any(|(at, word)| {
        let rest = &text[at + word.len()..];
        number(rest)
            .and_then(|s| s.strip_prefix('-'))
            .and_then(number)
            .and_then(|s| s.strip_prefix(" of "))
            .and_then(number)
            .is_some_and(|s| s.starts_with(" omitted"))
    })
}

/// Whether the tool shortened this output. Text that only quotes a marker, such
/// as a manual or a test, is as long as the size the result header reports.
fn is_cut(text: &str) -> bool {
    if !CUT_MARKERS.iter().any(|marker| text.contains(marker)) && !has_line_cut(text) {
        return false;
    }
    let whole = text
        .split_once("Original token count: ")
        .and_then(|(_, rest)| rest.split_once("\nOutput:\n"))
        .and_then(|(count, body)| Some((count.parse::<usize>().ok()?, body)));
    whole.is_none_or(|(count, body)| approx_token_count(body) < count)
}

/// Whether a result says that the call's arguments could not be used: Codex's
/// own message, or the one `skel_tools` gives. A call that only names unknown
/// arguments is already counted by those names.
fn is_argument_error(tool: Option<&str>, text: &str) -> bool {
    text.starts_with("failed to parse function arguments")
        || tool
            .and_then(|tool| text.strip_prefix(tool)?.strip_prefix(": "))
            .is_some_and(|problem| {
                [
                    "missing parameter",
                    "arguments are not valid JSON",
                    "arguments must be a JSON object",
                ]
                .iter()
                .any(|start| problem.starts_with(start))
            })
}

/// Removes `.` and `..` without touching the file system.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

impl Counters {
    /// `policy` is the model's tool output policy, which Core also uses for
    /// history. Without it only cuts made by the tool itself are counted.
    pub fn new(cwd: PathBuf, policy: Option<TruncationPolicy>, skel_tools: bool) -> Self {
        Self {
            cwd,
            skel_tools,
            // Core records the policy with this allowance as a token limit.
            history_limit: policy.map(|policy| {
                TruncationPolicy::Tokens(with_serialization_allowance(policy).token_budget())
            }),
            ..Self::default()
        }
    }

    /// What one answer of the model used, for the record of its request. Null if it did not say.
    pub fn usage(e: &RawResponseCompletedEvent) -> Value {
        let mut own = Tokens::default();
        let tokens = e.token_usage.as_ref().map(|usage| {
            own.add(usage);
            own.to_json()
        });
        json!({"tokens": tokens})
    }

    pub fn observe(&mut self, msg: &EventMsg) {
        match msg {
            EventMsg::RawResponseItem(e) => self.item(&e.item),
            EventMsg::RawResponseCompleted(e) => {
                self.model_requests += 1;
                if let Some(usage) = &e.token_usage {
                    self.tokens.add(usage);
                }
                // A compaction request carries its own prompt, not the turn's.
                // Later requests also hold tool outputs, so only the first
                // counts, and it stays null when it reports no usage.
                if !self.compacting && !self.first_request_seen {
                    self.first_request_seen = true;
                    self.first_request_input = e.token_usage.as_ref().map(|u| u.input_tokens);
                }
            }
            EventMsg::ItemStarted(e) if matches!(e.item, TurnItem::ContextCompaction(_)) => {
                self.compacting = true;
            }
            // Core also sends the legacy ContextCompacted for this item. Count one.
            EventMsg::ItemCompleted(e) => {
                let TurnItem::ContextCompaction(item) = &e.item else {
                    return;
                };
                self.compacting = false;
                match item.kind {
                    Some(ContextCompactionKind::Checkpoint) => {
                        self.checkpoints_installed += 1;
                        return;
                    }
                    Some(ContextCompactionKind::Summary) => self.fallback.summary += 1,
                    Some(ContextCompactionKind::Masked) => self.fallback.masked += 1,
                    None => {}
                }
                self.fallback.cut += u64::from(item.cut);
                self.compactions += 1;
            }
            EventMsg::ExecCommandBegin(e) => {
                if matches!(
                    e.source,
                    ExecCommandSource::UserShell | ExecCommandSource::UnifiedExecInteraction
                ) {
                    return;
                }
                let cwd = e.cwd.to_path_buf();
                for parsed in &e.parsed_cmd {
                    if let ParsedCommand::Read { path, .. } = parsed {
                        self.shell_reads += 1;
                        self.read(&cwd.join(path));
                    }
                }
            }
            EventMsg::PatchApplyEnd(e) => match e.status {
                PatchApplyStatus::Completed => {
                    for (path, change) in &e.changes {
                        let path = match change {
                            FileChange::Update {
                                move_path: Some(to),
                                ..
                            } => to,
                            FileChange::Delete { .. } => continue,
                            _ => path,
                        };
                        self.patched.insert(normalize(&self.cwd.join(path)));
                    }
                }
                PatchApplyStatus::Failed => {
                    let failed = &mut self.failed_patches;
                    match patch_failure(&e.stderr) {
                        Some(PatchFailure::Grammar) => failed.grammar += 1,
                        Some(PatchFailure::Context) => failed.context += 1,
                        Some(PatchFailure::Other) | None => failed.apply += 1,
                    }
                }
                PatchApplyStatus::Declined => {}
            },
            EventMsg::StreamError(_) => self.reconnects += 1,
            EventMsg::Error(e) => self.error(e.codex_error_info.as_ref()),
            EventMsg::TurnAborted(e) => {
                self.error_code.get_or_insert((&e.reason).into());
            }
            EventMsg::TurnComplete(e) => match &e.error {
                Some(error) => self.error(error.codex_error_info.as_ref()),
                None => {
                    self.empty_answer = e
                        .last_agent_message
                        .as_deref()
                        .is_none_or(|m| m.trim().is_empty());
                }
            },
            _ => {}
        }
    }

    /// Keep the first cause: the abort that follows a failed turn's interrupt
    /// must not replace the failure's code.
    fn error(&mut self, info: Option<&CodexErrorInfo>) {
        if let (None, Some(info)) = (self.error_code, info) {
            self.error_code = Some(info.into());
            self.error_status = match info {
                CodexErrorInfo::HttpConnectionFailed { http_status_code }
                | CodexErrorInfo::ResponseStreamConnectionFailed { http_status_code }
                | CodexErrorInfo::ResponseStreamDisconnected { http_status_code }
                | CodexErrorInfo::ResponseTooManyFailedAttempts { http_status_code } => {
                    *http_status_code
                }
                _ => None,
            };
        }
    }

    fn read(&mut self, path: &Path) {
        if self.patched.remove(&normalize(&self.cwd.join(path))) {
            self.reads_after_patch += 1;
        }
    }

    fn item(&mut self, item: &ResponseItem) {
        match item {
            ResponseItem::FunctionCall {
                name,
                arguments,
                call_id,
                ..
            } => {
                let name = self.call(call_id, name);
                if name == "read" {
                    self.read_tool += 1;
                }
                if let Some(params) = declared(name) {
                    self.arguments(name, params, arguments);
                }
            }
            ResponseItem::CustomToolCall {
                name,
                call_id,
                input,
                ..
            } => {
                if self.call(call_id, name) == "apply_patch" {
                    self.patch(input);
                }
            }
            ResponseItem::LocalShellCall { .. } => {
                *self.calls.entry("other").or_default() += 1;
            }
            ResponseItem::FunctionCallOutput {
                call_id,
                name,
                output,
                ..
            } => {
                let tool = call_id
                    .as_deref()
                    .and_then(|id| self.names.get(id).copied())
                    .or_else(|| name.as_deref().map(tool_name));
                self.output(tool, output);
            }
            ResponseItem::CustomToolCallOutput {
                call_id,
                name,
                output,
                ..
            } => {
                let tool = self
                    .names
                    .get(call_id)
                    .copied()
                    .or_else(|| name.as_deref().map(tool_name));
                self.output(tool, output);
            }
            _ => {}
        }
    }

    fn call(&mut self, call_id: &str, name: &str) -> &'static str {
        let name = tool_name(name);
        *self.calls.entry(name).or_default() += 1;
        self.names.insert(call_id.to_owned(), name);
        name
    }

    fn arguments(&mut self, name: &str, params: &[&str], arguments: &str) {
        let Ok(Value::Object(args)) = serde_json::from_str::<Value>(arguments) else {
            return;
        };
        if name == "read"
            && let Some(Value::String(path)) = args.get("path")
        {
            self.read(Path::new(path));
        }
        // A patch typed as a shell command or fed over wait_command's stdin.
        if let Some(Value::String(text)) = args.get("cmd").or_else(|| args.get("input"))
            && text.contains("*** Begin Patch")
        {
            self.patch(text);
        }
        let trimmed = self.skel_tools && name == "exec_command";
        for key in args.keys().filter(|key| {
            !params.contains(&key.as_str())
                || (trimmed && matches!(key.as_str(), "shell" | "login" | "max_output_tokens"))
        }) {
            self.rejected += 1;
            if identifier(key) {
                self.rejected_names.insert(key.clone());
            }
        }
    }

    fn patch(&mut self, text: &str) {
        if has_line_number_prefix(text) {
            self.patches_with_line_numbers += 1;
        }
    }

    fn output(&mut self, tool: Option<&'static str>, output: &FunctionCallOutputPayload) {
        let Some(text) = output.body.to_text() else {
            return;
        };
        if is_argument_error(tool, &text) {
            self.parse_errors += 1;
        }
        // These page by lines and write no marker. One in a page is the file's.
        let pages = matches!(tool, Some("read" | skills::TOOL));
        if (!pages && is_cut(&text)) || self.cut_in_history(output) {
            self.cut_outputs += 1;
        }
        // A patch reaches verification as its own tool or through the shell.
        if matches!(tool, Some("apply_patch" | "exec_command"))
            && let Some(failure) = verification_failure(&text)
        {
            let failed = &mut self.failed_patches;
            match failure {
                PatchFailure::Grammar => failed.grammar += 1,
                PatchFailure::Context => failed.context += 1,
                PatchFailure::Other => failed.other += 1,
            }
        }
    }

    /// Whether Core shortens this output when it records it for the model.
    fn cut_in_history(&self, output: &FunctionCallOutputPayload) -> bool {
        let Some(policy) = self.history_limit else {
            return false;
        };
        let mut cut = output.clone();
        truncate_function_output_payload(
            &mut cut,
            policy,
            estimate_tool_audio_tokens_without_cache,
        );
        cut.body != output.body
    }

    pub fn stop_reason(&self, kind: &str) -> String {
        let reason = kind.strip_prefix("turn.").unwrap_or(kind);
        match (reason, self.error_code) {
            ("denied", _) => reason.to_owned(),
            // A status is a number, so it carries no provider text.
            ("failed" | "cancelled", Some(code)) => match self.error_status {
                Some(status) => format!("{reason}:{code}:{status}"),
                None => format!("{reason}:{code}"),
            },
            ("failed" | "completed", _) if self.empty_answer => "empty_answer".to_owned(),
            _ => reason.to_owned(),
        }
    }

    /// The counters for the final record of kind `kind`, such as `turn.completed`.
    pub fn to_json(&self, kind: &str) -> Value {
        let mut calls: BTreeMap<&str, u64> = TOOLS.into_iter().map(|name| (name, 0)).collect();
        calls.insert("other", 0);
        calls.extend(self.calls.iter().map(|(name, count)| (*name, *count)));
        let f = &self.failed_patches;
        json!({
            "tool_calls": calls,
            "reads": {"read_tool": self.read_tool, "shell": self.shell_reads},
            "reads_after_patch": self.reads_after_patch,
            "model_requests": self.model_requests,
            "reconnects": self.reconnects,
            "tokens": self.tokens.to_json(),
            "prompt_tokens_upper_bound": self.first_request_input,
            "compactions": self.compactions,
            "fallback": {
                "summary": self.fallback.summary,
                "masked": self.fallback.masked,
                "cut": self.fallback.cut,
            },
            "checkpoints_installed": self.checkpoints_installed,
            "cut_outputs": self.cut_outputs,
            "failed_patches": {
                "grammar": f.grammar,
                "context": f.context,
                "apply": f.apply,
                "other": f.other,
            },
            "patches_with_line_numbers": self.patches_with_line_numbers,
            "rejected_arguments": {
                "count": self.rejected,
                "names": self.rejected_names,
                "parse_errors": self.parse_errors,
            },
            "stop_reason": self.stop_reason(kind),
        })
    }
}

/// Whether a patch line carries a line number the way `read` and patch
/// results show one: digits, then a tab, or `: ` as `read` wrote before
/// `skel_tools` used tabs. Only added, removed and context lines are checked.
/// File content that really starts this way, such as a TSV row, also counts.
fn has_line_number_prefix(patch: &str) -> bool {
    patch.lines().any(|line| {
        let Some(rest) = line.strip_prefix(['+', '-', ' ']) else {
            return false;
        };
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && (rest[digits..].starts_with('\t') || rest[digits..].starts_with(": "))
    })
}

enum PatchFailure {
    Grammar,
    Context,
    Other,
}

fn patch_failure(text: &str) -> Option<PatchFailure> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("invalid patch") || lower.contains("invalid hunk") {
        Some(PatchFailure::Grammar)
    } else if text.contains("Failed to find context")
        || text.contains("Failed to find expected lines")
    {
        Some(PatchFailure::Context)
    } else {
        None
    }
}

/// Classifies a patch refused before it was applied.
fn verification_failure(text: &str) -> Option<PatchFailure> {
    if text.starts_with("failed to parse apply_patch") {
        return Some(PatchFailure::Grammar);
    }
    // Core's message starts the output. Text a command printed is not a patch.
    if !text.starts_with("apply_patch verification failed") {
        return None;
    }
    Some(patch_failure(text).unwrap_or(PatchFailure::Other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(value: Value) -> EventMsg {
        serde_json::from_value(value).expect("event")
    }

    fn call(id: &str, name: &str, arguments: Value) -> EventMsg {
        event(json!({"type":"raw_response_item","item":{
            "type":"function_call","call_id":id,"name":name,
            "arguments":arguments.to_string(),
        }}))
    }

    fn output(id: &str, text: &str) -> EventMsg {
        event(json!({"type":"raw_response_item","item":{
            "type":"function_call_output","call_id":id,"output":text,
        }}))
    }

    fn response(input: i64, output: i64) -> EventMsg {
        event(
            json!({"type":"raw_response_completed","response_id":"r","token_usage":{
            "input_tokens":input,"cached_input_tokens":1,"output_tokens":output,
            "reasoning_output_tokens":0,"total_tokens":input + output,
        },"usage_metadata":null}),
        )
    }

    fn patched(path: &str, status: &str) -> EventMsg {
        event(json!({"type":"patch_apply_end","call_id":"p","stdout":"",
            "stderr":"","success":status == "completed","status":status,
            "changes":{path:{"type":"update","unified_diff":"","move_path":null}}}))
    }

    fn compaction(kind: &str) -> EventMsg {
        let mut value = json!({"type":kind,"thread_id":"00000000-0000-0000-0000-000000000000",
            "turn_id":"t","item":{"type":"ContextCompaction","id":"c"}});
        if kind == "item_started" {
            value["started_at_ms"] = json!(0);
        }
        event(value)
    }

    fn complete(answer: Option<&str>) -> EventMsg {
        event(json!({"type":"turn_complete","turn_id":"t","last_agent_message":answer}))
    }

    fn feed(events: &[EventMsg]) -> Counters {
        let mut counters = Counters::new(PathBuf::from("/w"), None, false);
        for msg in events {
            counters.observe(msg);
        }
        counters
    }

    #[test]
    fn a_repair_turn_counts_tools_requests_and_tokens() {
        let counters = feed(&[
            response(100, 5),
            call(
                "c1",
                "exec_command",
                json!({"cmd":"apply_patch","login":false}),
            ),
            output("c1", "Exit code: 0"),
            patched("/w/counter.py", "completed"),
            response(120, 5),
            call("c2", "read", json!({"path":"counter.py","limit":1})),
            output("c2", "{\"content\":\"\"}"),
            call("c3", "read", json!({"path":"./counter.py"})),
            response(140, 5),
            complete(Some("done")),
        ]);
        let value = counters.to_json("turn.completed");
        assert_eq!(
            value,
            json!({
                "tool_calls": {"apply_patch":0,"checkpoint":0,"exec_command":1,"other":0,
                    "read":2,"wait_command":0,"write_stdin":0},
                "reads": {"read_tool":2,"shell":0},
                "reads_after_patch": 1,
                "model_requests": 3,
                "reconnects": 0,
                "tokens": {"input":360,"cached_input":3,"output":15,"reasoning":0,"total":375},
                "prompt_tokens_upper_bound": 100,
                "compactions": 0,
                "fallback": {"summary":0,"masked":0,"cut":0},
                "checkpoints_installed": 0,
                "cut_outputs": 0,
                "failed_patches": {"grammar":0,"context":0,"apply":0,"other":0},
                "patches_with_line_numbers": 0,
                "rejected_arguments": {"count":0,"names":[],"parse_errors":0},
                "stop_reason": "completed",
            })
        );
    }

    #[test]
    fn a_skill_is_counted_only_where_one_was_read() {
        let counters = feed(&[
            call("c1", "read_skill", json!({"skill":"deploy","path":"a"})),
            // Text that a skill has says nothing of how the call went.
            output("c1", "12 bytes omitted\n[End of file]"),
            call("c2", "deploy", json!({})),
        ]);
        let value = counters.to_json("turn.completed");
        assert_eq!(value["tool_calls"]["read_skill"], 1);
        assert_eq!(value["tool_calls"]["other"], 1);
        assert_eq!(value["cut_outputs"], 0);
        assert_eq!(value["rejected_arguments"]["names"], json!(["path"]));
        // The test above has the whole record of a session that read none.
    }

    #[test]
    fn patches_that_carry_line_numbers_are_counted() {
        for (patch, leaked) in [
            (
                "*** Begin Patch\n*** Update File: a.py\n@@\n x = 1\n-y = 2\n+y = 3\n*** End Patch",
                false,
            ),
            (
                "*** Begin Patch\n*** Update File: a.py\n@@\n 12\tx = 1\n-13\ty = 2\n+13\ty = 3\n*** End Patch",
                true,
            ),
            (
                "*** Begin Patch\n*** Update File: a.py\n@@\n x = 1\n+14: y = 3\n*** End Patch",
                true,
            ),
            (
                "*** Begin Patch\n*** Add File: n.txt\n+2026 was a year\n+42\n*** End Patch",
                false,
            ),
        ] {
            assert_eq!(has_line_number_prefix(patch), leaked, "{patch}");
        }
        let counters = feed(&[
            event(
                json!({"type":"raw_response_item","item":{"type":"custom_tool_call",
                "call_id":"p1","name":"apply_patch",
                "input":"*** Begin Patch\n*** Update File: a.py\n@@\n+3\tz\n*** End Patch"}}),
            ),
            call(
                "c1",
                "exec_command",
                json!({"cmd":"apply_patch <<'P'\n*** Begin Patch\n*** Update File: a.py\n@@\n 7: q\n*** End Patch\nP"}),
            ),
            call("c2", "exec_command", json!({"cmd":"printf '+1\\tx'"})),
        ]);
        assert_eq!(counters.patches_with_line_numbers, 2);
    }

    #[test]
    fn shell_reads_resolve_against_the_command_directory() {
        let begin = |path: &str| {
            event(
                json!({"type":"exec_command_begin","call_id":"e","turn_id":"t",
                "command":["cat"],"cwd":"file:///w/src","source":"unified_exec_startup",
                "parsed_cmd":[{"type":"read","cmd":"cat","name":"x","path":path}]}),
            )
        };
        let counters = feed(&[
            patched("/w/src/a.py", "completed"),
            begin("../src/b.py"),
            begin("a.py"),
            begin("a.py"),
        ]);
        assert_eq!(counters.shell_reads, 3);
        assert_eq!(counters.reads_after_patch, 1);
    }

    #[test]
    fn failed_patches_are_counted_by_cause() {
        let counters = feed(&[
            event(
                json!({"type":"raw_response_item","item":{"type":"custom_tool_call",
                "call_id":"p1","name":"apply_patch","input":"x"}}),
            ),
            event(
                json!({"type":"raw_response_item","item":{"type":"custom_tool_call_output",
                "call_id":"p1","output":"apply_patch verification failed: invalid hunk at line 2, x"}}),
            ),
            call("c1", "exec_command", json!({"cmd":"apply_patch"})),
            output(
                "c1",
                "apply_patch verification failed: Failed to find expected lines in /w/a.py:\nx",
            ),
            call("c2", "exec_command", json!({"cmd":"x"})),
            output("c2", "apply_patch verification failed: something else"),
            // A command that prints the phrase, such as a grep over Core.
            call("c4", "exec_command", json!({"cmd":"grep"})),
            output(
                "c4",
                "Exit code: 0\nx.rs: \"apply_patch verification failed: {err}\" invalid patch",
            ),
            // Text a shell command printed is not a patch result of another tool.
            call("c3", "read", json!({"path":"log"})),
            output("c3", "apply_patch verification failed: invalid patch: y"),
            event(json!({"type":"patch_apply_end","call_id":"p","stdout":"",
                "stderr":"permission denied","success":false,"status":"failed"})),
        ]);
        let f = &counters.failed_patches;
        assert_eq!((f.grammar, f.context, f.apply, f.other), (1, 1, 1, 1));
        assert!(counters.patched.is_empty());
    }

    #[test]
    fn unknown_argument_names_are_kept_only_when_they_look_like_names() {
        let counters = feed(&[
            call("r", "read", json!({"file_path":"a","path":"b"})),
            call(
                "e",
                "exec_command",
                json!({"cmd":"ls","command":"ls","a b":1}),
            ),
            call(
                "w",
                "write_stdin",
                json!({"session_id":1,"chars":"","file_path":2}),
            ),
            call("o", "web_search", json!({"query":"q"})),
            output(
                "e",
                "failed to parse function arguments: missing field `cmd`",
            ),
        ]);
        assert_eq!(counters.rejected, 4);
        assert_eq!(
            counters.rejected_names.iter().collect::<Vec<_>>(),
            ["command", "file_path"]
        );
        assert_eq!(counters.parse_errors, 1);
        assert_eq!(counters.calls.get("other"), Some(&1));
    }

    #[test]
    fn skel_tools_rejects_shell_and_login_on_exec_command() {
        let events = [call(
            "e",
            "exec_command",
            json!({"cmd":"ls","login":false,"shell":"bash"}),
        )];
        assert_eq!(feed(&events).rejected, 0);
        let mut counters = Counters::new(PathBuf::from("/w"), None, true);
        for msg in &events {
            counters.observe(msg);
        }
        assert_eq!(counters.rejected, 2);
        assert_eq!(
            counters.rejected_names.iter().collect::<Vec<_>>(),
            ["login", "shell"]
        );
    }

    #[test]
    fn a_quoted_cut_marker_is_not_a_cut() {
        let marker = "[… lines 41-960 of 1000 omitted …]";
        let header = |tokens| {
            format!(
                "Process exited with code 0\nOriginal token count: {tokens}\nOutput:\n{marker}\n"
            )
        };
        let whole = approx_token_count(&format!("{marker}\n"));
        assert!(!is_cut(&header(whole)));
        assert!(is_cut(&header(whole + 1)));
        let counters = feed(&[
            call("r", "read", json!({"path":"README.md"})),
            output("r", &format!("1\t{marker}\n[End of file]")),
        ]);
        assert_eq!(counters.cut_outputs, 0);
    }

    #[test]
    fn argument_errors_count_the_same_with_either_tool_set() {
        let feed_errors = |errors: &[&str]| {
            let mut events = vec![call("c", "exec_command", json!({}))];
            events.extend(errors.iter().map(|text| output("c", text)));
            feed(&events).parse_errors
        };
        assert_eq!(
            feed_errors(&[
                "failed to parse function arguments: missing field `cmd`",
                "exec_command: missing parameter `cmd`; parameters: cmd (required)",
                "exec_command: arguments are not valid JSON (EOF); parameters: cmd (required)",
                "exec_command: arguments must be a JSON object; parameters: cmd (required)",
            ]),
            4
        );
        // Unknown names have their own count, and a command can print anything.
        assert_eq!(
            feed_errors(&[
                "exec_command: unknown parameter `login`; parameters: cmd (required)",
                "Output:\nexec_command: missing parameter `cmd`",
            ]),
            0
        );
    }

    #[test]
    fn reconnects_are_counted() {
        let retry = event(json!({"type":"stream_error","message":"Reconnecting... 1/2"}));
        assert_eq!(feed(&[retry.clone(), retry]).reconnects, 2);
    }

    #[test]
    fn cut_outputs_are_found_by_their_markers() {
        for (text, cut) in [
            ("a\n…120 tokens truncated…\nb", true),
            ("…5 chars truncated…", true),
            ("[300 bytes omitted]", true),
            ("[lines 41-80 of 200 omitted; full output in /tmp/x]", true),
            (
                "[Not shown: 9 more lines. Output capped at 3000 characters.]",
                true,
            ),
            ("lines 41- of 200 omitted", false),
            ("lines 1-2 of 3", false),
            ("all lines shown", false),
        ] {
            assert_eq!(is_cut(text), cut, "{text}");
        }
        let counters = feed(&[
            call("c", "exec_command", json!({"cmd":"x"})),
            output("c", "…9 tokens truncated…"),
        ]);
        assert_eq!(counters.cut_outputs, 1);
    }

    #[test]
    fn outputs_cut_only_in_history_are_counted() {
        let events = [
            call("r", "read", json!({"path":"a"})),
            output("r", &"line of text\n".repeat(2_000)),
            call("s", "read", json!({"path":"b"})),
            output("s", "short"),
        ];
        // Core turns a 10 000 byte policy into about 3 000 tokens for history.
        let mut counters = Counters::new(
            PathBuf::from("/w"),
            Some(TruncationPolicy::Bytes(10_000)),
            false,
        );
        for msg in &events {
            counters.observe(msg);
        }
        assert_eq!(counters.cut_outputs, 1);
        // Without the policy only the tool's own markers count.
        assert_eq!(feed(&events).cut_outputs, 0);
    }

    #[test]
    fn a_compaction_is_counted_once_and_its_request_is_not_the_prompt() {
        let counters = feed(&[
            compaction("item_started"),
            response(5000, 10),
            compaction("item_completed"),
            event(json!({"type":"context_compacted"})),
            response(300, 10),
        ]);
        assert_eq!(counters.compactions, 1);
        assert_eq!(counters.model_requests, 2);
        assert_eq!(counters.first_request_input, Some(300));
    }

    #[test]
    fn a_checkpoint_and_each_fallback_step_are_counted_apart() {
        let completed = |item: Value| {
            let mut item = item;
            item["type"] = json!("ContextCompaction");
            item["id"] = json!("c");
            event(json!({"type":"item_completed",
                "thread_id":"00000000-0000-0000-0000-000000000000","turn_id":"t","item":item}))
        };
        let counters = feed(&[
            call("c1", "checkpoint", json!({"summary": "s"})),
            output(
                "c1",
                "checkpoint accepted: ... context: 9,800 of 244,800 tokens (4%)",
            ),
            compaction("item_started"),
            completed(json!({"kind": "checkpoint"})),
            // A rejected call is a tool call and nothing else.
            call("c2", "checkpoint", json!({"summary": "", "extra": 1})),
            output("c2", "checkpoint rejected: the summary is empty."),
            completed(json!({"kind": "summary"})),
            completed(json!({"kind": "summary", "cut": true})),
            completed(json!({"kind": "masked", "cut": true})),
            // Core's other compaction paths name no step.
            completed(json!({})),
        ]);
        let value = counters.to_json("turn.completed");
        assert_eq!(value["tool_calls"]["checkpoint"], 2);
        assert_eq!(value["checkpoints_installed"], 1);
        assert_eq!(value["compactions"], 4);
        assert_eq!(value["fallback"], json!({"summary":2,"masked":1,"cut":2}));
        assert_eq!(value["rejected_arguments"]["names"], json!(["extra"]));
    }

    #[test]
    fn the_prompt_bound_comes_only_from_the_first_request() {
        let no_usage = event(json!({"type":"raw_response_completed","response_id":"r",
            "token_usage":null,"usage_metadata":null}));
        let counters = feed(&[no_usage, response(900, 10)]);
        assert_eq!(counters.model_requests, 2);
        assert_eq!(counters.first_request_input, None);
        assert_eq!(
            counters.to_json("turn.completed")["prompt_tokens_upper_bound"],
            Value::Null
        );
    }

    #[test]
    fn each_request_tells_what_it_used_or_that_nobody_said() {
        let usage = |msg: &EventMsg| match msg {
            EventMsg::RawResponseCompleted(e) => Counters::usage(e),
            _ => panic!("not a finished request"),
        };
        let first = response(900, 10);
        let told = usage(&first);
        assert_eq!(told["tokens"]["input"], 900);
        // With one request, both records say the same.
        assert_eq!(
            told["tokens"],
            feed(&[first]).to_json("turn.completed")["tokens"]
        );
        let silent = event(json!({"type":"raw_response_completed","response_id":"r",
            "token_usage":null,"usage_metadata":null}));
        assert_eq!(usage(&silent), json!({"tokens": null}));
    }

    #[test]
    fn stop_reasons_carry_codes_but_no_text() {
        let failed = feed(&[event(json!({"type":"error","message":"secret text",
            "codex_error_info":"context_window_exceeded"}))]);
        assert_eq!(
            failed.stop_reason("turn.failed"),
            "failed:context_window_exceeded"
        );
        assert!(!failed.to_json("turn.failed").to_string().contains("secret"));
        let aborted = feed(&[event(json!({"type":"turn_aborted","turn_id":"t",
            "reason":"interrupted"}))]);
        assert_eq!(
            aborted.stop_reason("turn.cancelled"),
            "cancelled:interrupted"
        );
        let interrupted = feed(&[
            event(json!({"type":"error","message":"m",
                "codex_error_info":"context_window_exceeded"})),
            event(json!({"type":"turn_aborted","turn_id":"t","reason":"interrupted"})),
        ]);
        assert_eq!(
            interrupted.stop_reason("turn.failed"),
            "failed:context_window_exceeded"
        );
        let empty = feed(&[complete(Some(" \n"))]);
        assert_eq!(empty.stop_reason("turn.failed"), "empty_answer");
        assert_eq!(empty.stop_reason("turn.denied"), "denied");
        // A refused payment and a dead server differ only in the status.
        let refused = feed(&[event(json!({"type":"error","message":"secret text 402",
            "codex_error_info":{"http_connection_failed":{"http_status_code":402}}}))]);
        assert_eq!(
            refused.stop_reason("turn.failed"),
            "failed:http_connection_failed:402"
        );
        assert!(
            !refused
                .to_json("turn.failed")
                .to_string()
                .contains("secret")
        );
        let unreachable = feed(&[event(json!({"type":"error","message":"m",
            "codex_error_info":{"http_connection_failed":{"http_status_code":null}}}))]);
        assert_eq!(
            unreachable.stop_reason("turn.failed"),
            "failed:http_connection_failed"
        );
        let cut = feed(&[
            event(json!({"type":"error","message":"m",
                "codex_error_info":{"response_stream_disconnected":{"http_status_code":503}}})),
            event(json!({"type":"error","message":"m",
                "codex_error_info":{"http_connection_failed":{"http_status_code":402}}})),
        ]);
        assert_eq!(
            cut.stop_reason("turn.failed"),
            "failed:response_stream_disconnected:503"
        );
        assert_eq!(feed(&[]).stop_reason("turn.cancelled"), "cancelled");
        assert_eq!(
            feed(&[complete(Some("ok"))]).stop_reason("turn.completed"),
            "completed"
        );
    }
}
