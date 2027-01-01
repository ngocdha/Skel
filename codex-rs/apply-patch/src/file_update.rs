use codex_exec_server::ExecutorFileSystem;
use codex_exec_server::FileSystemSandboxContext;
use codex_exec_server::ReadFileOptions;
use codex_utils_path_uri::PathUri;
use similar::TextDiff;

use crate::ApplyPatchError;
use crate::IoError;
use crate::UpdateFileChunk;
use crate::mismatch;
use crate::mismatch::Misses;
use crate::seek_sequence;
use crate::text_file::Replacement;
use crate::text_file::SourceFile;

#[cfg(test)]
#[path = "file_update_tests.rs"]
mod tests;

pub(crate) struct AppliedPatch {
    pub(crate) original_contents: String,
    pub(crate) new_contents: String,
    /// What whoever wrote the patch should look at, though it applied.
    pub(crate) notes: Vec<String>,
}

/// Return *only* the new file contents (joined into a single `String`) after
/// applying the chunks to the file at `path`.
pub(crate) async fn derive_new_contents_from_chunks(
    path: &PathUri,
    chunks: &[UpdateFileChunk],
    fs: &dyn ExecutorFileSystem,
    follow_symlinks: bool,
    sandbox: Option<&FileSystemSandboxContext>,
) -> std::result::Result<AppliedPatch, ApplyPatchError> {
    let original_contents = fs
        .read_file_text(path, ReadFileOptions { follow_symlinks }, sandbox)
        .await
        .map_err(|err| {
            ApplyPatchError::IoError(IoError {
                context: format!(
                    "Failed to read file to update {}",
                    path.inferred_native_path_string()
                ),
                source: err,
            })
        })?;

    let path_text = path.inferred_native_path_string();
    let mut source_file = SourceFile::parse(&original_contents);
    let original_lines = source_file.line_texts();
    let unmarked = source_file.unmarked_chunks(chunks);
    let chunks = unmarked.as_deref().unwrap_or(chunks);
    let (replacements, notes) = compute_replacements(&original_lines, &path_text, chunks)?;
    source_file.apply_replacements(&replacements);
    let new_contents = source_file.into_contents();
    Ok(AppliedPatch {
        original_contents,
        new_contents,
        notes,
    })
}

/// Compute a list of replacements needed to transform `original_lines` into the
/// new lines, given the patch `chunks`. Each replacement is returned as
/// `(start_index, old_len, new_lines)`. Beside them is a note for each chunk that could have been
/// meant for another place too. The error names every chunk that does not fit.
fn compute_replacements(
    original_lines: &[String],
    path: &str,
    chunks: &[UpdateFileChunk],
) -> std::result::Result<(Vec<Replacement>, Vec<String>), ApplyPatchError> {
    let mut replacements: Vec<Replacement> = Vec::new();
    let mut notes = Vec::new();
    let mut misses = Misses::default();
    let mut line_index: usize = 0;

    for (index, chunk) in chunks.iter().enumerate() {
        // One that misses does not move `line_index`, so the chunks after it are found as if it were
        // not there.
        let name = || format!("hunk {} of {path}", index + 1);
        // If a chunk has a `change_context`, we use seek_sequence to find it, then
        // adjust our `line_index` to continue from there.
        if let Some(ctx_line) = &chunk.change_context {
            if let Some(idx) = seek_sequence::seek_header(original_lines, ctx_line, line_index) {
                // A header that repeats the first old line (context or removed)
                // names that line itself. Searching past it would edit a later copy.
                line_index = if chunk
                    .old_lines
                    .first()
                    .is_some_and(|first| first.trim() == ctx_line.trim())
                {
                    idx
                } else {
                    idx + 1
                };
            } else {
                misses.add(
                    name(),
                    format!("Failed to find context '{ctx_line}' in {path}"),
                    /*wanted*/ &[],
                    || {
                        let header = std::slice::from_ref(ctx_line);
                        mismatch::hint(original_lines, header, line_index, /*eof*/ false)
                    },
                );
                continue;
            }
        }

        if chunk.old_lines.is_empty() {
            // Pure additions go right after their header, or at the end of
            // the file when there is none or the hunk ends with
            // `*** End of File`.
            let at = if chunk.change_context.is_some() && !chunk.is_end_of_file {
                line_index
            } else {
                original_lines.len()
            };
            replacements.push((at, 0, chunk.new_lines.clone()));
            continue;
        }

        // Otherwise, try to match the existing lines in the file with the old lines
        // from the chunk. If found, schedule that region for replacement.
        // Attempt to locate the `old_lines` verbatim within the file.  In many
        // real‑world diffs the last element of `old_lines` is an *empty* string
        // representing the terminating newline of the region being replaced.
        // This sentinel is not present in `original_lines` because `SourceFile`
        // stores the terminator on the preceding line rather than as an extra
        // trailing element. If a direct search fails and the pattern ends with
        // an empty string, retry without that final element so modifications
        // touching the end‑of‑file can be located reliably.

        let mut pattern: &[String] = &chunk.old_lines;
        let mut found =
            seek_sequence::seek_sequence(original_lines, pattern, line_index, chunk.is_end_of_file);

        let mut new_slice: &[String] = &chunk.new_lines;

        if found.is_none() && pattern.last().is_some_and(String::is_empty) {
            // Retry without the trailing empty line which represents the final
            // newline in the file.
            pattern = &pattern[..pattern.len() - 1];
            // A blank line closing both sides is trailing context, often an
            // artifact of the patch's own blank last line, and may be dropped
            // anywhere. A blank line that is removed, or followed by added
            // lines, stands for the file's final newline. It must then end at
            // the end of the file. Elsewhere that blank line is real and absent.
            let trailing_context = new_slice.last().is_some_and(String::is_empty);
            if trailing_context {
                new_slice = &new_slice[..new_slice.len() - 1];
            }

            found = seek_sequence::seek_sequence(
                original_lines,
                pattern,
                line_index,
                chunk.is_end_of_file || !trailing_context,
            )
            .filter(|start| trailing_context || start + pattern.len() == original_lines.len());
        }

        if let Some(start_idx) = found {
            // Context lines occur in both sides of a patch chunk. Keep those
            // original lines in place so their exact contents and terminators
            // survive, especially when the file has mixed line endings.
            let mut old_start = 0;
            let mut new_start = 0;
            for &(old_context, new_context) in &chunk.context_line_indices {
                // A trailing empty context line can be removed from `pattern`
                // and `new_slice` above when it represents the final newline.
                if old_context >= pattern.len() || new_context >= new_slice.len() {
                    break;
                }
                if old_start != old_context || new_start != new_context {
                    replacements.push((
                        start_idx + old_start,
                        old_context - old_start,
                        new_slice[new_start..new_context].to_vec(),
                    ));
                }
                old_start = old_context + 1;
                new_start = new_context + 1;
            }
            if old_start != pattern.len() || new_start != new_slice.len() {
                replacements.push((
                    start_idx + old_start,
                    pattern.len() - old_start,
                    new_slice[new_start..].to_vec(),
                ));
            }
            line_index = start_idx + pattern.len();
            // Without a header the first place that fits is taken, which is a guess if there are more.
            if chunk.change_context.is_none()
                && !chunk.is_end_of_file
                && let Some(other) = seek_sequence::seek_sequence(
                    original_lines,
                    pattern,
                    line_index,
                    /*eof*/ false,
                )
            {
                notes.push(format!(
                    "the change at {} of {path} also fits {}. If that was meant, undo this one and add \
                     more lines around it, or a header after @@",
                    mismatch::place(start_idx, pattern.len()),
                    mismatch::place(other, pattern.len()),
                ));
            }
        } else {
            misses.add(
                name(),
                format!("Failed to find expected lines in {path}:"),
                &chunk.old_lines,
                || {
                    mismatch::hint(
                        original_lines,
                        &chunk.old_lines,
                        line_index,
                        chunk.is_end_of_file,
                    )
                },
            );
        }
    }
    if !misses.is_empty() {
        return Err(ApplyPatchError::ComputeReplacements(misses));
    }

    replacements.sort_by_key(|(index, _, _)| *index);

    Ok((replacements, notes))
}

/// Intended result of a file update for apply_patch.
#[derive(Debug, Eq, PartialEq)]
pub struct ApplyPatchFileUpdate {
    pub(crate) unified_diff: String,
    pub(crate) original_content: String,
    pub(crate) content: String,
}

pub async fn unified_diff_from_chunks(
    path: &PathUri,
    chunks: &[UpdateFileChunk],
    fs: &dyn ExecutorFileSystem,
    sandbox: Option<&FileSystemSandboxContext>,
) -> std::result::Result<ApplyPatchFileUpdate, ApplyPatchError> {
    unified_diff_from_chunks_with_context(path, chunks, /*context*/ 1, fs, sandbox).await
}

pub async fn unified_diff_from_chunks_with_context(
    path: &PathUri,
    chunks: &[UpdateFileChunk],
    context: usize,
    fs: &dyn ExecutorFileSystem,
    sandbox: Option<&FileSystemSandboxContext>,
) -> std::result::Result<ApplyPatchFileUpdate, ApplyPatchError> {
    let AppliedPatch {
        original_contents,
        new_contents,
        ..
    } = derive_new_contents_from_chunks(path, chunks, fs, /*follow_symlinks*/ true, sandbox)
        .await?;
    let text_diff = TextDiff::from_lines(&original_contents, &new_contents);
    let unified_diff = text_diff.unified_diff().context_radius(context).to_string();
    Ok(ApplyPatchFileUpdate {
        unified_diff,
        original_content: original_contents,
        content: new_contents,
    })
}
