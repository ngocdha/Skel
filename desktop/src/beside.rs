//! The right side of the window: the changes, and behind them in tabs the files and the outputs
//! that the person opened. It stands beside the session with as much room as they gave it, or has
//! all of the room beside the list of sessions. Then it lies over the session, as in a narrow
//! window, and the same rules hold for a question that is under it.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use opencode_code_view::CodeDocState;
use opencode_code_view::DefaultKeys;
use opencode_code_view::KeyMatch as _;
use opencode_code_view::Prepared;
use opencode_code_view::lang_for_path;
use opencode_code_view::prepared::BAND_LINES;
use opencode_ui::style::CODE_LINK;
use rune::Drag;
use rune::Phase;
use rune::ScrollAnchor;
use rune::runtime::ElementInfo;
use rune_kit::AnsiLog;
use rune_kit::headless::split_drag::DragDirection;
use rune_kit::headless::split_drag::SplitDragConfig;
use rune_kit::headless::split_drag::SplitDragEffect;
use rune_kit::headless::split_drag::SplitDragEvent;
use rune_kit::headless::split_drag::SplitDragState;
use rune_kit::headless::split_drag::SplitKeyConfig;
use rune_kit::headless::split_drag::SplitKeyOutcome;
use rune_kit::headless::split_drag::clamp_ratio;
use rune_kit::headless::split_drag::ratio_bounds;
use rune_kit::headless::split_drag::step_key;
use skel_events::Event;
use skel_events::Finish;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::printable;

use super::*;
use crate::feed::Printed;
use crate::names;
use crate::names::Lines;
use crate::names::Names;
use crate::output::Output;
use crate::peek;
use crate::prefs::SHARE;
use crate::tree::Tree;

/// What each side keeps of a wide window in points, as long as there is room for both.
const LEAST: f32 = 360.0;
/// How far an arrow moves the divider, and one with shift, as shares of that room.
const STEP: f32 = 0.02;
const FAR: f32 = 0.10;
/// The most tabs that stay open behind the changes. Of more, the one goes that was in front longest
/// ago.
const TABS: usize = 12;
/// How far the arrows move in an output, in points.
const ROWS: f32 = 60.0;
/// By how many lines a place in a file is found again when the file is another one, and how far
/// from where it was.
const NEAR: usize = 8;
const AWAY: u32 = 10_000;
/// How many frames the keys wait for the lines that they are to go to.
const LATER: u8 = 8;

/// The code of an answer that names files, each with what to tell of it besides.
pub type Named = Rc<HashMap<String, Option<String>>>;

/// The keys of elements that others look for.
pub const DIVIDER: &str = "divider";
pub const BODY: &str = "beside-body";
pub const STRIP: &str = "beside-tabs";
pub const TREE: &str = "tree-list";

/// What one session has on the right side, besides its changes.
#[derive(Default)]
pub struct Beside {
    tabs: Vec<Tab>,
    /// The number of the tab in front. Without one it is the changes.
    front: Option<u64>,
    /// It has all of the room beside the list of sessions.
    pub whole: bool,
}

pub struct Tab {
    /// No other tab of the window has it, in no session.
    pub number: u64,
    pub holds: Holds,
    /// When it came in front last, among all of them.
    seen: u64,
    at: Spot,
}

/// Where a view was when it was left. What is drawn of it goes then, and what it knew of its rows.
#[derive(Default)]
struct Spot {
    /// The first row that was seen, and how far below the top of the view it began.
    row: Option<(String, f32)>,
    /// How far it was to the right.
    x: f32,
    /// It was at its end.
    ends: bool,
    /// The first line that began in sight and how far down, of lines that are wrapped. At another width
    /// the row above says nothing.
    line: Option<(u32, f32)>,
}

pub enum Holds {
    File(Box<Sheet>),
    Output(Box<Print>),
    /// The files of the folder. There is one such tab at most.
    Tree(Tree),
    /// The session at a glance, with the second that its times were drawn at.
    Overview(i64),
    /// A second conversation about some words of the session.
    Chat(Box<Chat>),
}

/// A file, as it was when it was read last.
pub struct Sheet {
    /// From the session's folder where it is in there.
    pub path: PathBuf,
    pub text: CodeDocState,
    /// Why it cannot be shown.
    pub fault: Option<String>,
    /// The lines that are to be shown once the text is there.
    lines: Option<Lines>,
    /// Something ran since it was read.
    stale: bool,
    reads: Option<mpsc::Receiver<Read>>,
}

/// What a command printed.
pub struct Print {
    /// The call that it was.
    pub id: String,
    pub what: String,
    pub text: Output,
    /// How it ended. Until then it is followed.
    pub how: Option<String>,
    /// The text is what was told at its end, which has more than the transcript.
    whole: bool,
}

/// What came of reading a file once more.
enum Read {
    Same,
    Text(Box<Prepared>),
    Fault(String),
}

/// What the window has for the right side of whichever session is in front.
#[derive(Default)]
pub struct Right {
    /// The files that an answer can name, of the folder in `App::files_of`.
    pub names: Names,
    /// An answer asked for them since they were listed.
    asked: Cell<bool>,
    drag: SplitDragState,
    /// A key moved the divider, and is held.
    moved: bool,
    /// Whether the lines of code are wrapped, and those of prose, once the person chose it.
    wraps: [Option<bool>; 2],
    /// What is drawn of a tab that closes at this moment.
    no_text: CodeDocState,
    no_print: AnsiLog,
}

/// Each number is given once, and a later one is greater.
fn next() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Tab {
    /// What it is called in the row of tabs.
    pub fn name(&self) -> String {
        match &self.holds {
            Holds::File(own) => one_row(&words::name(&own.path)),
            Holds::Output(own) => short(own.what.clone(), 60),
            Holds::Tree(_) => "Files".into(),
            Holds::Overview(_) => "Overview".into(),
            Holds::Chat(own) => own.name(),
        }
    }

    /// The element that is built for it. Another one has another place that it is scrolled to.
    pub fn key(&self) -> String {
        format!("beside-{}", self.number)
    }

    pub fn scrolls(&self) -> String {
        match &self.holds {
            Holds::File(_) | Holds::Overview(_) => format!("{}-scroll", self.key()),
            Holds::Tree(_) => TREE.into(),
            Holds::Output(_) => format!("{}/scroll-scroll-area/scroll", self.key()),
            Holds::Chat(_) => format!("{}-lines", self.key()),
        }
    }
}

impl Beside {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The tab in front, unless it is the changes.
    pub fn front(&self) -> Option<&Tab> {
        self.tabs.iter().find(|own| Some(own.number) == self.front)
    }

    fn tab(&mut self, number: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|own| own.number == number)
    }

    fn sheet(&mut self, number: u64) -> Option<&mut Sheet> {
        match &mut self.tab(number)?.holds {
            Holds::File(own) => Some(own),
            Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => None,
        }
    }

    pub fn tree(&mut self) -> Option<&mut Tree> {
        let mut all = self.tabs.iter_mut();
        all.find_map(|tab| match &mut tab.holds {
            Holds::Tree(own) => Some(own),
            _ => None,
        })
    }

    fn sheets(&mut self) -> impl Iterator<Item = (u64, &mut Sheet)> {
        self.tabs.iter_mut().filter_map(|tab| match &mut tab.holds {
            Holds::File(own) => Some((tab.number, &mut **own)),
            Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => None,
        })
    }

    /// Any file may be another one now.
    pub fn stale(&mut self) {
        self.sheets().for_each(|(_, own)| own.stale = true);
    }

    /// Takes what the engine says, before the feed has it.
    pub fn heard(&mut self, event: &Event) {
        match event {
            Event::Finished { id, finish } => {
                self.stale();
                let (Finish::Ran { output, .. } | Finish::Stopped(output)) = finish else {
                    return;
                };
                let prints = self.tabs.iter_mut().filter_map(|tab| match &mut tab.holds {
                    Holds::Output(own) => Some(own),
                    Holds::File(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => None,
                });
                for own in prints.filter(|own| own.id == *id && !output.is_empty()) {
                    own.text.is(output);
                    own.whole = true;
                }
            }
            Event::TurnEnded { .. } => self.stale(),
            _ => {}
        }
    }

    /// Puts another tab into the row, in the place of the one that was in front longest ago if they
    /// become too many. What went for it.
    fn add(&mut self, holds: Holds) -> (u64, Option<String>) {
        let number = next();
        let gone = (self.tabs.len() >= TABS).then(|| {
            // Nothing of a side chat is saved, so only the person closes one.
            let others = self.tabs.iter();
            let others = others.filter(|own| !matches!(own.holds, Holds::Chat(_)));
            let oldest = others.min_by_key(|own| own.seen);
            let oldest = oldest.map(|own| own.number);
            oldest.and_then(|own| self.take(own))
        });
        self.tabs.push(Tab {
            number,
            holds,
            seen: number,
            at: Spot::default(),
        });
        (number, gone.flatten().map(|own| own.name()))
    }

    pub fn chats(&mut self) -> impl Iterator<Item = &mut Chat> {
        self.tabs.iter_mut().filter_map(|tab| match &mut tab.holds {
            Holds::Chat(own) => Some(&mut **own),
            Holds::File(_) | Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) => None,
        })
    }

    pub fn chat_mut(&mut self, number: u64) -> Option<&mut Chat> {
        match &mut self.tab(number)?.holds {
            Holds::Chat(own) => Some(own),
            Holds::File(_) | Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) => None,
        }
    }

    fn take(&mut self, number: u64) -> Option<Tab> {
        let at = self.tabs.iter().position(|own| own.number == number)?;
        let mut own = self.tabs.remove(at);
        if let Holds::File(own) = &mut own.holds {
            // To let go of a large text takes a while.
            own.text.release_buffers_off_ui();
        }
        Some(own)
    }
}

impl Sheet {
    fn new(path: PathBuf, lines: Option<Lines>, wraps: bool) -> Self {
        let mut text = CodeDocState::loading(path.to_string_lossy());
        text.set_wrap(wraps);
        Self {
            text,
            path,
            fault: None,
            lines,
            stale: true,
            reads: None,
        }
    }

    /// Reads it on a thread of its own, which wakes the window.
    fn read(&mut self, folder: PathBuf, wake: Waker) {
        let (send, reads) = mpsc::channel();
        let (path, prior) = (self.path.clone(), self.text.prior());
        let known = self.text.content().is_text();
        let work = move || {
            let own = match peek::read(&folder, &path) {
                Err(why) => Read::Fault(why),
                Ok(text) if known && text == prior.source.text() => Read::Same,
                Ok(text) => Read::Text(Box::new(Prepared::new(text, None, prior))),
            };
            let _ = send.send(own);
            wake();
        };
        self.stale = false;
        let reader = std::thread::Builder::new().name("skel-peek".into());
        match reader.spawn(work) {
            Ok(_) => self.reads = Some(reads),
            Err(err) => self.fault = Some(format!("Couldn't read this file: {err}")),
        }
    }

    /// What was read since the last time.
    fn arrived(&mut self) -> Option<Read> {
        let own = self.reads.as_ref()?.try_recv();
        if matches!(own, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.reads = None;
        own.ok()
    }

    /// Takes what was read, and moves these lines to where their text is now.
    fn takes(&mut self, text: Prepared, lines: &mut [u32]) {
        let near: Vec<_> = lines
            .iter()
            .map(|line| Near::of(&self.text, *line))
            .collect();
        let marked = self.text.selection();
        let marked = marked.map(|own| (own, Near::of(&self.text, own.start)));
        self.text.refresh(text);
        self.fault = None;
        for (line, near) in lines.iter_mut().zip(near) {
            *line = near.find(&self.text).unwrap_or(*line);
        }
        if let Some((mut own, near)) = marked {
            let start = near.find(&self.text);
            self.text.set_selection(start.map(|start| {
                (own.start, own.end) = (start, start + (own.end - own.start));
                own
            }));
        }
    }
}

/// A line of a file and those after it, to find it again when some of the file is another.
struct Near {
    line: u32,
    text: Vec<String>,
}

impl Near {
    fn of(text: &CodeDocState, line: u32) -> Self {
        let lines = (line..).take(NEAR).map_while(|own| text.line(own));
        let text = lines.map(str::to_owned).collect();
        Self { line, text }
    }

    /// The place where most of them are now, and of several the nearest.
    fn find(&self, text: &CodeDocState) -> Option<u32> {
        let same = |at: u32| {
            let lines = (at..).zip(&self.text);
            lines
                .filter(|(at, own)| text.line(*at) == Some(own))
                .count()
        };
        let (mut most, mut found) = (0, None);
        for by in 0..AWAY {
            for at in [self.line.checked_sub(by), self.line.checked_add(by)] {
                let at = at.filter(|at| *at > 0);
                let count = at.map_or(0, same);
                if count > most {
                    (most, found) = (count, at);
                }
            }
            if most == self.text.len() {
                break;
            }
        }
        // Of a few that are the same everywhere, such as those of a bracket, nothing is learned.
        found.filter(|_| 2 * most >= self.text.len())
    }
}

/// The lines of a file that are in sight.
struct Seen {
    /// The first that begins there. One before it can end there, and is another number of rows high
    /// when it is wrapped anew.
    first: u32,
    /// How far below the top of the view that is.
    top: f32,
    last: u32,
}

/// What the window shows of the file in front.
struct Drawn {
    number: u64,
    /// Its lines, once it has some there.
    seen: Option<Seen>,
    keys: Keys,
}

/// Where the keys are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keys {
    /// Nowhere, and on the way to what is not drawn yet.
    None,
    /// Around the lines, until there are any.
    Body,
    Line(u32),
    /// Outside of the file.
    Away,
}

impl Seen {
    fn of(all: &[ElementInfo], scrolls: &str) -> Option<Self> {
        let view = all.iter().find(|own| own.key.as_deref() == Some(scrolls))?;
        let [_, above, _, height] = view.rect;
        let lines: Vec<_> = all
            .iter()
            .filter(|own| own.path.starts_with(&view.path))
            .filter_map(|own| Some((line_of(own)?, own.rect[1] - above, own.rect[3])))
            .filter(|(_, top, high)| top + high > 0.5 && *top < height)
            .collect();
        let begins = lines.iter().find(|(_, top, _)| *top > -0.5);
        let (first, top, _) = *begins.or(lines.first())?;
        let (last, ..) = *lines.last()?;
        Some(Self { first, top, last })
    }
}

/// The element of a line in the view of a file, which is OpenCode's.
fn line_key(line: u32) -> String {
    format!("cl{line}")
}

fn line_of(own: &ElementInfo) -> Option<u32> {
    own.key.as_deref()?.strip_prefix("cl")?.parse().ok()
}

impl App {
    // ---- how much room it has --------------------------------------------------------------

    /// The width beside the list of sessions.
    fn room(&self) -> f32 {
        let list = self.wide() && self.side_open();
        self.width.get() - if list { SIDE } else { 0.0 }
    }

    /// The share of that which the right side has while it stands beside the session, with the
    /// least and the most that it can have now. What the person chose stays as it is.
    pub fn right_share(&self) -> (f32, f32, f32) {
        let room = self.room();
        let (least, most) = ratio_bounds(room, LEAST, LEAST);
        let chosen = f32::from(self.prefs.share) / 1000.0;
        (clamp_ratio(chosen, room, LEAST, LEAST), least, most)
    }

    /// The width of the right side, beside the session or over it.
    pub fn right_width(&self) -> f32 {
        match self.over() {
            true => self.room(),
            false => self.room() * self.right_share().0,
        }
    }

    /// Whether the right side lies over the session.
    pub fn over(&self) -> bool {
        self.changes && (self.beside.whole || !self.wide())
    }

    fn set_share(&mut self, share: f32, tx: &mut Tx) {
        self.hold_line(tx);
        self.prefs.share = (share * 1000.0).round() as u16;
        tx.instant();
    }

    /// The width that it has as long as nobody chooses another.
    pub fn normal_share(&mut self, tx: &mut Tx) {
        self.set_share(f32::from(SHARE) / 1000.0, tx);
        self.save_prefs();
    }

    pub fn drag_divider(&mut self, drag: &mut Drag, tx: &mut Tx) {
        let (share, least, most) = self.right_share();
        let event = match drag.phase {
            Phase::Down => {
                // What was chosen can be more than there is room for now.
                drag.data = f32::from(self.prefs.share);
                SplitDragEvent::press_clicks(0.0, share, least, most, drag.clicks)
            }
            Phase::Move => SplitDragEvent::Moved { position: drag.dx },
            Phase::Up if drag.cancelled() => SplitDragEvent::Cancel,
            Phase::Up => SplitDragEvent::Release,
        };
        let own = SplitDragConfig::ratio(self.room())
            .direction(DragDirection::Reversed)
            .ignore_multi_click(true);
        match self.right.drag.step(event, &own).effect {
            Some(SplitDragEffect::UpdateLive(share)) => self.set_share(share, tx),
            Some(SplitDragEffect::Cancel { .. }) => self.set_share(drag.data / 1000.0, tx),
            Some(SplitDragEffect::Commit { changed: true, .. }) => self.save_prefs(),
            _ => {}
        }
    }

    /// A key on the divider: the arrows move it, and Enter does what a double press does.
    pub fn divider_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let (share, least, most) = self.right_share();
        // The divider goes where the arrow points, and to the right the right side gets smaller.
        let own = SplitKeyConfig::horizontal(DragDirection::Reversed, STEP, FAR, least, most);
        let bare = ev.mods == rune::Mods::NONE;
        match step_key(share, ev, &own.home(most).end(least)) {
            SplitKeyOutcome::Set { value, changed } => {
                if changed {
                    self.set_share(value, tx);
                    self.right.moved = true;
                }
                true
            }
            SplitKeyOutcome::Unhandled if bare && ev.key == Key::Enter => {
                self.normal_share(tx);
                true
            }
            SplitKeyOutcome::Unhandled => self.right_key(ev, tx),
        }
    }

    /// Sets the width that a screen reader asks for, in percent.
    pub fn say_share(&mut self, percent: f32, tx: &mut Tx) {
        let (_, least, most) = self.right_share();
        self.set_share((percent / 100.0).clamp(least, most), tx);
        self.save_prefs();
    }

    /// The key on the divider is let go, and what it came to is remembered.
    pub fn keep_share(&mut self) {
        if std::mem::take(&mut self.right.moved) {
            self.save_prefs();
        }
    }

    /// Gives the right side all of the room beside the list of sessions, or has the session beside
    /// it again. In a narrow window it has all of it anyway.
    pub fn grow(&mut self, tx: &mut Tx) {
        if self.talk.is_none() {
            return;
        }
        if self.over() && self.wide() {
            return self.shrink(tx);
        }
        if !self.changes {
            self.choose_tab(self.beside.front, tx);
        }
        if !self.wide() {
            return;
        }
        self.hold_line(tx);
        self.beside.whole = true;
        // Whoever writes a comment there goes on with it.
        if !tx.focus_within("changes-panel") {
            self.enter_beside(tx);
        }
        tx.announce("Full width".to_owned(), LiveRegion::Polite);
        tx.instant();
    }

    fn shrink(&mut self, tx: &mut Tx) {
        self.hold_line(tx);
        self.beside.whole = false;
        tx.announce("Side by side".to_owned(), LiveRegion::Polite);
        // What lay under it can want an answer.
        if self.talk.as_ref().is_some_and(|own| own.front().is_some()) {
            self.give_back_keys(tx);
        }
        tx.instant();
    }

    /// Escape where the right side lies over the session: that is to be seen again.
    pub fn step_back(&mut self, tx: &mut Tx) {
        match self.wide() {
            true => self.shrink(tx),
            false => self.close_beside(tx),
        }
    }

    /// Goes to the question that is under it.
    pub fn show_question(&mut self, tx: &mut Tx) {
        self.uncover(tx);
        self.give_back_keys(tx);
        tx.instant();
    }

    // ---- the tabs --------------------------------------------------------------------------

    /// The right side goes. Its tabs are there again with it.
    pub fn close_beside(&mut self, tx: &mut Tx) {
        self.leave_tab(tx);
        let over = self.over();
        self.changes = false;
        self.beside.whole = false;
        if tx.by_keys() || over {
            self.give_back_keys(tx);
        }
        tx.instant();
    }

    /// Puts a tab in front, or the changes where there is no such tab, and shows the right side.
    pub fn choose_tab(&mut self, number: Option<u64>, tx: &mut Tx) {
        if self.talk.is_none() {
            return;
        }
        let known = |number: &u64| self.beside.tabs.iter().any(|own| own.number == *number);
        let number = number.filter(known);
        let other = !self.changes || self.beside.front != number;
        if other {
            self.leave_tab(tx);
            self.beside.front = number;
            self.changes = true;
            // A comment that is written in the changes keeps no keys that it cannot get.
            self.notes.edit.focused &= number.is_none();
            self.come_back(tx);
        }
        // The keys go to what a key opened, and to what lies on top. In the row of tabs an arrow
        // goes on to the next one, and Enter into it.
        match () {
            () if other && tx.focus_within(STRIP) => {}
            () if tx.by_keys() => self.enter_beside(tx),
            () if self.over() => {
                self.edit.focused = false;
                tx.focus_when_shown("changes-close", false);
            }
            () => {}
        }
        self.go_to_lines(tx);
        tx.instant();
    }

    /// The tab in front is about to be drawn, where it was when it was left.
    pub(super) fn come_back(&mut self, tx: &mut Tx) {
        if !self.changes {
            return;
        }
        let (at, scrolls, tab) = match self.beside.front {
            None => {
                // They find their place by file and line, since there can be other ones by now.
                self.open_changes(tx);
                (Spot::default(), String::new(), "changes".to_owned())
            }
            Some(number) => {
                let Some(own) = self.beside.tab(number) else {
                    return;
                };
                own.seen = next();
                let mut at = std::mem::take(&mut own.at);
                match &mut own.holds {
                    Holds::File(own) => own.stale = true,
                    // One that was followed is followed again, which it does by itself.
                    Holds::Output(_) if at.ends => at = Spot::default(),
                    Holds::Output(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => {}
                }
                (at, own.scrolls(), number.to_string())
            }
        };
        if let (Some((first, top)), Some(number)) = (at.line, self.beside.front) {
            let last = first;
            self.put_line(number, Some(Seen { first, top, last }), tx);
        } else if let Some((row, top)) = at.row {
            let row = format!("{scrolls}/rows/{row}");
            tx.scroll_to_anchor(ScrollAnchor::from_viewport_offset(row, top.into()));
        }
        if at.x > 0.0 {
            tx.scroll_to_x(scrolls, at.x);
        }
        tx.scroll_into_view_in(format!("{STRIP}-scroll"), format!("t-{tab}"));
    }

    /// Keeps where the tab in front is. It has to be asked before the tab is gone from the screen,
    /// and can be aside with its session by the time that the answer comes.
    pub fn leave_tab(&mut self, tx: &mut Tx) {
        let Some(talk) = self.talk.as_ref().filter(|_| self.changes) else {
            return;
        };
        let Some(front) = self.beside.front() else {
            return self.leave_changes(tx);
        };
        let (run, number, scrolls) = (talk.run.clone(), front.number, front.scrolls());
        let rows = format!("{scrolls}/rows");
        if self.sheet(number).wrap() {
            let of = run.clone();
            self.when_drawn(tx, move |app, drawn, _| {
                if let (Some(seen), Some(own)) = (drawn.seen, app.spot(&of, drawn.number)) {
                    own.line = Some((seen.first, seen.top));
                }
            });
        }
        let of = run.clone();
        tx.read_scroll_offset(scrolls, move |app: &mut App, pos, _| {
            if let (Some(pos), Some(own)) = (pos, app.spot(&of, number)) {
                own.x = pos.offset[0];
                own.ends = pos.offset[1] + 1.0 >= pos.max[1];
            }
        });
        tx.read_anchor(rows, move |app: &mut App, row, _| {
            if let (Some(row), Some(own)) = (row, app.spot(&run, number)) {
                own.row = Some(row);
            }
        });
    }

    /// The spot of a tab of the session with this run.
    fn spot(&mut self, run: &Run, number: u64) -> Option<&mut Spot> {
        let own = self.beside_of(run)?;
        own.tab(number).map(|own| &mut own.at)
    }

    /// The tab after the one in front, or before it. They go round.
    fn step_tab(&mut self, by: usize, tx: &mut Tx) {
        let all: Vec<_> = std::iter::once(None)
            .chain(self.beside.tabs.iter().map(|own| Some(own.number)))
            .collect();
        let at = all.iter().position(|own| *own == self.beside.front);
        let to = match self.changes {
            true => (at.unwrap_or(0) + by) % all.len(),
            // The one that was seen last comes first.
            false => at.unwrap_or(0),
        };
        self.choose_tab(all[to], tx);
    }

    pub fn next_tab(&mut self, tx: &mut Tx) {
        self.step_tab(1, tx);
    }

    pub fn last_tab(&mut self, tx: &mut Tx) {
        self.step_tab(self.beside.tabs.len(), tx);
    }

    /// Closes the tab in front. The changes are always there, and close the right side.
    pub fn close_tab(&mut self, tx: &mut Tx) {
        match self.beside.front {
            _ if !self.changes => {}
            None => self.close_beside(tx),
            Some(number) => self.shut_tab(number, tx),
        }
    }

    pub fn shut_tab(&mut self, number: u64, tx: &mut Tx) {
        // Nothing of it is saved.
        let ends = Dialog::EndChat(number);
        let said = |own: &mut Chat| !own.lines.is_empty();
        if self.beside.chat_mut(number).is_some_and(said) && self.dialog.as_ref() != Some(&ends) {
            self.edit.focused = false;
            self.dialog = Some(ends);
            return tx.instant();
        }
        self.dialog.take_if(|own| *own == ends);
        let tabs = &self.beside.tabs;
        let Some(at) = tabs.iter().position(|own| own.number == number) else {
            return;
        };
        self.beside.take(number);
        tx.instant();
        if self.beside.front != Some(number) {
            return;
        }
        // The one that stands in its place now, or else the one before.
        let tabs = &self.beside.tabs;
        let to = tabs
            .get(at)
            .or(at.checked_sub(1).and_then(|at| tabs.get(at)));
        self.beside.front = to.map(|own| own.number);
        self.come_back(tx);
        self.choose_tab(self.beside.front, tx);
    }

    /// Puts the keys into the tab in front.
    pub fn enter_beside(&mut self, tx: &mut Tx) {
        let Some(tab) = self.beside.front() else {
            return self.enter_changes(tx);
        };
        self.edit.focused = false;
        self.filter.focused = false;
        match &tab.holds {
            Holds::File(own) if own.text.line_count() > 0 => {
                let line = own.lines.map(|(line, _)| line);
                self.enter_lines(line, LATER, tx);
            }
            Holds::Chat(_) => self.write_ask(tx),
            // It has them until there is a line, and while there is none to come.
            _ => tx.focus_when_shown(BODY, true),
        }
    }

    /// Puts the keys on a line of the file in front once it is in sight, so that nothing moves for
    /// them: on this one, or else on one that is marked, or on the first.
    fn enter_lines(&mut self, line: Option<u32>, tries: u8, tx: &mut Tx) {
        self.when_drawn(tx, move |app, own, tx| {
            let first = tries == LATER;
            // The person went on to something else since.
            if !first && own.keys == Keys::Away {
                return;
            }
            // On a line of what is drawn they can wait. One of another file goes with that.
            let waits = own.seen.is_some() && matches!(own.keys, Keys::Line(_));
            let marked = app.sheet(own.number).selection().map(|own| own.start);
            let there = |seen: &Seen, line: u32| (seen.first..=seen.last).contains(&line);
            match own.seen {
                Some(seen) if line.is_none_or(|line| there(&seen, line)) => {
                    let marked = marked.filter(|line| there(&seen, *line));
                    let line = line.or(marked).unwrap_or(seen.first);
                    tx.focus_when_shown(line_key(line), true);
                }
                // It is drawn in one of the next frames. Until then they are where it will be.
                _ if tries > 0 => {
                    if first && !waits {
                        tx.focus_when_shown(BODY, false);
                    }
                    app.enter_lines(line, tries - 1, tx);
                }
                _ => {}
            }
        });
    }

    /// Looks what the window shows of the file in front, and goes on with that before anything else
    /// is drawn.
    fn when_drawn(&self, tx: &mut Tx, then: impl FnOnce(&mut App, Drawn, &mut Tx) + 'static) {
        let Some(tab) = self.beside.front().filter(|_| self.changes) else {
            return;
        };
        let (number, scrolls) = (tab.number, tab.scrolls());
        tx.read_elements(move |app: &mut App, all, tx| {
            let keys = match all.iter().find(|own| own.focused) {
                None => Keys::None,
                Some(own) if own.key.as_deref() == Some(BODY) => Keys::Body,
                Some(own) => line_of(own).map_or(Keys::Away, Keys::Line),
            };
            let seen = Seen::of(all, &scrolls);
            let own = Drawn { number, seen, keys };
            then(app, own, tx);
        });
    }

    /// Leaves what is read of a file where it is while its lines get another width. Wrapped ones
    /// get other heights by that.
    pub fn hold_line(&mut self, tx: &mut Tx) {
        let front = self.beside.front().map(|own| own.number);
        if front.is_some_and(|own| self.sheet(own).wrap()) {
            self.when_drawn(tx, |app, own, tx| app.put_line(own.number, own.seen, tx));
        }
    }

    /// Wraps the lines of the file in front, or shows them as they are, and what is opened of its
    /// kind from now on.
    pub fn toggle_wrap(&mut self, tx: &mut Tx) {
        self.when_drawn(tx, |app, drawn, tx| {
            let Some(own) = app.beside.sheet(drawn.number) else {
                return;
            };
            let wraps = !own.text.wrap();
            own.text.set_wrap(wraps);
            let kind = usize::from(is_prose(&own.path));
            app.right.wraps[kind] = Some(wraps);
            app.put_line(drawn.number, drawn.seen, tx);
            tx.instant();
        });
    }

    /// Has the first of these lines stand where it is said to, once all of them have their heights.
    fn put_line(&self, number: u64, at: Option<Seen>, tx: &mut Tx) {
        let Some(at) = at else { return };
        // They are drawn in bands, and one that was replaced since goes by its first line.
        let band = (at.first - 1) / BAND_LINES;
        let id = self.sheet(number).line_id(band * BAND_LINES + 1);
        for band in [format!("cb{band}"), format!("cbn{id}")] {
            let line = line_key(at.first);
            tx.scroll_key_to(format!("{band}/{line}"), at.top);
        }
    }

    /// A key that nothing on the right side took. Escape leaves it, unless that is the no of a
    /// question or shows the session again.
    pub fn right_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if ev.key != Key::Escape || self.over() || self.escape_says_no() {
            return false;
        }
        self.focus(tx);
        tx.instant();
        true
    }

    /// A key in a file or an output.
    pub fn body_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(tab) = self.beside.front() else {
            return false;
        };
        let scrolls = tab.scrolls();
        match &tab.holds {
            Holds::File(own) => {
                // Words that are marked with the pointer come before lines.
                let words = tx.text_selection().is_some();
                let copies = !words && DefaultKeys.is_copy_selection(ev, tx);
                match own.text.selected_text().filter(|_| copies) {
                    Some(text) => tx.copy(text),
                    None => return false,
                }
            }
            Holds::Chat(_) => return false,
            Holds::Tree(_) => return self.tree_key(ev, tx),
            _ if ev.mods != rune::Mods::NONE => return false,
            Holds::Output(_) | Holds::Overview(_) => match ev.key {
                Key::PageDown => tx.scroll_page(scrolls, 1),
                Key::PageUp => tx.scroll_page(scrolls, -1),
                Key::Home => tx.scroll_to_instant(scrolls, 0.0, 0.0),
                Key::End => tx.scroll_to_bottom_instant(scrolls),
                Key::Up | Key::Down => {
                    let by = if ev.key == Key::Up { -ROWS } else { ROWS };
                    tx.read_scroll_offset(scrolls.clone(), move |_: &mut App, pos, tx| {
                        if let Some(own) = pos {
                            tx.scroll_to_y(scrolls, own.offset[1] + by);
                        }
                    });
                }
                _ => return false,
            },
        }
        true
    }

    /// Copies all of the output in front.
    pub fn copy_output(&mut self, tx: &mut Tx) {
        if let Some(Holds::Output(own)) = self.beside.front().map(|own| &own.holds) {
            tx.copy(own.text.log.plain_text());
            tx.announce("Copied the output".to_owned(), LiveRegion::Polite);
        }
    }

    // ---- files -----------------------------------------------------------------------------

    /// Whether the files that are listed are those of the session in front.
    fn has_names(&self) -> bool {
        let folder = self.talk.as_ref().map(|own| &own.session.cwd);
        folder.is_some() && self.files_of.as_ref() == folder
    }

    /// Changes whenever other files can be named.
    pub fn names_version(&self) -> u64 {
        match self.has_names() {
            true => self.right.names.version(),
            false => 0,
        }
    }

    /// The code in an answer that names files of the session's folder, each with what it stands for
    /// where that says more. It is asked while the answer is drawn.
    pub fn named_in(&self, answer: &str) -> Option<Named> {
        let folder = &self.talk.as_ref()?.session.cwd;
        let listed = self.has_names();
        if !listed || !self.files.known() {
            self.right.asked.set(true);
        }
        let all = names::codes(answer).take(names::CODES);
        let own = all.filter(|_| listed).filter_map(|code| {
            let (path, lines) = self.right.names.find(code, folder)?;
            let more = !code.trim_start_matches("./").starts_with(path);
            let whole = match lines {
                Some((from, to)) if from == to => format!("{path}:{from}"),
                Some((from, to)) => format!("{path}:{from}-{to}"),
                None => path.to_owned(),
            };
            Some((code.to_owned(), more.then_some(whole)))
        });
        let own: HashMap<_, _> = own.collect();
        (!own.is_empty()).then(|| Rc::new(own))
    }

    /// The files of the session's folder, as the tree has them.
    pub fn tree_files(&self) -> &[String] {
        match self.has_names() {
            true => self.right.names.tree(),
            false => &[],
        }
    }

    /// Whether they were listed, and whether no more were listed than there is room for.
    pub fn knows_files(&self) -> bool {
        self.has_names() && self.files.known()
    }

    /// Has the files listed, or listed again where something ran since.
    pub fn want_names(&self) {
        self.right.asked.set(true);
    }

    /// Whether the files are to be listed for an answer. While a turn runs they change all the
    /// time, and once is enough.
    pub(super) fn wants_names(&self) -> bool {
        let Some(talk) = &self.talk else { return false };
        (!talk.running() || !self.has_names()) && self.right.asked.take()
    }

    /// Opens what a link or a piece of code in an answer names, if it is a file.
    pub(super) fn open_named(&mut self, url: &str, tx: &mut Tx) {
        let Some(talk) = &self.talk else { return };
        let own = match url.strip_prefix(CODE_LINK) {
            None => names::linked(url),
            Some(code) => {
                let found = self.right.names.find(code, &talk.session.cwd);
                found.map(|(path, lines)| (path.to_owned(), lines))
            }
        };
        if let Some((path, lines)) = own {
            self.open_file(Path::new(&path), lines, tx);
        }
    }

    /// Opens a file that the transcript names, whose name is only shown there.
    pub fn open_shown(&mut self, shown: &str, lines: Option<Lines>, tx: &mut Tx) {
        let changes = self.talk.iter().flat_map(|talk| &talk.changes);
        let mut paths = changes.map(|own| own.moved_to.as_ref().unwrap_or(&own.path));
        let own = paths.find(|own| printable(&own.to_string_lossy()) == shown);
        let own = own.cloned().unwrap_or_else(|| shown.into());
        self.open_file(&own, lines, tx);
    }

    /// Opens a file beside the session, at these lines. If it is open, its tab comes in front.
    pub fn open_file(&mut self, path: &Path, lines: Option<Lines>, tx: &mut Tx) {
        let Some(talk) = &self.talk else { return };
        let path = path.strip_prefix(&talk.session.cwd).unwrap_or(path);
        let open = self.beside.sheets().find(|(_, own)| own.path == path);
        let number = match open {
            Some((number, own)) => {
                own.lines = lines.or(own.lines);
                number
            }
            None => {
                let prose = is_prose(path);
                let wraps = self.right.wraps[usize::from(prose)].unwrap_or(prose);
                let own = Sheet::new(path.into(), lines, wraps);
                self.add_tab(Holds::File(Box::new(own)), tx)
            }
        };
        self.choose_tab(Some(number), tx);
    }

    /// What the tab in front holds, while it is shown.
    pub(super) fn front_holds(&mut self) -> Option<&mut Holds> {
        let front = self.beside.front.filter(|_| self.changes)?;
        self.beside.tab(front).map(|own| &mut own.holds)
    }

    pub fn add_tab(&mut self, holds: Holds, tx: &mut Tx) -> u64 {
        let (number, gone) = self.beside.add(holds);
        if let Some(name) = gone {
            let said = format!("Closed {name}. Only {TABS} tabs can be open");
            tx.announce(said, LiveRegion::Polite);
        }
        number
    }

    /// Shows the lines that were asked for, once the file in front is there.
    fn go_to_lines(&mut self, tx: &mut Tx) {
        let front = self.beside.front.filter(|_| self.changes);
        let Some(own) = front.and_then(|own| self.beside.tab(own)) else {
            return;
        };
        let (number, scrolls) = (own.number, own.scrolls());
        if let Holds::File(own) = &mut own.holds
            && own.text.line_count() > 0
            && let Some((from, to)) = own.lines.take()
        {
            own.text.scroll_to_lines(&scrolls, from, to, tx);
            // It counts with lines of one height. Two before them are shown too.
            let first = from.clamp(1, own.text.line_count() as u32);
            let (first, top, last) = (first.saturating_sub(2).max(1), 0.0, first);
            if own.text.wrap() {
                self.put_line(number, Some(Seen { first, top, last }), tx);
            }
        }
    }

    /// The text of the tab `number`, for the view that draws it.
    pub fn sheet(&self, number: u64) -> &CodeDocState {
        let tab = self.beside.tabs.iter().find(|own| own.number == number);
        match tab.map(|own| &own.holds) {
            Some(Holds::File(own)) => &own.text,
            _ => &self.right.no_text,
        }
    }

    pub fn sheet_mut(&mut self, number: u64) -> &mut CodeDocState {
        match self.beside.sheet(number) {
            Some(own) => &mut own.text,
            None => &mut self.right.no_text,
        }
    }

    /// The output in the tab `number`, for the same.
    pub fn print(&self, number: u64) -> &AnsiLog {
        let tab = self.beside.tabs.iter().find(|own| own.number == number);
        match tab.map(|own| &own.holds) {
            Some(Holds::Output(own)) => &own.text.log,
            _ => &self.right.no_print,
        }
    }

    // ---- outputs ---------------------------------------------------------------------------

    /// Opens what the command of the call `id` printed beside the session, and follows it while it
    /// runs.
    pub fn open_output(&mut self, id: &str, tx: &mut Tx) {
        let commands = self.talk.iter().flat_map(|own| own.feed.commands());
        let what = commands.filter(|(own, _)| *own == id).map(|(_, what)| what);
        let Some(what) = what.map(|own| short(one_row(own.trim()), 200)).next() else {
            return;
        };
        let open = self.beside.tabs.iter().find(|tab| match &tab.holds {
            Holds::Output(own) => own.id == id,
            Holds::File(_) | Holds::Tree(_) | Holds::Overview(_) | Holds::Chat(_) => false,
        });
        let number = match open.map(|own| own.number) {
            Some(number) => number,
            None => {
                let own = Print {
                    id: id.into(),
                    what,
                    text: Output::default(),
                    how: None,
                    whole: false,
                };
                self.add_tab(Holds::Output(Box::new(own)), tx)
            }
        };
        self.choose_tab(Some(number), tx);
    }

    /// The same for the command that began last.
    pub fn open_last_output(&mut self, tx: &mut Tx) {
        let commands = self.talk.iter().flat_map(|own| own.feed.commands());
        let last = commands.map(|(id, _)| id.to_owned()).next();
        if let Some(id) = last {
            self.open_output(&id, tx);
        }
    }

    // ---- what comes ------------------------------------------------------------------------

    /// What the session of this run has beside it, in front or aside.
    fn beside_of(&mut self, run: &Run) -> Option<&mut Beside> {
        if self.is_run(run) {
            return Some(&mut self.beside);
        }
        let mut asides = self.asides.iter_mut();
        asides.find_map(|own| own.beside_of(run))
    }

    /// Takes what was read, and has the tab in front read again where something ran since. Only
    /// that one is looked at, so only for that one something is read.
    pub(super) fn poll_beside(&mut self, tx: &mut Tx) -> bool {
        let arrived = self.beside.sheets();
        let arrived = arrived.filter_map(|(number, own)| Some((number, own.arrived()?)));
        let arrived: Vec<_> = arrived.collect();
        let mut changed = false;
        for (number, read) in arrived {
            changed |= !matches!(read, Read::Same);
            self.take_read(number, read, tx);
        }
        let Some(number) = self.beside.front.filter(|_| self.changes) else {
            return changed;
        };
        let (Some(talk), Some(wake)) = (&self.talk, self.wake.clone()) else {
            return changed;
        };
        let feed = &talk.feed;
        match self.beside.tab(number).map(|own| &mut own.holds) {
            Some(Holds::File(own)) => {
                if own.stale && own.reads.is_none() {
                    own.read(talk.session.cwd.clone(), wake);
                }
                if own.text.poll_highlights() {
                    tx.instant();
                    changed = true;
                }
            }
            // Something ran that may have made a file or taken one away.
            Some(Holds::Tree(_)) if !self.files.known() => self.right.asked.set(true),
            Some(Holds::Output(own)) if own.how.is_none() => match feed.printed_by(&own.id) {
                Some(Printed::Runs(count, end)) => changed |= own.text.grows(count, end),
                Some(Printed::Over(text)) => {
                    if !own.whole {
                        own.text.is(&text);
                    }
                    own.how = Some(feed.how(&own.id).unwrap_or_default());
                    changed = true;
                }
                None => {}
            },
            _ => {}
        }
        changed
    }

    fn take_read(&mut self, number: u64, read: Read, tx: &mut Tx) {
        let shown = self.changes && self.beside.front == Some(number);
        let Some(tab) = self.beside.tab(number) else {
            return;
        };
        let Holds::File(own) = &mut tab.holds else {
            return;
        };
        match read {
            Read::Same => {}
            // It is read again once it is looked at.
            _ if !shown => own.stale = true,
            Read::Fault(why) => {
                own.text.release_buffers_off_ui();
                own.fault = Some(why);
                if tx.focus_within(BODY) {
                    tx.focus_when_shown(BODY, true);
                }
            }
            Read::Text(text) => {
                self.when_drawn(tx, |app, drawn, tx| app.show_text(*text, drawn, tx))
            }
        }
    }

    /// Shows what was read. What is read stays where it is, also when lines came or went before it,
    /// and the keys stay with their line.
    fn show_text(&mut self, text: Prepared, drawn: Drawn, tx: &mut Tx) {
        let Drawn { number, seen, keys } = drawn;
        let Some(own) = self.beside.sheet(number) else {
            return;
        };
        let was = match keys {
            Keys::Line(line) => line,
            _ => 1,
        };
        let mut lines = [seen.as_ref().map_or(1, |own| own.first), was];
        own.takes(text, &mut lines);
        let [first, line] = lines;
        // At the very top it shows what the file begins with.
        let seen = seen.filter(|own| own.first > 1 || own.top < 0.0);
        self.put_line(number, seen.map(|own| Seen { first, ..own }), tx);
        match keys {
            Keys::Line(_) if line != was => self.enter_lines(Some(line), LATER, tx),
            // Whoever opened it by key waits for its lines.
            Keys::Body => self.enter_beside(tx),
            _ => {}
        }
        self.go_to_lines(tx);
        tx.instant();
    }
}

/// Whether a file is written to be read, not code. Its paragraphs can be a line each.
fn is_prose(path: &Path) -> bool {
    let lang = lang_for_path(&path.to_string_lossy());
    matches!(lang, None | Some("markdown"))
}

#[cfg(test)]
#[path = "beside_tests.rs"]
mod tests;
