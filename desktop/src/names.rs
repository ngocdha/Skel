//! Which words of an answer name a file of the session's folder, and which lines of it they mean.
//! It looks into the list of files that `@` has too, and never at the disk: it is asked while a
//! frame is drawn.

use std::hash::DefaultHasher;
use std::hash::Hash as _;
use std::hash::Hasher as _;
use std::path::Path;

use crate::tree;

/// The first and the last line that are meant, counted from one.
pub type Lines = (u32, u32);

/// So many files with one name are looked through for the end of a path, and no more.
const SAME: usize = 2_000;
/// So many pieces of code are looked up in one answer. It is done before a frame is drawn.
pub const CODES: usize = 500;

/// The files of a folder, to be found by their names.
#[derive(Default)]
pub struct Names {
    /// Their paths from the folder, sorted by the last part of each.
    files: Vec<String>,
    /// The same in the order of the tree.
    tree: Vec<String>,
    /// Another list has another one.
    version: u64,
}

fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

impl Names {
    /// Those in `list`, where a folder ends in a `/` and is none.
    pub fn new(list: &[String]) -> Self {
        let files = list.iter().filter(|own| !own.ends_with('/'));
        let mut files: Vec<String> = files.cloned().collect();
        files.sort_by(|a, b| last(a).cmp(last(b)).then_with(|| a.cmp(b)));
        let mut hash = DefaultHasher::new();
        files.hash(&mut hash);
        Self {
            files,
            tree: tree::sorted(list),
            version: hash.finish(),
        }
    }

    pub fn tree(&self) -> &[String] {
        &self.tree
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// The file that `word` names, by its path from `folder`, and the lines behind the name.
    pub fn find(&self, word: &str, folder: &Path) -> Option<(&str, Option<Lines>)> {
        if let Some(own) = self.file(word, folder) {
            return Some((own, None));
        }
        let (name, lines) = lines(word)?;
        Some((self.file(name, folder)?, Some(lines)))
    }

    fn file(&self, word: &str, folder: &Path) -> Option<&str> {
        let path = match word.starts_with('/') {
            true => Path::new(word).strip_prefix(folder).ok()?.to_str()?,
            false => word.strip_prefix("./").unwrap_or(word),
        };
        let name = last(path);
        let from = self.files.partition_point(|own| last(own) < name);
        let all = &self.files[from..];
        let all = &all[..all.partition_point(|own| last(own) == name)];
        if let Ok(at) = all.binary_search_by(|own| own.as_str().cmp(path)) {
            return Some(&all[at]);
        }
        // The end of a path is enough where one file alone has it. A plain word is no path.
        if word.starts_with('/') || !path.contains(['/', '.']) || all.len() > SAME {
            return None;
        }
        let all = all.iter().map(String::as_str);
        let ends = |own: &&str| {
            let before = own.strip_suffix(path);
            before.is_some_and(|before| before.ends_with('/'))
        };
        let mut all = all.filter(ends);
        let own = all.next()?;
        all.next().is_none().then_some(own)
    }
}

/// A name and the lines behind it: `a.rs:12`, with a column as in `a.rs:12:5`, `a.rs:2-4`,
/// `a.rs#2-4` as in a message, or `a.rs#L2-L4`.
pub fn lines(word: &str) -> Option<(&str, Lines)> {
    let named = |name: &'_ str| !name.is_empty();
    if let Some((name, own)) = word.rsplit_once('#')
        && let Some(lines) = range(own)
    {
        return named(name).then_some((name, lines));
    }
    let (name, own) = word.rsplit_once(':')?;
    if let Some((before, line)) = name.rsplit_once(':')
        && number(own).is_some()
        && let Some(lines) = range(line)
    {
        return named(before).then_some((before, lines));
    }
    let lines = range(own)?;
    named(name).then_some((name, lines))
}

fn number(text: &str) -> Option<u32> {
    let text = text.strip_prefix(['L', 'l']).unwrap_or(text);
    // The parser takes a sign too.
    let digits = text.bytes().all(|own| own.is_ascii_digit());
    text.parse().ok().filter(|own| digits && *own > 0)
}

fn range(text: &str) -> Option<Lines> {
    let (from, to) = text.split_once('-').unwrap_or((text, text));
    let (from, to) = (number(from)?, number(to)?);
    Some((from.min(to), from.max(to)))
}

/// The code between single backticks in `text`, which is Markdown, but none of its blocks.
pub fn codes(text: &str) -> impl Iterator<Item = &str> {
    let mut fenced = false;
    let lines = text.lines().filter(move |line| {
        let line = line.trim_start();
        let fence = line.starts_with("```") || line.starts_with("~~~");
        fenced ^= fence;
        !fence && !fenced
    });
    lines.flat_map(|line| {
        // Every other part is between two of them, unless nothing closes the last.
        let count = line.matches('`').count() / 2;
        line.split('`')
            .skip(1)
            .step_by(2)
            .take(count)
            .map(str::trim)
    })
}

/// What a link in an answer names in the folder, and the lines. `None` for an address and for what
/// another program would have to open.
pub fn linked(url: &str) -> Option<(String, Option<Lines>)> {
    let file = url
        .get(..7)
        .is_some_and(|own| own.eq_ignore_ascii_case("file://"));
    let own = match file {
        true => url[7..].strip_prefix("localhost").unwrap_or(&url[7..]),
        false if has_scheme(url) || url.starts_with("//") => return None,
        false => url,
    };
    let (path, part) = own.split_once('#').unwrap_or((own, ""));
    let path = decoded(path);
    let (path, behind) = match lines(&path) {
        Some((name, lines)) => (name.to_owned(), Some(lines)),
        None => (path, None),
    };
    (!path.is_empty()).then(|| (path, range(part).or(behind)))
}

/// Whether `url` begins as an address does: `mailto:`, and not `a.rs:12`.
fn has_scheme(url: &str) -> bool {
    let Some((name, rest)) = url.split_once(':') else {
        return false;
    };
    let plain = |own: char| own.is_ascii_alphanumeric() || "+.-".contains(own);
    name.starts_with(|own: char| own.is_ascii_alphabetic())
        && name.chars().all(plain)
        && !rest.starts_with(|own: char| own.is_ascii_digit())
}

/// `text` with its `%20` as what they stand for. One that is wrong stays as it is written.
fn decoded(text: &str) -> String {
    let mut out = vec![];
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.extend_from_slice(&rest.as_bytes()[..at]);
        let code = rest.get(at + 1..at + 3);
        let code = code.filter(|own| own.bytes().all(|own| own.is_ascii_hexdigit()));
        match code.and_then(|own| u8::from_str_radix(own, 16).ok()) {
            Some(own) => {
                out.push(own);
                rest = &rest[at + 3..];
            }
            None => {
                out.push(b'%');
                rest = &rest[at + 1..];
            }
        }
    }
    out.extend_from_slice(rest.as_bytes());
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Names {
        let list = [
            "Cargo.toml",
            "Makefile",
            "desktop/Cargo.toml",
            "scripts/build",
            "src/a#1.rs",
            "src/app.rs",
            "src/view/mod.rs",
            "tui/mod.rs",
            "src/",
        ];
        Names::new(&list.map(str::to_owned))
    }

    #[test]
    fn a_word_names_a_file_and_its_lines() {
        let names = names();
        for (word, found) in [
            ("src/app.rs", Some(("src/app.rs", None))),
            ("./src/app.rs:12", Some(("src/app.rs", Some((12, 12))))),
            ("/w/src/app.rs:12:5", Some(("src/app.rs", Some((12, 12))))),
            ("app.rs:7-3", Some(("src/app.rs", Some((3, 7))))),
            ("app.rs#2-4", Some(("src/app.rs", Some((2, 4))))),
            ("app.rs#L2-L4", Some(("src/app.rs", Some((2, 4))))),
            ("view/mod.rs", Some(("src/view/mod.rs", None))),
            // The one that is written whole comes before others that end so.
            ("Cargo.toml", Some(("Cargo.toml", None))),
            ("src/a#1.rs", Some(("src/a#1.rs", None))),
            ("Makefile", Some(("Makefile", None))),
            // It could be either, a word that is meant as such, a folder, or no file of this one.
            ("mod.rs", None),
            ("build", None),
            ("src", None),
            ("src/", None),
            ("/other/src/app.rs", None),
            ("/w/app.rs", None),
            ("../src/app.rs", None),
            ("app.rs:0", None),
            ("app.rs:+3", None),
            ("app.rs:99999999999", None),
            ("p.rs", None),
            (":12", None),
            ("", None),
        ] {
            assert_eq!(names.find(word, Path::new("/w")), found, "{word}");
        }
        assert_eq!(Names::default().find("a.rs", Path::new("/w")), None);
    }

    #[test]
    fn an_answer_cannot_make_the_window_look_for_long() {
        let list: Vec<String> = (0..50_000).map(|at| format!("d{at}/mod.rs")).collect();
        let names = Names::new(&list);
        let folder = Path::new("/w");
        let start = std::time::Instant::now();
        for _ in 0..CODES {
            assert_eq!(names.find("x/mod.rs", folder), None);
            assert_eq!(
                names.find("d49999/mod.rs", folder),
                Some(("d49999/mod.rs", None))
            );
        }
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn another_list_has_another_version() {
        let list = |own: &[&str]| own.iter().map(ToString::to_string).collect::<Vec<_>>();
        let one = Names::new(&list(&["a", "b"])).version();
        assert_eq!(Names::new(&list(&["b", "a"])).version(), one);
        assert_ne!(Names::new(&list(&["a", "c"])).version(), one);
    }

    #[test]
    fn code_is_found_between_backticks_and_not_in_blocks() {
        let text =
            "See `a.rs` and ` b.rs:1 `, not c.rs.\n```rust\nlet x = `d.rs`;\n```\n- `e.rs`, `f";
        assert_eq!(codes(text).collect::<Vec<_>>(), ["a.rs", "b.rs:1", "e.rs"]);
    }

    #[test]
    fn a_link_names_a_file_or_is_an_address() {
        for (url, path, lines) in [
            ("src/a.rs", "src/a.rs", None),
            ("src/a.rs#L3-L5", "src/a.rs", Some((3, 5))),
            ("src/a.rs:12", "src/a.rs", Some((12, 12))),
            ("my%20notes.md#usage", "my notes.md", None),
            ("100%.md", "100%.md", None),
            ("%zz%", "%zz%", None),
            ("file:///w/a.rs", "/w/a.rs", None),
            ("FILE://localhost/w/a.rs#L2", "/w/a.rs", Some((2, 2))),
        ] {
            assert_eq!(linked(url), Some((path.to_owned(), lines)), "{url}");
        }
        for url in [
            "",
            "#usage",
            "mailto:you@example.com",
            "javascript:alert(1)",
            "//server/share/a.rs",
            "https://example.com/a.rs",
            "x-app://open?file=a",
        ] {
            assert_eq!(linked(url), None, "{url}");
        }
    }
}
