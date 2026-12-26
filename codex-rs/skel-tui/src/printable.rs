//! A program's output, made safe to show at a terminal.

pub(crate) use skel_events::one_row;
pub(crate) use skel_events::printable;
pub(crate) use skel_events::unprintable;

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
}
