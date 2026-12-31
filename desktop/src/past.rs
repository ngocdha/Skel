//! Going back to before an earlier message, with the conversation, the files or both. The conversation
//! goes on in a new session, so the old one stays whole. And what is read from the saved sessions: what
//! they used, which of them say some words, and one of them as a file.

use skel_events::past::Back;
use skel_events::past::Fork;
use skel_events::past::Point;
use skel_events::past::Saying;
use skel_events::past::Spending;
use skel_events::printable;

use super::*;
use crate::card::QUIET;

/// Where a file for the conversation is named.
pub const EXPORT: &str = "export-file";
/// The list of the messages to go back to.
pub const POINTS: &str = "rewind-points";
/// The fewest letters that the sessions are searched for.
const FEWEST: usize = 3;

/// The days that the use can be told of.
pub const DAYS: [(u32, &str); 4] = [
    (1, "24 hours"),
    (7, "7 days"),
    (30, "30 days"),
    (90, "90 days"),
];

pub struct Past {
    /// The words that the names of the changed files are looked for by.
    pub names: TextEdit,
    pub message: TextEdit,
    pub branch: TextEdit,
    pub rewind: Option<Rewind>,
    /// What the new session begins with: words for its message box, and whether they are sent.
    begins: Option<(String, bool)>,
    pub days: u32,
    pub spending: Option<Known<Spending>>,
    /// Which sessions say the words that were looked for last.
    pub saying: Option<(String, Known<Saying>)>,
    pub export: TextEdit,
    /// The session that is written to a file, whether that is under way, and why it did not work.
    pub exports: Option<String>,
    pub writes: bool,
    pub not_written: Option<String>,
    /// What is written in a side chat.
    pub ask: TextEdit,
}

impl Default for Past {
    fn default() -> Self {
        let none = || TextEdit::new("");
        Self {
            names: none(),
            message: none(),
            branch: none(),
            rewind: None,
            begins: None,
            days: 7,
            spending: None,
            saying: None,
            export: none(),
            exports: None,
            writes: false,
            not_written: None,
            ask: none(),
        }
    }
}

/// The question where to go back to, and with what.
#[derive(Default)]
pub struct Rewind {
    /// The turns, the last first, once the engine told them.
    pub points: Option<Vec<Point>>,
    /// The message that it was asked at, and how many with the same words follow it.
    wants: Option<(String, usize)>,
    /// The answer is to be written again, from the same words.
    pub again: bool,
    pub chosen: usize,
    /// What it does to the files, of the turn that is chosen.
    pub back: Option<Back>,
    /// From when a press on something that changes files counts.
    from: Option<f64>,
    /// The files go back now. Then the conversation does too, or not.
    pub restores: Option<bool>,
    pub why: Option<String>,
}

impl Rewind {
    pub fn point(&self) -> Option<&Point> {
        self.points.as_ref()?.get(self.chosen)
    }
}

/// The place of the message that has these words and so many of the same after it, the last first.
fn place(points: &[Point], (words, after): &(String, usize)) -> Option<usize> {
    let same = |own: &&(usize, &Point)| printable(&own.1.said).trim() == words.trim();
    let all: Vec<(usize, &Point)> = points.iter().enumerate().collect();
    all.iter().filter(same).nth(*after).map(|own| own.0)
}

impl App {
    // ---- back to before a message ----------------------------------------------------------

    pub fn can_rewind(&self) -> bool {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        let ready = talk.is_some_and(|own| !own.running() && own.session.file.is_some());
        ready && !self.is_leaving() && self.has_own_messages()
    }

    pub fn rewind(&mut self, tx: &mut Tx) {
        self.ask_rewind(None, false, tx);
    }

    /// Has the last message answered once more.
    pub fn answer_again(&mut self, tx: &mut Tx) {
        self.ask_rewind(None, true, tx);
    }

    /// The same for the message with this ID in the transcript.
    pub fn rewind_to(&mut self, id: &str, tx: &mut Tx) {
        use opencode_kit::model::Message;
        let Some(talk) = &self.talk else { return };
        let mut after = vec![];
        for own in talk.feed.transcript().messages.iter().rev() {
            if let Message::User { id: own, text } = own {
                let words = text.with_str(str::to_owned);
                if own == id {
                    let same = after.iter().filter(|own| **own == words).count();
                    return self.ask_rewind(Some((words, same)), false, tx);
                }
                after.push(words);
            }
        }
    }

    fn ask_rewind(&mut self, wants: Option<(String, usize)>, again: bool, tx: &mut Tx) {
        if !self.can_rewind() || tx.key_repeat() {
            return;
        }
        let Some(talk) = &self.talk else { return };
        self.past.rewind = Some(Rewind {
            wants,
            again,
            ..Rewind::default()
        });
        if let Some(engine) = &self.engine {
            let run = talk.run.clone();
            engine.say(Up::Points { run });
        }
        self.edit.focused = false;
        self.dialog = Some(Dialog::Rewind);
        tx.focus_when_shown(POINTS, true);
        tx.instant();
    }

    pub(super) fn hear_points(&mut self, mut points: Vec<Point>, tx: &mut Tx) {
        points.reverse();
        let Some(rewind) = &mut self.past.rewind else {
            return;
        };
        let wants = rewind.wants.take();
        rewind.chosen = match &wants {
            // What was said to a turn that ran is a part of it, and the turn is close by.
            Some(own) => place(&points, own).unwrap_or(0),
            None => 0,
        };
        let last = points.first().cloned();
        rewind.points = Some(points);
        // Nothing but words came of it, so there is nothing to ask.
        if rewind.again
            && let Some(last) = last.filter(|own| own.files == 0 && own.commands == 0)
        {
            return self.go_on_before(&last, true, tx);
        }
        self.look_back(tx);
    }

    /// Chooses the message at this place in the list.
    pub fn choose_point(&mut self, at: usize, tx: &mut Tx) {
        let Some(rewind) = &mut self.past.rewind else {
            return;
        };
        let count = rewind.points.as_ref().map_or(0, Vec::len);
        if rewind.restores.is_some() || at >= count || at == rewind.chosen {
            return;
        }
        rewind.chosen = at;
        // What was to be sent again is the last one.
        rewind.again = false;
        self.look_back(tx);
    }

    pub fn points_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(rewind) = &self.past.rewind else {
            return false;
        };
        let last = rewind.points.as_ref().map_or(0, Vec::len).saturating_sub(1);
        let to = match ev.key {
            Key::Up => rewind.chosen.saturating_sub(1),
            Key::Down => (rewind.chosen + 1).min(last),
            Key::Home => 0,
            Key::End => last,
            _ => return false,
        };
        self.choose_point(to, tx);
        tx.scroll_into_view_in(POINTS, point_key(to));
        true
    }

    /// Asks what going back does to the files.
    fn look_back(&mut self, tx: &mut Tx) {
        let Some(rewind) = &mut self.past.rewind else {
            return;
        };
        (rewind.back, rewind.from, rewind.why) = (None, None, None);
        let turn = rewind.point().map(|own| own.turn.clone());
        if let (Some(turn), Some(engine), Some(talk)) = (turn, &self.engine, &self.talk) {
            let run = talk.run.clone();
            engine.say(Up::Back { run, turn });
        }
        tx.instant();
    }

    pub(super) fn hear_back(&mut self, back: Back, tx: &mut Tx) {
        let Some(rewind) = &mut self.past.rewind else {
            return;
        };
        if rewind.point().is_none_or(|own| own.turn != back.turn) {
            return;
        }
        rewind.back = Some(back.clone());
        rewind.from = None;
        tx.after_presented(move |app: &mut App, outcome, tx| {
            if matches!(outcome, rune::PresentedOutcome::Presented(_)) {
                app.back_shown(&back, tx);
            }
        });
        tx.instant();
    }

    /// What it does to the files was on the screen. A yes counts from a while after that.
    pub fn back_shown(&mut self, back: &Back, tx: &mut Tx) {
        let from = self.clock + QUIET;
        let own = self.past.rewind.as_mut();
        if let Some(own) = own.filter(|own| own.back.as_ref() == Some(back)) {
            tx.wake_at(*own.from.get_or_insert(from));
        }
    }

    pub fn back_counts(&self) -> bool {
        let from = self.past.rewind.as_ref().and_then(|own| own.from);
        from.is_some_and(|from| self.clock >= from)
    }

    /// The person chose what goes back: the files, the conversation, or both.
    pub fn go_back(&mut self, files: bool, words: bool, tx: &mut Tx) {
        let live =
            self.stage == Stage::Live && !self.leaving && self.dialog == Some(Dialog::Rewind);
        let idle = self.talk.as_ref().is_some_and(|own| !own.running());
        let counts = self.back_counts();
        let now = self.clock;
        let Some(rewind) = self.past.rewind.as_mut().filter(|_| live && idle) else {
            return;
        };
        if tx.key_repeat() || rewind.restores.is_some() {
            return;
        }
        let Some(point) = rewind.point().cloned() else {
            return;
        };
        if !files {
            let again = rewind.again;
            return self.go_on_before(&point, again, tx);
        }
        if !counts {
            // Someone still clicks, and so did not read it yet.
            rewind.from = rewind.from.map(|_| now + QUIET);
            if let Some(from) = rewind.from {
                tx.wake_at(from);
            }
            return;
        }
        let Some(digest) = rewind.back.as_ref().map(|own| own.digest.clone()) else {
            return;
        };
        rewind.restores = Some(words);
        rewind.why = None;
        if let (Some(engine), Some(talk)) = (&self.engine, &self.talk) {
            let (run, turn) = (talk.run.clone(), point.turn);
            engine.say(Up::Restore { run, turn, digest });
        }
        tx.instant();
    }

    pub(super) fn hear_restored(&mut self, why: Option<String>, tx: &mut Tx) {
        self.files.changed();
        self.ask_changes();
        let Some(rewind) = &mut self.past.rewind else {
            return;
        };
        let words = rewind.restores.take() == Some(true);
        if let Some(why) = why {
            tx.announce(printable(&why), LiveRegion::Assertive);
            // Something is another way by now, so it is looked at anew.
            self.look_back(tx);
            if let Some(rewind) = &mut self.past.rewind {
                rewind.why = Some(why);
            }
            return;
        }
        let again = rewind.again;
        match rewind.point().cloned().filter(|_| words) {
            Some(point) => self.go_on_before(&point, again, tx),
            None => {
                self.leave_rewind(tx);
                self.mention("The files are back as they were", tx);
            }
        }
    }

    pub fn leave_rewind(&mut self, tx: &mut Tx) {
        // The engine writes files, and says in a moment what became of that.
        if self
            .past
            .rewind
            .as_ref()
            .is_some_and(|own| own.restores.is_some())
        {
            return;
        }
        self.past.rewind = None;
        self.dialog = None;
        self.give_back_keys(tx);
        tx.instant();
    }

    /// Goes on from before this turn in a new session, with its words in the message box, or sent.
    fn go_on_before(&mut self, point: &Point, send: bool, tx: &mut Tx) {
        self.past.rewind = None;
        self.dialog = None;
        let (Some(talk), Some(open)) = (&self.talk, &self.opened) else {
            return;
        };
        let profile = open.profile.clone();
        let saved = Listed {
            id: talk.session.thread_id.clone(),
            asked: self.called(),
            name: None,
            pinned: false,
            profile: Some(profile.clone()),
            folder: talk.session.cwd.clone(),
            used: 0,
            busy: false,
        };
        let fork = Fork {
            session: saved.id.clone(),
            before: Some(point.turn.clone()),
        };
        self.form.confirmed = None;
        self.keep_first();
        self.form.resume = Some(saved);
        self.form.fork = Some(fork);
        self.past.begins = Some((point.said.clone(), send));
        self.choose(&profile);
        let plain = self.chosen().map(|own| own.confirms) == Some(Confirms::Nothing);
        match self.wanted() {
            Ok(open) if plain => self.turn_to(Next::Open(open), tx),
            // The account is confirmed for each session, and this is another one.
            _ => self.turn_to(Next::Home, tx),
        }
    }

    /// The session is there. If it goes on from another one, the words of that are the first here.
    pub(super) fn begin_fork(&mut self, tx: &mut Tx) {
        self.past.names = TextEdit::new("");
        let forks = self.opened.as_ref().is_some_and(|own| own.fork.is_some());
        let Some((words, send)) = self.past.begins.take_if(|_| forks) else {
            return;
        };
        // Its first message is that of the other one, so it is called after the one that it began at.
        let line = words.lines().find(|own| !own.trim().is_empty());
        self.name = line.map(|own| skel_events::one_row(own.trim()));
        self.edit = TextEdit::new(&words);
        self.edit.focused = true;
        if send {
            self.say(tx);
        }
    }

    // ---- what the sessions used ------------------------------------------------------------

    pub fn look_spending(&mut self, days: u32) {
        self.past.days = days;
        self.past.spending = Some(match self.question(Up::Spend { days }) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        });
    }

    // ---- which of them say some words ------------------------------------------------------

    /// The words that the palette can have the sessions searched for.
    pub fn searchable(&self) -> Option<&str> {
        let words = self.palette.text.trim();
        (words.chars().count() >= FEWEST).then_some(words)
    }

    pub fn find_sessions(&mut self, words: &str, tx: &mut Tx) {
        let asked = match self.question(Up::Find {
            words: words.into(),
        }) {
            Ok(()) => Known::Asked,
            Err(why) => Known::Failed(why),
        };
        self.past.saying = Some((words.into(), asked));
        self.palette_at = 0;
        tx.instant();
    }

    /// What was found of the words that are written now.
    pub fn said_in(&self) -> Option<&Known<Saying>> {
        let (words, own) = self.past.saying.as_ref()?;
        (words == self.palette.text.trim()).then_some(own)
    }

    // ---- one of them as a file -------------------------------------------------------------

    pub fn can_export(&self) -> bool {
        let talk = self.talk.as_ref();
        talk.is_some_and(|own| own.session.file.is_some()) && self.has_own_messages()
    }

    pub fn ask_export(&mut self, tx: &mut Tx) {
        let Some(talk) = self.talk.as_ref().filter(|_| self.can_export()) else {
            return;
        };
        let name = format!("skel-{}.md", talk.session.thread_id);
        let file = words::folder(&talk.session.cwd, self.home_folder.as_deref());
        self.past.export = TextEdit::new(format!("{}/{name}", file.trim_end_matches('/')));
        self.past.exports = Some(talk.session.thread_id.clone());
        self.past.not_written = None;
        self.past.writes = false;
        self.edit.focused = false;
        self.dialog = Some(Dialog::Export);
        tx.focus_when_shown(EXPORT, false);
        tx.instant();
    }

    pub fn export(&mut self, tx: &mut Tx) {
        let Some(session) = self.past.exports.clone().filter(|_| !self.past.writes) else {
            return;
        };
        let file = words::typed(&self.past.export.text, self.home_folder.as_deref());
        let Some(file) = file else {
            self.past.not_written = Some("Enter a file path that starts with / or ~".into());
            return tx.instant();
        };
        self.past.not_written = None;
        match self.question(Up::Export { session, file }) {
            Ok(()) => self.past.writes = true,
            Err(why) => self.past.not_written = Some(why),
        }
        tx.instant();
    }

    fn hear_exported(&mut self, why: Option<String>) {
        self.past.writes = false;
        if self.dialog != Some(Dialog::Export) {
            return;
        }
        match why {
            Some(why) => self.past.not_written = Some(why),
            None => {
                self.dialog = None;
                self.past.exports = None;
                opencode_ui::toast::succeed(self, "Conversation exported", "");
            }
        }
    }

    pub fn leave_export(&mut self, tx: &mut Tx) {
        self.dialog = None;
        self.give_back_keys(tx);
        tx.instant();
    }

    /// Takes the answer to one of these questions. Whether it was one.
    pub(super) fn hear_past(&mut self, down: Down) -> bool {
        match down {
            Down::Spending(own) => {
                // Another time can have been chosen since.
                if own.days == self.past.days {
                    self.past.spending = Some(Known::Is(own));
                }
            }
            Down::Saying(own) => {
                if let Some((words, known)) = &mut self.past.saying
                    && *words == own.words
                {
                    *known = Known::Is(own);
                }
            }
            Down::Exported { why } => self.hear_exported(why),
            _ => return false,
        }
        true
    }

    /// The engine that these were asked of is gone.
    pub(super) fn past_failed(&mut self, why: &str) {
        if let Some(own @ Known::Asked) = &mut self.past.spending {
            *own = Known::Failed(why.into());
        }
        if let Some((_, own @ Known::Asked)) = &mut self.past.saying {
            *own = Known::Failed(why.into());
        }
        if std::mem::take(&mut self.past.writes) {
            self.past.not_written = Some(why.into());
        }
    }
}

/// The element of the message at this place.
pub fn point_key(at: usize) -> String {
    format!("point-{at}")
}
