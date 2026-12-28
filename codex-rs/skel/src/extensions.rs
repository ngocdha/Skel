//! Extensions: what a person can add to Skel, which is panels for the window, skills and MCP
//! servers. All of them are loaded by one rule, which this module keeps: only from the Skel home,
//! and only as a person approved them, byte for byte. Nothing uses one yet. Each kind comes with a
//! consumer of its own, which gets its extensions from [`Extensions::look`].
//!
//! A project cannot add, name or approve one, a model has no way to say yes, and a command in the
//! sandbox can write neither the folders nor the approvals. A command that runs outside the sandbox
//! has the person's own rights, and nothing here holds against it.

mod approvals;
mod bundle;
mod question;

use std::io::Write as _;
use std::path::Path;

use anyhow::Context as _;
use anyhow::bail;
use clap::Subcommand;
use skel_events::one_row;

pub(crate) use approvals::APPROVALS;
pub use approvals::Approved;
pub use approvals::Extensions;
pub use approvals::Found;
pub use approvals::Waiting;
use bundle::Kind;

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
}

pub fn run(home: &Path, command: Option<Command>) -> anyhow::Result<()> {
    let extensions = Extensions::of(home);
    match command.unwrap_or(Command::List) {
        Command::List => say(&listed(home, &extensions.look())),
        Command::Show { name } => match one(home, extensions.look(), &name)? {
            Ok(own) => say(&format!("{} is approved as it is.\n", id(&own))),
            Err(own) => match &own.proposal {
                Some(proposal) => say(&skel_tui::plainly(&proposal.ask(0))),
                None => bail!("{}/{}: {}", own.kind.word(), own.name, own.why),
            },
        },
        Command::Approve { name } => {
            let own = match one(home, extensions.look(), &name)? {
                Ok(own) => return say(&format!("{} is approved already.\n", id(&own))),
                Err(own) => own,
            };
            let Some(proposal) = &own.proposal else {
                bail!("{}/{}: {}", own.kind.word(), own.name, own.why);
            };
            if !person(&skel_tui::plainly(&proposal.ask(0)))? {
                return Err(unanswered("nothing was approved"));
            }
            let own = extensions.approve(proposal)?;
            say(&format!(
                "Approved {}. Any change to it asks again.\n",
                id(&own)
            ))
        }
        Command::Revoke { name } => {
            // One whose folder is gone has only its record, and that is listed too.
            let (kind, name) = match one(home, extensions.look(), &name)? {
                Ok(own) => (own.extension().kind(), own.extension().name().to_string()),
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
    let own = own.extension();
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
        let state = match own.proposal {
            Some(_) => format!("waits for you: {}", own.why),
            None => own.why.clone(),
        };
        rows.push((format!("{}/{}", own.kind.word(), own.name), state));
    }
    let mut out = String::new();
    if rows.is_empty() {
        let folder = home.join("extensions");
        out = one_row(&format!("There are no extensions in {}", folder.display())) + "\n";
    }
    rows.sort();
    // Measured as it is printed.
    let rows = rows.into_iter();
    let rows: Vec<_> = rows.map(|(name, state)| (one_row(&name), state)).collect();
    let widest = rows.iter().map(|(name, _)| name.chars().count()).max();
    let widest = widest.unwrap_or(0) + 2;
    for (name, state) in rows {
        out += &one_row(&format!("{name:<widest$}{state}"));
        out.push('\n');
    }
    for problem in &found.problems {
        out += &one_row(&format!("warning: {problem}"));
        out.push('\n');
    }
    if found.waiting.iter().any(|own| own.proposal.is_some()) {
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
    let approved = approved.filter(|own| is(own.extension().kind(), own.extension().name()));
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

/// Shows `question` on the terminal this process belongs to and says whether a person typed yes.
/// Standard input and output do not count: either can be a file, a pipe or a model.
#[cfg(unix)]
fn person(question: &str) -> anyhow::Result<bool> {
    use std::io::BufRead as _;
    use std::os::fd::AsRawFd as _;

    // A command of a session can have a terminal that the model types in. This stops one that does
    // not try to hide it, and the sandbox stops the others: they cannot write the approval.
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
