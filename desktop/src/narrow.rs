//! Which of the changes are in the view: only new, changed or deleted files, only those with some words
//! in their name, and without the lines that differ in white space alone. The view gets other changes
//! for that, so what it does with changes stays as it is.

use std::path::Path;

use skel_events::Change;
use skel_events::Edit;

use crate::changes::last;
use crate::changes::near_name;
use crate::words;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    New,
    Changed,
    Deleted,
}

impl Kind {
    pub const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::All, "all", "All files"),
        (Self::New, "new", "New files"),
        (Self::Changed, "changed", "Changed files"),
        (Self::Deleted, "deleted", "Deleted files"),
    ];

    fn has(self, edit: &Edit) -> bool {
        match self {
            Self::All => true,
            Self::New => matches!(edit, Edit::Added(_)),
            Self::Changed => matches!(edit, Edit::Changed(_)),
            Self::Deleted => matches!(edit, Edit::Removed(_)),
        }
    }
}

/// What the person wants to see of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Narrow {
    pub kind: Kind,
    /// Every one of these words is in the name.
    pub words: String,
    /// Lines that differ in white space alone are not shown as changed.
    pub no_space: bool,
}

/// What came of it.
#[derive(Debug, Default, PartialEq)]
pub struct Narrowed {
    pub changes: Vec<Change>,
    /// The files that another kind or name hides, and those that differ in white space alone.
    pub hidden: usize,
    pub spaces: usize,
}

impl Narrow {
    pub fn is_on(&self) -> bool {
        self.kind != Kind::All || self.no_space || !self.words.trim().is_empty()
    }

    /// Whether a file whose lines are not told is among them. Of its kind nothing is known.
    pub fn has_untold(&self, name: &str) -> bool {
        self.kind == Kind::All && words::found(&self.words, &[name])
    }

    /// Those of `changes` that are to be seen. A file with a comment, by its name in `commented`, stays
    /// as it is: the comment is about its lines.
    pub fn of(&self, changes: &[Change], cwd: &Path, commented: &[String]) -> Narrowed {
        let mut out = Narrowed::default();
        for change in changes {
            let name = near_name(last(change), cwd);
            if commented.contains(&name) {
                out.changes.push(change.clone());
                continue;
            }
            if !self.kind.has(&change.edit) || !words::found(&self.words, &[&name]) {
                out.hidden += 1;
                continue;
            }
            match (&change.edit, self.no_space) {
                (Edit::Changed(diff), true) => match without_space(diff) {
                    Some(diff) => out.changes.push(Change {
                        edit: Edit::Changed(diff),
                        ..change.clone()
                    }),
                    None if change.moved_to.is_some() => out.changes.push(change.clone()),
                    None => out.spaces += 1,
                },
                _ => out.changes.push(change.clone()),
            }
        }
        out
    }
}

/// `diff` with the lines that differ in white space alone as lines that stayed, or `None` if nothing
/// else differs. The numbers of all lines stay what they were.
pub fn without_space(diff: &str) -> Option<String> {
    let lines: Vec<&str> = diff.split_inclusive('\n').collect();
    let mut out = String::with_capacity(diff.len());
    let first = lines.iter().position(|own| own.starts_with("@@ "));
    let Some(mut at) = first else {
        // Only its mode is another one, or it is none that is known here.
        return Some(diff.into());
    };
    let head: String = lines[..at].concat();
    let is_line = |own: &&str| !own.starts_with("@@ ");
    let mut any = !head.trim().is_empty();
    out.push_str(&head);
    while at < lines.len() {
        let end = lines[at + 1..].iter().position(|own| !is_line(own));
        let end = end.map_or(lines.len(), |more| at + 1 + more);
        if let Some(hunk) = hunk(&lines[at + 1..end]) {
            out.push_str(lines[at]);
            out.push_str(&hunk);
            any = true;
        }
        at = end;
    }
    any.then_some(out)
}

/// The lines of a hunk without those, or `None` if none of the others changed.
fn hunk(lines: &[&str]) -> Option<String> {
    let mut out = String::new();
    let mut any = false;
    let mut at = 0;
    let run = |from: usize, sign: char| {
        let more = lines[from..].iter();
        from + more.take_while(|own| own.starts_with(sign)).count()
    };
    while at < lines.len() {
        let olds = run(at, '-');
        let news = run(olds, '+');
        if news == at {
            out.push_str(lines[at]);
            at += 1;
            continue;
        }
        let (old, new) = (&lines[at..olds], &lines[olds..news]);
        at = news;
        // The row that says a line has no end is about the one before it.
        let ends = lines.get(news).is_some_and(|own| own.starts_with('\\'));
        let both = old.len().min(new.len());
        let same = |(old, new): &(&&str, &&str)| is_same(&old[1..], &new[1..]);
        let (first, last) = match ends {
            true => (0, 0),
            false => {
                let first = old.iter().zip(new).take_while(same).count();
                let back = old.iter().rev().zip(new.iter().rev());
                (first, back.take(both - first).take_while(same).count())
            }
        };
        // What stays is shown as it is now.
        let stays = |out: &mut String, own: &[&str]| {
            for line in own {
                out.push(' ');
                out.push_str(&line[1..]);
            }
        };
        stays(&mut out, &new[..first]);
        let old = &old[first..old.len() - last];
        let rest = &new[first..new.len() - last];
        any |= !old.is_empty() || !rest.is_empty();
        out.extend(old.iter().copied());
        out.extend(rest.iter().copied());
        stays(&mut out, &new[new.len() - last..]);
    }
    any.then_some(out)
}

fn is_same(one: &str, other: &str) -> bool {
    let ink = |own: char| !own.is_whitespace();
    one.chars()
        .filter(|c| ink(*c))
        .eq(other.chars().filter(|c| ink(*c)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(name: &str, edit: Edit) -> Change {
        Change {
            path: format!("/w/{name}").into(),
            moved_to: None,
            edit,
        }
    }

    #[test]
    fn lines_that_differ_in_white_space_alone_stay() {
        let only = "@@ -1,3 +1,3 @@\n a\n-b c\n+\tb  c\n d\n";
        assert_eq!(without_space(only), None);
        let some = "@@ -1,2 +1,2 @@\n-a\n-b\n+ a\n+c\n@@ -9 +9 @@\n-x\n+x \n";
        let shown = "@@ -1,2 +1,2 @@\n  a\n-b\n+c\n";
        assert_eq!(without_space(some).as_deref(), Some(shown));
        // The one that moved in is new, and those around it are not.
        let moved = "@@ -1,2 +1,3 @@\n-a\n-b\n+ a\n+new\n+ b\n";
        let shown = "@@ -1,2 +1,3 @@\n  a\n+new\n  b\n";
        assert_eq!(without_space(moved).as_deref(), Some(shown));
        // An empty line more is no change of a line.
        let empty = "@@ -1 +1,2 @@\n a\n+\n";
        assert_eq!(without_space(empty).as_deref(), Some(empty));
        for kept in [
            "@@ -1 +1 @@\n-a\n+a\n\\ No newline at end of file\n",
            "old mode 100644\nnew mode 100755\n",
            "@@ -1 +1 @@\n-a\n+b\n",
        ] {
            assert_eq!(without_space(kept).as_deref(), Some(kept));
        }
        let mode = "old mode 100644\nnew mode 100755\n@@ -1 +1 @@\n-a\n+a \n";
        let shown = "old mode 100644\nnew mode 100755\n";
        assert_eq!(without_space(mode).as_deref(), Some(shown));
    }

    #[test]
    fn files_are_found_by_what_became_of_them_and_by_name() {
        let changes = [
            change("src/new.rs", Edit::Added("x\n".into())),
            change("src/old.rs", Edit::Removed("x\n".into())),
            change(
                "src/space.rs",
                Edit::Changed("@@ -1 +1 @@\n-a\n+ a\n".into()),
            ),
            change("docs/a.md", Edit::Changed("@@ -1 +1 @@\n-a\n+b\n".into())),
        ];
        let of = |own: &Narrow, commented: &[&str]| {
            let commented: Vec<String> = commented.iter().map(ToString::to_string).collect();
            let own = own.of(&changes, Path::new("/w"), &commented);
            let names = own
                .changes
                .iter()
                .map(|own| near_name(&own.path, Path::new("/w")));
            (names.collect::<Vec<_>>(), own.hidden, own.spaces)
        };
        let all = Narrow::default();
        assert!(!all.is_on() && of(&all, &[]).0.len() == 4);
        let kind = |kind| Narrow {
            kind,
            ..Narrow::default()
        };
        assert_eq!(of(&kind(Kind::New), &[]).0, ["src/new.rs"]);
        assert_eq!(of(&kind(Kind::Deleted), &[]).0, ["src/old.rs"]);
        assert_eq!(of(&kind(Kind::Changed), &[]).1, 2);
        let words = Narrow {
            words: "SRC ol".into(),
            ..Narrow::default()
        };
        assert_eq!(of(&words, &[]).0, ["src/old.rs"]);
        let space = Narrow {
            no_space: true,
            ..Narrow::default()
        };
        assert_eq!((of(&space, &[]).0.len(), of(&space, &[]).2), (3, 1));
        // One with a comment stays, whatever hides it.
        assert_eq!(of(&space, &["src/space.rs"]).0.len(), 4);
        assert_eq!(of(&words, &["docs/a.md"]).0, ["src/old.rs", "docs/a.md"]);
        assert!(words.has_untold("src/old") && !kind(Kind::New).has_untold("bin"));
    }
}
