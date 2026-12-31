//! What the keys do: over the message box while `?` is all there is in it, and as a dialog from
//! anywhere else.

use opencode_ui::palette::Pal;
use opencode_ui::palette::kit;
use opencode_ui::scroller::scroller;
use opencode_ui::style;
use opencode_ui::widgets::BODY_MED;
use opencode_ui::widgets::DialogKind;
use opencode_ui::widgets::DialogSize;
use opencode_ui::widgets::Fit;
use opencode_ui::widgets::button;
use opencode_ui::widgets::dialog_card;
use opencode_ui::widgets::dialog_window;
use opencode_ui::widgets::sized_modal;
use rune::Cx;
use rune::El;
use rune::Tx;
use rune::col;
use rune::row;
use rune::spacer;
use rune::text;
use rune_kit::ButtonVariant;

use crate::app::App;
use crate::app::KEYS;
use crate::keys::told;

/// The width from which they are in two columns.
const WIDE: f32 = 600.0;

fn one(p: &Pal, (keys, does): &(String, &str)) -> El {
    row()
        .w_full()
        .gap(10.0)
        .child(
            text(keys.clone())
                .font(style::UI_SMALL)
                .color(p.text)
                .w(84.0),
        )
        .child(
            text(*does)
                .font(style::UI_SMALL)
                .color(p.muted)
                .wrap()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

fn column(p: &Pal, keys: &[(String, &str)]) -> El {
    let own = col().grow(1.0).flex_basis(0.0).min_w(0.0).gap(4.0);
    own.children(keys.iter().map(|own| one(p, own)))
}

/// In a window with little room they scroll.
fn table(p: &Pal, width: f32, most: f32) -> El {
    let told = told();
    let all = match width >= WIDE {
        true => {
            let (left, right) = told.split_at(told.len() / 2);
            let both = row().w_full().gap(24.0).items_start();
            both.child(column(p, left)).child(column(p, right))
        }
        false => col().w_full().child(column(p, &told)),
    };
    let port = col().w_full().max_h(most).min_h(0.0);
    scroller(KEYS).build::<App>(p, port, all)
}

pub fn over_the_box(p: &Pal, width: f32, cx: &Cx<App>) -> El {
    col()
        .key("keys")
        .role("status")
        .label("Keyboard shortcuts")
        .w_full()
        .padding(12.0)
        .radius(style::COMPOSER_RADIUS)
        .fill(p.layer1)
        .child(table(p, width, cx.window_size().1 * 0.4))
}

pub fn dialog(p: &Pal, cx: &Cx<App>) -> Vec<El> {
    let close = |app: &mut App, tx: &mut Tx| {
        app.dialog = None;
        tx.instant();
    };
    let done = button("Close", ButtonVariant::Neutral)
        .on_press(close)
        .build(&kit(p))
        .key("keys-close")
        .autofocus();
    let card = dialog_card(p, DialogKind::Form)
        .key("keys")
        .label("Keyboard shortcuts")
        .modal_tx(true, close)
        .child(
            col()
                .w_full()
                .padding(16.0)
                .gap(10.0)
                .child(
                    text("Keyboard shortcuts")
                        .role("heading")
                        .font(BODY_MED)
                        .color(p.text),
                )
                .child(table(p, 0.0, cx.window_size().1 * 0.6)),
        )
        .child(row().w_full().px(16.0).pb(16.0).child(spacer()).child(done));
    let window = dialog_window(cx, 1.0);
    sized_modal("keys", p, DialogSize::Normal, Fit::Content, window, card)
}
