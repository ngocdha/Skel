//! Skel's desktop window.

mod app;
mod demo;
mod feed;
mod theme;

use opencode_ui::palette::pal;
use rune::AppSpec;
use rune::Cx;
use rune::El;
use rune::col;

use crate::app::App;

fn view(app: &App, cx: &mut Cx<App>) -> El {
    cx.zoom(1.0);
    opencode_ui::scroller::set_device_scale(cx.env().scale);
    opencode_ui::keycap::set_scale(cx.env().scale);
    opencode_ui::themes::set_active(theme::SKEL);
    let p = &pal(cx.system_dark());
    let id = app.feed.name().to_owned();
    col()
        .key("zoom")
        .w_full()
        .h_full()
        .fill(p.bg_base)
        .child(session_view::read_only(
            app,
            p,
            &id,
            Some(app.feed.transcript()),
        ))
        .children(session_view::overlays(app, p, cx))
}

fn main() {
    theme::register();
    let args = rune::extra_args();
    let number = |name: &str| {
        let at = args.iter().position(|arg| arg == name)?;
        args.get(at + 1)?.parse::<usize>().ok()
    };
    let (turns, stream) = (
        number("--demo").unwrap_or(1),
        number("--stream").unwrap_or(0),
    );
    let spec = AppSpec {
        min_size: Some((420.0, 400.0)),
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(app::setup),
        poll: Some(app::poll),
        ..AppSpec::new("Skel", (1100.0, 760.0), App::new, view)
    };
    rune::App::new(spec)
        .init(move || {
            let mut app = App::new();
            app.show_demo(turns);
            app.coming = (turns..turns + stream).flat_map(demo::turn).collect();
            app
        })
        .run();
}
