//! Code coloured by what most languages share: comments, strings, numbers and keywords, a line
//! at a time. No grammar is loaded, so a language it does not know still reads. Only a comment that goes on
//! over lines is remembered from one to the next.

use std::path::Path;

use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::text::Style;

const KEYWORDS: &[&str] = &[
    "abstract",
    "and",
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "default",
    "defer",
    "del",
    "do",
    "done",
    "elif",
    "else",
    "elsif",
    "end",
    "enum",
    "esac",
    "except",
    "export",
    "extends",
    "extern",
    "fi",
    "final",
    "finally",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "go",
    "if",
    "impl",
    "implements",
    "import",
    "in",
    "interface",
    "is",
    "lambda",
    "let",
    "loop",
    "match",
    "mod",
    "module",
    "move",
    "mut",
    "new",
    "nil",
    "none",
    "not",
    "null",
    "or",
    "package",
    "pass",
    "private",
    "protected",
    "pub",
    "public",
    "raise",
    "ref",
    "return",
    "select",
    "self",
    "static",
    "struct",
    "super",
    "switch",
    "then",
    "this",
    "throw",
    "trait",
    "true",
    "false",
    "try",
    "type",
    "union",
    "unless",
    "unsafe",
    "until",
    "use",
    "using",
    "var",
    "void",
    "where",
    "while",
    "with",
    "yield",
    "None",
    "True",
    "False",
    "Self",
];

/// Languages where `#` begins a comment.
const HASH: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "shell",
    "console",
    "fish",
    "py",
    "python",
    "rb",
    "ruby",
    "toml",
    "yaml",
    "yml",
    "make",
    "makefile",
    "dockerfile",
    "perl",
    "r",
    "conf",
    "ini",
    "nix",
    "elixir",
];
/// Languages where `//` does.
const SLASHES: &[&str] = &[
    "rust",
    "rs",
    "c",
    "h",
    "cpp",
    "cc",
    "java",
    "js",
    "jsx",
    "ts",
    "tsx",
    "javascript",
    "typescript",
    "go",
    "swift",
    "kotlin",
    "kt",
    "scala",
    "php",
    "cs",
    "csharp",
    "zig",
    "dart",
    "jsonc",
    "scss",
];
const DASHES: &[&str] = &["sql", "lua", "haskell", "hs", "ada"];
/// Text with no code in it.
const PLAIN: &[&str] = &[
    "", "text", "txt", "plain", "output", "log", "tree", "md", "markdown",
];

/// The language of the file at `path` by its name, when it is known here. Words of prose or of
/// data must not be taken for keywords.
pub(crate) fn of_file(path: &Path) -> &'static str {
    let ending = path.extension().or(path.file_name()).unwrap_or_default();
    let ending = ending.to_string_lossy().to_ascii_lowercase();
    let mut known = HASH.iter().chain(SLASHES).chain(DASHES);
    known.find(|known| **known == ending).copied().unwrap_or("")
}

/// `line`, coloured as `language`.
pub(crate) fn line(line: &str, language: &str) -> Line {
    next_line(line, language, &mut false)
}

/// The same for a line under others: whether it begins inside a `/* … */`, and then whether it ends in one.
pub(crate) fn next_line(line: &str, language: &str, commented: &mut bool) -> Line {
    let language = language.to_ascii_lowercase();
    let language = language.as_str();
    if language == "diff" || language == "patch" {
        return Line::styled(line, changed(line));
    }
    if PLAIN.contains(&language) {
        return Line::from(line);
    }
    let comment = if HASH.contains(&language) {
        "#"
    } else if SLASHES.contains(&language) {
        "//"
    } else if DASHES.contains(&language) {
        "--"
    } else {
        ""
    };
    let mut spans: Vec<Span> = vec![];
    let mut push = |text: &str, look: Style| match spans.last_mut() {
        Some(last) if last.style == look => last.content.push_str(text),
        _ => spans.push(Span::styled(text, look)),
    };
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let blocks = comment == "//" || language == "css";
    let quiet = style::dim().patch(style::italic());
    let mut rest = line;
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        // Not in `/\/*$/`, where the slash is one of a pattern's own.
        if blocks && (*commented || (rest.starts_with("/*") && before != '\\')) {
            let from = if *commented { 0 } else { "/*".len() };
            let end = rest[from..].find("*/").map(|at| from + at + "*/".len());
            *commented = end.is_none();
            let (own, after) = rest.split_at(end.unwrap_or(rest.len()));
            push(own, quiet);
            before = ' ';
            rest = after;
            continue;
        }
        // `#` begins a comment only as a word's start: `$#` and `a#b` do not.
        if !comment.is_empty()
            && rest.starts_with(comment)
            && (comment != "#" || before.is_whitespace())
        {
            push(rest, quiet);
            break;
        }
        let (taken, look) = if matches!(c, '"' | '`') || (c == '\'' && !word(before)) {
            match string(rest, c) {
                Some(end) => (end, style::code()),
                None => (c.len_utf8(), Style::new()),
            }
        } else if word(c) {
            let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
            let look = if KEYWORDS.contains(&&rest[..end]) {
                style::bold()
            } else {
                Style::new()
            };
            (end, look)
        } else {
            (c.len_utf8(), Style::new())
        };
        let (text, after) = rest.split_at(taken);
        push(text, look);
        before = text.chars().last().unwrap_or(' ');
        rest = after;
    }
    Line::from(spans)
}

/// Where the string `quote` opens at the start of `text` ends; `None` when this line does not
/// close it.
fn string(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return Some(at + c.len_utf8()),
            _ => {}
        }
    }
    None
}

/// What a line of a diff is drawn in.
fn changed(line: &str) -> Style {
    match line.as_bytes().first() {
        Some(b'@') => style::dim(),
        Some(b'+') => style::done(),
        Some(b'-') => style::failed(),
        _ => Style::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coloured(text: &str, language: &str) -> Vec<(String, Style)> {
        let line = line(text, language);
        assert_eq!(line.plain(), text);
        let spans = line.spans.into_iter();
        spans
            .filter(|span| span.style != Style::new())
            .map(|span| (span.content, span.style))
            .collect()
    }

    #[test]
    fn comments_strings_and_keywords_stand_out() {
        assert_eq!(
            coloured(r#"let x = f("a\"b", 42); // é"#, "rust"),
            [
                ("let".into(), style::bold()),
                (r#""a\"b""#.into(), style::code()),
                ("// é".into(), style::dim().patch(style::italic())),
            ]
        );
        assert_eq!(coloured("echo $# it's 'é'", "sh").len(), 1);
        assert!(coloured("if 1", "text").is_empty());
    }

    #[test]
    fn a_comment_goes_on_until_it_is_closed() {
        let quiet = style::dim().patch(style::italic());
        let mut commented = false;
        let mut next = |text: &str| {
            let line = next_line(text, "rust", &mut commented);
            assert_eq!(line.plain(), text);
            let spans = line.spans.into_iter().filter(|span| span.style == quiet);
            let quiet: Vec<String> = spans.map(|span| span.content).collect();
            (quiet.join("|"), commented)
        };
        assert_eq!(next("let a; /* if é"), ("/* if é".into(), true));
        assert_eq!(next("while \"b\""), ("while \"b\"".into(), true));
        assert_eq!(
            next("c */ let d; /*e*/ // f"),
            ("c */|/*e*/|// f".into(), false)
        );
        assert_eq!(next("let g = a / b * c;"), (String::new(), false));
        assert_eq!(next(r"s.replace(/\/*$/, 0)"), (String::new(), false));
        // `/*/` does not close what it opens, and a shell's path is no comment.
        assert_eq!(next("/*/ h"), ("/*/ h".into(), true));
        assert!(coloured("ls /tmp/*", "sh").is_empty());
    }

    #[test]
    fn a_file_is_known_by_its_ending() {
        let of = |path: &str| of_file(Path::new(path));
        assert_eq!(
            [of("a/b.RS"), of("Makefile"), of("x.py")],
            ["rs", "makefile", "py"]
        );
        assert_eq!([of("notes.md"), of("Cargo.lock"), of("")], ["", "", ""]);
    }
}
