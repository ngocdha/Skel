//! Text retained for one unified exec output stream and the bytes omitted by its collection cap.

use std::sync::LazyLock;

use codex_utils_head_tail_buffer::HeadTailBuffer;
use codex_utils_head_tail_buffer::format_output_omission_marker;
use codex_utils_output_truncation::TruncationPolicy;
use codex_utils_output_truncation::approx_token_count;
use codex_utils_output_truncation::collapse_carriage_returns;
use codex_utils_output_truncation::formatted_truncate_text;
use codex_utils_output_truncation::truncate_lines_head_tail;
use codex_utils_output_truncation::truncate_text;
use regex_lite::Regex;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CapturedStream {
    pub(crate) text: String,
    pub(crate) omitted_bytes: usize,
}

impl From<&str> for CapturedStream {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_string(),
            omitted_bytes: 0,
        }
    }
}

impl<const N: usize> From<&HeadTailBuffer<N>> for CapturedStream {
    fn from(buffer: &HeadTailBuffer<N>) -> Self {
        Self {
            text: String::from_utf8_lossy(&buffer.to_bytes_with_omission_marker()).into_owned(),
            omitted_bytes: buffer.omitted_bytes(),
        }
    }
}

/// A line that tells of an error, as compilers, test runners and scripts begin one, after a place or a
/// time or not.
static TELLS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"^(?:\S+[:)] ?|\*+ ?|\[[^\]]*\] ?|\s+)*(?i:error\b(?:\[\w+\])?|fatal(?: error)?|panic|exception)(?:[:!]| in\b| at\b)|^thread '.*' .*panicked at|^Traceback \(most recent|^\s*(?:\w+\.)*\w*(?:Error|Exception): |^(?:FAIL|FAILED|not ok)\b|\.\.\. FAILED$",
    )
    .ok()
});

/// Whether `line` has one of the words that [`TELLS`] asks for. Most lines have none, and to look at each
/// with the pattern takes many times as long.
fn may_tell(line: &str) -> bool {
    const WORDS: [&str; 7] = [
        "error",
        "fatal",
        "panic",
        "exception",
        "traceback",
        "fail",
        "not ok",
    ];
    WORDS.iter().any(|word| {
        let mut places = line.as_bytes().windows(word.len());
        places.any(|own| own.eq_ignore_ascii_case(word.as_bytes()))
    })
}

/// The first line of `text` that tells of an error, with its number, if `cut` has left it out.
fn first_error<'a>(text: &'a str, cut: &str) -> Option<(usize, &'a str)> {
    const LONGEST: usize = 300;
    if cut.len() >= text.len() {
        return None;
    }
    let tells = TELLS.as_ref()?;
    let (at, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| may_tell(line) && tells.is_match(line))?;
    let line = &line[..line.floor_char_boundary(LONGEST)];
    (!cut.contains(line)).then_some((at + 1, line))
}

impl CapturedStream {
    pub(crate) fn render(
        &self,
        policy: Option<TruncationPolicy>,
        original_tokens: Option<usize>,
    ) -> String {
        let truncated = match policy {
            Some(policy) if self.omitted_bytes == 0 => {
                return formatted_truncate_text(&self.text, policy);
            }
            Some(policy) => truncate_text(&self.text, policy),
            None if self.omitted_bytes == 0 => return self.text.clone(),
            None => self.text.clone(),
        };
        let marker = format_output_omission_marker(self.omitted_bytes);
        let notice = if truncated.contains(&marker) {
            String::new()
        } else {
            format!("{marker}\n")
        };
        if policy.is_none_or(|policy| self.text.len() <= policy.byte_budget()) {
            if notice.is_empty() {
                return truncated;
            }
            return format!("{notice}{truncated}");
        }
        let tokens = original_tokens.unwrap_or_else(|| approx_token_count(&self.text));
        format!("Warning: truncated output (original token count: {tokens})\n{notice}\n{truncated}")
    }

    /// Skel's model-facing view: each line keeps only what follows its last
    /// carriage return, then long output keeps whole lines, one third from the
    /// head and two thirds from the tail, within `policy`'s byte budget.
    /// `full_output_path` names the file holding the whole collapsed text,
    /// when it was saved.
    pub(crate) fn render_for_skel(
        &self,
        policy: TruncationPolicy,
        full_output_path: Option<&str>,
    ) -> String {
        let text = collapse_carriage_returns(&self.text);
        let cut = truncate_lines_head_tail(&text, policy.byte_budget(), full_output_path);
        let cut = match first_error(&text, &cut) {
            // What follows from the first error is often all that the end of a log says.
            Some((number, line)) => {
                format!("{cut}\n[The first error is in what was cut, on line {number}: {line}]")
            }
            None => cut,
        };
        if self.omitted_bytes == 0 {
            return cut;
        }
        let marker = format_output_omission_marker(self.omitted_bytes);
        if cut.contains(&marker) {
            cut
        } else {
            format!("{marker}\n{cut}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use rand::Rng;
    use rand::SeedableRng;
    use rand::seq::IndexedRandom;

    /// The words are looked for first only to save time. So every line has to get the answer that the
    /// pattern alone would give it.
    #[test]
    fn the_first_error_is_the_one_that_the_pattern_finds() {
        const PARTS: [&str; 40] = [
            "error",
            "Error",
            "ERROR",
            "eRRor",
            "errors",
            "fatal",
            "Fatal",
            "fatal error",
            "FATAL",
            "panic",
            "PANIC",
            "panicked at",
            "exception",
            "Exception",
            "ValueError",
            "a.b.Error",
            "Traceback (most recent call last)",
            "FAIL",
            "FAILED",
            "fail",
            "not ok",
            "... FAILED",
            "thread 'main'",
            "[E0308]",
            "[12:03:01]",
            "src/a.rs:4:2:",
            "***",
            "*",
            ")",
            ":",
            "!",
            " in ",
            " at ",
            " ",
            "\t",
            "\u{17f}",
            "\u{212a}",
            "\u{e9}",
            "x",
            "1",
        ];
        let mut rng = rand::rngs::StdRng::seed_from_u64(5);
        let tells = TELLS.as_ref().expect("the pattern is right");
        let mut found = [0, 0];
        for _ in 0..30_000 {
            let parts = rng.random_range(1..7);
            let mut line: String = (0..parts)
                .filter_map(|_| PARTS.choose(&mut rng).copied())
                .collect();
            // A letter less, or in another case, is what a near miss looks like.
            if let Some((at, letter)) = line.char_indices().nth(rng.random_range(0..40)) {
                let other = match rng.random_range(0..3) {
                    0 => String::new(),
                    1 => letter.to_ascii_uppercase().to_string(),
                    _ => letter.to_ascii_lowercase().to_string(),
                };
                line.replace_range(at..at + letter.len_utf8(), &other);
            }
            let by_pattern = tells.is_match(&line);
            assert!(may_tell(&line) || !by_pattern, "{line:?}");
            let text = format!("nothing\n{line}\n");
            let shown = first_error(&text, "");
            assert_eq!(shown.map(|(at, _)| at), by_pattern.then_some(2), "{line:?}");
            found[usize::from(by_pattern)] += 1;
        }
        // Enough of each kind.
        assert!(found.iter().all(|own| *own > 1_000), "{found:?}");
    }

    #[test]
    fn the_first_error_is_kept_when_it_would_be_cut() {
        let noise = |from: usize| {
            (from..from + 200)
                .map(|n| format!("   Compiling crate-{n} v0.1.0\n"))
                .collect::<String>()
        };
        for error in [
            "error[E0308]: mismatched types",
            "src/main.c:4:2: error: expected ';'",
            "ValueError: no such thing",
            "thread 'main' (12) panicked at src/lib.rs:4:5:",
            "Traceback (most recent call last):",
            "test a::b ... FAILED",
            "[12:03:01] ERROR: it broke",
            "make: *** fatal: no",
        ] {
            let text = format!("{}{error}\n{}error: aborting\n", noise(0), noise(200));
            let shown = CapturedStream::from(text.as_str())
                .render_for_skel(TruncationPolicy::Bytes(2_000), None);
            assert!(
                shown.ends_with(&format!("on line 201: {error}]")),
                "{shown}"
            );
        }
        let quiet = format!(
            "{}0 errors, error_count = 0\nno error here\n{}",
            noise(0),
            noise(200)
        );
        for text in [
            quiet.as_str(),
            // It is shown already, at the head.
            &format!("error: first\n{}", noise(0)),
            "error: short",
        ] {
            let shown =
                CapturedStream::from(text).render_for_skel(TruncationPolicy::Bytes(2_000), None);
            assert_eq!(shown.matches("[The first error").count(), 0, "{shown}");
        }
    }
}
