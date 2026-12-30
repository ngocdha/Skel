//! How large the window is drawn: the size the person chose with the keys, times the text size of
//! their system, and no larger than the window has room for.

use std::cell::Cell;

/// The sizes that the keys go through, in percent.
const STEPS: [u16; 8] = [80, 90, 100, 110, 125, 150, 175, 200];
pub const NORMAL: u16 = 100;
const SMALLEST: u16 = STEPS[0];
const LARGEST: u16 = STEPS[STEPS.len() - 1];

/// The text size of a system, where it is one that can be drawn.
const SYSTEM: (f32, f32) = (0.5, 3.0);
/// Both together. Beyond this little of a window is left to read in.
const DRAWN: (f32, f32) = (0.5, 3.0);

/// The fewest points across and down that a larger size leaves a window. A question has to be seen
/// to be answered, and one with four answers takes this much. It is half of the window as it opens,
/// which so can be drawn at the largest step.
const ROOM: (f32, f32) = (320.0, 380.0);

/// The size that a file names. Anything but a number is the normal size.
pub fn read(value: &serde_json::Value) -> u16 {
    match value.as_f64() {
        Some(own) if own.is_finite() => own.round().clamp(SMALLEST.into(), LARGEST.into()) as u16,
        _ => NORMAL,
    }
}

/// The next size, larger or smaller. It stops at both ends.
fn step(zoom: u16, larger: bool) -> u16 {
    let next = match larger {
        true => STEPS.into_iter().find(|own| *own > zoom),
        false => STEPS.into_iter().rev().find(|own| *own < zoom),
    };
    next.unwrap_or(if larger { LARGEST } else { SMALLEST })
}

/// What the window is drawn at, for the person's size and what the system says of its text.
fn drawn(zoom: u16, system: f32) -> f32 {
    let system = match system.is_finite() && system > 0.0 {
        true => system.clamp(SYSTEM.0, SYSTEM.1),
        false => 1.0,
    };
    let own = f32::from(zoom.clamp(SMALLEST, LARGEST)) / 100.0;
    (own * system).clamp(DRAWN.0, DRAWN.1)
}

/// Tells how large the window is. The toolkit says only what is left of it at the size it is
/// drawn at, and takes a new size at once or a little later.
#[derive(Debug)]
pub struct Fit {
    /// What this said the last time.
    said: Cell<f32>,
    /// What the window was drawn at then.
    held: Cell<f32>,
    /// The pixels to a point of the screen itself.
    screen: Cell<f32>,
    window: Cell<(f32, f32)>,
    /// What the system said of its text then.
    system: Cell<f32>,
}

impl Default for Fit {
    fn default() -> Self {
        Self {
            said: Cell::new(1.0),
            held: Cell::new(1.0),
            screen: Cell::new(0.0),
            window: Cell::new((0.0, 0.0)),
            system: Cell::new(1.0),
        }
    }
}

impl Fit {
    /// How large the window is, in points of the screen.
    pub fn window(&self) -> (f32, f32) {
        self.window.get()
    }

    /// The size to draw at now, for the person's size and what the system says of its text.
    /// `left` is the points that the window has at the size it is drawn at, and `scale` the pixels
    /// to one of them.
    pub fn at(&self, zoom: u16, system: f32, left: (f32, f32), scale: f32) -> f32 {
        let (said, held, screen) = (self.said.get(), self.held.get(), self.screen.get());
        // It is drawn at what was said last. Where the pixels say that it is still as before, the
        // toolkit has not taken that yet.
        let still = (scale / held - screen).abs() <= screen * 1e-4;
        let now = if said != held && still { held } else { said };
        self.held.set(now);
        if scale.is_finite() && scale > 0.0 {
            self.screen.set(scale / now);
        }
        let window = (left.0 * now, left.1 * now);
        let known = self.window.get();
        // The same window comes back a hair off, which must not draw it anew for ever.
        if (window.0 - known.0).abs() > 0.05 || (window.1 - known.1).abs() > 0.05 {
            self.window.set(window);
        }
        self.system.set(system);
        let drawn = self.within(drawn(zoom, system));
        self.said.set(drawn);
        drawn
    }

    /// `asked`, or the largest size that leaves the window its `ROOM`. A window that is too small
    /// at the normal size is not drawn smaller for that.
    fn within(&self, asked: f32) -> f32 {
        let (across, down) = self.window.get();
        let most = (across / ROOM.0).min(down / ROOM.1);
        match most.is_finite() {
            true => asked.min(most.max(1.0)),
            false => asked,
        }
    }

    /// The size that a key leads to from `zoom`: the next step at which this window is drawn
    /// differently. Where there is none, the size stays, so that no key is pressed for nothing.
    pub fn step(&self, zoom: u16, larger: bool) -> u16 {
        let shown = |zoom: u16| self.within(drawn(zoom, self.system.get()));
        let mut next = zoom;
        loop {
            let to = step(next, larger);
            if to == next {
                return zoom;
            }
            next = to;
            if shown(next) != shown(zoom) {
                return next;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_keys_go_through_the_steps_and_stop_at_both_ends() {
        let mut zoom = NORMAL;
        let mut up = vec![];
        for _ in 0..7 {
            zoom = step(zoom, true);
            up.push(zoom);
        }
        assert_eq!(up, [110, 125, 150, 175, 200, 200, 200]);
        let mut down = vec![];
        for _ in 0..9 {
            zoom = step(zoom, false);
            down.push(zoom);
        }
        assert_eq!(down, [175, 150, 125, 110, 100, 90, 80, 80, 80]);
        // From a size that is no step, the next one is.
        assert_eq!((step(130, true), step(130, false)), (150, 125));
        assert_eq!((step(0, false), step(u16::MAX, true)), (80, 200));
    }

    #[test]
    fn a_file_names_a_size_within_the_steps_or_none() {
        for (said, zoom) in [
            (json!(125), 125),
            (json!(124.6), 125),
            (json!(9), 80),
            (json!(1.25), 80),
            (json!(-5), 80),
            (json!(900), 200),
            (json!(1e300), 200),
            (json!("150"), 100),
            (json!(null), 100),
            (json!([150]), 100),
            (json!(true), 100),
        ] {
            assert_eq!(read(&said), zoom, "{said}");
        }
    }

    #[test]
    fn the_text_size_of_the_system_counts_where_it_is_one() {
        assert_eq!(drawn(100, 1.0), 1.0);
        assert_eq!(drawn(125, 1.0), 1.25);
        assert_eq!(drawn(100, 1.5), 1.5);
        assert_eq!(drawn(200, 1.5), 3.0);
        assert_eq!(drawn(80, 1.25), 1.0);
        // Nonsense from the system is no size at all.
        for system in [0.0, -2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(drawn(150, system), 1.5, "{system}");
        }
        // Neither can make the window unreadable.
        assert_eq!(drawn(200, 5.0), 3.0);
        assert_eq!(drawn(80, 0.01), 0.5);
        assert_eq!(drawn(u16::MAX, 1.0), 2.0);
        assert_eq!(drawn(0, 1.0), 0.8);
    }

    /// A window as the toolkit has it: its points, the pixels to one, and the size it is drawn at.
    struct Toolkit {
        window: (f32, f32),
        screen: f32,
        drawn: f32,
    }

    impl Toolkit {
        fn new(window: (f32, f32)) -> Self {
            Self {
                window,
                screen: 1.0,
                drawn: 1.0,
            }
        }

        /// Asks for the size, as a view does when it is drawn.
        fn asks(&self, fit: &Fit, zoom: u16, system: f32) -> f32 {
            let left = (self.window.0 / self.drawn, self.window.1 / self.drawn);
            fit.at(zoom, system, left, self.screen * self.drawn)
        }

        /// Draws the window for as long as its size changes, and says how often that was.
        fn settles(&mut self, fit: &Fit, zoom: u16, system: f32) -> usize {
            for runs in 1..10 {
                let drawn = self.asks(fit, zoom, system);
                if drawn.to_bits() == self.drawn.to_bits() {
                    return runs;
                }
                self.drawn = drawn;
            }
            panic!("{zoom} in {:?} never settles", self.window);
        }
    }

    #[test]
    fn a_window_is_drawn_no_larger_than_it_has_room_for() {
        for (zoom, system, window, drawn) in [
            (200, 1.0, (1100.0, 760.0), 2.0),
            (200, 1.0, (640.0, 760.0), 2.0),
            (200, 1.5, (1100.0, 760.0), 2.0),
            (200, 1.5, (1100.0, 1140.0), 3.0),
            (200, 1.0, (480.0, 760.0), 1.5),
            (200, 1.0, (1100.0, 570.0), 1.5),
            (125, 1.0, (480.0, 760.0), 1.25),
            // The smallest window has no room to give, and one below that is not drawn smaller.
            (200, 1.0, (420.0, 400.0), 400.0 / 380.0),
            (200, 1.0, (200.0, 200.0), 1.0),
            (80, 1.0, (200.0, 200.0), 0.8),
            (80, 0.5, (1100.0, 760.0), 0.5),
        ] {
            let (fit, mut toolkit) = (Fit::default(), Toolkit::new(window));
            let runs = toolkit.settles(&fit, zoom, system);
            assert_eq!(toolkit.drawn, drawn, "{zoom} at {system} in {window:?}");
            assert!(runs <= 2, "{zoom} at {system} in {window:?} took {runs}");
        }
    }

    #[test]
    fn the_size_follows_the_window_and_settles_at_once() {
        let (fit, mut toolkit) = (Fit::default(), Toolkit::new((1100.0, 760.0)));
        // A window that is dragged narrower and wider again, by odd amounts.
        let widths = (0..400).map(|step| 1100.0 - 1.7 * step as f32);
        for across in widths.clone().chain(widths.rev()) {
            toolkit.window.0 = across;
            let runs = toolkit.settles(&fit, 200, 1.0);
            let most = (across / ROOM.0).clamp(1.0, 2.0);
            assert!((toolkit.drawn - most).abs() < 1e-3, "{across}");
            assert!(runs <= 2, "{across} took {runs}");
            // Drawn again without a change, it stays as it is to the last bit.
            assert_eq!(toolkit.settles(&fit, 200, 1.0), 1, "{across}");
        }
        // Nonsense from the toolkit is no window, and leaves the one that is known.
        assert_eq!(fit.at(200, 1.0, (f32::NAN, f32::INFINITY), f32::NAN), 2.0);
        assert_eq!(Fit::default().at(150, 1.0, (f32::NAN, 0.0), 0.0), 1.0);
    }

    #[test]
    fn a_size_that_the_toolkit_takes_late_does_not_mislead() {
        // Every size is asked for a few times before the toolkit draws at it.
        let (fit, mut toolkit) = (Fit::default(), Toolkit::new((700.0, 760.0)));
        for (zoom, system, drawn) in [
            (150, 1.0, 1.5),
            (200, 1.0, 2.0),
            (200, 1.5, 2.0),
            (80, 1.0, 0.8),
            (200, 1.0, 2.0),
            (100, 1.0, 1.0),
        ] {
            for late in 0..3 {
                let said = toolkit.asks(&fit, zoom, system);
                assert_eq!(said, drawn, "{zoom} at {system}, {late} late");
            }
            assert!(toolkit.settles(&fit, zoom, system) <= 2, "{zoom}");
            assert_eq!(toolkit.drawn, drawn, "{zoom} at {system}");
        }
        // The window goes to a screen with more pixels to a point, and nothing changes.
        toolkit.settles(&fit, 200, 1.0);
        for screen in [1.5, 2.0, 1.25, 1.0] {
            toolkit.screen = screen;
            assert_eq!(toolkit.settles(&fit, 200, 1.0), 1, "{screen}");
            assert_eq!(toolkit.drawn, 2.0, "{screen}");
        }
        // And it is made narrower there while a size is taken late.
        toolkit.screen = 1.5;
        toolkit.settles(&fit, 200, 1.0);
        toolkit.window.0 = 480.0;
        assert_eq!(toolkit.asks(&fit, 200, 1.0), 1.5);
        assert_eq!(toolkit.asks(&fit, 200, 1.0), 1.5);
        toolkit.settles(&fit, 200, 1.0);
        assert_eq!(toolkit.drawn, 1.5);
    }

    /// The sizes that the key for larger or smaller goes through in a window, from `zoom` on.
    fn pressed(window: (f32, f32), system: f32, mut zoom: u16, larger: bool) -> Vec<u16> {
        let (fit, mut toolkit) = (Fit::default(), Toolkit::new(window));
        let mut all = vec![];
        for _ in 0..9 {
            toolkit.settles(&fit, zoom, system);
            zoom = fit.step(zoom, larger);
            all.push(zoom);
        }
        all.dedup();
        all
    }

    #[test]
    fn a_key_goes_to_the_next_size_that_looks_different() {
        let usual = (1100.0, 760.0);
        assert_eq!(pressed(usual, 1.0, 100, true), [110, 125, 150, 175, 200]);
        assert_eq!(
            pressed(usual, 1.0, 200, false),
            [175, 150, 125, 110, 100, 90, 80]
        );
        // A narrow window is drawn at one and a half at the most. No key goes on from there for
        // nothing, and the way back begins at what is seen.
        let narrow = (480.0, 760.0);
        assert_eq!(pressed(narrow, 1.0, 100, true), [110, 125, 150]);
        assert_eq!(pressed(narrow, 1.0, 200, false), [125, 110, 100, 90, 80]);
        // The last step that shows is taken, though it is not drawn in full.
        assert_eq!(pressed((450.0, 760.0), 1.0, 125, true), [150]);
        assert_eq!(
            pressed((450.0, 760.0), 1.0, 150, false),
            [125, 110, 100, 90, 80]
        );
        // The same where the text size of the system fills the window's room, or is below
        // anything that is drawn.
        assert_eq!(pressed(usual, 1.5, 100, true), [110, 125, 150]);
        assert_eq!(pressed(usual, 1.5, 200, false), [125, 110, 100, 90, 80]);
        assert_eq!(pressed(usual, 0.5, 125, false), [110, 100]);
        assert_eq!(pressed(usual, 0.5, 80, true), [110, 125, 150, 175, 200]);
        // A window that has no room at all stays at its normal size, and can still be drawn smaller.
        assert_eq!(pressed((420.0, 380.0), 1.0, 100, true), [100]);
        assert_eq!(pressed((420.0, 380.0), 1.0, 100, false), [90, 80]);
    }
}
