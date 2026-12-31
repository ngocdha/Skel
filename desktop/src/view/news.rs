//! The mark over what is new in the session since the person looked: a line across it, and at its top a
//! button that goes there while the line is further up.

use opencode_ui::focus::FocusExt;
use opencode_ui::palette::Elevate as _;
use opencode_ui::palette::Pal;
use opencode_ui::style;
use rune::Cx;
use rune::El;
use rune::el;
use rune::icon;
use rune::row;
use rune::text;
use rune_theme_opencode::icons;

use crate::app::App;
use crate::news::Mark;

const WORDS: &str = "New since you last looked";
/// How high the line with its words is, and the button.
const HIGH: f32 = 16.0;
const BUTTON: [f32; 2] = [204.0, 28.0];

pub fn view(app: &App, p: &Pal, cx: &mut Cx<App>) -> Option<El> {
    let of = app.new_from()?;
    let name = app.talk.as_ref()?.feed.name();
    let [left, top, width, height] = cx.window_layout(&format!("scroll-{name}"))?;
    let line = cx.window_layout(of);
    if app.covered() {
        return None;
    }
    if let Some([x, y, across, _]) = line
        && y >= top
        && y <= top + height
    {
        // It lies in the room over the row, and takes none.
        let words = text(WORDS).font(style::UI_SMALL).color(p.accent);
        let rule = || el().h(1.0).grow(1.0).fill(p.accent.alpha(0.5));
        let own = row()
            .key("news")
            .role("separator")
            .label(WORDS)
            .size(across, HIGH)
            .gap(8.0)
            .center_y()
            .child(rule())
            .child(words)
            .child(rule());
        return Some(own.absolute(x, y - HIGH / 2.0));
    }
    if app.news_mark() != Some(Mark::Above) {
        return None;
    }
    let [wide, high] = BUTTON;
    let own = row()
        .key("news-button")
        .role("button")
        .label(format!("{WORDS}. Go there"))
        .size(wide, high)
        .gap(6.0)
        .center()
        .radius(high / 2.0)
        .fill(p.layer1)
        .elevate(p.floating)
        .focusable(true)
        .keyboard_focus_only()
        .preserve_focus_on_press(true)
        .focus_default(p)
        .hover(p.hover)
        .on_press(App::go_to_news)
        .child(icon(&icons::ARROW_UP, 14.0).color(p.icon_muted))
        .child(text(WORDS).font(style::UI_SMALL).color(p.text));
    Some(own.absolute(left + (width - wide) / 2.0, top + 8.0))
}
