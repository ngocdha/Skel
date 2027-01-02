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
use crate::cells;
use crate::composer::plainly;
use crate::help;
use crate::live;
use crate::panel::List;
use crate::saved;
use crate::screen::Block;
use crate::status;
use skel_events::Kept;
use skel_events::files;

/// How long a notice stays at the least; then it goes with the next key.
const NOTICE: Duration = Duration::from_secs(4);
/// How long it stays at the most.
pub(crate) const STAYS: Duration = Duration::from_secs(60);

/// The commands `/` offers, each with what it does, those used most first.
pub(crate) const COMMANDS: [(&str, &str); 13] = [
    ("help", "show all keys and commands"),
    ("status", "show permissions, usage and how to resume"),
    ("effort", "set how hard the model thinks"),
    (
        "read-only",
        "no edits, network or approvals until you turn it off (shift+tab)",
    ),
    (
        "ps",
        "list background commands, see their output or stop one",
    ),
    ("open", "print folded output, thoughts and changes in full"),
    (
        "copy",
        "copy the last answer; /copy FILE writes it to a file",
    ),
    (
        "diff",
        "show how this folder differs from where the session started",
    ),
    ("compact", "replace the older conversation with a summary"),
    ("sessions", "go on with another session of this folder"),
    ("new", "leave this session and start an empty one here"),
    ("detach", "leave the session running in the background"),
    ("quit", "leave; you can resume the session"),
];

/// How the terminal's side begins what it says of a file that it did not write.
pub(crate) const UNWRITTEN: &str = "not written: ";

/// What other tools call Skel's commands. Whoever types one of these alone finds the command. With
/// more after it, as in `/review the parser`, it is how a message begins.
const CALLED: [(&str, &[&str]); 10] = [
    ("new", &["clear", "reset"]),
    ("quit", &["exit"]),
    ("ps", &["tasks", "bashes", "jobs", "stop"]),
    ("status", &["usage", "context", "tokens"]),
    ("effort", &["think", "thinking", "reasoning", "variants"]),
    ("open", &["verbose", "transcript", "expand"]),
    ("read-only", &["plan", "readonly"]),
    ("help", &["keys", "commands"]),
    ("sessions", &["resume", "continue"]),
    ("diff", &["changes", "review"]),
];

/// What people look for because other tools have it, and what to say of it.
const ELSEWHERE: [(&[&str], &str); 4] = [
    (
        &["model", "profile", "config"],
        "cannot change during a session · see /status",
    ),
    (
        &["sandbox", "permissions", "approvals", "network"],
        "use /read-only to block edits · the profile sets the rest · see /status",
    ),
    (&["cost"], "Skel shows tokens, not cost · see /status"),
    (
        &["undo", "rewind"],
        "not in Skel · ctrl+z suspends it so you can use git, fg resumes it",
    ),
];

/// Whether `name` alone is a command, under its own name or one that other tools give it.
pub(crate) fn runs(name: &str) -> bool {
    known(own_name(name))
}

/// Whether `name` is what Skel itself calls a command.
fn known(name: &str) -> bool {
    COMMANDS.iter().any(|(own, _)| *own == name)
}

/// Whether what follows `name` is for Skel too, if only to say that it is too much.
fn takes_more(name: &str) -> bool {
    matches!(name, "exit" | "clear" | "resume") || known(name)
}

/// The name that Skel has for the command `name`, where other tools call it so.
fn own_name(name: &str) -> &str {
    let own = CALLED.iter().find(|(_, others)| others.contains(&name));
    own.map_or(name, |(own, _)| own)
}

/// How well `typed` names the command `name`, the best first: by how it begins, by how another
/// tool's name for it begins, or by some of its letters in order.
fn fits(name: &str, typed: &str) -> Option<u8> {
    if name.starts_with(typed) {
        return Some(0);
    }
    let others = CALLED.iter().find(|(own, _)| *own == name);
    let others = others.map_or(&[][..], |(_, others)| others);
    if typed.len() > 1 && others.iter().any(|own| own.starts_with(typed)) {
        return Some(1);
    }
    (typed.len() > 1 && files::score(name, name, typed).is_some()).then_some(2)
}

/// What to say of `name`, which is no command.
fn elsewhere(name: &str) -> Option<&'static str> {
    let known = ELSEWHERE.iter().find(|(names, _)| names.contains(&name));
    known.map(|(_, why)| *why)
}

/// What kind of word a notice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    Said,
    Done,
    /// What was asked for was not done.
    Refused,
}

/// One thing the composer offers to put in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    Command(&'static str, &'static str),
    File(String),
    Session(Kept),
}

impl App {
    pub(crate) fn key(&mut self, key: KeyEvent, now: Instant) -> Option<Action> {
        // It was there long enough to be read, and somebody is here who could.
        self.notice
            .take_if(|(.., since)| now.saturating_duration_since(*since) >= NOTICE);
        let action = self.pressed(key, now);
        self.asks_changed(now);
        self.seen(now);
        action
    }

    fn pressed(&mut self, key: KeyEvent, now: Instant) -> Option<Action> {
        // Also while something waits for an answer, which is one reason to leave.
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            return self.detach(now);
        }
        if let Some(approval) = self.approvals.front_mut() {
            // Before an answer the person may want to look at something, or to see the card again.
            match key.code {
                KeyCode::Char('z') if key.modifiers == KeyModifiers::CONTROL => {
                    return self.suspend(now);
                }
                KeyCode::Char('l') if key.modifiers == KeyModifiers::CONTROL => {
                    return Some(Action::TurnPage);
                }
                KeyCode::Char('o') if key.modifiers == KeyModifiers::CONTROL => {
                    return self.toggle_open(now);
                }
                _ => {}
            }
            // What is written goes on in the draft, which the card stands over.
            let draft = !self.composer.is_empty();
            if approval.writes(key, draft, now) {
                approval.passed_over(now);
                self.composer.key(key);
                return None;
            }
            if let Some(picked) = approval.key(key, now) {
                self.picked(picked);
            }
            return None;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(panel) = self.panel
            && self.panel_key(panel, plainly(key), now)
        {
            return None;
        }
        if ctrl && key.code == KeyCode::Char('c') {
            return self.ctrl_c(now);
        }
        // Held down to delete, Ctrl+D goes on for a while after the last character.
        let deletes = ctrl && key.code == KeyCode::Char('d');
        let deleted = std::mem::replace(&mut self.deleting, deletes);
        if deletes && self.composer.is_empty() {
            if deleted {
                self.refuse("ctrl+c twice to leave".into(), now);
                return None;
            }
            // As in a shell, but not over something that would stop with it.
            let idle = self.turn.is_none() && self.behind() == 0;
            let again = self.quitting.replace((now, "ctrl+d")).is_some();
            self.deleting = false;
            return (idle || again).then_some(Action::Quit);
        }
        let leaving = self.quitting.take();
        let key = plainly(key);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let offers = self.offers();
        match key.code {
            KeyCode::Char('z') if ctrl => return self.suspend(now),
            KeyCode::Char('g') if ctrl => return Some(Action::Editor),
            KeyCode::Char('o') if ctrl => return self.toggle_open(now),
            KeyCode::Char('l') if ctrl => return Some(Action::TurnPage),
            KeyCode::Char('r') if ctrl => {
                if !self.composer.search_back() {
                    self.refuse("no earlier message contains this".into(), now);
                }
            }
            KeyCode::Up if !offers.is_empty() => {
                self.offered = self.offered.saturating_sub(1);
            }
            KeyCode::Down if !offers.is_empty() => {
                self.offered = (self.offered + 1).min(offers.len() - 1);
            }
            // The list is yet to come, or nothing in it matches. An earlier message is not meant.
            KeyCode::Up | KeyCode::Down | KeyCode::Enter
                if offers.is_empty()
                    && self.seeking().is_some()
                    && !self.composer.walks()
                    && key.modifiers.is_empty() => {}
            // It is no message to bring back.
            KeyCode::Esc if self.seeking().is_some() => {
                self.composer.clear();
                self.notice = None;
            }
            KeyCode::Tab if !offers.is_empty() => self.complete(&offers),
            KeyCode::Enter if !offers.is_empty() && key.modifiers.is_empty() => {
                match &offers[self.offered.min(offers.len() - 1)] {
                    Offer::Command(name, _) => {
                        let typed = self.composer.text();
                        let typed = typed.trim_start_matches('/');
                        // Found by some letters alone, it may not be what was meant: it is shown first.
                        if fits(name, typed) == Some(2) {
                            self.complete(&offers);
                            return None;
                        }
                        let typed = typed.to_string();
                        self.composer.clear();
                        return self.called(name, &typed, now);
                    }
                    Offer::File(_) => self.complete(&offers),
                    Offer::Session(own) => {
                        let sure = leaving.is_some_and(|(_, key)| key == "enter");
                        self.switch(own.clone(), sure, now);
                    }
                }
            }
            // The `?` stays, and Enter then sends it as a message.
            KeyCode::Esc if self.keys_shown() => self.dismissed = true,
            // Not where a message that begins with a path has a list of files open.
            KeyCode::Esc
                if matches!(offers.first(), Some(Offer::Command(..) | Offer::Session(_))) =>
            {
                self.composer.clear();
            }
            // The list closes. Another Esc stops the turn.
            KeyCode::Esc if !offers.is_empty() => self.dismissed = true,
            // Then what is typed for Skel itself, then a search, then the turn.
            KeyCode::Esc if self.typed_command().is_some() => {
                self.composer.discard();
                self.notice = None;
            }
            KeyCode::Esc if self.composer.leave_search() => {}
            KeyCode::Esc => self.interrupt(),
            // Kept for after the turn, instead of told to it now.
            KeyCode::Tab
                if self.turn.is_some() && (self.typed_command().is_some() || self.keys_shown()) =>
            {
                self.refuse("commands cannot be queued · enter runs it now".into(), now);
            }
            KeyCode::Tab if self.turn.is_some() && !self.composer.is_empty() => {
                if let Some(text) = self.composer.send() {
                    let text = self.composer.take_pasted(&text);
                    if !text.trim().is_empty() {
                        self.later.push_back(text);
                    }
                }
            }
            KeyCode::BackTab => self.read_only(now),
            KeyCode::Tab => {}
            // What was kept for after the turn, or waits for the answer and so was not told yet: the
            // last first, before the earlier prompts.
            KeyCode::Up
                if self.composer.is_empty()
                    && !self.composer.walks()
                    && !(self.later.is_empty() && self.answered.is_empty()) =>
            {
                if let Some(text) = self.later.pop_back().or_else(|| self.answered.pop_back()) {
                    self.composer.restore(&text);
                }
            }
            _ => {
                // A `?` whose keys were closed is a message.
                let lone = self.dismissed && self.composer.is("?");
                self.dismissed = false;
                self.composer.drawn_at(live::typing_width(self.width));
                let was = self.composer.text();
                let sent = self.composer.key(key);
                // What was said of a command goes with it.
                if was.starts_with('/') && self.composer.text() != was {
                    self.notice = None;
                }
                self.offered = 0;
                if let Some(text) = sent {
                    let text = self.composer.take_pasted(&text);
                    if lone && text.trim() == "?" {
                        self.say(text, now);
                        return None;
                    }
                    return self.submit(text, now);
                }
            }
        }
        None
    }

    /// Ctrl+C, one step back at a time: the turn stops, else a draft goes, else a second one
    /// leaves.
    fn ctrl_c(&mut self, now: Instant) -> Option<Action> {
        let again = self.quitting.replace((now, "ctrl+c")).is_some();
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

    /// The name of a command being typed: one word after a `/`, which no path is. Whether there is
    /// such a command is another matter, but for one with more after it.
    pub(crate) fn typed_command(&self) -> Option<String> {
        let text = self.composer.text();
        let line = text.trim().strip_prefix('/')?;
        let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let word = name.chars().all(|c| c.is_ascii_alphabetic());
        (word && (rest.is_empty() || takes_more(name))).then(|| name.to_string())
    }

    fn submit(&mut self, text: String, now: Instant) -> Option<Action> {
        let said = text.trim();
        if said.is_empty() {
            return None;
        }
        if said == "?" {
            return self.command("help", now);
        }
        if let Some(line) = said.strip_prefix('/') {
            let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let name = match rest.trim().is_empty() || takes_more(name) {
                true => own_name(name),
                false => name,
            };
            match (known(name), rest.trim()) {
                (true, "") => {
                    let typed = line.trim().to_string();
                    return self.called(name, &typed, now);
                }
                (true, effort) if name == "effort" => {
                    match self
                        .session
                        .efforts
                        .iter()
                        .any(|(known, _)| known == effort)
                    {
                        true => self.choose_effort(effort.to_string()),
                        false => self.open_panel(List::Efforts, now),
                    }
                    return None;
                }
                (true, file) if name == "copy" => return self.write(file, &text, now),
                (true, _) if name == "sessions" && !self.session.renews => {
                    self.composer.set(&text);
                    return self.command(name, now);
                }
                // Meant for Skel, so the model must not get it as a message.
                (true, _) => {
                    self.composer.set(&text);
                    self.refuse(format!("/{name} takes no arguments"), now);
                    return None;
                }
                // A path is a message; one short word that starts with `/` is a command mistyped.
                (false, "") if name.chars().all(|c| c.is_ascii_alphabetic()) => {
                    self.composer.set(&text);
                    self.refuse(
                        match self.elsewhere(name) {
                            Some(why) => why,
                            // With the word still there, a `/` more would make it a path.
                            None => format!("no command /{name} · press esc, then / to list them"),
                        },
                        now,
                    );
                    return None;
                }
                (false, _) => {}
            }
        }
        self.say(text, now);
        None
    }

    /// `/copy FILE`: the last answer is for the file that the person `named`. What they `typed`
    /// stays where nothing comes of it.
    fn write(&mut self, named: &str, typed: &str, now: Instant) -> Option<Action> {
        // As a shell is told a name with a space in it, which here needs none.
        let quoted = ['"', '\''].into_iter().find_map(|quote| {
            let inner = named.strip_prefix(quote)?.strip_suffix(quote)?;
            (!inner.contains(quote)).then_some(inner)
        });
        let to = quoted.unwrap_or(named);
        let why = match self.last_answer() {
            _ if to.is_empty() => "/copy FILE needs a file name",
            // Nobody could tell it from another name.
            _ if to.chars().any(crate::printable::unprintable) => {
                "that name contains an invisible character"
            }
            None => "no answer to write yet",
            Some(answer) => {
                let text = answer.to_string();
                self.to_file.push_back(typed.to_string());
                return Some(Action::Write {
                    text,
                    to: to.to_string(),
                });
            }
        };
        self.composer.set(typed);
        self.refuse(why.into(), now);
        None
    }

    /// Runs the command `name`, which was `typed` so. Another tool's name for read-only asks for it,
    /// and never for its end.
    fn called(&mut self, name: &str, typed: &str, now: Instant) -> Option<Action> {
        if name == "read-only" && !name.starts_with(typed) && self.session.read_only {
            self.notice("read-only is on · shift+tab turns it off".into(), now);
            return None;
        }
        self.command(name, now)
    }

    fn command(&mut self, name: &str, now: Instant) -> Option<Action> {
        self.offered = 0;
        match name {
            "help" => self.push(self.help()),
            "status" => {
                let parts = self.status(now);
                self.push(Block::new(move |width| {
                    let mut rows = vec![cells::command("status")];
                    rows.extend(status::drawn(&parts, width));
                    rows
                }));
            }
            "copy" => match self.last_answer() {
                Some(answer) => return Some(Action::Copy(answer.to_string())),
                None => self.refuse("no answer to copy yet".into(), now),
            },
            "detach" => return self.detach(now),
            "diff" if !self.session.compares => {
                self.refuse("the session's files are on another machine".into(), now);
            }
            "diff" => {
                self.notice("comparing files…".into(), now);
                self.outbox.push(Request::Compare);
            }
            "sessions" if !self.session.renews => {
                let via = self.session.via.as_deref();
                let via = via.map(|host| format!(" --ssh {}", crate::quoted(host)));
                let via = via.unwrap_or_default();
                self.refuse(format!("leave first, then run skel{via} sessions"), now);
            }
            // What is written after it looks among them.
            "sessions" => self.composer.set("/sessions "),
            "compact" if self.turn.is_some() => {
                self.refuse("Skel is working · press esc to stop it first".into(), now);
            }
            "compact" if self.usage.context == 0 => {
                self.refuse("nothing to compact yet".into(), now);
            }
            "compact" if self.compact_asked => {
                self.refuse("Skel is already about to compact".into(), now);
            }
            "compact" => {
                self.compact_asked = true;
                self.outbox.push(Request::Compact);
            }
            "new" if !self.session.renews => {
                self.refuse("for a new session, leave and start skel again".into(), now);
            }
            "new" if self.turn.is_some() => {
                self.refuse("Skel is working · press esc to stop it first".into(), now);
            }
            "new" if !self.saved() => self.refuse("this session is still empty".into(), now),
            "new" => {
                self.anew = true;
                return Some(Action::Quit);
            }
            "ps" => self.open_panel(List::Commands, now),
            "effort" => self.open_panel(List::Efforts, now),
            "read-only" => self.read_only(now),
            "open" => self.open_panel(List::Folds, now),
            _ => return Some(Action::Quit),
        }
        None
    }

    /// What is looked for among the other sessions, while `/sessions ` is being written.
    pub(crate) fn seeking(&self) -> Option<String> {
        let text = self.composer.text();
        let (name, words) = text.strip_prefix('/')?.split_once(' ')?;
        let own = matches!(name, "sessions" | "resume") && self.session.renews;
        own.then(|| words.trim().to_string())
    }

    /// This session gives way to `own`. What would stop with it is said first, unless the person is
    /// `sure`.
    fn switch(&mut self, own: Kept, sure: bool, now: Instant) {
        if let Some(why) = own.blocked {
            self.refuse(why, now);
        } else if self.turn.is_some() {
            self.refuse("Skel is working · stop it or wait".into(), now);
        } else if self.behind() > 0 && !sure {
            self.quitting = Some((now, "enter"));
        } else {
            self.notice("opening…".into(), now);
            self.switches = true;
            self.outbox.push(Request::Instead(Some(own.id)));
        }
    }

    /// Turns read-only on or off for the turns after this. A turn keeps the permissions it began
    /// with, so one that runs is stopped first.
    fn read_only(&mut self, now: Instant) {
        if self.turn.is_some() {
            self.refuse(
                "read-only changes only between turns · esc stops this turn".into(),
                now,
            );
            return;
        }
        let on = !self.session.read_only;
        self.asked_read_only = on;
        self.outbox.push(Request::ReadOnly(on));
    }

    fn suspend(&mut self, now: Instant) -> Option<Action> {
        if self.session.via.is_none() {
            return Some(Action::Suspend);
        }
        // Over there no shell waits that could continue it, so the system would not stop it. What is
        // said on a card must not name Enter, which would answer it.
        if !self.approvals.is_empty() {
            self.refuse(
                "no ctrl+z over ssh · ctrl+q detaches, and this stays open".into(),
                now,
            );
            return None;
        }
        self.refuse(
            "to suspend ssh, clear the message, then press enter ~ ctrl+z".into(),
            now,
        );
        None
    }

    fn detach(&mut self, now: Instant) -> Option<Action> {
        if self.session.detachable {
            return Some(Action::Detach);
        }
        self.refuse(
            "only a session started with --detachable can detach".into(),
            now,
        );
        None
    }

    fn tell(&mut self, tone: Tone, text: String, now: Instant) {
        self.notice = Some((tone, text, now));
    }

    /// A word for the person, for a while.
    pub(crate) fn notice(&mut self, text: String, now: Instant) {
        self.tell(Tone::Said, text, now);
    }

    /// The same, that what they asked for was done.
    pub(crate) fn done(&mut self, text: String, now: Instant) {
        self.tell(Tone::Done, text, now);
    }

    /// The same, that it was not, and why.
    pub(crate) fn refuse(&mut self, text: String, now: Instant) {
        self.tell(Tone::Refused, text, now);
    }

    /// What the terminal's side says came of a copy or of a file. A file that was not written
    /// leaves its command to be changed, unless something else is typed by now.
    pub(crate) fn copied(&mut self, told: String, now: Instant) {
        if told.starts_with("wrote ") || told.starts_with(UNWRITTEN) {
            let typed = self
                .to_file
                .pop_front()
                .filter(|_| self.composer.is_empty());
            if let Some(typed) = typed.filter(|_| told.starts_with(UNWRITTEN)) {
                self.composer.set(&typed);
            }
        }
        match told.split(' ').next() {
            Some("copied" | "wrote") => self.done(told, now),
            Some("sent") => self.notice(told, now),
            _ => self.refuse(told, now),
        }
    }

    pub(crate) fn paste(&mut self, text: &str, now: Instant) {
        let card = self.approvals.front_mut();
        if !card.is_some_and(|approval| approval.paste(text)) {
            if let Some(approval) = self.approvals.front_mut() {
                approval.passed_over(now);
            }
            self.panel = None;
            self.composer.paste_text(text);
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
        if let Some(words) = self.seeking() {
            let all = self.kept.iter().flatten();
            let found =
                all.filter(|own| words.is_empty() || saved::position(&own.asked, &words).is_some());
            return found.cloned().map(Offer::Session).collect();
        }
        let text = self.composer.text();
        let Some(typed) = text.strip_prefix('/') else {
            return vec![];
        };
        // What fits less well gives way to what fits better.
        let found = help::commands(&self.session);
        let found = found.filter_map(|own| Some((fits(own.0, typed)?, own)));
        let mut found: Vec<_> = found.collect();
        let best = found.iter().map(|(fit, _)| *fit).min();
        found.retain(|(fit, _)| Some(*fit) == best);
        found
            .into_iter()
            .map(|(_, (name, does))| Offer::Command(name, does))
            .collect()
    }

    /// Whether the keys show under the composer: while `?` is all there is in it. It is typed as
    /// any other character, so a prompt can begin with it.
    pub(crate) fn keys_shown(&self) -> bool {
        self.composer.is("?") && !self.dismissed
    }

    /// Why `/` or `@` offers nothing for what is typed after it.
    pub(crate) fn no_offers(&self) -> Option<String> {
        if self.dismissed {
            return None;
        }
        if let Some((_, query)) = self.composer.mention() {
            if !self.files.matching(&query).is_empty() {
                return None;
            }
            return Some(match self.files.known() {
                true => "no matching files".into(),
                false => "reading files…".into(),
            });
        }
        if self.seeking().is_some() {
            return match &self.kept {
                None => Some("reading sessions…".into()),
                Some(all) if all.is_empty() => Some("no other session in this folder".into()),
                Some(_) if self.offers().is_empty() => {
                    Some("no session matches · skel sessions --find searches what was said".into())
                }
                Some(_) => None,
            };
        }
        let name = self.typed_command().filter(|_| self.offers().is_empty())?;
        match own_name(&name) {
            // Enter says what is to be said of one that is not offered here.
            "new" => Some("for a new session, leave and start skel again".into()),
            own if known(own) => None,
            own => Some(match self.elsewhere(own) {
                Some(why) => why,
                None => format!("no command is called /{own}"),
            }),
        }
    }

    /// What to say of `name`, which is no command, in this session.
    fn elsewhere(&self, name: &str) -> Option<String> {
        match (&self.session.via, name) {
            // The Skel over there has no shell to go back to.
            (Some(host), "undo" | "rewind") => Some(format!(
                "not in Skel · use git in another terminal on {host}"
            )),
            _ => elsewhere(name).map(str::to_string),
        }
    }

    fn complete(&mut self, offers: &[Offer]) {
        match offers.get(self.offered.min(offers.len().saturating_sub(1))) {
            Some(Offer::Command(name, _)) => self.composer.set(&format!("/{name}")),
            Some(Offer::File(path)) => {
                if let Some((start, _)) = self.composer.mention() {
                    self.composer.replace(start, &format!("{path} "));
                }
            }
            // There is nothing to complete in what only looks for one.
            Some(Offer::Session(_)) | None => return,
        }
        self.offered = 0;
    }
}
