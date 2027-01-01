//! The light that goes round the message box while Skel works, and only then: the one thing in the
//! window that is there for its looks. It stands still where the system asks for less motion.

use opencode_ui::palette::Pal;
use rune::Color;
use rune::El;
use rune::LoopSpec;
use rune::el;
use rune::row;
use session_view::composer;

use crate::app::App;
use crate::talk::Talk;

/// How far it reaches out from under the box.
const REACH: f32 = 1.5;
/// How long it takes to go round, in seconds.
const ROUND: f64 = 9.0;

/// The message box, with its light where there is one.
pub fn composer(app: &App, p: &Pal) -> El {
    let mut own = composer::composer(app, p);
    let live = composer::ready(app) || composer::stopping(app);
    plain(&mut own, p, live);
    let mut own = pastes(own);
    if !p.dark {
        // It has the page's own colour there, and is to stand out as what is written on.
        own = own.fill(p.bg_base.mix(Color::WHITE, 0.6));
    }
    if p.forced {
        // Its own edge is a shadow, which is too faint for a system that asks for more contrast.
        own = own.border(1.0, p.border);
    }
    row()
        .key("lit")
        .w_full()
        .children(shines(app).then(|| light(p)))
        .child(own)
}

/// The button that sends or stops, round and of one colour: as it comes it has a shine from above and
/// a raised edge. With nothing to send it is as quiet as the box.
fn plain(at: &mut El, p: &Pal, live: bool) {
    if at.key_ref() != Some("submit") {
        return at.children.iter_mut().for_each(|own| plain(own, p, live));
    }
    let mut own = std::mem::replace(at, el());
    if !live {
        own = own.fill(p.layer3);
        let glyphs = std::mem::take(&mut own.children).into_iter();
        own.children = glyphs.map(|glyph| glyph.color(p.faint)).collect();
    }
    own.vis.cold_mut().shadows.make_mut().clear();
    let none = Color::TRANSPARENT;
    *at = own.radius(14.0).gradient(none, none);
}

/// Has the window take what is pasted into the box, before the box does.
fn pastes(mut at: El) -> El {
    if at.key_ref() == Some("prompt") {
        return at.on_input_paste(App::takes_paste);
    }
    let all = std::mem::take(&mut at.children).into_iter();
    at.children = all.map(pastes).collect();
    at
}

/// Not while a question waits: then it is the person's turn.
fn shines(app: &App) -> bool {
    let works = |talk: &Talk| talk.running() && !talk.held_up();
    !app.prefs.minimal && app.talk.as_ref().is_some_and(works)
}

/// It goes clockwise, so its front is where the colours end: sharp there, and long behind.
fn light(p: &Pal) -> El {
    let out = Some(-REACH);
    // Faint, and of two hues only, so that it is seen beside what is read and does not draw the eye.
    let at = |hue: Color, part: f32| hue.alpha(part);
    let between = p.info.mix(p.accent, 0.5);
    let stops = [
        (0.0, at(p.info, 0.0)),
        (0.4, at(p.info, 0.0)),
        (0.7, at(p.info, 0.35)),
        (0.85, at(between, 0.45)),
        (0.96, at(p.accent, 0.6)),
        (1.0, at(p.accent, 0.0)),
    ];
    el().key("light")
        .pin(out, out, out, out)
        .radius(composer::RADIUS + REACH)
        .conic_gradient([0.5, 0.5], 0.0, stops)
        .looping(LoopSpec::conic_angle(ROUND))
        .a11y_hidden()
}
