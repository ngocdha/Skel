//! What `/status` says: what the session is at, what was fixed as it started and how to come back
//! to it. Each fact that can be changed names the command that does.

use std::path::Path;
use std::path::PathBuf;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::Session;
use crate::app::App;
use crate::cells;
use crate::cells::tokens;
use crate::help;
use crate::printable::one_row;
use crate::printable::printable;
use crate::style;
use crate::terms;
use crate::text::Line;
use crate::text::Span;
use crate::tool::Told;
use crate::tool::home;
use crate::wrap::cut;
use crate::wrap::width as columns;

/// A heading and its facts, each a name and what is said of it.
pub(crate) type Part = (&'static str, Vec<(String, Vec<Span>)>);

pub(crate) fn drawn(parts: &[Part], width: usize) -> Vec<Line> {
    let names = parts.iter().flat_map(|(_, facts)| facts);
    let widest = names.map(|(name, _)| columns(name)).max().unwrap_or(0);
    // As wide as the names of `/help`, which is often printed right over this.
    let widest = widest.max(crate::help::NAMES);
    let mut out = vec![];
    for (heading, facts) in parts {
        out.push(Line::default());
        let heading = cut(&format!("  {heading}"), width);
        out.push(Line::styled(heading, style::bold()));
        for fact in facts {
            let (name, said) = fact;
            let wide: usize = said.iter().map(|span| columns(&span.content)).sum();
            // A command to be copied stands alone and unbroken where it does not fit its column.
            if name == "resume" && widest + 4 + wide > width {
                out.push(Line::styled(format!("  {name}"), style::dim()));
                let mut row = vec![Span::raw("  ")];
                row.extend(said.iter().cloned());
                out.push(Line::from(row).whole());
                continue;
            }
            out.extend(help::pairs(
                std::slice::from_ref(fact),
                widest,
                style::dim(),
                width,
            ));
        }
    }
    out
}

/// The facts of one part as they are gathered: one that says nothing is left out.
#[derive(Default)]
struct Facts(Vec<(String, Vec<Span>)>);

impl Facts {
    fn say(&mut self, name: &str, value: impl Into<String>) {
        self.with(name, value, "");
    }

    /// `value`, and after it in passing what to do about it.
    fn with(&mut self, name: &str, value: impl Into<String>, more: &str) {
        let mut said = vec![Span::raw(printable(&value.into()))];
        if !more.is_empty() {
            said.push(Span::styled(format!(" · {more}"), style::dim()));
        }
        self.put(name, said);
    }

    /// Something that takes a guard away.
    fn warn(&mut self, name: &str, value: impl Into<String>) {
        self.put(
            name,
            vec![Span::styled(printable(&value.into()), style::waiting())],
        );
    }

    fn put(&mut self, name: &str, said: Vec<Span>) {
        if said.first().is_some_and(|span| !span.content.is_empty()) {
            self.0.push((name.to_string(), said));
        }
    }
}

impl App {
    pub(crate) fn status(&self, now: Instant) -> Vec<Part> {
        let (session, usage) = (&self.session, &self.usage);

        let mut at = Facts::default();
        let model = one_row(&session.model);
        match self.effort.as_deref().map(one_row) {
            Some(effort) if !session.efforts.is_empty() => {
                at.with("model", format!("{model} · {effort}"), "/effort changes it");
            }
            Some(effort) => at.say("model", format!("{model} · {effort}")),
            None => at.say("model", model),
        }
        let more = if usage.context > 0 {
            "/compact makes room"
        } else {
            ""
        };
        match session.limit {
            Some(limit) => {
                let share = (usage.context.saturating_mul(100) + limit / 2) / limit.max(1);
                let said = format!("{} of {} ({share}%)", tokens(usage.context), tokens(limit));
                at.with("context", said, more);
            }
            None => at.with("context", tokens(usage.context), more),
        }
        match session.window {
            Some(window) if session.assumed => at.with(
                "window",
                format!("{}, which is a guess", tokens(window)),
                "set model_context_window to what the server has",
            ),
            _ => {}
        }
        let cached = match usage.cached {
            0 => String::new(),
            cached => format!(", {} of it cached", tokens(cached)),
        };
        let thought = match usage.thinking {
            0 => String::new(),
            thinking => format!(", {} of it thinking", tokens(thinking)),
        };
        let (input, output) = (tokens(usage.input), tokens(usage.output));
        at.say(
            "used",
            format!("{input} in{cached} · {output} out{thought}"),
        );
        let limits = self.limits.iter().flat_map(|own| &own.0);
        let unix = SystemTime::now().duration_since(UNIX_EPOCH);
        let unix = unix.unwrap_or_default().as_secs();
        for (nth, limit) in limits.enumerate() {
            let left = limit.left(unix).map(|left| format!(" · new in {left}"));
            let name = if nth == 0 { "plan" } else { "" };
            at.say(
                name,
                format!(
                    "{} · {}% used{}",
                    limit.name(),
                    limit.used,
                    left.unwrap_or_default()
                ),
            );
        }
        let behind: Vec<String> = self
            .calls
            .iter()
            .filter(|call| call.background)
            .map(|call| {
                let took = now.saturating_duration_since(call.since);
                format!("{} · {}", call.tool.told(), cells::clock(took.as_secs()))
            })
            .collect();
        if !behind.is_empty() {
            at.with("running", behind.join("\n"), "/ps");
        }
        if !self.allowed.is_empty() {
            at.with("allowed", self.allowed.join("\n"), "until the session ends");
        }
        // While it is on it stands for what the profile says of edits, questions and the network.
        if session.read_only {
            at.with(
                "read-only",
                "on: commands change no file, there is no network and nothing is asked",
                "shift+tab turns it off",
            );
        }

        let mut fixed = Facts::default();
        let bare = session.sandbox == "danger-full-access";
        match (session.read_only, bare) {
            (true, _) => {}
            (false, true) => fixed.warn(
                "may edit",
                terms::writes(&session.sandbox, &session.approvals).1,
            ),
            (false, false) => fixed.with("may edit", writes(session), &session.sandbox),
        }
        let (_, asks) = terms::asks(&session.approvals, &session.sandbox);
        match bare && session.approvals == "never" {
            _ if session.read_only => {}
            true => fixed.warn("asks", asks),
            false if !session.asked_for.is_empty() => {
                let asks = format!("for {}", session.asked_for.join(", "));
                fixed.with("asks", asks, "refuses the rest");
            }
            false => fixed.with("asks", asks, &session.approvals),
        }
        match (bare, session.network, session.sockets) {
            _ if session.read_only => {}
            (true, ..) => {}
            (_, true, true) => fixed.warn(
                "network",
                "on, with local sockets such as Docker's: a command can leave the sandbox",
            ),
            (_, true, false) => fixed.warn("network", "on for every command"),
            (_, false, true) => fixed.warn("network", "off, but local sockets are open"),
            (_, false, false) => fixed.say("network", "off"),
        }
        if session.rules > 0 {
            let files = cells::count(session.rules, "file");
            fixed.with(
                "rules",
                format!("{files} in Skel's home"),
                "commands allowed or refused",
            );
        }
        let paths = |paths: &[PathBuf]| -> String {
            let paths: Vec<String> = paths.iter().map(|path| home(path)).collect();
            paths.join("\n")
        };
        fixed.say("follows", paths(&session.instructions));
        if let Some(unread) = &session.unread {
            fixed.say("project", unread.clone());
        }
        let billed = match (session.device, session.nearby, &session.confirms) {
            (true, ..) => "on this machine",
            (false, true, _) => skel_events::terms::nearby(session.plain).1,
            (false, false, Some(_)) => "the plan's included usage, as you confirmed",
            (false, false, None) => "may be charged",
        };
        let route = session.route.split(" · ").next().unwrap_or_default();
        fixed.with("sends to", one_row(route), billed);
        fixed.say("account", session.account.clone().unwrap_or_default());
        fixed.with(
            "temperature",
            session.temperature.clone().unwrap_or_default(),
            "asked of the server",
        );
        fixed.say(
            "images",
            match session.images {
                Some(true) => "the model sees one that you name",
                Some(false) => "not with this model",
                None => "",
            },
        );
        fixed.say("features", session.features.join(", "));
        fixed.say("profile", &session.profile);
        fixed.say("folder", home(&session.cwd));
        fixed.say("version", &session.version);

        let mut back = Facts::default();
        match session.detachable {
            true => back.say(
                "leaving",
                "ctrl+q leaves it running; ctrl+c twice or /quit ends it and what it runs",
            ),
            false => back.say("leaving", "ends the session and what it runs"),
        }
        back.say("alerts", self.alerts());
        back.say("host", session.via.clone().unwrap_or_default());
        if self.saved() {
            let file = session.file.iter().map(|file| home(file));
            back.say("saved in", file.collect::<String>());
            back.0
                .push(("resume".into(), vec![Span::raw(session.resume())]));
        } else {
            back.say("saved in", "nothing yet: your first message begins it");
        }
        vec![
            ("Now", at.0),
            ("Fixed at the start", fixed.0),
            ("Come back", back.0),
        ]
    }

    /// When a person who looks elsewhere is called.
    fn alerts(&self) -> String {
        let alerts = &self.session.alerts;
        let when = match (alerts.asked, alerts.ended) {
            (true, true) => "when Skel needs you or is done",
            (true, false) => "when Skel needs you",
            (false, true) => "when Skel is done",
            (false, false) => return "off".into(),
        };
        if alerts.silent {
            return format!("{when}, by your own command only");
        }
        match (alerts.always, self.watch.focused) {
            (true, _) => when.into(),
            (false, Some(_)) => format!("{when}, while you look elsewhere"),
            // Without word of it the interface takes it that the person looks.
            (false, None) => "none yet: this terminal has not said when you look elsewhere".into(),
        }
    }
}

/// The folders that commands may write, by what they are to the session.
fn writes(session: &Session) -> String {
    let folders = match &session.writable {
        None => return terms::writes(&session.sandbox, &session.approvals).1,
        Some(folders) if folders.is_empty() => return "nothing, it only reads".into(),
        Some(folders) => folders,
    };
    let own = std::env::var_os("TMPDIR").map(PathBuf::from);
    let own = own.map(|own| own.canonicalize().unwrap_or(own));
    let passing = |path: &Path| {
        path == Path::new("/tmp")
            || path == Path::new("/private/tmp")
            || own.as_deref() == Some(path)
    };
    let mut said = vec![];
    if folders.contains(&session.cwd) {
        said.push("this folder".to_string());
    }
    let others = folders
        .iter()
        .filter(|path| **path != session.cwd && !passing(path));
    said.extend(others.map(|path| home(path)));
    if folders.iter().any(|path| passing(path)) {
        said.push("temporary ones".into());
    }
    let how = match session.approvals.as_str() {
        "untrusted" => "once you allow it",
        _ => "without asking",
    };
    format!("{}, {how}", said.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wrap::line_width;

    fn shown(session: Session, width: usize) -> String {
        let now = Instant::now();
        let app = App::new(session, (80, 40), false, now);
        let rows = drawn(&app.status(now), width);
        for row in &rows {
            let wide = line_width(row);
            assert!(row.whole || wide <= width, "{width}: {}", row.plain());
        }
        let rows: Vec<String> = rows.iter().map(Line::plain).collect();
        rows.join("\n")
    }

    #[test]
    fn what_has_nothing_to_say_is_left_out() {
        let said = shown(Session::default(), 80);
        for name in [
            "project", "follows", "rules", "account", "window", "host", "resume",
        ] {
            assert!(!said.contains(&format!("  {name} ")), "{name}: {said}");
        }
        assert!(
            said.contains("saved in") && said.contains("nothing yet"),
            "{said}"
        );
    }

    /// Only a loopback server is on this machine. One on the network is the person's own too,
    /// and what is sent to it over plain HTTP can be read on the way.
    #[test]
    fn a_server_on_the_network_is_not_said_to_be_on_this_machine() {
        let plain = Session {
            route: "192.168.1.20:8080 · your network, not encrypted".into(),
            nearby: true,
            plain: true,
            ..Session::default()
        };
        let said = shown(plain.clone(), 120);
        let words = "192.168.1.20:8080 · another machine on your network, and plain HTTP is not \
                     encrypted";
        assert!(said.contains(words), "{said}");
        let tls = Session {
            route: "10.0.0.5:8443 · your network".into(),
            plain: false,
            ..plain
        };
        let tls = shown(tls, 120);
        assert!(
            tls.contains("10.0.0.5:8443 · another machine on your network"),
            "{tls}"
        );
        assert!(!tls.contains("encrypted"), "{tls}");
        for said in [said, tls] {
            for wrong in ["device", "on this machine", "may be charged"] {
                assert!(!said.contains(wrong), "{wrong}: {said}");
            }
        }
        let device = Session {
            route: "127.0.0.1:8001 · device".into(),
            device: true,
            ..Session::default()
        };
        let device = shown(device, 120);
        assert!(
            device.contains("127.0.0.1:8001 · on this machine"),
            "{device}"
        );
        let hosted = Session {
            route: "api.example.com".into(),
            ..Session::default()
        };
        let hosted = shown(hosted, 120);
        assert!(
            hosted.contains("api.example.com · may be charged"),
            "{hosted}"
        );
    }

    #[test]
    fn each_fact_is_said_in_words() {
        let session = Session {
            sandbox: "workspace-write".into(),
            approvals: "on-request".into(),
            network: true,
            sockets: true,
            cwd: "/w".into(),
            writable: Some(vec!["/tmp".into(), "/w".into(), "/srv/site".into()]),
            instructions: vec!["/w/AGENTS.md".into()],
            unread: Some("/w/.codex is not read".into()),
            route: "api.example.com".into(),
            window: Some(272_000),
            assumed: true,
            rules: 1,
            asked_for: vec!["rules".into(), "permissions".into()],
            usage: crate::Usage {
                output: 9_000,
                thinking: 6_000,
                ..Default::default()
            },
            ..Session::default()
        };
        let said = shown(session.clone(), 120);
        for part in [
            "this folder, /srv/site, temporary ones, without asking · workspace-write",
            "a command can leave the sandbox",
            "272k, which is a guess",
            "/w/AGENTS.md",
            "/w/.codex is not read",
            "api.example.com · may be charged",
            "1 file in Skel's home",
            "for rules, permissions · refuses the rest",
            "9k out, 6k of it thinking",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        for width in 14..120 {
            shown(session.clone(), width);
        }
    }
}
