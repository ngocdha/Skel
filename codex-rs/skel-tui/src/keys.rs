//! The keys outside the text being typed: sending, now or for after the turn; stopping and
//! leaving; what is folded; and what `/` and `@` offer.

use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Request;
use crate::app::Action;
use crate::app::App;
use crate::cells::tokens;
use crate::composer::plainly;
use crate::help;
use crate::live;
use crate::printable::printable;
use crate::screen::Block;
use crate::tool::home;

const NOTICE: Duration = Duration::from_secs(4);

/// The commands `/` offers, each with what it does.
pub(crate) const COMMANDS: [(&str, &str); 6] = [
    ("help", "the keys and the commands"),
    ("status", "the session, its limits and how to resume it"),
    ("copy", "put the last answer in the clipboard"),
    ("compact", "replace older context with a summary now"),
    ("detach", "leave; the session goes on without a terminal"),
    ("quit", "leave; the session can be resumed"),
];

/// One thing the composer offers to put in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    Command(&'static str, &'static str),
    File(String),
}

impl App {
    pub(crate) fn key(&mut self, key: KeyEvent, now: Instant) -> Option<Action> {
        let action = self.pressed(key, now);
        self.seen(now);
        action
    }

    fn pressed(&mut self, key: KeyEvent, now: Instant) -> Option<Action> {
        // Also while something waits for an answer, which is one reason to leave.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            return self.detach(now);
        }
        if let Some(approval) = self.approvals.front_mut() {
            if let Some(picked) = approval.key(key, now) {
                self.picked(picked);
            }
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return self.ctrl_c(now);
        }
        self.quitting = None;
        // Held down to delete, Ctrl+D goes on for a while after the last character.
        let deletes = ctrl && key.code == KeyCode::Char('d');
        let deleted = std::mem::replace(&mut self.deleting, deletes);
        if deletes && self.composer.is_empty() {
            if !deleted {
                return Some(Action::Quit);
            }
            self.notice("ctrl+c twice to leave".into(), now);
            return None;
        }
        let key = plainly(key);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let offers = self.offers();
        match key.code {
            KeyCode::Char('z') if ctrl => return Some(Action::Suspend),
            KeyCode::Char('g') if ctrl => return Some(Action::Editor),
            KeyCode::Char('o') if ctrl => return self.toggle_open(),
            KeyCode::Char('l') if ctrl => return Some(Action::TurnPage),
            KeyCode::Char('r') if ctrl => {
                if !self.composer.search_back() {
                    self.notice("no earlier prompt with these words".into(), now);
                }
            }
            KeyCode::Up if !offers.is_empty() => {
                self.offered = self.offered.saturating_sub(1);
            }
            KeyCode::Down if !offers.is_empty() => {
                self.offered = (self.offered + 1).min(offers.len() - 1);
            }
            KeyCode::Tab if !offers.is_empty() => self.complete(&offers),
            KeyCode::Enter if !offers.is_empty() && key.modifiers.is_empty() => {
                match &offers[self.offered.min(offers.len() - 1)] {
                    Offer::Command(name, _) => {
                        self.composer.clear();
                        return self.command(name, now);
                    }
                    Offer::File(_) => self.complete(&offers),
                }
            }
            KeyCode::Esc if self.keys_shown() => self.composer.clear(),
            KeyCode::Esc if self.composer.text().starts_with('/') && !offers.is_empty() => {
                self.composer.clear();
            }
            // The list closes. Another Esc stops the turn.
            KeyCode::Esc if !offers.is_empty() => self.dismissed = true,
            KeyCode::Esc => self.interrupt(),
            // Kept for after the turn, instead of told to it now.
            KeyCode::Tab if self.turn.is_some() && !self.composer.is_empty() => {
                if let Some(text) = self.composer.send() {
                    let text = self.composer.take_pasted(&text);
                    if !text.trim().is_empty() {
                        self.later.push_back(text);
                    }
                }
            }
            KeyCode::Tab | KeyCode::BackTab => {}
            // What was kept for after the turn, the last first, before the earlier prompts.
            KeyCode::Up
                if self.composer.is_empty() && !self.composer.walks() && !self.later.is_empty() =>
            {
                if let Some(text) = self.later.pop_back() {
                    self.composer.restore(&text);
                }
            }
            _ => {
                self.dismissed = false;
                self.composer.drawn_at(live::typing_width(self.width));
                let sent = self.composer.key(key);
                self.offered = 0;
                if let Some(text) = sent {
                    let text = self.composer.take_pasted(&text);
                    return self.submit(text, now);
                }
            }
        }
        None
    }

    /// Ctrl+C, one step back at a time: the turn stops, else a draft goes, else a second one
    /// leaves.
    fn ctrl_c(&mut self, now: Instant) -> Option<Action> {
        let again = self.quitting.replace(now).is_some();
        match &self.turn {
            // Asked to stop already, and it has not: leave.
            Some(turn) if turn.stopping && again => return Some(Action::Quit),
            Some(_) => self.interrupt(),
            None if !self.composer.is_empty() => {
                self.composer.discard();
                self.quitting = None;
                self.notice("↑ brings it back".into(), now);
            }
            None if again => return Some(Action::Quit),
            None => {}
        }
        None
    }

    fn submit(&mut self, text: String, now: Instant) -> Option<Action> {
        if text.trim().is_empty() {
            return None;
        }
        if text.trim() == "?" {
            return self.command("help", now);
        }
        if let Some(name) = text.trim().strip_prefix('/') {
            if name == "exit" || COMMANDS.iter().any(|(known, _)| *known == name) {
                return self.command(name, now);
            }
            // A path is a prompt; one short word that starts with `/` is a command mistyped.
            if name.chars().all(|c| c.is_ascii_alphabetic()) {
                self.composer.set(&text);
                self.notice(format!("no command /{name}"), now);
                return None;
            }
        }
        self.say(text, now);
        None
    }

    fn command(&mut self, name: &str, now: Instant) -> Option<Action> {
        self.offered = 0;
        match name {
            "help" => {
                let detachable = self.session.detachable;
                self.push(Block::new(move |width| help::whole(detachable, width)));
            }
            "status" => {
                let rows = self.status();
                self.push(Block::new(move |width| help::pairs(&rows, 7, width)));
            }
            "copy" => match self.last_answer() {
                Some(answer) => return Some(Action::Copy(answer.to_string())),
                None => self.notice("no answer to copy yet".into(), now),
            },
            "detach" => return self.detach(now),
            "compact" if self.turn.is_some() => {
                self.notice("the turn is running: stop it first".into(), now);
            }
            "compact" if self.usage.context == 0 => {
                self.notice("nothing to compact yet".into(), now);
            }
            "compact" => self.outbox.push(Request::Compact),
            _ => return Some(Action::Quit),
        }
        None
    }

    fn detach(&mut self, now: Instant) -> Option<Action> {
        if self.session.detachable {
            return Some(Action::Detach);
        }
        self.notice(
            "only a session started with --detachable goes on".into(),
            now,
        );
        None
    }

    fn status(&self) -> Vec<(String, String)> {
        let session = &self.session;
        let usage = &self.usage;
        let model = match &session.effort {
            Some(effort) => format!("{} · {effort}", session.model),
            None => session.model.clone(),
        };
        let context = match session.limit {
            Some(limit) => format!("{} of {}", tokens(usage.context), tokens(limit)),
            None => tokens(usage.context),
        };
        let used = format!(
            "{} in ({} cached) · {} out",
            tokens(usage.input),
            tokens(usage.cached),
            tokens(usage.output)
        );
        let folder = home(&session.cwd);
        let resume = session.resume();
        let rows = [
            ("version", session.version.as_str()),
            ("model", &model),
            ("route", &session.route),
            ("folder", &folder),
            ("writes", &session.sandbox),
            ("asks", &session.approvals),
            ("context", &context),
            ("tokens", &used),
            ("resume", &resume),
        ];
        let rows = rows.into_iter();
        rows.map(|(name, value)| (name.to_string(), printable(value)))
            .collect()
    }

    pub(crate) fn notice(&mut self, text: String, now: Instant) {
        self.notice = Some((text, now + NOTICE));
    }

    pub(crate) fn paste(&mut self, text: &str, now: Instant) {
        match self.approvals.front_mut() {
            Some(approval) => approval.paste(text),
            None => self.composer.paste_text(text),
        }
        self.seen(now);
    }

    /// The commands the composer's `/` could start, or the files its `@` word could name.
    pub(crate) fn offers(&self) -> Vec<Offer> {
        if self.dismissed {
            return vec![];
        }
        if let Some((_, query)) = self.composer.mention() {
            let found = self.files.matching(&query);
            return found.into_iter().map(Offer::File).collect();
        }
        let text = self.composer.text();
        let Some(typed) = text.strip_prefix('/') else {
            return vec![];
        };
        help::commands(self.session.detachable)
            .filter(|(name, _)| name.starts_with(typed))
            .map(|(name, does)| Offer::Command(name, does))
            .collect()
    }

    /// Whether the keys show under the composer: while `?` is all there is in it. It is typed as
    /// any other character, so a prompt can begin with it.
    pub(crate) fn keys_shown(&self) -> bool {
        self.composer.is("?")
    }

    /// Why an `@` offers nothing.
    pub(crate) fn no_files(&self) -> Option<&'static str> {
        let (_, query) = self.composer.mention().filter(|_| !self.dismissed)?;
        if !self.files.matching(&query).is_empty() {
            return None;
        }
        Some(match self.files.known() {
            true => "no file matches",
            false => "reading the files…",
        })
    }

    fn complete(&mut self, offers: &[Offer]) {
        match offers.get(self.offered.min(offers.len().saturating_sub(1))) {
            Some(Offer::Command(name, _)) => self.composer.set(&format!("/{name}")),
            Some(Offer::File(path)) => {
                if let Some((start, _)) = self.composer.mention() {
                    self.composer.replace(start, &format!("{path} "));
                }
            }
            None => {}
        }
        self.offered = 0;
    }
}
