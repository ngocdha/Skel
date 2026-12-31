//! Extensions: what a person can add to Skel, which is panels for the window, skills and MCP
//! servers. All of them are loaded by one rule, which this module keeps: only from the Skel home,
//! and only as a person approved them, byte for byte. Each kind has a consumer of its own, which gets
//! its extensions from [`Extensions::look`]: `panels.rs`, `skills.rs` and `mcp.rs`.
//!
//! What holds a command back is the sandbox: it lets none write in the Skel home, where both the
//! extensions and the approvals are, whatever else was granted. Everything else here is against
//! mistakes. A program that runs outside the sandbox has the person's own rights, and nothing holds
//! against it.

mod approvals;
mod asks;
mod import;
pub(crate) mod named;

use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::bail;
use clap::Subcommand;
use skel_events::one_row;

pub(crate) use approvals::APPROVALS;
pub use approvals::Approved;
pub use approvals::Extensions;
pub use approvals::Found;
pub use approvals::Kind;
pub use approvals::Right;
pub use approvals::Waiting;
pub use asks::Asks;
pub use asks::for_later;
pub use asks::not_loaded;

use crate::Exit;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    /// List them, and why one is not approved. The same as without a command.
    List,
    /// Show what an extension may do and what is in it, or what is new since you approved it.
    Show { name: String },
    /// Show the same, and ask you whether to approve it. It needs a terminal.
    Approve { name: String },
    /// Forget that you approved an extension.
    Revoke { name: String },
    /// Take the MCP servers that Claude Code and Codex have in your home, or those of FILE. Each then
    /// waits for your approval, and none is started.
    Import {
        /// A file such as `.mcp.json` or Codex's `config.toml`.
        file: Option<PathBuf>,
    },
}

pub fn run(home: &Path, command: Option<Command>) -> anyhow::Result<()> {
    let extensions = Extensions::of(home);
    let asks = matches!(command, Some(Command::Approve { .. }));
    match command.unwrap_or(Command::List) {
        Command::List => say(&listed(home, &extensions.look())),
        Command::Show { name } | Command::Approve { name } => {
            let own = match one(home, extensions.look(), &name)? {
                Ok(own) => return say(&format!("{} is approved as it is.\n", id(&own))),
                Err(own) => own,
            };
            let ask = extensions.ask(own.kind, &own.name);
            let ask = ask.with_context(|| format!("{}/{}", own.kind.word(), own.name))?;
            let shown = skel_tui::plainly(&ask);
            if !asks {
                return say(&shown);
            }
            if !person(&shown)? {
                extensions.forget(ask.id);
                return Err(unanswered("nothing was approved"));
            }
            let digest = approvals::shown_digest(&ask).unwrap_or_default();
            let own = extensions.answer(ask.id, digest)?;
            say(&format!(
                "Approved {}. Any change to it asks again.\n",
                id(&own)
            ))
        }
        Command::Import { file } => say(&import::run(
            home,
            file.as_deref(),
            dirs::home_dir().as_deref(),
        )?),
        Command::Revoke { name } => {
            // One whose folder is gone has only its record, and that is listed too.
            let (kind, name) = match one(home, extensions.look(), &name)? {
                Ok(own) => (own.kind(), own.name().to_string()),
                Err(own) => (own.kind, own.name),
            };
            let shown = format!("{}/{name}", kind.word());
            match extensions.revoke(kind, &name)? {
                true => say(&format!("{shown} is no longer approved.\n")),
                false => say(&format!("{shown} was not approved.\n")),
            }
        }
    }
}

fn id(own: &Approved) -> String {
    format!("{}/{}", own.kind().word(), own.name())
}

fn say(text: &str) -> anyhow::Result<()> {
    match std::io::stdout().write_all(skel_events::printable(text).as_bytes()) {
        Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        done => Ok(done?),
    }
}

fn listed(home: &Path, found: &Found) -> String {
    let mut rows = vec![];
    for own in &found.approved {
        rows.push((id(own), "approved".to_string()));
    }
    for own in &found.waiting {
        let state = match own.asks {
            true => format!("waits for you: {}", own.why),
            false => own.why.clone(),
        };
        rows.push((format!("{}/{}", own.kind.word(), own.name), state));
    }
    let mut out = String::new();
    if rows.is_empty() {
        let folder = home.join("extensions");
        out = one_row(&format!("There are no extensions in {}", folder.display())) + "\n";
    }
    rows.sort();
    let widest = rows.iter().map(|(name, _)| name.chars().count()).max();
    let widest = widest.unwrap_or(0) + 2;
    for (name, state) in rows {
        out += &format!("{name:<widest$}{state}\n");
    }
    for problem in &found.problems {
        out += &format!("warning: {problem}\n");
    }
    if found.waiting.iter().any(|own| own.asks) {
        out += "\nLook at one and answer with: skel extensions approve NAME\n";
    }
    out
}

/// The extension that the person means with `wanted`: a name, or with its kind as in `skill/notes`.
fn one(home: &Path, found: Found, wanted: &str) -> anyhow::Result<Result<Approved, Waiting>> {
    let is = |kind: Kind, name: &str| {
        name == wanted || wanted.split_once('/') == Some((kind.word(), name))
    };
    let approved = found.approved.into_iter();
    let approved = approved.filter(|own| is(own.kind(), own.name()));
    let waiting = found.waiting.into_iter();
    let waiting = waiting.filter(|own| is(own.kind, &own.name));
    let mut all: Vec<_> = approved.map(Ok).chain(waiting.map(Err)).collect();
    if all.len() > 1 {
        bail!("there are several called {wanted}: put the kind before it, as in skill/{wanted}");
    }
    all.pop().with_context(|| {
        let folder = home.join("extensions");
        format!("there is no extension {wanted} in {}", folder.display())
    })
}

/// The end of a run that needed a yes and did not get one.
fn unanswered(why: &str) -> anyhow::Error {
    let error = Some(why.to_string());
    let code = crate::BLOCKED;
    Exit { code, error }.into()
}

/// Shows `question` on the terminal this process belongs to and says whether yes was typed there.
/// Standard input and output do not count: either can be a file, a pipe or a model.
///
/// This keeps a script and a model from saying yes by mistake. It proves neither that a person
/// typed nor that no session runs this: a program can make a terminal of its own, type in it and
/// drop the variable below. Nothing may rely on it. What a command of a session cannot do is write
/// the approval.
#[cfg(unix)]
fn person(question: &str) -> anyhow::Result<bool> {
    use std::io::BufRead as _;
    use std::os::fd::AsRawFd as _;

    if std::env::var_os(codex_protocol::shell_environment::CODEX_THREAD_ID_ENV_VAR).is_some() {
        return Err(unanswered(
            "a command of a session cannot approve an extension. Run this in a terminal of your own",
        ));
    }
    let terminal = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty");
    let Ok(mut terminal) = terminal else {
        return Err(unanswered(
            "an approval needs a person at a terminal, and there is none here",
        ));
    };
    write!(terminal, "{question}\n  Type yes to approve it: ")?;
    terminal.flush()?;
    // What was typed or pasted before the question was there is no answer to it.
    crate::terminal::discard_typed_ahead(terminal.as_raw_fd());
    let mut line = String::new();
    std::io::BufReader::new(terminal).read_line(&mut line)?;
    Ok(line.trim() == "yes")
}

#[cfg(not(unix))]
fn person(_question: &str) -> anyhow::Result<bool> {
    Err(unanswered("extensions are not supported on this system"))
}

#[cfg(test)]
#[cfg(unix)]
#[path = "extensions_tests.rs"]
mod tests;
