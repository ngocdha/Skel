//! What a person is asked before an extension is loaded, in words that every interface shares: an
//! [`Ask`], as any other approval. After the screen of Gemini CLI for an extension that is updated:
//! one that was approved before shows what is different, and first of all what it may do now that
//! it could not.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use similar::TextDiff;
use skel_events::Ask;
use skel_events::Change;
use skel_events::Edit;
use skel_events::Subject;

use super::approvals::Proposal;
use super::bundle::Extension;
use super::bundle::File;
use super::bundle::Kind;
use super::bundle::Right;
use crate::prune::bytes;

/// A longer file is named and not shown. A person does not read it here either.
const MOST_SHOWN: usize = 64 * 1024;
/// The same for all files of one question.
const MOST_TOGETHER: usize = 256 * 1024;

impl Kind {
    /// What every extension of this kind does.
    fn does(self) -> &'static str {
        match self {
            Self::Panel => "draw a panel in the desktop window",
            Self::Skill => "give the model instructions and files",
            Self::Mcp => "offer the model the tools of an MCP server",
        }
    }
}

impl std::fmt::Display for Right {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session => f.write_str("see what the session used, and its limits"),
            Self::Run(program) => {
                write!(f, "run this program as you, outside the sandbox: {program}")
            }
            Self::Network(host) => write!(f, "connect to {host}"),
            Self::Variable(name) => {
                write!(f, "get the value of the environment variable {name}")
            }
        }
    }
}

/// How a file is other than in the approved copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Differs {
    Added,
    Removed,
    Changed,
    /// The bytes are the same, and the permission bits are not.
    Mode,
}

struct Row<'a> {
    path: &'a str,
    differs: Differs,
    was: Option<&'a File>,
    is: Option<&'a File>,
}

impl Row<'_> {
    /// As in `run.sh, 1.2 KB, mode 644 → 755`.
    fn text(&self) -> String {
        let pair = |was: Option<String>, is: Option<String>| match (was, is) {
            (Some(was), Some(is)) if was != is => format!("{was} → {is}"),
            (was, is) => is.or(was).unwrap_or_default(),
        };
        let size = |file: &File| bytes(file.bytes.len() as u64);
        let mode = |file: &File| format!("{:o}", file.mode);
        format!(
            "{}, {}, mode {}",
            self.path,
            pair(self.was.map(size), self.is.map(size)),
            pair(self.was.map(mode), self.is.map(mode))
        )
    }

    /// Its text, as an edit. `None` where it is not text or too long.
    fn edit(&self) -> Option<Edit> {
        let text = |file: Option<&File>| {
            let bytes = file.map_or(&[][..], |file| &file.bytes);
            let shown = bytes.len() <= MOST_SHOWN && !bytes.contains(&0);
            let text = shown.then(|| std::str::from_utf8(bytes).ok()).flatten()?;
            // Whoever splits this into lines would drop one before a line's end.
            Some(text.replace('\r', "\\u{d}"))
        };
        let (was, is) = (text(self.was)?, text(self.is)?);
        Some(match self.differs {
            Differs::Added => Edit::Added(is),
            Differs::Removed => Edit::Removed(was),
            Differs::Changed | Differs::Mode => {
                let mut diff = TextDiff::configure();
                let diff = diff.timeout(Duration::from_secs(1)).diff_lines(&was, &is);
                Edit::Changed(diff.unified_diff().context_radius(3).to_string())
            }
        })
    }
}

/// The files that differ, by path. Without an approved copy all of them are new.
fn rows<'a>(before: Option<&'a Extension>, now: &'a Extension) -> Vec<Row<'a>> {
    type Pair<'a> = (Option<&'a File>, Option<&'a File>);
    let mut all: BTreeMap<&str, Pair> = BTreeMap::new();
    for (path, file) in before.into_iter().flat_map(Extension::files) {
        all.entry(path).or_default().0 = Some(file);
    }
    for (path, file) in now.files() {
        all.entry(path).or_default().1 = Some(file);
    }
    let row = |(path, (was, is)): (&'a str, Pair<'a>)| {
        let differs = match (was, is) {
            (Some(was), Some(is)) if was == is => return None,
            (Some(was), Some(is)) if was.bytes == is.bytes => Differs::Mode,
            (Some(_), Some(_)) => Differs::Changed,
            (Some(_), None) => Differs::Removed,
            (None, _) => Differs::Added,
        };
        Some(Row {
            path,
            differs,
            was,
            is,
        })
    };
    all.into_iter().filter_map(row).collect()
}

impl Proposal {
    /// The question for a person, with the number `id`. A yes to it is one for these bytes for as
    /// long as they stay the same, so `lasting` is empty, and [`Extensions::approve`] takes it.
    /// What comes from the extension is as it is there: an interface makes it printable, as it
    /// does for every [`Ask`].
    ///
    /// [`Extensions::approve`]: super::Extensions::approve
    pub fn ask(&self, id: u64) -> Ask {
        let (now, before) = (&self.extension, self.before.as_ref());
        let what = format!("the {} {}", now.kind().word(), now.name());
        let rows = rows(before, now);
        let mut facts = self.allowed();
        let mut fact = |name: &str, value: String| facts.push((name.to_string(), value));

        let description = now.description();
        if !description.is_empty() {
            fact("says of itself", description);
        }
        let count = |differs| rows.iter().filter(|row| row.differs == differs).count();
        let size = now.files().values().map(|file| file.bytes.len() as u64);
        let all = format!("{} files, {}", now.files().len(), bytes(size.sum()));
        fact(
            "files",
            match before {
                None => all,
                Some(_) => format!(
                    "{} added, {} removed, {} changed, {} with other permissions only. Now {all}",
                    count(Differs::Added),
                    count(Differs::Removed),
                    count(Differs::Changed),
                    count(Differs::Mode)
                ),
            },
        );
        // A file can be run where one of these bits is set.
        let runs = |file: Option<&File>| file.is_some_and(|file| file.mode & 0o111 != 0);
        let modes = rows.iter().filter(|row| match (row.was, row.is) {
            (Some(was), Some(is)) => was.mode != is.mode,
            (_, is) => runs(is),
        });
        named(&mut fact, "permissions", modes);

        let (mut changes, mut hidden, mut left) = (vec![], vec![], MOST_TOGETHER);
        for row in &rows {
            if row.differs == Differs::Mode {
                continue;
            }
            let edit = row.edit().filter(|edit| {
                let (Edit::Added(text) | Edit::Removed(text) | Edit::Changed(text)) = edit;
                let fits = text.len() <= left;
                left -= if fits { text.len() } else { 0 };
                fits
            });
            match edit {
                Some(edit) => changes.push(Change {
                    path: PathBuf::from(row.path),
                    moved_to: None,
                    edit,
                }),
                None => hidden.push(row),
            }
        }
        named(&mut fact, "not shown", hidden.into_iter());
        fact("folder", self.folder.display().to_string());
        fact("digest", now.digest());
        Ask {
            id,
            title: match before {
                None => format!("Load {what}?"),
                Some(_) => format!("Load {what}, which changed since you approved it?"),
            },
            subject: match changes.is_empty() {
                true => Subject::Facts,
                false => Subject::Changes(changes),
            },
            facts,
            lasting: None,
        }
    }

    /// What it may do, the new first. An interface sets off a fact called `allows` or `also
    /// allows`, and does not have Enter say yes to it.
    fn allowed(&self) -> Vec<(String, String)> {
        let lines = |rights: Vec<String>| rights.join("\n");
        let now = self.extension.rights();
        let Some(before) = &self.before else {
            let own = self.extension.kind().does().to_string();
            let rights = now.iter().map(Right::to_string);
            let all = std::iter::once(own).chain(rights).collect();
            return vec![("allows".into(), lines(all))];
        };
        let before = before.rights();
        let listed = |rights: Vec<&Right>| lines(rights.iter().map(ToString::to_string).collect());
        let gained: Vec<_> = now.difference(before).collect();
        let lost: Vec<_> = before.difference(now).collect();
        let kept: Vec<_> = now.intersection(before).collect();
        let mut facts = vec![(
            "also allows".to_string(),
            match gained.is_empty() {
                true => "nothing that it could not do before".to_string(),
                false => listed(gained),
            },
        )];
        if !lost.is_empty() {
            facts.push(("no longer".into(), listed(lost)));
        }
        if !kept.is_empty() {
            facts.push(("still allows".into(), listed(kept)));
        }
        facts
    }
}

/// Adds the fact `name` with the files of `rows`, if there are any.
fn named<'a>(
    fact: &mut impl FnMut(&str, String),
    name: &str,
    rows: impl Iterator<Item = &'a Row<'a>>,
) {
    let lines: Vec<String> = rows.map(Row::text).collect();
    if !lines.is_empty() {
        fact(name, lines.join("\n"));
    }
}

#[cfg(test)]
#[path = "question_tests.rs"]
mod tests;
