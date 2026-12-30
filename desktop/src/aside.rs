//! The sessions that are open while another one is in front. Each keeps an engine of its own, so its
//! turn goes on, and its questions wait until the person comes back to it: nothing answers a question
//! that is not on the screen. All of them end with the window.

use super::*;

/// The most sessions that stay open aside with nothing to do or to tell. Each is a process. The one
/// that was left first is saved and ended, and opens again from the list.
const IDLE: usize = 4;

/// All that belongs to one session, while it is not the one in front.
pub struct Aside {
    /// The place among the open sessions, by when they were opened.
    order: u64,
    engine: Option<Engine>,
    stage: Stage,
    talk: Option<Talk>,
    panels: Vec<Panel>,
    opened: Option<Open>,
    name: Option<String>,
    over: Option<(u8, Option<String>)>,
    /// It is being saved, and goes away then.
    leaving: bool,
    edit: TextEdit,
    pasted: Pasted,
    why: TextEdit,
    too_long: bool,
    no_command: Option<(String, String)>,
    watch: Watch,
    branch: Option<String>,
    changes: bool,
    beside: Beside,
    changes_shown: DiffDocState,
    notes: Notes,
    last_line: Option<DiffLine>,
    /// The cards that are folded once it is in front, where the view knows its files.
    folds: Vec<FileCard>,
}

/// A session that is open here, as it is listed.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub id: String,
    pub name: String,
    pub folder: PathBuf,
    pub profile: String,
    pub branch: Option<String>,
    pub front: bool,
    /// What it is at. `None` once it ended by itself.
    pub at: Option<Attention>,
    /// It is being saved, and cannot be chosen.
    pub leaving: bool,
}

impl Opened {
    pub fn needs_you(&self) -> bool {
        self.at == Some(Attention::Asked)
    }
}

/// What came of listening to a session aside.
#[derive(Default)]
struct Heard {
    /// Its row is another one now.
    changed: bool,
    /// The saved sessions are others now.
    listed: bool,
    /// It is saved, and nothing of it is left.
    gone: bool,
}

impl Aside {
    fn blank() -> Self {
        Self {
            order: 0,
            engine: None,
            stage: Stage::Home,
            talk: None,
            panels: vec![],
            opened: None,
            name: None,
            over: None,
            leaving: false,
            edit: TextEdit::new(""),
            pasted: Pasted::default(),
            why: TextEdit::new(""),
            too_long: false,
            no_command: None,
            watch: Watch::default(),
            branch: None,
            changes: false,
            beside: Beside::default(),
            changes_shown: DiffDocState::new(vec![]),
            notes: Notes::default(),
            last_line: None,
            folds: vec![],
        }
    }

    fn id(&self) -> Option<&str> {
        self.talk
            .as_ref()
            .map(|talk| talk.session.thread_id.as_str())
    }

    /// What it has beside it, if it is of this run.
    pub fn beside_of(&mut self, run: &Run) -> Option<&mut Beside> {
        let own = self.talk.as_ref().is_some_and(|talk| talk.run == *run);
        own.then_some(&mut self.beside)
    }

    /// The session itself, if it is of this run.
    pub fn talk_of(&mut self, run: &Run) -> Option<&mut Talk> {
        self.talk.as_mut().filter(|talk| talk.run == *run)
    }

    pub fn chats(&mut self) -> impl Iterator<Item = &mut Chat> {
        self.beside.chats()
    }

    fn at(&self) -> Option<Attention> {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live)?;
        Some(talk.attention())
    }

    fn works(&self) -> bool {
        !self.leaving && self.stage == Stage::Live && self.talk.as_ref().is_some_and(works)
    }

    /// Nothing runs, waits or is to be told.
    fn idles(&self) -> bool {
        !self.leaving && !self.works() && self.at() == Some(Attention::Idle)
    }

    fn say(&self, request: Request) {
        if let (Some(engine), Some(talk)) = (&self.engine, &self.talk) {
            let run = talk.run.clone();
            engine.say(Up::Do { run, request });
        }
    }

    fn act(&mut self, acts: Vec<Act>) {
        for act in acts {
            match act {
                Act::Send(request) => self.say(request),
                Act::GiveBack(texts) => give_back(&mut self.edit, &texts.join("\n\n")),
                // It is put to the person when they come back.
                Act::Asked => {}
                Act::Fold(cards) => self.folds.extend(cards),
            }
        }
    }

    fn hear(&mut self, now: i64) -> Heard {
        let mut heard = Heard::default();
        let before = self.at();
        for _ in 0..500 {
            let Some(word) = self.engine.as_ref().and_then(Engine::next) else {
                break;
            };
            match word {
                Word::Says(Down::Event(event)) => {
                    let ended = matches!(event, skel_events::Event::TurnEnded { .. });
                    self.beside.heard(&event);
                    heard.listed |= ended;
                    let acts = self.talk.as_mut().map(|talk| talk.happened(event, now));
                    self.act(acts.unwrap_or_default());
                    if ended {
                        let cwd = self.talk.as_ref().map(|talk| &talk.session.cwd);
                        self.branch = cwd.and_then(|cwd| words::branch(cwd));
                    }
                }
                Word::Says(Down::Sees { panel, value }) => {
                    let own = self.panels.iter_mut().find(|own| own.name == panel);
                    own.into_iter().for_each(|own| own.sees(value.clone()));
                }
                Word::Says(Down::Revoked { panel }) => self.panels.retain(|own| own.name != panel),
                Word::Says(Down::Over { code, error }) => self.over = Some((code, error)),
                // It is asked again, and all of it drawn, once the session is in front.
                Word::Says(Down::Compared(own)) => {
                    if let Some(talk) = &mut self.talk {
                        talk.compares(own);
                    }
                }
                Word::Says(Down::Undone { why }) => {
                    if let Some(talk) = &mut self.talk {
                        talk.undid(why, now);
                    }
                }
                Word::Says(Down::Brought(own)) => {
                    if let Some(talk) = &mut self.talk {
                        talk.brings(own);
                    }
                }
                Word::Says(Down::Committed(own)) => {
                    if let Some(talk) = &mut self.talk {
                        talk.review.commit.hears(own);
                    }
                }
                // The rest answers questions, or comes before a session is there.
                Word::Says(_) => {}
                Word::Gone(why) => {
                    if let Some(engine) = self.engine.take() {
                        engine.leave();
                    }
                    self.panels.clear();
                    self.pasted.lose_pictures();
                    let acts = self.talk.as_mut().map(|talk| talk.lost(now));
                    self.act(acts.unwrap_or_default());
                    self.stage = Stage::Over {
                        why: ended_by(self.over.take(), why),
                    };
                    heard.gone = self.leaving;
                    heard.listed = true;
                }
            }
        }
        if let Some(talk) = &mut self.talk {
            talk.feed.settle();
        }
        heard.changed = self.at() != before || heard.gone;
        heard
    }
}

/// Whether there is something to come back to.
fn is_kept(talk: &Talk) -> bool {
    works(talk) || !is_unsaved(talk)
}

/// Whether something runs that the end of the session would stop.
pub fn works(talk: &Talk) -> bool {
    talk.running() || !talk.feed.background().is_empty()
}

impl App {
    /// Changes places: what was in front is in `own`, and what was there is in front.
    fn swap(&mut self, own: &mut Aside) {
        use std::mem::swap;
        swap(&mut self.order, &mut own.order);
        swap(&mut self.engine, &mut own.engine);
        swap(&mut self.stage, &mut own.stage);
        swap(&mut self.talk, &mut own.talk);
        swap(&mut self.panels, &mut own.panels);
        swap(&mut self.opened, &mut own.opened);
        swap(&mut self.name, &mut own.name);
        swap(&mut self.over, &mut own.over);
        swap(&mut self.leaving, &mut own.leaving);
        swap(&mut self.edit, &mut own.edit);
        swap(&mut self.pasted, &mut own.pasted);
        swap(&mut self.why, &mut own.why);
        swap(&mut self.too_long, &mut own.too_long);
        swap(&mut self.no_command, &mut own.no_command);
        swap(&mut self.watch, &mut own.watch);
        swap(&mut self.branch, &mut own.branch);
        swap(&mut self.changes, &mut own.changes);
        swap(&mut self.beside, &mut own.beside);
        swap(&mut self.changes_shown, &mut own.changes_shown);
        swap(&mut self.notes, &mut own.notes);
        swap(&mut self.last_line, &mut own.last_line);
    }

    /// Goes on to `next`, and lets the session that is in front go on aside.
    pub(super) fn turn_to(&mut self, next: Next, tx: &mut Tx) {
        self.dialog = None;
        self.leave_tab(tx);
        if self.leaving {
            // It is saved first. The next one can be the same.
            self.after = Some(next);
        } else {
            self.put_aside();
            self.next(next, tx);
        }
        tx.instant();
    }

    /// Takes the session away from the front. One in which nothing was said is not kept: there is
    /// nothing to come back to but what was written, which is a draft.
    fn put_aside(&mut self) {
        match self.stage {
            Stage::Live if self.talk.as_ref().is_some_and(is_kept) => {
                self.looks_away();
                let mut own = Aside::blank();
                self.swap(&mut own);
                own.edit.focused = false;
                own.notes.rest();
                self.asides.push(own);
                self.close();
                self.end_idle();
            }
            Stage::Live | Stage::Opening => {
                self.send(Request::Quit);
                if let Some(engine) = self.engine.take() {
                    engine.leave();
                }
                self.begins = false;
                match self.talk {
                    Some(_) => self.close(),
                    // What was to be said first is still in the message box.
                    None => self.stage = Stage::Home,
                }
            }
            Stage::Home | Stage::Over { .. } => {}
        }
    }

    /// Ends the sessions that were left first and have nothing to do, where there are many.
    fn end_idle(&mut self) {
        let idle = |app: &Self| app.asides.iter().filter(|own| own.idles()).count();
        while idle(self) > IDLE {
            let Some(at) = self.asides.iter().position(Aside::idles) else {
                return;
            };
            let mut own = self.asides.remove(at);
            // Its comments and what was written are a draft from here on.
            self.swap(&mut own);
            self.keep_draft();
            self.swap(&mut own);
            own.say(Request::Quit);
            own.leaving = true;
            if let Some(engine) = &mut own.engine {
                engine.finish();
            }
            self.asides.insert(at, own);
        }
    }

    /// Puts the open session `id` in front. A question that waits there is put to the person anew: no
    /// key or click that was meant for what was there before answers it.
    pub fn bring(&mut self, id: &str, tx: &mut Tx) {
        let own = |own: &Aside| own.id() == Some(id) && !own.leaving;
        let Some(at) = self.asides.iter().position(own) else {
            return;
        };
        if self.leaving {
            self.after = Some(Next::Bring(id.into()));
            return;
        }
        let mut own = self.asides.remove(at);
        self.leave_tab(tx);
        self.keep_first();
        self.put_aside();
        self.close();
        self.swap(&mut own);
        self.fold(&own.folds);
        if self.focused {
            self.looks_back(tx);
        }
        self.dialog = None;
        self.arrives = false;
        self.card_has_keys = false;
        self.lines_have_keys = false;
        self.filter.focused = false;
        self.files.changed();
        let mut said = self.called();
        if let Some(card) = self.talk.as_mut().and_then(|talk| talk.cards.front_mut()) {
            card.unseen();
            said = format!("{said}. Skel needs you. {}", card.ask.title);
            self.take_cover();
        }
        self.bring_changes();
        self.come_back(tx);
        tx.announce(said, LiveRegion::Polite);
        self.focus(tx);
        self.watch(tx);
        tx.instant();
    }

    /// What the session in front is called.
    pub fn called(&self) -> String {
        let of = |talk: &Talk| self.name.clone().unwrap_or_else(|| title(talk));
        self.talk.as_ref().map(of).unwrap_or_default()
    }

    /// Hears the sessions aside, and alerts the person to one that wants them.
    pub(super) fn hear_asides(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let mut listed = false;
        let now = self.began + Duration::from_secs_f64(self.clock.max(0.0));
        for at in 0..self.asides.len() {
            let own = &mut self.asides[at];
            let before = own.at();
            let heard = own.hear(self.now_ms);
            changed |= heard.changed;
            listed |= heard.listed;
            let state = own.at().unwrap_or_default();
            let front = own.talk.as_ref().and_then(Talk::front);
            own.watch.focused = Some(self.focused);
            own.watch.at(state, front, now);
            let due = own.watch.due(now);
            if let Some(wait) = own.watch.wait(now) {
                tx.wake_at(self.clock + wait.as_secs_f64());
            }
            let Some(talk) = &self.asides[at].talk else {
                continue;
            };
            if state == Attention::Asked && before != Some(state) {
                let name = self.asides[at].name.clone();
                let name = name.unwrap_or_else(|| title(talk));
                tx.announce(format!("{name} needs you"), LiveRegion::Polite);
            }
            if let Some(alert) = due.filter(|_| !talk.session.alerts.silent) {
                self.tell(Some((alert, words::name(&talk.session.cwd))));
            }
        }
        let gone = |own: &mut Aside| own.leaving && own.engine.is_none();
        for own in self.asides.extract_if(.., gone) {
            if let Some(talk) = own.talk {
                let name = talk.feed.name().to_owned();
                session_view::forget_sessions(std::slice::from_ref(&name));
            }
        }
        if listed {
            self.look();
        }
        changed
    }

    /// Every session that is open here: those that need the person first, then as they were opened.
    pub fn open_sessions(&self) -> Vec<Opened> {
        let own = |talk: &Talk, name: &Option<String>, branch: &Option<String>, at| Opened {
            id: talk.session.thread_id.clone(),
            name: name.clone().unwrap_or_else(|| title(talk)),
            folder: talk.session.cwd.clone(),
            profile: talk.session.profile.clone(),
            branch: branch.clone(),
            front: false,
            at,
            leaving: false,
        };
        let asides = self.asides.iter().filter_map(|aside| {
            let talk = aside.talk.as_ref()?;
            let mut own = own(talk, &aside.name, &aside.branch, aside.at());
            own.leaving = aside.leaving;
            Some((aside.order, own))
        });
        let mut all: Vec<_> = asides.collect();
        if let Some(talk) = &self.talk {
            let at = (self.stage == Stage::Live).then(|| talk.attention());
            let mut own = own(talk, &self.name, &self.branch, at);
            (own.front, own.leaving) = (true, self.leaving);
            all.push((self.order, own));
        }
        all.sort_by_key(|(order, own)| (!own.needs_you(), *order));
        all.into_iter().map(|(_, own)| own).collect()
    }

    /// Those that wait for an answer and are not in front.
    pub fn needed(&self) -> Vec<Opened> {
        let mut all = self.open_sessions();
        all.retain(|own| own.needs_you() && !own.front);
        all
    }

    /// Goes to the next session that waits for an answer.
    pub fn go_needed(&mut self, tx: &mut Tx) {
        if let Some(own) = self.needed().first() {
            let id = own.id.clone();
            self.bring(&id, tx);
        }
    }

    /// What the session `id` is called that is open here and not in front.
    pub(super) fn name_aside(&mut self, id: &str, name: Option<String>) {
        if let Some(own) = self.asides.iter_mut().find(|own| own.id() == Some(id)) {
            own.name = name;
        }
    }

    /// Whether `id` is open here, and not in front.
    pub fn is_aside(&self, id: &str) -> bool {
        self.asides.iter().any(|own| own.id() == Some(id))
    }

    /// How many sessions have something that the end of the window would stop.
    pub fn at_work(&self) -> usize {
        let asides = self.asides.iter().filter(|own| own.works()).count();
        asides + usize::from(self.works())
    }

    /// Whether another session works in `folder`. Both would change the same files.
    pub fn shares(&self, folder: &Path) -> bool {
        self.open_sessions()
            .iter()
            .any(|own| own.folder == folder && own.at.is_some() && !own.leaving)
    }

    /// The window goes. What was written in each session is kept, and every engine let go.
    pub(super) fn quit_asides(&mut self) {
        for mut own in std::mem::take(&mut self.asides) {
            if !own.leaving {
                self.swap(&mut own);
                self.keep_draft();
                self.swap(&mut own);
                own.say(Request::Quit);
            }
            if let Some(engine) = own.engine.take() {
                engine.leave();
            }
        }
    }
}

#[cfg(test)]
#[path = "aside_tests.rs"]
mod tests;
