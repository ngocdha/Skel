//! A question of the engine's as the window puts it: what it says, and when an answer counts.
//!
//! The rules are those of the terminal interface. A key or a click that was meant for something
//! else must not answer, so a card takes none until it has been on the screen, and quiet, for half
//! a second. A card that takes a guard away marks "No". A card that hides a part of the request
//! takes no yes until the person has seen all of it.

use std::path::Path;

use skel_events::Ask;
use skel_events::Change;
use skel_events::Edit;
use skel_events::Request;
use skel_events::Session;
use skel_events::Subject;
use skel_events::one_row;
use skel_events::printable;

use crate::feed;

/// How long a card must be left alone before it takes an answer, in seconds.
pub const QUIET: f64 = 0.5;

/// The answers, in the order of their digits. A digit means the same on every card, so the yes
/// that lasts, which not every card has, comes last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    Instead,
    Lasting,
}
pub const CHOICES: [Choice; 4] = [Choice::Yes, Choice::No, Choice::Instead, Choice::Lasting];

/// The facts that say which guard a yes takes away.
const GUARDS: [&str; 5] = ["runs", "writes", "also allows", "allows", "outcome"];

/// Whether a fact with this name has to stand out.
pub fn guards(name: &str) -> bool {
    GUARDS.contains(&name)
}

/// A line of a request, as it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Command(String),
    /// A file that is to be changed, and how.
    File(String),
    /// Where in the file the lines after this are.
    Place(String),
    Same(String),
    Added(String),
    Removed(String),
    /// Something else the request says, under its name. It is `loud` where a yes takes a guard away.
    Fact {
        name: String,
        value: String,
        loud: bool,
    },
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Command(own) | Self::File(own) | Self::Place(own) => f.write_str(own),
            Self::Same(own) => write!(f, " {own}"),
            Self::Added(own) => write!(f, "+{own}"),
            Self::Removed(own) => write!(f, "-{own}"),
            Self::Fact { name, value, .. } => write!(f, "{name}: {value}"),
        }
    }
}

/// The spaces in a row that are still drawn as they are. More could push what comes after them out
/// of sight, or be lost where a line wraps.
const SPACES: usize = 8;

/// `line` with every long gap in it told by its length. The start of a line is left as it is.
fn gaps(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find([' ', '\t']) {
        let after = rest[at..].trim_start_matches([' ', '\t']);
        let gap = &rest[at..rest.len() - after.len()];
        out.push_str(&rest[..at]);
        match gap.len() > SPACES && !out.is_empty() {
            true => out.push_str(&format!(" ‹{} spaces› ", gap.len())),
            false => out.push_str(gap),
        }
        rest = after;
    }
    out + rest
}

/// All that `ask` says, in lines. Nothing is left out: what a person allows has to be there. What an
/// extension may do comes before its files, which can be long.
pub fn lines(ask: &Ask, cwd: &Path) -> Vec<Line> {
    let mut out = vec![];
    match &ask.subject {
        Subject::Command(own) | Subject::Call(own) => {
            out.extend(own.split('\n').map(|line| Line::Command(printable(line))));
        }
        Subject::Changes(changes) | Subject::Extension { changes, .. } => {
            for change in changes {
                changed(change, cwd, &mut out);
            }
        }
        Subject::Facts => {}
    }
    // The session's own folder is under the message box: here only another one is worth a line.
    let own = cwd.to_string_lossy();
    let facts = ask.facts.iter();
    let facts = facts.filter(|(name, value)| name != "in" || *value != own);
    let facts = facts.map(|(name, value)| Line::Fact {
        name: one_row(name),
        value: printable(value),
        loud: guards(name) || ask.subject == Subject::Facts && name != "reason",
    });
    match ask.of_extension() {
        true => facts.chain(out).collect(),
        false => out.into_iter().chain(facts).collect(),
    }
}

fn changed(change: &Change, cwd: &Path, out: &mut Vec<Line>) {
    let name = |path: &Path| one_row(&path.strip_prefix(cwd).unwrap_or(path).to_string_lossy());
    let (added, removed) = feed::counts(&change.edit);
    let what = match &change.edit {
        Edit::Added(_) => "new",
        Edit::Removed(_) => "deleted",
        Edit::Changed(_) => "changed",
    };
    let moved = change
        .moved_to
        .as_deref()
        .map(|to| format!(" → {}", name(to)));
    let moved = moved.unwrap_or_default();
    let file = name(&change.path);
    out.push(Line::File(format!(
        "{file}{moved} · {what} · +{added} −{removed}"
    )));
    match &change.edit {
        Edit::Added(text) => out.extend(text.lines().map(|own| Line::Added(gaps(&printable(own))))),
        Edit::Removed(text) => {
            out.extend(text.lines().map(|own| Line::Removed(gaps(&printable(own)))))
        }
        Edit::Changed(diff) => {
            let hunks = diff.find("@@").map_or("", |at| &diff[at..]);
            out.extend(hunks.lines().map(|line| {
                let rest = |own: &str| gaps(&printable(own));
                match (line.strip_prefix('+'), line.strip_prefix('-')) {
                    (Some(own), _) => Line::Added(rest(own)),
                    (_, Some(own)) => Line::Removed(rest(own)),
                    _ if line.starts_with("@@") => Line::Place(rest(line)),
                    _ => Line::Same(rest(line.strip_prefix(' ').unwrap_or(line))),
                }
            }));
        }
    }
}

/// The title of a question about a command, as the engine puts it.
const RUNS: &str = "Run this command?";

/// What the sandbox does with the command that `ask` is about, in one line. `None` where the request says
/// so itself: the engine tells where a command runs that leaves the sandbox, and of any other nothing.
pub fn sandboxed(ask: &Ask, session: &Session) -> Option<&'static str> {
    let has = |name: &str| ask.facts.iter().any(|(own, _)| own == name);
    if !matches!(ask.subject, Subject::Command(_)) || ask.title != RUNS || has("runs") {
        return None;
    }
    Some(match session.sandbox.as_str() {
        "danger-full-access" => "This session has no sandbox: the command can do anything you can",
        "external-sandbox" => {
            "Skel does not sandbox this command. A sandbox around Skel may still limit it"
        }
        _ if has("also allows") => "Runs in the sandbox, with the extra access listed below",
        _ => "Runs in the sandbox",
    })
}

#[derive(Debug)]
pub struct Card {
    pub ask: Ask,
    /// What it says, line by line.
    pub lines: Vec<Line>,
    /// The answer that Enter takes.
    pub at: usize,
    /// The person writes what to do instead.
    pub saying: bool,
    /// From when an answer counts; `None` until the card has been drawn.
    from: Option<f64>,
    /// All of the request has been on the screen.
    seen: bool,
    /// The last answer could not be sent.
    pub unsent: bool,
    /// When it came, in milliseconds.
    pub since: i64,
    /// The person moved the mark. Until then a draft that waits may be what Enter is meant for.
    pub moved: bool,
    /// The commands that a yes stops, each after the name of its call. Empty for what the engine asks.
    running: Vec<(String, String)>,
}

/// How much of a command is enough to know it by, on a card and in a sentence.
const NAMED: usize = 150;
const NAMED_SHORT: usize = 48;

/// `command` in one row of at most `most` characters.
fn named(command: &str, most: usize) -> String {
    let row = one_row(command.trim());
    match row.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &row[..end]),
        None => row,
    }
}

/// Whether the `running` commands, which may do more than read-only allows, are to stop.
fn question(running: &[(String, String)]) -> Ask {
    let named = running.iter().map(|(_, command)| named(command, NAMED));
    let title = match running.len() {
        1 => "Stop this background command?",
        _ => "Stop these background commands?",
    };
    Ask {
        // The engine counts its requests from one.
        id: 0,
        title: title.into(),
        subject: Subject::Command(named.collect::<Vec<_>>().join("\n")),
        facts: vec![("can still".into(), "change files or use the network".into())],
        lasting: None,
    }
}

/// What the person did to a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Enter,
    Escape,
    /// The number of an answer, from one.
    Digit(usize),
    Other,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Took {
    Nothing,
    /// The card has to be drawn again.
    Moved,
    /// The person wants to write what to do instead.
    Asks,
    Answers(Vec<Request>),
}

impl Card {
    pub fn new(ask: Ask, cwd: &Path) -> Self {
        // Enter takes the marked answer, and a habit must not take a guard away.
        let at = usize::from(risky(&ask));
        Self {
            lines: lines(&ask, cwd),
            ask,
            at,
            saying: false,
            from: None,
            seen: false,
            unsent: false,
            since: 0,
            moved: false,
            running: vec![],
        }
    }

    /// The window's own question, once read-only is on: what becomes of these commands, each after the
    /// name of its call. It opens on the no, so that a habit ends no server of the person's.
    pub fn to_stop(running: Vec<(String, String)>, cwd: &Path) -> Self {
        Self {
            running: running.clone(),
            at: 1,
            ..Self::new(question(&running), cwd)
        }
    }

    /// Whether it is the window's own. No turn waits for it, and the engine knows nothing of it.
    pub fn is_own(&self) -> bool {
        !self.running.is_empty()
    }

    /// The calls whose commands a yes stops.
    pub fn stops(&self) -> impl Iterator<Item = &String> {
        self.running.iter().map(|(id, _)| id)
    }

    /// The command of this call has ended. Whether nothing is left to ask about.
    pub fn ended(&mut self, id: &str, cwd: &Path) -> bool {
        let before = self.running.len();
        self.running.retain(|(own, _)| own != id);
        if self.running.len() < before {
            self.ask = question(&self.running);
            self.lines = lines(&self.ask, cwd);
        }
        before > 0 && self.running.is_empty()
    }

    /// What it means that they are left running.
    pub fn left_running(&self) -> String {
        let (goes_on, they, them) = match self.running.as_slice() {
            [(_, one)] => (format!("{} keeps", named(one, NAMED_SHORT)), "It", "it"),
            more => (format!("{} commands keep", more.len()), "They", "them"),
        };
        format!(
            "{goes_on} running. {they} can still change files or use the network, and Skel could act \
             through {them}. You can stop {them} in the list of background commands."
        )
    }

    fn them(&self) -> &'static str {
        match self.running.len() {
            1 => "it",
            _ => "them",
        }
    }

    /// Yes or no, as requests to the engine.
    fn says(&self, allow: bool, lasting: bool) -> Vec<Request> {
        match self.is_own() {
            true if allow => self.stops().cloned().map(Request::Stop).collect(),
            true => vec![],
            false => vec![self.ask.answer(allow, lasting, None)],
        }
    }

    /// The answers that this one has.
    pub fn offered(&self) -> &'static [Choice] {
        match self.ask.lasting {
            // No turn waits for what to do instead.
            _ if self.ask.of_extension() || self.is_own() => &CHOICES[..2],
            Some(_) => &CHOICES,
            None => &CHOICES[..3],
        }
    }

    pub fn words(&self, choice: Choice) -> String {
        match choice {
            Choice::Yes if self.is_own() => format!("Yes, stop {}", self.them()),
            Choice::No if self.is_own() => format!("No, leave {} running", self.them()),
            Choice::Yes => self.ask.yes().into(),
            Choice::No => self.ask.no().into(),
            Choice::Instead => "No, and tell Skel what to do instead".into(),
            Choice::Lasting => {
                let what = self.ask.lasting.as_deref().unwrap_or_default();
                let what = skel_events::one_row(what);
                format!("Yes, for {what} until the session ends")
            }
        }
    }

    /// The card has been on the screen at `now`.
    pub fn drawn(&mut self, now: f64) {
        self.from.get_or_insert(now + QUIET);
    }

    /// From when an answer counts, once that is known.
    pub fn from(&self) -> Option<f64> {
        self.from
    }

    /// The person looked elsewhere, so what was on the screen counts no more.
    pub fn unseen(&mut self) {
        self.from = None;
    }

    /// The end of the request has been on the screen, as far as `whole` says.
    pub fn scrolled(&mut self, whole: bool) -> bool {
        let news = whole && !self.seen;
        self.seen |= whole;
        news
    }

    /// Whether a yes would count, once the card is quiet.
    pub fn is_seen(&self) -> bool {
        self.seen
    }

    pub fn settling(&self, now: f64) -> bool {
        self.from.is_none_or(|from| now < from)
    }

    /// Someone still types or clicks, and so did not read this card yet.
    pub fn disturbed(&mut self, now: f64) {
        self.from = self.from.map(|_| now + QUIET);
    }

    pub fn key(&mut self, key: Key, now: f64) -> Took {
        // They said no already, and only write what to do instead.
        if self.saying && key != Key::Escape {
            return Took::Nothing;
        }
        if self.settling(now) {
            self.disturbed(now);
            return Took::Nothing;
        }
        if self.saying {
            self.saying = false;
            return Took::Moved;
        }
        let last = self.offered().len() - 1;
        self.moved |= matches!(key, Key::Up | Key::Down);
        match key {
            Key::Up => self.at = self.at.saturating_sub(1),
            Key::Down => self.at = (self.at + 1).min(last),
            Key::Enter => return self.choose(self.at, now),
            Key::Escape => return self.choose(1, now),
            Key::Digit(own @ 1..) if own <= last + 1 => match self.ask.takes_enter() {
                true => (self.at, self.moved) = (own - 1, true),
                false => return self.choose(own - 1, now),
            },
            Key::Digit(_) | Key::Other => return Took::Nothing,
        }
        Took::Moved
    }

    /// The person took the answer `at`, by key or click.
    pub fn choose(&mut self, at: usize, now: f64) -> Took {
        if self.settling(now) {
            self.disturbed(now);
            return Took::Nothing;
        }
        if self.saying {
            return Took::Nothing;
        }
        let Some(choice) = self.offered().get(at) else {
            return Took::Nothing;
        };
        self.at = at;
        match choice {
            // What a person allows must have been before their eyes.
            Choice::Yes | Choice::Lasting if !self.seen => Took::Moved,
            Choice::Yes => Took::Answers(self.says(true, false)),
            Choice::Lasting => Took::Answers(self.says(true, true)),
            Choice::No => Took::Answers(self.says(false, false)),
            Choice::Instead => {
                self.saying = true;
                Took::Asks
            }
        }
    }

    /// No, and `why`. A request for permissions takes no reason, so the turn is told it first.
    pub fn refuse(&self, why: &str) -> Vec<Request> {
        let why = why.trim();
        if why.is_empty() {
            return vec![self.ask.answer(false, false, None)];
        }
        if self.ask.subject == Subject::Facts {
            let said = Request::Say(why.into());
            return vec![said, self.ask.answer(false, false, None)];
        }
        vec![self.ask.answer(false, false, Some(why.into()))]
    }
}

/// Whether a yes takes a guard away.
pub fn risky(ask: &Ask) -> bool {
    // A request that is all facts asks for permissions, whatever they are called.
    ask.subject == Subject::Facts || ask.facts.iter().any(|(name, _)| guards(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(facts: &[(&str, &str)], lasting: Option<&str>) -> Card {
        let own = |(name, value): &(&str, &str)| ((*name).into(), (*value).into());
        Card::new(
            Ask {
                id: 7,
                title: "Run this command?".into(),
                subject: Subject::Command("ls".into()),
                facts: facts.iter().map(own).collect(),
                lasting: lasting.map(Into::into),
            },
            Path::new("/w"),
        )
    }

    /// One that was drawn at the time zero, seen whole and left alone since.
    fn ready(facts: &[(&str, &str)], lasting: Option<&str>) -> Card {
        let mut card = card(facts, lasting);
        card.drawn(0.0);
        card.scrolled(true);
        card
    }

    fn says(allow: bool, lasting: bool, why: Option<&str>) -> Request {
        Request::Answer {
            id: 7,
            allow,
            lasting,
            why: why.map(Into::into),
        }
    }

    #[test]
    fn nothing_answers_a_card_that_nobody_can_have_read() {
        let mut card = card(&[], None);
        card.scrolled(true);
        // It is not on the screen, however long that takes.
        assert_eq!(card.key(Key::Digit(1), 100.0), Took::Nothing);
        assert_eq!(card.choose(0, 100.0), Took::Nothing);
        card.drawn(200.0);
        card.drawn(200.2);
        assert_eq!(card.from(), Some(200.0 + QUIET));
        assert_eq!(card.key(Key::Enter, 200.4), Took::Nothing);
        // That key was one of something else that is still being typed.
        assert_eq!(card.key(Key::Enter, 200.8), Took::Nothing);
        assert_eq!(card.choose(0, 201.2), Took::Nothing);
        let yes = Took::Answers(vec![says(true, false, None)]);
        assert_eq!(card.key(Key::Enter, 201.8), yes);
    }

    #[test]
    fn who_writes_what_to_do_instead_has_said_no() {
        let mut card = ready(&[], Some("this same command"));
        assert_eq!(card.key(Key::Digit(3), 1.0), Took::Asks);
        for key in [
            Key::Digit(1),
            Key::Digit(4),
            Key::Enter,
            Key::Up,
            Key::Other,
        ] {
            assert_eq!(card.key(key, 9.0), Took::Nothing, "{key:?}");
        }
        assert_eq!(card.choose(0, 9.0), Took::Nothing);
        // Escape brings the answers back, and answers nothing itself.
        assert_eq!(card.key(Key::Escape, 9.0), Took::Moved);
        assert!(!card.saying);
        assert!(matches!(card.key(Key::Digit(1), 9.0), Took::Answers(_)));
    }

    #[test]
    fn a_digit_means_the_same_on_every_card() {
        for lasting in [None, Some("this same command")] {
            for facts in [&[][..], &[("runs", "outside the sandbox")]] {
                let take = |digit| ready(facts, lasting).key(Key::Digit(digit), 1.0);
                assert_eq!(take(1), Took::Answers(vec![says(true, false, None)]));
                assert_eq!(take(2), Took::Answers(vec![says(false, false, None)]));
                assert_eq!(take(3), Took::Asks);
                let last = match lasting {
                    Some(_) => Took::Answers(vec![says(true, true, None)]),
                    None => Took::Nothing,
                };
                assert_eq!(take(4), last);
                for none in [0, 5, 9] {
                    assert_eq!(take(none), Took::Nothing);
                }
            }
        }
    }

    #[test]
    fn enter_alone_gives_no_guard_up() {
        let no = Took::Answers(vec![says(false, false, None)]);
        for guard in GUARDS {
            assert_eq!(ready(&[(guard, "x")], None).key(Key::Enter, 1.0), no);
        }
        let mut facts = ready(&[], None);
        facts.ask.subject = Subject::Facts;
        assert!(risky(&facts.ask));
        assert_eq!(Card::new(facts.ask, Path::new("/w")).at, 1);
        assert_eq!(ready(&[("reason", "x")], None).at, 0);
    }

    #[test]
    fn a_request_that_was_not_seen_whole_gets_no_yes() {
        let mut card = card(&[], Some("this file"));
        card.drawn(0.0);
        for yes in [Key::Enter, Key::Digit(1), Key::Digit(4)] {
            assert_eq!(card.key(yes, 1.0), Took::Moved, "{yes:?}");
        }
        assert!(card.scrolled(true) && !card.scrolled(false) && card.is_seen());
        assert!(matches!(card.key(Key::Digit(1), 1.0), Took::Answers(_)));
        // To refuse takes no reading.
        let mut unread = super::tests::card(&[], None);
        unread.drawn(0.0);
        let no = Took::Answers(vec![says(false, false, None)]);
        assert_eq!(unread.key(Key::Escape, 1.0), no);
    }

    #[test]
    fn the_mark_stays_among_the_answers() {
        let mut card = ready(&[], None);
        assert_eq!(card.key(Key::Up, 1.0), Took::Moved);
        assert_eq!(card.at, 0);
        for _ in 0..9 {
            card.key(Key::Down, 1.0);
        }
        assert_eq!(card.at, 2);
        assert_eq!(card.key(Key::Other, 1.0), Took::Nothing);
    }

    #[test]
    fn an_extension_is_allowed_until_it_changes_or_not_at_all() {
        let file = Change {
            path: "panel.js".into(),
            moved_to: None,
            edit: Edit::Added("return []".into()),
        };
        let ask = Ask {
            id: 7,
            title: "Load the panel p?".into(),
            subject: Subject::Extension {
                digest: "abc".into(),
                changes: vec![file],
                wide: false,
            },
            facts: vec![("allows".into(), "draw a panel".into())],
            lasting: None,
        };
        let mut card = Card::new(ask, Path::new("/w"));
        assert_eq!(card.offered(), [Choice::Yes, Choice::No]);
        assert_eq!(card.words(Choice::Yes), "Yes, until it changes");
        // What it may do comes before its files, and stands out.
        let first = Line::Fact {
            name: "allows".into(),
            value: "draw a panel".into(),
            loud: true,
        };
        let file = Line::File("panel.js · new · +1 −0".into());
        let script = Line::Added("return []".into());
        assert_eq!(card.lines, [first, file, script]);
        // The mark is on the no, and the yes waits until all of the script was seen.
        assert_eq!(card.at, 1);
        card.drawn(0.0);
        assert_eq!(card.key(Key::Digit(1), 1.0), Took::Moved);
        card.scrolled(true);
        for none in [Key::Digit(3), Key::Digit(4)] {
            assert_eq!(card.key(none, 1.0), Took::Nothing);
        }
        // The answer names what was shown.
        let yes = Request::Extension {
            id: 7,
            digest: "abc".into(),
            allow: true,
        };
        assert_eq!(card.key(Key::Digit(1), 1.0), Took::Answers(vec![yes]));
    }

    #[test]
    fn a_digit_lets_no_extension_out_of_the_sandbox() {
        let ask = |wide| Ask {
            id: 7,
            title: "Load the MCP server p?".into(),
            subject: Subject::Extension {
                digest: "abc".into(),
                changes: vec![],
                wide,
            },
            facts: vec![("allows".into(), "use the network".into())],
            lasting: None,
        };
        let ready = |wide| {
            let mut card = Card::new(ask(wide), Path::new("/w"));
            card.drawn(0.0);
            card.scrolled(true);
            card
        };
        let says = |allow| {
            let digest = "abc".into();
            Took::Answers(vec![Request::Extension {
                id: 7,
                digest,
                allow,
            }])
        };
        assert_eq!(ready(false).key(Key::Digit(1), 1.0), says(true));
        // Whoever allows one thing after the other with it has yet to look at this one.
        let mut card = ready(true);
        assert_eq!(card.key(Key::Digit(1), 1.0), Took::Moved);
        assert_eq!(card.key(Key::Digit(3), 1.0), Took::Nothing);
        assert_eq!((card.at, card.moved), (0, true));
        assert_eq!(card.key(Key::Enter, 1.0), says(true));
        let mut card = ready(true);
        assert_eq!(card.key(Key::Digit(2), 1.0), Took::Moved);
        assert_eq!(card.key(Key::Enter, 1.0), says(false));
        // A click is on the answer itself.
        assert_eq!(ready(true).choose(0, 1.0), says(true));
    }

    #[test]
    fn a_reason_goes_where_it_is_read() {
        let mut card = ready(&[], None);
        assert_eq!(
            card.refuse(" use a file \n"),
            [says(false, false, Some("use a file"))]
        );
        assert_eq!(card.refuse("  "), [says(false, false, None)]);
        card.ask.subject = Subject::Facts;
        let told = [Request::Say("no".into()), says(false, false, None)];
        assert_eq!(card.refuse("no"), told);
    }

    #[test]
    fn a_lasting_yes_says_for_what() {
        let card = ready(&[], Some("this\ncommand"));
        assert_eq!(
            card.words(Choice::Lasting),
            "Yes, for this command until the session ends"
        );
    }

    #[test]
    fn a_request_is_told_whole_and_as_plain_text() {
        let fact = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let of = |subject, facts: Vec<_>| Ask {
            id: 1,
            title: String::new(),
            subject,
            facts,
            lasting: None,
        };
        let facts = vec![
            fact("in", "/w"),
            fact("in", "/other"),
            fact("runs", "outside the sandbox"),
            fact("reason", "a\nb"),
        ];
        let command = Subject::Command("a \u{202e}b\n\nc".into());
        let plain = |name: &str, value: &str, loud| Line::Fact {
            name: name.into(),
            value: value.into(),
            loud,
        };
        assert_eq!(
            lines(&of(command, facts), Path::new("/w")),
            [
                Line::Command("a \\u{202e}b".into()),
                Line::Command(String::new()),
                Line::Command("c".into()),
                plain("in", "/other", false),
                plain("runs", "outside the sandbox", true),
                plain("reason", "a\nb", false),
            ]
        );
        // What is sent to the tool of a server is there in the same way.
        let call = Subject::Call("{\n  \"a\": \"\u{202e}\"\n}".into());
        assert_eq!(
            lines(&of(call, vec![]), Path::new("/w")),
            ["{", "  \"a\": \"\\u{202e}\"", "}"].map(|own| Line::Command(own.into()))
        );
        let change = |path: &str, moved_to: Option<&str>, edit| Change {
            path: path.into(),
            moved_to: moved_to.map(Into::into),
            edit,
        };
        let diff = "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n x\n--a\n++b\n";
        let changes = Subject::Changes(vec![
            change("/w/a", None, Edit::Added("1\n2".into())),
            change("/w/b", Some("/c"), Edit::Changed(diff.into())),
        ]);
        assert_eq!(
            lines(&of(changes, vec![]), Path::new("/w")),
            [
                Line::File("a · new · +2 −0".into()),
                Line::Added("1".into()),
                Line::Added("2".into()),
                Line::File("b → /c · changed · +1 −1".into()),
                Line::Place("@@ -1,2 +1,2 @@".into()),
                Line::Same("x".into()),
                Line::Removed("-a".into()),
                Line::Added("+b".into()),
            ]
        );
        // What is asked to be allowed for a turn stands out, whatever it is called.
        let wants = of(
            Subject::Facts,
            vec![fact("network", "on"), fact("reason", "x")],
        );
        assert_eq!(
            lines(&wants, Path::new("/w")),
            [plain("network", "on", true), plain("reason", "x", false)]
        );
    }

    #[test]
    fn a_long_gap_cannot_hide_what_comes_after_it() {
        let wide = format!("rm -rf ./build{}~/Documents", " ".repeat(90));
        assert_eq!(gaps(&wide), "rm -rf ./build ‹90 spaces› ~/Documents");
        assert_eq!(gaps("ls\t\t\t\t\t\t\t\t\t;x"), "ls ‹9 spaces› ;x");
        for plain in ["", "a b", "            indented", "a        b", "end   "] {
            assert_eq!(gaps(plain), plain);
        }
    }
}
