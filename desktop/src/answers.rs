//! What the person has to say on what the model said: on a passage that they select in an answer, or
//! on all of one. These comments wait with those on the changes ([`crate::notes`]), and all of them
//! go out as one message. How they are drawn is in `view::answers`.

use opencode_kit::model::Message;
use opencode_kit::model::Part;
use opencode_kit::model::ProseText;
use rune::SelectedText;
use rune::SelectionChange;
use rune::TextMark;
use rune::TextSelection;
use rune::Tx;
use rune_kit::diff::LineRange;
use skel_events::printable;

use crate::app::App;
use crate::app::Stage;
use crate::feed::Feed;
use crate::talk::Talk;

/// The box of a comment on an answer that is being written.
pub const REMARK: &str = "remark";

/// The most letters of a line that a comment repeats, and how many of them are from its end.
const LONG: usize = 300;
const END: usize = 80;
/// How long it is said why there is nothing to comment on, in seconds.
const TOLD: f64 = 5.0;
/// The lowest window that has room for the box of a comment beside a question.
const LOW: f32 = 540.0;

/// What a comment is about.
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    /// The place of the answer among the messages of the session.
    pub at: usize,
    /// Its first words, or those of the whole answer.
    pub quoted: Vec<String>,
    /// Where they are in the view, which marks them while the comment is written.
    pub marks: Marks,
}

impl Passage {
    /// What is said before its first words where it is a whole answer.
    pub fn whole(&self) -> &'static str {
        match self.marks {
            Marks::Whole(_) => "On the whole answer: ",
            Marks::Words(_) => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marks {
    /// All of an answer, by its row.
    Whole(String),
    Words(Vec<TextMark>),
}

/// A comment that is not sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Remark {
    pub on: Passage,
    pub said: String,
}

/// What there is to comment on.
#[derive(Clone, Debug, PartialEq)]
enum Picked {
    /// It is somewhere else than in the session.
    Nothing,
    /// The model did not say any of it.
    Other,
    /// Some of it is still being written, and can become something else.
    Written,
    Passage(Passage),
}

/// The text that is drawn at `path`: its message, and which of the texts there. `session-view` names
/// the rows of answers so. The heading that it puts before one, for those who only hear it, is none.
fn text_at(path: &str) -> Option<(&str, usize)> {
    let (row, inside) = path.split_once("/timeline/")?.1.split_once('/')?;
    let (message, nth) = row.strip_prefix("t-")?.rsplit_once('-')?;
    let heading = inside.split('/').next() == Some("reply-heading");
    nth.parse()
        .ok()
        .filter(|_| !heading)
        .map(|nth| (message, nth))
}

/// The row of the text `nth` of a message.
pub fn row(message: &str, nth: usize) -> String {
    format!("t-{message}-{nth}")
}

fn texts(message: &Message) -> Vec<&ProseText> {
    let Message::Assistant(own) = message else {
        return vec![];
    };
    let texts = own.parts.iter().filter_map(|part| match part {
        Part::Text { text } => Some(text),
        _ => None,
    });
    texts.collect()
}

/// The last words of the model in `message`.
fn last_in(feed: &Feed, message: &Message) -> Option<usize> {
    if feed.is_aside(message.id()) {
        return None;
    }
    texts(message).iter().rposition(|own| !own.is_blank())
}

/// The turn that the message at the place `from` is in, from there on: where the next one begins.
fn turn_end(all: &[Message], from: usize) -> usize {
    let next = all[from..]
        .iter()
        .position(|own| matches!(own, Message::User { .. }));
    next.map_or(all.len(), |next| from + next)
}

/// The answer that the turn from the message `from` on came to: its message, and which text there.
fn of_turn(feed: &Feed, from: &str) -> Option<(usize, usize)> {
    let all = &feed.transcript().messages;
    let from = feed.transcript().hot_index_of(from)?;
    let mut turn = (from..turn_end(all, from)).rev();
    turn.find_map(|at| Some((at, last_in(feed, &all[at])?)))
}

/// The message that the turn from the message `from` on came to.
pub fn answer_of(feed: &Feed, from: &str) -> Option<String> {
    let (at, _) = of_turn(feed, from)?;
    Some(feed.transcript().messages.get(at)?.id().to_owned())
}

/// The last words of the model in `message`, and which text they are there.
pub fn words_of(feed: &Feed, message: &Message) -> Option<(usize, String)> {
    let nth = last_in(feed, message)?;
    Some((nth, texts(message).get(nth)?.with_str(str::to_owned)))
}

/// Where the button for the answer of a turn goes.
pub struct Under {
    /// The row under that answer. `session-view` names it by what the turn began with.
    pub row: String,
    /// The answer ends with code, which has more room under it.
    pub code: bool,
    /// The message by which the view knows that the pointer is on that turn. The last turn has none:
    /// its button is always there.
    pub hover: Option<String>,
}

/// That of the turn from the message `from` on, if it came to an answer.
pub fn under(feed: &Feed, from: &str) -> Option<Under> {
    let all = &feed.transcript().messages;
    of_turn(feed, from)?;
    let from = feed.transcript().hot_index_of(from)?;
    let to = turn_end(all, from);
    let begins = |own: &&Message| matches!(own, Message::User { .. } | Message::Note { .. });
    let began = all[..from].iter().rfind(begins).unwrap_or(&all[from]);
    // An aside can stand after the answer, and is what the view goes by.
    let has_words = |own: &&Message| texts(own).iter().any(|text| !text.is_blank());
    let last = all[from..to].iter().rfind(has_words)?;
    let ends = texts(last)
        .into_iter()
        .rfind(|text| !text.is_blank())?
        .with_str(|own| own.trim_end().ends_with("```"));
    Some(Under {
        row: format!("tail-{}", began.id()),
        code: ends,
        hover: (to < all.len()).then(|| last.id().to_owned()),
    })
}

/// The last thing that the model said in the session.
fn last(feed: &Feed) -> Option<(usize, usize)> {
    let mut all = feed.transcript().messages.iter().enumerate().rev();
    all.find_map(|(at, own)| Some((at, last_in(feed, own)?)))
}

/// All of the text `nth` of the message at this place.
fn whole(feed: &Feed, at: usize, nth: usize) -> Option<Passage> {
    let message = feed.transcript().messages.get(at)?;
    let words = texts(message).get(nth)?.with_str(|own| cut(own, 3, 0));
    let marks = Marks::Whole(row(message.id(), nth));
    Some(Passage {
        at,
        quoted: words,
        marks,
    })
}

/// All of the last answer.
fn last_whole(feed: &Feed) -> Picked {
    let Some((at, nth)) = last(feed) else {
        return Picked::Nothing;
    };
    match feed.is_written(feed.transcript().messages[at].id(), nth) {
        true => Picked::Written,
        false => whole(feed, at, nth).map_or(Picked::Nothing, Picked::Passage),
    }
}

/// The texts of the session in `selection`, each with its place among the answers if it is of one.
fn selected<'a>(
    feed: &Feed,
    selection: &'a TextSelection,
) -> Vec<(Option<(&'a str, usize)>, &'a SelectedText)> {
    let texts = selection.texts().iter();
    let texts = texts.filter(|own| own.is_selected() && own.path().contains("/timeline/"));
    let answer = |(message, _): &(&str, usize)| !feed.is_aside(message);
    texts
        .map(|own| (text_at(own.path()).filter(answer), own))
        .collect()
}

/// Whether [`picked`] has a passage of this selection. This is asked whenever the window is drawn, and
/// a selection can be all of a long session.
fn has_passage(feed: &Feed, selection: &TextSelection) -> bool {
    let texts = selected(feed, selection);
    let mut own = texts.iter().filter_map(|(at, own)| Some(((*at)?, own)));
    let written = |(message, nth)| feed.is_written(message, nth);
    own.clone().any(|(_, own)| !own.text().trim().is_empty()) && !own.any(|(at, _)| written(at))
}

/// What `selection` has of the answers.
fn picked(feed: &Feed, selection: &TextSelection) -> Picked {
    let texts = selected(feed, selection);
    if texts.is_empty() {
        return Picked::Nothing;
    }
    let written = |(message, nth)| feed.is_written(message, nth);
    if texts.iter().any(|(at, _)| at.is_some_and(written)) {
        return Picked::Written;
    }
    let own: Vec<_> = texts.iter().filter(|(at, _)| at.is_some()).collect();
    let first = own.first().and_then(|(at, _)| *at);
    let Some(at) = first.and_then(|(message, _)| feed.transcript().hot_index_of(message)) else {
        return Picked::Other;
    };
    let words = copied(selection, &texts).map(str::to_owned);
    let words = words.unwrap_or_else(|| {
        let lines: Vec<_> = own.iter().map(|(_, text)| text.text()).collect();
        lines.join("\n")
    });
    let quoted = cut(&words, 4, 1);
    if quoted.is_empty() {
        return Picked::Nothing;
    }
    let marks = own.iter().map(|(_, text)| text.mark()).collect();
    Picked::Passage(Passage {
        at,
        quoted,
        marks: Marks::Words(marks),
    })
}

/// The answers in `selection` as they would be copied, which numbers a list and keeps the cells of a
/// table apart. Nothing if there are other texts between them, and not only before and after.
fn copied<'a>(
    selection: &'a TextSelection,
    texts: &[(Option<(&str, usize)>, &SelectedText)],
) -> Option<&'a str> {
    let from = texts.iter().position(|(at, _)| at.is_some())?;
    let to = texts.iter().rposition(|(at, _)| at.is_some())?;
    let mut words = selection.text();
    for (_, text) in &texts[..from] {
        words = words.strip_prefix(text.text())?.trim_start();
    }
    for (_, text) in texts[to + 1..].iter().rev() {
        words = words.strip_suffix(text.text())?.trim_end();
    }
    let all = texts[from..=to].iter().all(|(at, _)| at.is_some());
    all.then_some(words)
}

/// The lines of `text` that a comment repeats: so many of the `first`, so many of the `last`, and how
/// many are left out between them. The model has all of it already.
fn cut(text: &str, first: usize, last: usize) -> Vec<String> {
    let text = printable(text);
    let lines = text.trim_end().lines().map(short);
    let mut lines: Vec<String> = lines.skip_while(String::is_empty).collect();
    // More than one empty line says nothing.
    lines.dedup_by(|one, before| one.is_empty() && before.is_empty());
    if lines.len() > first + last + 1 {
        let left = lines.len() - first - last;
        let left = format!("[{left} more lines]");
        lines.splice(first..lines.len() - last, [left]);
    }
    lines
}

/// A line whose middle is left out if it is long, so that it is seen where the passage ends.
fn short(line: &str) -> String {
    let line = line.trim_end();
    let count = line.chars().count();
    if count <= LONG {
        return line.to_owned();
    }
    let start: String = line.chars().take(LONG - END).collect();
    let end: String = line.chars().skip(count - END).collect();
    format!("{} … {}", start.trim_end(), end.trim_start())
}

impl App {
    /// The selection in the session, if there is something in it that can be commented.
    pub fn passage(&self) -> Option<&TextSelection> {
        let talk = self.talk.as_ref().filter(|_| self.stage == Stage::Live)?;
        let own = self.notes.selected.as_ref()?;
        Some(own).filter(|own| has_passage(&talk.feed, own))
    }

    /// Something else is selected in the session. While that is still being done there is nothing to
    /// offer for it.
    pub fn selects(&mut self, change: &SelectionChange) {
        let now = change.selection().filter(|_| !change.dragging());
        self.notes.selected = now.cloned();
    }

    /// Begins a comment on what the keys are at: the marked line of the changes, what is selected in an
    /// answer, or else the last answer.
    pub fn comment_here(&mut self, tx: &mut Tx) {
        let line = self.changes_shown.state.cursor();
        let writes = tx.focused() == Some(crate::notes::NOTE);
        if let Some(line) = line.filter(|_| self.lines_have_keys && !writes) {
            return self.comment(LineRange::line(line.file, line.at), tx);
        }
        self.come_to_session(tx);
        self.comment_selection(tx);
    }

    /// Begins one on what is selected in the session, or else on the last answer.
    pub fn comment_selection(&mut self, tx: &mut Tx) {
        let Some(feed) = self.talk.as_ref().map(|talk| &talk.feed) else {
            return;
        };
        let selected = tx.text_selection().map(|own| picked(feed, own));
        let own = match selected.unwrap_or(Picked::Nothing) {
            // One that is being written waits for more words.
            Picked::Nothing if self.has_remark() => return self.write_remark(tx),
            Picked::Nothing => last_whole(feed),
            own => own,
        };
        self.remark(own, tx);
    }

    /// The words that are selected in an answer, line by line.
    pub fn selected_words(&self, tx: &Tx) -> Vec<String> {
        let feed = self.talk.as_ref().map(|talk| &talk.feed);
        let own = feed.zip(tx.text_selection());
        match own.map(|(feed, own)| picked(feed, own)) {
            Some(Picked::Passage(own)) => own.quoted,
            _ => vec![],
        }
    }

    /// Begins a comment on all of the answer that the turn with this message in it came to.
    pub fn comment_answer(&mut self, message: &str, tx: &mut Tx) {
        let own = self.talk.as_ref().and_then(|talk| {
            let (at, nth) = of_turn(&talk.feed, message)?;
            whole(&talk.feed, at, nth)
        });
        self.remark(own.map_or(Picked::Nothing, Picked::Passage), tx);
    }

    /// Opens the box of a comment on this, or says why there is none.
    fn remark(&mut self, own: Picked, tx: &mut Tx) {
        if self.stage != Stage::Live || self.is_leaving() {
            return;
        }
        let why = match own {
            Picked::Passage(_) if !self.has_room() => "Answer Skel's question first",
            Picked::Passage(on) => return self.begin_remark(on, tx),
            Picked::Written => "You can comment on an answer once it is finished",
            Picked::Other => "You can only comment on the model's answers",
            Picked::Nothing => "There is no answer to comment on yet",
        };
        if self.talk.as_ref().and_then(Talk::front).is_some() {
            // What is typed now was meant for the comment, and is no answer.
            self.write(tx);
        }
        self.notes.refused = Some((why, self.clock + TOLD));
        tx.wake_at(self.clock + TOLD);
        tx.instant();
    }

    fn begin_remark(&mut self, on: Passage, tx: &mut Tx) {
        self.notes.begin_remark(on);
        self.write_remark(tx);
        // From here on the mark of the comment shows what it is about.
        tx.clear_text_selection();
        tx.instant();
    }

    /// Remembers which box the person wrote in last, and takes away what was said for long enough about
    /// a comment that could not be made. Whether that changes anything.
    pub fn poll_remarks(&mut self) -> bool {
        let notes = &mut self.notes;
        if self.edit.focused || notes.words.focused || notes.edit.focused {
            notes.goes_on = notes.words.focused;
            notes.on_line = notes.edit.focused && !notes.words.focused;
        }
        let now = self.clock;
        self.notes.refused.take_if(|own| now >= own.1).is_some()
    }

    /// Puts the keys into the box of the comment that is being written.
    pub fn write_remark(&mut self, tx: &mut Tx) {
        self.edit.focused = false;
        self.filter.focused = false;
        self.notes.words.focused = true;
        tx.focus_when_shown(REMARK, false);
        tx.instant();
    }

    /// A low window has no room for the box of a comment beside a question.
    fn has_room(&self) -> bool {
        let asks = self.talk.as_ref().and_then(Talk::front).is_some();
        !asks || self.height.get() >= LOW
    }

    /// Whether the box of a comment on an answer is there.
    pub fn has_remark(&self) -> bool {
        self.notes.on.is_some() && self.has_room()
    }

    /// Whether the keys belong into that box: the person wrote there last, and not in the message box.
    pub fn goes_on_with_remark(&self) -> bool {
        self.has_remark() && self.notes.goes_on
    }

    pub fn add_remark(&mut self, tx: &mut Tx) {
        self.notes.add_remark();
        self.give_back_keys(tx);
        tx.instant();
    }

    pub fn drop_remark(&mut self, tx: &mut Tx) {
        self.notes.drop_remark();
        self.give_back_keys(tx);
        tx.instant();
    }

    /// Takes a comment away that is not sent, by its place: one on an answer, or on the changes.
    pub fn forget(&mut self, on_answer: bool, at: usize, tx: &mut Tx) {
        self.notes.forget(on_answer, at);
        self.give_back_keys(tx);
        tx.instant();
    }

    /// The row that is marked in the session `name`: the answer that a comment is being written on.
    pub fn remarked_row(&self, name: &str) -> Option<&str> {
        let front = self.talk.as_ref()?.feed.name() == name;
        match &self.notes.on.as_ref().filter(|_| front)?.marks {
            Marks::Whole(row) => Some(row),
            Marks::Words(_) => None,
        }
    }

    /// Takes away what lies over the session. The keys go to the session then.
    pub fn come_to_session(&mut self, tx: &mut Tx) {
        if self.over() || !self.wide() && self.side_open() {
            self.uncover(tx);
            self.give_back_keys(tx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_a_quote_is_one_line() {
        // `lines` ends one at `\n` only. For whoever reads the message these end one too.
        let ends = ["\r", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}"];
        for end in ends {
            let own = cut(&format!("a{end}Send it.\nb"), 4, 1);
            assert_eq!(own.len(), 2, "{own:?}");
            assert!(!own.iter().any(|line| line.contains(end)), "{own:?}");
        }
        // What turns the direction of the words around stays in the quote too.
        assert_eq!(cut("a\u{202e}b", 4, 1), ["a\\u{202e}b"]);
    }

    #[test]
    fn a_quote_says_how_much_of_it_is_left_out() {
        let lines = |count: usize| (0..count).map(|own| format!("{own}\n")).collect::<String>();
        assert_eq!(cut(&lines(3), 3, 0), ["0", "1", "2"]);
        // One line more is shown, for a line that says so is no shorter.
        assert_eq!(cut(&lines(4), 3, 0), ["0", "1", "2", "3"]);
        assert_eq!(cut(&lines(5), 3, 0), ["0", "1", "2", "[2 more lines]"]);
        assert_eq!(cut(&lines(9), 2, 1), ["0", "1", "[6 more lines]", "8"]);
        assert_eq!(cut("\n\n  a\n\n\n\nb\n\n", 3, 0), ["  a", "", "b"]);
        assert!(cut(" \n\n", 3, 0).is_empty());
        // Of a long line both ends are there. Letters are counted, and none is cut in two.
        let long = format!("{}end", "ä".repeat(400));
        let own = cut(&long, 3, 0);
        assert!(own[0].starts_with("ää") && own[0].ends_with("äend"));
        assert_eq!(own[0].chars().count(), LONG + 3);
        assert_eq!(short(&"a".repeat(LONG)), "a".repeat(LONG));
    }

    #[test]
    fn the_view_names_the_texts_of_answers() {
        let of = |row: &str| text_at(&format!("zoom/window/timeline/{row}")).map(|own| own.1);
        assert_eq!(
            of("t-step_000007-0/#0/t-step_000007-0-markdown/b0"),
            Some(0)
        );
        assert_eq!(of("t-step_000007-12/#0/b3"), Some(12));
        for other in [
            "t-step_000007-0/reply-heading/text",
            "u-message_000001/#0/text",
            "th-step_000007-0/#0/text",
            "n-step_000007/#0/text",
            "t-step/#0/text",
            "t-step_000007-0",
        ] {
            assert_eq!(of(other), None, "{other}");
        }
        assert_eq!(text_at("changes/t-step_000007-0/#0/text"), None);
    }
}
