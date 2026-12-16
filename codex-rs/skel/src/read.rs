//! Skel's read-only text viewer. File access stays with the turn's executor.
use std::collections::BTreeMap;
use std::sync::Arc;

use codex_extension_api::ExtensionData;
use codex_extension_api::ToolContributor;
use codex_tools::FunctionCallError;
use codex_tools::FunctionCallError::RespondToModel;
use codex_tools::JsonSchema;
use codex_tools::JsonToolOutput;
use codex_tools::ResponsesApiTool;
use codex_tools::ToolCall;
use codex_tools::ToolExecutor;
use codex_tools::ToolName;
use codex_tools::ToolPayload;
use codex_tools::ToolSpec;
use futures::AsyncBufReadExt;
use futures::AsyncRead;
use futures::AsyncReadExt;
use futures::TryStreamExt;
use futures::io::BufReader;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;

const MAX_LINES: usize = 200;
const MAX_RESPONSE: usize = 16 * 1024;
// Everything in a page except its content, with the longest possible offset.
const ENVELOPE: usize = r#"{"content":"","next_offset":18446744073709551615}"#.len();
const MAX_SCAN: usize = 8 * 1024 * 1024;

pub(crate) struct ReadTool;

impl ToolContributor for ReadTool {
    fn tools(&self, _: &ExtensionData, _: &ExtensionData) -> Vec<Arc<dyn ToolExecutor>> {
        vec![Arc::new(Self)]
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
}

impl ToolExecutor for ReadTool {
    fn tool_name(&self) -> ToolName {
        ToolName::plain("read")
    }

    fn spec(&self) -> ToolSpec {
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

    fn uses_only_default_environment(&self) -> bool {
        true
    }

    fn check_arguments(&self, payload: &ToolPayload) -> Result<(), FunctionCallError> {
        let ToolPayload::Function { arguments } = payload else {
            return Err(RespondToModel("read: expected function arguments".into()));
        };
        ReadArgs::parse(arguments).map(drop)
    }

    fn handle<'a>(&'a self, call: ToolCall<'a>) -> codex_tools::ToolExecutorFuture<'a> {
        Box::pin(async move {
            let args = ReadArgs::parse(call.function_arguments()?)?;
            let [env] = call.environments.as_slice() else {
                return Err(RespondToModel("read requires one working directory".into()));
            };
            let path = env
                .cwd
                .join(&args.path)
                .map_err(|_| RespondToModel("read: invalid path".into()))?;
            let stream = env.fs().read_file_stream(&path).await.map_err(read_error)?;
            let page = read_page(
                stream.into_async_read(),
                args.offset.unwrap_or(1),
                args.limit.unwrap_or(MAX_LINES),
                call.response_byte_budget(MAX_RESPONSE),
            )
            .await?;
            Ok(Box::new(JsonToolOutput::new(page)) as Box<dyn codex_tools::ToolOutput>)
        })
    }
}

// Executor errors can contain credentials in connection URLs.
fn read_error(err: std::io::Error) -> FunctionCallError {
    RespondToModel(format!("read: {}", err.kind()))
}

/// Fit the serialized page within `budget` bytes. Core cuts longer output from
/// the middle, which would drop lines that `next_offset` reports as read.
async fn read_page(
    input: impl AsyncRead + Unpin,
    offset: usize,
    limit: usize,
    budget: usize,
) -> Result<Value, FunctionCallError> {
    // One extra byte distinguishes the scan boundary from EOF, even without a final newline.
    let mut reader = BufReader::new(input.take((MAX_SCAN + 1) as u64));
    let mut scanned = 0;
    let mut content = String::new();
    let mut room = budget.saturating_sub(ENVELOPE);
    let mut line = String::new();
    let mut number = 0;
    while !reader.fill_buf().await.map_err(read_error)?.is_empty() {
        number += 1;
        if number >= offset && number - offset == limit {
            return Ok(json!({"content": content, "next_offset": number}));
        }
        line.clear();
        scanned += reader.read_line(&mut line).await.map_err(read_error)?;
        if scanned > MAX_SCAN {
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
        let row = format!("{number}: {text}\n");
        // Count JSON escapes but not the surrounding quotes.
        let size = Value::from(row.as_str()).to_string().len() - 2;
        if size > room {
            if content.is_empty() {
                return Err(RespondToModel(format!(
                    "read: line {number} does not fit in a {budget}-byte page"
                )));
            }
            return Ok(json!({"content": content, "next_offset": number}));
        }
        room -= size;
        content.push_str(&row);
    }
    Ok(json!({"content": content, "next_offset": null}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
