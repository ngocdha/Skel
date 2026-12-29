//! What a command printed, as it stands beside the session: its text, without the codes of a
//! terminal. The feed keeps the output, and of a long one only the end. Here is no more than that
//! and what came since it was opened, up to a limit.

use rune_kit::AnsiLog;
use skel_events::unprintable;

/// The most lines that are kept, and the most bytes. Both are the end of what was printed.
const LINES: usize = 20_000;
const MOST: usize = 4 << 20;
/// How many characters are drawn as one line. A longer one goes on in the next, since all of a line
/// is drawn at once.
const LONG: usize = 2_000;

/// What stands where something is missing.
const CUT: &str = "…\n";

pub struct Output {
    pub log: AnsiLog,
    /// How many bytes of a command that runs are in it, or were before it became too much.
    had: usize,
    /// The bytes that it has now, and the characters of its last line.
    holds: usize,
    line: usize,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            log: AnsiLog::with_max_lines(LINES),
            had: 0,
            holds: 0,
            line: 0,
        }
    }
}

impl Output {
    /// Takes what came since the last time from a command that runs: it printed `count` bytes, and
    /// `end` is the end of them. Whether that is anything.
    pub fn grows(&mut self, count: usize, end: &str) -> bool {
        let new = count.saturating_sub(self.had);
        if new == 0 {
            return false;
        }
        self.had = count;
        let missing = new > end.len();
        if self.holds + new.min(end.len()) > MOST {
            self.clear();
            self.push(CUT);
            self.push(end);
        } else if missing {
            self.push(CUT);
            self.push(end);
        } else {
            self.push(&end[end.len() - new..]);
        }
        true
    }

    /// The command is over, and this is all of it that is kept.
    pub fn is(&mut self, text: &str) {
        self.clear();
        if text.len() > MOST {
            self.push(CUT);
        }
        let from = text.ceil_char_boundary(text.len().saturating_sub(MOST));
        self.push(&text[from..]);
        self.log.finish();
    }

    fn clear(&mut self) {
        self.log.clear();
        (self.holds, self.line) = (0, 0);
    }

    fn push(&mut self, text: &str) {
        let mut out = String::with_capacity(text.len());
        for own in text.chars() {
            // Where there is a space, so that no code is taken apart. It has to end at some time.
            if self.line > LONG && own == ' ' || self.line > 2 * LONG {
                out.push('\n');
                self.line = 0;
            }
            match own {
                '\n' | '\r' => self.line = 0,
                _ => self.line += 1,
            }
            // The log knows what these do, and draws none of them. What hides text is shown.
            match matches!(own, '\n' | '\r' | '\t' | '\x1b' | '\x07') || !unprintable(own) {
                true => out.push(own),
                false => out.push_str(&own.escape_unicode().to_string()),
            }
        }
        self.holds += text.len();
        self.log.push(&out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(own: &Output) -> String {
        own.log.plain_text()
    }

    #[test]
    fn it_grows_with_the_command_and_has_no_code_in_it() {
        let mut own = Output::default();
        // In pieces that end within a code and within a line.
        let all =
            "\x1b[32mok\x1b[0m one\r\n\x1b]0;title\x07two\n 10%\r\x1b[K 50%\r\x1b[Kdone\u{202e}\n";
        let mut had = 0;
        for at in [3, 7, 12, 25, all.len()] {
            let at = all.ceil_char_boundary(at);
            assert!(own.grows(at, &all[..at]), "{at} after {had}");
            assert!(!own.grows(at, &all[..at]));
            had = at;
        }
        assert_eq!(text(&own), "ok one\ntwo\ndone\\u{202e}\n");
    }

    #[test]
    fn what_is_missing_between_is_told() {
        let mut own = Output::default();
        own.grows(4, "one\n");
        // More came than the feed keeps.
        own.grows(1_000, "nine\nten\n");
        assert_eq!(text(&own), "one\n…\nnine\nten\n");
        // The first that is seen of it can be the end of much.
        let mut own = Output::default();
        own.grows(1_000, "ten\n");
        assert_eq!(text(&own), "…\nten\n");
    }

    #[test]
    fn it_never_holds_more_than_its_limit() {
        let mut own = Output::default();
        let piece = "word ".repeat(10_000);
        for at in 1..200 {
            own.grows(at * piece.len(), &piece);
            assert!(own.holds <= MOST);
        }
        assert!(text(&own).len() <= MOST + own.log.line_count());
        // No line is so long that drawing it takes long.
        let longest = own.log.lines().map(|line| line.text().len()).max();
        assert!(longest.unwrap() <= LONG + "word ".len(), "{longest:?}");
        let mut own = Output::default();
        own.is(&"x".repeat(MOST + 10));
        assert!(text(&own).starts_with("…\nx"));
        let longest = own.log.lines().map(|line| line.text().len()).max();
        assert!(longest.unwrap() <= 2 * LONG + 1, "{longest:?}");
        own.is(&"y\n".repeat(LINES + 10));
        assert_eq!(own.log.line_count(), LINES);
        assert!(!text(&own).contains('x'));
    }
}
