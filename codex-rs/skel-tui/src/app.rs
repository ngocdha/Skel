//! The interface as state: what has finished and is yet to be printed, what runs now, what the
//! person is typing and what waits for an answer. It takes events and keys, and says what the
//! person wants. Nothing here touches the terminal, so the tests drive it as a person would.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use crate::End;
use crate::Event;
use crate::Finish;
use crate::Request;
use crate::Said;
use crate::Session;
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
use crate::git::Git;
use crate::header;
use crate::logo;
use crate::markdown;
use crate::mention::Files;
use crate::screen::Block;
use crate::thought;
use crate::thought::Thought;
use crate::tool;
use crate::tool::Running;
use crate::wire::Look;

/// How long a first Ctrl+C at the prompt waits for a second.
pub(crate) const AGAIN: Duration = Duration::from_secs(2);
/// The rows a window needs for the framed header with the composer and the footer under it.
const TALL: usize = 24;

/// What the person asked for that the interface's state cannot do itself.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Copy(String),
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
    /// Core said that it started. Until then it is only what the person just sent.
    started: bool,
    pub(crate) stopping: bool,
    calls: usize,
    /// The usage as it began.
    used: Usage,
    /// How long calls ran with the model waiting, and since when one does.
    called: Duration,
    calling: Option<Instant>,
}

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct App {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) session: Arc<Session>,
    /// Whether the terminal can draw a panel behind text, and whether it has room for the framed
    /// header: read by the blocks as they are drawn, since another terminal can draw them again.
    panels: Arc<AtomicBool>,
    tall: Arc<AtomicBool>,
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
    /// The row marked among what `/` and `@` offer.
    pub(crate) offered: usize,
    /// The person closed the list of what is offered, until the text changes.
    pub(crate) dismissed: bool,
    /// The last key was a Ctrl+D that deletes.
    pub(crate) deleting: bool,
    pub(crate) files: Files,
    pub(crate) git: Option<Git>,
    /// Something ran that may have changed the project.
    pub(crate) stale: bool,
    pub(crate) turn: Option<Turn>,
    pub(crate) calls: Vec<Running>,
    pub(crate) thought: Option<Thought>,
    pub(crate) answer: Option<Answer>,
    pub(crate) retrying: Option<String>,
    pub(crate) compacting: bool,
    /// Said to the turn running, and not read by it yet; and kept for after it.
    pub(crate) told: VecDeque<String>,
    /// The prompts sent with no turn running, until Core tells them back. They are in the
    /// transcript already, and the same words can be told to the turn meanwhile.
    pub(crate) opening: Vec<String>,
    pub(crate) later: VecDeque<String>,
    pub(crate) approvals: VecDeque<Approval>,
    pub(crate) usage: Usage,
    pub(crate) last: Option<(bool, Duration)>,
    /// How the last turn ended, until a key says that the person saw it.
    unseen: Option<Attention>,
    pub(crate) watch: Watch,
    last_answer: Option<String>,
    pub(crate) quitting: Option<Instant>,
    /// A word for the person in the composer's border, and until when.
    pub(crate) notice: Option<(String, Instant)>,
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
            offered: 0,
            dismissed: false,
            deleting: false,
            files: Files::default(),
            git: None,
            stale: true,
            turn: None,
            calls: vec![],
            thought: None,
            answer: None,
            retrying: None,
            compacting: false,
            told: VecDeque::new(),
            opening: vec![],
            later: VecDeque::new(),
            approvals: VecDeque::new(),
            usage: session.usage,
            last: None,
            unseen: None,
            watch: Watch::new(session.alerts),
            last_answer: None,
            quitting: None,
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
            self.note("resumed".into());
        }
        for note in &session.notes {
            self.noted(format!("warning: {note}"));
        }
        if let Some(prompt) = &session.prompt {
            self.composer.remember(prompt);
            self.say(prompt.clone(), now);
        }
    }

    /// Whether the window has room for the framed header.
    pub(crate) fn tall(&self) -> bool {
        self.tall.load(Ordering::Relaxed)
    }

    /// The header goes into the transcript, its logo whole.
    fn greet(&mut self) {
        if std::mem::replace(&mut self.greeted, true) {
            return;
        }
        let header = self.header();
        self.pending.push(header);
        for note in std::mem::take(&mut self.held) {
            self.note(note);
        }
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
        if !text.trim().is_empty() {
            self.push_said(Block::new(move |width| markdown::render(&text, width)));
            self.writing = true;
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
        self.past.extend(self.said.drain(..));
        let over = self.past.len().saturating_sub(self.session.keep);
        self.past.drain(..over);
    }

    pub(crate) fn note(&mut self, text: String) {
        self.push(Block::new(move |width| cells::note(&text, width)));
    }

    /// A note of the session's own. While the header is still live, it waits under it.
    fn noted(&mut self, text: String) {
        if self.greeted {
            self.note(text);
        } else {
            self.held.push(text);
        }
    }

    fn error(&mut self, text: String) {
        self.push(Block::new(move |width| cells::error(&text, width)));
    }

    /// What finished since it was last asked for, to print.
    pub(crate) fn take_finished(&mut self) -> Vec<Block> {
        std::mem::take(&mut self.pending)
    }

    /// The last turn's blocks are printed again.
    pub(crate) fn print_page(&mut self) {
        self.pending.clone_from(&self.page);
    }

    pub(crate) fn toggle_open(&mut self) -> Option<Action> {
        // Before the first turn there is nothing folded to show.
        if self.page.is_empty() {
            return None;
        }
        self.open.fetch_xor(true, Ordering::Relaxed);
        Some(Action::TurnPage)
    }

    /// The person sends `text`: the next prompt, or words for the turn running.
    pub(crate) fn say(&mut self, text: String, now: Instant) {
        if self.turn.is_some() {
            self.told.push_back(text.clone());
        } else {
            self.next_page();
            self.push_person(text.clone());
            self.opening.push(text.clone());
            self.begin(now);
        }
        self.outbox.push(Request::Say(text));
    }

    fn begin(&mut self, now: Instant) {
        self.last = None;
        self.unseen = None;
        self.turn = Some(Turn {
            since: now,
            started: false,
            stopping: false,
            calls: 0,
            used: self.usage,
            called: Duration::ZERO,
            calling: None,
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
        self.look(now);
        action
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
    }

    /// What the session is at.
    fn attention(&self) -> Attention {
        if !self.approvals.is_empty() {
            Attention::Asked
        } else if self.turn.is_some() {
            Attention::Working
        } else {
            self.unseen.unwrap_or_default()
        }
    }

    fn happened(&mut self, event: Event, now: Instant) -> Option<Action> {
        // Whatever comes next, the request got through.
        if !matches!(event, Event::Retrying(_) | Event::Usage(_) | Event::Note(_)) {
            self.retrying = None;
        }
        match event {
            Event::TurnStarted => {
                if self.turn.is_none() {
                    self.begin(now);
                }
                if let Some(turn) = &mut self.turn {
                    turn.started = true;
                }
            }
            Event::Thinking(text) => {
                // A thought after words belongs to the next part of the answer.
                self.answer_over();
                let thought = self.thought.get_or_insert_with(|| Thought::new(now));
                thought.more(&text);
            }
            Event::Text(text) => {
                self.thought_over();
                self.answer.get_or_insert_default().more(&text);
            }
            Event::Answer(text) => {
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
                        self.calls.push(Running::new(id, tool, now));
                        if let Some(turn) = &mut self.turn {
                            turn.calls += 1;
                        }
                    }
                }
                self.time_calls(now);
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
                    self.push(Block::new(move |width| {
                        tool::backgrounded(&tool, &cwd, width)
                    }));
                }
                self.time_calls(now);
            }
            Event::Finished { id, finish } => self.finished(&id, finish, now),
            Event::Heard(text) => {
                let same = |told: &String| told.trim() == text.trim();
                if let Some(at) = self.opening.iter().position(same) {
                    self.opening.remove(at);
                    return None;
                }
                if let Some(at) = self.told.iter().position(same) {
                    self.told.remove(at);
                    self.words_over();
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
                self.error(why);
            }
            Event::Usage(usage) => self.usage = usage,
            Event::Compacting => {
                self.words_over();
                self.compacting = true;
            }
            Event::Compacted(how) => {
                self.compacting = false;
                self.push(Block::new(move |width| cells::compacted(how, width)));
            }
            Event::Retrying(why) => self.retrying = Some(why),
            Event::Ask(ask) => {
                self.words_over();
                self.approvals.push_back(Approval::new(ask));
            }
            Event::Withdrawn { id } => {
                self.approvals.retain(|approval| approval.ask.id != id);
            }
            Event::Note(text) => self.noted(text),
            Event::Error(text) => {
                self.words_over();
                self.error(text);
            }
            Event::TurnEnded { end, unread } => self.ended(end, unread, now),
            Event::Quit => return Some(Action::Quit),
        }
        None
    }

    /// The time calls run with the model waiting for them, which its rate leaves out.
    fn time_calls(&mut self, now: Instant) {
        let runs = self.calls.iter().any(|call| !call.background);
        let Some(turn) = &mut self.turn else {
            return;
        };
        match (runs, turn.calling) {
            (true, None) => turn.calling = Some(now),
            (false, Some(since)) => {
                turn.called += now.saturating_duration_since(since);
                turn.calling = None;
            }
            _ => {}
        }
    }

    fn finished(&mut self, id: &str, finish: Finish, now: Instant) {
        let Some(at) = self.calls.iter().position(|call| call.id == id) else {
            return;
        };
        // A command in the background can end in the middle of an answer, which goes on.
        if !self.calls[at].background {
            self.words_over();
        }
        let tool = self.calls.remove(at).tool;
        self.time_calls(now);
        if !matches!(tool, Tool::Read { .. }) {
            self.stale = true;
            self.files.changed();
        }
        let tight = matches!((&tool, &finish), (Tool::Read { .. }, Finish::Read(_)));
        let (open, cwd) = (Arc::clone(&self.open), self.session.cwd.clone());
        let block = Block::new(move |width| {
            tool::finished(&tool, &finish, &cwd, width, open.load(Ordering::Relaxed))
        });
        self.push(block.tight(tight));
    }

    /// What the model was thinking is over: kept in the transcript.
    fn thought_over(&mut self) {
        if let Some(text) = self.thought.take().and_then(Thought::end) {
            let open = Arc::clone(&self.open);
            self.push(Block::new(move |width| {
                thought::kept(&text, width, open.load(Ordering::Relaxed))
            }));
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

    fn words_over(&mut self) {
        self.thought_over();
        self.answer_over();
    }

    fn ended(&mut self, end: End, unread: Vec<String>, now: Instant) {
        self.words_over();
        self.compacting = false;
        self.approvals.clear();
        // A call the turn's end cut off never says how it ended.
        let (background, cut): (Vec<_>, Vec<_>) = std::mem::take(&mut self.calls)
            .into_iter()
            .partition(|call| call.background);
        self.calls = background;
        for call in cut {
            let (cwd, open) = (self.session.cwd.clone(), Arc::clone(&self.open));
            let stopped = Finish::Stopped(call.printed());
            self.push(Block::new(move |width| {
                let open = open.load(Ordering::Relaxed);
                tool::finished(&call.tool, &stopped, &cwd, width, open)
            }));
        }
        self.time_calls(now);
        if let Some(turn) = self.turn.take() {
            let took = now.saturating_duration_since(turn.since);
            let used = |of: fn(&Usage) -> u64| of(&self.usage).saturating_sub(of(&turn.used));
            let tally = Tally {
                end,
                took,
                wrote: took.saturating_sub(turn.called),
                calls: turn.calls,
                input: used(|usage| usage.input),
                cached: used(|usage| usage.cached),
                output: used(|usage| usage.output),
            };
            self.push(Block::new(move |width| cells::tally(&tally, width)));
            self.last = Some((end == End::Done, took));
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
            if self.told.is_empty()
                && self.opening.is_empty()
                && let Some(next) = self.later.pop_front()
            {
                self.say(next, now);
            }
            self.give_back(&unread);
            return;
        }
        let kept: Vec<String> = unread.into_iter().chain(self.later.drain(..)).collect();
        self.give_back(&kept);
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

    /// The approval in front takes `picked`.
    pub(crate) fn picked(&mut self, picked: Picked) {
        let Some(approval) = self.approvals.pop_front() else {
            return;
        };
        let (allow, why) = match &picked {
            Picked::Yes => (true, None),
            Picked::No(why) => (false, why.clone()),
            Picked::Stop => (false, None),
        };
        self.outbox.push(Request::Answer {
            id: approval.ask.id,
            allow,
            why,
        });
        if picked == Picked::Stop {
            self.interrupt();
        }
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
            front.drawn(now);
        }
    }

    /// The session is shown in the terminal `look` from here on. One that comes later has nothing
    /// of it in its scrollback, so what was said last is printed there again, and the last turn.
    pub(crate) fn shown_on(&mut self, look: &Look, now: Instant) {
        self.resized(look.size);
        self.panels.store(look.paint.panels(), Ordering::Relaxed);
        self.watch.focused = None;
        self.away = false;
        if self.approvals.is_empty() && !look.typed.is_empty() {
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
    pub(crate) fn left(&mut self) -> Option<String> {
        let lent = self.lent.take();
        if let Some(text) = &lent {
            self.edited(text);
        }
        self.away = true;
        self.watch.focused = Some(false);
        self.quitting = None;
        self.notice = None;
        for card in &mut self.approvals {
            card.unseen();
        }
        lent
    }

    /// Whether nothing here waits for the person or for Core: the session can end, and `skel
    /// resume` brings it back as it is. A failure is only shown here, and so is what was typed.
    pub(crate) fn resting(&self) -> bool {
        self.turn.is_none()
            && self.approvals.is_empty()
            && self.told.is_empty()
            && self.opening.is_empty()
            && self.later.is_empty()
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
            .is_some_and(|at| now.saturating_duration_since(at) >= AGAIN)
        {
            self.quitting = None;
        }
        if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.notice = None;
        }
        if let Some(thought) = &mut self.thought {
            thought.frame();
        }
        if let Some(piece) = self.answer.as_mut().and_then(Answer::frame) {
            self.push_markdown(piece);
        }
        self.print_tall_approval();
    }

    /// The rows a card may take, over the footer.
    pub(crate) fn card_room(&self) -> usize {
        self.height.saturating_sub(4)
    }

    /// A request the card has no room for goes whole into the transcript.
    fn print_tall_approval(&mut self) {
        let (width, room) = (self.width, self.card_room());
        let session = Arc::clone(&self.session);
        let Some(front) = self.approvals.front_mut() else {
            return;
        };
        if front.printed || !front.overflows(&session.cwd, width, room) {
            return;
        }
        front.printed = true;
        let ask = front.ask.clone();
        self.push(Block::new(move |width| {
            let mut rows = vec![crate::text::Line::styled(
                crate::printable::one_row(&ask.title),
                crate::style::waiting().patch(crate::style::bold()),
            )];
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
        drawing || settling || self.turn.is_some()
    }

    /// What is said to a person who leaves a session that goes on.
    pub(crate) fn detached(&self) -> String {
        format!(
            "The session goes on without this terminal.\nCome back: {}\nEnd it:    {}",
            self.session.resume(),
            self.session.stop()
        )
    }

    /// What is said once the terminal is the person's again.
    pub(crate) fn farewell(&self) -> Option<String> {
        // Before the first prompt there is nothing to come back to.
        self.greeted
            .then(|| format!("Resume this session: {}", self.session.resume()))
    }
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
