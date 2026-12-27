//! Without Unix sockets no session goes on without its terminal.

use std::path::Path;
use std::path::PathBuf;

use anyhow::bail;
use codex_core_api::ThreadId;
use skel_tui::Entrance;
use skel_tui::Last;
use skel_tui::Visitor;
use tokio::sync::mpsc;

use crate::terminal::Stop;

#[derive(Clone, Debug, Default)]
pub struct Visit {
    pub profile: String,
    pub take_over: bool,
    pub visitor: Option<Visitor>,
    pub prompt: Option<String>,
    pub confirmed: crate::config::Confirmed,
    pub via: Option<String>,
}

pub fn prepare() -> anyhow::Result<()> {
    Ok(())
}

/// A status that asks for another try, which nothing here ends with.
pub const AGAIN: u8 = 75;

pub fn is_host() -> bool {
    false
}

pub async fn runs(_home: &Path, _thread: ThreadId) -> anyhow::Result<bool> {
    Ok(false)
}

pub struct Runs {
    pub thread: ThreadId,
    pub profile: String,
    pub provider: String,
    pub cwd: PathBuf,
    pub attached: bool,
    pub used: u64,
}

pub async fn running(_home: &Path) -> anyhow::Result<(Vec<Runs>, Vec<ThreadId>)> {
    Ok((vec![], vec![]))
}

pub fn stale(_home: &Path) -> anyhow::Result<Vec<(ThreadId, PathBuf)>> {
    Ok(vec![])
}

pub fn remove_stale(_home: &Path, _thread: &ThreadId) -> anyhow::Result<()> {
    Ok(())
}

pub async fn left(
    _home: &Path,
    _cwd: &Path,
    _profile: &str,
) -> anyhow::Result<Vec<(ThreadId, u64)>> {
    Ok(vec![])
}

pub async fn attach(_home: &Path, _thread: ThreadId, _visit: Visit) -> anyhow::Result<bool> {
    Ok(false)
}

pub async fn stop(_home: &Path, _thread: Option<ThreadId>, _folder: &Path) -> anyhow::Result<()> {
    bail!("sessions do not run in the background on this system")
}

pub async fn launch(
    _home: &Path,
    _exe: Option<PathBuf>,
    _visit: Visit,
    _settled: &[String],
) -> anyhow::Result<()> {
    bail!("--detachable is not supported on this system")
}

pub fn elsewhere(_thread: &ThreadId) -> anyhow::Result<()> {
    bail!("no terminal waits")
}

pub struct Host {
    pub stops: mpsc::UnboundedReceiver<()>,
}

impl Host {
    pub fn new(_home: &Path, _thread: &ThreadId, _provider: String) -> anyhow::Result<Self> {
        bail!("--detachable is not supported on this system")
    }

    pub fn open(
        &mut self,
        _home: &Path,
        _session: &skel_tui::Session,
        _visitor: Option<Visitor>,
        _entrance: Entrance,
    ) -> anyhow::Result<()> {
        Ok(())
    }

    pub fn stop(&mut self, _stream: ()) -> Stop {
        Stop::Signal("skel stop")
    }

    pub fn over(self, _last: Option<Last>, _code: u8, _error: Option<String>, _whole: bool) {}
}
