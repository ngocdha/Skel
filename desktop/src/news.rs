//! A mark in the session where that begins which came while nobody looked: the window had not the keys,
//! or another session was in front. It goes a while after it was seen, or when the person says something.
//! How it is drawn is in `view/news.rs`.

use std::collections::HashSet;
use std::time::Duration;

use rune::LiveRegion;
use rune::Tx;
use session_view::timeline;
use session_view::timeline::RowContent;

use crate::app::App;

/// How long the mark stays once it is in sight, in seconds.
const STAYS: f64 = 6.0;
/// How often it is looked whether it came into sight, in seconds. The view tells it to nobody.
const LOOKS: f64 = 0.5;

/// What is new in one session.
#[derive(Default)]
pub struct News {
    /// The rows that there were when the person looked away. While they look there are none.
    had: Option<HashSet<String>>,
    /// The first row that came since.
    row: Option<String>,
    /// When it came into sight.
    seen: Option<f64>,
}

/// Where the mark is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    InSight,
    /// It is further up, and there is a button that goes there.
    Above,
    Below,
}

impl News {
    /// Nothing is new any more.
    #[cfg(test)]
    pub fn clear(&mut self, tx: &mut Tx) {
        *self = Self::default();
        tx.instant();
    }
}

impl App {
    /// The rows of the session in front that say something.
    fn told_rows(&self) -> Vec<String> {
        let Some(talk) = &self.talk else {
            return vec![];
        };
        let rows = timeline::rows(self, talk.feed.transcript());
        let told = rows.iter().filter(|row| {
            !matches!(
                row.content,
                RowContent::Gap { .. }
                    | RowContent::TurnTail { .. }
                    | RowContent::TurnFooter { .. }
                    | RowContent::PendingFooter
            )
        });
        told.map(|row| row.key.to_string()).collect()
    }

    /// The person looks at something else from now on.
    pub fn looks_away(&mut self) {
        let mut rows = self.told_rows();
        let Some(talk) = &mut self.talk else { return };
        // What is new since longer ago, and was not seen, stays that.
        if talk.news.row.is_some() && talk.news.seen.is_none() || talk.news.had.is_some() {
            return;
        }
        // They read no more than the beginning of an answer that is being written.
        if talk.writes() {
            rows.pop();
        }
        talk.news = News {
            had: Some(rows.into_iter().collect()),
            ..News::default()
        };
    }

    /// They look at the session in front again.
    pub fn looks_back(&mut self, tx: &mut Tx) {
        let had = self.talk.as_mut().and_then(|talk| talk.news.had.take());
        let Some(had) = had else { return };
        let row = self.told_rows().into_iter().find(|own| !had.contains(own));
        let Some(talk) = &mut self.talk else { return };
        // Of a session in which nothing was there before all is new, and that needs no mark.
        talk.news.row = row.filter(|_| !had.is_empty());
        if talk.news.row.is_some() {
            tx.wake_after(Duration::ZERO);
        }
    }

    /// The row that the mark is over.
    pub fn new_from(&self) -> Option<&str> {
        self.talk.as_ref()?.news.row.as_deref()
    }

    /// Where the mark is now.
    pub fn news_mark(&self) -> Option<Mark> {
        let row = self.new_from()?;
        let name = self.talk.as_ref()?.feed.name();
        if self.top_of(name, row).is_some_and(|top| top >= 0.0) {
            return Some(Mark::InSight);
        }
        let marks = self.view.ends.recall.marks(name);
        let first = marks.with_visible(|all| all.first().cloned())?;
        let rows = timeline::rows(self, self.talk.as_ref()?.feed.transcript());
        let at = |key: &str| rows.iter().position(|own| *own.key == *key);
        Some(match at(row)? <= at(&first)? {
            true => Mark::Above,
            false => Mark::Below,
        })
    }

    /// Goes to where that begins which is new.
    pub fn go_to_news(&mut self, tx: &mut Tx) {
        if let Some(row) = self.new_from().map(str::to_owned) {
            self.go_to_row(row, tx);
            tx.announce("New since you last looked".to_owned(), LiveRegion::Polite);
        }
    }

    /// Takes the mark away once it was seen for long enough.
    pub fn poll_news(&mut self, looks: bool, tx: &mut Tx) -> bool {
        if self.new_from().is_none() || !looks || self.covered() {
            return false;
        }
        let now = self.clock;
        let in_sight = self.news_mark() == Some(Mark::InSight);
        let Some(talk) = &mut self.talk else {
            return false;
        };
        if in_sight {
            talk.news.seen.get_or_insert(now);
        }
        let Some(seen) = talk.news.seen else {
            tx.wake_at(now + LOOKS);
            return false;
        };
        if now >= seen + STAYS {
            talk.news = News::default();
            return true;
        }
        tx.wake_at(seen + STAYS);
        false
    }
}

#[cfg(test)]
#[path = "news_tests.rs"]
mod tests;
