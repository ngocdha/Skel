//! The changes of the session, as the right side of the window shows them.

use std::rc::Rc;

use opencode_code_view::diff::DiffViewer;
use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::style;
use opencode_ui::widgets::BODY;
use opencode_ui::widgets::button;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;
use rune_kit::SegmentedControl;
use rune_kit::diff::DiffMode;

use crate::app::App;
use crate::app::LINES;
use crate::app::Stage;
use crate::notes::Beside;

/// What is chosen about them, in the top row of the right side.
pub fn tools(app: &App, p: &Pal) -> Vec<El> {
    let split = app.changes_shown.state.mode() == DiffMode::Split;
    let modes = SegmentedControl::new(&["Unified", "Split"], Some(usize::from(split)))
        .on_pick(|app: &mut App, at: usize, tx: &mut Tx| {
            let mode = if at == 1 {
                DiffMode::Split
            } else {
                DiffMode::Unified
            };
            app.changes_shown.set_mode(mode);
            tx.instant();
        })
        .build(&kit(p))
        .key("changes-mode");
    vec![modes]
}

/// What was changed since the session was opened here, under that row.
pub fn body(app: &App, p: &Pal) -> Vec<El> {
    let empty = app.talk.as_ref().is_none_or(|talk| talk.changes.is_empty());
    let body = match empty {
        true => col().grow(1.0).w_full().center().px(24.0).child(
            text("Nothing was changed since this session was opened here.")
                .font(BODY)
                .color(p.muted)
                .wrap(),
        ),
        false => lines(app, p).child(
            DiffViewer::new(
                "changes-view",
                |app: &App| &app.changes_shown,
                |app: &mut App| &mut app.changes_shown,
            )
            .overview(false)
            .notes(Rc::new(Beside))
            .build(app, p),
        ),
    };
    let mut all = vec![body];
    all.extend((app.lines_have_keys && !empty).then(|| hint(p)));
    all.extend(comments(app, p));
    all
}

/// Around the lines of the changes: the place that the keys are in, for all of them.
fn lines(app: &App, p: &Pal) -> El {
    let own = col()
        .key(LINES)
        .role("document")
        .label("Changed lines")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .focusable(true)
        .keyboard_focus_only()
        .focus_inset(p)
        .on_key(App::changes_key)
        .on_focus_within_change(App::lines_have);
    match app.changes_shown.state.cursor_key() {
        Some(line) => own.active_descendant(line),
        None => own,
    }
}

/// What the keys do in the changes.
fn hint(p: &Pal) -> El {
    let words = "↑ ↓ line · [ ] file · shift+↑ ↓ several · enter comments";
    let words = text(words).font(style::UI_SMALL).color(p.muted).truncate();
    row()
        .key("changes-hint")
        .w_full()
        .px(12.0)
        .py(6.0)
        .child(words)
}

/// What becomes of the comments on the changes, while there are any.
fn comments(app: &App, p: &Pal) -> Option<El> {
    let count = app.notes.len() + usize::from(app.notes.writes.is_some());
    if count == 0 || app.stage != Stage::Live {
        return None;
    }
    let words = match count {
        1 => "Send the comment".to_owned(),
        count => format!("Send {count} comments"),
    };
    let send = button(words, ButtonVariant::Contrast)
        .on_press(App::send_notes)
        .build(&kit(p))
        .key("notes-send");
    let bar = row().key("notes-bar").w_full().px(12.0).py(8.0).center_y();
    let bar = bar.border_sides([1.0, 0.0, 0.0, 0.0], p.border_muted);
    Some(bar.child(spacer()).child(send))
}
