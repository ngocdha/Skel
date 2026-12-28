//! What a local server writes to its standard error, for whoever looks for why it failed. It can
//! write without end, and without a line's end.

use std::io;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;

use tokio::io::AsyncBufRead;
use tokio::io::AsyncBufReadExt as _;
use tokio::sync::watch;

/// The bytes that are kept, from the end.
const MOST_KEPT: usize = 2_000;
/// A line that is longer comes in parts.
const LONGEST_LINE: usize = 8_000;
/// How long its last words are waited for once a server failed.
const LAST_WORDS: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct Printed {
    kept: Mutex<String>,
    /// The readers that still wait for more.
    readers: watch::Sender<usize>,
}

/// Counts as a reader until it is dropped.
pub(crate) struct Reader<'a>(&'a Printed);

impl Drop for Reader<'_> {
    fn drop(&mut self) {
        self.0.readers.send_modify(|readers| *readers -= 1);
    }
}

impl Printed {
    /// Begins with nothing, for a process that takes the place of another one.
    pub(crate) fn reader(&self) -> Reader<'_> {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.readers.send_modify(|readers| *readers += 1);
        Reader(self)
    }

    pub(crate) fn line(&self, line: &str) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.push_str(line);
        kept.push('\n');
        let mut over = kept.len().saturating_sub(MOST_KEPT);
        while !kept.is_char_boundary(over) {
            over += 1;
        }
        kept.drain(..over);
    }

    /// The end of it, once the server had time for its last words.
    pub(crate) async fn end(&self) -> String {
        let mut readers = self.readers.subscribe();
        let done = readers.wait_for(|readers| *readers == 0);
        let _ = tokio::time::timeout(LAST_WORDS, done).await;
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.trim_end().to_string()
    }
}

/// Reads on until `line` is whole or too long, and says whether it is: at the end nothing is. What
/// was read before it was cancelled is in `line`.
pub(crate) async fn next_line(
    reader: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> io::Result<bool> {
    loop {
        let more = reader.fill_buf().await?;
        if more.is_empty() {
            return Ok(!line.is_empty());
        }
        let end = more.iter().position(|byte| *byte == b'\n');
        let own = end.unwrap_or(more.len()).min(LONGEST_LINE - line.len());
        line.extend_from_slice(&more[..own]);
        let whole = end == Some(own);
        reader.consume(own + usize::from(whole));
        if whole || line.len() == LONGEST_LINE {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[tokio::test]
    async fn a_line_without_an_end_comes_in_parts_and_only_the_last_of_all_is_kept() {
        let long = "é".repeat(LONGEST_LINE);
        let text = format!("one\n\ntwo\r\n{long}\nlast");
        let printed = Printed::default();
        let (mut reader, mut line) = (text.as_bytes(), vec![]);
        let mut sizes = vec![];
        while next_line(&mut reader, &mut line).await.unwrap() {
            sizes.push(line.len());
            printed.line(&String::from_utf8_lossy(&line));
            line.clear();
        }
        // An empty line in the middle is one, and what has no line's end at the end is too.
        assert_eq!(sizes, [3, 0, 4, LONGEST_LINE, LONGEST_LINE, 4]);
        let end = printed.end().await;
        assert!(end.len() <= MOST_KEPT && end.ends_with("é\nlast"), "{end}");
        assert!(end.starts_with('é'));
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_words_are_waited_for_but_not_forever() {
        let printed = Printed::default();
        let reader = printed.reader();
        let (end, ()) = tokio::join!(printed.end(), async {
            tokio::time::sleep(LAST_WORDS / 2).await;
            printed.line("why");
            drop(reader);
        });
        assert_eq!(end, "why");
        let _stays = printed.reader();
        assert_eq!(printed.end().await, "");
    }
}
