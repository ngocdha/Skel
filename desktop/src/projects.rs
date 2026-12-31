//! The list of sessions: the open ones, and the saved ones under the projects that they belong to.
//! What of them is shown, and what a heading and its keys do. How it is drawn is in `view/side.rs`.

use std::collections::BTreeSet;
use std::rc::Rc;

use skel_events::one_row;

use super::*;

/// The most sessions of a project that are listed at first. With so many, a window of the usual size
/// shows two long projects and the beginning of a third.
const NEWEST: usize = 5;

/// The project of a folder.
pub struct Project {
    /// The same for every folder of the project. Its elements are called by it, since the slashes of a
    /// path would part their keys.
    pub number: usize,
    /// The folder that has its name.
    pub path: PathBuf,
    /// The same without the links in it. Two ways to one folder are one project.
    real: PathBuf,
    /// Where a new session of it begins.
    pub folder: PathBuf,
}

/// What is known of the projects, and how the person has them in the list.
#[derive(Default)]
pub struct Projects {
    /// Those of the folders that were drawn. To find out reads the disk.
    known: RefCell<BTreeMap<PathBuf, Rc<Project>>>,
    folded: BTreeSet<usize>,
    /// Those that show every session, however many they have.
    whole: BTreeSet<usize>,
    headed: Option<usize>,
}

/// A project in the list, with what is shown of it.
pub struct Shelf<'a> {
    pub project: Rc<Project>,
    /// What it is called, after as much of its path as tells it from another one here.
    pub name: String,
    /// Its saved sessions that are shown, the last used first.
    pub shown: Vec<&'a Listed>,
    /// How many there are, without those that are open.
    pub count: usize,
    pub folded: bool,
    /// They are too many to show all of them unasked.
    pub long: bool,
    /// The profile that most of its sessions have.
    usual: Option<&'a str>,
}

/// An open session in the list.
pub struct Row {
    pub own: Opened,
    /// What its project is called there.
    pub project: String,
    /// Its profile is not the one that most sessions of the project have.
    pub other: bool,
}

/// The list as it is drawn, and as the arrows go through it.
pub struct Listing<'a> {
    pub open: Vec<Row>,
    /// The pinned ones that are not open, each with what its project is called.
    pub pinned: Vec<(&'a Listed, String)>,
    pub shelves: Vec<Shelf<'a>>,
    /// The person looks for words. All that has them is shown then, and nothing can be folded.
    pub searched: bool,
    /// An open session has these words.
    pub open_has: bool,
}

/// The elements of a project: the button that folds it, the one that begins a session in it, and the
/// one that shows all of it.
pub fn fold_key(number: usize) -> String {
    format!("fold-{number}")
}

pub fn new_key(number: usize) -> String {
    format!("new-in-{number}")
}

pub fn whole_key(number: usize) -> String {
    format!("whole-{number}")
}

/// What a saved session is called in the list: by the name that the person gave it, or by what was
/// asked first.
pub fn asked(saved: &Listed) -> String {
    let own = saved.name.as_ref().unwrap_or(&saved.asked);
    let asked = one_row(own.trim());
    match asked.is_empty() {
        true => "Untitled".to_owned(),
        false => asked,
    }
}

/// The words that a saved session is found by: its name, and what was asked first also where it has one.
pub fn found_by(saved: &Listed) -> String {
    match &saved.name {
        Some(_) => format!("{} {}", asked(saved), one_row(saved.asked.trim())),
        None => asked(saved),
    }
}

/// The profile that most of these sessions have, and of several the one that was used last. The
/// sessions come in that order.
fn usual<'a>(sessions: &[&'a Listed]) -> Option<&'a str> {
    let mut counts: Vec<(&str, usize)> = vec![];
    for own in sessions.iter().filter_map(|own| own.profile.as_deref()) {
        match counts.iter_mut().find(|(name, _)| *name == own) {
            Some((_, count)) => *count += 1,
            None => counts.push((own, 1)),
        }
    }
    let most = counts.iter().map(|(_, count)| *count).max()?;
    let first = counts.into_iter().find(|(_, count)| *count == most);
    first.map(|(name, _)| name)
}

/// What the projects with these numbers and paths are called: by the last part of the path, or where
/// several have the same, by as many parts as tell them apart.
fn names(paths: BTreeMap<usize, String>) -> BTreeMap<usize, String> {
    let end = |path: &str, parts: usize| {
        let from = path.rmatch_indices('/').nth(parts - 1);
        let end = &path[from.map_or(0, |(at, _)| at + 1)..];
        // That is all there is of the topmost folder.
        if end.is_empty() { path } else { end }.to_owned()
    };
    let mut names: BTreeMap<_, _> = paths
        .iter()
        .map(|(own, path)| (*own, end(path, 1)))
        .collect();
    let longest = paths.values().map(|own| own.split('/').count()).max();
    for parts in 2..=longest.unwrap_or_default() {
        let mut same: BTreeMap<&str, usize> = BTreeMap::new();
        for name in names.values() {
            *same.entry(name).or_default() += 1;
        }
        let same: Vec<usize> = names
            .iter()
            .filter(|(_, name)| same[name.as_str()] > 1)
            .map(|(own, _)| *own)
            .collect();
        if same.is_empty() {
            break;
        }
        names.extend(same.into_iter().map(|own| (own, end(&paths[&own], parts))));
    }
    names
}

impl Projects {
    /// The project in `folder`.
    fn of(&self, folder: &Path) -> Rc<Project> {
        let mut known = self.known.borrow_mut();
        if let Some(own) = known.get(folder) {
            return own.clone();
        }
        let words::Project {
            path,
            folder: begins,
        } = words::project(folder);
        let real = path.canonicalize().unwrap_or_else(|_| path.clone());
        let same = known.values().find(|own| own.real == real);
        let next = || known.values().map(|own| own.number + 1).max();
        let own = Rc::new(Project {
            number: same.map(|own| own.number).or_else(next).unwrap_or(0),
            path,
            real,
            folder: begins,
        });
        known.insert(folder.into(), own.clone());
        own
    }
}

impl Shelf<'_> {
    /// The profile of a session, where it is another one than most sessions of the project have.
    pub fn other<'a>(&self, own: &'a Listed) -> Option<&'a str> {
        own.profile.as_deref().filter(|own| self.usual != Some(own))
    }
}

impl App {
    /// What the project in `folder` is called.
    pub fn project(&self, folder: &Path) -> String {
        words::name(&self.projects.of(folder).path)
    }

    /// The saved sessions, the last used first.
    fn saved(&self) -> &[Listed] {
        match &self.known {
            Known::Is(home) => &home.sessions,
            _ => &[],
        }
    }

    fn searches(&self) -> bool {
        !self.filter.text.trim().is_empty()
    }

    /// The list of sessions, as the person has it now.
    pub fn listing(&self) -> Listing<'_> {
        let open = self.open_sessions();
        let searched = self.searches();
        // The projects come in the order of their newest session. One that is open counts too, so that
        // no project moves when it is opened.
        let mut shelves: Vec<Shelf> = vec![];
        let (pinned, others): (Vec<_>, Vec<_>) = self.saved().iter().partition(|own| own.pinned);
        for own in others {
            let project = self.projects.of(&own.folder);
            let same = |shelf: &&mut Shelf| shelf.project.number == project.number;
            match shelves.iter_mut().find(same) {
                Some(shelf) => shelf.shown.push(own),
                None => shelves.push(Shelf {
                    name: String::new(),
                    shown: vec![own],
                    count: 0,
                    folded: !searched && self.projects.folded.contains(&project.number),
                    long: false,
                    usual: None,
                    project,
                }),
            }
        }
        let places: Vec<_> = open
            .iter()
            .map(|own| self.projects.of(&own.folder))
            .collect();
        let pins: Vec<_> = pinned
            .iter()
            .map(|own| self.projects.of(&own.folder))
            .collect();
        // An open one can have come by a link. It goes by the name that the project has in the list.
        let all = places.iter().chain(&pins);
        let all = all.chain(shelves.iter().map(|own| &own.project));
        let shown = |own: &Path| words::folder(own, self.home_folder.as_deref());
        let names = names(all.map(|own| (own.number, shown(&own.path))).collect());
        for shelf in &mut shelves {
            shelf.name = names[&shelf.project.number].clone();
            shelf.usual = usual(&shelf.shown);
        }
        let mut open_has = false;
        let open = open.into_iter().zip(places).map(|(own, place)| {
            let shelf = shelves
                .iter()
                .find(|shelf| shelf.project.number == place.number);
            let usual = shelf.and_then(|shelf| shelf.usual);
            open_has |=
                searched && self.has_words(one_row(&own.name), &own.folder, &own.profile, &place);
            Row {
                project: names[&place.number].clone(),
                other: usual.is_some_and(|usual| usual != own.profile),
                own,
            }
        });
        let open: Vec<Row> = open.collect();
        let shows = |own: &Listed, project: &Project| {
            let profile = own.profile.as_deref().unwrap_or_default();
            open.iter().all(|row| row.own.id != own.id)
                && (!searched || self.has_words(found_by(own), &own.folder, profile, project))
        };
        let pinned = pinned.into_iter().zip(&pins);
        let pinned = pinned.filter(|(own, project)| shows(own, project));
        let mut pinned: Vec<_> = pinned
            .map(|(own, project)| (own, names[&project.number].clone()))
            .collect();
        pinned.sort_by_key(|(own, _)| std::cmp::Reverse(own.used));
        for shelf in &mut shelves {
            let project = &shelf.project;
            shelf.shown.retain(|own| shows(own, project));
            shelf.count = shelf.shown.len();
        }
        shelves.retain(|own| own.count > 0);
        // Under the only project there is nothing to make room for.
        let cuts = !searched && shelves.len() > 1;
        for shelf in &mut shelves {
            // The button for a single one more would take the place of that one.
            shelf.long = cuts && !shelf.folded && shelf.count > NEWEST + 1;
            let whole = self.projects.whole.contains(&shelf.project.number);
            shelf.shown.truncate(match shelf.folded {
                true => 0,
                false if shelf.long && !whole => NEWEST,
                false => shelf.count,
            });
        }
        Listing {
            open,
            pinned,
            shelves,
            searched,
            open_has,
        }
    }

    /// Whether the filter asks for this session: by its name, its folder or that of its project as they
    /// are shown, or its profile.
    fn has_words(&self, name: String, folder: &Path, profile: &str, project: &Project) -> bool {
        let shown = |own: &Path| words::folder(own, self.home_folder.as_deref());
        let texts = [name, shown(folder), shown(&project.path), one_row(profile)];
        words::found(&self.filter.text, &texts.each_ref().map(String::as_str))
    }

    /// The elements that the arrows go through in the list, from its top.
    fn list_keys(&self, list: &Listing) -> Vec<String> {
        let open = list.open.iter().map(|own| &own.own);
        let open = open.filter(|own| !own.front && !own.leaving);
        let mut all: Vec<String> = open.map(|own| saved_key(&own.id)).collect();
        let pinned = list.pinned.iter().filter(|(own, _)| self.opens(own));
        all.extend(pinned.map(|(own, _)| saved_key(&own.id)));
        for shelf in &list.shelves {
            let number = shelf.project.number;
            all.extend((!list.searched).then(|| fold_key(number)));
            let shown = shelf.shown.iter().filter(|own| self.opens(own));
            all.extend(shown.map(|own| saved_key(&own.id)));
            all.extend(shelf.long.then(|| whole_key(number)));
        }
        all
    }

    /// Where the keys come into the list: on the first session that can be opened, or on the first
    /// heading where every project is folded.
    pub fn first_listed(&self, list: &Listing) -> Option<String> {
        let all = self.list_keys(list);
        let first = all.iter().find(|own| own.starts_with(&saved_key("")));
        first.or(all.first()).cloned()
    }

    /// Folds a project, or unfolds it. It stays so while the window is open.
    pub fn fold_project(&mut self, number: usize, tx: &mut Tx) {
        if !self.projects.folded.remove(&number) {
            self.projects.folded.insert(number);
        }
        tx.instant();
    }

    /// Lists every session of a project, or only the newest again.
    pub fn show_whole(&mut self, number: usize, tx: &mut Tx) {
        let opens = self.projects.whole.insert(number);
        if !opens {
            self.projects.whole.remove(&number);
            // The end of a long list can be far under its heading.
            tx.scroll_into_view(fold_key(number));
        } else if tx.by_keys() {
            // The keys go on where the list ended before.
            let list = self.listing();
            let shelf = list.shelves.iter().find(|own| own.project.number == number);
            let more = shelf.and_then(|own| own.shown.get(NEWEST..));
            if let Some(next) = more.and_then(|own| own.iter().find(|own| self.opens(own))) {
                tx.focus_when_shown(saved_key(&next.id), true);
            }
        }
        tx.instant();
    }

    /// Takes the list away in a window where it lies over the rest.
    pub fn close_list(&mut self) {
        if !self.wide() {
            self.side = self.side.filter(|open| !open);
        }
    }

    /// The form of a new session in `folder`. What was written for one goes along, as it does when the
    /// folder is chosen there.
    pub fn fresh_in(&mut self, folder: &Path, tx: &mut Tx) {
        let shown = words::folder(folder, self.home_folder.as_deref());
        self.form.folder = TextEdit::new(shown.clone());
        self.fresh(tx);
        // The form says it too, but not to whoever only hears it.
        if !folder.is_dir() {
            tx.announce(
                format!("The folder {shown} doesn't exist"),
                LiveRegion::Assertive,
            );
        }
    }

    /// The keys come to the heading of a project or to the button there, or go. Tab goes to that button
    /// only from its heading. The list would else have a stop for every project.
    pub fn heading_has(&mut self, number: usize, has: bool, tx: &mut Tx) {
        match has {
            true => self.projects.headed = Some(number),
            false => drop(self.projects.headed.take_if(|own| *own == number)),
        }
        tx.instant();
    }

    /// The project that has the keys on its heading, or on the button there.
    pub fn headed(&self) -> Option<usize> {
        self.projects.headed
    }

    /// A key in a project of the list. As in a tree of files, Left goes to the heading and then folds it.
    /// Right unfolds it and then goes to its button.
    pub fn project_key(&mut self, number: usize, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let bare = !(ev.mods.shift || ev.mods.ctrl || ev.mods.alt || ev.mods.cmd || ev.mods.logo);
        if !bare || self.searches() {
            return false;
        }
        let (fold, new) = (fold_key(number), new_key(number));
        let on_fold = tx.focused() == Some(fold.as_str());
        let on_new = tx.focused() == Some(new.as_str());
        let folded = self.projects.folded.contains(&number);
        let to = match ev.key {
            Key::Left if !on_fold => Some(fold),
            Key::Left if !folded => None,
            Key::Right if on_fold && folded => None,
            Key::Right if on_fold => Some(new),
            // The arrows pass the button by, so from there they go on as from the heading.
            Key::Up | Key::Down if on_new => {
                let mut all = self.list_keys(&self.listing());
                if ev.key == Key::Up {
                    all.reverse();
                }
                let next = all.into_iter().skip_while(|own| *own != fold).nth(1);
                Some(next.unwrap_or(fold))
            }
            _ => return false,
        };
        match to {
            Some(to) => tx.focus(to, true),
            None => self.fold_project(number, tx),
        }
        tx.instant();
        true
    }
}

#[cfg(test)]
#[path = "projects_tests.rs"]
mod tests;
