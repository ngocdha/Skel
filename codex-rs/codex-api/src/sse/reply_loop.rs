//! Ends a reply that writes the same thing over and over. A small model can fall into that, and
//! a server of one's own often has no limit of its own on a reply.

/// Bytes of one exact cycle that count as a loop. Someone may ask for text that repeats, so an
/// answer and the arguments of a call may go on for longer than a thought.
const THOUGHT: usize = 32 * 1024;
const ANSWER: usize = 256 * 1024;
/// The same character so many times in a row, other than a space or a line's end. A file can have a
/// long row of zeros, which an answer or a call may have to hold.
const ONE_IN_THOUGHT: usize = 1024;
const ONE_IN_ANSWER: usize = 32 * 1024;
/// A cycle has to come round so often within the limit.
const ROUNDS: usize = 4;

/// One kind of text in a reply.
struct Watch {
    limit: usize,
    /// Of one character.
    most: usize,
    /// The end of the text, a little more than the limit.
    tail: Vec<u8>,
    /// Bytes since the last look.
    new: usize,
    last: Option<char>,
    run: usize,
}

impl Watch {
    fn new(limit: usize, most: usize) -> Self {
        Self {
            limit,
            most,
            tail: Vec::new(),
            new: 0,
            last: None,
            run: 0,
        }
    }

    /// Takes more of the text. Whether it goes round in a circle.
    fn loops(&mut self, text: &str) -> bool {
        for c in text.chars() {
            self.run = match self.last == Some(c) {
                true => self.run + 1,
                false => 1,
            };
            self.last = Some(c);
            if self.run >= self.most && !c.is_whitespace() {
                return true;
            }
        }
        self.tail.extend_from_slice(text.as_bytes());
        self.new += text.len();
        // A look takes as long as the limit, so look only once a part of it is new.
        if self.tail.len() < self.limit || self.new < self.limit / 32 {
            return false;
        }
        self.new = 0;
        let extra = self.tail.len() - self.limit;
        self.tail.drain(..extra);
        shortest_period(&self.tail) <= self.limit / ROUNDS
    }
}

/// The length of the shortest piece that `text` consists of, over and over. The last one may be cut
/// off. It is the whole length where nothing repeats.
fn shortest_period(text: &[u8]) -> usize {
    // For each end, the longest start of the text that also stands there.
    let mut borders = vec![0usize; text.len()];
    let mut border = 0;
    for at in 1..text.len() {
        while border > 0 && text[at] != text[border] {
            border = borders[border - 1];
        }
        if text[at] == text[border] {
            border += 1;
        }
        borders[at] = border;
    }
    text.len() - border
}

/// The thought, the answer and the arguments of one reply.
pub(crate) struct ReplyLoop {
    thought: Watch,
    answer: Watch,
    arguments: Watch,
}

impl Default for ReplyLoop {
    fn default() -> Self {
        Self {
            thought: Watch::new(THOUGHT, ONE_IN_THOUGHT),
            answer: Watch::new(ANSWER, ONE_IN_ANSWER),
            arguments: Watch::new(ANSWER, ONE_IN_ANSWER),
        }
    }
}

impl ReplyLoop {
    pub(crate) const REASON: &str =
        "the model wrote the same text over and over, so its reply was stopped";

    pub(crate) fn thought(&mut self, text: &str) -> bool {
        self.thought.loops(text)
    }

    pub(crate) fn answer(&mut self, text: &str) -> bool {
        self.answer.loops(text)
    }

    pub(crate) fn arguments(&mut self, text: &str) -> bool {
        self.arguments.loops(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(limit: usize) -> Watch {
        let thinks = limit == THOUGHT;
        Watch::new(limit, if thinks { ONE_IN_THOUGHT } else { ONE_IN_ANSWER })
    }

    /// How many bytes of `piece`, over and over, are taken before it counts as a loop.
    fn until(limit: usize, piece: &str) -> Option<usize> {
        let mut watch = watch(limit);
        let mut taken = 0;
        while taken < 4 * limit {
            taken += piece.len();
            if watch.loops(piece) {
                return Some(taken);
            }
        }
        None
    }

    #[test]
    fn a_cycle_ends_the_reply_soon_after_the_limit() {
        for piece in ["ab", "Wait, let me check. ", "đi vòng vòng 🦀\n"] {
            let taken = until(THOUGHT, piece).expect("a loop");
            assert!((THOUGHT..THOUGHT * 11 / 10).contains(&taken), "{taken}");
        }
        // The cycle starts late in the text and at no round place.
        let mut watch = watch(THOUGHT);
        let before: String = (0..9_000).map(|n| format!("{n} ")).collect();
        assert!(!watch.loops(&before));
        assert!(!watch.loops(&"so on ".repeat(1_000)));
        assert!(watch.loops(&"so on ".repeat(6_000)));
    }

    #[test]
    fn text_that_only_resembles_itself_goes_on() {
        let mut watch = watch(THOUGHT);
        for n in 0..20_000 {
            assert!(!watch.loops(&format!("| row {n} | the same words |\n")));
        }
        // Too long a piece to have come round often enough.
        let piece: String = (0..3_000).map(|n| format!("{n},")).collect();
        assert!(piece.len() > THOUGHT / ROUNDS);
        assert_eq!(until(THOUGHT, &piece), None);
        // An answer may repeat a line for longer.
        assert!(until(ANSWER, "yes\n").expect("a loop") >= ANSWER);
    }

    #[test]
    fn one_character_counts_sooner_unless_it_is_blank() {
        assert_eq!(until(THOUGHT, "!"), Some(ONE_IN_THOUGHT));
        assert_eq!(until(ANSWER, "!"), Some(ONE_IN_ANSWER));
        assert_eq!(until(ANSWER, "ự"), Some(ONE_IN_ANSWER * "ự".len()));
        let mut watch = watch(ANSWER);
        assert!(!watch.loops(&" ".repeat(ONE_IN_ANSWER * 4)));
        assert!(!watch.loops(&"=".repeat(ONE_IN_ANSWER - 1)));
        assert!(!watch.loops("\n"));
        assert!(!watch.loops(&"=".repeat(ONE_IN_ANSWER - 1)));
    }

    #[test]
    fn the_period_is_the_shortest_one() {
        for (text, period) in [("aaaa", 1), ("abab", 2), ("ababa", 2), ("abcd", 4), ("aab", 3)] {
            assert_eq!(shortest_period(text.as_bytes()), period, "{text}");
        }
    }
}
