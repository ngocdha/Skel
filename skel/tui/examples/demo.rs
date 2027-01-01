//! The interface with a script in place of the engine, to see a change to how it looks or moves
//! without building Skel. No model is asked, no command is run and no file is changed.
//!
//! ```sh
//! cargo run --offline --locked --profile dev-small -p skel-tui --example demo -- tools
//! ```
//!
//! A prompt that names a scene plays it, and any other plays them all. Set `DEMO_STILL=1` to see
//! it as with `animations = false`, and `DEMO_THEME` to `dark`, `light` or `terminal` for the
//! other colours.

mod scenes;

use std::io;
use std::sync::mpsc;
use std::sync::mpsc::Receiver;
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;
use std::time::Instant;

use skel_tui::Alerts;
use skel_tui::Event;
use skel_tui::Finish;
use skel_tui::Request;
use skel_tui::Session;
use skel_tui::Theme;
use skel_tui::Ui;

use scenes::Over;
use scenes::Play;
use scenes::Stage;

/// The terminal, with a person at it.
struct Live {
    ui: Ui,
    asked: Receiver<Request>,
    /// The answer to the approval that waits.
    allowed: Option<bool>,
}

fn main() -> io::Result<()> {
    let prompt = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let names = scenes::scenes::<Live>().map(|(name, _)| name).join(", ");
    let session = Session {
        version: "demo".into(),
        profile: "demo".into(),
        model: "scripted-model".into(),
        effort: Some("high".into()),
        efforts: scenes::efforts(),
        route: "nowhere · demo".into(),
        sandbox: "workspace-write".into(),
        approvals: "on-request".into(),
        cwd: std::env::current_dir()?,
        thread_id: "demo".into(),
        limit: Some(100_000),
        cue: Some(85),
        renews: true,
        compares: true,
        notes: vec![format!("this is a demo. Scenes: {names}")],
        motion: std::env::var_os("DEMO_STILL").is_none(),
        theme: match std::env::var("DEMO_THEME").as_deref() {
            Ok("dark") => Theme::Dark,
            Ok("light") => Theme::Light,
            Ok("terminal") => Theme::Terminal,
            _ => Theme::Auto,
        },
        prompt: (!prompt.is_empty()).then_some(prompt),
        alerts: Alerts {
            asked: true,
            ended: true,
            ..Alerts::default()
        },
        ..Session::default()
    };
    let (requests, asked) = mpsc::channel();
    let ui = skel_tui::start(session, move |request| {
        let _ = requests.send(request);
    })?;
    let mut play = Play::new(Live {
        ui,
        asked,
        allowed: None,
    });
    while next(&mut play).is_ok() {}
    Ok(())
}

/// Waits for what the person asks for next, and plays it.
fn next(play: &mut Play<Live>) -> Result<(), Over> {
    match play.stage.asked.recv() {
        Ok(Request::Say(text)) => play.turn(&text),
        Ok(Request::Compact) => play.compact(),
        Ok(Request::Quit | Request::Anew | Request::Instead(_) | Request::Lost) | Err(_) => {
            Err(Over::Left)
        }
        // The turn an answer was for is over.
        Ok(request) => play.stage.meanwhile(request).or(Ok(())),
    }
}

impl Stage for Live {
    fn show(&mut self, event: Event) {
        if matches!(event, Event::Ask(_)) {
            self.allowed = None;
        }
        self.ui.send(event);
    }

    fn wait(&mut self, millis: u64) -> Result<(), Over> {
        let until = Instant::now() + Duration::from_millis(millis);
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.asked.recv_timeout(left) {
                Ok(request) => self.meanwhile(request)?,
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => return Err(Over::Left),
            }
        }
    }

    fn allowed(&mut self) -> Option<bool> {
        self.allowed.take()
    }
}

impl Live {
    /// Takes a request that came while a turn runs.
    fn meanwhile(&mut self, request: Request) -> Result<(), Over> {
        match request {
            Request::Say(text) => self.show(Event::Heard(text)),
            Request::Interrupt => return Err(Over::Stopped),
            Request::Answer { allow, .. } => self.allowed = Some(allow),
            Request::Compact => self.show(Event::Note("the demo compacts between turns".into())),
            Request::Effort(effort) => self.show(Event::Effort(effort)),
            Request::ReadOnly(on) => self.show(Event::Permissions(skel_tui::Permissions {
                read_only: on,
                sandbox: if on { "read-only" } else { "workspace-write" }.into(),
                approvals: if on { "never" } else { "on-request" }.into(),
                ..Default::default()
            })),
            Request::Stop(id) => {
                let finish = Finish::Ran {
                    code: 143,
                    output: String::new(),
                    millis: 0,
                };
                self.show(Event::Finished { id, finish });
            }
            Request::Extension { .. } | Request::Alert(_) | Request::Resting(_) => {}
            Request::Compare => self.show(scenes::compared()),
            Request::Sessions => self.show(scenes::sessions()),
            Request::Quit | Request::Anew | Request::Instead(_) | Request::Lost => {
                return Err(Over::Left);
            }
        }
        Ok(())
    }
}
