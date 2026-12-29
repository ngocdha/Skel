//! Where the folder of a new session is chosen: one that was used before, one that is named step by
//! step as in a shell, or one from the system's own dialog.

use super::*;

/// The most folders that are listed.
const MOST: usize = 40;
/// The most entries of a folder that are looked at.
const LOOKED: usize = 2000;

/// Where a folder is written.
pub const FOLDERS: &str = "folders-input";

/// One folder that can be chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    /// It was used before.
    pub used: bool,
}

impl App {
    /// The folder of the form, as it is written there.
    pub fn form_folder(&self) -> Option<PathBuf> {
        words::typed(&self.form.folder.text, self.home_folder.as_deref())
    }

    pub fn open_folders(&mut self, tx: &mut Tx) {
        self.palette = TextEdit::new("");
        self.palette.focused = true;
        self.edit.focused = false;
        self.filter.focused = false;
        self.dialog = Some(Dialog::Folders);
        self.no_browse = None;
        self.find_places();
        tx.focus_when_shown(FOLDERS, false);
        tx.instant();
    }

    pub fn close_folders(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.palette.focused = false;
        // The message box of the form has the keys again.
        self.arrives = true;
        tx.instant();
    }

    /// Lists what fits what is written: the folders in the one that is named, or else those that were
    /// used before. The disk is read here, and not whenever it is drawn.
    pub fn find_places(&mut self) {
        self.palette_at = 0;
        let written = self.palette.text.trim().to_owned();
        self.places = match words::typed(&written, self.home_folder.as_deref()) {
            Some(path) => inside(&path, written.ends_with('/') || written == "~"),
            None => self.used_before(&written),
        };
    }

    /// The folders of the saved sessions and of this window, the last one first.
    fn used_before(&self, words: &str) -> Vec<Place> {
        let mut all: Vec<PathBuf> = vec![];
        let saved = match &self.known {
            Known::Is(home) => home.sessions.as_slice(),
            _ => &[],
        };
        let last = self.form_folder().into_iter();
        for path in last.chain(saved.iter().map(|own| own.folder.clone())) {
            let shown = crate::words::folder(&path, self.home_folder.as_deref());
            // The home folder is no project: it holds logins.
            let fits = Some(&path) != self.home_folder.as_ref()
                && crate::words::found(words, &[&shown])
                && !all.contains(&path);
            if fits && all.len() < MOST && path.is_dir() {
                all.push(path);
            }
        }
        let used = |path| Place { path, used: true };
        all.into_iter().map(used).collect()
    }

    pub fn folders_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.palette.is_composing() {
            return false;
        }
        // The dialog of the system is the last entry.
        let last = self.places.len();
        let at = self.palette_at.min(last);
        self.palette_at = match ev.key {
            Key::Up => at.checked_sub(1).unwrap_or(last),
            Key::Down if at < last => at + 1,
            Key::Down => 0,
            Key::Tab if !ev.mods.shift && at < last => {
                self.step_into(at, tx);
                return true;
            }
            _ => return false,
        };
        tx.scroll_into_view(found_key(self.palette_at));
        tx.instant();
        true
    }

    /// Writes the folder at this place out, to go on inside it.
    fn step_into(&mut self, at: usize, tx: &mut Tx) {
        let Some(own) = self.places.get(at) else {
            return;
        };
        let shown = words::folder(&own.path, self.home_folder.as_deref());
        let slash = if shown.ends_with('/') { "" } else { "/" };
        self.palette = TextEdit::new(format!("{shown}{slash}"));
        self.palette.focused = true;
        self.find_places();
        tx.instant();
    }

    /// Takes the folder at this place, or asks the system's dialog for one.
    pub fn take_place(&mut self, at: usize, tx: &mut Tx) {
        match self.places.get(at).map(|own| own.path.clone()) {
            Some(path) => self.take_folder(&path, tx),
            None => self.browse(tx),
        }
    }

    fn take_folder(&mut self, path: &Path, tx: &mut Tx) {
        let shown = words::folder(path, self.home_folder.as_deref());
        self.form.folder = TextEdit::new(shown.clone());
        tx.announce(format!("Folder {shown}"), LiveRegion::Polite);
        self.close_folders(tx);
    }

    /// The system's own dialog for a folder.
    pub fn browse(&mut self, tx: &mut Tx) {
        let options = rune::FileDialogOptions {
            title: "Choose a folder".into(),
            directory: self.form_folder().filter(|own| own.is_dir()),
            ..rune::FileDialogOptions::default()
        };
        tx.open_folder(options, |app: &mut App, chosen, tx| {
            // Whoever went elsewhere meanwhile means that.
            if app.dialog != Some(Dialog::Folders) {
                return;
            }
            match chosen {
                Ok(Some(path)) => app.take_folder(&path, tx),
                Ok(None) => {}
                Err(why) => {
                    app.no_browse = Some(why.to_string());
                    tx.instant();
                }
            }
        });
    }
}

/// The folders that `path` can become: those in it if it is `whole`, or else its neighbours that
/// begin like it. One that is there comes first itself.
fn inside(path: &Path, whole: bool) -> Vec<Place> {
    let is = path.is_dir();
    let (folder, begins) = match (whole, path.parent(), path.file_name()) {
        (false, Some(parent), Some(name)) => (parent, name.to_string_lossy().to_lowercase()),
        _ => (path, String::new()),
    };
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<PathBuf> = entries
        .take(LOOKED)
        .filter(|own| {
            let name = own.file_name().to_string_lossy().to_lowercase();
            // One that is hidden is there for whoever writes its dot.
            name.starts_with(&begins) && (begins.starts_with('.') || !name.starts_with('.'))
        })
        .map(|own| own.path())
        .filter(|own| own != path && own.is_dir())
        .collect();
    all.sort_by_key(|own| own.to_string_lossy().to_lowercase());
    // A slash at its end is not part of its name.
    let itself = is.then(|| path.components().collect());
    let all = itself.into_iter().chain(all).take(MOST);
    all.map(|path| Place { path, used: false }).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::*;
    use super::*;

    fn folders() -> (tempfile::TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        for own in ["work/parser", "work/Paint", "work/.git", "other"] {
            std::fs::create_dir_all(root.path().join(own)).unwrap();
        }
        std::fs::write(root.path().join("work/pages"), "").unwrap();
        let path = root.path().to_path_buf();
        (root, path)
    }

    fn names(places: &[Place]) -> Vec<String> {
        let name = |own: &Place| words::name(&own.path);
        places.iter().map(name).collect()
    }

    #[test]
    fn a_folder_is_named_step_by_step() {
        let (_root, root) = folders();
        assert_eq!(names(&inside(&root.join("wo"), false)), ["work"]);
        // One that is there can be taken as it is.
        let work = inside(&root.join("work"), true);
        assert_eq!(names(&work), ["work", "Paint", "parser"]);
        // In capitals or not, and no file.
        assert_eq!(
            names(&inside(&root.join("work/PA"), false)),
            ["Paint", "parser"]
        );
        assert_eq!(names(&inside(&root.join("work/.g"), false)), [".git"]);
        assert_eq!(inside(&root.join("no/such"), true), []);
    }

    #[test]
    fn a_folder_is_chosen_by_key_and_the_message_stays() {
        let (_root, root) = folders();
        let mut rt = form();
        let home = root.clone();
        rt.update(move |app, tx| {
            app.home_folder = Some(home);
            app.edit = TextEdit::new("do it");
            app.open_folders(tx);
        });
        let mut w = Window::over(rt);
        w.waits(0.3);
        let found = w.rt.a11y_audit();
        assert!(found.is_empty(), "{found:#?}");
        w.types("~/wo");
        w.key(Key::Tab);
        assert_eq!(w.rt.state.palette.text, "~/work/");
        w.key(Key::Down);
        w.key(Key::Down);
        w.key(Key::Enter);
        w.waits(0.3);
        assert_eq!(w.rt.state.form.folder.text, "~/work/parser");
        assert!(w.rt.state.dialog.is_none() && w.rt.state.edit.focused);
        assert_eq!(w.written(), "do it");
        // It would begin with the message.
        assert!(!w.has("start"));
        // Escape leaves the folder as it is.
        w.click("folder-button");
        w.waits(0.3);
        w.types("~/other");
        w.key(Key::Escape);
        w.waits(0.3);
        assert_eq!(w.rt.state.form.folder.text, "~/work/parser");
    }

    #[test]
    fn folders_that_were_used_are_offered_and_home_is_not() {
        let (_root, root) = folders();
        let mut rt = form();
        let saved = |own: &str| Listed {
            id: own.into(),
            folder: root.join(own),
            ..Listed::default()
        };
        let sessions = vec![
            saved("work"),
            saved("gone"),
            saved(""),
            saved("work"),
            saved("other"),
        ];
        let home = root.clone();
        rt.update(move |app, tx| {
            app.home_folder = Some(home);
            app.form.folder = TextEdit::new("");
            let profiles = app.profiles().to_vec();
            app.known = Known::Is(Home {
                profiles,
                sessions,
                ..Home::default()
            });
            app.open_folders(tx);
        });
        assert_eq!(names(&rt.state.places), ["work", "other"]);
        assert!(rt.state.places.iter().all(|own| own.used));
        rt.update(|app, _| {
            app.palette = TextEdit::new("OTH");
            app.find_places();
        });
        assert_eq!(names(&rt.state.places), ["other"]);
    }
}
