//! One session as the window follows it: what the engine says of it, and what the person says to
//! it. It draws nothing and sends nothing. It says what is to be done, so that every order of
//! events can be tried without a window.

use std::collections::VecDeque;
use std::time::Duration;

use skel_events::Cause;
use skel_events::Change;
use skel_events::End;
use skel_events::Event;
use skel_events::Finish;
use skel_events::Parts;
use skel_events::Piece;
use skel_events::Reading;
use skel_events::Request;
use skel_events::Retry;
use skel_events::Said;
use skel_events::Session;
use skel_events::Tool;
use skel_events::Usage;
use skel_events::attention::Attention;
use skel_events::past::Limits;
use skel_events::window::Brought;
use skel_events::window::Compared;
use skel_events::window::Run;

use crate::app::Review;
use crate::card::Card;
use crate::feed::Feed;
use crate::feed::FileCard;
use crate::keys;
use crate::news::News;
use crate::rail::Bookmarks;
use crate::words;

/// What the window has to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Send(Request),
    /// Words that nobody read go back to the message box, in the order they were said.
    GiveBack(Vec<String>),
    /// Another question is in front now, or none.
    Asked,
    /// These cards come folded.
    Fold(Vec<FileCard>),
}

pub struct Talk {
    pub run: Run,
    pub session: Session,
    pub feed: Feed,
    pub usage: Usage,
    /// What fills the context, once something was sent to the model.
    pub parts: Option<Parts>,
    pub effort: Option<String>,
    /// The questions that wait, the first of them on the screen.
    pub cards: VecDeque<Card>,
    /// What was said to the engine and it has not told as read, oldest first.
    pub told: Vec<String>,
    /// What was said while an answer is being written, which it would cut off, or before the person said
    /// what becomes of the commands that may do more than read-only allows.
    pub held: Vec<String>,
    /// Read-only was asked for, and the engine has yet to say what still runs with more than that.
    asked_read_only: bool,
    /// The changes that were made since the session was opened here.
    pub changes: Vec<Change>,
    /// What differs in the folder since the session began, as the engine told it last.
    pub compared: Option<Compared>,
    /// What became of bringing it back from a worktree.
    pub brought: Option<Brought>,
    /// What is being undone: the row and the file.
    pub undoes: Option<(String, String)>,
    /// What was undone.
    pub undone: Vec<Change>,
    /// What was used before the last turn.
    before: Option<Usage>,
    /// What the window keeps of all that.
    pub review: Review,
    /// A turn runs, since then in milliseconds.
    turn: Option<Turn>,
    /// The request is sent again, and at that time in milliseconds where the engine says when.
    retry: Option<(Retry, Option<i64>)>,
    /// How the last turn ended, until the person looks.
    unseen: Option<Attention>,
    /// Background commands that were asked to stop.
    pub stopping: Vec<String>,
    /// The messages that the person bookmarked.
    pub bookmarks: Bookmarks,
    /// Warnings of the start that are not in the transcript yet.
    pub notes: Vec<String>,
    /// The last answer that is whole.
    pub answer: Option<String>,
    /// What came in it while the person looked elsewhere.
    pub news: News,
    /// How much of the person's plan is used, once an answer said that.
    pub limits: Option<Limits>,
    /// How many tokens a second the last answer came with.
    pub speed: Option<u64>,
    /// When the answer that is being written began, in milliseconds.
    writes_since: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Turn {
    /// The engine said that it began.
    started: bool,
    compacts: bool,
    /// An answer is being written, which is not whole yet.
    writes: bool,
    doing: Option<&'static str>,
    /// How far the server is with what it was sent, until it begins to answer.
    reading: Option<Reading>,
    /// It took what the person said, so the engine has it.
    heard: bool,
}

impl Talk {
    pub fn new(run: Run, session: Session, now: i64) -> Self {
        // The view keeps what it drew by this name, and a session can be opened twice.
        let mut feed = Feed::new(&format!("{}-{}", session.thread_id, run.0));
        feed.earlier(session.before, &session.earlier, now);
        let mut talk = Self {
            run,
            usage: session.usage,
            parts: None,
            effort: session.effort.clone(),
            session,
            feed,
            cards: VecDeque::new(),
            told: vec![],
            held: vec![],
            asked_read_only: false,
            changes: vec![],
            compared: None,
            brought: None,
            undoes: None,
            undone: vec![],
            before: None,
            review: Review::default(),
            turn: None,
            retry: None,
            unseen: None,
            stopping: vec![],
            bookmarks: Bookmarks::default(),
            notes: vec![],
            answer: None,
            news: News::default(),
            limits: None,
            speed: None,
            writes_since: None,
        };
        talk.answer = talk
            .session
            .earlier
            .iter()
            .rev()
            .find_map(|said| match said {
                Said::Model(text) => Some(text.clone()),
                Said::Person(_) => None,
            });
        talk.notes.clone_from(&talk.session.notes);
        // It is offered over the message box instead, where it can be set.
        talk.notes.retain(|note| note != skel_events::GUESSED);
        // The page of a new session has room for them. In a resumed one they follow what was said.
        if !talk.feed.is_empty() {
            talk.tell_notes(now);
        }
        talk
    }

    fn tell_notes(&mut self, now: i64) {
        for note in std::mem::take(&mut self.notes) {
            self.feed.take(&Event::Warning(note), now);
        }
    }

    pub fn running(&self) -> bool {
        self.turn.is_some()
    }

    /// Whether an answer is being written, which is not whole yet.
    pub fn writes(&self) -> bool {
        self.turn.is_some_and(|turn| turn.writes)
    }

    /// Why the request is sent again, and how long until then where that is known.
    pub fn retry(&self, now: i64) -> Option<(&Retry, Option<Duration>)> {
        let (retry, at) = self.retry.as_ref()?;
        let left = |at: i64| u64::try_from(at.saturating_sub(now)).unwrap_or(0);
        Some((retry, at.map(|at| Duration::from_millis(left(at)))))
    }

    /// What the turn does now, in a word or two.
    pub fn doing(&self, now: i64) -> Option<&'static str> {
        let turn = self.turn?;
        Some(match turn.doing {
            _ if turn.compacts => "Compacting",
            _ if let Some((_, left)) = self.retry(now) => Retry::doing(left),
            _ if self.reading().is_some() => "Reading",
            Some(doing) => doing,
            None => "Working",
        })
    }

    /// How far the server is with what it was sent, and how long that takes yet.
    pub fn reading(&self) -> Option<String> {
        self.turn?.reading?.says()
    }

    /// Whether a question holds the turn up. One about an extension does not: the turn goes on.
    pub fn held_up(&self) -> bool {
        let mut cards = self.cards.iter();
        cards.any(|card| !card.ask.of_extension() && !card.is_own())
    }

    /// Whether nothing may reach the model yet: a turn could act through a command that the person is
    /// asked about, or is about to be.
    fn holds(&self) -> bool {
        self.asked_read_only || self.cards.iter().any(Card::is_own)
    }

    /// The person wants read-only on or off.
    pub fn read_only(&mut self) -> Request {
        let on = !self.session.read_only;
        self.asked_read_only = on;
        Request::ReadOnly(on)
    }

    /// It could not even be asked for.
    pub fn read_only_unsent(&mut self) {
        self.asked_read_only = false;
    }

    /// Sends what was kept, if nothing holds it any more.
    fn go_on(&mut self) -> Vec<Act> {
        if self.turn.is_some() || self.holds() {
            return vec![];
        }
        let held = std::mem::take(&mut self.held);
        held.into_iter().flat_map(|text| self.tell(text)).collect()
    }

    pub fn attention(&self) -> Attention {
        // What holds nothing up is told after what the turn came to.
        match self.unseen {
            _ if self.held_up() => Attention::Asked,
            _ if self.turn.is_some() => Attention::Working,
            Some(unseen) => unseen,
            None if !self.cards.is_empty() => Attention::Asked,
            None => Attention::Idle,
        }
    }

    /// The person looks at the window. Whether that changes anything.
    pub fn looked(&mut self) -> bool {
        self.unseen.take().is_some()
    }

    /// The person says something. If it `cuts`, it does not wait for an answer to be whole.
    pub fn say(&mut self, text: String, cuts: bool) -> Vec<Act> {
        // An answer would be cut off by it, and while room is made nothing is read.
        if self.holds()
            || self
                .turn
                .is_some_and(|turn| turn.writes && !cuts || turn.compacts)
        {
            self.held.push(text);
            return vec![];
        }
        self.tell(text)
    }

    /// Moves the message at this place among those that wait, if that is still what it says.
    pub fn move_held(&mut self, from: usize, to: usize, text: &str) -> bool {
        let fits = to < self.held.len() && from != to;
        let own = fits && self.take_held(from, text);
        if own {
            self.held.insert(to, text.to_owned());
        }
        own
    }

    /// The person wants older context replaced now.
    pub fn compact(&mut self) -> Vec<Act> {
        if self.turn.is_some() {
            return vec![];
        }
        // From here on nothing that is said is read, though the engine is yet to say so.
        self.turn = Some(Turn {
            compacts: true,
            ..Turn::default()
        });
        vec![Act::Send(Request::Compact)]
    }

    fn tell(&mut self, text: String) -> Vec<Act> {
        self.told.push(text.clone());
        vec![Act::Send(Request::Say(text))]
    }

    /// Takes back the last thing that was said and not sent.
    pub fn take_back(&mut self) -> Option<String> {
        self.held.pop()
    }

    /// Takes back the one at this place, if that is still what it says.
    pub fn take_held(&mut self, at: usize, text: &str) -> bool {
        let own = self.held.get(at).is_some_and(|own| own == text);
        if own {
            self.held.remove(at);
        }
        own
    }

    /// Whether a message is read now, though it may cut an answer off.
    pub fn reads(&self) -> bool {
        self.turn.is_some_and(|turn| !turn.compacts) && !self.holds()
    }

    /// Sends it without waiting for the answer.
    pub fn send_held(&mut self, at: usize, text: &str) -> Vec<Act> {
        match self.reads() && self.take_held(at, text) {
            true => self.tell(text.to_owned()),
            false => vec![],
        }
    }

    /// What the last turn used, if there was one here.
    pub fn last_turn(&self) -> Option<Usage> {
        let (before, now) = (self.before?, self.usage);
        Some(Usage {
            input: now.input.saturating_sub(before.input),
            cached: now.cached.saturating_sub(before.cached),
            output: now.output.saturating_sub(before.output),
            thinking: now.thinking.saturating_sub(before.thinking),
            context: now.context,
        })
    }

    /// The engine undid what it was asked to, or says why not.
    pub fn undid(&mut self, why: Option<String>, now: i64) {
        let Some((row, file)) = self.undoes.take() else {
            return;
        };
        let said = match why {
            Some(why) => why,
            None => {
                self.undone.extend(self.feed.made(&row, &file));
                self.feed.undone(&row, &file);
                let file = words::below(&file, &self.session.cwd);
                format!("Undid that turn's changes to {file}. The model wasn't told.")
            }
        };
        self.feed.take(&Event::Note(said), now);
    }

    /// No answer is left that a message would cut off.
    fn release(&mut self) -> Vec<Act> {
        if let Some(turn) = &mut self.turn {
            turn.writes = false;
        }
        if self.holds() {
            return vec![];
        }
        let held = std::mem::take(&mut self.held);
        held.into_iter().flat_map(|text| self.tell(text)).collect()
    }

    /// Takes one event of the engine's.
    pub fn happened(&mut self, event: Event, now: i64) -> Vec<Act> {
        let mut acts = vec![];
        self.tell_notes(now);
        // One that the person stopped did not fail.
        let event = match event {
            Event::Finished { id, finish } if self.stopping.contains(&id) => {
                let finish = finish.stopped();
                Event::Finished { id, finish }
            }
            event => event,
        };
        // The turn goes on beside a question about an extension, which says nothing of it.
        let beside = matches!(&event, Event::Ask(ask) if ask.of_extension());
        if !beside {
            self.does(&event);
        }
        // Whatever else comes next, it is on its way again or got through.
        if !beside
            && !matches!(
                event,
                Event::Usage(_)
                    | Event::Parts(_)
                    | Event::Note(_)
                    | Event::Skills(_)
                    | Event::Limits(_)
                    | Event::Preview(Piece::Over)
            )
        {
            self.retry = None;
        }
        match &event {
            Event::Preview(Piece::Sent) | Event::TurnEnded { .. } => self.writes_since = None,
            Event::Preview(Piece::Thinking(_) | Piece::Text(_) | Piece::Call(_)) => {
                self.writes_since.get_or_insert(now);
            }
            _ => {}
        }
        match &event {
            Event::TurnStarted | Event::CompactStarted => {
                let turn = self.turn.get_or_insert_default();
                turn.compacts = event == Event::CompactStarted;
                if !turn.started && !turn.compacts {
                    self.before = Some(self.usage);
                }
                turn.started = true;
                self.unseen = None;
                self.brought = None;
                self.review.commit.said = None;
            }
            Event::Preview(Piece::Text(text)) => {
                if let Some(turn) = &mut self.turn {
                    turn.writes |= !text.trim().is_empty();
                }
            }
            Event::Answer(text) => {
                self.answer = Some(text.clone());
                acts = self.release();
            }
            Event::Started { .. } => acts = self.release(),
            Event::Retrying(retry) => {
                let wait = retry.wait_ms.and_then(|wait| i64::try_from(wait).ok());
                let at = wait.map(|wait| now.saturating_add(wait));
                self.retry = Some((retry.clone(), at));
                acts = self.release();
            }
            Event::Finished { id, finish } => {
                if *finish == Finish::Patched
                    && let Some(Tool::Patch { changes }) = self.feed.tool(id)
                {
                    self.changes.extend(changes.iter().cloned());
                }
                self.stopping.retain(|own| own != id);
            }
            Event::Heard(text) => {
                self.unwait(text);
                if let Some(turn) = &mut self.turn {
                    turn.heard = true;
                }
            }
            Event::Refused { text, .. } => {
                self.unwait(text);
                acts.push(Act::GiveBack(vec![text.clone()]));
            }
            Event::Parts(parts) => self.parts = Some(*parts),
            Event::Usage(usage) => {
                let wrote = usage.output.saturating_sub(self.usage.output);
                self.timed(wrote, now);
                self.usage = *usage;
            }
            Event::Limits(limits) => self.limits = Some(limits.clone()),
            Event::Effort(effort) => {
                self.effort = Some(effort.clone()).filter(|effort| !effort.is_empty());
            }
            // The row under the message box says what the session may do. What changed is said
            // once, in the terminal's words.
            Event::Permissions(may) => {
                let said = match (self.session.read_only, may.read_only) {
                    (false, true) => Some(format!(
                        "Read-only is on: no edits, no network and no approvals. Commands already \
                         running keep their access. {} turns it off.",
                        keys::ALL[keys::READ_ONLY].written()
                    )),
                    (true, false) => {
                        Some("Read-only is off: the profile's permissions apply again.".into())
                    }
                    _ => None,
                };
                let asked = std::mem::take(&mut self.asked_read_only);
                let turned_on = !self.session.read_only && may.read_only;
                let mut may = may.clone();
                let wider = std::mem::take(&mut may.wider);
                self.session.may(may);
                if let Some(said) = said {
                    self.feed.take(&Event::Note(said), now);
                }
                if turned_on && !wider.is_empty() {
                    let mut card = Card::to_stop(wider, &self.session.cwd);
                    card.since = now;
                    acts.extend(self.put_up(card));
                } else if asked && !self.session.read_only && self.turn.is_none() {
                    // What was sent meanwhile was meant for a session that changes nothing.
                    let held = std::mem::take(&mut self.held);
                    acts.extend((!held.is_empty()).then_some(Act::GiveBack(held)));
                }
                acts.extend(self.go_on());
            }
            Event::Skills(skills) => self.session.skills.clone_from(skills),
            // Only a terminal asks for these.
            Event::Compared(_) | Event::Sessions(_) => {}
            Event::Ask(ask) => {
                let mut card = Card::new(ask.clone(), &self.session.cwd);
                card.since = now;
                acts.extend(self.put_up(card));
            }
            Event::Withdrawn { id } => {
                let front = self.front();
                self.cards.retain(|card| card.ask.id != *id);
                if self.front() != front {
                    acts.push(Act::Asked);
                }
            }
            Event::Error { text, cause } => {
                let kept = self.turn.is_some_and(|turn| turn.heard && !turn.compacts);
                let mut text = words::failure(text, *cause, &self.session, kept);
                let most = self.parts.filter(|_| *cause == Cause::Full);
                if let Some(most) = most.and_then(|own| own.fullest()) {
                    text = format!("{text}\n{most}");
                }
                self.feed.failed(&text, now);
                // It could not even begin, so no end of it will come.
                if self.turn.take_if(|turn| !turn.started).is_some() {
                    let held = std::mem::take(&mut self.held);
                    acts.extend((!held.is_empty()).then_some(Act::GiveBack(held)));
                }
            }
            Event::TurnEnded { end, unread } => acts = self.ended(*end, unread),
            Event::Preview(_)
            | Event::Thinking(_)
            | Event::Text(_)
            | Event::Output { .. }
            | Event::Background { .. }
            | Event::LeftBehind { .. }
            | Event::Compacting
            | Event::Compacted { .. }
            | Event::Note(_)
            | Event::Warning(_)
            | Event::Quit => {}
        }
        self.feed.take(&event, now);
        if let Event::Finished { id, .. } = &event {
            acts.extend(self.not_to_stop(id));
        }
        let folds = self.feed.folds();
        acts.extend((!folds.is_empty()).then_some(Act::Fold(folds)));
        acts
    }

    /// Shows `card`, or keeps it behind those that come first.
    fn put_up(&mut self, card: Card) -> Option<Act> {
        let at = card.ask.place(self.cards.iter().map(|card| &card.ask));
        if at == 0 {
            // It takes the place of another one, which is shown anew after it.
            self.cards.iter_mut().for_each(Card::unseen);
        }
        self.cards.insert(at, card);
        (at == 0).then_some(Act::Asked)
    }

    /// The command of the call `id` ended, so there is nothing to ask about it any more, unless it left
    /// something running, which has the same name.
    fn not_to_stop(&mut self, id: &str) -> Vec<Act> {
        if self.feed.background().iter().any(|own| own.id == id) {
            return vec![];
        }
        let (front, had) = (self.front(), self.cards.len());
        let cwd = &self.session.cwd;
        self.cards.retain_mut(|card| !card.ended(id, cwd));
        let mut acts = vec![];
        if self.front() != front {
            acts.push(Act::Asked);
        }
        if self.cards.len() < had {
            acts.extend(self.go_on());
        }
        acts
    }

    /// An answer of so many tokens is over. One that came at once says nothing of how fast they come.
    fn timed(&mut self, wrote: u64, now: i64) {
        const FEWEST: u64 = 20;
        const SHORTEST: u64 = 500;
        let took = self.writes_since.take();
        let took = took.and_then(|since| u64::try_from(now.saturating_sub(since)).ok());
        if let Some(took) = took.filter(|took| *took >= SHORTEST && wrote >= FEWEST) {
            self.speed = Some(wrote * 1000 / took);
        }
    }

    fn does(&mut self, event: &Event) {
        let Some(turn) = &mut self.turn else { return };
        match event {
            Event::Preview(Piece::Reading(reading)) => turn.reading = Some(*reading),
            // These come beside it.
            Event::Usage(_)
            | Event::Note(_)
            | Event::Effort(_)
            | Event::Skills(_)
            | Event::Parts(_)
            | Event::Limits(_)
            | Event::Permissions(_) => {}
            _ => turn.reading = None,
        }
        turn.doing = match event {
            Event::Preview(Piece::Thinking(_)) => Some("Thinking"),
            Event::Preview(Piece::Text(_)) => Some("Writing"),
            Event::Preview(Piece::Call(tool)) => match tool.as_str() {
                "apply_patch" => Some("Writing a change"),
                "exec_command" => Some("Writing a command"),
                _ => None,
            },
            Event::Compacting => Some("Compacting"),
            // These say nothing of what the model does.
            Event::Usage(_)
            | Event::Parts(_)
            | Event::Limits(_)
            | Event::Note(_)
            | Event::Output { .. }
            | Event::Effort(_)
            | Event::Permissions(_)
            | Event::Skills(_)
            | Event::Retrying(_) => turn.doing,
            _ => None,
        };
    }

    fn unwait(&mut self, text: &str) {
        let same = |told: &String| told.trim() == text.trim();
        if let Some(at) = self.told.iter().position(same) {
            self.told.remove(at);
        }
    }

    fn ended(&mut self, end: End, unread: &[String]) -> Vec<Act> {
        let mut acts = vec![];
        let front = self.front();
        // No answer to the turn's own counts any more.
        self.cards
            .retain(|card| card.ask.of_extension() || card.is_own());
        if self.front() != front {
            acts.push(Act::Asked);
        }
        self.turn = None;
        self.retry = None;
        for text in unread {
            self.unwait(text);
        }
        let held = std::mem::take(&mut self.held);
        self.unseen = match end {
            End::Done => Some(Attention::Done),
            End::Failed => Some(Attention::Failed),
            // The person did that.
            End::Stopped => None,
        };
        // What was said to a turn that went well goes on with the next one. After a stop or a
        // failure it may be true no more.
        let mut back = unread.to_vec();
        if end == End::Done && self.holds() {
            self.held = held;
        } else if end == End::Done {
            acts.extend(held.into_iter().flat_map(|text| self.tell(text)));
        } else {
            back.extend(held);
        }
        acts.extend((!back.is_empty()).then_some(Act::GiveBack(back)));
        acts
    }

    /// The engine is gone. What it had not read is the person's again.
    pub fn lost(&mut self, now: i64) -> Vec<Act> {
        let mut acts = vec![];
        if !self.cards.is_empty() {
            self.cards.clear();
            acts.push(Act::Asked);
        }
        self.turn = None;
        self.asked_read_only = false;
        self.stopping.clear();
        self.undoes = None;
        self.feed.lost(now);
        let mut said = std::mem::take(&mut self.told);
        said.append(&mut self.held);
        acts.extend((!said.is_empty()).then_some(Act::GiveBack(said)));
        acts
    }

    /// The number of the question that is on the screen.
    pub fn front(&self) -> Option<u64> {
        self.cards.front().map(|card| card.ask.id)
    }

    /// The question in front was answered, and is gone before the engine says so: nothing can
    /// answer it twice. `stops` is whether a yes to the window's own question went out.
    pub fn answered(&mut self, stops: bool, now: i64) -> Vec<Act> {
        let Some(card) = self.cards.pop_front().filter(Card::is_own) else {
            return vec![];
        };
        match stops {
            true => self.stopping.extend(card.stops().cloned()),
            false => self.feed.take(&Event::Note(card.left_running()), now),
        }
        // The engine waits with the next turn until they are gone.
        self.go_on()
    }

    /// The share of the context that is used, in percent.
    pub fn context(&self) -> Option<u64> {
        let limit = self.session.limit.filter(|limit| *limit > 0)?;
        Some((self.usage.context as f64 / limit as f64 * 100.0).round() as u64)
    }
}

#[cfg(test)]
#[path = "talk_tests.rs"]
mod tests;
