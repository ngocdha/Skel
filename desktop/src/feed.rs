//! What the engine says becomes the transcript that `session-view` draws.
//!
//! A transcript is fed the events of OpenCode's own protocol, which its model takes in memory, so
//! that the view knows what changed. Nothing here is sent anywhere.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::Path;

use opencode_kit::model::Message;
use opencode_kit::model::Part;
use opencode_kit::model::ToolStatus;
use opencode_kit::model::Transcript;
use serde_json::Value;
use serde_json::json;
use session_view::tools;
use session_view::turn_diff::TurnDiffFile;
use skel_events::Change;
use skel_events::Compacted;
use skel_events::Edit;
use skel_events::End;
use skel_events::Event;
use skel_events::Finish;
use skel_events::Piece;
use skel_events::Said;
use skel_events::Tool;
use skel_events::one_row;
use skel_events::printable;

/// The most of a running command's output that is drawn: its end, which is what one looks at.
const LIVE: usize = 64 << 10;

/// How long a command runs before the window says so, in milliseconds. Most are over by then, and a
/// row that comes and goes with each of them would only move the others.
const LONG: i64 = 800;

/// The most commands that ended in the background and are still told of.
const PAST: usize = 5;

/// The longest aside that fits a row of a narrow window.
const SHORT: usize = 48;

/// The most cards of files that stand open in one run of changes. `session-view` draws such a run as
/// a single row, so all of its open cards cost time in every frame, also those out of sight.
const OPEN: usize = 20;

/// The card of a changed file in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCard {
    /// The call that begins the run of changes it is in.
    pub first: String,
    pub file: String,
}

/// One session's transcript.
pub struct Feed {
    transcript: Transcript,
    /// Moves with every change.
    rev: u64,
    now: i64,
    ids: u64,
    /// The message that takes what the model writes, while it can.
    step: Option<Step>,
    calls: BTreeMap<String, Call>,
    /// The files that each patch of this turn changed, by its call.
    patched: HashMap<String, Vec<String>>,
    /// Cards that are to be folded.
    folds: Vec<FileCard>,
    /// Older context is being replaced.
    compacting: bool,
    /// The message that the turn began with, by which the view asks what the turn changed.
    from: Option<String>,
    /// What the turn that runs has changed.
    changed: Vec<Change>,
    /// The files among them that no step has named yet, by which the view knows that there are any.
    unnamed: Vec<String>,
    /// The files that each turn changed, by the message it began with.
    turns: BTreeMap<String, Box<[TurnDiffFile]>>,
    /// What each turn changed as the engine told it, by the message that ended it, with the message
    /// that it began with.
    made: BTreeMap<String, (String, Vec<Change>)>,
    /// The commands that ended in the background, the last one last.
    past: VecDeque<Running>,
    /// The seconds that a call took, where it was one or more.
    took: HashMap<String, u64>,
    /// The messages that hold an aside of Skel's own, which look like the model's.
    asides: HashSet<String>,
}

#[derive(Default)]
struct Step {
    id: String,
    texts: usize,
    thoughts: usize,
    /// The thought or answer being written.
    open: Option<Open>,
    /// Those of the response that comes now which are whole as far as the preview goes, in their
    /// order. The engine tells all of it once more, and each then takes the engine's words.
    previewed: VecDeque<Open>,
    /// It called a tool, so the next words are those of another response.
    called: bool,
}

struct Open {
    thought: bool,
    ordinal: usize,
    /// What is drawn of it.
    drawn: String,
    /// What the engine has of it; `None` while all of it is a preview.
    counted: Option<String>,
}

struct Call {
    /// When it began, in milliseconds since 1970.
    began: i64,
    /// Where it stands among the others.
    at: u64,
    step: String,
    tool: Tool,
    output: String,
    /// How many bytes were cut from its start.
    gone: usize,
    /// There is more than what is drawn.
    stale: bool,
    background: bool,
    /// What its command started and that will still run once the command itself has ended.
    left: Option<Tool>,
}

/// A command that runs in the background, or did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub id: String,
    pub what: String,
    /// When it began, in milliseconds since 1970.
    pub began: i64,
    /// Its command is over, and this is something that it started.
    pub behind: bool,
    /// The last line that it printed.
    pub last: String,
    /// How it ended and when, if it did.
    pub ended: Option<(String, i64)>,
}

/// What is kept of what a command printed.
#[derive(Debug, PartialEq, Eq)]
pub enum Printed<'a> {
    /// It runs. How many bytes it printed so far, and the end of them as they came.
    Runs(usize, &'a str),
    /// It is over, and the transcript has this.
    Over(Cow<'a, str>),
}

impl Feed {
    /// An empty transcript. No other one in this process may have the same `name`: the view keeps
    /// what it drew by it.
    pub fn new(name: &str) -> Self {
        Self {
            transcript: Transcript::new(name.into(), vec![]),
            rev: 1,
            now: 0,
            ids: 0,
            step: None,
            calls: BTreeMap::new(),
            patched: HashMap::new(),
            folds: vec![],
            compacting: false,
            from: None,
            changed: vec![],
            unnamed: vec![],
            made: BTreeMap::new(),
            took: HashMap::new(),
            past: VecDeque::new(),
            turns: BTreeMap::new(),
            asides: HashSet::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.transcript.session
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn is_empty(&self) -> bool {
        self.transcript.messages.is_empty()
    }

    /// The files that the turn which began with the message `from` changed, once it is over.
    pub fn turn_changes(&self, from: &str) -> Option<&[TurnDiffFile]> {
        self.turns.get(from).map(AsRef::as_ref)
    }

    /// The seconds that the call `id` took, if it took any.
    pub fn took(&self, id: &str) -> Option<u64> {
        self.took.get(id).copied()
    }

    /// What a turn did to the file that is called so in this row of its card, in its order.
    pub fn made(&self, row: &str, file: &str) -> Vec<Change> {
        let made = turn_of(row).and_then(|turn| self.made.get(turn));
        let made = made.map_or(&[][..], |(_, made)| made.as_slice());
        let own = history(made, file).into_iter();
        own.filter_map(|at| made.get(at).cloned()).collect()
    }

    /// That was undone, so the card of the turn does not have it any more.
    pub fn undone(&mut self, row: &str, file: &str) {
        let made = turn_of(row).and_then(|turn| self.made.get_mut(turn));
        let Some((from, made)) = made else { return };
        for at in history(made, file).into_iter().rev() {
            made.remove(at);
        }
        let left = files(made).to_string();
        if let Ok(left) = TurnDiffFile::parse_json_bytes(left.as_bytes()) {
            self.turns.insert(from.clone(), left);
            self.rev += 1;
        }
    }

    /// Whether this message is an aside of Skel's own, which looks like the model's words.
    pub fn is_aside(&self, message: &str) -> bool {
        self.asides.contains(message)
    }

    /// Whether the text at the place `nth` of this message is still being written. It can become
    /// another one until it is whole, or go.
    pub fn is_written(&self, message: &str, nth: usize) -> bool {
        let is = |own: &Open| !own.thought && own.ordinal == nth;
        let step = self.step.as_ref().filter(|step| step.id == message);
        step.is_some_and(|step| step.open.as_ref().is_some_and(is) || step.previewed.iter().any(is))
    }

    /// What was said in the session before it was resumed.
    pub fn earlier(&mut self, before: usize, said: &[Said], now: i64) {
        self.now = now;
        if before > 0 {
            let what = match before {
                1 => "1 earlier message is".to_owned(),
                more => format!("{more} earlier messages are"),
            };
            self.note(&format!("{what} saved but not shown here"));
        }
        for said in said {
            match said {
                Said::Person(text) => self.person(text),
                Said::Model(text) => {
                    self.words(false, text, true);
                    self.close();
                    self.end_step(None);
                }
            }
        }
        self.end_step(None);
    }

    /// Takes one event at `now`, in milliseconds since 1970. What a command prints is drawn with
    /// the next [`Self::settle`].
    pub fn take(&mut self, event: &Event, now: i64) {
        self.now = now;
        match event {
            Event::Preview(Piece::Sent) => {
                self.uncounted(false);
                if self.step.as_ref().is_some_and(|step| step.called) {
                    self.end_step(None);
                }
            }
            Event::Preview(Piece::Thinking(text)) => self.words(true, text, false),
            Event::Preview(Piece::Text(text)) => self.words(false, text, false),
            Event::Preview(Piece::Reading(_) | Piece::Call(_) | Piece::Over) => {}
            Event::Thinking(text) => self.words(true, text, true),
            Event::Text(text) => self.words(false, text, true),
            Event::Answer(text) => self.answer(text),
            Event::Started { id, tool } => self.started(id, tool),
            Event::Output { id, text } => {
                if let Some(call) = self.calls.get_mut(id) {
                    call.output.push_str(text);
                    call.stale = true;
                    if call.output.len() > 2 * LIVE {
                        let at = call.output.ceil_char_boundary(call.output.len() - LIVE);
                        call.output.drain(..at);
                        call.gone += at;
                    }
                }
            }
            Event::Background { id } => self.in_background(id),
            Event::LeftBehind { id, tool } => self.left_behind(id, tool),
            Event::Finished { id, finish } => self.finished(id, finish),
            Event::Heard(text) => {
                self.uncounted(true);
                self.close();
                self.end_step(None);
                self.person(text);
            }
            Event::Compacting => {
                self.close();
                self.end_step(None);
                let id = self.id("compaction");
                self.compacting = true;
                self.put(
                    "session.compaction.started",
                    json!({"inputID": id, "reason": "auto"}),
                );
            }
            Event::Compacted { how, summary } => self.compacted(*how, summary.as_deref()),
            Event::Retrying(retry) => {
                self.uncounted(false);
                let id = self.step();
                let error = json!({"message": printable(&retry.why)});
                let wait = i64::try_from(retry.wait_ms.unwrap_or_default());
                let at = self.now.saturating_add(wait.unwrap_or(i64::MAX));
                let attempt = retry.attempt.unwrap_or(1);
                self.put(
                    "session.retry.scheduled",
                    json!({"assistantMessageID": id, "attempt": attempt, "at": at, "error": error}),
                );
            }
            Event::Note(text) => self.note(text),
            Event::Warning(text) => self.note(text),
            Event::Refused { why, .. } => self.note(why),
            Event::TurnEnded { end, .. } => self.ended(*end),
            // The window shows these around the transcript. A failure comes by `Self::failed`.
            Event::TurnStarted
            | Event::CompactStarted
            | Event::Usage(_)
            | Event::Parts(_)
            | Event::Limits(_)
            | Event::Ask(_)
            | Event::Withdrawn { .. }
            | Event::Effort(_)
            | Event::Permissions(_)
            | Event::Skills(_)
            | Event::Compared(_)
            | Event::Sessions(_)
            | Event::Error { .. }
            | Event::Quit => {}
        }
    }

    /// Draws what running commands printed since the last time. Once a frame is enough, and each
    /// time costs all of the output that is kept.
    pub fn settle(&mut self) {
        let stale: Vec<_> = self
            .calls
            .iter_mut()
            .filter(|(_, call)| call.stale && !call.background)
            .map(|(id, call)| {
                call.stale = false;
                (id.clone(), call.step.clone(), call.printed())
            })
            .collect();
        for (id, step, output) in stale {
            let metadata = json!({"output": output});
            self.put(
                "session.tool.progress",
                json!({"assistantMessageID": step, "id": id, "metadata": metadata}),
            );
        }
    }

    /// The commands that go on in the background, in the order they began.
    pub fn background(&self) -> Vec<Running> {
        let runs = |call: &Call| call.background || call.left.is_some();
        let mut running: Vec<_> = self.calls.iter().filter(|(_, call)| runs(call)).collect();
        running.sort_by_key(|(_, call)| call.at);
        let running = running.into_iter();
        running.map(|(id, call)| call.told_as(id)).collect()
    }

    /// Those that ended there not long ago, the last one first.
    pub fn past(&self) -> impl Iterator<Item = &Running> {
        self.past.iter().rev()
    }

    /// The commands that the turn waits for, in the order they began.
    pub fn awaited(&self) -> Vec<Running> {
        let runs = |call: &Call| {
            !call.background && call.left.is_none() && matches!(call.tool, Tool::Run { .. })
        };
        let mut all: Vec<_> = self.calls.iter().filter(|(_, call)| runs(call)).collect();
        all.sort_by_key(|(_, call)| call.at);
        all.into_iter().map(|(id, call)| call.told_as(id)).collect()
    }

    /// Keeps how a command in the background ended.
    fn passed(&mut self, id: &str, call: &Call, finish: &Finish) {
        let how = match finish {
            Finish::Ran { code: 0, .. } | Finish::Ended => "ended".to_owned(),
            Finish::Ran { code, .. } => format!("ended with exit {code}"),
            Finish::Stopped(_) => "stopped".to_owned(),
            _ => return,
        };
        let ended = Some((how, self.now));
        let own = call.told_as(id);
        self.past.retain(|own| own.id != id);
        self.past.push_back(Running { ended, ..own });
        if self.past.len() > PAST {
            self.past.pop_front();
        }
    }

    /// The command that the turn waits for, if it takes long: what it is, and the last line that it
    /// printed. Its step is folded, and this is all that is seen of it until it ends.
    pub fn waits_for(&self, now: i64) -> Option<(String, String)> {
        let call = self.newest()?;
        (now - call.began >= LONG).then(|| (told(&call.tool), call.last_line()))
    }

    /// In how many milliseconds [`Self::waits_for`] has something new to say by itself.
    pub fn long_in(&self, now: i64) -> Option<i64> {
        let left = LONG - (now - self.newest()?.began);
        (left > 0).then_some(left)
    }

    fn newest(&self) -> Option<&Call> {
        let runs = |call: &&Call| !call.background && call.left.is_none();
        let commands = self.calls.values().filter(runs);
        commands.max_by_key(|call| call.at)
    }

    /// What a call does that has not ended.
    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.calls.get(id).map(|call| &call.tool)
    }

    /// What the call `id` printed.
    pub fn printed_by(&self, id: &str) -> Option<Printed<'_>> {
        // One without a step is what a command left behind. Its own end was told long ago.
        let runs = self.calls.get(id).filter(|call| !call.step.is_empty());
        if let Some(call) = runs {
            let count = call.gone + call.output.len();
            return Some(Printed::Runs(count, &call.output));
        }
        let call = self.told_calls().find(|call| call.id == id)?;
        Some(Printed::Over(tools::output(&call)))
    }

    /// How the command of the call `id` ended, where that says anything.
    pub fn how(&self, id: &str) -> Option<String> {
        let call = self.told_calls().find(|call| call.id == id)?;
        let own = call.summary();
        match own.exit() {
            _ if own.interrupted => Some("stopped".into()),
            code => code.map(|code| format!("exit {code}")),
        }
    }

    /// The commands, with those that are over. The newest is the first.
    pub fn commands(&self) -> impl Iterator<Item = (&str, &str)> {
        let calls = self.told_calls();
        calls.filter_map(|call| Some((call.id, call.summary().command()?)))
    }

    /// The calls in the transcript, the newest first.
    fn told_calls(&self) -> impl Iterator<Item = tools::Call<'_>> {
        let messages = self.transcript.messages.iter().rev();
        let parts = messages.filter_map(|message| match message {
            Message::Assistant(own) => Some(own.parts.iter().rev()),
            _ => None,
        });
        parts.flatten().filter_map(|part| match part {
            Part::Tool(own) => Some(tools::Call::from_payload(
                &own.id,
                &own.name,
                &own.status,
                &own.payload,
            )),
            _ => None,
        })
    }

    /// A failure in the person's words.
    pub fn failed(&mut self, text: &str, now: i64) {
        self.now = now;
        self.uncounted(true);
        self.close();
        self.end_step(Some(
            json!({"type": "skel.failed", "message": printable(text)}),
        ));
    }

    /// The engine is gone. What it had not said to be over never will be.
    pub fn lost(&mut self, now: i64) {
        self.now = now;
        self.ended(End::Stopped);
        for (id, call) in std::mem::take(&mut self.calls) {
            if !call.step.is_empty() {
                let metadata = json!({"interrupted": true, "status": "killed"});
                self.result(&call.step, &id, metadata, &call.printed());
            }
        }
    }

    fn id(&mut self, kind: &str) -> String {
        self.ids += 1;
        // The view sorts nothing by these, but a reader of a dump should be able to.
        format!("{kind}_{:06}", self.ids)
    }

    fn put(&mut self, kind: &str, mut event: Value) {
        event["sessionID"] = self.transcript.session.as_str().into();
        if self.transcript.apply_from(kind, &event, self.now).is_some() {
            self.rev += 1;
        }
    }

    fn person(&mut self, text: &str) {
        let id = self.id("message");
        // What is said to a turn that runs belongs to that turn.
        self.from.get_or_insert_with(|| id.clone());
        let created = self.now;
        self.put(
            "session.user.message",
            json!({"messageID": id, "text": shown(text), "time": {"created": created}}),
        );
    }

    /// An aside of Skel's own. The view cuts a long one off, so such a one is told as a quote,
    /// which wraps, and says whose words it has: the model's look the same.
    fn note(&mut self, text: &str) {
        let text = text.trim();
        if text.chars().count() > SHORT || text.contains('\n') {
            self.close();
            self.end_step(None);
            let mut quote = String::from("> **Skel** · ");
            for (at, line) in text.lines().enumerate() {
                quote.push_str(if at == 0 { "" } else { "> " });
                quote.push_str(&as_written(line));
                quote.push('\n');
            }
            self.words(false, &quote, true);
            self.close();
            self.asides
                .extend(self.step.as_ref().map(|own| own.id.clone()));
            self.end_step(None);
            return;
        }
        let id = self.id("note");
        self.put(
            "session.synthetic",
            json!({"eventID": id, "description": printable(text)}),
        );
    }

    /// The step that takes what comes now, a new one if there is none.
    fn step(&mut self) -> String {
        if let Some(step) = &self.step {
            return step.id.clone();
        }
        let id = self.id("step");
        let started = self.now;
        self.put(
            "session.step.started",
            json!({"assistantMessageID": id, "started": started}),
        );
        self.step = Some(Step {
            id: id.clone(),
            ..Step::default()
        });
        id
    }

    fn end_step(&mut self, error: Option<Value>) {
        if error.is_some() {
            self.step();
        }
        let Some(step) = self.step.take() else {
            return;
        };
        let (kind, mut event) = match error {
            None => ("session.step.ended", json!({})),
            Some(error) => ("session.step.failed", json!({"error": error})),
        };
        event["assistantMessageID"] = step.id.into();
        let files = std::mem::take(&mut self.unnamed);
        if !files.is_empty() {
            event["files"] = files.into();
        }
        self.put(kind, event);
    }

    /// More of a thought or an answer: `counts` once the engine has it, and before that a preview.
    fn words(&mut self, thought: bool, text: &str, counts: bool) {
        if self.step.as_ref().is_some_and(|step| step.called) {
            self.close();
            self.end_step(None);
        }
        self.step();
        let goes_on = self
            .open()
            .is_some_and(|open| open.thought == thought && open.counted.is_some() == counts);
        if !goes_on {
            self.close();
            // The first counted words are those of the first that was previewed, and so on.
            let adopted = counts && self.adopt(thought);
            if !adopted {
                self.begin(thought, counts);
            }
        }
        let Some(open) = self.open() else { return };
        if let Some(counted) = &mut open.counted {
            counted.push_str(text);
            // The preview showed it already, and its end puts the engine's own words there.
            if !open.drawn.is_empty() && open.drawn.starts_with(counted.as_str()) {
                return;
            }
        }
        self.draw(text);
    }

    /// Begins a thought or an answer.
    fn begin(&mut self, thought: bool, counts: bool) {
        let Some(step) = &mut self.step else { return };
        let of_kind = if thought {
            &mut step.thoughts
        } else {
            &mut step.texts
        };
        let ordinal = *of_kind;
        *of_kind += 1;
        step.open = Some(Open {
            thought,
            ordinal,
            drawn: String::new(),
            counted: counts.then(String::new),
        });
        let id = step.id.clone();
        self.put(
            &format!("session.{}.started", kind(thought)),
            json!({"assistantMessageID": id, "ordinal": ordinal}),
        );
    }

    /// Goes on with the next one that was previewed, which the engine tells now. Where the engine
    /// tells something else, the preview was wrong, and all of it goes.
    fn adopt(&mut self, thought: bool) -> bool {
        let Some(step) = &mut self.step else {
            return false;
        };
        if step
            .previewed
            .front()
            .is_none_or(|next| next.thought != thought)
        {
            self.forget_previews();
            return false;
        }
        let mut next = step.previewed.pop_front();
        if let Some(next) = &mut next {
            next.counted = Some(String::new());
        }
        step.open = next;
        true
    }

    fn draw(&mut self, text: &str) {
        let Some(step) = &mut self.step else { return };
        let Some(open) = &mut step.open else { return };
        let had = open.drawn.len();
        match &open.counted {
            // Only what the preview has not shown.
            Some(counted) if counted.starts_with(open.drawn.as_str()) => {
                open.drawn.clone_from(counted);
            }
            Some(_) if had > 0 => return,
            _ => open.drawn.push_str(text),
        }
        let delta = shown(&open.drawn[had..]);
        let event = json!({
            "assistantMessageID": step.id, "ordinal": open.ordinal, "delta": delta,
        });
        let name = format!("session.{}.delta", kind(open.thought));
        self.put(&name, event);
    }

    fn open(&mut self) -> Option<&mut Open> {
        self.step.as_mut()?.open.as_mut()
    }

    /// The answer, whole.
    fn answer(&mut self, text: &str) {
        let counts = self
            .open()
            .is_some_and(|open| !open.thought && open.counted.is_some());
        if !counts {
            self.words(false, "", true);
        }
        if let Some(open) = self.open() {
            open.counted = Some(text.into());
        }
        self.close();
    }

    /// The thought or answer being written is over.
    fn close(&mut self) {
        let Some(step) = &mut self.step else { return };
        let Some(open) = step.open.take() else { return };
        let words = open.counted.as_ref().unwrap_or(&open.drawn);
        // Without its words the view would take them for none.
        let event = json!({
            "assistantMessageID": step.id, "ordinal": open.ordinal, "text": shown(words),
        });
        let name = format!("session.{}.ended", kind(open.thought));
        if open.counted.is_none() {
            step.previewed.push_back(open);
        }
        self.put(&name, event);
    }

    /// A preview that the engine never counted is over. What the person could read of an answer
    /// stays if it is `kept`, and says that it is no part of the conversation.
    fn uncounted(&mut self, kept: bool) {
        if self.open().is_some_and(|open| open.counted.is_none()) {
            self.close();
        }
        let Some(step) = &mut self.step else { return };
        let read = |own: &Open| !own.thought && !own.drawn.trim().is_empty();
        if kept && step.previewed.iter().any(read) {
            step.previewed.clear();
            self.note("Cut off · Skel won't remember this answer");
            return;
        }
        self.forget_previews();
    }

    /// Takes out again what was only previewed.
    fn forget_previews(&mut self) {
        let Some(step) = &mut self.step else { return };
        // From the last, so that the ones before it keep their numbers.
        while let Some(own) = step.previewed.pop_back() {
            let of_kind = if own.thought {
                &mut step.thoughts
            } else {
                &mut step.texts
            };
            *of_kind = own.ordinal;
            let mut last = self.transcript.messages.iter_mut().rev();
            let message = last.find(|message| message.id() == step.id);
            if let Some(Message::Assistant(message)) = message {
                let mut seen = 0;
                message.parts.retain(|part| {
                    let same = match part {
                        Part::Text { .. } => !own.thought,
                        Part::Reasoning { .. } => own.thought,
                        Part::Tool(_) => false,
                    };
                    seen += usize::from(same);
                    !(same && seen == own.ordinal + 1)
                });
                self.transcript.bump_structural_rev();
                self.rev += 1;
            }
        }
    }

    fn started(&mut self, id: &str, tool: &Tool) {
        self.uncounted(false);
        self.close();
        // A call known by its name first may say more of itself later.
        let step = match self.calls.get(id) {
            Some(call) => call.step.clone(),
            None => self.step(),
        };
        if let Some(own) = &mut self.step {
            own.called = true;
        }
        let (name, input) = named(tool);
        self.put(
            "session.tool.called",
            json!({"assistantMessageID": step, "id": id, "name": name, "input": input}),
        );
        // The view tells a change as made as soon as it has its lines, so they come at its end.
        self.ids += 1;
        let call = Call {
            began: self.now,
            at: self.ids,
            step,
            tool: tool.clone(),
            output: String::new(),
            gone: 0,
            stale: false,
            background: false,
            left: None,
        };
        self.calls.insert(id.into(), call);
    }

    fn in_background(&mut self, id: &str) {
        let Some(call) = self.calls.get_mut(id).filter(|call| !call.background) else {
            return;
        };
        call.background = true;
        let (step, printed) = (call.step.clone(), call.printed());
        let said = match printed.trim().is_empty() {
            true => "keeps running in the background".into(),
            false => format!("{}\nkeeps running in the background", printed.trim_end()),
        };
        self.result(&step, id, json!({"status": "completed"}), &said);
    }

    fn left_behind(&mut self, id: &str, tool: &Tool) {
        if let Some(call) = self.calls.get_mut(id) {
            // Its own end is yet to come, and says how the command went.
            call.left = Some(tool.clone());
            return;
        }
        self.ids += 1;
        let behind = Call::behind(self.now, self.ids, tool.clone());
        self.calls.insert(id.into(), behind);
    }

    fn finished(&mut self, id: &str, finish: &Finish) {
        let Some(mut call) = self.calls.remove(id) else {
            return;
        };
        let step = call.step.clone();
        if call.background && call.left.is_none() {
            self.passed(id, &call, finish);
        }
        if let Some(tool) = call.left.take() {
            let behind = Call::behind(call.began, call.at, tool);
            self.calls.insert(id.into(), behind);
        } else if step.is_empty() {
            // The command's own end was drawn long ago.
            return;
        }
        let failed = failure(&call.tool, finish);
        let took = match (&call.tool, finish) {
            (_, Finish::Ran { millis, .. }) => millis / 1000,
            (Tool::Other { .. }, Finish::Done(_)) => {
                u64::try_from(self.now - call.began).unwrap_or_default() / 1000
            }
            _ => 0,
        };
        if took > 0 {
            self.took.insert(id.into(), took);
        }
        match finish {
            Finish::Ran { code, output, .. } => {
                let metadata = json!({"exit": code, "status": "exited"});
                self.result(&step, id, metadata, &printed(output));
            }
            Finish::Stopped(output) => {
                let output = match output.is_empty() {
                    true => call.printed(),
                    false => printed(output),
                };
                let metadata = json!({"interrupted": true, "status": "killed"});
                self.result(&step, id, metadata, &output);
            }
            Finish::Ended => {
                let output = call.printed();
                self.result(&step, id, json!({"status": "exited"}), &output);
            }
            Finish::Read(what) | Finish::Done(what) => {
                let what = printed(what);
                // With this a file that was read has a row of its own, where it can be opened. The
                // view puts others in one line.
                let metadata = match &call.tool {
                    Tool::Read { .. } => json!({"loaded": [what]}),
                    _ => json!({}),
                };
                self.result(&step, id, metadata, &what);
            }
            Finish::Patched => {
                let Tool::Patch { changes } = &call.tool else {
                    return self.result(&step, id, json!({}), "");
                };
                let files = files(changes);
                let drawn = files.as_array().into_iter().flatten();
                let drawn = drawn.filter_map(|own| own["file"].as_str().map(str::to_owned));
                self.patched.insert(id.into(), drawn.collect());
                self.result(&step, id, json!({"files": files}), "");
                self.fold(id);
                self.changed.extend(changes.iter().cloned());
                let names = changes.iter().map(|own| {
                    let path = own.moved_to.as_ref().unwrap_or(&own.path);
                    printable(&path.to_string_lossy())
                });
                self.unnamed.extend(names);
                for change in changes {
                    if let Some(note) = undrawn(change) {
                        self.note(&note);
                    }
                }
            }
            Finish::Failed(why) => self.refused(&step, id, why),
            Finish::Declined(why) => {
                let why = why.as_deref().map(|why| format!(": {why}"));
                self.refused(
                    &step,
                    id,
                    &format!("you said no{}", why.unwrap_or_default()),
                );
            }
        }
        // Steps are folded together, and there one that failed looks like the others.
        if let Some(failed) = failed {
            self.note(&failed);
        }
    }

    /// The cards that are to be folded since the last time.
    pub fn folds(&mut self) -> Vec<FileCard> {
        std::mem::take(&mut self.folds)
    }

    /// Has the cards of the patch `id` folded, if its run of changes has too many with them. A file
    /// that the run changed before has its card already, which stays as it is.
    fn fold(&mut self, id: &str) {
        let run = self.run(id);
        let (Some(first), Some(own)) = (run.last(), self.patched.get(id)) else {
            return;
        };
        let before = run.iter().skip(1).filter_map(|id| self.patched.get(*id));
        let mut cards: HashSet<_> = before.flatten().collect();
        let had = cards.len();
        let new: Vec<_> = own.iter().filter(|file| cards.insert(file)).collect();
        if had + new.len() > OPEN {
            let new = new.into_iter().map(|file| FileCard {
                first: (*first).to_owned(),
                file: file.clone(),
            });
            let new: Vec<_> = new.collect();
            self.folds.extend(new);
        }
    }

    /// The patch `id` and those right before it, the newest first. The view draws them together:
    /// only something else between them, or one that failed, parts them.
    fn run(&self, id: &str) -> Vec<&str> {
        let messages = self.transcript.messages.iter().rev();
        let parts = messages.flat_map(|message| match message {
            Message::Assistant(own) => own.parts.iter().rev().map(Some).collect(),
            _ => vec![None],
        });
        let patches = parts.map(|part| match part {
            Some(Part::Tool(tool))
                if &*tool.name == "apply_patch" && tool.status != ToolStatus::Error =>
            {
                Some(&*tool.id)
            }
            _ => None,
        });
        let from = patches.skip_while(|own| *own != Some(id));
        from.map_while(|own| own).collect()
    }

    fn result(&mut self, step: &str, id: &str, metadata: Value, output: &str) {
        let content = match output.is_empty() {
            true => json!([]),
            false => json!([{"type": "text", "text": output}]),
        };
        self.put(
            "session.tool.success",
            json!({
                "assistantMessageID": step, "id": id, "metadata": metadata, "content": content,
            }),
        );
    }

    fn refused(&mut self, step: &str, id: &str, why: &str) {
        let error = json!({"message": unmistaken(&printed(why))});
        self.put(
            "session.tool.failed",
            json!({"assistantMessageID": step, "id": id, "error": error}),
        );
    }

    fn compacted(&mut self, how: Compacted, summary: Option<&str>) {
        self.compacting = false;
        let what = match how {
            Compacted::Checkpoint => "The model's own summary replaced the older conversation.",
            Compacted::Summary => "A summary replaced the older conversation.",
            Compacted::Masked => "Older command output was left out.",
            Compacted::Shortened => "The newest command output was shortened.",
        };
        let text = match summary {
            Some(summary) => format!("{what}\n\n{}", shown(summary)),
            None => what.into(),
        };
        self.put(
            "session.compaction.ended",
            json!({"text": text, "reason": "auto"}),
        );
    }

    fn ended(&mut self, end: End) {
        self.uncounted(end != End::Done);
        self.close();
        if std::mem::take(&mut self.compacting) {
            let error = json!({"type": "aborted", "message": "Stopped"});
            self.put("session.compaction.failed", json!({"error": error}));
        }
        // A call that the turn's end cut off never says how it ended.
        let calls = std::mem::take(&mut self.calls).into_iter();
        let (background, cut): (BTreeMap<_, _>, BTreeMap<_, _>) =
            calls.partition(|(_, call)| call.background || call.left.is_some());
        self.calls = background;
        for (id, call) in cut {
            let output = call.printed();
            let metadata = json!({"interrupted": true, "status": "killed"});
            self.result(&call.step, &id, metadata, &output);
        }
        self.patched.clear();
        // A change that was told after its step was over.
        if !self.unnamed.is_empty() {
            self.step();
        }
        // The view draws the card of the changed files when it hears of the turn's end.
        let changed = std::mem::take(&mut self.changed);
        let id = self.id("end");
        if let Some(from) = self.from.take()
            && !changed.is_empty()
        {
            let files = files(&changed).to_string();
            if let Ok(files) = TurnDiffFile::parse_json_bytes(files.as_bytes()) {
                self.turns.insert(from.clone(), files);
            }
            self.made.insert(id.clone(), (from, changed));
        }
        match end {
            End::Done => {
                self.end_step(None);
                self.put("session.execution.succeeded", json!({"eventID": id}));
            }
            End::Stopped => {
                // The view says that a turn was stopped where its last step does.
                self.end_step(Some(json!({"type": "aborted", "message": "Stopped"})));
                self.put("session.execution.interrupted", json!({"eventID": id}));
            }
            End::Failed => {
                self.end_step(None);
                let error = json!({"type": "skel.failed", "message": "The turn failed"});
                self.put(
                    "session.execution.failed",
                    json!({"eventID": id, "error": error}),
                );
            }
        }
    }
}

impl Call {
    /// What a command that ended left running, which has no place of its own in the transcript.
    fn behind(began: i64, at: u64, tool: Tool) -> Self {
        Self {
            began,
            at,
            step: String::new(),
            tool,
            output: String::new(),
            gone: 0,
            stale: false,
            background: true,
            left: None,
        }
    }

    fn told_as(&self, id: &str) -> Running {
        Running {
            id: id.to_owned(),
            what: told(&self.tool),
            began: self.began,
            behind: self.step.is_empty(),
            last: self.last_line(),
            ended: None,
        }
    }

    /// The last line that it printed and that says anything.
    fn last_line(&self) -> String {
        let last = self.output.rsplit(['\n', '\r']);
        let mut last = last.map(|line| skel_events::one_row(uncoloured(line).trim()));
        last.find(|line| !line.is_empty()).unwrap_or_default()
    }

    fn printed(&self) -> String {
        let cut = if self.gone > 0 { "…\n" } else { "" };
        format!("{cut}{}", printed(&self.output))
    }
}

fn kind(thought: bool) -> &'static str {
    if thought { "reasoning" } else { "text" }
}

/// What a call does, on one row.
pub fn told(tool: &Tool) -> String {
    let one = |text: &str| skel_events::one_row(text.trim());
    match tool {
        Tool::Run { command } => one(command),
        Tool::Read { path, .. } => format!("Read {}", one(path)),
        Tool::Patch { changes } => {
            let first = changes.first().map(|own| one(&own.path.to_string_lossy()));
            let first = first.unwrap_or_default();
            match changes.len() {
                0 | 1 => format!("Edit {first}"),
                files => format!("Edit {first} and {} more", files - 1),
            }
        }
        Tool::Other { name, .. } => one(name),
    }
}

/// What is said of a call that did not do what it was for, on a row of its own. A stop is no failure,
/// and what the person refused they know.
fn failure(tool: &Tool, finish: &Finish) -> Option<String> {
    let how = match finish {
        Finish::Ran { code, .. } if *code != 0 => format!("exit {code}"),
        Finish::Failed(_) => "failed".into(),
        _ => return None,
    };
    let what = told(tool);
    let room = SHORT - how.chars().count() - 3;
    let what = match what.chars().count() > room {
        true => what.chars().take(room - 1).chain(['…']).collect(),
        false => what,
    };
    Some(format!("{what} · {how}"))
}

/// The name that the view draws this call by, and what it is asked for.
fn named(tool: &Tool) -> (String, Value) {
    match tool {
        Tool::Run { command } => ("shell".into(), json!({"command": printable(command)})),
        Tool::Read {
            path,
            offset,
            limit,
        } => {
            let mut input = json!({"filePath": printable(path)});
            for (name, value) in [("offset", offset), ("limit", limit)] {
                if let Some(value) = value {
                    input[name] = (*value).into();
                }
            }
            ("read".into(), input)
        }
        Tool::Patch { .. } => ("apply_patch".into(), json!({})),
        // The view has pictures and forms of its own for some names, and shows of no other what it
        // returned. So these are drawn as commands, each behind a mark that no command begins
        // with: a wait returns what a server printed, and the model goes by that.
        Tool::Other { name, detail } => {
            let said = format!("# {} {}", one_row(name), printable(detail));
            ("shell".into(), json!({"command": said.trim_end()}))
        }
    }
}

/// Text that is not Markdown, for a place that takes it for that.
fn as_written(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for own in text.chars() {
        if own.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(own);
    }
    out
}

/// Text from the model or the person, which the view draws as Markdown. Its own bidi marks and
/// controls are drawn as numbers, as in the terminal.
fn shown(text: &str) -> String {
    printable(text)
}

/// A program's output. The view draws its colours, so only what comes with those is kept.
fn printed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&plain(&rest[..at]));
        let after = &rest[at..];
        match colour(after) {
            Some(end) => {
                out.push_str(&after[..end]);
                rest = &after[end..];
            }
            None => {
                out.push_str("\\u{1b}");
                rest = &after[1..];
            }
        }
    }
    out.push_str(&plain(rest));
    out
}

/// Lines as a terminal leaves them: one that was drawn again with carriage returns is its end.
fn plain(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines = text.split('\n').map(|line| {
        let line = line.trim_end_matches('\r');
        printable(line.rsplit('\r').next().unwrap_or_default())
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// A line of a program's output without its colours.
fn uncoloured(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\x1b') {
        out.push_str(&rest[..at]);
        // Any other code is shown as what it is.
        let after = &rest[at..];
        let end = colour(after).unwrap_or_else(|| {
            out.push('\x1b');
            1
        });
        rest = &after[end..];
    }
    out + rest
}

/// Where the colour code that `text` begins with ends.
fn colour(text: &str) -> Option<usize> {
    let codes = text.strip_prefix("\x1b[")?;
    let end = codes.find(|c: char| !matches!(c, '0'..='9' | ';' | ':'))?;
    codes[end..].starts_with('m').then_some(2 + end + 1)
}

/// The view takes a tool's failure with these words in it for a stop, and hides what it says. Here
/// a stop is told apart, so a word joiner that nobody sees keeps the failure in view.
fn unmistaken(why: &str) -> String {
    let mut out = why.to_owned();
    for word in ["abort", "interrupt"] {
        let mut from = 0;
        while let Some(at) = out[from..].to_ascii_lowercase().find(word) {
            let at = from + at + 2;
            out.insert(at, '\u{2060}');
            from = at;
        }
    }
    out
}

/// The turn that a row of a card is about, as `session-view` names such rows: the first one of a turn
/// by the turn alone, and the others with their number.
fn turn_of(row: &str) -> Option<&str> {
    match row.strip_prefix("file-turn-diff-") {
        Some(own) => own.rsplit_once('-').map(|(turn, _)| turn),
        None => row.strip_prefix("tool-turn-diff-"),
    }
}

/// The places of the changes that made the file that is called so at their end, in their order.
fn history(made: &[Change], file: &str) -> Vec<usize> {
    let called = |path: &Path| printable(&path.to_string_lossy());
    let mut name = file.to_owned();
    let mut own = vec![];
    for (at, change) in made.iter().enumerate().rev() {
        let before = called(&change.path);
        if change
            .moved_to
            .as_deref()
            .map_or_else(|| before.clone(), called)
            == name
        {
            own.push(at);
            name = before;
        } else if before == name {
            // The file that had this name then has another one now.
            break;
        }
    }
    own.reverse();
    own
}

/// The changes as the view takes them, each of which has lines to draw.
pub fn files(changes: &[Change]) -> Value {
    let files = changes.iter().filter_map(|change| {
        let lines = |sign: char, text: &str| -> String {
            text.lines().map(|line| format!("{sign}{line}\n")).collect()
        };
        let (status, patch) = match &change.edit {
            Edit::Added(text) => {
                let count = text.lines().count();
                (
                    "added",
                    format!("@@ -0,0 +1,{count} @@\n{}", lines('+', text)),
                )
            }
            Edit::Removed(text) => {
                let count = text.lines().count();
                (
                    "deleted",
                    format!("@@ -1,{count} +0,0 @@\n{}", lines('-', text)),
                )
            }
            Edit::Changed(diff) => ("modified", diff.clone()),
        };
        let (additions, deletions) = counts(&change.edit);
        let path = change.moved_to.as_ref().unwrap_or(&change.path);
        (additions + deletions > 0).then(|| {
            json!({
                "file": printable(&path.to_string_lossy()),
                "status": status,
                "additions": additions,
                "deletions": deletions,
                "patch": printable(&patch),
            })
        })
    });
    files.collect()
}

/// The lines that an edit adds and takes away.
pub fn counts(edit: &Edit) -> (usize, usize) {
    match edit {
        Edit::Added(text) => (text.lines().count(), 0),
        Edit::Removed(text) => (0, text.lines().count()),
        Edit::Changed(diff) => {
            let hunks = diff.find("@@").map_or(diff.as_str(), |at| &diff[at..]);
            let of = |sign| hunks.lines().filter(|line| line.starts_with(sign)).count();
            (of('+'), of('-'))
        }
    }
}

/// What the view has no picture of in a change that was made: a move, and a file without lines.
fn undrawn(change: &Change) -> Option<String> {
    let name = |path: &Path| path.to_string_lossy().into_owned();
    if let Some(moved) = &change.moved_to {
        return Some(format!("Moved {} to {}", name(&change.path), name(moved)));
    }
    match (&change.edit, counts(&change.edit)) {
        (Edit::Added(_), (0, 0)) => Some(format!("Added {}, which is empty", name(&change.path))),
        (Edit::Removed(_), (0, 0)) => {
            Some(format!("Deleted {}, which was empty", name(&change.path)))
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "feed_tests.rs"]
mod tests;
