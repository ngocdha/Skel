//! The changes of a session beside it: when the engine is asked what differs, what of it is in the view,
//! what the person has seen, and how the work of a worktree gets into their checkout. All of it is drawn
//! in `view/changes.rs`.

use std::collections::BTreeSet;
use std::collections::HashSet;
use std::rc::Rc;

use rune::ScrollAnchor;
use rune_kit::diff::LineRange;
use skel_events::Change;
use skel_events::Finish;
use skel_events::printable;
use skel_events::window::Apart;
use skel_events::window::Brought;
use skel_events::window::Compared;

use super::*;
use crate::card::QUIET;
use crate::changes::Scope;
use crate::changes::Sheet;
use crate::changes::Spot;
use crate::changes::last;
use crate::changes::near_name;
use crate::narrow::Narrow;
use crate::narrow::Narrowed;
use crate::notes::NOTE;
use crate::seen::Marks;

/// What scrolls the changed lines, and their rows in it.
const PORT: &str = "changes-view/scroll-scroll-area/scroll";
const ROWS: &str = "changes-view/scroll-scroll-area/scroll/rows";
/// The most rows on the screen among which one is looked for that is still there.
const MOST: usize = 60;
/// How far a page goes in the list of files.
const PAGE: usize = 6;

/// The list of the files.
pub const FILES: &str = "changes-files";
/// The height of a file in it.
pub const FILE: f32 = 28.0;
/// The most files that it shows at once, and the most of the window that it takes for them.
const SHOWN: f32 = 6.0;
const SHARE: f32 = 0.22;

/// Whether the engine is asked what differs. It looks at every file for that, so it is asked once at a
/// time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Asks {
    #[default]
    Not,
    Once,
    /// Something happened since then, and it is asked once more after its answer.
    Again,
}

/// What a yes to bringing the work back would be about.
#[derive(Clone, Debug, PartialEq)]
pub struct About {
    pub apart: Apart,
}

/// The question whether the work goes into the person's checkout.
pub struct Asked {
    /// `None` once there is nothing to bring any more.
    pub about: Option<About>,
    /// From when a yes counts; `None` until this was on the screen.
    from: Option<f64>,
    /// It is not what they were asked first.
    pub changed: bool,
}

/// What the window keeps of the changes of one session.
#[derive(Default)]
pub struct Review {
    /// What the person chose to look at.
    pub scope: Scope,
    /// What is in the view.
    pub sheet: Sheet,
    /// What it was made of, where the engine has told of others since.
    had: Option<Vec<Change>>,
    /// The files whose lines are not told, as they are named here.
    pub untold: Vec<String>,
    /// How many files Skel edited of which the engine told nothing, and those of them that are outside the
    /// session's folder. It does not look there, nor at what Git ignores.
    pub others: usize,
    outside: Vec<PathBuf>,
    asks: Asks,
    /// How many edits there were when it was asked, and when it was asked for what it told last.
    asked_at: usize,
    told_at: usize,
    marks: Marks,
    /// The marks that are on the disk, until they are here, and whether others were set meanwhile. Those
    /// are written only with them.
    saved: Option<mpsc::Receiver<Marks>>,
    late: bool,
    /// The marks are others than those that the view was made with.
    marked: bool,
    /// The row at which the view goes on once it is shown again.
    place: Option<Spot>,
    /// The view does not know which rows are on the screen, and has to.
    pub blind: bool,
    /// The keys were for the lines before there were any.
    waits: bool,
    /// The list of files is folded.
    pub folded: bool,
    /// The one that the keys are at in it, and whether they are there.
    at: Option<String>,
    pub keyed: bool,
    pub asked: Option<Asked>,
    /// The work is being brought back.
    pub brings: bool,
    /// What the person wants to see of the changes.
    pub narrow: Narrow,
    /// What the view was made of, where that is not all of them.
    pub narrowed: Option<Narrowed>,
    /// The commit that is being written, and what became of the last one.
    pub commit: super::Commits,
}

impl Review {
    /// Which list is in the view: `None` until the engine has answered. Where it could not compare
    /// anything that is the edits.
    fn shows(&self, compared: Option<&Compared>, live: bool) -> Option<Scope> {
        match (self.scope, compared) {
            (Scope::Began, None) if live => None,
            (Scope::Began, Some(own)) if own.fault.is_none() => Some(Scope::Began),
            _ => Some(Scope::Edits),
        }
    }

    /// Whether the view has all that differs, whoever changed it.
    pub fn shows_all(&self) -> bool {
        self.sheet.scope == Some(Scope::Began)
    }

    /// The names in the list of files, in its order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let files = self.sheet.entries.iter().map(|own| own.name.as_str());
        files.chain(self.untold.iter().map(String::as_str))
    }

    /// How many there are.
    pub fn len(&self) -> usize {
        self.sheet.entries.len() + self.untold.len()
    }

    /// The one at this place. The list asks for every one of them in each frame.
    pub fn name(&self, at: usize) -> Option<&str> {
        let own = self.sheet.entries.get(at).map(|own| &own.name);
        let untold = || self.untold.get(at.checked_sub(self.sheet.entries.len())?);
        own.or_else(untold).map(String::as_str)
    }

    /// How high that list is in a window of this height. One of the files is cut where there are more, so
    /// that it is seen.
    pub fn tall(&self, window: f32) -> f32 {
        let count = if self.folded { 0 } else { self.len() } as f32;
        let most = (window * SHARE / FILE).floor().clamp(2.0, SHOWN);
        let files = if count > most { most + 0.5 } else { count };
        files * FILE
    }

    /// The place of the keys in that list.
    pub fn marked(&self) -> usize {
        let at = self.at.as_deref();
        self.names().position(|own| Some(own) == at).unwrap_or(0)
    }
}

impl Talk {
    /// Takes what the engine says differs now. Whether something happened since it was asked.
    pub fn compares(&mut self, own: Compared) -> bool {
        let review = &mut self.review;
        review.told_at = review.asked_at;
        let edits = match own.fault {
            None => self.changes.get(..review.told_at).unwrap_or_default(),
            Some(_) => &[],
        };
        let names = |own: &'_ Change| [Some(own.path.clone()), own.moved_to.clone()];
        let told = own.changes.iter().flat_map(names).flatten();
        let told: HashSet<PathBuf> = told.chain(own.untold.iter().cloned()).collect();
        let undone = &self.undone;
        let edits = edits.iter().filter(|own| !undone.contains(own));
        let others = edits.flat_map(names).flatten();
        let others: HashSet<PathBuf> = others.filter(|own| !told.contains(own)).collect();
        review.others = others.len();
        let cwd = &self.session.cwd;
        let others = others.into_iter().filter(|own| !own.starts_with(cwd));
        review.outside = others.collect();
        let before = self.compared.replace(own);
        if review.had.is_none() && review.sheet.scope == Some(Scope::Began) {
            review.had = before.map(|own| own.changes);
        }
        std::mem::take(&mut review.asks) == Asks::Again
    }

    /// Takes what became of the work that was to be brought back.
    pub fn brings(&mut self, own: Brought) {
        self.brought = Some(own);
        self.review.brings = false;
    }

    /// What differs, the files of which no lines are told, and what Skel edited where the engine did not
    /// look or since it did.
    fn since_it_began(&self) -> (&[Change], &[PathBuf], &[Change]) {
        let compared = self.compared.as_ref().filter(|own| own.fault.is_none());
        let since = if compared.is_some() {
            self.review.told_at
        } else {
            0
        };
        let since = self.changes.get(since..).unwrap_or_default();
        let (differ, untold) = compared.map_or((&[][..], &[][..]), |own| {
            (own.changes.as_slice(), own.untold.as_slice())
        });
        (differ, untold, since)
    }

    /// How many files are changed: those that differ, and what Skel edited since.
    pub fn changed(&self) -> usize {
        let (differ, untold, since) = self.since_it_began();
        let outside = &self.review.outside;
        if since.is_empty() {
            return differ.len() + untold.len() + outside.len();
        }
        let files = differ.iter().chain(since).map(last);
        let files: HashSet<&Path> = files.chain(outside.iter().map(PathBuf::as_path)).collect();
        files.len() + untold.len()
    }

    /// The same files by their paths, in the order of those.
    pub fn changed_files(&self) -> Vec<&Path> {
        let (differ, untold, since) = self.since_it_began();
        let files = differ.iter().chain(since).map(last);
        let others = self.review.outside.iter().chain(untold);
        let files: BTreeSet<&Path> = files.chain(others.map(PathBuf::as_path)).collect();
        files.into_iter().collect()
    }

    /// The changes that the view was made of.
    fn drawn(&self) -> &[Change] {
        if let Some(own) = &self.review.narrowed {
            return &own.changes;
        }
        match self.review.sheet.scope {
            None => &[],
            Some(Scope::Edits) => &self.changes,
            Some(Scope::Began) => {
                let compared = self.compared.as_ref().map(|own| &own.changes);
                let own = self.review.had.as_ref().or(compared);
                own.map_or(&[], Vec::as_slice)
            }
        }
    }
}

/// Whether a step that ended like this may have changed a file.
pub fn may_change(finish: &Finish) -> bool {
    !matches!(finish, Finish::Read(_) | Finish::Declined(_))
}

impl App {
    // ---- what differs ----------------------------------------------------------------------

    /// Whether they are beside the session, or over it. Another tab can be in front of them.
    pub fn shows_changes(&self) -> bool {
        self.changes && self.beside.front().is_none()
    }

    /// Asks the engine what differs, or once more after the answer that it owes.
    pub(super) fn ask_changes(&mut self) {
        let live = self.stage == Stage::Live && self.engine.is_some();
        let Some(talk) = self.talk.as_mut().filter(|_| live) else {
            return;
        };
        let asks = &mut talk.review.asks;
        if *asks != Asks::Not {
            *asks = Asks::Again;
            return;
        }
        *asks = Asks::Once;
        talk.review.asked_at = talk.changes.len();
        self.compare();
    }

    /// A session is here for the first time.
    pub(super) fn begin_changes(&mut self) {
        let Some(talk) = &mut self.talk else { return };
        let session = &talk.session.thread_id;
        talk.review.marks = self.seen.of(session).unwrap_or_default();
        let wake = self.wake.clone();
        talk.review.saved = wake.and_then(|wake| self.seen.read(session, wake));
        self.ask_changes();
    }

    /// The session comes to the front again.
    pub(super) fn bring_changes(&mut self) {
        if let Some(talk) = &mut self.talk {
            // The keys and the question were for the screen as it was.
            talk.review.keyed = false;
            talk.review.asked = None;
            talk.review.commit.open = false;
            self.past.names = TextEdit::new(&talk.review.narrow.words);
        }
        // Else that comes as they are drawn.
        if !self.shows_changes() {
            self.ask_changes();
        }
    }

    /// The changes are shown, or those of another session in their place. They are where they were left.
    pub(super) fn open_changes(&mut self, tx: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            talk.review.waits = false;
        }
        self.renew_changes(&[], tx);
        let Some(talk) = &mut self.talk else { return };
        let shown = &mut self.changes_shown.state;
        let place = talk.review.place.take().or_else(|| Spot::first(shown));
        talk.review.blind = place.is_some_and(|own| own.line.is_some());
        match place.and_then(|own| Some((own.key(shown)?, own.under))) {
            Some((row, under)) => hold(&row, under, tx),
            // What was there before may have been further down.
            None => tx.scroll_to_instant(PORT, 0.0, 0.0),
        }
        self.ask_changes();
    }

    /// Keeps where they are to a part of a line, before they are gone from the screen. By the time that the
    /// answer comes the session can be aside.
    pub(super) fn leave_changes(&mut self, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else {
            return;
        };
        talk.review.place = None;
        self.notes.edit.focused = false;
        let run = talk.run.clone();
        tx.read_anchors(
            ROWS,
            MOST,
            move |app: &mut App, rows: Vec<ScrollAnchor>, _| {
                let spot = |own: &ScrollAnchor| Spot::of(&own.key, own.viewport_relative_start());
                let spot = rows.iter().find_map(spot);
                let mut talks = app.asides.iter_mut().filter_map(|own| own.talk_of(&run));
                let talk = app.talk.as_mut().filter(|talk| talk.run == run);
                // Another answer can have come meanwhile, which moved it.
                if let Some(talk) = talk.or_else(|| talks.next())
                    && talk.review.place.is_none()
                {
                    talk.review.place = spot;
                }
            },
        );
    }

    /// The engine told what differs, or Skel edited a file. What the person reads stays where it is on the
    /// screen, so it is looked for there first.
    pub(super) fn redraw_changes(&mut self, tx: &mut Tx) {
        // While it is not shown there is time until it is.
        let shown = self.shows_changes();
        let Some(talk) = self.talk.as_mut().filter(|_| shown) else {
            return;
        };
        // They went on, and keep the keys. While the rows are read nobody knows where those are.
        talk.review.waits &= tx.focused() == Some("changes-close");
        tx.read_anchors(
            ROWS,
            MOST,
            |app: &mut App, rows: Vec<ScrollAnchor>, tx: &mut Tx| {
                let spot = |own: &ScrollAnchor| Spot::of(&own.key, own.viewport_relative_start());
                let spots: Vec<Spot> = rows.iter().filter_map(spot).collect();
                app.renew_changes(&spots, tx);
            },
        );
    }

    /// Puts what there is now into the view, where that is something else. `spots` are the rows on the
    /// screen, if it is shown.
    fn renew_changes(&mut self, spots: &[Spot], tx: &mut Tx) {
        let live = self.stage == Stage::Live;
        let window = self.height.get();
        let Some(talk) = &mut self.talk else { return };
        let tall = talk.review.tall(window);
        let scope = talk.review.shows(talk.compared.as_ref(), live);
        let commented: Vec<String> = self.notes.places().map(|own| own.file.clone()).collect();
        let paths = commented.iter().map(|own| talk.review.sheet.path(own));
        let paths: Vec<String> = paths.map(str::to_owned).collect();
        let narrow = Some(&talk.review.narrow).filter(|own| own.is_on());
        let narrowed = narrow.map(|own| own.of(in_scope(talk, scope), &talk.session.cwd, &paths));
        let known = {
            let now = narrowed.as_ref().map(|own| own.changes.as_slice());
            let now = now.unwrap_or_else(|| in_scope(talk, scope));
            // Those of a list that is not all of the edits are told apart by nothing but their place.
            let all = narrowed.is_none() && talk.review.narrowed.is_none();
            let same = scope.filter(|own| all || *own != Scope::Edits);
            talk.review.sheet.known(same, talk.drawn(), now)
        };
        let untold = talk.compared.as_ref().map(|own| &own.untold);
        let untold = untold.filter(|_| scope == Some(Scope::Began)).into_iter();
        let untold = untold
            .flatten()
            .map(|own| near_name(own, &talk.session.cwd));
        let untold = untold.filter(|own| talk.review.narrow.has_untold(own));
        talk.review.untold = untold.collect();
        let commented = self.notes.places().map(|own| own.file.as_str());
        let unused = talk.review.sheet.has_unused(commented);
        let marked = std::mem::take(&mut talk.review.marked);
        let news = talk.review.sheet.is_news(scope, &known);
        let was_narrowed = std::mem::replace(&mut talk.review.narrowed, narrowed).is_some();
        if !(news || unused || marked || was_narrowed != talk.review.narrowed.is_some()) {
            talk.review.had = None;
            return;
        }

        let Talk {
            review,
            compared,
            changes,
            session,
            ..
        } = talk;
        let now = match (scope, compared) {
            _ if let Some(own) = &review.narrowed => own.changes.as_slice(),
            (Some(Scope::Edits), _) => changes.as_slice(),
            (Some(Scope::Began), Some(own)) => own.changes.as_slice(),
            _ => &[],
        };
        review.had = None;
        let same = review.sheet.scope == scope;
        let shown = &mut self.changes_shown;
        let before = review.sheet.entries.iter().enumerate();
        let before: Vec<(bool, bool)> = before
            .map(|(at, own)| (own.seen, shown.state.collapsed(at)))
            .collect();
        let (line, last_line) = (shown.state.cursor(), self.last_line);
        let selected = shown.state.selection();
        let place = match spots.is_empty() {
            true => review.place.or_else(|| Spot::first(&shown.state)),
            false => None,
        };
        let files = shown.take_files();
        let places = self.notes.places();
        let (files, mut moves) =
            review
                .sheet
                .renew(scope, (now, &known), files, &session.cwd, places);
        let entries = &mut review.sheet.entries;
        for own in entries.iter_mut() {
            if let Some(at) = own.at
                && (marked || known[at].is_none())
            {
                own.seen = review.marks.has(&now[at]);
            }
        }
        // One that the person folded stays so. One that was folded as seen stands open once it is another.
        let mut was = vec![None; entries.len()];
        for (from, own) in before.into_iter().enumerate().filter(|_| same) {
            if let Some(to) = moves.file(from) {
                was[to] = Some(own);
            }
        }
        let folded = entries.iter().zip(was).enumerate();
        let folded = folded.filter(|(_, (own, was))| match was {
            Some((seen, folded)) if *seen == own.seen => *folded,
            _ => own.seen,
        });
        let folded: Vec<usize> = folded.map(|(at, _)| at).collect();
        shown.set_shared_files(Rc::new(files));
        let files = shown.state.shared_files();
        let shown = &mut shown.state;
        changes::fold(shown, &folded);

        // What was marked is marked again, by the file and the line.
        let selected = selected.and_then(|own| {
            let mut end = |at| moves.line(&files, DiffLine { file: own.file, at }, false);
            let (start, end) = (end(own.start)?, end(own.end)?);
            Some(LineRange {
                file: start.file,
                start: start.at,
                end: end.at,
            })
        });
        shown.set_selection(selected);
        self.last_line = last_line.and_then(|own| moves.line(&files, own, true));
        if let Some(own) = line {
            shown.set_cursor(moves.line(&files, own, true));
            if shown.cursor().is_none() {
                // Its file is folded or gone, so the next one has the keys.
                let next = moves.near(own.file);
                let next = next.and_then(|file| changes::first(shown, file));
                shown.set_cursor(next.or_else(|| changes::first(shown, 0)));
            }
        }

        // The first row that is still there stays where it was. Without any, the file is what they read.
        let rows = place.as_ref().map_or(spots, std::slice::from_ref);
        let mut stays = |own: &Spot| {
            let now = match own.line {
                None => Spot {
                    file: moves.file(own.file)?,
                    ..*own
                },
                Some(at) => {
                    let file = own.file;
                    let now = moves.line(&files, DiffLine { file, at }, false)?;
                    Spot {
                        file: now.file,
                        line: Some(now.at),
                        ..*own
                    }
                }
            };
            Some((now, now.key(shown)?))
        };
        let stays = rows.iter().find_map(&mut stays).or_else(|| {
            let now = Spot {
                file: moves.near(rows.first()?.file)?,
                line: None,
                under: 0.0,
            };
            Some((now, now.key(shown)?))
        });
        review.place = None;
        match stays {
            Some((now, _)) if spots.is_empty() => review.place = Some(now),
            Some((mut now, row)) => {
                review.blind = now.line.is_some();
                // The list of files is over them. As it grows they would go down with it, and here they can go
                // up as much.
                if now.line.is_some() || now.under < 0.0 {
                    now.under -= f64::from(review.tall(window) - tall);
                }
                // A row that kept its key is held by the list, which also goes on scrolling.
                if spots.first() != Some(&now) {
                    hold(&row, now.under, tx);
                }
            }
            None if spots.is_empty() => {}
            None => tx.scroll_to_instant(PORT, 0.0, 0.0),
        }
        let waits = std::mem::take(&mut review.waits);
        let none = review.sheet.entries.is_empty();
        self.mark_lines(selected, tx);
        if self.shows_changes() {
            if waits && !none || self.lines_have_keys && none {
                self.enter_changes(tx);
            }
            if self.notes.writes.is_some() && self.notes.edit.focused {
                tx.focus_when_shown(NOTE, false);
            }
        }
        tx.instant();
    }

    /// The keys were to go to the lines, and there are none.
    pub(super) fn no_lines(&mut self) -> &'static str {
        let Some(talk) = &mut self.talk else {
            return "changes-close";
        };
        let review = &mut talk.review;
        // Else each file is folded, or has no lines.
        review.waits = review.folded || review.len() == 0;
        if review.waits { "changes-close" } else { FILES }
    }

    /// The person wants to see others of them.
    pub fn narrow_changes(&mut self, set: impl FnOnce(&mut Narrow), tx: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            set(&mut talk.review.narrow);
        }
        self.redraw_changes(tx);
        tx.instant();
    }

    /// What they write of the names is what is looked for.
    pub fn name_changes(&mut self, tx: &mut Tx) {
        let words = self.past.names.text.clone();
        self.narrow_changes(|own| own.words = words, tx);
    }

    /// All of them are shown again.
    pub fn show_all_changes(&mut self, tx: &mut Tx) {
        self.past.names = TextEdit::new("");
        self.narrow_changes(|own| *own = Narrow::default(), tx);
    }

    pub fn choose_scope(&mut self, scope: Scope, tx: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            talk.review.scope = scope;
        }
        self.redraw_changes(tx);
        // It may be another one by now, and where there was a fault it is tried again.
        self.ask_changes();
        tx.instant();
    }

    pub(super) fn poll_changes(&mut self, before: f64, tx: &mut Tx) -> bool {
        let shown = self.shows_changes();
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let review = &mut talk.review;
        let mut changed = false;
        let saved = review.saved.as_ref().map(mpsc::Receiver::try_recv);
        if let Some(own) = saved.filter(|own| *own != Err(mpsc::TryRecvError::Empty)) {
            review.saved = None;
            if let Ok(own) = own {
                review.marks.join(own);
                review.marked = true;
            }
            if std::mem::take(&mut review.late) {
                let session = &talk.session;
                self.seen
                    .keep(&session.thread_id, &review.marks, session.keeps);
            }
        }
        // It was told in the frame before, or not at all.
        if std::mem::take(&mut review.blind) {
            changed |= self.changes_shown.state.visible_rows().is_empty();
        }
        // A yes counts from some moment on, and that is drawn.
        if let Some(from) = review.asked.as_ref().and_then(|own| own.from) {
            changed |= before < from && from <= self.clock;
        }
        let unused = {
            let commented = self.notes.places().map(|own| own.file.as_str());
            review.sheet.has_unused(commented)
        };
        if shown && (review.marked || unused) {
            self.redraw_changes(tx);
            changed = true;
        }
        changed
    }

    // ---- what the person has seen ----------------------------------------------------------

    /// Marks the file that is called so in the view as seen, or takes the mark back. A seen file is folded.
    /// Whether it is seen now.
    pub fn see(&mut self, name: &str, tx: &mut Tx) -> bool {
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let sheet = &talk.review.sheet;
        let nth = sheet.place(name);
        let own = nth.and_then(|nth| Some((nth, sheet.entries[nth].at?)));
        let Some((nth, change)) = own.and_then(|(nth, at)| Some((nth, talk.drawn().get(at)?)))
        else {
            return false;
        };
        let seen = !sheet.entries[nth].seen;
        // An edit can be made twice, and is seen with the other one.
        let drawn = talk.drawn();
        let of = |at: Option<usize>| at.and_then(|at| drawn.get(at)) == Some(change);
        let same: Vec<usize> = (0..sheet.entries.len())
            .filter(|nth| of(sheet.entries[*nth].at))
            .collect();
        let mut marks = talk.review.marks.clone();
        marks.set(change, seen);
        let review = &mut talk.review;
        review.marks = marks;
        for nth in same {
            review.sheet.entries[nth].seen = seen;
            self.changes_shown.state.set_collapsed(nth, seen);
        }
        let session = &talk.session;
        review.late = review.saved.is_some();
        if !review.late {
            self.seen
                .keep(&session.thread_id, &review.marks, session.keeps);
        }
        let shown = &mut self.changes_shown.state;
        if seen && shown.visible_file() == nth {
            // They were in the middle of it, and see its name now.
            shown.scroll_to_file(nth, tx);
        }
        let (count, all) = review.sheet.progress();
        let what = if seen { "seen" } else { "not seen" };
        let said = format!("{name} {what}. {count} of {all} seen");
        tx.announce(said, LiveRegion::Polite);
        tx.instant();
        seen
    }

    /// The key for that, on the lines. The next file that is not seen has the keys then.
    pub(super) fn see_here(&mut self, tx: &mut Tx) {
        let line = self.changes_shown.state.cursor();
        let sheet = self.talk.as_ref().map(|talk| &talk.review.sheet);
        let own = line.and_then(|line| Some((line.file, sheet?.entries.get(line.file)?)));
        let Some((nth, name)) = own.map(|(nth, own)| (nth, own.name.clone())) else {
            return;
        };
        if tx.key_repeat() || !self.see(&name, tx) {
            return;
        }
        let Some(talk) = &self.talk else { return };
        let entries = &talk.review.sheet.entries;
        let open = |at: &usize| entries[*at].at.is_some() && !entries[*at].seen;
        let next = (nth + 1..entries.len()).chain(0..nth).find(open);
        if let Some(next) = next {
            self.go_to_file(next, tx);
        }
    }

    /// Puts the keys on the first line of this file, which stands open then.
    fn go_to_file(&mut self, nth: usize, tx: &mut Tx) {
        let shown = &mut self.changes_shown.state;
        shown.set_collapsed(nth, false);
        let line = changes::first(shown, nth).filter(|own| own.file == nth);
        shown.set_cursor(line);
        shown.scroll_to_file(nth, tx);
    }

    /// Shows the file that is called so. With `keys` they go to its lines.
    pub fn show_file(&mut self, name: &str, keys: bool, tx: &mut Tx) {
        let sheet = self.talk.as_ref().map(|talk| &talk.review.sheet);
        let Some(nth) = sheet.and_then(|own| own.place(name)) else {
            return;
        };
        let line = self.changes_shown.state.cursor();
        self.go_to_file(nth, tx);
        let shown = &mut self.changes_shown.state;
        self.last_line = shown.cursor();
        match keys {
            true => self.enter_changes(tx),
            // A line is marked only for the keys.
            false => shown.set_cursor(line),
        }
        tx.instant();
    }

    pub fn fold_files(&mut self, tx: &mut Tx) {
        if let Some(talk) = &mut self.talk {
            talk.review.folded = !talk.review.folded;
        }
        tx.instant();
    }

    /// The keys come to the list of files, or go. They begin at the file that was read.
    pub fn files_have(&mut self, has: bool, tx: &mut Tx) {
        let file = self.last_line.map(|own| own.file);
        let file = file.unwrap_or(self.changes_shown.state.visible_file());
        if let Some(talk) = &mut self.talk {
            let review = &mut talk.review;
            review.keyed = has;
            if has && !review.names().any(|own| Some(own) == review.at.as_deref()) {
                let first = review.name(file).map(str::to_owned);
                review.at = first;
            }
        }
        tx.instant();
    }

    /// A key in the list of files.
    pub fn files_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let mods = ev.mods;
        if mods.shift || mods.ctrl || mods.alt || mods.cmd || mods.logo {
            return false;
        }
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let review = &mut talk.review;
        let (at, last) = (review.marked(), review.len().saturating_sub(1));
        let name = review.name(at).unwrap_or_default().to_owned();
        let to = match &ev.key {
            Key::Up => at.saturating_sub(1),
            Key::Down => at + 1,
            Key::PageUp => at.saturating_sub(PAGE),
            Key::PageDown => at + PAGE,
            Key::Home => 0,
            Key::End => last,
            // The key that did it may still be down.
            Key::Text(own) if own == " " || own == "v" => {
                if !tx.key_repeat() {
                    self.see(&name, tx);
                }
                return true;
            }
            Key::Enter => {
                if !tx.key_repeat() {
                    self.show_file(&name, true, tx);
                }
                return true;
            }
            Key::Escape if !self.over() && !self.escape_says_no() => {
                self.focus(tx);
                tx.instant();
                return true;
            }
            _ => return false,
        };
        let name = review.name(to.min(last)).map(str::to_owned);
        if let Some(own) = &name {
            tx.scroll_into_view_in(FILES, file_key(own));
        }
        review.at = name;
        tx.instant();
        true
    }

    // ---- into the person's checkout --------------------------------------------------------

    /// What can be brought back, if there is anything.
    pub fn about(&self) -> Option<About> {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live)?;
        let own = talk.compared.as_ref()?;
        let apart = own.apart.clone()?;
        // Where all of it is there already, that is said beside what differs.
        let any = apart.files > 0 || !own.changes.is_empty() || !own.untold.is_empty();
        // Without a comparison nobody can see what it is.
        (any && own.fault.is_none()).then_some(About { apart })
    }

    /// Asks whether the work is to go into the person's checkout.
    pub fn ask_bring_back(&mut self, tx: &mut Tx) {
        let about = self.about().filter(|own| own.apart.blocked.is_none());
        let Some(talk) = &mut self.talk else { return };
        if about.is_none() || talk.review.brings || tx.key_repeat() {
            return;
        }
        // Skel's own edits are not all of it, and a yes is for what they could see.
        if !talk.review.shows_all() {
            return self.choose_scope(Scope::Began, tx);
        }
        talk.review.asked = Some(Asked {
            about,
            from: None,
            changed: false,
        });
        self.edit.focused = false;
        self.dialog = Some(Dialog::BringBack);
        tx.focus_when_shown("bring-not", true);
        self.watch_bring_back(tx);
        tx.instant();
    }

    /// Waits until the question is on the screen as it is now. Until then no yes can be meant for it.
    pub(super) fn watch_bring_back(&mut self, tx: &mut Tx) {
        let asked = self
            .talk
            .as_mut()
            .and_then(|talk| talk.review.asked.as_mut());
        let Some(asked) = asked.filter(|_| self.dialog == Some(Dialog::BringBack)) else {
            return;
        };
        asked.from = None;
        let about = asked.about.clone();
        tx.after_presented(move |app: &mut App, outcome, tx| {
            if matches!(outcome, rune::PresentedOutcome::Presented(_)) {
                app.bring_back_shown(about.as_ref(), tx);
            }
        });
    }

    /// The question was on the screen, and was about this.
    pub fn bring_back_shown(&mut self, about: Option<&About>, tx: &mut Tx) {
        let from = self.clock + QUIET;
        let asked = self
            .talk
            .as_mut()
            .and_then(|talk| talk.review.asked.as_mut());
        if let Some(asked) = asked.filter(|own| own.about.as_ref() == about) {
            tx.wake_at(*asked.from.get_or_insert(from));
        }
    }

    /// The question shows how the work stands now. A yes to what it was before does not count.
    fn ask_bring_back_anew(&mut self, tx: &mut Tx) {
        let about = self.about();
        let open = self.dialog == Some(Dialog::BringBack);
        let asked = self
            .talk
            .as_mut()
            .and_then(|talk| talk.review.asked.as_mut());
        let Some(asked) = asked.filter(|own| open && own.about != about) else {
            return;
        };
        asked.about = about;
        asked.changed = true;
        let said = "The work changed. The question is about what there is now.";
        tx.announce(said.to_owned(), LiveRegion::Assertive);
        self.watch_bring_back(tx);
    }

    /// Whether a yes to the question counts by now.
    pub fn bring_back_counts(&self) -> bool {
        let asked = self
            .talk
            .as_ref()
            .and_then(|talk| talk.review.asked.as_ref());
        let from = asked.and_then(|own| own.from);
        from.is_some_and(|from| self.clock >= from)
    }

    /// The person's yes, to the work with this digest.
    pub fn bring_back(&mut self, digest: &str, tx: &mut Tx) {
        let counts = self.bring_back_counts();
        let now = self.clock;
        let Some(talk) = &mut self.talk else { return };
        let Some(asked) = &mut talk.review.asked else {
            return;
        };
        if !counts {
            // Someone still clicks, and so did not read it yet.
            asked.from = asked.from.map(|_| now + QUIET);
            if let Some(from) = asked.from {
                tx.wake_at(from);
            }
            return;
        }
        let apart = asked.about.as_ref().map(|own| &own.apart);
        if !apart.is_some_and(|own| own.digest == digest && own.blocked.is_none()) {
            return;
        }
        let (run, digest) = (talk.run.clone(), digest.to_owned());
        talk.review.brings = true;
        talk.brought = None;
        self.leave_bring_back(tx);
        match &self.engine {
            Some(engine) => drop(engine.say(Up::Bring { run, digest })),
            // Only the made-up session has none.
            None => {
                let done = self.about().map(|own| demo::brought(&own.apart));
                done.into_iter().for_each(|own| self.hear_brought(own, tx));
            }
        }
    }

    /// The question is closed.
    pub fn leave_bring_back(&mut self, tx: &mut Tx) {
        self.dialog = None;
        if let Some(talk) = &mut self.talk {
            talk.review.asked = None;
        }
        self.give_back_keys(tx);
        tx.instant();
    }

    pub(super) fn hear_brought(&mut self, own: Brought, tx: &mut Tx) {
        tx.announce(self.brought_words(&own), LiveRegion::Polite);
        if let Some(talk) = &mut self.talk {
            talk.brings(own);
        }
        self.ask_changes();
    }

    /// What became of the work that was to be brought back.
    pub fn brought_words(&self, own: &Brought) -> String {
        match own {
            Brought::Done { into, files } => {
                let into = words::folder(into, self.home_folder.as_deref());
                let files = match files {
                    1 => "1 file is".to_owned(),
                    files => format!("{files} files are"),
                };
                format!("{files} changed in {into} now. Nothing is committed there.")
            }
            Brought::Refused { why } => format!("Nothing was brought there. {}", printable(why)),
        }
    }

    // ---- back to before a turn --------------------------------------------------------------

    /// Asks whether what a turn did to a file is to be undone.
    pub fn ask_undo(&mut self, row: &str, file: &str, tx: &mut Tx) {
        let Some(talk) = self.talk.as_ref().filter(|_| self.stage == Stage::Live) else {
            return;
        };
        if self.leaving || talk.undoes.is_some() || tx.key_repeat() {
            return;
        }
        self.edit.focused = false;
        self.dialog = Some(Dialog::Undo(row.into(), file.into()));
        tx.instant();
    }

    /// The person's yes.
    pub fn undo(&mut self, tx: &mut Tx) {
        let Some(Dialog::Undo(row, file)) = self.dialog.clone() else {
            return;
        };
        // It can be writing that file right now, and the question says so.
        let live = self.stage == Stage::Live && !self.leaving;
        if !live || self.talk.as_ref().is_none_or(Talk::running) {
            return;
        }
        self.dialog = None;
        self.give_back_keys(tx);
        tx.instant();
        let now = self.now_ms;
        let Some(talk) = &mut self.talk else { return };
        let changes = talk.feed.made(&row, &file);
        if changes.is_empty() {
            return;
        }
        talk.undoes = Some((row, file));
        let run = talk.run.clone();
        let up = Up::Undo { run, changes };
        if is_too_long(&up) {
            let why = "Nothing was undone: the change is too large for that.";
            return talk.undid(Some(why.into()), now);
        }
        match &self.engine {
            Some(engine) => drop(engine.say(up)),
            // Only the made-up session has none.
            None => self.hear_undone(None, tx),
        }
    }

    pub(super) fn hear_undone(&mut self, why: Option<String>, tx: &mut Tx) {
        let said = why.as_deref().unwrap_or("Undone");
        tx.announce(said.to_owned(), LiveRegion::Polite);
        let now = self.now_ms;
        if let Some(talk) = &mut self.talk {
            talk.undid(why, now);
        }
        self.ask_changes();
    }

    /// The engine told what differs, once or more often since the last frame.
    pub(super) fn hear_compared(&mut self, again: bool, tx: &mut Tx) {
        self.redraw_changes(tx);
        self.ask_bring_back_anew(tx);
        let clock = self.clock;
        if self.talk.as_mut().is_some_and(|own| own.commit_news(clock)) {
            tx.wake_at(clock + QUIET);
            let said = "Files of the commit changed. Look at them again";
            tx.announce(said.to_owned(), LiveRegion::Polite);
        }
        if again {
            self.ask_changes();
        }
    }
}

/// Puts this row of the changed lines so far under the top of its view.
fn hold(row: &str, under: f64, tx: &mut Tx) {
    // The cards of the session have rows with the same keys.
    let row = format!("{ROWS}/{row}");
    tx.scroll_to_anchor(ScrollAnchor::from_viewport_offset(row, under));
}

/// The changes in one of the lists.
fn in_scope(talk: &Talk, scope: Option<Scope>) -> &[Change] {
    match scope {
        None => &[],
        Some(Scope::Edits) => &talk.changes,
        Some(Scope::Began) => {
            let own = talk.compared.as_ref();
            own.map_or(&[], |own| own.changes.as_slice())
        }
    }
}

/// The row of a file in the list of files. A name can have any sign in it, and a key cannot.
pub fn file_key(name: &str) -> String {
    use std::hash::Hash as _;
    use std::hash::Hasher as _;
    let mut hash = std::hash::DefaultHasher::new();
    name.hash(&mut hash);
    format!("file-{:x}", hash.finish())
}
