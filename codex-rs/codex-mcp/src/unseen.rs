//! Characters that draw nothing. Emoji and some scripts need a few of them: joiners, and what picks how
//! an emoji is drawn. `skel_events::printable` lets those through wherever they are. In what a person
//! approves, and in what a skill or a server then says to the model, one stays only after a character
//! that uses it. Anywhere else, as in a row of them, it can hold words that nobody saw. So can all
//! others, and the empty cell of Braille, which passes for a space.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::Captures;
use regex::Regex;

/// Those that are used, each with what uses it, and as `unused` every other one.
#[expect(clippy::unwrap_used, reason = "the pattern never changes")]
static UNSEEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        # An emoji, with how it is drawn or a skin tone, and others that are joined to it.
        \p{Extended_Pictographic} [\u{fe0e}\u{fe0f}\p{Emoji_Modifier}]?
            (?: \u{200d} \p{Extended_Pictographic} [\u{fe0e}\u{fe0f}\p{Emoji_Modifier}]? )*
        # A keycap.
        | [0-9\#*] \u{fe0f} \u{20e3}
        # A letter, or a mark on one, of a script where a joiner changes the shape of those beside it.
        | [ [\p{scx=Arabic} \p{scx=Syriac} \p{scx=Mandaic} \p{scx=Nko} \p{scx=Adlam}
             \p{scx=Hanifi_Rohingya} \p{scx=Mongolian} \p{scx=Phags_Pa}
             \p{scx=Devanagari} \p{scx=Bengali} \p{scx=Gurmukhi} \p{scx=Gujarati} \p{scx=Oriya}
             \p{scx=Tamil} \p{scx=Telugu} \p{scx=Kannada} \p{scx=Malayalam} \p{scx=Sinhala}
             \p{scx=Khmer} \p{scx=Myanmar} \p{scx=Balinese} \p{scx=Javanese}]
            && [\p{L}\p{M}] -- \p{Default_Ignorable_Code_Point} ] [\u{200c}\u{200d}]
        | (?<unused> [\p{Default_Ignorable_Code_Point}\u{2800}] )",
    )
    .unwrap()
});

fn replaced<'a>(text: &'a str, other: impl Fn(&str) -> String) -> Cow<'a, str> {
    UNSEEN.replace_all(text, |own: &Captures<'_>| match own.name("unused") {
        Some(unused) => other(unused.as_str()),
        None => own[0].to_string(),
    })
}

/// `text` with the number of each that nothing uses in its place, as `printable` writes it.
pub fn written_out(text: &str) -> Cow<'_, str> {
    replaced(text, |unused| unused.escape_unicode().to_string())
}

/// `text` without them.
pub fn left_out(text: &str) -> Cow<'_, str> {
    replaced(text, |_| String::new())
}

/// The number of the first of them in `text`.
pub fn first(text: &str) -> Option<String> {
    let mut all = UNSEEN.captures_iter(text);
    let unused = all.find_map(|own| own.name("unused"))?;
    Some(unused.as_str().escape_unicode().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_stays_where_the_character_before_it_uses_it() {
        for text in [
            // A heart, an arrow drawn as text, two keycaps, a family, and one with a skin tone.
            "\u{2764}\u{fe0f} \u{21a9}\u{fe0e} 1\u{fe0f}\u{20e3} #\u{fe0f}\u{20e3}",
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}, \u{1f469}\u{1f3fd}\u{200d}\u{1f4bb}",
            // A heart on fire, a rainbow flag, and someone who runs to the right.
            "\u{2764}\u{fe0f}\u{200d}\u{1f525}\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}",
            "\u{1f3c3}\u{1f3fd}\u{200d}\u{2640}\u{fe0f}\u{200d}\u{27a1}\u{fe0f}",
            // Persian, also after a vowel sign, and a letter that is joined to nothing.
            "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}",
            "\u{628}\u{650}\u{200c}\u{62e} \u{647}\u{200d}",
            // Hindi, Bengali with the joiner before the mark, Sinhala, and the end of a word in Malayalam.
            "\u{915}\u{94d}\u{200d}\u{937} \u{915}\u{94d}\u{200c}\u{937}",
            "\u{9b0}\u{200d}\u{9cd}\u{9af} \u{dc1}\u{dca}\u{200d}\u{dbb}\u{dd3}",
            "\u{d05}\u{d35}\u{d28}\u{d4d}\u{200d}.",
        ] {
            assert_eq!(written_out(text), text);
            assert_eq!(left_out(text), text);
            assert_eq!(first(text), None);
        }
    }

    #[test]
    fn anywhere_else_it_is_a_number() {
        for (text, shown, bare) in [
            ("a\u{200d}b", r"a\u{200d}b", "ab"),
            ("\u{200c}a", r"\u{200c}a", "a"),
            ("a\u{fe0f} 1\u{fe0f}2", r"a\u{fe0f} 1\u{fe0f}2", "a 12"),
            ("\u{2800}", r"\u{2800}", ""),
            // Nothing uses any other, also one that `printable` does not know.
            ("a\u{200b}\u{e0041}", r"a\u{200b}\u{e0041}", "a"),
            ("\u{1d173}\u{e01f0}", r"\u{1d173}\u{e01f0}", ""),
            // One at a time.
            (
                "\u{2764}\u{fe0f}\u{fe0e}\u{fe0f}",
                "\u{2764}\u{fe0f}\\u{fe0e}\\u{fe0f}",
                "\u{2764}\u{fe0f}",
            ),
            (
                "\u{6cc}\u{200c}\u{200d}\u{62e}",
                "\u{6cc}\u{200c}\\u{200d}\u{62e}",
                "\u{6cc}\u{200c}\u{62e}",
            ),
            // An emoji is joined to another one alone, and by one of the two joiners.
            (
                "\u{1f468}\u{200d}a\u{1f468}\u{200c}\u{1f469}",
                "\u{1f468}\\u{200d}a\u{1f468}\\u{200c}\u{1f469}",
                "\u{1f468}a\u{1f468}\u{1f469}",
            ),
            // A mark that draws nothing itself uses nothing: here one of Mongolian, and one of Khmer.
            (
                "\u{1820}\u{180b}\u{200d} \u{17b4}\u{200c}",
                "\u{1820}\\u{180b}\\u{200d} \\u{17b4}\\u{200c}",
                "\u{1820} ",
            ),
            // What picks how an emoji is drawn does nothing to a letter.
            ("\u{6cc}\u{fe0f}", "\u{6cc}\\u{fe0f}", "\u{6cc}"),
        ] {
            assert_eq!(written_out(text), shown);
            assert_eq!(left_out(text), bare);
            assert!(shown.contains(&first(text).unwrap()), "{text:?}");
        }
    }
}
