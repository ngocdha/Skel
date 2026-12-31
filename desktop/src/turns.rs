//! Goes through the session from one message of the person to the next, by key. Each is put at the top
//! of the view and marked for a moment, and stays there while an answer is being written. After the
//! last one comes the end, which the view follows again. Nothing of it moves the keys: whoever writes
//! goes on, and a question that waits is not answered.

use std::time::Duration;

use opencode_kit::model::Message;
use rune::LiveRegion;
use rune::Tx;
use session_view::jump;
use session_view::timeline;
use skel_events::one_row;

use crate::app::App;

/// How long a message stays marked, in seconds.
const MARKED: f64 = 1.5;
/// How far from its place a row still counts as there, in points.
const NEAR: f32 = 2.0;
/// The points over a row that is not a message of theirs.
const ROOM: f32 = 24.0;
/// After so many frames the view was drawn with a message at its place. The first of them can come
/// before that.
const DRAWN: u8 = 2;

/// The message that the person went to last.
#[derive(Default)]
pub struct Turns {
    at: Option<Stop>,
}

struct Stop {
    /// The session as the view names it, and the row of the message there.
    session: String,
    row: String,
    /// How far below the top of the view the row came to stand, once that was drawn. Near the end of
    /// a session it cannot be at the top.
    top: Option<f32>,
    /// The frames since the key.
    frames: u8,
    /// It is marked until then.
    until: f64,
}

/// Where the view stands among the messages of the person: the place of the one before, and of the
/// one after. After the last there is only the end.
struct Between {
    before: Option<usize>,
    after: usize,
}

impl App {
    /// The rows of the person's messages, the oldest first.
    fn own_messages(&self) -> Vec<String> {
        let Some(talk) = &self.talk else {
            return vec![];
        };
        let all = talk.feed.transcript().messages.iter();
        let own = all.filter_map(|message| match message {
            // Without words there is no row for it.
            Message::User { id, text } if !text.is_blank() => Some(format!("u-{id}")),
            _ => None,
        });
        own.collect()
    }

    pub fn has_own_messages(&self) -> bool {
        let talk = self.talk.as_ref();
        talk.is_some_and(|talk| {
            let mut all = talk.feed.transcript().messages.iter();
            all.any(|own| matches!(own, Message::User { .. }))
        })
    }

    /// The first words of the message that is drawn in this row.
    fn first_line(&self, row: &str) -> Option<String> {
        let transcript = self.talk.as_ref()?.feed.transcript();
        let at = transcript.hot_index_of(row.strip_prefix("u-")?)?;
        let Message::User { text, .. } = transcript.messages.get(at)? else {
            return None;
        };
        text.with_str(|own| {
            let line = own.lines().find(|line| !line.trim().is_empty())?;
            Some(one_row(&line.trim().chars().take(80).collect::<String>()))
        })
    }

    /// How far below the top of the view this row is, if any of it is seen.
    pub fn top_of(&self, session: &str, row: &str) -> Option<f32> {
        let marks = self.view.ends.recall.marks(session);
        // What was drawn of a row that is out of sight says where it was once.
        let seen = marks.with_visible(|all| all.iter().any(|own| own == row));
        let view = marks.view_drawn_rect().filter(|_| seen)?;
        Some(marks.row_drawn_rect(row)?[1] - view[1])
    }

    /// Where the view stands among `own`, the rows of the person's messages.
    fn between(&self, session: &str, own: &[String]) -> Between {
        let at = |at: usize| Between {
            before: at.checked_sub(1),
            after: at + 1,
        };
        // The one that they went to last, unless they went on by themselves since. It counts also
        // where it could not be put at the top.
        let last = self.turns.at.as_ref().filter(|own| own.session == session);
        if let Some(last) = last
            && let Some(place) = own.iter().position(|row| *row == last.row)
        {
            let now = self.top_of(session, &last.row);
            let stays = match (last.top, now) {
                (Some(top), Some(now)) => (now - top).abs() < NEAR,
                (top, _) => top.is_none() && last.frames <= DRAWN,
            };
            if stays {
                return at(place);
            }
        }
        let end = Between {
            before: own.len().checked_sub(1),
            after: own.len(),
        };
        let Some(talk) = self
            .talk
            .as_ref()
            .filter(|_| !self.view.ends.at_end(session))
        else {
            return end;
        };
        // Those from the first row that is seen on. Of a long session the oldest rows can still be to
        // come, and are before it like the others.
        let marks = self.view.ends.recall.marks(session);
        let rows = timeline::rows(self, talk.feed.transcript());
        let first = marks.with_visible(|all| all.first().cloned());
        let from = rows.iter().position(|row| Some(&row.key) == first.as_ref());
        let later = rows.iter().skip(from.unwrap_or_default());
        let later = later.filter(|row| row.key.starts_with("u-")).count();
        let mut above = own.len().saturating_sub(later);
        let top = |at: usize| self.top_of(session, own.get(at)?);
        // The first row that is seen can be one of them, and begin above the view.
        above += usize::from(top(above).is_some_and(|top| top < -NEAR));
        Between {
            before: above.checked_sub(1),
            after: above + usize::from(top(above).is_some_and(|top| top < NEAR)),
        }
    }

    /// Goes to the message of the person before the place that is shown.
    pub fn go_before(&mut self, tx: &mut Tx) {
        self.go_between(|own| own.before.unwrap_or_default(), tx);
    }

    /// Goes to the next one, or to the end after the last.
    pub fn go_after(&mut self, tx: &mut Tx) {
        self.go_between(|own| own.after, tx);
    }

    fn go_between(&mut self, which: fn(Between) -> usize, tx: &mut Tx) {
        let own = self.own_messages();
        let Some(talk) = self.talk.as_ref().filter(|_| !own.is_empty()) else {
            return;
        };
        let session = talk.feed.name().to_owned();
        // Of a resumed session the last messages are shown.
        let of = match talk.session.before {
            0 => own.len().to_string(),
            _ => format!("the last {}", own.len()),
        };
        let at = which(self.between(&session, &own));
        self.come_to_session(tx);
        tx.instant();
        let view = format!("scroll-{session}");
        let Some(row) = own.into_iter().nth(at) else {
            self.turns.at = None;
            jump::return_to_end(self, &session);
            tx.scroll_to_bottom_instant(view);
            return tx.announce("The end of the session", LiveRegion::Polite);
        };
        let words = self.first_line(&row).unwrap_or_default();
        let said = format!("Message {} of {of}: {words}", at + 1);
        tx.announce(said, LiveRegion::Polite);
        self.put_at_top(session, row, 0.0, MARKED, tx);
    }

    /// Goes to the message that begins in this row.
    pub fn jump(&mut self, row: String, words: &str, tx: &mut Tx) {
        let Some(session) = self.talk.as_ref().map(|talk| talk.feed.name().to_owned()) else {
            return;
        };
        self.come_to_session(tx);
        tx.announce(words.to_owned(), LiveRegion::Polite);
        self.put_at_top(session, row, 0.0, MARKED, tx);
        tx.instant();
    }

    /// The message that the person went to last, if the view is still there.
    pub fn went_to(&self) -> Option<String> {
        let session = self.talk.as_ref()?.feed.name();
        let own = self
            .turns
            .at
            .as_ref()
            .filter(|own| own.session == session)?;
        let now = self.top_of(session, &own.row);
        let stays = match (own.top, now) {
            (Some(top), Some(now)) => (now - top).abs() < NEAR,
            _ => own.frames <= DRAWN,
        };
        let row = own.row.as_str();
        let id = row.strip_prefix("u-").or_else(|| {
            let own = row.strip_prefix("t-")?;
            own.rsplit_once('-').map(|(id, _)| id)
        });
        id.filter(|_| stays).map(str::to_owned)
    }

    /// Goes to this row of the session in front, with some room over it.
    pub fn go_to_row(&mut self, row: String, tx: &mut Tx) {
        let Some(talk) = &self.talk else { return };
        let session = talk.feed.name().to_owned();
        self.come_to_session(tx);
        tx.instant();
        // The line over it says enough.
        self.put_at_top(session, row, ROOM, 0.0, tx);
    }

    fn put_at_top(&mut self, session: String, row: String, room: f32, marked: f64, tx: &mut Tx) {
        tx.scroll_key_to(row.clone(), room);
        let until = self.clock + marked;
        tx.wake_at(until);
        self.turns.at = Some(Stop {
            session,
            row,
            top: None,
            frames: 0,
            until,
        });
    }

    /// Reads where a message came to stand, and takes its mark away after a while.
    pub fn poll_turns(&mut self, before: f64, tx: &mut Tx) -> bool {
        let Some(stop) = &self.turns.at else {
            return false;
        };
        let top = match stop.frames {
            DRAWN => self.top_of(&stop.session, &stop.row),
            _ => stop.top,
        };
        let now = self.clock;
        let Some(stop) = &mut self.turns.at else {
            return false;
        };
        stop.top = top;
        stop.frames = stop.frames.saturating_add(1);
        if stop.frames <= DRAWN {
            // A view that came to its end by this goes on with what is being written there.
            tx.release_stick_bottom(format!("scroll-{}", stop.session));
            tx.wake_after(Duration::ZERO);
        }
        before < stop.until && now >= stop.until
    }

    /// The row that stands out in the session `name`: a message that the person just went to, or the
    /// answer that they write a comment on.
    pub fn marked_row(&self, name: &str) -> Option<&str> {
        let own = self.turns.at.as_ref();
        let own = own.filter(|own| own.session == name && self.clock < own.until);
        let own = own.map(|own| own.row.as_str());
        own.or_else(|| self.remarked_row(name))
    }
}
