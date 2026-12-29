//! The right side of the window: what is shown beside the session, or over it where there is no room.

use opencode_ui::palette::Pal;
use opencode_ui::style;
use rune::El;
use rune::col;
use rune::spacer;
use rune::text;

use super::changes;
use super::parts;
use crate::app::App;

/// The share of a wide window that it takes.
pub const SHARE: f32 = 0.46;

pub fn view(app: &App, p: &Pal) -> El {
    // In a narrow window it lies over all of it.
    let bar = parts::top_row(app, !app.wide())
        .child(
            text("Changes")
                .role("heading")
                .font(style::UI_MED)
                .color(p.text),
        )
        .child(spacer())
        .children(changes::tools(app, p))
        .child(parts::close_button(
            p,
            "changes-close",
            "Close the changes",
            App::toggle_changes,
        ));
    col()
        .key("changes-panel")
        .role("region")
        .label("Changes")
        .h_full()
        .fill(p.bg_base)
        .border_sides([0.0, 0.0, 0.0, 1.0], p.border_muted)
        .child(bar)
        .children(changes::body(app, p))
}
