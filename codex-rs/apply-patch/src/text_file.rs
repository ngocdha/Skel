use crate::UpdateFileChunk;

/// The UTF-8 byte-order mark that some editors put at the start of a file.
const MARK: char = '\u{feff}';

pub(super) type Replacement = (usize, usize, Vec<String>);

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

struct SourceLine {
    text: String,
    ending: Option<LineEnding>,
}

pub(super) struct SourceFile {
    /// The file starts with a byte-order mark. It is in no line, and is written back.
    marked: bool,
    lines: Vec<SourceLine>,
    preferred_ending: LineEnding,
}

impl SourceFile {
    /// Splits contents into logical lines while retaining each line ending.
    ///
    /// The most common ending becomes the preferred style for inserted lines,
    /// so one stray CR does not decide it. Ties go to the first ending seen,
    /// and files without an ending default to LF.
    pub(super) fn parse(contents: &str) -> Self {
        let unmarked = contents.strip_prefix(MARK);
        let marked = unmarked.is_some();
        let contents = unmarked.unwrap_or(contents);
        let mut lines = Vec::new();
        let mut counts: Vec<(LineEnding, usize)> = Vec::new();
        let mut line_start = 0;
        let mut cursor = 0;

        while cursor < contents.len() {
            let (ending, ending_len) = match contents.as_bytes()[cursor] {
                b'\r' if contents.as_bytes().get(cursor + 1) == Some(&b'\n') => {
                    (LineEnding::CrLf, 2)
                }
                b'\r' => (LineEnding::Cr, 1),
                b'\n' => (LineEnding::Lf, 1),
                _ => {
                    cursor += 1;
                    continue;
                }
            };
            match counts.iter_mut().find(|(seen, _)| *seen == ending) {
                Some((_, count)) => *count += 1,
                None => counts.push((ending, 1)),
            }
            lines.push(SourceLine {
                text: contents[line_start..cursor].to_string(),
                ending: Some(ending),
            });
            cursor += ending_len;
            line_start = cursor;
        }

        if line_start < contents.len() {
            lines.push(SourceLine {
                text: contents[line_start..].to_string(),
                ending: None,
            });
        }

        Self {
            marked,
            lines,
            // `max_by_key` keeps the last maximum, so reverse to favour the first.
            preferred_ending: counts
                .iter()
                .rev()
                .max_by_key(|(_, count)| *count)
                .map_or(LineEnding::Lf, |(ending, _)| *ending),
        }
    }

    pub(super) fn line_texts(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.text.clone()).collect()
    }

    /// `chunks` without the mark, if a patch copied it from the file along with line 1. `None` when
    /// they can be used as they are.
    pub(super) fn unmarked_chunks(
        &self,
        chunks: &[UpdateFileChunk],
    ) -> Option<Vec<UpdateFileChunk>> {
        if !self.marked || self.lines.iter().any(|line| line.text.starts_with(MARK)) {
            return None;
        }
        let mut chunks = chunks.to_vec();
        for chunk in &mut chunks {
            let lines = chunk.old_lines.iter_mut().chain(&mut chunk.new_lines);
            for line in lines.chain(&mut chunk.change_context) {
                if line.starts_with(MARK) {
                    line.remove(0);
                }
            }
        }
        Some(chunks)
    }

    /// Rebuilds the file from source-ordered, non-overlapping replacements.
    ///
    /// Unchanged lines retain their original endings, inserted lines use the
    /// preferred ending, and every resulting line receives an ending to match
    /// apply-patch's historical trailing-newline behavior.
    pub(super) fn apply_replacements(&mut self, replacements: &[Replacement]) {
        let mut source_lines = std::mem::take(&mut self.lines).into_iter();
        let mut new_lines = Vec::new();
        let mut source_index = 0;

        for (start_idx, old_len, new_segment) in replacements {
            debug_assert!(*start_idx >= source_index);
            for line in source_lines.by_ref().take(*start_idx - source_index) {
                new_lines.push(line);
            }
            for _ in source_lines.by_ref().take(*old_len) {}
            new_lines.extend(new_segment.iter().map(|text| SourceLine {
                text: text.clone(),
                ending: Some(self.preferred_ending),
            }));
            source_index = start_idx + old_len;
        }
        new_lines.extend(source_lines);
        self.lines = new_lines;

        // Updates have historically added a trailing newline. This also gives
        // an unterminated last line an ending if an insertion moved it inward.
        for line in &mut self.lines {
            line.ending.get_or_insert(self.preferred_ending);
        }
    }

    pub(super) fn into_contents(self) -> String {
        let mut contents = String::new();
        if self.marked {
            contents.push(MARK);
        }
        for line in self.lines {
            contents.push_str(&line.text);
            if let Some(ending) = line.ending {
                contents.push_str(ending.as_str());
            }
        }
        contents
    }
}
