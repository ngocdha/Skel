//! A response while it comes. The engine takes a response only once it is whole, and drops one that
//! never is, so nothing here goes into the transcript as something that was said: it is drawn in
//! the live area until the engine tells of the same words, or of what became of them.

use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::PoisonError;
use std::time::Duration;
use std::time::Instant;

use crate::Piece;
use crate::Reading;
use crate::answer::Answer;
use crate::markdown;
use crate::mend;
use crate::style;
use crate::text::Line;
use crate::text::Span;
use crate::thought;
use crate::thought::Thought;

/// How long nothing has to come before that is said.
const SILENT: Duration = Duration::from_secs(15);

#[cfg_attr(feature = "headless", derive(Clone))]
pub(crate) struct Preview {
    thought: Thought,
    answer: Answer,
    /// The blocks of the answer that no longer change.
    settled: Vec<Settled>,
    /// The tool whose call is written now.
    call: Option<String>,
    /// How far the server is with what it was sent, until it begins to answer.
    reading: Option<Reading>,
    /// When the first thought came, and when something else did.
    thinks: Option<(Instant, Option<Instant>)>,
    /// When something came last; `None` once nothing more will.
    heard: Option<Instant>,
}

/// A block that no longer changes. Its rows are kept while it is in the window, as it is drawn many
/// times a second and a diagram takes milliseconds to lay out. They depend on the width alone: their
/// colours are put in as they are written to a terminal, and a diagram's source is not shown yet.
struct Settled {
    markdown: String,
    /// The width they were last drawn for, and the rows.
    drawn: Mutex<Option<(usize, Vec<Line>)>>,
}

impl Settled {
    fn new(markdown: String) -> Self {
        Self {
            markdown,
            drawn: Mutex::new(None),
        }
    }

    fn rows(&self, width: usize) -> Vec<Line> {
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, rows)) = drawn.as_ref().filter(|(at, _)| *at == width) {
            return rows.clone();
        }
        let rows = markdown::render(&self.markdown, width);
        *drawn = Some((width, rows.clone()));
        rows
    }

    /// It is above the window, where nothing draws it.
    fn out_of_sight(&self) {
        *self.drawn.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(feature = "headless")]
impl Clone for Settled {
    fn clone(&self) -> Self {
        Self::new(self.markdown.clone())
    }
}

impl Preview {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            thought: Thought::default(),
            answer: Answer::default(),
            settled: vec![],
            call: None,
            reading: None,
            thinks: None,
            heard: Some(now),
        }
    }

    pub(crate) fn more(&mut self, piece: Piece, now: Instant) {
        self.heard = Some(now);
        if !matches!(piece, Piece::Thinking(_))
            && let Some((_, until @ None)) = &mut self.thinks
        {
            *until = Some(now);
        }
        if !matches!(piece, Piece::Reading(_)) {
            self.reading = None;
        }
        match piece {
            Piece::Sent => {}
            Piece::Reading(reading) => {
                self.reading = Some(reading);
                // It is no thought that ends.
                self.thinks = None;
            }
            Piece::Thinking(text) => {
                self.thinks.get_or_insert((now, None));
                self.thought.more(&text);
            }
            Piece::Text(text) => {
                self.call = None;
                self.answer.more(&text);
            }
            Piece::Call(tool) => self.call = Some(tool),
            Piece::Over => self.heard = None,
        }
    }

    pub(crate) fn frame(&mut self) {
        self.thought.frame();
        self.settled.extend(self.answer.frame().map(Settled::new));
    }

    /// What the model does now, in a word or two.
    pub(crate) fn doing(&self) -> Cow<'static, str> {
        if self.heard.is_none() {
            // The model is done, and what it asked for is about to begin.
            return "Working".into();
        }
        if let Some(said) = self.reading.and_then(|reading| reading.says()) {
            return said.into();
        }
        let doing = match self.call.as_deref() {
            Some("apply_patch") => "Writing a change",
            Some("exec_command") => "Writing a command",
            // The others are a line at most.
            Some(_) => "Working",
            None if self.writes() => "Writing",
            None if self.thinks.is_some() => "Thinking",
            None => "Working",
        };
        doing.into()
    }

    /// For how long nothing has come, once that is worth a word. What a call holds is not told of as
    /// it comes, so while one is written that is not known.
    pub(crate) fn silent(&self, now: Instant) -> Option<Duration> {
        let heard = self.heard.filter(|_| self.call.is_none())?;
        Some(now.saturating_duration_since(heard)).filter(|quiet| *quiet >= SILENT)
    }

    /// Whether an answer is being written, which a message told now would cut off.
    pub(crate) fn writes(&self) -> bool {
        !self.answer.text().trim().is_empty()
    }

    /// The thought's latest rows, until something is written.
    pub(crate) fn peek(&self, width: usize, height: usize) -> Vec<Line> {
        match self.writes() {
            true => vec![],
            false => self.thought.live(width, height),
        }
    }

    /// The answer so far under its thought: at least its last `room` rows, where it has as many.
    pub(crate) fn rows(&self, width: usize, room: usize, open: bool) -> Vec<Line> {
        if !self.writes() {
            return vec![];
        }
        // From its end: the window has no room for more, and a long answer costs no more per frame.
        let mut parts = vec![self.answer.live(width)];
        let mut tall = parts[0].len();
        let mut settled = self.settled.iter().rev();
        while tall < room
            && let Some(block) = settled.next()
        {
            let rows = block.rows(width);
            tall += rows.len() + 1;
            parts.push(rows);
        }
        settled.for_each(Settled::out_of_sight);
        if tall < room && self.thought.says() {
            let took = self.took();
            let text = self.thought.text();
            parts.push(match open {
                true => thought::kept(text, took, width, true),
                false => vec![thought::growing(text, took, width)],
            });
        }
        let mut rows: Vec<Line> = vec![];
        for part in parts.into_iter().rev().filter(|part| !part.is_empty()) {
            if !rows.is_empty() {
                rows.push(Line::default());
            }
            rows.extend(part);
        }
        rows
    }

    /// How long the model thought, where it is over and long enough to say.
    pub(crate) fn took(&self) -> Option<Duration> {
        let (since, until) = self.thinks?;
        Some(until?.saturating_duration_since(since)).filter(|took| took.as_secs() > 0)
    }

    /// The bytes of the answer that the person has seen.
    pub(crate) fn seen(&self) -> usize {
        self.answer.shown()
    }

    /// The answer so far, where it says something.
    pub(crate) fn written(&self) -> Option<&str> {
        Some(self.answer.text().trim_end()).filter(|text| !text.is_empty())
    }
}

/// The start of an answer that never became whole. The person may have read it, so it stays, and
/// says that it is no part of the conversation.
pub(crate) fn cut_off(text: &str, width: usize) -> Vec<Line> {
    // Its last fence may have no end, and half a diagram is none.
    let mut rows = markdown::growing(&mend::mended(text), width);
    if !rows.is_empty() {
        rows.push(Line::default());
    }
    rows.push(Line::from(vec![
        Span::styled(style::STOPPED, style::waiting()),
        Span::styled("cut off · Skel will not remember this answer", style::dim()),
    ]));
    rows
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
