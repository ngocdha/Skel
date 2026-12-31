//! What `/status` says: what the session is at, what was fixed as it started and how to come back
//! to it. Each fact that can be changed names the command that does.

use std::path::PathBuf;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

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
            "/compact shortens it"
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
                format!("{} (a guess)", tokens(window)),
                "set model_context_window to the server's value",
            ),
            _ => {}
        }
        let cached = match usage.cached {
            0 => String::new(),
            cached => format!(", {} cached", tokens(cached)),
        };
        let thought = match usage.thinking {
            0 => String::new(),
            thinking => format!(", {} thinking", tokens(thinking)),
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
            let left = limit.left(unix).map(|left| format!(" · resets in {left}"));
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
                "on: commands cannot change files or use the network, and Skel asks for no approvals",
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
            (false, false) => fixed.with(
                "may edit",
                terms::may_write(session, temporary().as_deref(), home),
                &session.sandbox,
            ),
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
        if !session.read_only && !bare {
            match terms::network(session.network, session.sockets) {
                (words, true) => fixed.warn("network", words),
                (words, false) => fixed.say("network", words),
            }
        }
        if session.rules > 0 {
            let files = cells::count(session.rules, "file");
            fixed.with(
                "rules",
                format!("{files} in the Skel home"),
                "commands to allow or refuse",
            );
        }
        let paths = |paths: &[PathBuf]| -> String {
            let paths: Vec<String> = paths.iter().map(|path| home(path)).collect();
            paths.join("\n")
        };
        fixed.say("instructions", paths(&session.instructions));
        if let Some(unread) = &session.unread {
            fixed.say("project", unread.clone());
        }
        let billed = terms::billed(session);
        let route = session.route.split(" · ").next().unwrap_or_default();
        fixed.with("sends to", one_row(route), billed);
        fixed.say("account", session.account.clone().unwrap_or_default());
        fixed.with(
            "temperature",
            session.temperature.clone().unwrap_or_default(),
            "requested from the server",
        );
        fixed.say(
            "images",
            match session.images {
                Some(true) => "the model can view an image you name",
                Some(false) => "not supported in this session",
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
                "ctrl+q leaves it running; ctrl+c twice or /quit ends it and its commands",
            ),
            false => back.say("leaving", "ends the session and its commands"),
        }
        back.say("notifications", self.alerts());
        back.say("host", session.via.clone().unwrap_or_default());
        if self.saved() {
            let file = session.file.iter().map(|file| home(file));
            back.say("saved in", file.collect::<String>());
            back.0
                .push(("resume".into(), vec![Span::raw(session.resume())]));
        } else {
            back.say("saved in", "nothing yet: your first message starts it");
        }
        vec![
            ("Now", at.0),
            ("Set for this session", fixed.0),
            ("Leave and resume", back.0),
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
            return format!("{when}, only through your own command");
        }
        match (alerts.always, self.watch.focused) {
            (true, _) => when.into(),
            (false, Some(_)) => format!("{when}, while this window is not in focus"),
            // Without word of it the interface takes it that the person looks.
            (false, None) => "none yet: this terminal has not reported losing focus".into(),
        }
    }
}

/// The folder for temporary files, without links.
fn temporary() -> Option<PathBuf> {
    let own = std::env::var_os("TMPDIR").map(PathBuf::from)?;
    Some(own.canonicalize().unwrap_or(own))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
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
            "project",
            "instructions",
            "rules",
            "account",
            "window",
            "host",
            "resume",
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
            for wrong in ["device", "on this machine", "may cost money"] {
                assert!(!said.contains(wrong), "{wrong}: {said}");
            }
        }
        let device = Session {
            route: "127.0.0.1:8001 · this machine".into(),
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
            hosted.contains("api.example.com · may cost money"),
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
            unread: Some("/w/.codex is ignored".into()),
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
            "this folder, /srv/site, temporary folders, without asking · workspace-write",
            "a command can leave the sandbox",
            "272k (a guess)",
            "/w/AGENTS.md",
            "/w/.codex is ignored",
            "api.example.com · may cost money",
            "1 file in the Skel home",
            "for rules, permissions · refuses the rest",
            "9k out, 6k thinking",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        for width in 14..120 {
            shown(session.clone(), width);
        }
    }
}
