//! The messages of the person along the session, to jump to, and the messages that they bookmarked. And
//! whether the view follows what is written.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;

use opencode_kit::model::Message;
use rune::LiveRegion;
use rune::Tx;
use skel_events::attention::short;
use skel_events::one_row;

use crate::answers;
use crate::app::App;
use crate::feed::Feed;
use crate::seen::Marks;

/// The longest that a preview is, in letters.
const LONG: usize = 120;

/// The bookmarks of one session.
#[derive(Default)]
pub struct Bookmarks {
    /// The messages that have one, by their ids in the transcript.
    ids: BTreeSet<String>,
    /// What is on the disk, which outlives those ids.
    marks: Marks,
    /// It is being read.
    saved: Option<mpsc::Receiver<Marks>>,
    /// Another one whenever the view has to be drawn anew.
    rev: u64,
    /// The rail as it was made last, for so many messages and this `rev`. It is asked for in every frame.
    drawn: RefCell<(usize, u64, Rc<Vec<Stop>>)>,
}

impl Bookmarks {
    pub fn has(&self, message: &str) -> bool {
        self.ids.contains(message)
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }
}

/// A message on the rail.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub message: String,
    /// The row that it begins in.
    pub row: String,
    pub words: String,
    /// The person said it.
    pub own: bool,
    pub marked: bool,
}

/// What a message is known by on the disk: who said it, its words, and how many there were with the
/// same before it.
type Known = (bool, String, usize);

/// Every message that can have a bookmark, with its words: those of the person, and the text of
/// answers.
fn messages(feed: &Feed) -> impl Iterator<Item = (&str, Option<usize>, String)> {
    let all = feed.transcript().messages.iter();
    all.filter_map(|own| match own {
        Message::User { id, text } if !text.is_blank() => {
            Some((id.as_str(), None, text.with_str(str::to_owned)))
        }
        Message::User { .. } => None,
        own => {
            let (nth, words) = answers::words_of(feed, own)?;
            Some((own.id(), Some(nth), words))
        }
    })
}

fn known(feed: &Feed) -> Vec<(String, Known)> {
    let mut before: HashMap<(bool, String), usize> = HashMap::new();
    let all = messages(feed).map(|(id, nth, words)| {
        let count = before.entry((nth.is_none(), words.clone())).or_default();
        *count += 1;
        (id.to_owned(), (nth.is_none(), words, *count))
    });
    all.collect()
}

/// The beginning of a message in one row.
pub fn preview(words: &str) -> String {
    let line = words.lines().find(|line| !line.trim().is_empty());
    let line: String = line
        .unwrap_or_default()
        .trim()
        .chars()
        .take(LONG * 2)
        .collect();
    short(one_row(&line), LONG)
}

impl App {
    /// What the rail has: every message of the person's, and the answers with a bookmark.
    pub fn railed(&self) -> Rc<Vec<Stop>> {
        let Some(talk) = &self.talk else {
            return Rc::default();
        };
        let marks = &talk.bookmarks;
        let now = (talk.feed.transcript().messages.len(), marks.rev);
        let mut drawn = marks.drawn.borrow_mut();
        if (drawn.0, drawn.1) == now {
            return Rc::clone(&drawn.2);
        }
        let all = talk.feed.transcript().messages.iter();
        let stop = |own: &Message| {
            let marked = marks.has(own.id());
            let (row, words) = match own {
                Message::User { id, text } if !text.is_blank() => {
                    (format!("u-{id}"), text.with_str(preview))
                }
                Message::User { .. } => return None,
                own if marked => {
                    let (nth, words) = answers::words_of(&talk.feed, own)?;
                    (answers::row(own.id(), nth), preview(&words))
                }
                _ => return None,
            };
            Some(Stop {
                message: own.id().to_owned(),
                row,
                words,
                own: matches!(own, Message::User { .. }),
                marked,
            })
        };
        let all = Rc::new(all.filter_map(stop).collect());
        *drawn = (now.0, now.1, Rc::clone(&all));
        all
    }

    /// Reads the bookmarks of the session that was just opened.
    pub fn begin_bookmarks(&mut self) {
        let wake = self.wake.clone();
        let Some(talk) = &mut self.talk else { return };
        let session = &talk.session.thread_id;
        talk.bookmarks.marks = self.kept_marks.of(session).unwrap_or_default();
        talk.bookmarks.saved = wake.and_then(|wake| self.kept_marks.read(session, wake));
        self.find_bookmarks();
    }

    /// Looks which messages have the marks. Of a resumed session only the last ones are there.
    fn find_bookmarks(&mut self) {
        let Some(talk) = &mut self.talk else { return };
        let marks = &talk.bookmarks.marks;
        if *marks == Marks::default() {
            return;
        }
        let all = known(&talk.feed).into_iter();
        let ids = all.filter(|(_, own)| marks.has(own)).map(|(id, _)| id);
        talk.bookmarks.ids.extend(ids);
        talk.bookmarks.rev += 1;
    }

    /// Takes the bookmarks that were read.
    pub fn poll_bookmarks(&mut self) -> bool {
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let read = talk.bookmarks.saved.as_ref().map(mpsc::Receiver::try_recv);
        match read {
            None | Some(Err(mpsc::TryRecvError::Empty)) => return false,
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                talk.bookmarks.saved = None;
                return false;
            }
            Some(Ok(marks)) => {
                talk.bookmarks.marks.join(marks);
                talk.bookmarks.saved = None;
            }
        }
        self.find_bookmarks();
        true
    }

    /// Puts a bookmark on a message, or takes it away.
    pub fn bookmark(&mut self, message: &str, tx: &mut Tx) {
        let Some(talk) = &mut self.talk else { return };
        let all = known(&talk.feed);
        let Some((_, own)) = all.into_iter().find(|(id, _)| id == message) else {
            return;
        };
        let marks = &mut talk.bookmarks;
        let on = !marks.ids.remove(message);
        if on {
            marks.ids.insert(message.to_owned());
        }
        marks.marks.set(&own, on);
        marks.rev += 1;
        let session = &talk.session;
        self.kept_marks
            .keep(&session.thread_id, &marks.marks, session.keeps);
        let said = if on { "Bookmarked" } else { "Bookmark removed" };
        tx.announce(said.to_owned(), LiveRegion::Polite);
        tx.instant();
    }

    /// The message that a key bookmarks: the one that the person went to, or else the last answer, or
    /// what they said last.
    pub fn at_hand(&self) -> Option<String> {
        let feed = &self.talk.as_ref()?.feed;
        if let Some(message) = self.went_to() {
            return Some(message);
        }
        let all = messages(feed);
        let answer = all.filter(|(_, nth, _)| nth.is_some()).last();
        let last = answer.or_else(|| messages(feed).last());
        last.map(|(id, ..)| id.to_owned())
    }

    pub fn bookmark_here(&mut self, tx: &mut Tx) {
        if let Some(message) = self.at_hand() {
            self.bookmark(&message, tx);
        }
    }

    /// Whether the view goes on with what is written, or stays where it is.
    pub fn set_follow(&mut self, follow: bool, tx: &mut Tx) {
        self.stays = !follow;
        let said = match follow {
            true => "The view follows new output",
            false => "The view stays where it is",
        };
        if follow && let Some(talk) = &self.talk {
            let name = talk.feed.name().to_owned();
            session_view::jump::return_to_end(self, &name);
            tx.scroll_to_bottom(format!("scroll-{name}"));
        }
        self.mention(said, tx);
        tx.instant();
    }

    pub fn toggle_follow(&mut self, tx: &mut Tx) {
        self.set_follow(self.stays, tx);
    }

    /// Lets go of the end of the session while the view is to stay. It takes hold of it again whenever it
    /// comes there.
    pub fn poll_follow(&self, tx: &mut Tx) {
        let runs = self
            .talk
            .as_ref()
            .filter(|talk| self.stays && talk.running());
        if let Some(talk) = runs {
            tx.release_stick_bottom(format!("scroll-{}", talk.feed.name()));
        }
    }
}

#[cfg(test)]
#[path = "rail_tests.rs"]
mod tests;
