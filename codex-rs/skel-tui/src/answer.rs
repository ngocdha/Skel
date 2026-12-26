//! An answer as the model writes it. Once a later top-level block has begun, the blocks before
//! it are final, so they are printed into the scrollback for good; only the last one, still
//! growing, is drawn in the live area.

use crate::markdown;
use crate::mend;
use crate::pace::Pace;
use crate::text::Line;

#[derive(Default)]
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Answer {
    text: String,
    pace: Pace,
    /// The bytes of `text` shown, and of those the ones printed.
    shown: usize,
    printed: usize,
}

impl Answer {
    /// One of which the person saw this many bytes already, which are not written out again.
    pub(crate) fn seen(bytes: usize) -> Self {
        Self {
            pace: Pace::seen(bytes),
            ..Self::default()
        }
    }

    pub(crate) fn more(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// How many bytes of it are shown.
    pub(crate) fn shown(&self) -> usize {
        self.shown
    }

    /// More of its words shown: the Markdown of the blocks that became final, to print.
    pub(crate) fn frame(&mut self) -> Option<String> {
        self.shown = self.pace.step(&self.text);
        let growing = self.text.get(self.printed..self.shown)?;
        // A line not ended yet may still turn into something else.
        let whole = growing.rfind('\n').map_or("", |end| &growing[..=end]);
        let last = markdown::last_block(whole)?;
        let piece = whole[..last].to_string();
        self.printed += last;
        Some(piece)
    }

    /// The rows of the block still growing.
    pub(crate) fn live(&self, width: usize) -> Vec<Line> {
        let growing = self.text.get(self.printed..self.shown).unwrap_or_default();
        markdown::growing(&mend::mended(growing), width)
    }

    /// It ended as `said`: the Markdown left to print.
    pub(crate) fn end(self, said: &str) -> String {
        let printed = self.text.get(..self.printed).unwrap_or_default();
        match said.strip_prefix(printed) {
            Some(rest) => rest.to_string(),
            // Not the words that were written: what is printed stays, and all of it follows.
            None => said.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "First **words** here.\n\n- one\n- two\n\n```rust\nfn main() {}\n\nlet x;\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n    if x:\n        y\n\nThe end.";

    /// What Markdown would part in the middle, or take for something else.
    const DRAWN: &str = "The $x_i$ are\n$$\na\n- b\n= c^2\n$$\nas said.\n\n\\[\n\\frac{1}{2}\n\\]\n\n$$ is a PID.\n\n1. One:\n   $$y_1$$\n2. Two\n\n```mermaid\nflowchart LR\n  A --> B\n\n  B --> C\n```\n\nThe $end$.";

    fn plain(rows: Vec<Line>) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn the_pieces_printed_are_the_answer_whole() {
        let sizes = [1, 3, 7, 40].into_iter();
        for (size, text) in sizes.flat_map(|size| [(size, TEXT), (size, DRAWN)]) {
            let mut answer = Answer::default();
            let mut printed: Vec<String> = vec![];
            let mut print = |text: &str| {
                let rows = plain(markdown::render(text, 40));
                if !rows.is_empty() && !printed.is_empty() {
                    printed.push(String::new());
                }
                printed.extend(rows);
            };
            let chars: Vec<char> = text.chars().collect();
            for piece in chars.chunks(size) {
                answer.more(&piece.iter().collect::<String>());
                if let Some(piece) = answer.frame() {
                    print(&piece);
                }
                let _ = answer.live(40);
            }
            print(&answer.end(text));
            assert_eq!(printed, plain(markdown::render(text, 40)), "by {size}");
        }
    }

    #[test]
    fn other_words_at_the_end_are_all_shown() {
        let mut answer = Answer::default();
        answer.more("One.\n\nTwo.\n\nThree");
        while answer.frame().is_none() {}
        assert_eq!(answer.end("Something else."), "Something else.");
    }
}
