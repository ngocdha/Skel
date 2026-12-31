//! Skel's desktop window. It draws a session and leaves everything else to the engine,
//! `skel --window`, which it starts and talks to.

mod answers;
mod app;
mod card;
mod changes;
mod comfort;
mod deeds;
mod demo;
mod drafts;
mod editor;
mod engine;
mod errand;
mod feed;
mod find;
mod kept;
mod keys;
mod names;
mod narrow;
mod news;
mod notes;
mod output;
mod panel;
mod pasted;
mod peek;
mod prefs;
mod program;
mod prompts;
mod rail;
mod rich;
mod seen;
mod talk;
mod temp;
mod theme;
mod toast;
mod tree;
mod turns;
mod view;
mod words;
mod zoom;

use std::path::PathBuf;
use std::time::Duration;

use rune::AppSpec;
use rune::ColorScheme;

use crate::app::App;
use crate::prefs::Look;

/// The name of the desktop entry, which the desktop finds the window's icon by.
const ID: &str = "skel-desktop";

const USAGE: &str = "Usage: skel-desktop [--engine FILE] [FOLDER]

Open Skel in a window. FOLDER is the folder that a new session starts in.

  --engine FILE   run this skel, not the one next to skel-desktop or on the PATH
  --demo TURNS    show a made-up session, without starting skel
  --version       print the version
  --help          print this";

#[derive(Debug, Default, PartialEq)]
struct Args {
    engine: Option<PathBuf>,
    folder: Option<PathBuf>,
    /// The turns of a made-up session, and those that come in while it is looked at.
    demo: Option<(usize, usize)>,
}

#[derive(Debug, PartialEq)]
enum Asked {
    Window(Args),
    Say(String),
    Wrong(String),
}

fn asked(words: Vec<String>) -> Asked {
    let mut args = Args::default();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        let mut value = || words.next().ok_or_else(|| format!("{word} needs a value"));
        let done = match word.as_str() {
            "--help" | "-h" => return Asked::Say(USAGE.into()),
            "--version" | "-V" => {
                return Asked::Say(format!("skel-desktop {}", env!("CARGO_PKG_VERSION")));
            }
            "--engine" => value().map(|own| args.engine = Some(own.into())),
            "--demo" | "--stream" => value().and_then(|own| {
                let count = own.parse().map_err(|_| format!("{word} needs a number"))?;
                let (shown, coming) = args.demo.get_or_insert((0, 0));
                *(if word == "--demo" { shown } else { coming }) = count;
                Ok(())
            }),
            own if own.starts_with('-') => Err(format!("unknown option {own}")),
            own if args.folder.is_none() => {
                args.folder = Some(own.into());
                Ok(())
            }
            own => Err(format!(
                "only one folder can be given, and {own} is a second one"
            )),
        };
        if let Err(why) = done {
            return Asked::Wrong(format!("{why}\n\n{USAGE}"));
        }
    }
    Asked::Window(args)
}

fn main() -> std::process::ExitCode {
    // glibc gives threads up to eight heaps a core, and each keeps what it once used.
    // SAFETY: it sets a number inside the allocator, before there is a second thread.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
    // Rune takes its own words first, in a build that has any.
    let args = match asked(rune::extra_args().to_vec()) {
        Asked::Window(args) => args,
        Asked::Say(words) => {
            println!("{words}");
            return std::process::ExitCode::SUCCESS;
        }
        Asked::Wrong(why) => {
            eprintln!("skel-desktop: {why}");
            return std::process::ExitCode::from(2);
        }
    };
    // SAFETY: nothing before this starts a thread.
    unsafe { temp::keep_apart() };
    theme::register();
    opencode_i18n_en();
    let folder = args
        .folder
        .map(|own| std::path::absolute(&own).unwrap_or(own));
    let mut state = App::new(engine::program(args.engine), folder);
    let demo = args.demo;
    if let Some((shown, coming)) = demo {
        state.show_demo(shown, coming);
    } else {
        state.alert = Some(Box::new(alert));
    }
    let window = window(state, demo.is_none());
    let handle = window.handle();
    let _ = rune_notify::register(&rune_notify::Identity::new(ID, "Skel"));
    rune_notify::on_click(move |click| match click.activation_token() {
        Some(token) => handle.activate(token),
        None => handle.focus(),
    });
    window.run();
    std::process::ExitCode::SUCCESS
}

/// Shows the person an alert on their desktop. A new one takes the place of the last, and `None`
/// takes that back.
fn alert(what: Option<(skel_events::Alert, String)>) {
    const ALERT: &str = "skel";
    match what {
        Some((alert, folder)) => {
            let own = rune_notify::Notification::new(ALERT, alert.words());
            rune_notify::post(&own.body(folder));
        }
        None => rune_notify::remove(&[ALERT]),
    }
}

/// The words that OpenCode's widgets bring are English, as Skel's own are.
fn opencode_i18n_en() {
    opencode_i18n::set_locale("en");
}

/// The window around `state`. It looks for sessions and profiles once it is there, if it `looks`.
fn window(state: App, looks: bool) -> rune::App<App> {
    let look = state.prefs.look;
    let spec = AppSpec {
        min_size: Some((prefs::LEAST.0.into(), prefs::LEAST.1.into())),
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(app::setup),
        poll: Some(app::poll),
        on_key: Some(app::on_key),
        ..AppSpec::new(
            "Skel",
            state.prefs.opens_at(),
            || unreachable!("the state is given"),
            view::root,
        )
    };
    rune::set_app_id(ID);
    // The desktop entry has it too, where that is installed.
    let _ = rune::set_app_icon(include_bytes!("../assets/skel-desktop.png").as_slice());
    let mut window = rune::App::new(spec).init(move || state);
    match look {
        // It follows the system by itself.
        Look::System => {}
        Look::Light => window = window.color_scheme(ColorScheme::Light),
        Look::Dark => window = window.color_scheme(ColorScheme::Dark),
    }
    // Else nothing behind it could show through the list of sessions.
    window = window.transparent(true);
    let handle = window.handle();
    signals(window.handle());
    // Its own top row is the title bar, and the system's three buttons are drawn into that.
    #[cfg(target_os = "macos")]
    let window = window
        .titlebar(rune::Titlebar::new(view::parts::TOP))
        .on_quit_request_with_reason(app::on_quit_request);
    window
        .tab_visits_controls(true)
        .on_focus(app::on_focus)
        .on_visibility(app::on_visibility)
        .on_close_request(app::on_close)
        // An engine that does not end is made to, and only then may this process go.
        .on_quit_cleanup(engine::ENDS + Duration::from_secs(2), app::on_quit)
        // It only draws what others do, so nobody misses the frames.
        .ambient_fps(60.0)
        .unfocused_fps(30.0)
        .on_ready(move |_| {
            if looks {
                handle.update(|app, tx| {
                    app.fit_screen(tx);
                    app.look();
                });
            }
        })
}

/// A signal ends the window as its close button does, but without a question. Another one ends it
/// at once, and the engine with it, which reads the end of its pipe.
fn signals(window: rune::AppHandle<App>) {
    // SAFETY: the set is filled before it is used, and this runs before there is a second thread
    // of this program's own, so that every one after it has the signals blocked.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for own in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            // One that is ignored stays so, as `nohup` wants it.
            let mut now: libc::sigaction = std::mem::zeroed();
            libc::sigaction(own, std::ptr::null(), &mut now);
            if now.sa_sigaction != libc::SIG_IGN {
                libc::sigaddset(&mut set, own);
            }
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    let wait = move || {
        let mut signal = 0;
        // SAFETY: both are valid for as long as it waits.
        unsafe { libc::sigwait(&set, &mut signal) };
        signal
    };
    let named = std::thread::Builder::new().name("skel-signals".into());
    let _ = named.spawn(move || {
        wait();
        window.quit();
        let signal = wait();
        // SAFETY: it ends this process, whatever the others do.
        unsafe { libc::_exit(128 + signal) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(words: &[&str]) -> Asked {
        asked(words.iter().map(ToString::to_string).collect())
    }

    #[test]
    fn the_command_line_is_understood_or_refused() {
        assert_eq!(of(&[]), Asked::Window(Args::default()));
        let own = Args {
            engine: Some("/b/skel".into()),
            folder: Some("w".into()),
            demo: None,
        };
        assert_eq!(of(&["--engine", "/b/skel", "w"]), Asked::Window(own));
        let own = Args {
            demo: Some((3, 2)),
            ..Args::default()
        };
        assert_eq!(of(&["--stream", "2", "--demo", "3"]), Asked::Window(own));
        assert!(matches!(of(&["--help", "--nonsense"]), Asked::Say(_)));
        for wrong in [
            &["--engine"][..],
            &["--demo", "x"],
            &["--nonsense"],
            &["a", "b"],
        ] {
            assert!(matches!(of(wrong), Asked::Wrong(_)), "{wrong:?}");
        }
    }
}
