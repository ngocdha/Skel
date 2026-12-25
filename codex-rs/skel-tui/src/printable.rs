//! Text from the model, a tool or a server, made safe to show at a terminal.

/// Escape what could drive the terminal or hide text: control characters
/// other than newline and tab, and invisible format characters such as bidi
/// overrides, zero-width characters and tags. JSON and `Debug` leave the
/// format characters as they are.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\n' && c != '\t' && unprintable(c) {
            out.push_str(&format!("\\u{{{:x}}}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether `c` could drive the terminal or hide text.
pub(crate) fn unprintable(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{fe00}'..='\u{fe0d}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{3164}' | '\u{ffa0}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}')
}

/// [`printable`] on one row: a line's end or a tab is a space.
pub(crate) fn one_row(text: &str) -> String {
    printable(&text.replace(['\n', '\t'], " "))
}

/// A row of a program's output as a terminal would leave it: colours gone, a line redrawn with
/// carriage returns as it ended, tabs run out to columns, and the rest [`printable`].
pub(crate) fn output_row(row: &str) -> String {
    let row = uncoloured(row.trim_end_matches('\r'));
    let row = row.rsplit('\r').next().unwrap_or_default();
    printable(&crate::wrap::untabbed(row.trim_end()))
}

/// `text` without its CSI sequences (`ESC [ … letter`): colours and cursor moves, which say
/// nothing once the row is still. Any other escape is left for [`printable`] to show.
fn uncoloured(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let end = after.find(|c: char| ('@'..='~').contains(&c));
        let whole = end.filter(|end| after[..*end].chars().all(|c| (' '..='?').contains(&c)));
        match whole {
            Some(end) => rest = &after[end + 1..],
            None => {
                out.push_str("\x1b[");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_reads_as_the_terminal_would_leave_it() {
        assert_eq!(output_row("\x1b[1;32mok\x1b[0m\tx\r"), "ok  x");
        assert_eq!(output_row("10%\r50%\r100%"), "100%");
        assert_eq!(
            output_row("a\x1b]52;c;eA==\x07"),
            "a\\u{1b}]52;c;eA==\\u{7}"
        );
        assert_eq!(output_row("cut \x1b[3"), "cut \\u{1b}[3");
        assert_eq!(output_row("\x1b[é"), "\\u{1b}[é");
    }

    #[test]
    fn what_draws_as_nothing_is_shown_by_its_number() {
        for hides in [
            '\u{3164}',
            '\u{115f}',
            '\u{ffa0}',
            '\u{180b}',
            '\u{fe01}',
            '\u{e0100}',
            '\u{202e}',
        ] {
            assert!(
                printable(&format!("a{hides}b")).contains("\\u{"),
                "{hides:?}"
            );
        }
        // Emoji and joined scripts need these.
        assert_eq!(printable("✔\u{fe0f} a\u{200d}b"), "✔\u{fe0f} a\u{200d}b");
    }
}
