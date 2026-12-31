//! What a person is asked before an extension is loaded, in words that every interface shares: an
//! [`Ask`], as any other approval. After the screen of Gemini CLI for an extension that is updated:
//! one that was approved before shows what is different, and first of all what it may do now that
//! it could not.
//!
//! Whoever wrote the extension may want something in it overlooked. So what does the most harm
//! comes first, the question itself says how much of it is not shown, and what is easily missed
//! has a line of its own.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;

use codex_mcp::unseen;
use similar::Algorithm;
use similar::DiffOp;
use skel_events::Ask;
use skel_events::Change;
use skel_events::Edit;
use skel_events::Subject;
use unicode_normalization::UnicodeNormalization as _;

use super::Proposal;
use super::bundle::ABOUT;
use super::bundle::Extension;
use super::bundle::File;
use super::bundle::Kind;
use super::bundle::Right;
use super::bundle::draws_nothing;
use super::bundle::is_blank;
use crate::extensions::named;
use crate::prune::bytes;

/// The most that is shown of the change of one file. A person does not read more of it here either.
pub(super) const MOST_SHOWN: usize = 64 * 1024;
/// The same for all files of one question.
const MOST_TOGETHER: usize = 256 * 1024;
/// The files whose change is shown. Among more than these, one is lost on whoever looks.
const MOST_FILES: usize = 100;
/// The rows of a list, before the rest of it is only counted, and those about one file in it.
const MOST_ROWS: usize = 30;
const MOST_REMARKS: usize = 5;
/// How long the files of one question are compared for, the smallest first. What is left then counts as
/// changed whole.
const PATIENCE: Duration = Duration::from_secs(2);
/// The characters of a line above which a change in it, or its end, is easily missed.
const LONG: usize = 300;
const VERY_LONG: usize = 2_000;
/// The spaces in a row that are still drawn as they are, and the empty lines.
const GAP: usize = 40;

impl Kind {
    pub fn called(self) -> &'static str {
        match self {
            Self::Panel => "panel",
            Self::Skill => "skill",
            Self::Mcp => "MCP server",
        }
    }

    /// What every extension of this kind does.
    pub(super) fn does(self) -> &'static str {
        match self {
            Self::Panel => "draw a panel in the desktop window",
            Self::Skill => "give the model instructions and files",
            Self::Mcp => "offer the model the tools of an MCP server",
        }
    }
}

/// What `own` allow, as a person reads it before they say yes: what can do the most harm first, and all
/// tools together, as there can be many. `all` are the rights that the extension has then. The meaning
/// is at each [`Right`].
fn allowed<'a>(
    own: impl IntoIterator<Item = &'a Right>,
    all: &BTreeSet<Right>,
) -> Vec<(Harm, String)> {
    let unsandboxed = all.contains(&Right::Unsandboxed);
    let (mut rows, mut variables, mut tools, mut sites) = (vec![], vec![], vec![], vec![]);
    for right in own {
        rows.push(match right {
            Right::Unsandboxed => (
                Harm::Most,
                "start as you and outside the sandbox. From then on it can do whatever you can: read \
                 and change your files and keys, approve extensions, use the network"
                    .to_string(),
            ),
            Right::Network if unsandboxed => (Harm::Much, "use the network".to_string()),
            Right::Network => (
                Harm::Much,
                "use the network, so it can send anything that it reads to any host".to_string(),
            ),
            Right::Run(words) => {
                let network = |own: &Right| matches!(own, Right::Network | Right::Site(_));
                let place = match (unsandboxed, all.iter().any(network)) {
                    (true, _) => "",
                    (_, true) => {
                        " in the sandbox, where it can read and write what a command of the session can"
                    }
                    _ => {
                        " in the sandbox, where it can read and write what a command of the session \
                         can, without the network"
                    }
                };
                (
                    Harm::Some,
                    format!("start \"{}\"{place}", words.join(" ")),
                )
            }
            Right::Session => {
                let sees = "see what the session used, and its limits";
                (Harm::Some, sees.to_string())
            }
            Right::Variable(name) => {
                variables.push(name.as_str());
                continue;
            }
            Right::Site(host) => {
                sites.push(host.as_str());
                continue;
            }
            Right::Tool(name) => {
                tools.push(name.as_str());
                continue;
            }
        });
    }
    let some = |names: &[&str]| if names.len() == 1 { "" } else { "s" };
    if !sites.is_empty() {
        // Whatever else lets it out makes these no bounds.
        let held = !unsandboxed && !all.contains(&Right::Network);
        let only = if held { ", and no other host" } else { "" };
        rows.push((
            Harm::Some,
            format!("use the network to reach {}{only}", sites.join(", ")),
        ));
    }
    if !variables.is_empty() {
        let (s, names) = (some(&variables), variables.join(", "));
        let text = format!("get the value{s} of the environment variable{s} {names}");
        rows.push((Harm::Some, text));
    }
    if !tools.is_empty() {
        let (s, names) = (some(&tools), tools.join(", "));
        let text = format!(
            "offer the model its tool{s} {names}, and ask you before each call that you did not \
             allow already"
        );
        rows.push((Harm::Least, text));
    }
    rows
}

/// What can happen after a yes, the worst first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Harm {
    Most,
    Much,
    /// What the person has not seen.
    Unseen,
    Some,
    Least,
}

/// The rows of a fact, the worst first.
fn in_order(mut rows: Vec<(Harm, String)>) -> String {
    rows.sort_by_key(|(harm, _)| *harm);
    let rows: Vec<_> = rows.into_iter().map(|(_, text)| text).collect();
    rows.join("\n")
}

/// The digest that an [`Ask`] of [`Extensions::ask`](super::Extensions::ask) shows. A yes goes back
/// with it.
pub fn shown_digest(ask: &Ask) -> Option<&str> {
    match &ask.subject {
        Subject::Extension { digest, .. } => Some(digest),
        _ => None,
    }
}

/// The permission bits that a text has from one umask or another. Skel gives none of them on.
const PLAIN: [u32; 6] = [0o644, 0o640, 0o600, 0o664, 0o660, 0];

/// Why a change is not shown.
#[derive(Clone, Copy)]
enum Unshown {
    NotText,
    TooLong,
    TooMany,
}

impl Unshown {
    fn why(self) -> &'static str {
        match self {
            Self::NotText => "not text",
            Self::TooLong => "too long",
            Self::TooMany => "too many files",
        }
    }
}

/// A file that differs from the approved copy.
struct Row<'a> {
    /// Its name, or the one it had if it is gone.
    path: &'a str,
    /// The name it had, if that was another one.
    from: Option<&'a str>,
    was: Option<&'a File>,
    is: Option<&'a File>,
    /// What it is, if it does something: see [`Extension::part`].
    part: Option<&'static str>,
    /// It did nothing before.
    began: bool,
}

/// What can be shown of a change, and what in it is easily missed.
struct Shown {
    edit: Edit,
    remarks: Vec<String>,
    /// The time ran out, so lines that stayed the same may read as changed.
    late: bool,
}

impl Row<'_> {
    fn bytes_differ(&self) -> bool {
        self.was.map(|file| &file.bytes) != self.is.map(|file| &file.bytes)
    }

    /// Whether there is more to see than its permission bits.
    fn has_more(&self) -> bool {
        self.bytes_differ() || self.from.is_some() || self.began
    }

    /// What does the most harm, and what says how much it can do, comes first. What is gone does
    /// none.
    fn rank(&self) -> u8 {
        match self.is {
            None => 3,
            Some(_) if self.path == ABOUT => 0,
            Some(_) if self.part.is_some() => 1,
            Some(_) => 2,
        }
    }

    /// As in `run.sh, 1.2 KB, a program`.
    fn text(&self) -> String {
        let size = |file: Option<&File>| file.map(|file| bytes(file.bytes.len() as u64));
        let size = match (size(self.was), size(self.is)) {
            (Some(was), Some(is)) if was != is => format!("{was} → {is}"),
            (was, is) => is.or(was).unwrap_or_default(),
        };
        let part = self.part.map_or(String::new(), |part| format!(", {part}"));
        format!("{}, {size}{part}", self.path)
    }

    /// What is new about who may do what with it. The plain ways to have a text are not worth a word
    /// on a new file.
    fn mode(&self) -> Option<String> {
        let is = self.is?;
        let was = self.was.filter(|was| was.mode != is.mode);
        if was.is_none() && (self.was.is_some() || PLAIN.contains(&is.mode)) {
            return None;
        }
        let what = match (was.is_some_and(File::runs), is.runs()) {
            (false, true) => "is executable",
            (true, false) => "is no longer executable",
            _ => "has a new mode",
        };
        let was = was.map_or(String::new(), |was| format!("{:o} → ", was.mode));
        Some(format!("{} {what}: {was}{:o}", self.path, is.mode))
    }

    fn shown(&self, until: Instant) -> Result<Shown, Unshown> {
        let Some(is) = self.is else {
            let text = self.was.and_then(|was| whole(&lines(was)?));
            let edit = Edit::Removed(text.ok_or(Unshown::TooLong)?);
            return Ok(Shown {
                edit,
                remarks: vec![],
                late: false,
            });
        };
        let new = lines(is).ok_or(Unshown::NotText)?;
        let why = match (self.was, self.part) {
            (None, _) => None,
            // A yes to a file that only lay there was none to running it.
            (Some(_), Some(part)) if self.began => {
                Some(format!("it is {part} now, and was not before"))
            }
            (Some(was), _) => match lines(was).map(|old| changed(&old, &new, until)) {
                Some(Ok(shown)) => return Ok(shown),
                Some(Err(why)) => Some(why.to_string()),
                None => Some("it was not text before".to_string()),
            },
        };
        let edit = Edit::Added(whole(&new).ok_or(Unshown::TooLong)?);
        let mut remarks = look_closely(&new, 0..new.len());
        if let Some(why) = why {
            let from = self.from.map(|from| format!(". Its name was {from}"));
            let whole = format!("{why}, so all of it is shown{}", from.unwrap_or_default());
            remarks.insert(0, whole);
        }
        Ok(Shown {
            edit,
            remarks,
            late: false,
        })
    }
}

/// The lines of `file`, each with its end. `None` if it is no text. A few bytes that belong in none
/// do not make it something else: whoever runs it would not mind them.
fn lines(file: &File) -> Option<Vec<&[u8]>> {
    let odd = file.bytes.utf8_chunks().map(|part| {
        let control = |c: &char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
        part.invalid().len() + part.valid().chars().filter(control).count()
    });
    let text = odd.sum::<usize>() * 10 <= file.bytes.len() + 100;
    text.then(|| file.bytes.split_inclusive(|byte| *byte == b'\n').collect())
}

/// Whether the question about it shows all of `file`, if it is new.
pub(super) fn is_shown(file: &File) -> bool {
    lines(file).is_some_and(|lines| whole(&lines).is_some())
}

/// `line` without its end, and with whatever would be lost at the end of a row, or push the rest out
/// of sight, or pass for a space, or not show at all, written out. What could steer a terminal the
/// interface writes out itself.
fn written(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let mut text = String::with_capacity(line.len());
    for part in line.utf8_chunks() {
        // Whoever splits this into lines would drop one before a line's end.
        text.push_str(&unseen::written_out(part.valid()).replace('\r', "\\u{d}"));
        for byte in part.invalid() {
            let _ = write!(text, "\\x{byte:02x}");
        }
    }
    // Tabs before the text set it in.
    let mut tabs = text.len() - text.trim_start_matches('\t').len();
    if tabs > GAP {
        tabs = 0;
    }
    let (mut out, mut rest) = (text[..tabs].to_string(), &text[tabs..]);
    if rest.is_empty() && out.pop().is_some() {
        out.push_str("\\u{9}");
    }
    while let Some(at) = rest.find(is_blank) {
        let after = rest[at..].trim_start_matches(' ');
        let size = rest.len() - at - after.len();
        out.push_str(&rest[..at]);
        rest = after;
        match size {
            0 => {
                let mut left = after.chars();
                out.extend(left.next().into_iter().flat_map(char::escape_unicode));
                rest = left.as_str();
            }
            _ if size > GAP => {
                let _ = write!(out, " ‹{size} spaces› ");
            }
            _ if after.is_empty() => out.push_str(&(" ".repeat(size - 1) + "\\u{20}")),
            _ => out.push_str(&" ".repeat(size)),
        }
    }
    out + rest
}

/// All of `lines`, unless that is too much.
fn whole(lines: &[&[u8]]) -> Option<String> {
    let mut out = String::new();
    for line in lines {
        out.push_str(&written(line));
        out.push('\n');
        if out.len() > MOST_SHOWN {
            return None;
        }
    }
    Some(out)
}

/// What is different between two texts, as the hunks of a unified diff. An error says why that is too
/// much.
fn changed(old: &[&[u8]], new: &[&[u8]], until: Instant) -> Result<Shown, &'static str> {
    let mut remarks = vec![];
    // Another end on every line would bury what else is different.
    let (was, is) = (ends_in_cr(old), ends_in_cr(new));
    let other_ends = was != is && was.is_some() && is.is_some();
    if other_ends {
        let (was, is) = match is {
            Some(true) => ("LF", "CR LF"),
            _ => ("CR LF", "LF"),
        };
        remarks.push(format!(
            "every line now ends in {is} instead of {was}, which is not shown line by line"
        ));
    }
    let bare = |line: &&[u8]| match line.strip_suffix(b"\r\n") {
        Some(text) if other_ends => [text, b"\n"].concat(),
        _ => line.to_vec(),
    };
    let (old, new): (Vec<_>, Vec<_>) = (
        old.iter().map(bare).collect(),
        new.iter().map(bare).collect(),
    );
    let ops = similar::capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(until));
    let late = Instant::now() > until;

    let mut out = String::new();
    for hunk in similar::group_diff_ops(ops.clone(), 3) {
        let (Some(from), Some(to)) = (hunk.first(), hunk.last()) else {
            continue;
        };
        let place = |start: usize, end: usize| match end - start {
            0 => format!("{start},0"),
            1 => format!("{}", start + 1),
            size => format!("{},{size}", start + 1),
        };
        let gone = place(from.old_range().start, to.old_range().end);
        let come = place(from.new_range().start, to.new_range().end);
        let _ = writeln!(out, "@@ -{gone} +{come} @@");
        for op in &hunk {
            let same = matches!(op, DiffOp::Equal { .. });
            let sign = if same { ' ' } else { '-' };
            let gone = old[op.old_range()].iter().map(|line| (sign, line));
            let come = new[op.new_range()].iter().map(|line| ('+', line));
            for (sign, line) in gone.chain(come.filter(|_| !same)) {
                let _ = writeln!(out, "{sign}{}", written(line));
                if !line.ends_with(b"\n") {
                    out.push_str("\\ No newline at end of file\n");
                }
                if out.len() > MOST_SHOWN {
                    return Err(match line.len() > MOST_SHOWN / 4 {
                        true => {
                            "the change is in a line that is too long to show beside the old one"
                        }
                        false if late => "it took too long to compare",
                        false => "too much has changed to show it beside the old text",
                    });
                }
            }
        }
    }

    let changes = ops.iter().filter(|op| !matches!(op, DiffOp::Equal { .. }));
    let lines: Vec<&[u8]> = new.iter().map(Vec::as_slice).collect();
    remarks.extend(look_closely(
        &lines,
        changes.clone().flat_map(DiffOp::new_range),
    ));
    let (mut alike, mut first) = (0, 0);
    for op in changes {
        // Only the first lines of a large change, which is not taken for a small one.
        const MOST: usize = 64;
        let seen = |lines: &[Vec<u8>]| -> Vec<Vec<char>> {
            let lines = lines.iter().take(MOST);
            let lines = lines.map(|line| skel_events::printable(&written(line)));
            lines.map(|line| line.chars().collect()).collect()
        };
        let gone = seen(&old[op.old_range()]);
        for (at, line) in seen(&new[op.new_range()]).iter().enumerate() {
            let number = op.new_range().start + at + 1;
            if gone.iter().any(|old| look_alike(old, line)) {
                alike += 1;
                first = if alike == 1 { number } else { first };
            } else if line.len() >= LONG
                && let Some(part) = gone.iter().filter_map(|old| new_part(old, line)).min()
            {
                remarks.push(format!("line {number} is long. New in it: {}", part.1));
            }
        }
    }
    // First, as it matters most, and the last ones are only counted.
    match alike {
        0 => {}
        1 => remarks.insert(
            0,
            format!("line {first} looks the same as before, but is not"),
        ),
        more => remarks.insert(
            0,
            format!("{more} lines look the same as before, but are not. The first is line {first}"),
        ),
    }
    let edit = Edit::Changed(out);
    Ok(Shown {
        edit,
        remarks,
        late,
    })
}

/// Whether every line ends in CR LF, or every line in LF alone. `None` if both are there or none.
/// The last line can have no end.
fn ends_in_cr(lines: &[&[u8]]) -> Option<bool> {
    let mut ends = lines.iter().filter(|line| line.ends_with(b"\n"));
    let first = ends.next()?.ends_with(b"\r\n");
    ends.all(|line| line.ends_with(b"\r\n") == first)
        .then_some(first)
}

/// Whether two lines that differ read the same: what differs is blanks alone, signs that draw
/// nothing, how an accent is written, or a letter of another alphabet for one of ours.
fn look_alike(one: &[char], other: &[char]) -> bool {
    let seen = |line: &[char]| -> Vec<char> {
        let line = line.iter().copied();
        line.filter(|c| !draws_nothing(*c)).nfkc().collect()
    };
    let (one, other) = (seen(one), seen(other));
    let same = |(a, b): (&char, &char)| a == b || a.is_ascii() != b.is_ascii();
    one.len() == other.len() && one.iter().zip(&other).all(same)
}

/// What is new in the line `is`, if it is mostly what `was` is: how much, and the text from the
/// first character that differs to the last one.
fn new_part(was: &[char], is: &[char]) -> Option<(usize, String)> {
    let same = was.iter().zip(is).take_while(|(a, b)| a == b).count();
    let ends = was[same..].iter().rev().zip(is[same..].iter().rev());
    let end = ends.take_while(|(a, b)| a == b).count();
    if (same + end) * 2 < is.len() {
        return None;
    }
    let new = &is[same..is.len() - end];
    let part: String = new.iter().take(LONG).collect();
    let part = match new.len() {
        0 => "nothing, but a part of it was removed".to_string(),
        size if size > LONG => format!("{part} … and {} more characters", size - LONG),
        _ => part,
    };
    Some((new.len(), part))
}

/// What some programs take for the end of a line, and an interface does not draw as one.
const ENDS: [char; 6] = ['\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];

/// What is easily missed among those of `lines` that are new, by their numbers. Each thing is said
/// once, where it is first, and what can do the most harm before the rest.
fn look_closely(lines: &[&[u8]], new: impl Iterator<Item = usize>) -> Vec<String> {
    let (mut ends, mut unseen, mut mixed, mut gap) = (None, None, None, None);
    let mut longest = (0, 0);
    let (mut empty, mut next) = (0, 0);
    for at in new {
        // Lines that stayed between two changes are no part of a gap.
        empty = if at == next { empty } else { 0 };
        next = at + 1;
        let text = String::from_utf8_lossy(lines[at]);
        unseen = unseen.or_else(|| {
            let number = unseen::first(&text)?;
            Some(format!("line {next} has {number}, which is invisible"))
        });
        if text.chars().all(is_blank) {
            empty += 1;
            continue;
        }
        ends = ends.or_else(|| {
            let text = text.trim_end_matches(['\r', '\n']);
            let end = text.chars().find(|c| ENDS.contains(c))?;
            let end = end.escape_unicode();
            Some(format!(
                "line {next} has {end}, which some programs treat as a line break"
            ))
        });
        mixed = mixed.or_else(|| {
            let told = || format!("a word on line {next} mixes letters of two alphabets");
            mixes(&text).then(told)
        });
        let told = || format!("there is more on line {next}, after {empty} empty lines");
        gap = gap.or_else(|| (empty > GAP).then(told));
        empty = 0;
        longest = longest.max((written(lines[at]).chars().count(), next));
    }
    let (size, at) = longest;
    let long = (size > VERY_LONG).then(|| format!("line {at} has {size} characters"));
    let all = [ends, unseen, mixed, gap, long];
    all.into_iter().flatten().collect()
}

/// Whether a word of `line` has letters of ours beside some of those that can look the same: Greek,
/// Cyrillic, Armenian, Cherokee, and ours again as wide or mathematical ones.
fn mixes(line: &str) -> bool {
    let other = |c: char| {
        matches!(c, '\u{370}'..='\u{58f}' | '\u{13a0}'..='\u{13ff}' | '\u{ff21}'..='\u{ff5a}'
            | '\u{1d400}'..='\u{1d7ff}')
    };
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    words.any(|word| word.contains(|c: char| c.is_ascii_alphabetic()) && word.contains(other))
}

/// The files that differ, each once and by rank. Without an approved copy all of them are new.
fn rows<'a>(before: Option<&'a Extension>, now: &'a Extension) -> Vec<Row<'a>> {
    static NONE: BTreeMap<String, File> = BTreeMap::new();
    let (old, new) = (before.map_or(&NONE, Extension::files), now.files());
    let mut gone: BTreeMap<&str, &File> = old
        .iter()
        .filter(|(path, _)| !new.contains_key(*path))
        .map(|(path, file)| (path.as_str(), file))
        .collect();
    // A file under another name reads as one that is gone and one that is all new, which hides what
    // changed in it. It is told by its bytes, and else by its last name if only one has it.
    let last = |path: &'a str| path.rsplit('/').next().unwrap_or(path);
    let mut by_bytes: HashMap<&[u8], Vec<&str>> = HashMap::new();
    let mut by_last: HashMap<&str, Vec<&str>> = HashMap::new();
    for (path, file) in gone.iter().rev() {
        if !file.bytes.is_empty() {
            by_bytes.entry(&file.bytes).or_default().push(path);
        }
        by_last.entry(last(path)).or_default().push(path);
    }
    let added = new.iter().filter(|(path, _)| !old.contains_key(*path));
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (path, file) in added.clone() {
        if let Some(from) = by_bytes.get_mut(file.bytes.as_slice()).and_then(Vec::pop) {
            names.insert(path, from);
        }
    }
    let mut taken: Vec<&str> = names.values().copied().collect();
    taken.sort_unstable();
    for (path, _) in added {
        if let Some([from]) = by_last.get(last(path)).map(Vec::as_slice)
            && !names.contains_key(path.as_str())
            && taken.binary_search(from).is_err()
        {
            names.insert(path, from);
            by_last.remove(last(path));
        }
    }
    let mut rows = vec![];
    for (path, file) in new {
        let from = names.get(path.as_str()).copied();
        let was = old.get(path).or_else(|| gone.remove(from?));
        let part = now.part(path);
        let before = before.and_then(|own| own.part(from.unwrap_or(path)));
        let row = Row {
            path,
            from,
            was,
            is: Some(file),
            part,
            began: was.is_some() && part.is_some() && before.is_none(),
        };
        if row.has_more() || row.mode().is_some() {
            rows.push(row);
        }
    }
    rows.extend(gone.into_iter().map(|(path, file)| Row {
        path,
        from: None,
        was: Some(file),
        is: None,
        part: None,
        began: false,
    }));
    rows.sort_by_key(Row::rank);
    rows
}

impl Proposal {
    /// The question for a person, with the number `id`. A yes to it is one for these bytes for as
    /// long as they stay the same, so `lasting` is empty. What comes from the extension is as it is
    /// there: an interface makes it printable, as it does for every [`Ask`].
    pub(super) fn ask(&self, id: u64) -> Ask {
        let (now, before) = (&self.extension, self.before.as_ref());
        let what = format!("the {} {}", now.kind().called(), now.name());
        let mut rights = now.rights().iter();
        let wide =
            rights.any(|own| matches!(own, Right::Unsandboxed | Right::Network | Right::Site(_)));
        let rows = rows(before, now);

        // Comparing comes first: what counts is how much there is to read, not how long a file is.
        let until = Instant::now() + PATIENCE;
        let mut all: Vec<_> = rows.iter().filter(|row| row.has_more()).collect();
        all.sort_by_key(|row| {
            let files = [row.was, row.is].into_iter().flatten();
            files.map(|file| file.bytes.len()).sum::<usize>()
        });
        let all = all.into_iter().map(|row| (row, row.shown(until)));
        let mut all: Vec<_> = all.collect();
        all.sort_by_key(|(row, shown)| {
            let size = shown.as_ref().map_or(usize::MAX, |own| length(&own.edit));
            (row.rank(), size, row.path)
        });
        let (mut changes, mut unshown, mut remarks) = (vec![], vec![], vec![]);
        let (mut left, mut late) = (MOST_TOGETHER, 0);
        for (row, shown) in all {
            let shown = shown.and_then(|own| match length(&own.edit) {
                _ if changes.len() == MOST_FILES => Err(Unshown::TooMany),
                size if size > left => Err(Unshown::TooLong),
                size => {
                    left -= size;
                    Ok(own)
                }
            });
            if !row.path.is_ascii() {
                let name: String = row.path.chars().map(plainly).collect();
                remarks.push(format!("{}: its name is not plain ASCII: {name}", row.path));
            }
            match shown {
                Ok(own) => {
                    late += usize::from(own.late);
                    // One file does not crowd out what there is to say of the others.
                    let told = cut(own.remarks, MOST_REMARKS).into_iter();
                    remarks.extend(told.map(|remark| format!("{}: {remark}", row.path)));
                    // Shown whole it is a new one, under the name that it has now.
                    let from = row.from.filter(|_| !matches!(own.edit, Edit::Added(_)));
                    changes.push(Change {
                        path: PathBuf::from(from.unwrap_or(row.path)),
                        moved_to: from.map(|_| PathBuf::from(row.path)),
                        edit: own.edit,
                    });
                }
                // That it is gone is all there is to know.
                Err(_) if row.is.is_none() => {}
                Err(why) => unshown.push(format!("{}: {}", row.text(), why.why())),
            }
        }

        if late > 0 {
            let all = "took too long to compare, so unchanged lines may be shown as changed";
            remarks.insert(0, format!("{late} of the files {all}"));
        }

        let (elsewhere, changed) = self.elsewhere();
        remarks.splice(0..0, changed);

        let mut facts = self.allowed(unshown.len());
        let mut fact = |name: &str, value: String| facts.push((name.to_string(), value));
        let mut list = |name: &str, rows: Vec<String>| {
            if !rows.is_empty() {
                fact(name, cut(rows, MOST_ROWS).join("\n"));
            }
        };
        let hidden = unshown.len();
        list("not shown", unshown);
        list("look closely", remarks);
        list("elsewhere", elsewhere);
        list("file modes", rows.iter().filter_map(Row::mode).collect());
        let gone = rows.iter().filter(|row| row.is.is_none());
        list("removed", gone.map(|row| row.path.to_string()).collect());
        let description = now.description();
        if !description.is_empty() {
            fact("description", description);
        }
        fact("files", counted(&rows, before.is_some(), now));
        fact("folder", self.folder.display().to_string());
        let digest = now.digest();
        fact("digest", digest.clone());
        let but = match hidden {
            0 => String::new(),
            1 => ", though one of its files is not shown here".to_string(),
            more => format!(", though {more} of its files are not shown here"),
        };
        Ask {
            id,
            title: match before {
                None => format!("Load {what}{but}?"),
                Some(_) => format!("Load {what}, which changed since you approved it{but}?"),
            },
            subject: Subject::Extension {
                digest,
                changes,
                wide,
            },
            facts,
            lasting: None,
        }
    }

    /// What it may do, the new first. An interface sets off a fact called `allows` or `also
    /// allows`, and does not have Enter say yes to it. To load what was not shown is among it.
    fn allowed(&self, unshown: usize) -> Vec<(String, String)> {
        let now = self.extension.rights();
        let unseen = match unshown {
            0 => None,
            1 => Some("be loaded with one file that you have not seen".to_string()),
            more => Some(format!(
                "be loaded with {more} files that you have not seen"
            )),
        };
        let unseen = unseen.map(|text| (Harm::Unseen, text));
        let Some(before) = &self.before else {
            let mut rows = allowed(now, now);
            rows.extend(unseen);
            rows.push((Harm::Least, self.extension.kind().does().to_string()));
            return vec![("allows".into(), in_order(rows))];
        };
        let before = before.rights();
        let mut gained = allowed(now.difference(before), now);
        gained.extend(unseen);
        if gained.is_empty() {
            gained.push((Harm::Least, "nothing new".to_string()));
        }
        let mut facts = vec![("also allows".to_string(), in_order(gained))];
        for (name, rows) in [
            ("no longer", allowed(before.difference(now), before)),
            ("still allows", allowed(now.intersection(before), now)),
        ] {
            if !rows.is_empty() {
                facts.push((name.into(), in_order(rows)));
            }
        }
        facts
    }

    /// The files elsewhere that its command line names, each as it is now, and what is different in them.
    /// Skel keeps no copy of those, so it cannot tell what changed in one.
    fn elsewhere(&self) -> (Vec<String>, Vec<String>) {
        let (mut rows, mut remarks) = (vec![], vec![]);
        let now = self.extension.elsewhere();
        let before = self.before.as_ref().map(Extension::elsewhere);
        for (path, own) in now {
            let was = before.map(|all| all.get(path));
            let path = unseen::written_out(path);
            let leads = own.leads.as_deref().map(unseen::written_out);
            let news = match was {
                Some(None) => ", new",
                Some(Some(was)) if was != own => {
                    remarks.push(match &leads {
                        Some(end) => format!("{path} now leads to {end}"),
                        None => format!("{path} changed, but Skel cannot show how"),
                    });
                    ", changed"
                }
                _ => "",
            };
            let what = match leads {
                Some(end) => format!("which leads to {end}"),
                None => bytes(own.size),
            };
            rows.push(format!("{path}, {what}{news}"));
        }
        let gone = before.into_iter().flat_map(|was| named::gone(was, now));
        remarks.extend(gone.map(|path| format!("{} was removed", unseen::written_out(path))));
        if !rows.is_empty() {
            let rest = "You do not see what is in these files. If one changes, Skel asks again";
            rows.push(rest.to_string());
        }
        (rows, remarks)
    }
}

fn length(edit: &Edit) -> usize {
    let (Edit::Added(text) | Edit::Changed(text) | Edit::Removed(text)) = edit;
    text.len()
}

/// `c`, or its number if another one looks like it.
fn plainly(c: char) -> String {
    match c.is_ascii() {
        true => c.to_string(),
        false => c.escape_unicode().to_string(),
    }
}

/// At most `most` of `rows`, the last of which says how many are left out.
fn cut(mut rows: Vec<String>, most: usize) -> Vec<String> {
    if rows.len() > most {
        let more = rows.len() - (most - 1);
        rows.truncate(most - 1);
        rows.push(format!("… and {more} more"));
    }
    rows
}

/// As in `1 added, 2 changed. Now 5 files, 55 B`.
fn counted(rows: &[Row], again: bool, now: &Extension) -> String {
    let size = now.files().values().map(|file| file.bytes.len() as u64);
    let files = match now.files().len() {
        1 => "1 file".to_string(),
        more => format!("{more} files"),
    };
    let all = format!("{files}, {}", bytes(size.sum()));
    if !again {
        return all;
    }
    let count = |of: fn(&Row) -> bool| rows.iter().filter(|row| of(row)).count();
    let kinds = [
        ("added", count(|row| row.was.is_none())),
        ("removed", count(|row| row.is.is_none())),
        ("moved", count(|row| row.from.is_some())),
        (
            "changed",
            count(|row| row.was.is_some() && row.is.is_some() && row.bytes_differ()),
        ),
        (
            "with only a new mode",
            count(|row| row.from.is_none() && !row.bytes_differ() && row.mode().is_some()),
        ),
    ];
    let kinds = kinds.iter().filter(|(_, count)| *count > 0);
    let kinds: Vec<_> = kinds
        .map(|(name, count)| format!("{count} {name}"))
        .collect();
    match kinds.is_empty() {
        // Then it is a file elsewhere that changed.
        true => format!("none changed. {all}"),
        false => format!("{}. Now {all}", kinds.join(", ")),
    }
}

#[cfg(test)]
#[path = "question_tests.rs"]
mod tests;
