//! One Claude Code process serving as a streaming model.
//!
//! Skel keeps the turn loop, tools, approvals and history. Its tools are offered
//! over the process's own stdin and stdout, and each call Claude Code makes stays
//! open until Skel's next request brings the result. `flow.rs` decides, and this
//! file runs the process. Adapted from the Claude adapter in T3 Code (MIT,
//! Copyright (c) 2026 T3 Tools Inc.), see NOTICE.
pub use crate::arguments::Check;
pub use crate::flow::ALONE;
pub use crate::flow::BILLING;
pub use crate::flow::CREDITS;
pub use crate::flow::Call;
use crate::flow::Flow;
pub use crate::flow::Limit;
pub use crate::flow::Login;
pub use crate::flow::Message;
pub use crate::flow::OVERLOADED;
pub use crate::flow::PLAN;
pub use crate::flow::Piece;
pub use crate::flow::Request;
pub use crate::flow::Step;
pub use crate::flow::TOO_LONG;
pub use crate::flow::UNREAD;
pub use crate::flow::WRONG;
use crate::process::Group;
use crate::protocol::unique_json;
use crate::team::Policy;
use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use std::io::BufRead;
use std::io::BufReader;
use std::io::Read;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;

const MAX_LINE: u64 = 8 * 1024 * 1024;
const REPLY_LIMIT: Duration = Duration::from_secs(30);
const IDLE_LIMIT: Duration = Duration::from_secs(120);
const EXIT_LIMIT: Duration = Duration::from_secs(1);
/// Between two tries at a usage page that could not be read: five seconds in all.
#[cfg(not(test))]
const RECHECK_EVERY: Duration = Duration::from_millis(250);
#[cfg(test)]
const RECHECK_EVERY: Duration = Duration::from_millis(20);

pub struct Session {
    // Dropped in this order: closing stdin asks the process to exit, then
    // `Group` ends whatever is left.
    input: Option<mpsc::Sender<Vec<u8>>>,
    lines: mpsc::Receiver<Vec<u8>>,
    _group: Group,
    flow: Flow,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Let it finish a login refresh it may be saving. It exits on EOF.
        self.input = None;
        let end = Instant::now() + EXIT_LIMIT;
        while let Some(left) = end.checked_duration_since(Instant::now())
            && self.lines.recv_timeout(left).is_ok()
        {}
    }
}

fn arguments(cmd: &mut Command, model: &str, effort: &str) {
    cmd.args([
        "--safe-mode",
        "--restricted",
        "--print",
        "--verbose",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--include-partial-messages",
        "--model",
        model,
        "--effort",
        effort,
        "--no-session-persistence",
        "--tools",
        "",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--permission-mode",
        "dontAsk",
        "--allowedTools",
        "mcp__skel__*",
        "--settings",
        crate::team::SETTINGS,
        // Thoughts as summaries. Claude Code would ask for shorter notes.
        "--thinking-display",
        "summarized",
    ]);
}

impl Session {
    pub fn open(
        mut cmd: Command,
        request: &Request,
        policy: Policy,
        login: Login,
        stop: &AtomicBool,
    ) -> Result<Self> {
        arguments(&mut cmd, &request.model, &request.effort);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        ensure!(!stop.load(Ordering::SeqCst), "interrupted");
        let mut group = Group::spawn(&mut cmd)?;
        let mut stdin = group.child.stdin.take().context("child has no stdin")?;
        let stdout = group.child.stdout.take().context("child has no stdout")?;
        // Separate threads, so a child that stops reading cannot block a stop.
        let (input, outgoing) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for line in outgoing {
                if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (incoming, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let mut line = Vec::new();
                match stdout.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                    // An unfinished last line is a cut-off or oversized event.
                    Ok(_) if line.ends_with(b"\n") => {}
                    _ => break,
                }
                if incoming.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            input: Some(input),
            lines,
            _group: group,
            flow: Flow::new(request, policy, login),
        };
        session.write()?;
        while !session.flow.idle() {
            session.advance(stop, &|_, _| Ok(()), &mut |_| {})?;
        }
        Ok(session)
    }

    /// Whether the request carries on from what this process already holds.
    pub fn continues(&self, request: &Request) -> bool {
        self.flow.continues(request)
    }

    /// Run one model step. After an error the process must be dropped. A call
    /// that `check` or its tool's schema refuses goes back to Claude, which
    /// answers again within the step.
    pub fn step(
        &mut self,
        request: &Request,
        stop: &AtomicBool,
        check: Check,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Step> {
        self.flow.begin(request)?;
        self.write()?;
        loop {
            if let Some(step) = self.advance(stop, check, on_piece)? {
                return Ok(step);
            }
        }
    }

    fn write(&mut self) -> Result<()> {
        for line in self.flow.take() {
            let mut line = serde_json::to_vec(&line)?;
            line.push(b'\n');
            self.input
                .as_ref()
                .and_then(|input| input.send(line).ok())
                .context("Claude Code stopped")?;
        }
        Ok(())
    }

    fn advance(
        &mut self,
        stop: &AtomicBool,
        check: Check,
        on_piece: &mut dyn FnMut(Piece),
    ) -> Result<Option<Step>> {
        let limit = if self.flow.answering() {
            IDLE_LIMIT
        } else {
            REPLY_LIMIT
        };
        let end = Instant::now() + limit;
        let line = loop {
            ensure!(!stop.load(Ordering::SeqCst), "interrupted");
            ensure!(Instant::now() < end, "timed out");
            match self.lines.recv_timeout(Duration::from_millis(25)) {
                Ok(line) => break line,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Claude Code stopped"),
            }
        };
        let event = unique_json(&line).map_err(|_| anyhow::anyhow!("bad event"))?;
        let step = self.flow.receive(&event, check, on_piece)?;
        if self.flow.waits() {
            let end = Instant::now() + RECHECK_EVERY;
            while Instant::now() < end {
                ensure!(!stop.load(Ordering::SeqCst), "interrupted");
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        self.write()?;
        Ok(step)
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
