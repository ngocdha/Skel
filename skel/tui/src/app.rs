//! The interface as state: what has finished and is yet to be printed, what runs now, what the
//! person is typing and what waits for an answer. It takes events and keys, and says what the
//! person wants. Nothing here touches the terminal, so the tests drive it as a person would.

use std::collections::BTreeSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use crate::Cause;
use crate::Change;
use crate::Compacted;
use crate::End;
use crate::Event;
use crate::Finish;
use crate::Parts;
use crate::Piece;
use crate::Request;
use crate::Retry;
use crate::Said;
use crate::Session;
use crate::Subject;
use crate::Tool;
use crate::Usage;
use crate::answer::Answer;
use crate::approval::Approval;
use crate::approval::Picked;
use crate::attention::Attention;
use crate::attention::Watch;
use crate::cells;
use crate::cells::Tally;
use crate::composer::Composer;
use crate::failure;
use crate::header;
use crate::help;
use crate::keys::STAYS;
use crate::keys::Tone;
use crate::logo;
use crate::markdown;
use crate::panel::Fold;
use crate::panel::List;
use crate::panel::Panel;
use crate::panel::leaves_out;
use crate::preview;
use crate::preview::Preview;
use crate::screen::Block;
use crate::text::Line;
use crate::thought;
use crate::thought::Thought;
use crate::tool;
use crate::tool::Running;
use crate::tool::Told;
use crate::wire::Look;
use skel_events::Kept;
use skel_events::files::Files;
use skel_events::past::Limits;
use skel_events::window::Compared;
use skel_events::window::GitState;

/// How long a first Ctrl+C at the prompt waits for a second.
pub(crate) const AGAIN: Duration = Duration::from_secs(2);
/// The rows a window needs for the logo with the composer and the footer under it.
const TALL: usize = 18;

/// What the person asked for that the interface's state cannot do itself.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Copy(String),
    /// The text goes into the file of this name, on the terminal's side.
    Write {
        text: String,
        to: String,
    },
    Editor,
    Suspend,
    /// The turn's blocks are drawn again on an empty screen.
    TurnPage,
    /// The terminal leaves, and the session goes on.
    Detach,
    Quit,
}

/// The turn running.
#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Turn {
    pub(crate) since: Instant,
    /// How long cards had waited for the person, in all, as it began.
    pub(crate) waited: Duration,
    /// Core said that it started. Until then it is only what the person just sent.
    started: bool,
    pub(crate) stopping: bool,
    /// The effort it began with, and goes on with.
    pub(crate) effort: Option<String>,
    calls: usize,
    /// It only makes room, as `/compact` asked. It reads nothing.
    pub(crate) compacts: bool,
    /// The files that its patches changed, and how many of its calls failed.
    files: BTreeSet<PathBuf>,
    failed: usize,
    /// How often a request of it was sent again.
    retries: usize,
}

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct App {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) session: Arc<Session>,
    /// Whether the terminal can draw a panel behind text, and whether it has room for the
    /// logo: read by the blocks as they are drawn, since another terminal can draw them again.
    panels: Arc<AtomicBool>,
    tall: Arc<AtomicBool>,
    /// Whether the terminal tells Shift+Enter from Enter: read by the help as it is drawn.
    shift_enter: Arc<AtomicBool>,
    pub(crate) began: Instant,
    /// The header is in the transcript.
    pub(crate) greeted: bool,
    /// Notes that came before the header was printed: they show under it.
    pub(crate) held: Vec<String>,
    /// Finished blocks not printed yet, and those of the last turn, to be drawn again.
    pending: Vec<Block>,
    page: Vec<Block>,
    /// What was said in the last turn, and the last of what was said before it, for a terminal
    /// that comes later.
    /// Each message is the blocks it was printed in.
    said: Vec<Vec<Block>>,
    past: VecDeque<Vec<Block>>,
    /// The last message is an answer that is still written.
    writing: bool,
    /// The draft as the person's editor got it.
    lent: Option<String>,
    /// A terminal showed the session already, and none does now.
    shown: bool,
    away: bool,
    /// Whether folded rows show: read by the blocks as they are drawn.
    open: Arc<AtomicBool>,
    pub(crate) composer: Composer,
    pub(crate) effort: Option<String>,
    /// What the transcript shows only a part of, the newest first, and how many of those are of the
    /// last turn.
    pub(crate) folds: VecDeque<Fold>,
    /// The efforts asked for that Core has yet to confirm, the oldest first. It confirms each in
    /// turn, and what is sent after the last one has that.
    pub(crate) asked_efforts: VecDeque<String>,
    /// `/compact` was asked for, and its turn has yet to begin.
    pub(crate) compact_asked: bool,
    /// Read-only was asked for, and the engine has yet to say what still runs with more than that.
    pub(crate) asked_read_only: bool,
    /// What the person said beside a no, until the call it was for says that it was refused.
    refused: Option<String>,
    /// The changes they allowed that stand whole in the transcript, until they are made.
    allowed_whole: Option<Vec<Change>>,
    /// What the person allowed until the session ends.
    pub(crate) allowed: Vec<String>,
    /// The list that is open under the composer, which has the keys.
    pub(crate) panel: Option<Panel>,
    /// The row marked among what `/` and `@` offer.
    pub(crate) offered: usize,
    /// The person closed the list of what is offered, until the text changes.
    pub(crate) dismissed: bool,
    /// The last key was a Ctrl+D that deletes.
    pub(crate) deleting: bool,
    pub(crate) files: Files,
    pub(crate) git: Option<GitState>,
    /// Something ran that may have changed the project.
    pub(crate) stale: bool,
    pub(crate) turn: Option<Turn>,
    pub(crate) calls: Vec<Running>,
    /// The response that is coming. The engine has yet to say what counts of it.
    pub(crate) preview: Option<Preview>,
    /// How long the thought of the response that came last took.
    thought_took: Option<Duration>,
    pub(crate) thought: Option<Thought>,
    pub(crate) answer: Option<Answer>,
    /// The request is sent again, and at that time where the engine says when.
    pub(crate) retrying: Option<(Retry, Option<Instant>)>,
    pub(crate) compacting: bool,
    /// Said to the turn running, and not read by it yet; and kept for after it.
    /// How long cards have waited for the person in all, and since when one waits now.
    waited: Duration,
    asking: Option<Instant>,
    pub(crate) told: VecDeque<String>,
    /// What the person sent while an answer was being written. Told at once it would cut the
    /// answer off, and the model would not remember what the person has read. It is told when the
    /// response is whole, or begins the next turn.
    pub(crate) answered: VecDeque<String>,
    /// The prompts sent with no turn running, until Core tells them back. They are in the
    /// transcript already, and the same words can be told to the turn meanwhile.
    pub(crate) opening: Vec<String>,
    pub(crate) later: VecDeque<String>,
    pub(crate) approvals: VecDeque<Approval>,
    pub(crate) usage: Usage,
    /// What the context holds, as far as is known.
    parts: Parts,
    /// How much of the person's plan is used, once an answer said that.
    pub(crate) limits: Option<Limits>,
    /// How the last turn ended, until a key says that the person saw it.
    unseen: Option<Attention>,
    pub(crate) watch: Watch,
    last_answer: Option<String>,
    /// Each `/copy FILE` as it was typed, until the terminal's side says what came of it.
    pub(crate) to_file: VecDeque<String>,
    /// When a key that leaves was pressed first, and which one.
    pub(crate) quitting: Option<(Instant, &'static str)>,
    /// Another session is to begin once this one is over.
    pub(crate) anew: bool,
    /// What `/diff` came to while a card was up, which it must not come between.
    compared: Option<Compared>,
    /// Another session is to take the place of this one, and is looked at.
    pub(crate) switches: bool,
    /// The other sessions of the folder, once they were looked up, and whether that was asked.
    pub(crate) kept: Option<Vec<Kept>>,
    seeks: bool,
    /// A word for the person in the row under the composer, and since when.
    pub(crate) notice: Option<(Tone, String, Instant)>,
    pub(crate) outbox: Vec<Request>,
}

impl App {
    pub(crate) fn new(
        session: Session,
        (width, height): (u16, u16),
        panels: bool,
        now: Instant,
    ) -> Self {
        let mut app = Self {
            width: usize::from(width).max(1),
            height: usize::from(height).max(1),
            panels: Arc::new(AtomicBool::new(panels)),
            tall: Arc::new(AtomicBool::new(usize::from(height) >= TALL)),
            shift_enter: Arc::default(),
            began: now,
            greeted: false,
            held: vec![],
            pending: vec![],
            page: vec![],
            said: vec![],
            past: VecDeque::new(),
            writing: false,
            lent: None,
            shown: false,
            away: false,
            open: Arc::default(),
            composer: Composer::default(),
            effort: session.effort.clone(),
            folds: VecDeque::new(),
            asked_efforts: VecDeque::new(),
            compact_asked: false,
            asked_read_only: false,
            refused: None,
            allowed_whole: None,
            allowed: vec![],
            panel: None,
            offered: 0,
            dismissed: false,
            deleting: false,
            files: Files::default(),
            git: None,
            stale: true,
            turn: None,
            calls: vec![],
            preview: None,
            thought_took: None,
            thought: None,
            answer: None,
            retrying: None,
            compacting: false,
            waited: Duration::ZERO,
            asking: None,
            told: VecDeque::new(),
            answered: VecDeque::new(),
            opening: vec![],
            later: VecDeque::new(),
            approvals: VecDeque::new(),
            usage: session.usage,
            parts: Parts::default(),
            limits: None,
            unseen: None,
            watch: Watch::new(session.alerts),
            last_answer: None,
            to_file: VecDeque::new(),
            quitting: None,
            anew: false,
            compared: None,
            switches: false,
            kept: None,
            seeks: false,
            notice: None,
            outbox: vec![],
            session: Arc::new(session),
        };
        app.open_session(now);
        app.seen(now);
        app
    }

    fn open_session(&mut self, now: Instant) {
        let session = Arc::clone(&self.session);
        if session.resumed {
            self.greet();
        }
        // Those of this session are shown, and come first.
        let shown = |text: &String| session.earlier.contains(&Said::Person(text.clone()));
        for text in session.recalled.iter().filter(|text| !shown(text)) {
            self.composer.remember(text);
        }
        for said in &session.earlier {
            match said {
                Said::Person(text) => {
                    self.composer.remember(text);
                    self.push_person(text.clone());
                }
                Said::Model(text) => {
                    self.last_answer = Some(text.clone());
                    self.push_markdown(text.clone());
                    self.writing = false;
                }
            }
        }
        if session.resumed {
            let mut said = "resumed".to_string();
            if session.before > 0 {
                let more = cells::count(session.before, "earlier message");
                said.push_str(&format!(" · {more} not shown"));
            }
            if let Some(left) = &session.left {
                said.push_str(&format!(" · {left}"));
            }
            self.note(said);
        }
        for note in &session.notes {
            self.warned(note.clone());
        }
        if let Some(prompt) = &session.prompt {
            self.composer.remember(prompt);
            self.say(prompt.clone(), now);
        }
    }

    /// Whether the terminal can draw a panel behind text.
    pub(crate) fn panels(&self) -> bool {
        self.panels.load(Ordering::Relaxed)
    }

    /// Whether the window has room for the logo.
    pub(crate) fn tall(&self) -> bool {
        self.tall.load(Ordering::Relaxed)
    }

    /// Whether Shift+Enter starts a new line in this terminal. Where it does not say so, it may
    /// send what is written, so other keys are named.
    pub(crate) fn shift_enter(&self) -> bool {
        self.shift_enter.load(Ordering::Relaxed)
    }

    /// Whether what is folded in the last turn shows.
    pub(crate) fn opened(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }

    /// The header goes into the transcript, its logo whole.
    fn greet(&mut self) {
        if std::mem::replace(&mut self.greeted, true) {
            return;
        }
        let header = self.header();
        self.pending.push(header);
        for note in std::mem::take(&mut self.held) {
            self.warned(note);
        }
    }

    /// What `/help` prints.
    pub(crate) fn help(&self) -> Block {
        let (session, shift_enter) = (Arc::clone(&self.session), Arc::clone(&self.shift_enter));
        Block::new(move |width| {
            let mut rows = vec![cells::command("help"), Line::default()];
            let shift_enter = shift_enter.load(Ordering::Relaxed);
            rows.extend(help::whole(&session, shift_enter, width));
            rows
        })
    }

    fn header(&self) -> Block {
        let (session, tall) = (Arc::clone(&self.session), Arc::clone(&self.tall));
        Block::new(move |width| {
            let tall = tall.load(Ordering::Relaxed);
            header::rows(&session, width, logo::DRAWN_IN, tall)
        })
    }

    pub(crate) fn push(&mut self, block: Block) {
        self.greet();
        self.page.push(block.clone());
        self.pending.push(block);
    }

    fn push_person(&mut self, text: String) {
        self.writing = false;
        let panels = Arc::clone(&self.panels);
        self.push_said(Block::new(move |width| {
            cells::person(&text, width, panels.load(Ordering::Relaxed))
        }));
    }

    fn push_markdown(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        let note = markdown::may_fold(&text).then(|| thought::first(&text));
        let text: Arc<str> = text.into();
        let drawn = move |width, open| markdown::answer(&text, width, open);
        let (own, open) = (drawn.clone(), Arc::clone(&self.open));
        self.push_said(Block::new(move |width| {
            own(width, open.load(Ordering::Relaxed))
        }));
        self.writing = true;
        // The source of a diagram is what the person can copy and change.
        if let Some(note) = note {
            let own = drawn.clone();
            let whole = Block::new(move |width| own(width, true));
            let hides = move |width| leaves_out(&drawn(width, false));
            self.remember_fold("Diagram".into(), whole.draw, note, hides);
        }
    }

    fn push_said(&mut self, block: Block) {
        match self.said.last_mut().filter(|_| self.writing) {
            Some(answer) => answer.push(block.clone()),
            None => self.said.push(vec![block.clone()]),
        }
        self.push(block);
    }

    /// The next turn's blocks are those to draw again from here on.
    fn next_page(&mut self) {
        // What nobody has seen yet is all shown to the one who comes back.
        if self.away {
            return;
        }
        self.page.clear();
        for fold in &mut self.folds {
            fold.here = false;
        }
        self.open.store(false, Ordering::Relaxed);
        self.past.extend(self.said.drain(..));
        let over = self.past.len().saturating_sub(self.session.keep);
        self.past.drain(..over);
    }

    pub(crate) fn note(&mut self, text: String) {
        self.push(Block::new(move |width| cells::note(&text, width)));
    }

    /// Something the person should know of. While the header is still live, it waits under it.
    fn warned(&mut self, text: String) {
        if self.greeted {
            self.push(Block::new(move |width| cells::warning(&text, width)));
        } else {
            self.held.push(text);
        }
    }

    fn error(&mut self, text: String, next: Option<String>) {
        self.push(Block::new(move |width| {
            cells::error(&text, next.as_deref(), width)
        }));
    }

    /// What finished since it was last asked for, to print.
    pub(crate) fn take_finished(&mut self) -> Vec<Block> {
        std::mem::take(&mut self.pending)
    }

    /// The last turn's blocks are printed again.
    pub(crate) fn print_page(&mut self) {
        self.pending.clone_from(&self.page);
    }

    /// Opens what is folded in the last turn, or folds it again. Where it has nothing folded, what is
    /// folded before it is listed. A card has the place of that list and its keys, and the row in which
    /// the rest would be said, so over one this only opens and folds.
    pub(crate) fn toggle_open(&mut self, now: Instant) -> Option<Action> {
        self.refold();
        let here = self.hiding().any(|fold| fold.here);
        if !self.approvals.is_empty() {
            if !here {
                self.refuse("nothing folded in this turn".into(), now);
                return None;
            }
            self.open.fetch_xor(true, Ordering::Relaxed);
            return Some(Action::TurnPage);
        }
        if !here {
            self.open_panel(List::Folds, now);
            return None;
        }
        let opened = !self.open.fetch_xor(true, Ordering::Relaxed);
        let more = self.hiding().any(|fold| !fold.here);
        self.notice(
            match (opened, more) {
                (true, true) => "ctrl+o folds it again · /open lists older output".into(),
                (true, false) => "ctrl+o folds it again".into(),
                (false, _) => "folded".into(),
            },
            now,
        );
        Some(Action::TurnPage)
    }

    /// The person sends `text`: the next prompt, or words for the turn running.
    pub(crate) fn say(&mut self, text: String, now: Instant) {
        if self.makes_room() || self.holds() {
            self.later.push_back(text);
            return;
        }
        if self.turn.is_some() {
            // Nor before one that waits already.
            if self.writing_answer() || !self.answered.is_empty() {
                self.answered.push_back(text);
                return;
            }
            self.told.push_back(text.clone());
        } else {
            self.next_page();
            self.push_person(text.clone());
            self.opening.push(text.clone());
            self.begin(now);
        }
        self.outbox.push(Request::Say(text));
    }

    /// Whether the model writes an answer that is not whole yet.
    pub(crate) fn writing_answer(&self) -> bool {
        self.preview.as_ref().is_some_and(Preview::writes)
    }

    /// Whether the turn that runs, or the one about to, only makes room and so reads nothing.
    pub(crate) fn makes_room(&self) -> bool {
        self.compact_asked || self.turn.as_ref().is_some_and(|turn| turn.compacts)
    }

    /// Whether the next turn waits: read-only was asked for, and there is no answer yet to what becomes
    /// of the commands that may do more.
    fn holds(&self) -> bool {
        self.turn.is_none() && (self.asked_read_only || self.approvals.iter().any(Approval::is_own))
    }

    /// Sends the first message that was kept until now, unless something is to come before it.
    fn go_on(&mut self, now: Instant) {
        let waits = self.turn.is_some() || self.makes_room() || self.holds();
        if !waits
            && self.told.is_empty()
            && self.opening.is_empty()
            && let Some(next) = self.later.pop_front()
        {
            self.say(next, now);
        }
    }

    fn begin(&mut self, now: Instant) {
        self.unseen = None;
        self.turn = Some(Turn {
            since: now,
            waited: self.waited(now),
            started: false,
            stopping: false,
            // Core does what it is asked in order.
            effort: self.next_effort().cloned(),
            compacts: false,
            calls: 0,
            files: BTreeSet::new(),
            failed: 0,
            retries: 0,
        });
    }

    pub(crate) fn interrupt(&mut self) {
        if let Some(turn) = &mut self.turn
            && !std::mem::replace(&mut turn.stopping, true)
        {
            self.outbox.push(Request::Interrupt);
        }
    }

    pub(crate) fn event(&mut self, event: Event, now: Instant) -> Option<Action> {
        let action = self.happened(event, now);
        self.asks_changed(now);
        self.look(now);
        action
    }

    /// Whether a card holds the turn up. One about an extension does not: the turn goes on.
    fn held_up(&self) -> bool {
        let mut cards = self.approvals.iter();
        cards.any(|card| !card.ask.of_extension())
    }

    /// A card came or the last one went: while one holds the turn up, its clocks and those of its
    /// calls stand, because that time is the person's and not Skel's.
    pub(crate) fn asks_changed(&mut self, now: Instant) {
        match (self.held_up(), self.asking) {
            (true, None) => self.asking = Some(now),
            (false, Some(since)) => {
                self.waited += now.saturating_duration_since(since);
                self.asking = None;
            }
            _ => {}
        }
        if self.approvals.is_empty()
            && let Some(told) = self.compared.take()
        {
            self.push_compared(told, now);
        }
        self.go_on(now);
    }

    /// How long cards have waited for the person, in all.
    fn waited(&self, now: Instant) -> Duration {
        let open = self
            .asking
            .map(|since| now.saturating_duration_since(since));
        self.waited + open.unwrap_or_default()
    }

    /// How long something that began at `since`, when cards had waited for `waited`, has taken.
    pub(crate) fn took(&self, since: Instant, waited: Duration, now: Instant) -> Duration {
        let asked = self.waited(now).saturating_sub(waited);
        now.saturating_duration_since(since).saturating_sub(asked)
    }

    fn look(&mut self, now: Instant) {
        self.watch.at(self.attention(), self.front_card(), now);
    }

    /// The person pressed a key or pasted, so they saw what is on the screen.
    pub(crate) fn seen(&mut self, now: Instant) {
        self.unseen = None;
        self.look(now);
        // However the `@` came there: typed, pasted, or with an earlier prompt.
        if self.composer.mention().is_some() {
            self.files.load();
        }
        // Looked up each time, since others come and go.
        let seeks = self.seeking().is_some();
        if seeks != std::mem::replace(&mut self.seeks, seeks) {
            self.kept = None;
            self.outbox.extend(seeks.then_some(Request::Sessions));
        }
        // Who leaves the list stays in this session.
        if !seeks && std::mem::take(&mut self.switches) {
            self.notice = None;
            self.outbox.push(Request::Instead(None));
        }
    }

    /// What the session is at.
    fn attention(&self) -> Attention {
        // What holds nothing up is told after what the turn came to.
        let asked = (!self.approvals.is_empty()).then_some(Attention::Asked);
        if self.held_up() {
            Attention::Asked
        } else if self.turn.is_some() {
            Attention::Working
        } else {
            self.unseen.or(asked).unwrap_or_default()
        }
    }

    fn happened(&mut self, event: Event, now: Instant) -> Option<Action> {
        // The turn goes on beside a question about an extension, which says nothing of it.
        let beside = matches!(&event, Event::Ask(ask) if ask.of_extension());
        // Whatever else comes next, the request got through.
        if !beside
            && !matches!(
                event,
                Event::Retrying(_)
                    | Event::Usage(_)
                    | Event::Parts(_)
                    | Event::Limits(_)
                    | Event::Note(_)
                    | Event::Compared(_)
                    | Event::Sessions(_)
                    | Event::Preview(Piece::Sent | Piece::Over)
            )
        {
            self.retrying = None;
        }
        match event {
            Event::TurnStarted | Event::CompactStarted => {
                if self.turn.is_none() {
                    self.begin(now);
                }
                let compacts = event == Event::CompactStarted;
                if let Some(turn) = &mut self.turn {
                    turn.started = true;
                    turn.compacts = compacts;
                }
                // Another turn can begin between the asking and this.
                self.compact_asked &= !compacts;
            }
            // Outside a turn there is nothing that it could be the answer to.
            Event::Preview(Piece::Sent) => {
                self.preview = self.turn.as_ref().map(|_| Preview::new(now));
            }
            Event::Preview(piece) => {
                if let Some(preview) = &mut self.preview {
                    preview.more(piece, now);
                }
            }
            Event::Thinking(text) => {
                // A thought after words belongs to the next part of the answer.
                self.answer_over();
                let thought = self.thought.get_or_insert_default();
                thought.more(&text);
            }
            Event::Text(text) => {
                let seen = self.preview_over();
                self.thought_over();
                let answer = self.answer.get_or_insert_with(|| Answer::seen(seen));
                answer.more(&text);
            }
            Event::Answer(text) => {
                self.preview_over();
                self.thought_over();
                let rest = match self.answer.take() {
                    Some(answer) => answer.end(&text),
                    None => text.clone(),
                };
                self.push_markdown(rest);
                self.writing = false;
                self.last_answer = Some(text);
            }
            Event::Started { id, tool } => {
                self.words_over();
                // A call known by its name first may say more of itself later.
                match self.calls.iter_mut().find(|call| call.id == id) {
                    Some(call) => call.tool = tool,
                    None => {
                        let mut call = Running::new(id, tool, now);
                        call.waited = self.waited(now);
                        self.calls.push(call);
                        if let Some(turn) = &mut self.turn {
                            turn.calls += 1;
                        }
                    }
                }
            }
            Event::Output { id, text } => {
                if let Some(call) = self.calls.iter_mut().find(|call| call.id == id) {
                    call.more(&text);
                }
            }
            Event::Background { id } => {
                let call = self.calls.iter_mut().find(|call| call.id == id);
                if let Some(call) = call.filter(|call| !call.background) {
                    call.background = true;
                    let (tool, cwd) = (call.tool.clone(), self.session.cwd.clone());
                    let block = Block::new(move |width| tool::backgrounded(&tool, &cwd, width));
                    self.push(block.call());
                }
            }
            Event::Finished { id, finish } => {
                self.finished(&id, finish, now);
                // What it left behind has the same name, and still runs.
                if !self.calls.iter().any(|call| call.id == id) {
                    self.approvals.retain_mut(|card| !card.ended(&id));
                }
            }
            Event::LeftBehind { id, tool } => {
                match self.calls.iter_mut().find(|call| call.id == id) {
                    Some(call) => call.left = Some(tool),
                    None => self.calls.push(Running::behind(id, tool, now)),
                }
            }
            Event::Heard(text) => {
                let same = |told: &String| told.trim() == text.trim();
                if let Some(at) = self.opening.iter().position(same) {
                    self.opening.remove(at);
                    return None;
                }
                if let Some(at) = self.told.iter().position(same) {
                    self.told.remove(at);
                    self.cut_off();
                    self.tell_answered();
                    self.words_over();
                    self.push_person(text);
                } else if self.refused.take_if(|refused| same(refused)).is_some() {
                    // Said to a card that no call waits for, so nothing else shows it.
                    self.push_person(text);
                }
            }
            Event::Refused { text, why } => {
                if let Some(at) = self.opening.iter().position(|opening| *opening == text) {
                    self.opening.remove(at);
                    // Another turn may be the one that runs.
                    self.turn.take_if(|turn| !turn.started);
                } else if let Some(at) = self.told.iter().position(|told| *told == text) {
                    self.told.remove(at);
                }
                let mut back = vec![text];
                if self.turn.is_none() {
                    // No turn is left to end, which is what sends these.
                    back.extend(self.later.drain(..));
                }
                self.give_back(&back);
                self.error(why, Some("Your message is back in the message box.".into()));
            }
            Event::Usage(usage) => self.usage = usage,
            Event::Parts(parts) => self.parts = parts,
            Event::Limits(limits) => self.limits = Some(limits),
            Event::Compacting => {
                self.words_over();
                self.compacting = true;
            }
            Event::Compacted { how, summary } => {
                self.compacting = false;
                self.push_compacted(how, summary);
            }
            Event::Retrying(retry) => {
                // It is written again from its start.
                self.preview = None;
                self.tell_answered();
                let wait = retry.wait_ms.map(Duration::from_millis);
                let until = wait.and_then(|wait| now.checked_add(wait));
                self.retrying = Some((retry, until));
                if let Some(turn) = &mut self.turn {
                    turn.retries += 1;
                }
            }
            Event::Ask(ask) => {
                if !beside {
                    self.words_over();
                }
                self.put_up(Approval::new(ask));
            }
            Event::Withdrawn { id } => {
                let unsent = self.unsent(|ask| ask.id == id);
                self.approvals.retain(|approval| approval.ask.id != id);
                self.give_back_unsent(&unsent);
            }
            Event::Note(text) => self.note(text),
            // Only the window offers them by name.
            Event::Skills(_) => {}
            Event::Compared(told) if !self.approvals.is_empty() => self.compared = Some(*told),
            Event::Compared(told) => self.push_compared(*told, now),
            Event::Sessions(kept) => self.kept = self.seeks.then_some(kept),
            Event::Warning(text) => {
                if self.switches {
                    self.notice = None;
                }
                self.warned(text);
            }
            // The rule over the composer says it, and from when on.
            Event::Effort(effort) => {
                self.asked_efforts.pop_front();
                self.effort = Some(effort).filter(|effort| !effort.is_empty());
            }
            // The rule over the composer says what the session may do. What changed is said once.
            Event::Permissions(mut may) => {
                let asked = std::mem::take(&mut self.asked_read_only);
                let (was, on) = (self.session.read_only, may.read_only);
                let wider = std::mem::take(&mut may.wider);
                Arc::make_mut(&mut self.session).may(may);
                if asked && !on {
                    // What was sent meanwhile was meant for a session that changes nothing.
                    let kept: Vec<String> = self.later.drain(..).collect();
                    self.give_back(&kept);
                }
                match (was, on) {
                    (false, true) => {
                        self.note(
                            "Read-only is on: from now on, commands cannot change files or use the network, \
                             and Skel asks for no approvals. Background commands keep the access they \
                             started with. shift+tab turns it off."
                                .into(),
                        );
                        self.ask_to_stop(wider);
                    }
                    (true, false) => self.note(
                        "Read-only is off: the session has the permissions of its profile again."
                            .into(),
                    ),
                    _ => {}
                }
            }
            Event::Error { text, cause } => {
                self.cut_off();
                self.words_over();
                let session = Arc::clone(&self.session);
                let compacts = self.makes_room();
                let kept = self.turn.as_ref().is_some_and(|turn| turn.started);
                self.push(Block::new(move |width| {
                    failure::rows(&text, cause, &session, (compacts, kept), width)
                }));
                if let Some(most) = self.parts.fullest().filter(|_| cause == Cause::Full) {
                    self.note(most);
                }
                // It could not even begin, so no end of it will send what waits.
                if self.turn.is_none() && std::mem::take(&mut self.compact_asked) {
                    let kept: Vec<String> = self.later.drain(..).collect();
                    self.give_back(&kept);
                }
            }
            Event::TurnEnded { end, unread } => self.ended(end, unread, now),
            Event::Quit => return Some(Action::Quit),
        }
        None
    }

    /// Shows `card`, or keeps it behind those that come first.
    fn put_up(&mut self, mut card: Approval) {
        // The card says there what its keys do.
        self.notice = None;
        let at = card.ask.place(self.approvals.iter().map(|card| &card.ask));
        if at == 0 {
            // It takes the place of another one, which is shown anew after it.
            self.approvals.iter_mut().for_each(Approval::unseen);
        }
        card.joining(self.composer.joins);
        self.approvals.insert(at, card);
    }

    /// Asks what becomes of the `wider` commands, which may do more than read-only allows.
    fn ask_to_stop(&mut self, wider: Vec<(String, String)>) {
        if wider.is_empty() {
            return;
        }
        let card = Approval::to_stop(wider);
        match self.away {
            true => self.note(card.left_running()),
            false => self.put_up(card),
        }
    }

    /// How many commands run in the background.
    pub(crate) fn behind(&self) -> usize {
        self.calls.iter().filter(|call| call.background).count()
    }

    fn finished(&mut self, id: &str, finish: Finish, now: Instant) {
        let Some(at) = self.calls.iter().position(|call| call.id == id) else {
            return;
        };
        // A command in the background can end in the middle of an answer, which goes on.
        if !self.calls[at].background {
            self.words_over();
        }
        let left = self.calls[at].left.take().map(|tool| {
            let mut left = Running::behind(id.to_owned(), tool, now);
            left.stopping = self.calls[at].stopping;
            left
        });
        let call = match left {
            // It is on the list already, and stays where it is, with the mark if that is on it.
            Some(left) if self.calls[at].background => std::mem::replace(&mut self.calls[at], left),
            left => {
                if self.calls[at].background {
                    let before = self.calls[..at].iter().filter(|call| call.background);
                    let place = before.count();
                    self.unlisted(place);
                }
                let call = self.calls.remove(at);
                self.calls.extend(left);
                call
            }
        };
        // The engine says zero for a command that ended before it looked. What was seen here is
        // nearer the truth than `0ms`.
        let seen = self.took(call.since, call.waited, now);
        let finish = match finish {
            Finish::Ran {
                code,
                output,
                millis: 0,
            } => Finish::Ran {
                code,
                output,
                millis: u64::try_from(seen.as_millis()).unwrap_or(u64::MAX),
            },
            finish => finish,
        };
        let finish = match finish {
            finish if call.stopping => finish.stopped(),
            Finish::Declined(None) => Finish::Declined(self.refused.take()),
            finish => finish,
        };
        let (tool, since) = (call.tool, call.since);
        // One that an earlier turn left in the background is not this one's.
        if let Some(turn) = self.turn.as_mut().filter(|turn| since >= turn.since) {
            match (&tool, &finish) {
                (Tool::Patch { changes }, Finish::Patched) => {
                    turn.files
                        .extend(changes.iter().map(|own| own.path.clone()));
                }
                (_, Finish::Failed(_)) => turn.failed += 1,
                (_, Finish::Ran { code, .. }) if *code != 0 => turn.failed += 1,
                _ => {}
            }
        }
        if !matches!(tool, Tool::Read { .. }) {
            self.stale = true;
            self.files.changed();
        }
        if let (Tool::Patch { changes }, Finish::Patched) = (&tool, &finish)
            && self.allowed_whole.take_if(|own| own == changes).is_some()
        {
            let (changes, cwd) = (changes.clone(), self.session.cwd.clone());
            self.push(Block::new(move |width| tool::made(&changes, &cwd, width)).call());
            return;
        }
        self.push_call(tool, finish);
    }

    /// Older context was replaced: what stands in its place is folded under the row that says so.
    fn push_compacted(&mut self, how: Compacted, summary: Option<String>) {
        let summary: Option<Arc<str>> = summary.map(Into::into);
        let note = summary.as_deref().map(thought::first).unwrap_or_default();
        let open = Arc::clone(&self.open);
        let folds = summary.is_some();
        let own = summary.clone();
        let whole = Block::new(move |width| cells::compacted(how, own.as_deref(), width, true));
        self.push(Block::new(move |width| {
            cells::compacted(how, summary.as_deref(), width, open.load(Ordering::Relaxed))
        }));
        if folds {
            self.remember_fold("Summary".into(), whole.draw, note, |_| true);
        }
    }

    /// What changed in the folder, as `/diff` asked.
    fn push_compared(&mut self, told: Compared, now: Instant) {
        self.notice = None;
        if let Some(why) = told.fault {
            self.warned(why);
            return;
        }
        if told.changes.is_empty() && told.untold.is_empty() {
            self.notice(
                "nothing differs from the commit this session started at".into(),
                now,
            );
            return;
        }
        let files = cells::count(told.changes.len() + told.untold.len(), "file");
        let cwd = self.session.cwd.clone();
        let drawn =
            move |width, open| tool::compared(&told.changes, &told.untold, &cwd, width, open);
        let drawn = Arc::new(drawn);
        let (own, whole, open) = (
            Arc::clone(&drawn),
            Arc::clone(&drawn),
            Arc::clone(&self.open),
        );
        self.push(Block::new(move |width| {
            own(width, open.load(Ordering::Relaxed))
        }));
        let whole = Block::new(move |width| whole(width, true));
        let hides = move |width| leaves_out(&drawn(width, false));
        self.remember_fold("Changes".into(), whole.draw, files, hides);
    }

    /// A call that ended goes into the transcript.
    fn push_call(&mut self, tool: Tool, finish: Finish) {
        let (name, note) = (tool.told(), finish.told());
        let (open, cwd) = (Arc::clone(&self.open), self.session.cwd.clone());
        let call = Arc::new((tool, finish));
        let drawn = {
            let (call, cwd) = (Arc::clone(&call), cwd.clone());
            move |width, open| tool::finished(&call.0, &call.1, &cwd, width, open)
        };
        let whole = Block::new({
            let drawn = drawn.clone();
            move |width| drawn(width, true)
        });
        self.push(
            Block::new(move |width| {
                tool::finished(&call.0, &call.1, &cwd, width, open.load(Ordering::Relaxed))
            })
            .call(),
        );
        let hides = move |width| leaves_out(&drawn(width, false));
        self.remember_fold(name, whole.draw, note, hides);
    }

    /// What the model was thinking is over: kept in the transcript.
    fn thought_over(&mut self) {
        let took = self.thought_took.take();
        if let Some(text) = self.thought.take().and_then(Thought::end) {
            let open = Arc::clone(&self.open);
            let text: Arc<str> = text.into();
            let own = Arc::clone(&text);
            let whole = Block::new(move |width| thought::kept(&own, took, width, true));
            let note = thought::first(&text);
            let hides = {
                let text = Arc::clone(&text);
                move |width| thought::folds(&text, took, width)
            };
            self.push(Block::new(move |width| {
                thought::kept(&text, took, width, open.load(Ordering::Relaxed))
            }));
            self.remember_fold("Thought".into(), whole.draw, note, hides);
        }
    }

    /// The answer being written stops as it is.
    fn answer_over(&mut self) {
        if let Some(answer) = self.answer.take() {
            let text = answer.text().to_string();
            let rest = answer.end(&text);
            self.push_markdown(rest);
            self.writing = false;
            self.last_answer = Some(text);
        }
    }

    /// The response is whole, and the engine tells what counts of it from here on; the bytes of its
    /// answer that were shown.
    fn preview_over(&mut self) -> usize {
        let Some(preview) = self.preview.take() else {
            return 0;
        };
        self.thought_took = preview.took();
        self.tell_answered();
        preview.seen()
    }

    /// No answer is left to cut off, whole or not, so what waited for it is told to the turn.
    fn tell_answered(&mut self) {
        if self.turn.is_some() {
            for text in std::mem::take(&mut self.answered) {
                self.told.push_back(text.clone());
                self.outbox.push(Request::Say(text));
            }
        }
    }

    /// The response will never be whole, and the engine has nothing of it. What the person could
    /// read stays, and says so.
    fn cut_off(&mut self) {
        let preview = self.preview.take();
        if let Some(text) = preview.as_ref().and_then(Preview::written) {
            let text = text.to_string();
            self.push(Block::new(move |width| preview::cut_off(&text, width)));
        }
    }

    fn words_over(&mut self) {
        self.preview_over();
        self.thought_over();
        self.answer_over();
    }

    fn ended(&mut self, end: End, unread: Vec<String>, now: Instant) {
        // What waited for the answer comes before what waited for the turn.
        for text in std::mem::take(&mut self.answered).into_iter().rev() {
            self.later.push_front(text);
        }
        if end != End::Done {
            self.cut_off();
        }
        self.words_over();
        // What was said while it ran may be true no more.
        self.notice = None;
        self.compacting = false;
        let unsent = self.unsent(|ask| !ask.of_extension());
        self.approvals
            .retain(|card| card.ask.of_extension() || card.is_own());
        // A call the turn's end cut off never says how it ended.
        let (background, cut): (Vec<_>, Vec<_>) = std::mem::take(&mut self.calls)
            .into_iter()
            .partition(|call| call.background);
        self.calls = background;
        for call in cut {
            let stopped = Finish::Stopped(call.printed());
            self.push_call(call.tool, stopped);
        }
        self.refused = None;
        self.allowed_whole = None;
        if let Some(turn) = self.turn.take() {
            let took = self.took(turn.since, turn.waited, now);
            let tally = Tally {
                end,
                took,
                files: turn.files.len(),
                calls: turn.calls,
                failed: turn.failed,
                retries: turn.retries,
            };
            // A turn that only answered has nothing to count, and its answer ends it.
            let only_answered = end == End::Done && turn.calls == 0 && turn.retries == 0;
            if !only_answered {
                self.push(Block::new(move |width| cells::tally(&tally, width)));
            }
            self.unseen = match end {
                End::Done => Some(Attention::Done),
                End::Failed => Some(Attention::Failed),
                End::Stopped => None,
            };
        }
        self.stale = true;
        self.files.changed();
        // What the turn did not read is the person's again. Anything else told was sent as the
        // turn ended, and begins the next one.
        for text in &unread {
            if let Some(at) = self.told.iter().position(|told| told == text) {
                self.told.remove(at);
            } else if let Some(at) = self.opening.iter().position(|opening| opening == text) {
                self.opening.remove(at);
            }
        }
        if end == End::Done {
            self.go_on(now);
            self.give_back(&unread);
            self.give_back_unsent(&unsent);
            return;
        }
        if self.compact_asked {
            // What waits is for the end of that one, which cut this one short.
            self.give_back(&unread);
            self.give_back_unsent(&unsent);
            return;
        }
        let kept: Vec<String> = unread.into_iter().chain(self.later.drain(..)).collect();
        self.give_back(&kept);
        self.give_back_unsent(&unsent);
    }

    /// `texts` in the composer again, above what is typed there.
    fn give_back(&mut self, texts: &[String]) {
        if texts.is_empty() {
            return;
        }
        let typed = self.composer.text();
        let mut whole = texts.join("\n");
        if !typed.trim().is_empty() {
            whole.push('\n');
            whole.push_str(&typed);
        }
        self.composer.restore(&whole);
    }

    /// Words for a card that is gone, under what is typed: whoever still writes them goes on there.
    fn give_back_unsent(&mut self, texts: &[String]) {
        if texts.is_empty() {
            return;
        }
        let typed = self.composer.text();
        let draft = (!typed.trim().is_empty()).then_some(typed);
        let whole: Vec<String> = draft.into_iter().chain(texts.iter().cloned()).collect();
        self.composer.restore(&whole.join("\n"));
    }

    /// The approval in front takes `picked`.
    pub(crate) fn picked(&mut self, picked: Picked) {
        let Some(mut approval) = self.approvals.pop_front() else {
            return;
        };
        // No call waits for this one, and no turn.
        if approval.is_own() {
            if picked != Picked::Yes {
                return self.note(approval.left_running());
            }
            for id in approval.stops() {
                if let Some(call) = self.calls.iter_mut().find(|call| call.id == *id) {
                    call.stopping = true;
                }
                self.outbox.push(Request::Stop(id.clone()));
            }
            return;
        }
        // Something they had begun to say, and did not send with this answer.
        let unsent: Vec<String> = approval.unsent().into_iter().collect();
        if picked != Picked::Stop {
            unsent.iter().for_each(|text| self.composer.remember(text));
        }
        let (allow, why) = match &picked {
            Picked::Yes | Picked::Lasting => (true, None),
            Picked::No(why) => (false, why.clone()),
            Picked::Stop => (false, None),
        };
        // The reply to a request for permissions has no place for words, so they are told to the
        // turn.
        let facts = approval.ask.subject == Subject::Facts;
        if let (Picked::Lasting, Some(what)) = (&picked, &approval.ask.lasting) {
            let what = match &approval.ask.subject {
                Subject::Command(command) if what.starts_with("this ") => {
                    let mut said = crate::printable::one_row(command.trim());
                    let own = self.session.cwd.to_string_lossy();
                    for (name, value) in &approval.ask.facts {
                        match name.as_str() {
                            "in" if *value != own => said.push_str(&format!(" · in {value}")),
                            "runs" => said.push_str(&format!(" · {value}")),
                            _ => {}
                        }
                    }
                    said
                }
                // Both names of a file that moves: the yes is for both.
                Subject::Changes(changes) => {
                    let paths = changes
                        .iter()
                        .flat_map(|c| std::iter::once(&c.path).chain(c.moved_to.as_ref()))
                        .map(|path| tool::near(path, &self.session.cwd));
                    paths.collect::<Vec<_>>().join(", ")
                }
                _ => what.clone(),
            };
            self.note(format!("allowed until the session ends: {what}"));
            self.allowed.push(what);
        }
        // A no about an extension says nothing of a command that was refused just before it.
        if !facts && !approval.ask.of_extension() {
            self.refused = why.clone();
        }
        if let Subject::Changes(changes) = &approval.ask.subject
            && allow
            && approval.printed
        {
            self.allowed_whole = Some(changes.clone());
        }
        let (why, told) = if facts { (None, why) } else { (why, None) };
        // First, or the model could go on before they come, and what it began would be cut off.
        if let Some(told) = told.filter(|_| self.turn.is_some()) {
            self.told.push_back(told.clone());
            self.outbox.push(Request::Say(told));
        }
        if facts && allow {
            let granted = approval.ask.facts.iter();
            let granted = granted.filter(|(name, _)| !matches!(name.as_str(), "why" | "in"));
            let granted: Vec<String> = granted
                .map(|(_, value)| value.lines().collect::<Vec<_>>().join(", "))
                .collect();
            self.note(format!("allowed for this turn: {}", granted.join(", ")));
        }
        let lasting = picked == Picked::Lasting;
        self.outbox.push(approval.ask.answer(allow, lasting, why));
        if picked == Picked::Stop {
            self.give_back_unsent(&unsent);
            self.interrupt();
        }
    }

    /// The words for a card that goes away while they are written.
    fn unsent(&mut self, goes: impl Fn(&crate::Ask) -> bool) -> Vec<String> {
        let cards = self.approvals.iter_mut();
        cards
            .filter(|card| goes(&card.ask))
            .filter_map(Approval::unsent)
            .collect()
    }

    /// The approval in front, by its number.
    pub(crate) fn front_card(&self) -> Option<u64> {
        self.approvals.front().map(|card| card.ask.id)
    }

    /// What was drawn is on the screen now, the approval `card` with it.
    pub(crate) fn card_drawn(&mut self, card: Option<u64>, now: Instant) {
        if let Some(front) = self.approvals.front_mut()
            && Some(front.ask.id) == card
        {
            front.drawn(now, !self.composer.is_empty());
        }
    }

    /// The session is shown in the terminal `look` from here on. One that comes later has nothing
    /// of it in its scrollback, so what was said last is printed there again, and the last turn.
    pub(crate) fn shown_on(&mut self, look: &Look, now: Instant) {
        self.resized(look.size);
        self.panels.store(look.paint.panels(), Ordering::Relaxed);
        self.shift_enter.store(look.shift_enter, Ordering::Relaxed);
        self.composer.joins = look.joins;
        for card in &mut self.approvals {
            card.joining(look.joins);
        }
        self.watch.focused = None;
        self.away = false;
        // It can be meant for a question of the turn's, and not for one about an extension.
        if !self.held_up() && !look.typed.is_empty() {
            match self.composer.is_empty() {
                true => self.composer.set(&look.typed),
                false => self.composer.paste_text(&look.typed),
            }
        }
        if !std::mem::replace(&mut self.shown, true) {
            self.began = now;
        } else if self.greeted {
            let again = self.past.iter().flatten().chain(&self.page).cloned();
            self.pending = std::iter::once(self.header()).chain(again).collect();
        }
    }

    pub(crate) fn resized(&mut self, (width, height): (u16, u16)) {
        self.width = usize::from(width).max(1);
        self.height = usize::from(height).max(1);
        self.tall.store(self.height >= TALL, Ordering::Relaxed);
        if self.panel.is_some_and(|open| open.list == List::Folds) {
            self.refold();
        }
    }

    /// The draft, for the person's editor. What comes back to the composer meanwhile waits there.
    pub(crate) fn lend(&mut self) -> String {
        let text = self.composer.text();
        self.composer.clear();
        self.lent = Some(text.clone());
        text
    }

    /// The draft as the editor left it.
    pub(crate) fn edited(&mut self, text: &str) {
        self.lent = None;
        let meanwhile = self.composer.text();
        self.composer.restore(text.trim_end_matches('\n'));
        if !meanwhile.is_empty() {
            self.give_back(&[meanwhile]);
        }
    }

    /// The same, from a terminal that lost the session while its editor was open and `original`
    /// was put back.
    pub(crate) fn edited_late(&mut self, original: &str, text: &str) {
        let text = text.trim_end_matches('\n');
        if self.composer.text() == original {
            self.composer.restore(text);
        } else if text != original {
            self.give_back(&[text.to_string()]);
        }
    }

    /// No terminal shows the session any more, so nobody looks at it. The draft that its editor
    /// had, if it had one, which is here again.
    pub(crate) fn left(&mut self, now: Instant) -> Option<String> {
        let lent = self.lent.take();
        if let Some(text) = &lent {
            self.edited(text);
        }
        self.away = true;
        self.watch.focused = Some(false);
        self.quitting = None;
        self.notice = None;
        // That terminal is not heard any more.
        self.to_file.clear();
        for card in &mut self.approvals {
            card.unseen();
        }
        // Nobody said that anything is to stop.
        if let Some(at) = self.approvals.iter().position(Approval::is_own)
            && let Some(card) = self.approvals.remove(at)
        {
            self.note(card.left_running());
        }
        self.asks_changed(now);
        lent
    }

    /// Whether nothing here waits for the person or for Core: the session can end, and `skel
    /// resume` brings it back as it is, with the questions about extensions. A failure is only shown
    /// here, and so is what was typed.
    pub(crate) fn resting(&self) -> bool {
        self.turn.is_none()
            && !self.held_up()
            && self.told.is_empty()
            && self.answered.is_empty()
            && self.opening.is_empty()
            && self.later.is_empty()
            && !self.compact_asked
            && self.composer.is_empty()
            && self.outbox.is_empty()
            && self.unseen != Some(Attention::Failed)
            && !self.watch.pending()
    }

    /// The answer `/copy` takes.
    pub(crate) fn last_answer(&self) -> Option<&str> {
        self.last_answer.as_deref()
    }

    /// Forgets what is remembered for a moment only, and moves what is written a frame on.
    pub(crate) fn frame(&mut self, now: Instant) {
        if self
            .quitting
            .is_some_and(|(at, _)| now.saturating_duration_since(at) >= AGAIN)
        {
            self.quitting = None;
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(.., since)| now.saturating_duration_since(*since) >= STAYS)
        {
            self.notice = None;
        }
        if let Some(preview) = &mut self.preview {
            preview.frame();
        }
        if let Some(thought) = &mut self.thought {
            thought.frame();
        }
        if let Some(piece) = self.answer.as_mut().and_then(Answer::frame) {
            self.push_markdown(piece);
        }
        self.print_tall_approval();
    }

    /// The rows a card may take. In a low window it has the footer's and the blank ones too.
    pub(crate) fn card_room(&self) -> usize {
        self.height
            .saturating_sub(if self.height < 20 { 1 } else { 3 })
    }

    /// A request the card has no room for goes whole into the transcript.
    fn print_tall_approval(&mut self) {
        let (width, room) = (self.width, self.card_room());
        let session = Arc::clone(&self.session);
        let Some(front) = self.approvals.front_mut() else {
            return;
        };
        let draft = !self.composer.is_empty();
        if front.printed || !front.overflows(&session.cwd, width, room, draft) {
            return;
        }
        front.printed = true;
        let ask = front.ask.clone();
        self.push(Block::new(move |width| {
            let mut rows = vec![crate::approval::title(&ask.title)];
            rows.extend(crate::approval::body(&ask, &session.cwd, width));
            rows
        }));
    }

    /// Whether something moves, or is about to change by itself.
    pub(crate) fn moving(&self, now: Instant) -> bool {
        let drawing = !self.greeted
            && self.session.motion
            && now.saturating_duration_since(self.began) < logo::DRAWN_IN;
        let settling = self.approvals.front().is_some_and(|a| a.settling(now));
        // Nothing on a card that holds the turn up moves, and it can wait for hours. Words can
        // still come under it, and are written out a frame at a time.
        let words = self.preview.is_some() || self.answer.is_some();
        drawing || settling || words || (self.turn.is_some() && !self.held_up())
    }

    /// Whether there is a session to come back to: Core saves it with its first message.
    pub(crate) fn saved(&self) -> bool {
        self.session.resumed || !self.said.is_empty() || !self.past.is_empty()
    }

    /// What is said to a person who leaves a session that goes on, or that has nothing left to do and
    /// so ends by itself.
    pub(crate) fn detached(&self) -> String {
        if self.resting() && self.behind() == 0 {
            // A command that has just ended can have left a server behind that only Core knows of yet.
            return match self.saved() {
                true => format!(
                    "The session is saved, and ends by itself once nothing it started is still running.\n\
                     Resume: {}\nStop it sooner: {}{}",
                    self.session.resume(),
                    self.session.stop(),
                    self.check_first()
                ),
                false => "Nothing was said yet, so there is no session to resume.".into(),
            };
        }
        format!(
            "The session keeps running in the background.\nResume: {}\nStop:   {}",
            self.session.resume(),
            self.session.stop()
        )
    }

    /// What is said once the terminal is the person's again.
    pub(crate) fn farewell(&self) -> Option<String> {
        // Before the first prompt there is nothing to come back to.
        let back = self
            .saved()
            .then(|| format!("Resume: {}", self.session.resume()));
        let mut said = back?;
        if let Some(ends) = self.ends() {
            said.insert_str(0, &format!("Stopped with the session: {ends}\n"));
        }
        said.push_str(self.check_first());
        Some(said)
    }

    /// What the command that comes back says in the person's name, where it does.
    fn check_first(&self) -> &'static str {
        match self.session.confirms.as_deref() {
            // That account's usage page is one Skel reads itself, before every message.
            Some(own) if own.contains("credits") => {
                "\nBefore you resume, check that paid usage is still off: the --verified option \
                 confirms that you did. Skel also asks Claude Code before each turn, but often \
                 gets no answer, and then sends the message anyway."
            }
            Some(_) => {
                "\nBefore you resume, check that paid usage is still off. The --verified option \
                 confirms that you did; Skel cannot check it."
            }
            None => "",
        }
    }

    /// The commands in the background, which end when the session does.
    fn ends(&self) -> Option<String> {
        let mut behind = self.calls.iter().filter(|call| call.background);
        let first = behind.next()?;
        Some(match behind.count() {
            0 => crate::wrap::cut(&first.tool.told(), 32),
            more => format!("{} commands", more + 1),
        })
    }

    /// What is said once a key that leaves was pressed: that it takes another, and what would stop.
    pub(crate) fn leaving(&self) -> Vec<String> {
        let key = self.quitting.map_or("ctrl+c", |(_, key)| key);
        let again = format!("{key} again to leave");
        match self.ends() {
            Some(ends) => vec![format!("{again} · stops {ends}"), again],
            None => vec![again],
        }
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
