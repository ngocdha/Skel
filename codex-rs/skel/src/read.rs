//! Skel's read-only file viewer. File access stays with the turn's executor.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::sync::Arc;

use codex_extension_api::ExtensionData;
use codex_extension_api::ToolContributor;
use codex_model_provider_info::WireApi;
use codex_protocol::models::DEFAULT_IMAGE_DETAIL;
use codex_protocol::models::FunctionCallOutputBody;
use codex_protocol::models::FunctionCallOutputContentItem;
use codex_protocol::models::FunctionCallOutputPayload;
use codex_protocol::models::ImageReference;
use codex_protocol::models::ResponseInputItem;
use codex_protocol::openai_models::CatalogModel;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelOrigin;
use codex_protocol::protocol::TruncationPolicy;
use codex_tools::FunctionCallError;
use codex_tools::FunctionCallError::RespondToModel;
use codex_tools::JsonSchema;
use codex_tools::JsonToolOutput;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolCall;
use codex_tools::ToolExecutor;
use codex_tools::ToolName;
use codex_tools::ToolOutput;
use codex_tools::ToolPayload;
use codex_tools::ToolSpec;
use codex_utils_image::MAX_SANITIZED_IMAGE_BYTES;
use codex_utils_image::data_url_from_bytes;
use codex_utils_path_uri::PathUri;
use futures::AsyncBufReadExt;
use futures::AsyncRead;
use futures::AsyncReadExt;
use futures::TryStreamExt;
use futures::io::BufReader;
use futures::io::Cursor;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

const MAX_LINES: usize = 200;
const MAX_RESPONSE: usize = 16 * 1024;
// Everything in a page except its content, with the longest possible offset.
const ENVELOPE: usize = r#"{"content":"","next_offset":18446744073709551615}"#.len();
pub(crate) const MAX_SCAN: usize = 8 * 1024 * 1024;
// The bytes a shell result stops at by default (unified_exec
// DEFAULT_MAX_OUTPUT_TOKENS, which Core keeps crate-private).
const SHELL_OUTPUT: usize = 40_000;
// The longest continuation note a text page can end with.
const NOTE: usize = "[More lines: continue with offset=18446744073709551615]".len();
// Enough leading bytes to recognize PNG, JPEG, GIF and WebP files.
const SNIFF: usize = 12;
const PARAMETERS: &str = "read takes path (required), offset and limit";

/// Skel's config, model and wire are fixed for a session: the profile is loaded
/// once, and resume requires the original provider and model. `/effort` is the
/// one override of a later turn, and nothing here depends on it. So `main`
/// builds the tool from them once. Tool calls do not carry
/// the turn's Config, and `spec` has to be decided at registration anyway.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ReadTool {
    /// The `skel_tools` setting: plain-text pages of the model's whole tool
    /// output limit, a continuation note, no line cap, stricter argument
    /// errors and images.
    pub(crate) skel_tools: bool,
    /// The bytes of a `skel_tools` page, for the description: the limit of the
    /// model the session started with. Each call is sized by its own turn's
    /// limit, which is the same one while the model is fixed.
    pub(crate) page: usize,
    /// The model and the wire accept image input; see [`accepts_images`].
    /// Used only with `skel_tools`.
    pub(crate) images: bool,
    /// The session's sandbox has nowhere to write, so a read may run beside other calls. Elsewhere
    /// it waits for the commands before it, whose changes it should see.
    pub(crate) beside_others: bool,
}

/// Whether read may return images to this model. Chat requests cannot carry
/// images in tool output, so only Responses routes qualify. Fallback metadata
/// for an unknown model lists image input by default, so the model must have a
/// catalog entry: bundled, from the provider, or from explicit config (Skel's
/// ChatGPT route builds its entry for GPT models, which accept images). A server
/// of the user's own, on this device or their network, may run a build without
/// vision, so there only a catalog the user selected counts.
pub(crate) fn accepts_images(model: &CatalogModel, wire: WireApi, device: bool) -> bool {
    wire == WireApi::Responses
        && match model.origin {
            ModelOrigin::Synthetic => false,
            ModelOrigin::Bundled => !device,
            ModelOrigin::Provider | ModelOrigin::ExplicitConfig => true,
        }
        && model.input_modalities.contains(&InputModality::Image)
}

impl ToolContributor for ReadTool {
    fn tools(&self, _: &ExtensionData, _: &ExtensionData) -> Vec<Arc<dyn ToolExecutor>> {
        vec![Arc::new(*self)]
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    offset: Option<usize>,
    limit: Option<usize>,
}

impl ReadArgs {
    fn parse_for(arguments: &str, skel_tools: bool) -> Result<Self, FunctionCallError> {
        if skel_tools {
            Self::parse_named(arguments)
        } else {
            Self::parse(arguments)
        }
    }

    fn parse(arguments: &str) -> Result<Self, FunctionCallError> {
        let args: Self = serde_json::from_str(arguments)
            .map_err(|err| RespondToModel(format!("read: {err}")))?;
        if args.path.trim().is_empty() || args.path.contains('\0') {
            return Err(RespondToModel("read: provide a file path".into()));
        }
        if args.offset == Some(0) || !(1..=MAX_LINES).contains(&args.limit.unwrap_or(MAX_LINES)) {
            return Err(RespondToModel(format!(
                "read: offset starts at 1 and limit must be 1..={MAX_LINES}"
            )));
        }
        Ok(args)
    }

    /// Every argument error names all parameters, and no aliases are accepted.
    fn parse_named(arguments: &str) -> Result<Self, FunctionCallError> {
        let invalid = |problem: String| RespondToModel(format!("read: {problem}. {PARAMETERS}."));
        let value: Value =
            serde_json::from_str(arguments).map_err(|err| invalid(format!("{err}")))?;
        let Some(fields) = value.as_object() else {
            return Err(invalid("expected a JSON object".into()));
        };
        if let Some(name) = fields
            .keys()
            .find(|name| !matches!(name.as_str(), "path" | "offset" | "limit"))
        {
            return Err(invalid(format!("unknown argument `{name}`")));
        }
        if !fields.contains_key("path") {
            return Err(invalid("missing argument `path`".into()));
        }
        let args: Self = serde_json::from_value(value).map_err(|err| invalid(format!("{err}")))?;
        if args.path.trim().is_empty() || args.path.contains('\0') {
            return Err(invalid("provide a file path".into()));
        }
        if args.offset == Some(0) || args.limit == Some(0) {
            return Err(invalid("offset and limit start at 1".into()));
        }
        Ok(args)
    }
}

impl ReadTool {
    fn legacy_spec() -> ToolSpec {
        ToolSpec::Function(ResponsesApiTool {
            name: "read".into(),
            description: "Read numbered lines of a UTF-8 text file. Continue at next_offset unless null (EOF). Up to 16 KiB per page, within the first 8 MiB.".into(),
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                BTreeMap::from([
                    ("path".into(), JsonSchema::string(Some("Absolute or working-directory-relative file path.".into()))),
                    ("offset".into(), JsonSchema::integer(Some("First line, starting at 1 (default).".into()))),
                    ("limit".into(), JsonSchema::integer(Some(format!("Line count, 1 to {MAX_LINES} (default).")))),
                ]),
                Some(vec!["path".into()]),
                Some(false.into()),
            ),
            output_schema: None,
        })
    }
}

impl ToolExecutor for ReadTool {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("read")
    }

    fn spec(&self) -> ToolSpec {
        if !self.skel_tools {
            return Self::legacy_spec();
        }
        let mut description = format!(
            "Read a UTF-8 text file as lines, each prefixed with its number and a tab. Use this instead of cat, sed, head or tail to view files. A page holds up to {} bytes and ends with the offset to continue from, or [End of file].",
            self.page
        );
        if self.images {
            description
                .push_str(" Also opens PNG, JPEG, GIF and WebP images, without offset or limit.");
        }
        ToolSpec::Function(ResponsesApiTool {
            name: "read".into(),
            description,
            strict: false,
            defer_loading: None,
            parameters: JsonSchema::object(
                BTreeMap::from([
                    (
                        "path".into(),
                        JsonSchema::string(Some(
                            "Absolute or working-directory-relative file path.".into(),
                        )),
                    ),
                    (
                        "offset".into(),
                        JsonSchema::integer(Some(
                            "First line to read, starting at 1 (default).".into(),
                        )),
                    ),
                    (
                        "limit".into(),
                        JsonSchema::integer(Some(
                            "Most lines to read (default: as many as fit in the page).".into(),
                        )),
                    ),
                ]),
                Some(vec!["path".into()]),
                Some(false.into()),
            ),
            output_schema: None,
        })
    }

    fn uses_only_default_environment(&self) -> bool {
        true
    }

    fn supports_parallel_tool_calls(&self) -> bool {
        self.beside_others
    }

    fn check_arguments(&self, payload: &ToolPayload) -> Result<(), FunctionCallError> {
        let ToolPayload::Function { arguments } = payload else {
            return Err(RespondToModel("read: expected function arguments".into()));
        };
        ReadArgs::parse_for(arguments, self.skel_tools).map(drop)
    }

    fn handle<'a>(&'a self, call: ToolCall<'a>) -> codex_tools::ToolExecutorFuture<'a> {
        Box::pin(async move {
            let args = ReadArgs::parse_for(call.function_arguments()?, self.skel_tools)?;
            let [env] = call.environments.as_slice() else {
                return Err(RespondToModel("read requires one working directory".into()));
            };
            let path = target(&env.cwd, &args.path)?;
            let stream = env.fs().read_file_stream(&path).await.map_err(read_error)?;
            if self.skel_tools {
                let output = read_file(
                    stream.into_async_read(),
                    &args,
                    &path.inferred_native_path_string(),
                    self.images,
                    page_budget(self.skel_tools, &call),
                )
                .await?;
                return Ok(Box::new(output) as Box<dyn ToolOutput>);
            }
            let page = read_page(
                stream.into_async_read(),
                args.offset.unwrap_or(1),
                args.limit.unwrap_or(MAX_LINES),
                page_budget(self.skel_tools, &call),
            )
            .await?;
            Ok(Box::new(JsonToolOutput::new(page)) as Box<dyn ToolOutput>)
        })
    }
}

/// Says what is wrong by the error's kind alone. Its message is never shown, since executor errors
/// can contain credentials in connection URLs.
fn read_error(err: std::io::Error) -> FunctionCallError {
    let kind = err.kind();
    let why = match kind {
        ErrorKind::NotFound => "no such file",
        // The sandbox's file helper also reports a file that it may not open as this kind.
        ErrorKind::InvalidInput => {
            "not a regular file but a directory, FIFO or device, or permission denied by the file's \
             mode or the sandbox policy. List a directory with exec_command"
        }
        ErrorKind::InvalidData => {
            "expected UTF-8 text. Use exec_command for a file in another encoding"
        }
        ErrorKind::PermissionDenied => "permission denied by the file's mode or the sandbox policy",
        _ => return RespondToModel(format!("read: {kind}")),
    };
    RespondToModel(format!("read: {why}"))
}

/// The page size for a call: the model's whole tool output limit with
/// `skel_tools`, else a 16 KiB JSON page within that limit. A shell result
/// stops at 10,000 tokens by default, but its full output is saved. A page is
/// all the model gets of a file in one call.
fn page_budget(skel_tools: bool, call: &ToolCall<'_>) -> usize {
    if skel_tools {
        page_bytes(call.truncation_policy)
    } else {
        call.response_byte_budget(MAX_RESPONSE)
    }
}

/// The bytes of a `skel_tools` page under `policy`. It is under history's
/// limit, which adds 20% to the policy.
pub(crate) fn page_bytes(policy: TruncationPolicy) -> usize {
    policy.byte_budget()
}

/// A `skel_tools` result: a plain-text page, or an image with its file name.
#[derive(Debug, PartialEq)]
pub(crate) enum ReadOutput {
    Text(String),
    Image { text: String, image_url: String },
}

impl ToolOutput for ReadOutput {
    fn log_output(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Image { text, image_url } => {
                format!("{text} <image data URL omitted: {} bytes>", image_url.len())
            }
        }
    }

    fn success_for_logging(&self) -> bool {
        true
    }

    fn to_response_item(&self, call_id: &str, _payload: &ToolPayload) -> ResponseInputItem {
        let body = match self {
            Self::Text(text) => FunctionCallOutputBody::Text(text.clone()),
            // Shaped like view_image's result; history resizes the image.
            Self::Image { text, image_url } => FunctionCallOutputBody::ContentItems(vec![
                FunctionCallOutputContentItem::InputText { text: text.clone() },
                FunctionCallOutputContentItem::InputImage {
                    image: ImageReference::Inline {
                        image_url: image_url.clone(),
                    },
                    detail: Some(DEFAULT_IMAGE_DETAIL),
                },
            ]),
        };
        ResponseInputItem::FunctionCallOutput {
            call_id: call_id.to_string(),
            output: FunctionCallOutputPayload {
                body,
                success: Some(true),
            },
        }
    }

    fn post_tool_use_response(&self, _call_id: &str, _payload: &ToolPayload) -> Option<Value> {
        let (Self::Text(text) | Self::Image { text, .. }) = self;
        Some(Value::from(text.as_str()))
    }
}

fn is_image(head: &[u8]) -> bool {
    head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(&[0xff, 0xd8, 0xff])
        || head.starts_with(b"GIF87a")
        || head.starts_with(b"GIF89a")
        || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
}

/// UTF-8 without NUL bytes, allowing a character cut at the end of the buffer.
fn is_text(bytes: &[u8]) -> bool {
    !bytes.contains(&0)
        && std::str::from_utf8(bytes).map_or_else(|err| err.error_len().is_none(), |_| true)
}

/// Read a `skel_tools` result: an image when the file is one, else a text page.
async fn read_file(
    mut input: impl AsyncRead + Unpin,
    args: &ReadArgs,
    name: &str,
    images: bool,
    budget: usize,
) -> Result<ReadOutput, FunctionCallError> {
    let mut head = Vec::with_capacity(SNIFF);
    (&mut input)
        .take(SNIFF as u64)
        .read_to_end(&mut head)
        .await
        .map_err(read_error)?;
    if !is_image(&head) {
        return text_output(Cursor::new(head).chain(input), args, name, budget).await;
    }
    // Text that starts like an image is still text. Check as much as the text
    // scan would read.
    (&mut input)
        .take((MAX_SCAN + 1 - head.len()) as u64)
        .read_to_end(&mut head)
        .await
        .map_err(read_error)?;
    if is_text(&head) {
        return text_output(Cursor::new(head).chain(input), args, name, budget).await;
    }
    if !images {
        return Err(RespondToModel(format!(
            "read: {name} is an image; images are not supported for this model"
        )));
    }
    if args.offset.is_some() || args.limit.is_some() {
        return Err(RespondToModel(format!(
            "read: {name} is an image; offset and limit apply only to text files"
        )));
    }
    // The same limit view_image applies before it decodes an image.
    input
        .take((MAX_SANITIZED_IMAGE_BYTES + 1).saturating_sub(head.len()) as u64)
        .read_to_end(&mut head)
        .await
        .map_err(read_error)?;
    let bytes = head;
    if bytes.len() > MAX_SANITIZED_IMAGE_BYTES {
        return Err(RespondToModel(format!(
            "read: {name} exceeds the {} MiB image limit",
            MAX_SANITIZED_IMAGE_BYTES / (1024 * 1024)
        )));
    }
    // view_image's check before an image reaches history.
    image::load_from_memory(&bytes)
        .map_err(|_| RespondToModel(format!("read: {name} is not a valid image")))?;
    Ok(ReadOutput::Image {
        text: format!("Image: {name} ({} bytes)", bytes.len()),
        // Core's view_image encoding; history checks and resizes the original.
        image_url: data_url_from_bytes("application/octet-stream", &bytes),
    })
}

async fn text_output(
    input: impl AsyncRead + Unpin,
    args: &ReadArgs,
    name: &str,
    budget: usize,
) -> Result<ReadOutput, FunctionCallError> {
    let page = read_text_page(
        input,
        args.offset.unwrap_or(1),
        args.limit.unwrap_or(usize::MAX),
        budget,
        name,
    )
    .await?;
    Ok(ReadOutput::Text(page))
}

async fn read_text_page(
    input: impl AsyncRead + Unpin,
    offset: usize,
    limit: usize,
    budget: usize,
    name: &str,
) -> Result<String, FunctionCallError> {
    text_page(input, offset, limit, budget, Rows::Tab { name }).await
}

/// A page of a file that `read_skill` has in memory. It is at most [`MAX_SCAN`] long.
pub(crate) async fn skill_page(
    text: &str,
    offset: usize,
    budget: usize,
) -> Result<String, FunctionCallError> {
    text_page(text.as_bytes(), offset, usize::MAX, budget, Rows::Skill).await
}

/// Fit the page and its continuation note within `budget` bytes. Rows are
/// counted as written, since the page is sent as plain text.
async fn text_page(
    input: impl AsyncRead + Unpin,
    offset: usize,
    limit: usize,
    budget: usize,
    rows: Rows<'_>,
) -> Result<String, FunctionCallError> {
    let room = budget.saturating_sub(NOTE);
    let (mut page, next) = scan_lines(input, offset, limit, budget, room, rows, str::len).await?;
    match next {
        Next::Line(next) => {
            let _ = write!(page, "[More lines: continue with offset={next}]");
        }
        Next::PastLimit(mut next) => {
            // This note is longer than the one the page left room for.
            let note = |next| {
                format!("[Stopped at the 8 MiB scan limit: use the shell from line {next} on]")
            };
            while page.len() + note(next).len() > budget && page.pop().is_some() {
                page.truncate(page.rfind('\n').map_or(0, |end| end + 1));
                next -= 1;
            }
            page.push_str(&note(next));
        }
        Next::End => page.push_str("[End of file]"),
    }
    Ok(page)
}

/// Fit the serialized page within `budget` bytes. Core cuts longer output from
/// the middle, which would drop lines that `next_offset` reports as read.
async fn read_page(
    input: impl AsyncRead + Unpin,
    offset: usize,
    limit: usize,
    budget: usize,
) -> Result<Value, FunctionCallError> {
    // Count JSON escapes but not the surrounding quotes.
    let json_size = |row: &str| Value::from(row).to_string().len() - 2;
    let room = budget.saturating_sub(ENVELOPE);
    let (content, next) =
        scan_lines(input, offset, limit, budget, room, Rows::Legacy, json_size).await?;
    let next = match next {
        Next::Line(next) | Next::PastLimit(next) => Some(next),
        Next::End => None,
    };
    Ok(json!({"content": content, "next_offset": next}))
}

/// How rows are numbered, and what a line too long for a page reports.
#[derive(Clone, Copy)]
enum Rows<'a> {
    /// `N: text`, as before `skel_tools`.
    Legacy,
    /// `N<TAB>text`. A tab cannot be mistaken for the line's own indentation,
    /// so the model can tell where the number ends. `name` is the file as the
    /// model named it, for the hint on a line too long for a page.
    Tab { name: &'a str },
    /// The text alone. The model edits no file of a skill, and what it copies
    /// from one must bring no numbers. The shell cannot open the file.
    Skill,
}

impl Rows<'_> {
    fn row(self, number: usize, text: &str) -> String {
        match self {
            Rows::Legacy => format!("{number}: {text}\n"),
            Rows::Tab { .. } => format!("{number}\t{text}\n"),
            Rows::Skill => format!("{text}\n"),
        }
    }

    fn too_long(self, number: usize, budget: usize, room: usize) -> FunctionCallError {
        let problem = format!("line {number} does not fit in a {budget}-byte page");
        match self {
            Rows::Legacy => RespondToModel(format!("read: {problem}")),
            Rows::Skill => RespondToModel(format!(
                "{}: {problem}. Go on after it with offset={}",
                crate::skills::TOOL,
                number + 1
            )),
            // The shell prints it, so half of what a shell result holds,
            // which leaves room for the header.
            Rows::Tab { name } => RespondToModel(format!(
                "read: {problem}. Print its start with: sed -n '{number}p' {} | head -c {}",
                shell_quote(name),
                room.min(SHELL_OUTPUT) / 2,
            )),
        }
    }
}

/// Quote `text` as one POSIX shell word.
fn shell_quote(text: &str) -> String {
    if !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+:@%,".contains(&b))
    {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// What follows the rows of a page.
enum Next {
    End,
    Line(usize),
    /// This line runs past `MAX_SCAN`, so no page can show it.
    PastLimit(usize),
}

/// Number lines from `offset` until `limit` rows are taken, the next row's
/// `size` exceeds `room` or the scan limit is reached. A page that would start
/// past the limit is an error.
async fn scan_lines(
    input: impl AsyncRead + Unpin,
    offset: usize,
    limit: usize,
    budget: usize,
    mut room: usize,
    rows: Rows<'_>,
    size: impl Fn(&str) -> usize,
) -> Result<(String, Next), FunctionCallError> {
    // One extra byte distinguishes the scan boundary from EOF, even without a final newline.
    let mut reader = BufReader::new(input.take((MAX_SCAN + 1) as u64));
    let mut scanned = 0;
    let mut content = String::new();
    let mut line = String::new();
    let mut number = 0;
    while !reader.fill_buf().await.map_err(read_error)?.is_empty() {
        number += 1;
        if number >= offset && number - offset == limit {
            return Ok((content, Next::Line(number)));
        }
        line.clear();
        scanned += reader.read_line(&mut line).await.map_err(read_error)?;
        if scanned > MAX_SCAN {
            if !content.is_empty() {
                return Ok((content, Next::PastLimit(number)));
            }
            return Err(RespondToModel("read: exceeded the 8 MiB scan limit".into()));
        }
        if line.contains('\0') {
            return Err(RespondToModel(
                "read: expected UTF-8 text without NUL bytes".into(),
            ));
        }
        if number < offset {
            continue;
        }
        let text = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix('\n'))
            .unwrap_or(&line);
        let row = rows.row(number, text);
        let row_size = size(&row);
        if row_size > room {
            if content.is_empty() {
                return Err(rows.too_long(number, budget, room));
            }
            return Ok((content, Next::Line(number)));
        }
        room -= row_size;
        content.push_str(&row);
    }
    Ok((content, Next::End))
}

/// Resolve `path` against the working directory. Dropping the segment before
/// `..` as text can pass over a symlink and open a different file than the
/// shell would, so a path with `..` is refused.
fn target(cwd: &PathUri, path: &str) -> Result<PathUri, FunctionCallError> {
    cwd.join(path)
        .map_err(|_| RespondToModel("read: invalid path".into()))?;
    cwd.join_native_no_dotdot(path.as_bytes()).map_err(|_| {
        RespondToModel("read: remove `..` from the path or use an absolute path".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_with_parent_segments_are_refused() {
        let cwd = PathUri::parse("file:///repo").expect("cwd");
        for (path, expected) in [
            ("src/main.rs", Some("file:///repo/src/main.rs")),
            ("/etc/hosts", Some("file:///etc/hosts")),
            ("notes..md", Some("file:///repo/notes..md")),
            ("node_modules/foo/../bar/index.js", None),
            ("../outside.txt", None),
            ("/repo/link/../secret", None),
        ] {
            match (target(&cwd, path), expected) {
                (Ok(uri), Some(expected)) => assert_eq!(uri.to_string(), expected, "{path}"),
                (Err(RespondToModel(message)), None) => assert!(
                    message.contains("remove `..` from the path"),
                    "{path}: {message}"
                ),
                (result, expected) => panic!("{path}: {result:?}, expected {expected:?}"),
            }
        }
    }

    #[test]
    fn validates_paths_and_ranges() {
        for args in [
            json!({}),
            json!({"path": " "}),
            json!({"path": "bad\0path"}),
            json!({"path": "x", "offset": 0}),
            json!({"path": "x", "limit": 0}),
            json!({"path": "x", "limit": MAX_LINES + 1}),
            json!({"path": "x", "extra": true}),
        ] {
            assert!(ReadArgs::parse(&args.to_string()).is_err());
        }
    }

    #[test]
    fn errors_say_what_is_wrong_without_the_executors_words() {
        for (kind, expected) in [
            (ErrorKind::NotFound, "no such file"),
            (ErrorKind::InvalidInput, "directory with exec_command"),
            (ErrorKind::InvalidData, "expected UTF-8 text"),
            (ErrorKind::PermissionDenied, "permission denied by"),
            (ErrorKind::BrokenPipe, "broken pipe"),
            (ErrorKind::Other, "other error"),
        ] {
            let error = std::io::Error::new(kind, "wss://user:secret@host/x");
            let RespondToModel(message) = read_error(error) else {
                panic!("{kind:?} must reach the model");
            };
            assert!(
                message.starts_with("read: ") && message.contains(expected),
                "{kind:?}: {message}"
            );
            assert!(!message.contains("secret"), "{kind:?}: {message}");
        }
    }

    #[tokio::test]
    async fn pages_unicode_blank_lines_and_unterminated_text() {
        let input = "café\r\n\nlast".as_bytes();
        assert_eq!(
            read_page(input, 1, 2, MAX_RESPONSE).await.unwrap(),
            json!({"content": "1: café\n2: \n", "next_offset": 3})
        );
        assert_eq!(
            read_page(input, 3, 1, MAX_RESPONSE).await.unwrap(),
            json!({"content": "3: last\n", "next_offset": null})
        );
        assert_eq!(
            read_page(input, usize::MAX, 1, MAX_RESPONSE).await.unwrap(),
            json!({"content": "", "next_offset": null})
        );
    }

    #[tokio::test]
    async fn byte_limit_preserves_whole_lines() {
        let first = "a".repeat(MAX_RESPONSE - ENVELOPE - r"1: \n".len());
        let input = format!("{first}\nb\n");
        assert_eq!(
            read_page(input.as_bytes(), 1, MAX_LINES, MAX_RESPONSE)
                .await
                .unwrap(),
            json!({"content": format!("1: {first}\n"), "next_offset": 2})
        );
        assert_eq!(
            read_page(input.as_bytes(), 2, MAX_LINES, MAX_RESPONSE)
                .await
                .unwrap(),
            json!({"content": "2: b\n", "next_offset": null})
        );
    }

    #[tokio::test]
    async fn pages_cover_every_line_within_the_budget() {
        // Quotes, tabs and backslashes take more space in JSON than in the file.
        let line = "\tlet café = \"C:\\\\dir\";".repeat(3);
        let input = format!("{line}\n").repeat(400);
        let expected: String = (1..=400).map(|n| format!("{n}: {line}\n")).collect();
        // The plan's 2,048-token limit, the unknown-model default and the hard cap.
        for budget in [9_832, 12_000, MAX_RESPONSE] {
            let mut content = String::new();
            let mut offset = Some(1);
            while let Some(start) = offset {
                let page = read_page(input.as_bytes(), start as usize, MAX_LINES, budget)
                    .await
                    .unwrap();
                assert!(page.to_string().len() <= budget);
                content += page["content"].as_str().unwrap();
                offset = page["next_offset"].as_u64();
            }
            assert_eq!(content, expected);
        }
    }

    #[tokio::test]
    async fn rejects_binary_invalid_utf8_and_excessive_input() {
        assert!(read_page(&b"x\0"[..], 1, 1, MAX_RESPONSE).await.is_err());
        assert!(read_page(&b"\xff"[..], 1, 1, MAX_RESPONSE).await.is_err());
        let long = vec![b'a'; MAX_RESPONSE];
        assert!(
            read_page(long.as_slice(), 1, 1, MAX_RESPONSE)
                .await
                .is_err()
        );
        let huge = vec![b'a'; MAX_SCAN + 1];
        assert!(
            read_page(huge.as_slice(), 2, 1, MAX_RESPONSE)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_page_keeps_the_lines_before_the_scan_limit() {
        let line = format!("{}\n", "x".repeat(99));
        let file = line.repeat(MAX_SCAN / line.len() + 50);
        let last = MAX_SCAN / line.len();
        for budget in [MAX_RESPONSE, 1200] {
            let page = read_text_page(file.as_bytes(), last - 4, 200, budget, "f")
                .await
                .unwrap();
            assert!(page.len() <= budget);
            let rows = page.lines().count() - 1;
            assert_eq!(rows, 5);
            let next = last + 1;
            assert!(
                page.ends_with(&format!(
                    "\n[Stopped at the 8 MiB scan limit: use the shell from line {next} on]"
                )),
                "{page}"
            );
        }
        // The note is longer than the usual one, so a full page gives up a row.
        let budget = 5 * (last.to_string().len() + 1 + line.len()) + NOTE;
        let page = read_text_page(file.as_bytes(), last - 4, 200, budget, "f")
            .await
            .unwrap();
        assert!(page.len() <= budget);
        assert!(
            page.ends_with(&format!("use the shell from line {last} on]")),
            "{page}"
        );
        // Nothing to show is still an error.
        assert!(
            read_text_page(file.as_bytes(), last + 1, 200, MAX_RESPONSE, "f")
                .await
                .is_err()
        );
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn text(output: ReadOutput) -> String {
        match output {
            ReadOutput::Text(text) => text,
            ReadOutput::Image { .. } => panic!("expected text"),
        }
    }

    fn args(offset: Option<usize>, limit: Option<usize>) -> ReadArgs {
        ReadArgs {
            path: "f".into(),
            offset,
            limit,
        }
    }

    #[test]
    fn the_setting_leaves_the_spec_unchanged_when_off() {
        // The spec phase-5/stage-a-local sends.
        assert_eq!(
            serde_json::to_value(ReadTool::default().spec()).unwrap(),
            json!({
                "type": "function",
                "name": "read",
                "description": "Read numbered lines of a UTF-8 text file. Continue at next_offset unless null (EOF). Up to 16 KiB per page, within the first 8 MiB.",
                "strict": false,
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Absolute or working-directory-relative file path.",
                        },
                        "offset": {
                            "type": "integer",
                            "description": "First line, starting at 1 (default).",
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Line count, 1 to 200 (default).",
                        },
                    },
                    "required": ["path"],
                    "additionalProperties": false,
                },
            })
        );
        assert_eq!(
            ReadTool::default().spec(),
            ReadTool {
                images: true,
                ..ReadTool::default()
            }
            .spec()
        );
        let tool = ReadTool {
            skel_tools: true,
            page: 100_000,
            ..ReadTool::default()
        };
        let ToolSpec::Function(on) = tool.spec() else {
            panic!("expected a function tool");
        };
        assert!(on.description.contains("instead of cat, sed"));
        assert!(on.description.contains("A page holds up to 100000 bytes"));
        assert!(!on.description.contains("image"));
        let ToolSpec::Function(images) = ReadTool {
            images: true,
            ..tool
        }
        .spec() else {
            panic!("expected a function tool");
        };
        assert!(
            images
                .description
                .contains("PNG, JPEG, GIF and WebP images")
        );
        assert_eq!(on.parameters, images.parameters);
    }

    #[test]
    fn argument_errors_name_every_parameter() {
        for (args, problem) in [
            (json!({}), "missing argument `path`"),
            (json!({"file_path": "x"}), "unknown argument `file_path`"),
            (json!({"path": "x", "lines": 5}), "unknown argument `lines`"),
            (json!(["x"]), "expected a JSON object"),
            (json!({"path": " "}), "provide a file path"),
            (
                json!({"path": "x", "offset": 0}),
                "offset and limit start at 1",
            ),
            (
                json!({"path": "x", "limit": 0}),
                "offset and limit start at 1",
            ),
            (json!({"path": "x", "limit": "5"}), "invalid type"),
        ] {
            let Err(RespondToModel(message)) = ReadArgs::parse_for(&args.to_string(), true) else {
                panic!("expected an error for {args}");
            };
            assert!(message.contains(problem), "{message}");
            assert!(
                message.ends_with("read takes path (required), offset and limit."),
                "{message}"
            );
        }
        let args =
            ReadArgs::parse_for(r#"{"path": "x", "offset": 3, "limit": 500}"#, true).unwrap();
        assert_eq!((args.offset, args.limit), (Some(3), Some(500)));
        // The old error text is kept when the setting is off.
        let Err(RespondToModel(message)) = ReadArgs::parse_for(r#"{"file_path": "x"}"#, false)
        else {
            panic!("expected an error");
        };
        assert_eq!(
            message,
            "read: unknown field `file_path`, expected one of `path`, `offset`, `limit` at line 1 column 12"
        );
    }

    #[test]
    fn a_page_is_the_whole_output_limit() {
        // A model of unknown size, Studio's 2,048-token limit, bundled OpenAI models, a
        // million-token window, and a limit that the profile sets above the shell's default.
        assert_eq!(page_bytes(TruncationPolicy::Bytes(20_000)), 20_000);
        assert_eq!(page_bytes(TruncationPolicy::Bytes(8_192)), 8_192);
        assert_eq!(page_bytes(TruncationPolicy::Tokens(10_000)), 40_000);
        assert_eq!(page_bytes(TruncationPolicy::Bytes(100_000)), 100_000);
        assert_eq!(page_bytes(TruncationPolicy::Tokens(50_000)), 200_000);
    }

    #[tokio::test]
    async fn a_large_page_holds_a_file_that_took_four() {
        // 1,500 numbered lines of 38 bytes: about 63 KB.
        let input: String = (1..=1500)
            .map(|n| format!("{n:04} {}\n", "x".repeat(32)))
            .collect();
        let all = args(None, None);
        let ReadOutput::Text(whole) = read_file(input.as_bytes(), &all, "f", false, 100_000)
            .await
            .unwrap()
        else {
            panic!("expected text");
        };
        assert!(whole.ends_with(&format!("\n1500\t1500 {}\n[End of file]", "x".repeat(32))));
        let ReadOutput::Text(first) = read_file(input.as_bytes(), &all, "f", false, 20_000)
            .await
            .unwrap()
        else {
            panic!("expected text");
        };
        assert!(first.len() <= 20_000, "{}", first.len());
        assert!(first.ends_with("[More lines: continue with offset=478]"));
    }

    #[tokio::test]
    async fn text_pages_pass_the_old_line_cap_and_end_with_a_note() {
        let input: String = (1..=500).map(|n| format!("line {n}\n")).collect();
        let rows = |range: std::ops::RangeInclusive<usize>| -> String {
            range.map(|n| format!("{n}\tline {n}\n")).collect()
        };
        let page = read_file(input.as_bytes(), &args(None, None), "f", false, 40_000)
            .await
            .unwrap();
        assert_eq!(text(page), rows(1..=500) + "[End of file]");
        let page = read_file(input.as_bytes(), &args(None, Some(300)), "f", false, 40_000)
            .await
            .unwrap();
        assert_eq!(
            text(page),
            rows(1..=300) + "[More lines: continue with offset=301]"
        );
        let page = read_file(input.as_bytes(), &args(Some(301), None), "f", false, 40_000)
            .await
            .unwrap();
        assert_eq!(text(page), rows(301..=500) + "[End of file]");
        // Exactly the remaining lines still reach EOF.
        let page = read_file(
            input.as_bytes(),
            &args(Some(499), Some(2)),
            "f",
            false,
            40_000,
        )
        .await
        .unwrap();
        assert_eq!(text(page), rows(499..=500) + "[End of file]");
    }

    #[tokio::test]
    async fn text_pages_handle_empty_files_and_offsets_past_the_end() {
        assert_eq!(
            read_text_page(&b""[..], 1, usize::MAX, 10_000, "f")
                .await
                .unwrap(),
            "[End of file]"
        );
        assert_eq!(
            read_text_page("café\r\n\nlast".as_bytes(), 2, usize::MAX, 10_000, "f")
                .await
                .unwrap(),
            "2\t\n3\tlast\n[End of file]"
        );
        assert_eq!(
            read_text_page(&b"a\n"[..], 5, usize::MAX, 10_000, "f")
                .await
                .unwrap(),
            "[End of file]"
        );
    }

    #[tokio::test]
    async fn text_pages_cover_every_line_within_the_budget() {
        // Plain text is counted as written: escapes cost nothing extra.
        let line = "\tlet café = \"C:\\\\dir\";".repeat(3);
        let input = format!("{line}\n").repeat(2_000);
        let expected: String = (1..=2_000).map(|n| format!("{n}\t{line}\n")).collect();
        for budget in [8_192, 10_000, 40_000] {
            let mut content = String::new();
            let mut offset = 1;
            let mut pages = 0;
            loop {
                pages += 1;
                let page = read_text_page(input.as_bytes(), offset, usize::MAX, budget, "f")
                    .await
                    .unwrap();
                assert!(page.len() <= budget, "{} > {budget}", page.len());
                if let Some(rows) = page.strip_suffix("[End of file]") {
                    content += rows;
                    break;
                }
                let (rows, note) = page.rsplit_once('\n').unwrap();
                let next = note
                    .strip_prefix("[More lines: continue with offset=")
                    .and_then(|rest| rest.strip_suffix(']'))
                    .unwrap();
                content += rows;
                content.push('\n');
                offset = next.parse().unwrap();
                // A full page leaves less than one row and the note unused.
                assert!(page.len() + line.len() + NOTE + 8 > budget);
            }
            assert_eq!(content, expected);
            assert!(pages > 1);
        }
    }

    #[tokio::test]
    async fn text_pages_keep_the_scan_and_text_checks() {
        let run = |input: &'static [u8]| async move {
            read_file(input, &args(None, None), "f", true, 10_000).await
        };
        assert!(run(b"x\0").await.is_err());
        assert!(run(b"\xff").await.is_err());
        let long = format!("{}\n", "a".repeat(10_000));
        let Err(RespondToModel(message)) =
            read_text_page(long.as_bytes(), 1, usize::MAX, 10_000, "my notes.txt").await
        else {
            panic!("a line longer than the page must fail");
        };
        let room = 10_000 - NOTE;
        assert_eq!(
            message,
            format!(
                "read: line 1 does not fit in a 10000-byte page. Print its start with: \
                 sed -n '1p' 'my notes.txt' | head -c {}",
                room / 2
            )
        );
        // A page may hold more than a shell result does. The command still prints less.
        let long = format!("{}\n", "a".repeat(100_000));
        let Err(RespondToModel(message)) =
            read_text_page(long.as_bytes(), 1, usize::MAX, 100_000, "f").await
        else {
            panic!("a line longer than the page must fail");
        };
        assert!(
            message.ends_with("sed -n '1p' f | head -c 20000"),
            "{message}"
        );
    }

    #[test]
    fn shell_quote_leaves_plain_paths_and_quotes_the_rest() {
        assert_eq!(shell_quote("src/a_b-1.rs"), "src/a_b-1.rs");
        assert_eq!(shell_quote("it's here"), "'it'\\''s here'");
        assert_eq!(shell_quote(""), "''");
    }

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(2, 2)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    fn error(result: Result<ReadOutput, FunctionCallError>) -> String {
        match result {
            Err(RespondToModel(message)) => message,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn images_open_only_when_the_model_accepts_them() {
        use image::ImageFormat;
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
        ] {
            let image = encoded(format);
            assert!(is_image(&image), "{format:?}");
            let output = read_file(image.as_slice(), &args(None, None), "/w/pic", true, 10_000)
                .await
                .unwrap();
            assert_eq!(
                output,
                ReadOutput::Image {
                    text: format!("Image: /w/pic ({} bytes)", image.len()),
                    image_url: data_url_from_bytes("application/octet-stream", &image),
                }
            );
            assert_eq!(
                error(
                    read_file(image.as_slice(), &args(None, None), "/w/pic", false, 10_000).await
                ),
                "read: /w/pic is an image; images are not supported for this model"
            );
            for (offset, limit) in [(Some(2), None), (None, Some(5))] {
                assert_eq!(
                    error(
                        read_file(
                            image.as_slice(),
                            &args(offset, limit),
                            "/w/pic",
                            true,
                            10_000
                        )
                        .await
                    ),
                    "read: /w/pic is an image; offset and limit apply only to text files"
                );
            }
        }
        let png = encoded(ImageFormat::Png);
        let output = read_file(
            png.as_slice(),
            &args(None, None),
            "/w/pic.png",
            true,
            10_000,
        )
        .await
        .unwrap();
        let ResponseInputItem::FunctionCallOutput { call_id, output } = output.to_response_item(
            "c1",
            &ToolPayload::Function {
                arguments: String::new(),
            },
        ) else {
            panic!("expected a function output");
        };
        assert_eq!(call_id, "c1");
        assert_eq!(output.success, Some(true));
        assert_eq!(
            output.body,
            FunctionCallOutputBody::ContentItems(vec![
                FunctionCallOutputContentItem::InputText {
                    text: format!("Image: /w/pic.png ({} bytes)", png.len()),
                },
                FunctionCallOutputContentItem::InputImage {
                    image: ImageReference::Inline {
                        image_url: data_url_from_bytes("application/octet-stream", &png),
                    },
                    detail: Some(DEFAULT_IMAGE_DETAIL),
                },
            ])
        );
        // Short text that is not an image stays text, as a plain body.
        let output = read_file(&b"GIF"[..], &args(None, None), "f", true, 10_000)
            .await
            .unwrap();
        let ResponseInputItem::FunctionCallOutput { output, .. } = output.to_response_item(
            "c2",
            &ToolPayload::Function {
                arguments: String::new(),
            },
        ) else {
            panic!("expected a function output");
        };
        assert_eq!(
            output.body,
            FunctionCallOutputBody::Text("1\tGIF\n[End of file]".into())
        );
        // With the setting off, an image is still rejected as non-UTF-8 text.
        assert!(
            read_page(png.as_slice(), 1, MAX_LINES, MAX_RESPONSE)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn text_that_starts_like_an_image_reads_as_text() {
        for images in [true, false] {
            let gif = "GIF89a is a format\nline 2\n".as_bytes();
            assert_eq!(
                text(
                    read_file(gif, &args(Some(2), None), "f", images, 10_000)
                        .await
                        .unwrap()
                ),
                "2\tline 2\n[End of file]"
            );
            let webp = "RIFFabcdWEBP notes\n".as_bytes();
            assert_eq!(
                text(
                    read_file(webp, &args(None, None), "f", images, 10_000)
                        .await
                        .unwrap()
                ),
                "1\tRIFFabcdWEBP notes\n[End of file]"
            );
        }
        // A character cut at the end of the checked prefix is still text.
        let mut long = b"GIF87a".to_vec();
        long.resize(MAX_SCAN, b'a');
        long.extend("é".as_bytes());
        assert!(is_text(&long[..=MAX_SCAN]));
        assert!(!is_text(b"GIF87a\0"));
        assert!(!is_text(b"GIF87a\xff"));
    }

    #[tokio::test]
    async fn invalid_images_are_reported() {
        let mut truncated = encoded(image::ImageFormat::Png);
        truncated.truncate(truncated.len() / 2);
        for image in [PNG, truncated.as_slice()] {
            assert_eq!(
                error(read_file(image, &args(None, None), "/w/pic.png", true, 10_000).await),
                "read: /w/pic.png is not a valid image"
            );
            assert_eq!(
                error(read_file(image, &args(None, None), "/w/pic.png", false, 10_000).await),
                "read: /w/pic.png is an image; images are not supported for this model"
            );
        }
    }

    #[test]
    fn images_need_known_metadata_and_the_responses_wire() {
        let model = |origin, modalities: Vec<InputModality>| {
            let mut info = codex_models_manager::model_info::model_info_from_slug("m");
            info.input_modalities = modalities;
            CatalogModel {
                model: Arc::new(info),
                origin,
            }
        };
        let both = || vec![InputModality::Text, InputModality::Image];
        for origin in [
            ModelOrigin::Bundled,
            ModelOrigin::Provider,
            ModelOrigin::ExplicitConfig,
        ] {
            assert!(accepts_images(
                &model(origin, both()),
                WireApi::Responses,
                false
            ));
            assert!(!accepts_images(
                &model(origin, both()),
                WireApi::Chat,
                false
            ));
            assert!(!accepts_images(
                &model(origin, vec![InputModality::Text]),
                WireApi::Responses,
                false
            ));
            // A local server may run the model without vision.
            assert_eq!(
                accepts_images(&model(origin, both()), WireApi::Responses, true),
                origin != ModelOrigin::Bundled
            );
        }
        // Fallback metadata for an unknown model claims image input.
        let unknown = CatalogModel {
            model: Arc::new(codex_models_manager::model_info::model_info_from_slug("m")),
            origin: ModelOrigin::Synthetic,
        };
        assert!(unknown.input_modalities.contains(&InputModality::Image));
        assert!(!accepts_images(&unknown, WireApi::Responses, false));
    }

    #[test]
    fn pages_are_sized_by_the_setting() {
        let call = |truncation_policy, source| ToolCall {
            turn_id: "t".into(),
            call_id: "c".into(),
            tool_name: ToolName::plain("read"),
            model: "m".into(),
            codex_turn_metadata: None,
            truncation_policy,
            source,
            conversation_history: Default::default(),
            turn_item_emitter: Arc::new(codex_tools::NoopTurnItemEmitter),
            attachment_store: Arc::new(codex_attachment_store::InlineAttachmentStore),
            ephemeral: false,
            environments: Vec::new(),
            payload: ToolPayload::Function {
                arguments: String::new(),
            },
        };
        let direct = |policy| call(policy, codex_tools::ToolCallSource::Direct);
        // Off: the 16 KiB JSON page within the tool output limit plus 20%.
        assert_eq!(
            page_budget(false, &direct(TruncationPolicy::Bytes(10_000))),
            12_000
        );
        assert_eq!(
            page_budget(false, &direct(TruncationPolicy::Tokens(10_000))),
            MAX_RESPONSE
        );
        let code_mode = call(
            TruncationPolicy::Bytes(10_000),
            codex_tools::ToolCallSource::CodeMode {
                cell_id: "cell".into(),
                runtime_tool_call_id: "r".into(),
            },
        );
        assert_eq!(page_budget(false, &code_mode), MAX_RESPONSE);
        // On: the whole tool output limit, past the 10,000 tokens a shell result stops at.
        assert_eq!(
            page_budget(true, &direct(TruncationPolicy::Bytes(10_000))),
            10_000
        );
        assert_eq!(
            page_budget(true, &direct(TruncationPolicy::Tokens(50_000))),
            200_000
        );
    }
}
