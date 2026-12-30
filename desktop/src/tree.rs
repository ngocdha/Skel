//! The files of the session's folder as a tree, in a tab on the right side. It has what `@` offers: what
//! Git tracks or would track, so nothing that `.gitignore` names, and 20,000 files at most. A click
//! opens a file in a tab of its own, by the rules of that.

use std::collections::BTreeSet;
use std::path::Path;

use rune::Key;
use rune::KeyEvent;
use rune::Tx;

use crate::app::App;
use crate::app::Holds;

/// The most rows that are drawn. Whoever opens more folders closes others first.
pub const ROWS: usize = 2_000;

/// What is open in it, and where the mark is.
#[derive(Debug, Default)]
pub struct Tree {
    open: BTreeSet<String>,
    /// The path that is marked. A folder ends in a `/`.
    pub at: Option<String>,
}

/// One row of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// From the session's folder. A folder ends in a `/`.
    pub path: String,
    pub deep: usize,
    /// For a folder, whether it is open.
    pub open: Option<bool>,
}

impl Row {
    pub fn name(&self) -> &str {
        let whole = self.path.strip_suffix('/').unwrap_or(&self.path);
        &whole[whole.rfind('/').map_or(0, |at| at + 1)..]
    }
}

/// The paths of the files, in the order that the tree needs: each folder's are beside each other.
pub fn sorted(list: &[String]) -> Vec<String> {
    let files = list.iter().filter(|own| !own.ends_with('/'));
    // A path that could lead out of the folder is none of Git's.
    let inside = |own: &&String| !own.starts_with('/') && !own.split('/').any(|part| part == "..");
    let mut files: Vec<String> = files.filter(inside).cloned().collect();
    files.sort();
    files.dedup();
    files
}

/// The rows of the folder `under` in `files`, onto `out`.
fn below(files: &[String], under: &str, deep: usize, open: &BTreeSet<String>, out: &mut Vec<Row>) {
    let (mut folders, mut own) = (vec![], vec![]);
    let mut rest = files;
    while let Some(first) = rest.first() {
        let name = &first[under.len()..];
        match name.find('/') {
            Some(end) => {
                let path = &first[..under.len() + end + 1];
                let count = rest.partition_point(|own| own.starts_with(path));
                // All of a folder's are together, so there is at least this one.
                let (inside, after) = rest.split_at(count.max(1));
                folders.push((path, inside));
                rest = after;
            }
            None => {
                own.push(first);
                rest = &rest[1..];
            }
        }
    }
    let lower = |path: &str| path.trim_end_matches('/').to_lowercase();
    folders.sort_by_cached_key(|(path, _)| lower(path));
    own.sort_by_cached_key(|path| lower(path));
    for (path, inside) in folders {
        if out.len() >= ROWS {
            return;
        }
        let is_open = open.contains(path);
        out.push(Row {
            path: path.to_owned(),
            deep,
            open: Some(is_open),
        });
        if is_open {
            below(inside, path, deep + 1, open, out);
        }
    }
    let room = ROWS.saturating_sub(out.len());
    out.extend(own.into_iter().take(room).map(|path| Row {
        path: path.clone(),
        deep,
        open: None,
    }));
}

impl Tree {
    pub fn rows(&self, files: &[String]) -> Vec<Row> {
        let mut out = vec![];
        below(files, "", 0, &self.open, &mut out);
        out
    }

    /// The place of the mark among the rows.
    pub fn marked(&self, rows: &[Row]) -> usize {
        let at = self.at.as_ref();
        let at = at.and_then(|at| rows.iter().position(|own| own.path == *at));
        at.unwrap_or(0)
    }

    fn toggle(&mut self, path: &str) {
        if !self.open.remove(path) {
            self.open.insert(path.to_owned());
        }
    }
}

/// The element of the row at this place.
pub fn row_key(at: usize) -> String {
    format!("tree-{at}")
}

impl App {
    /// Shows the files of the session's folder.
    pub fn open_tree(&mut self, tx: &mut Tx) {
        if self.talk.is_none() {
            return;
        }
        self.want_names();
        let tabs = self.beside.tabs().iter();
        let there = tabs.filter(|own| matches!(own.holds, Holds::Tree(_)));
        let number = there.map(|own| own.number).next();
        let number = number.unwrap_or_else(|| self.add_tab(Holds::Tree(Tree::default()), tx));
        self.choose_tab(Some(number), tx);
    }

    /// The tree in front and its rows.
    pub fn tree_rows(&self) -> Option<(&Tree, Vec<Row>)> {
        match &self.beside.front()?.holds {
            Holds::Tree(own) => Some((own, own.rows(self.tree_files()))),
            _ => None,
        }
    }

    /// Opens what is in this row: a folder in the tree, and a file in a tab.
    pub fn take_row(&mut self, path: &str, tx: &mut Tx) {
        if let Some(own) = self.beside.tree() {
            own.at = Some(path.to_owned());
            if path.ends_with('/') {
                own.toggle(path);
            } else {
                self.open_file(Path::new(path), None, tx);
            }
        }
        tx.instant();
    }

    pub fn tree_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.mods != rune::Mods::NONE {
            return false;
        }
        let Some((tree, rows)) = self.tree_rows() else {
            return false;
        };
        let at = tree.marked(&rows);
        let Some(row) = rows.get(at).cloned() else {
            return false;
        };
        let last = rows.len() - 1;
        let to = match ev.key {
            Key::Up => at.saturating_sub(1),
            Key::Down => (at + 1).min(last),
            Key::PageUp => at.saturating_sub(10),
            Key::PageDown => (at + 10).min(last),
            Key::Home => 0,
            Key::End => last,
            Key::Enter if tx.key_repeat() => return true,
            Key::Enter => {
                self.take_row(&row.path, tx);
                return true;
            }
            Key::Right if row.open == Some(false) => {
                self.take_row(&row.path, tx);
                return true;
            }
            Key::Right if row.open.is_some() => (at + 1).min(last),
            Key::Right => return true,
            Key::Left if row.open == Some(true) => {
                self.take_row(&row.path, tx);
                return true;
            }
            // To the folder that it is in.
            Key::Left => {
                let before = rows[..at].iter();
                let above = before.rev().position(|own| own.deep < row.deep);
                above.map_or(at, |back| at - 1 - back)
            }
            _ => return false,
        };
        let path = rows[to].path.clone();
        if let Some(own) = self.beside.tree() {
            own.at = Some(path);
        }
        tx.scroll_into_view(row_key(to));
        tx.instant();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(rows: &[Row]) -> Vec<String> {
        let own = |own: &Row| {
            let sign = match own.open {
                Some(true) => "v ",
                Some(false) => "> ",
                None => "",
            };
            format!("{}{sign}{}", "  ".repeat(own.deep), own.name())
        };
        rows.iter().map(own).collect()
    }

    #[test]
    fn folders_come_first_and_open_one_by_one() {
        let list = [
            "z.rs",
            "src/b.rs",
            "src-old/x",
            "Makefile",
            "src/a/deep.rs",
            "src/A.rs",
            "a.md",
            "../out",
            "/etc/x",
            "src/",
            "a.md",
        ];
        let files = sorted(&list.map(str::to_owned));
        let mut tree = Tree::default();
        let of = |tree: &Tree| names(&tree.rows(&files));
        assert_eq!(
            of(&tree),
            ["> src", "> src-old", "a.md", "Makefile", "z.rs"]
        );
        tree.toggle("src/");
        tree.toggle("src/a/");
        assert_eq!(
            of(&tree)[..6],
            [
                "v src",
                "  v a",
                "    deep.rs",
                "  A.rs",
                "  b.rs",
                "> src-old"
            ]
        );
        // The mark goes by its name, also when rows came before it.
        tree.at = Some("z.rs".into());
        assert_eq!(tree.marked(&tree.rows(&files)), 8);
        tree.at = Some("gone".into());
        assert_eq!(tree.marked(&tree.rows(&files)), 0);
        tree.toggle("src/");
        assert_eq!(of(&tree).len(), 5);
    }

    #[test]
    fn a_large_folder_is_cut() {
        let list: Vec<String> = (0..ROWS + 5).map(|at| format!("d/{at}")).collect();
        let files = sorted(&list);
        let mut tree = Tree::default();
        tree.toggle("d/");
        assert_eq!(tree.rows(&files).len(), ROWS);
    }
}
