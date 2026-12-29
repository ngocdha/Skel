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
pub fn unprintable(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{fe00}'..='\u{fe0d}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{3164}' | '\u{ffa0}'
            | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}'
            | '\u{e0100}'..='\u{e01ef}')
}

/// [`printable`] on one row: a line's end or a tab is a space.
pub fn one_row(text: &str) -> String {
    printable(&text.replace(['\n', '\t'], " "))
}

#[cfg(test)]
mod tests {
    use super::*;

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
