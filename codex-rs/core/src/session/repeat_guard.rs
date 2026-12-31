//! Stops a model that keeps making the same calls and gets the same results.
//!
//! Adapted from `src/guard.rs` of [Plank](https://github.com/aovestdipaperino/plank) at revision
//! 5b9497790f, under the MIT license. Its limits come from loops that it recorded. A warning alone
//! did not end them, nor did a refusal: a model that is told the same thing answers the same way,
//! so in the end the turn stops. Unlike Plank's, this guard also compares the results, and a call
//! counts only while the calls before it repeat as well. So a test that runs again after an edit,
//! or that says something else than another time or ID, is no repetition.
//!
//! It also stops a model that keeps sending wrong calls. Those can differ each time, so what is
//! counted is the steps in a row in which nothing ran because of one.

use std::collections::VecDeque;
use std::hash::BuildHasher;
use std::hash::BuildHasherDefault;
use std::hash::DefaultHasher;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::MutexGuard;
use std::sync::PoisonError;

use codex_features::Feature;
use codex_protocol::models::ResponseItem;
use regex_lite::Regex;

use crate::session::turn_context::TurnContext;
use crate::tools::context::ToolPayload;
use crate::tools::router::ToolCall;

/// The time on which the same calls with the same results get a warning.
const WARNED: usize = 3;
/// The time on which such a call is refused.
const REFUSED: usize = 6;
/// The most calls that are looked at as one round of a loop.
const LONGEST_ROUND: usize = 8;
/// The steps in a row that hold nothing but refused calls and end the turn.
const STEPS_REFUSED: usize = 3;
/// The steps with a refused call that end the turn when calls that do run lie between them.
const RELAPSES: usize = 4;
/// The steps in a row without a refused call after which the model has moved on.
const RECOVERED: usize = 2;
/// The steps in a row that end the turn when a wrong call kept each of them from running.
const STEPS_WRONG: usize = 8;

/// What the person is told when the turn is stopped.
pub(crate) const STOPPED: &str = "The model kept making the same calls and got the same results, \
     so this turn was stopped. Say what it should do instead, or ask it to go on.";

/// What the person is told when the turn is stopped after [`STEPS_WRONG`] steps.
pub(crate) const STOPPED_WRONG: &str = "For eight steps in a row the model made calls that could \
     not run, such as an unknown tool or wrong arguments, so this turn was stopped. Say what it \
     should do instead, or ask it to go on.";

/// What was called, and what came back.
#[derive(Clone, PartialEq, Eq)]
struct Made {
    call: String,
    result: u64,
}

/// The calls of one turn.
#[derive(Default)]
pub(super) struct RepeatGuard {
    /// The newest calls that got an answer, the oldest first. Refused ones are not among them.
    made: VecDeque<Made>,
    refused: usize,
    refused_steps: usize,
    relapses: usize,
    clean_steps: usize,
    wrong_steps: usize,
    /// The calls of the step that is running, and how many of them were refused.
    in_step: (usize, usize),
    /// The model was told in this turn that a call in its text did nothing.
    told_of_text: bool,
}

/// The guard of one turn, for the calls of a step. It is the same guard with a journal and
/// without one. Nothing is watched while `skel_repeat_guard` is off.
pub(crate) struct TurnGuard(Option<Arc<Mutex<RepeatGuard>>>);

/// A call that runs, until the guard is told its answer.
pub(crate) struct Watched {
    call: String,
    waits: bool,
}

impl TurnGuard {
    pub(crate) fn of(turn: &TurnContext) -> Self {
        let on = turn.config.features.enabled(Feature::SkelRepeatGuard);
        Self(on.then(|| {
            turn.extension_data
                .get_or_init(Mutex::<RepeatGuard>::default)
        }))
    }

    fn guard(&self) -> Option<MutexGuard<'_, RepeatGuard>> {
        let guard = self.0.as_ref()?;
        Some(guard.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Asks before `call` runs. `digest` is the same for the same tool with the same
    /// arguments. The answer is why the call is not run, or what [`Self::answered`] takes.
    pub(crate) fn asked(&self, call: &ToolCall, digest: &str) -> Result<Option<Watched>, String> {
        let Some(mut guard) = self.guard() else {
            return Ok(None);
        };
        if let Some(refusal) = guard.refuse(digest) {
            guard.in_step.0 += 1;
            guard.in_step.1 += 1;
            return Err(refusal);
        }
        Ok(Some(Watched {
            call: digest.to_owned(),
            waits: waits_for_something(call),
        }))
    }

    /// Notes what a call came back with, and returns a warning if this is a loop.
    pub(crate) fn answered(&self, watched: Option<Watched>, item: &ResponseItem) -> Option<String> {
        let (mut guard, watched) = self.guard().zip(watched)?;
        let failed = match item {
            ResponseItem::FunctionCallOutput { output, .. }
            | ResponseItem::CustomToolCallOutput { output, .. } => output.success == Some(false),
            _ => true,
        };
        // Waiting takes as many calls as it takes. A call that failed has not waited, whatever its
        // name, and one that was not run has failed. A command that ran has not, whatever its
        // exit code.
        if watched.waits && !failed {
            guard.waited();
            return None;
        }
        guard.in_step.0 += 1;
        guard.note(watched.call, item)
    }

    /// The tool that `answer` ends with a call of, written as text, the first time in a turn. A server
    /// that cannot read a model's own way of calling a tool passes it on as words, and the turn
    /// would end there with nothing done. The words are never run.
    pub(crate) fn wrote_a_call<'a>(
        &self,
        answer: &str,
        tools: impl Iterator<Item = &'a str>,
    ) -> Option<String> {
        let tool = call_in_text(answer, tools)?;
        let mut guard = self.guard()?;
        (!std::mem::replace(&mut guard.told_of_text, true)).then(|| tool.to_owned())
    }

    /// Ends a step, when each of its calls has its answer. Whether the turn has to stop.
    pub(crate) fn step_ended(&self) -> bool {
        let Some(mut guard) = self.guard() else {
            return false;
        };
        let (calls, refused) = std::mem::take(&mut guard.in_step);
        calls > 0 && guard.step(calls, refused)
    }

    /// Notes a step in which nothing ran because one of its calls was wrong. Whether the turn has
    /// to stop.
    pub(crate) fn wrong_step(&self) -> bool {
        self.guard().is_some_and(|mut guard| guard.wrong_step())
    }

    /// A call ran, or the model answered without one.
    pub(crate) fn went_on(&self) {
        if let Some(mut guard) = self.guard() {
            guard.wrong_steps = 0;
        }
    }
}

impl RepeatGuard {
    /// Why `call` is not run, if it would go on with a loop.
    pub(super) fn refuse(&mut self, call: &str) -> Option<String> {
        // Any call of the round, or the others would go on where one is refused.
        let goes_on = (1..=LONGEST_ROUND).any(|round| {
            self.rounds(round) >= REFUSED - 1
                && self
                    .made
                    .iter()
                    .rev()
                    .take(round)
                    .any(|own| own.call == call)
        });
        if !goes_on {
            return None;
        }
        self.refused += 1;
        // The number goes up, so that no two refusals are the same to the model.
        let refused = match self.refused {
            1 => "once".to_owned(),
            refused => format!("{refused} times"),
        };
        Some(format!(
            "not run: it was made {} times with the same result, and calls like it have been \
             refused {refused}. Do something else: use what the results say, or tell the user \
             what is in the way. After other work it runs again. {STEPS_REFUSED} steps in a row \
             with nothing but such calls end the turn.",
            REFUSED - 1
        ))
    }

    /// Notes what `call` came back with, and returns a warning if this is a loop.
    pub(super) fn note(&mut self, call: String, result: &ResponseItem) -> Option<String> {
        if self.made.len() == LONGEST_ROUND * REFUSED {
            self.made.pop_front();
        }
        self.made.push_back(Made {
            call,
            result: fingerprint(result),
        });
        let round = (1..=LONGEST_ROUND).find(|round| self.rounds(*round) >= WARNED)?;
        let times = self.rounds(round);
        let what = match round {
            1 => format!("This call was made {times} times in a row with the same result"),
            _ => format!("The last {round} calls were made {times} times with the same results"),
        };
        Some(format!(
            "[{what}, apart from times and IDs. Do not repeat it. Use what the results \
             say, try something else, or tell the user what is in the way. To wait for something, \
             run `sleep` with a number of seconds first. To run something several times on \
             purpose, put a loop in one command.]"
        ))
    }

    /// Time passed, so the same call can now say something else. A poll with its wait in a call
    /// of its own is like one with `sleep` in the command.
    pub(super) fn waited(&mut self) {
        self.made.clear();
    }

    /// Notes a step of `calls`, of which `refused` were refused here. Whether the turn has to stop.
    pub(super) fn step(&mut self, calls: usize, refused: usize) -> bool {
        if refused == 0 {
            self.refused_steps = 0;
            self.clean_steps += 1;
            if self.clean_steps >= RECOVERED {
                self.relapses = 0;
            }
            return false;
        }
        self.clean_steps = 0;
        self.relapses += 1;
        self.refused_steps = match refused == calls {
            true => self.refused_steps + 1,
            false => 0,
        };
        self.refused_steps >= STEPS_REFUSED || self.relapses >= RELAPSES
    }

    fn wrong_step(&mut self) -> bool {
        self.wrong_steps += 1;
        self.wrong_steps >= STEPS_WRONG
    }

    /// How many times the newest `round` calls were made one round after the other.
    fn rounds(&self, round: usize) -> usize {
        let newest = self.made.iter().rev();
        let same = newest
            .clone()
            .skip(round)
            .zip(newest)
            .take_while(|(older, newer)| older == newer)
            .count();
        match self.made.len() >= round {
            true => 1 + same / round,
            false => 0,
        }
    }
}

/// The one of `tools` that the end of `text` calls in one of the ways that models are trained to
/// write. An example in a code block, or one with words after it, is no call.
fn call_in_text<'a>(text: &str, tools: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    const WAYS: [(&str, &str); 7] = [
        ("<tool_call>", "</tool_call>"),
        ("<function=", "</function>"),
        ("<function_call>", "</function_call>"),
        ("<invoke name=", "</invoke>"),
        ("[TOOL_CALLS]", ""),
        ("<|tool_call|>", ""),
        ("<|tool_calls_section_begin|>", "<|tool_calls_section_end|>"),
    ];
    let text = text.trim_end();
    let (at, open, close) = WAYS
        .iter()
        .filter_map(|(open, close)| Some((text.find(open)?, *open, *close)))
        .min()?;
    // The block has to begin a line, and nothing may stand after its end but the end of another tag.
    let begins = text[..at].trim_end_matches([' ', '\t']);
    let starts_line = begins.is_empty() || begins.ends_with('\n');
    let in_code = text[..at].matches("```").count() % 2 == 1;
    let last = text
        .rfind(close)
        .map_or("", |end| &text[end + close.len()..]);
    let nothing_after = close.is_empty() || last.trim().is_empty() || last.trim().starts_with("</");
    if !starts_line || in_code || !nothing_after {
        return None;
    }
    let call = &text[at + open.len()..];
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let first = tools.filter_map(|tool| {
        let found = call.match_indices(tool).find(|(at, _)| {
            let before = call[..*at].chars().next_back();
            let after = call[at + tool.len()..].chars().next();
            !before.is_some_and(is_word) && !after.is_some_and(is_word)
        });
        Some((found?.0, tool))
    });
    first.min().map(|(_, tool)| tool)
}

/// Whether a call is there to wait for something.
fn waits_for_something(call: &ToolCall) -> bool {
    match &call.payload {
        ToolPayload::Function { arguments } => {
            call.tool_name.is_default_namespace() && waits(&call.tool_name.name, arguments)
        }
        _ => false,
    }
}

fn waits(tool: &str, arguments: &str) -> bool {
    match tool {
        "wait_command" | "write_stdin" => true,
        "exec_command" => {
            let arguments = serde_json::from_str::<serde_json::Value>(arguments);
            let command = arguments.as_ref().ok().and_then(|own| own["cmd"].as_str());
            command.is_some_and(sleeps)
        }
        _ => false,
    }
}

/// Whether a command line runs `sleep` with a number. The word alone can be anything, such as
/// what `grep` looks for.
fn sleeps(command: &str) -> bool {
    static SLEEPS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r#"(?m)(?:^|[;&|({`]|\b(?:do|then|else|if|elif|while|until|time)\s|\b(?:ba|da|z)?sh\s[^;&|'"]*-\w*c\s+['"])\s*sleep\s+\.?\d"#,
        )
        .ok()
    });
    SLEEPS
        .as_ref()
        .is_some_and(|sleeps| sleeps.is_match(command))
}

/// A result without what differs each time: how long things took, what time it was, and the IDs that a
/// program makes up. A day alone stays, since none passes between two calls, and so does a time
/// without seconds unless a date is before it: `12:34` can be the line and column of an error.
fn fingerprint(result: &ResponseItem) -> u64 {
    static DIFFERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(concat!(
            r"Chunk ID: \w+",
            // How long: 1m30s, and one number with its unit.
            r"|\b(?:\d+h)?(?:\d+m)?\d+(?:\.\d+)?s\b",
            r"|\b\d+(?:\.\d+)?\s?(?:ns|[µμu]s|ms|s|secs?|seconds?|m|mins?|minutes?)\b",
            // What time: after a date, with seconds, with AM or PM, and as in the name of a file.
            r"|\b\d{4}-\d\d-\d\d[T ]\d\d:\d\d(?::\d\d)?(?:[.,]\d+)?(?:Z|\s?[+-]\d\d:?\d\d)?",
            r"|\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +\d\d? +\d\d:\d\d(?::\d\d)?",
            r"|\b[0-2]?\d:[0-5]\d:[0-5]\d(?:[.,]\d+)?(?:Z|\s?[+-]\d\d:?\d\d)?",
            r"|\b[01]?\d:[0-5]\d\s?[AaPp][Mm]\b",
            r"|\b20\d\d(?:0[1-9]|1[0-2])(?:[0-2]\d|3[01])[T_-]?[0-2]\d[0-5]\d(?:[0-5]\d)?Z?\b",
            r"|\b1[789]\d{8}\.\d+",
            r#"|\b(?i:t|ts|time|timestamp|epoch|date|now|at)["']?\s*[:=]\s*["']?1[789]\d{8}(?:\d{3}){0,3}(?:\.\d+)?\b"#,
            // What is called an ID, however short. After `content_digest.rs` of IronClaw.
            r#"|\b(?i:(?:request|trace|correlation)[_-]?id|idempotency[_-]?key)["']?\s*[:=]\s*["']?[\w-]+"#,
            // Processes and threads, and the names of temporary files.
            r"|\b(?i:pid)\W{0,3}\d+|\bthread '[^']*' \(\d+\)",
            r"|/\.?tmp[._-]?[A-Za-z0-9_]{6,12}\b|\bpytest-\d+\b",
            r"|\b[0-9A-Fa-f]{8}-(?:[0-9A-Fa-f]{4}-){3}[0-9A-Fa-f]{12}\b",
        ))
        .ok()
    });
    let (ResponseItem::FunctionCallOutput { output, .. }
    | ResponseItem::CustomToolCallOutput { output, .. }) = result
    else {
        return 0;
    };
    let text = output.to_string();
    let text = match DIFFERS.as_ref() {
        Some(differs) => differs.replace_all(&text, ""),
        None => text.as_str().into(),
    };
    let word = |c: char| c.is_ascii_alphanumeric();
    let same: Vec<&str> = text
        .split_inclusive(|c| !word(c))
        .map(|own| match is_id(own.trim_end_matches(|c| !word(c))) {
            true => own.trim_start_matches(word),
            false => own,
        })
        .collect();
    BuildHasherDefault::<DefaultHasher>::default().hash_one(same.concat())
}

/// Whether a word of letters and digits was made up by a program: a hash or an address in hexadecimal, or
/// a long random name. A number is none, also with its unit or an exponent, as in `1048576b` and `12345e`.
fn is_id(word: &str) -> bool {
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let is_hex = |own: &str| own.bytes().all(|own| own.is_ascii_hexdigit());
    if let Some(address) = word.strip_prefix("0x") {
        // Shorter ones are places in a file, or sizes.
        return address.len() >= 9 && is_hex(address);
    }
    let number = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let is_number = word.len() - number.len() <= 1 && number.bytes().all(|own| own.is_ascii_digit());
    if is_number {
        return false;
    }
    (digits > 0 && word.len() >= 7 && is_hex(word)) || (digits >= 3 && word.len() >= 20)
}

#[cfg(test)]
#[path = "repeat_guard_tests.rs"]
mod tests;
