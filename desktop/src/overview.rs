//! The session at a glance, in a tab on the right side: what runs, what changed, what Skel may do, and
//! what was fixed as it started. It is what `/status` says in the terminal, and in the same words. How it
//! is drawn is in `view/overview.rs`.

use skel_events::Session;
use skel_events::clock;
use skel_events::one_row;
use skel_events::terms;

use super::*;
use crate::feed::Running;
use crate::view::footer;

/// Something that is said of the session. What takes a guard away is `loud`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    pub name: &'static str,
    pub words: String,
    pub loud: bool,
}

/// A heading with what is under it. Without anything it is left out.
pub struct Part {
    pub name: &'static str,
    pub facts: Vec<Fact>,
}

impl Part {
    fn new(name: &'static str) -> Self {
        let facts = vec![];
        Self { name, facts }
    }

    /// Adds what there is to say. Nothing is said of what says nothing.
    fn say(&mut self, name: &'static str, words: impl Into<String>) {
        self.put(name, words.into(), false);
    }

    fn put(&mut self, name: &'static str, words: String, loud: bool) {
        if !words.is_empty() {
            self.facts.push(Fact { name, words, loud });
        }
    }
}

/// How a command in the background stands, and since when.
pub fn stands(own: &Running, stopping: bool, now: i64) -> String {
    let since = |then: i64| clock(u64::try_from((now - then) / 1000).unwrap_or(0));
    match &own.ended {
        Some((how, at)) => format!("{how} after {}", clock_between(own.began, *at)),
        None if stopping => "stopping".into(),
        None if own.behind => format!(
            "running for {}, left by a command that has ended",
            since(own.began)
        ),
        None => format!("running for {}", since(own.began)),
    }
}

fn clock_between(from: i64, to: i64) -> String {
    clock(u64::try_from((to - from) / 1000).unwrap_or(0))
}

/// What Skel may do, in plain words.
fn may(session: &Session, shown: impl Fn(&Path) -> String) -> Part {
    let mut part = Part::new("What Skel may do");
    if session.read_only {
        let words = "No edits, no network and no approvals";
        part.say("Read-only", words);
        return part;
    }
    let bare = session.sandbox == "danger-full-access";
    let sandbox = match session.sandbox.as_str() {
        "danger-full-access" => "none: a command can do anything you can".to_owned(),
        "external-sandbox" => "from another program, around all of Skel".into(),
        "read-only" | "workspace-write" => "on for every command, enforced by your system".into(),
        own => one_row(own),
    };
    part.put("Sandbox", sandbox, bare);
    part.put(
        "May change",
        one_row(&terms::may_write(session, crate::temp::shared(), shown)),
        bare,
    );
    let asks = match session.asked_for.is_empty() {
        false => format!("for {}; the rest is refused", session.asked_for.join(", ")),
        true => terms::asks(&session.approvals, &session.sandbox).1,
    };
    part.put(
        "Asks you",
        one_row(&asks),
        bare && session.approvals == "never",
    );
    let (network, loud) = match bare {
        true => ("on", true),
        false => terms::network(session.network, session.sockets),
    };
    part.put("Network", network.into(), loud);
    let rules = match session.rules {
        0 => String::new(),
        1 => "one file in the Skel home allows or refuses commands".into(),
        count => format!("{count} files in the Skel home allow or refuse commands"),
    };
    part.say("Rules", rules);
    part
}

/// What is said of the session, but for what runs and what changed.
pub fn parts(app: &App, talk: &Talk) -> Vec<Part> {
    let session = &talk.session;
    let shown = |own: &Path| words::folder(own, app.home_folder.as_deref());
    let mut all = vec![may(session, shown)];

    let mut follows = Part::new("Instructions");
    let files: Vec<String> = session.instructions.iter().map(|own| shown(own)).collect();
    follows.say("Read", files.join("\n"));
    follows.say(
        "Not read",
        session.unread.as_deref().map(one_row).unwrap_or_default(),
    );
    all.push(follows);

    let mut model = Part::new("Model");
    model.say("Model", one_row(&session.model));
    model.say(
        "Effort",
        talk.effort.as_deref().map(one_row).unwrap_or_default(),
    );
    let host = one_row(session.route.split(" · ").next().unwrap_or_default());
    model.say("Server", format!("{host}, {}", terms::billed(session)));
    model.say("Profile", one_row(&session.profile));
    let temperature = session.temperature.as_deref().map(one_row);
    model.say("Temperature", temperature.unwrap_or_default());
    model.say("Features", one_row(&session.features.join(", ")));
    all.push(model);

    let mut context = Part::new("Context");
    if let (Some(share), Some(limit)) = (talk.context(), session.limit) {
        let [now, limit] = [talk.usage.context, limit].map(words::tokens);
        context.say("Used", format!("{share}%, {now} of {limit} tokens"));
        context.say("Left", footer::left(talk));
    } else if talk.usage.context > 0 {
        context.say(
            "Used",
            format!("{} tokens", words::tokens(talk.usage.context)),
        );
    }
    if let Some(window) = session.window.filter(|_| session.assumed) {
        let window = words::tokens(window);
        context.say(
            "Window",
            format!("{window} tokens, which is a guess. Set model_context_window in the profile"),
        );
    }
    for (name, tokens) in talk.parts.iter().flat_map(|own| own.named()) {
        if tokens > 0 {
            context.say(name, format!("about {}", words::tokens(tokens)));
        }
    }
    all.push(context);

    let mut used = Part::new("Tokens used");
    let own = talk.usage;
    if own.input + own.output > 0 {
        used.say("Input", words::tokens(own.input));
        let cached = (own.cached > 0).then(|| words::tokens(own.cached));
        used.say("Cached", cached.unwrap_or_default());
        used.say("Output", words::tokens(own.output));
        let thinking = (own.thinking > 0).then(|| words::tokens(own.thinking));
        used.say("Thinking", thinking.unwrap_or_default());
    }
    all.push(used);

    let mut saved = Part::new("Session");
    saved.say("Folder", shown(&session.cwd));
    let file = session.file.as_deref().filter(|_| !is_unsaved(talk));
    let file = file.map_or(
        "nowhere yet: your first message creates the file".into(),
        shown,
    );
    saved.say("Saved in", file);
    saved.say("ID", one_row(&session.thread_id));
    saved.say("Skel", one_row(&session.version));
    all.push(saved);
    all.retain(|own| !own.facts.is_empty());
    all
}

/// What helps whoever looks into a fault, to be sent to them. It names what is in it one by one, so that
/// nothing that was said, no command, no file of the project, no account and no key gets there. The name
/// of a worktree comes from the first message, and so do some paths.
pub fn diagnostics(app: &App, talk: &Talk) -> String {
    let session = &talk.session;
    let yes = |own: bool| if own { "yes" } else { "no" };
    let count = |own: Option<u64>| own.map_or("unknown".to_owned(), |own| own.to_string());
    let (width, height) = app.sized.get();
    let runs = talk.feed.background().len();
    let state = match &app.stage {
        Stage::Live if talk.held_up() => "waits for an answer",
        Stage::Live if talk.running() => "works",
        Stage::Live => "waits for a message",
        Stage::Over { why: Some(_) } => "ended with an error",
        _ => "over",
    };
    let writable = match &session.writable {
        None => "everywhere".to_owned(),
        Some(own) => format!("{} folders", own.len()),
    };
    let apart = app.project(&session.cwd) != words::name(&session.cwd);
    let mut facts = vec![
        ("window", env!("CARGO_PKG_VERSION").to_owned()),
        ("engine", session.version.clone()),
        (
            "system",
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        ),
        (
            "window size",
            format!("{width:.0}x{height:.0}, {}%", app.prefs.zoom),
        ),
        ("session", session.thread_id.clone()),
        ("state", state.into()),
        ("resumed", yes(session.resumed).into()),
        ("worktree", yes(apart).into()),
        ("model", session.model.clone()),
        ("effort", talk.effort.clone().unwrap_or_default()),
        ("server", session.route.clone()),
        ("sandbox", session.sandbox.clone()),
        ("approvals", session.approvals.clone()),
        ("read-only", yes(session.read_only).into()),
        ("network", yes(session.network).into()),
        ("local sockets", yes(session.sockets).into()),
        ("writable", writable),
        ("instruction files", session.instructions.len().to_string()),
        ("rules", session.rules.to_string()),
        ("features", session.features.join(", ")),
        (
            "temperature",
            session.temperature.clone().unwrap_or_default(),
        ),
        ("context window", count(session.window)),
        ("window is a guess", yes(session.assumed).into()),
        ("context limit", count(session.limit)),
        ("context used", talk.usage.context.to_string()),
    ];
    if let Some(parts) = talk.parts {
        let parts = parts.named().map(|(name, own)| format!("{name} {own}"));
        facts.push(("context by estimate", parts.join(", ")));
    }
    let own = talk.usage;
    facts.extend([
        (
            "tokens",
            format!(
                "{} in, {} cached, {} out",
                own.input, own.cached, own.output
            ),
        ),
        (
            "messages",
            talk.feed.transcript().messages.len().to_string(),
        ),
        ("changed files", talk.changed().to_string()),
        ("background commands", runs.to_string()),
        ("panels", app.panels.len().to_string()),
    ]);
    let mut text = String::from("Skel diagnostics\n");
    for (name, words) in facts.iter().filter(|(_, own)| !own.is_empty()) {
        text.push_str(&format!("{name}: {}\n", one_row(words)));
    }
    // None of these names a path. Should one ever do, it does not say whose computer this is.
    match app.home_folder.as_ref().and_then(|own| own.to_str()) {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text,
    }
}

impl App {
    /// Shows the overview beside the session, in the tab that it has already or in one of its own.
    pub fn open_overview(&mut self, tx: &mut Tx) {
        if self.talk.is_none() {
            return;
        }
        let own = |tab: &&BesideTab| matches!(tab.holds, Holds::Overview(_));
        let open = self.beside.tabs().iter().find(own).map(|own| own.number);
        let number = match open {
            Some(number) => number,
            None => self.add_tab(Holds::Overview(0), tx),
        };
        self.choose_tab(Some(number), tx);
    }

    pub fn copy_diagnostics(&mut self, tx: &mut Tx) {
        let Some(talk) = &self.talk else { return };
        tx.copy(diagnostics(self, talk));
        self.mention("Diagnostics copied, without your messages", tx);
    }

    /// Keeps the times going while something runs and they are looked at.
    pub(super) fn poll_overview(&mut self, tx: &mut Tx) -> bool {
        let feed = self.talk.as_ref().map(|talk| &talk.feed);
        let runs =
            feed.is_some_and(|feed| !(feed.background().is_empty() && feed.awaited().is_empty()));
        let (now, clock) = (self.now_ms, self.clock);
        let Some(Holds::Overview(drawn)) = self.front_holds().filter(|_| runs) else {
            return false;
        };
        tx.wake_at(clock + (1000 - now.rem_euclid(1000)) as f64 / 1000.0);
        std::mem::replace(drawn, now / 1000) != now / 1000
    }
}

#[cfg(test)]
#[path = "overview_tests.rs"]
mod tests;
