//! A second conversation beside the session, about some words of an answer. It has an engine of its own,
//! which begins with what the session had by then, is read-only, and saves nothing. So nothing of it gets
//! into the session, and it is gone with its tab.

use skel_events::Event;
use skel_events::Piece;
use skel_events::attention::short;
use skel_events::one_row;
use skel_events::past::Fork;
use skel_events::printable;

use super::beside::Holds;
use super::*;

/// Where a question for it is written.
pub const ASK: &str = "side-ask";
/// The most of an answer that is kept as it comes in.
const LONG: usize = 1 << 20;

/// Something that was said or done in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    You(String),
    Skel(String),
    /// A call, on a row.
    Did(String),
    Failed(String),
}

pub struct Chat {
    /// The words that it is about.
    pub about: Vec<String>,
    fork: Fork,
    pub profile: String,
    folder: PathBuf,
    engine: Option<Engine>,
    run: Option<Run>,
    /// What waits until the engine is there, or done with what it does.
    waits: Vec<String>,
    pub lines: Vec<Line>,
    /// The answer that is being written.
    pub writes: String,
    pub works: bool,
    /// The engine is gone, and why.
    pub over: Option<String>,
}

impl Chat {
    fn new(about: Vec<String>, talk: &Talk, profile: &str) -> Self {
        Self {
            about,
            fork: Fork {
                session: talk.session.thread_id.clone(),
                before: None,
            },
            profile: profile.into(),
            folder: talk.session.cwd.clone(),
            engine: None,
            run: None,
            waits: vec![],
            lines: vec![],
            writes: String::new(),
            works: false,
            over: None,
        }
    }

    /// What it is called in the row of tabs.
    pub fn name(&self) -> String {
        let first = self.lines.iter().find_map(|own| match own {
            Line::You(text) => Some(one_row(text)),
            _ => None,
        });
        short(first.unwrap_or_else(|| "Side chat".into()), 60)
    }

    /// Whether it began, and so has to be confirmed no more.
    pub fn is_open(&self) -> bool {
        self.engine.is_some()
    }

    /// Gives it an engine that a test speaks for.
    #[cfg(test)]
    pub fn pretend(&mut self, engine: Engine) {
        self.engine = Some(engine);
    }

    fn does(&self, request: Request) {
        if let (Some(engine), Some(run)) = (&self.engine, &self.run) {
            let run = run.clone();
            engine.say(Up::Do { run, request });
        }
    }

    fn say(&mut self, text: String) {
        // The first question says what it is about.
        let is_first = !self.lines.iter().any(|own| matches!(own, Line::You(_)));
        let mut words = String::new();
        if is_first && !self.about.is_empty() {
            for line in &self.about {
                words.push_str(&format!("> {line}\n"));
            }
            words.push('\n');
        }
        words.push_str(&text);
        self.lines.push(Line::You(text));
        self.waits.push(words);
        self.tells();
    }

    /// Says what waits, once the engine can hear it.
    fn tells(&mut self) {
        if self.run.is_none() || self.works || self.waits.is_empty() {
            return;
        }
        self.works = true;
        let words = std::mem::take(&mut self.waits).join("\n\n");
        self.does(Request::Say(words));
    }

    fn happened(&mut self, event: Event) {
        match event {
            Event::Preview(Piece::Text(text)) => {
                if self.writes.len() < LONG {
                    self.writes.push_str(&text);
                }
            }
            Event::Answer(text) => {
                self.writes.clear();
                self.lines.push(Line::Skel(text));
            }
            Event::Started { tool, .. } => {
                self.writes.clear();
                self.lines.push(Line::Did(crate::feed::told(&tool)));
            }
            Event::Refused { text, why } => {
                self.works = false;
                self.lines.push(Line::Failed(format!("{why}: {text}")));
            }
            Event::Error { text, .. } => self.lines.push(Line::Failed(text)),
            // It is read-only, so a question can only be about more than it may do. One about an
            // extension holds nothing up, and is for the session itself to ask.
            Event::Ask(ask) if !ask.of_extension() => self.does(Request::Answer {
                id: ask.id,
                allow: false,
                lasting: false,
                why: Some("This side chat only reads".into()),
            }),
            Event::TurnEnded { .. } => {
                self.works = false;
                self.writes.clear();
                self.tells();
            }
            _ => {}
        }
    }

    /// Takes what its engine says. Whether that is anything.
    fn hear(&mut self) -> bool {
        let mut any = false;
        for _ in 0..500 {
            let Some(word) = self.engine.as_ref().and_then(Engine::next) else {
                break;
            };
            any = true;
            match word {
                Word::Says(Down::Opened { run, .. }) => {
                    self.run = Some(run);
                    self.tells();
                }
                Word::Says(Down::Event(event)) => self.happened(event),
                Word::Says(Down::Over { error, .. }) => self.over = error,
                Word::Says(_) => {}
                Word::Gone(why) => {
                    if let Some(engine) = self.engine.take() {
                        engine.leave();
                    }
                    let why = self.over.take().or(why);
                    self.over = Some(
                        why.unwrap_or_else(|| "The engine stopped without saying why.".into()),
                    );
                    (self.run, self.works) = (None, false);
                    self.waits.clear();
                    break;
                }
            }
        }
        any
    }

    fn ends(&mut self) {
        self.does(Request::Quit);
        if let Some(engine) = self.engine.take() {
            engine.leave();
        }
    }
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.ends();
    }
}

impl App {
    /// The side chat in front.
    pub fn chat(&self) -> Option<&Chat> {
        match &self.beside.front()?.holds {
            Holds::Chat(own) => Some(own),
            _ => None,
        }
    }

    pub fn can_ask_beside(&self) -> bool {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live);
        talk.is_some_and(|own| own.session.file.is_some()) && self.has_own_messages()
    }

    /// Opens one about what is selected in an answer, or about nothing but the session.
    pub fn ask_beside(&mut self, tx: &mut Tx) {
        let about = self.selected_words(tx);
        let own = self.talk.as_ref().filter(|_| self.can_ask_beside());
        let Some((talk, open)) = own.zip(self.opened.as_ref()) else {
            return;
        };
        let chat = Chat::new(about, talk, &open.profile);
        let profile = chat.profile.clone();
        self.past.ask = TextEdit::new("");
        self.form.resume = None;
        self.form.fork = None;
        self.form.confirmed = None;
        self.choose(&profile);
        let number = self.add_tab(Holds::Chat(Box::new(chat)), tx);
        tx.clear_text_selection();
        self.choose_tab(Some(number), tx);
        self.write_ask(tx);
    }

    pub fn write_ask(&mut self, tx: &mut Tx) {
        self.edit.focused = false;
        self.past.ask.focused = true;
        tx.focus_when_shown(ASK, false);
        tx.instant();
    }

    /// Whether the account still has to be confirmed for the side chat in front, as for each session.
    pub fn chat_confirms(&self) -> Option<&Profile> {
        let chat = self.chat().filter(|own| !own.is_open())?;
        let profile = self
            .profiles()
            .iter()
            .find(|own| own.name == chat.profile)?;
        (profile.confirms != Confirms::Nothing).then_some(profile)
    }

    /// Sends what was written for the side chat in front, which begins with the first of it.
    pub fn send_ask(&mut self, tx: &mut Tx) {
        let text = self.past.ask.text.trim().to_owned();
        if text.is_empty() || tx.key_repeat() {
            return;
        }
        let Some(chat) = self.chat() else { return };
        if chat.over.is_some() {
            return tx.announce("The side chat has ended", LiveRegion::Polite);
        }
        let mut begins = None;
        if !chat.is_open() {
            let mut open = Open {
                profile: chat.profile.clone(),
                folder: chat.folder.clone(),
                fork: Some(chat.fork.clone()),
                aside: true,
                ..Open::default()
            };
            let profile = self.profiles().iter().find(|own| own.name == open.profile);
            let Some(profile) = profile else {
                return tx.announce("Its profile no longer exists", LiveRegion::Polite);
            };
            if let Err(why) = self.confirmed(profile, &mut open) {
                return tx.announce(why.to_owned(), LiveRegion::Polite);
            }
            begins = Some((self.start(), open));
            // It counts for this one alone.
            self.form.confirmed = None;
        }
        let Some(number) = self.beside.front().map(|own| own.number) else {
            return;
        };
        let Some(chat) = self.beside.chat_mut(number) else {
            return;
        };
        match begins {
            Some((Ok(engine), open)) => {
                engine.say(Up::Open(open));
                chat.engine = Some(engine);
            }
            Some((Err(why), _)) => {
                chat.over = Some(why);
                return tx.instant();
            }
            None => {}
        }
        chat.say(text);
        self.past.ask = TextEdit::new("");
        self.past.ask.focused = true;
        tx.scroll_to_bottom("side-lines");
        tx.instant();
    }

    pub fn stop_ask(&mut self, tx: &mut Tx) {
        if let Some(chat) = self.chat().filter(|own| own.works) {
            chat.does(Request::Interrupt);
        }
        tx.instant();
    }

    /// Copies its last answer.
    pub fn copy_ask(&mut self, tx: &mut Tx) {
        let last = self.chat().and_then(|own| {
            own.lines.iter().rev().find_map(|own| match own {
                Line::Skel(text) => Some(printable(text)),
                _ => None,
            })
        });
        if let Some(text) = last {
            tx.copy(text);
            self.mention("Copied", tx);
        }
    }

    /// Hears every side chat, also those of sessions that are not in front.
    pub(super) fn poll_chats(&mut self) -> bool {
        let mut changed = false;
        for own in self.beside.chats() {
            changed |= own.hear();
        }
        for aside in &mut self.asides {
            aside.chats().for_each(|own| {
                own.hear();
            });
        }
        changed
    }
}
