//! The palette, taken from Skel's logo, and how styled lines reach a terminal.
//!
//! Text keeps the terminal's own foreground, so it reads on any theme. Colour carries meaning
//! only. Where the ground is known each colour has a shade for it, with a contrast of at least
//! 4.5 to 1 (WCAG's for text) on the grounds in common use. Where it is not, a mid tone stands
//! out on a dark and on a light one alike, though less.

use std::fmt::Write as _;
use std::hash::Hash;
use std::hash::Hasher;

use serde::Deserialize;
use serde::Serialize;
use skel_events::palette;

use crate::Theme;
use crate::text;
use crate::text::Hue;
use crate::text::Line;
use crate::text::Link;
use crate::text::Style;

/// The signs, one for each state and the same everywhere. What is the person's: the logo's
/// axis.
pub(crate) const AXIS: &str = "╱ ";
/// The marked row of a list or a card, which Enter takes.
pub(crate) const MARK: &str = "› ";
pub(crate) const DONE: &str = "✓ ";
pub(crate) const FAILED: &str = "✗ ";
/// Stopped, or refused.
pub(crate) const STOPPED: &str = "□ ";
/// Still going.
pub(crate) const GOING: &str = "○ ";
/// Waits for the person.
pub(crate) const ASKS: &str = "▲ ";
/// The axis, swinging. It never lies flat, which would read as more of the rule it stands in.
pub(crate) const SPINNER: [&str; 4] = ["╱", "│", "╲", "│"];

pub(crate) const fn dim() -> Style {
    Style::new().with(text::DIM)
}
pub(crate) const fn bold() -> Style {
    Style::new().with(text::BOLD)
}
pub(crate) const fn italic() -> Style {
    Style::new().with(text::ITALIC)
}
pub(crate) const fn brand() -> Style {
    Style::new().fg(Hue::Rust)
}
pub(crate) const fn done() -> Style {
    Style::new().fg(Hue::Moss)
}
pub(crate) const fn failed() -> Style {
    Style::new().fg(Hue::Brick)
}
pub(crate) const fn waiting() -> Style {
    Style::new().fg(Hue::Ochre)
}
pub(crate) const fn code() -> Style {
    Style::new().fg(Hue::Slate)
}
pub(crate) const fn panel() -> Style {
    Style::new().on(Hue::Panel)
}

/// A line that a change adds.
pub(crate) const fn added() -> Style {
    Style::new().on(Hue::Added)
}
/// A line that it takes away.
pub(crate) const fn removed() -> Style {
    Style::new().on(Hue::Removed)
}

/// How many colours the terminal shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Depth {
    None,
    Ansi,
    Indexed,
    True,
}

/// How styles are written for one terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Paint {
    pub(crate) depth: Depth,
    /// Whether the ground is light. `None` when the terminal did not say: then nothing is drawn
    /// on a ground of its own.
    pub(crate) light: Option<bool>,
    /// The ground itself, where the terminal said it.
    #[serde(default)]
    pub(crate) ground: Option<[u8; 3]>,
}

impl Paint {
    pub(crate) fn detect(light: Option<bool>, ground: Option<[u8; 3]>) -> Self {
        Self {
            depth: depth(&|name| std::env::var(name).ok()),
            light,
            ground,
        }
    }

    /// As the person wants it, whatever the terminal said of itself.
    #[must_use]
    pub(crate) fn themed(self, theme: Theme) -> Self {
        // What the terminal said of its ground is of no use to someone who says otherwise.
        let on = |light: bool| Self {
            light: Some(light),
            ground: self.ground.filter(|_| self.light == Some(light)),
            ..self
        };
        match theme {
            Theme::Auto => self,
            Theme::Dark => on(false),
            Theme::Light => on(true),
            Theme::Terminal => Self {
                depth: self.depth.min(Depth::Ansi),
                ..self
            },
        }
    }

    /// Whether a panel can be drawn behind text.
    pub(crate) fn panels(self) -> bool {
        self.light.is_some() && matches!(self.depth, Depth::Indexed | Depth::True)
    }

    /// Whether the lines of a change can be drawn on a ground of their own. The darkest
    /// green of the 256 colours is too light for coloured text on it.
    fn tints(self) -> bool {
        self.light.is_some() && self.depth == Depth::True
    }

    /// The SGR codes for `hue` as a foreground.
    fn text(self, hue: Hue) -> Option<String> {
        // For each hue: a dark ground's shade, a light one's and the mid tone, then the same of
        // the 256 colours, then the terminal's own colour.
        let (shades, indexed, ansi) = match hue {
            // None of the sixteen is it. Yellow means a warning everywhere, which is Ochre's.
            Hue::Rust => (palette::RUST, [209, 94, 166], None),
            // Each of the others is a hue of its own, well away from Rust: at the size of one sign
            // a brick red ten degrees from the brand read as the brand. Brick leans to crimson and
            // Ochre to gold, which is also the brightest on a dark ground, since it waits for the
            // person.
            Hue::Moss => (palette::MOSS, [115, 22, 72], Some(32)),
            Hue::Ochre => (palette::OCHRE, [221, 58, 136], Some(33)),
            Hue::Brick => (palette::BRICK, [204, 124, 168], Some(31)),
            Hue::Slate => (palette::SLATE, [111, 25, 68], Some(36)),
            Hue::Panel | Hue::Added | Hue::AddedWords | Hue::Removed | Hue::RemovedWords => {
                return None;
            }
        };
        let at = match self.light {
            Some(false) => 0,
            Some(true) => 1,
            None => 2,
        };
        match self.depth {
            Depth::None => None,
            Depth::Ansi => ansi.map(|own: u8| own.to_string()),
            Depth::Indexed => Some(format!("38;5;{}", indexed[at])),
            Depth::True => Some(format!("38;2;{}", rgb(shades[at]))),
        }
    }

    /// The SGR codes for `hue` as a background, where one can be drawn.
    fn ground(self, hue: Hue) -> Option<String> {
        let light = usize::from(self.light?);
        let shades: [u32; 2] = match hue {
            Hue::Panel => return self.band(),
            Hue::Added => palette::ADDED,
            Hue::AddedWords => palette::ADDED_WORDS,
            Hue::Removed => palette::REMOVED,
            Hue::RemovedWords => palette::REMOVED_WORDS,
            Hue::Rust | Hue::Moss | Hue::Ochre | Hue::Brick | Hue::Slate => return None,
        };
        self.tints().then(|| format!("48;2;{}", rgb(shades[light])))
    }

    /// The SGR codes for the band behind the person's words: a step from the terminal's own ground,
    /// since a fixed shade is that of some theme, where nobody would see it.
    fn band(self) -> Option<String> {
        let light = self.light?;
        let step = |own: [u8; 3]| -> [u8; 3] {
            own.map(|own| match light {
                true => own - own / 14,
                false => own + (u8::MAX - own) / 12,
            })
        };
        let usual = if light { [0xFF; 3] } else { [0x1E; 3] };
        let [r, g, b] = step(self.ground.unwrap_or(usual));
        match self.depth {
            Depth::True => Some(format!("48;2;{r};{g};{b}")),
            Depth::Indexed => {
                // The nearest of the 24 greys, which begin at 8 and go up by ten.
                let grey = (u16::from(r) + u16::from(g) + u16::from(b)) / 3;
                Some(format!(
                    "48;5;{}",
                    232 + (grey.saturating_sub(3) / 10).min(23)
                ))
            }
            Depth::Ansi | Depth::None => None,
        }
    }

    /// The SGR codes for text that says less. A terminal's own faint text is as faint as it likes, on
    /// a light ground often too faint to read, so where the ground is known it has a shade.
    fn quiet(self) -> Option<String> {
        match (self.depth, self.light?) {
            (Depth::True, light) => {
                let shade = palette::QUIET[usize::from(light)];
                Some(format!("38;2;{}", rgb(shade)))
            }
            (Depth::Indexed, false) => Some("38;5;248".into()),
            (Depth::Indexed, true) => Some("38;5;240".into()),
            (Depth::Ansi | Depth::None, _) => None,
        }
    }

    /// The same on the band, which is a step lighter than a dark ground.
    fn quiet_on_band(self) -> Option<String> {
        match (self.depth, self.light?) {
            (Depth::True, false) => Some(format!("38;2;{}", rgb(palette::QUIET_ON_BAND))),
            (Depth::Indexed, false) => Some("38;5;250".into()),
            _ => self.quiet(),
        }
    }

    /// `line` as the terminal draws it, onto `out`; with `links`, a click opens what it leads to.
    pub(crate) fn put(self, out: &mut String, line: &Line, links: bool) {
        let mut filled = false;
        let mut open = None;
        // The look that the terminal writes in now. A text is in a span for each of its words, and
        // most of them look like the one before.
        let mut now = String::new();
        for span in &line.spans {
            let style = self.untinted(span.style);
            // The ground of a row goes on to the window's edge. The terminal fills it, so
            // no spaces are copied with the code, and it does so before the text: after a full
            // row it would erase the last column.
            if let Some(ground) = style.bg.filter(|_| !std::mem::replace(&mut filled, true))
                && let Some(ground) = self.ground(ground)
            {
                turn(out, &mut now, String::new());
                let _ = write!(out, "\x1b[{ground}m\x1b[K\x1b[0m");
            }
            let leads = style.link.filter(|_| links);
            if open != leads {
                lead(out, open, leads);
                open = leads;
            }
            turn(out, &mut now, self.codes(style));
            out.push_str(&span.content);
        }
        turn(out, &mut now, String::new());
        if open.is_some() {
            lead(out, open, None);
        }
    }

    /// `style` as it is without the ground of a changed line, where that cannot be drawn: the
    /// text says it with its own colour, and the words that changed are bold.
    fn untinted(self, style: Style) -> Style {
        let (look, marks) = match style.bg {
            Some(Hue::Added) => (done(), 0),
            Some(Hue::AddedWords) => (done(), text::BOLD),
            Some(Hue::Removed) => (failed(), 0),
            Some(Hue::RemovedWords) => (failed(), text::BOLD),
            _ => return style,
        };
        if self.tints() {
            style
        } else {
            look.with(marks)
        }
    }

    fn codes(self, style: Style) -> String {
        let marks = [
            (text::BOLD, "1"),
            (text::DIM, "2"),
            (text::ITALIC, "3"),
            (text::UNDERLINED, "4"),
            (text::REVERSED, "7"),
            (text::STRUCK, "9"),
        ];
        let quiet = match style.bg {
            Some(Hue::Panel) => self.quiet_on_band(),
            _ => self.quiet(),
        };
        let quiet = quiet.filter(|_| style.marks & text::DIM != 0);
        let mut codes: Vec<String> = marks
            .iter()
            .filter(|(mark, _)| style.marks & mark != 0)
            .filter(|(mark, _)| quiet.is_none() || *mark != text::DIM)
            .map(|(_, code)| (*code).to_string())
            .collect();
        // A colour says something, which it must not do faintly.
        if style.fg.is_none() {
            codes.extend(quiet);
        }
        codes.extend(style.fg.and_then(|hue| self.text(hue)));
        codes.extend(style.bg.and_then(|hue| self.ground(hue)));
        codes.join(";")
    }
}

/// The text from here on has the look of `codes`, and no longer that of `now`.
fn turn(out: &mut String, now: &mut String, codes: String) {
    if *now == codes {
        return;
    }
    if !now.is_empty() {
        out.push_str("\x1b[0m");
    }
    if !codes.is_empty() {
        let _ = write!(out, "\x1b[{codes}m");
    }
    *now = codes;
}

/// The text from here on leads to `to` and no longer to `from` (OSC 8). The rows of an address that
/// is broken are one link by their ID.
fn lead(out: &mut String, from: Option<Link>, to: Option<Link>) {
    match to {
        Some(link) => {
            let mut id = std::hash::DefaultHasher::new();
            link.address().hash(&mut id);
            let _ = write!(out, "\x1b]8;id={:x};{}\x1b\\", id.finish(), link.address());
        }
        None if from.is_some() => out.push_str("\x1b]8;;\x1b\\"),
        None => {}
    }
}

/// `0xRRGGBB` as SGR writes it.
fn rgb(shade: u32) -> String {
    let [_, r, g, b] = shade.to_be_bytes();
    format!("{r};{g};{b}")
}

/// Terminals that show every colour, by the names they give themselves in `TERM`.
const TRUE: [&str; 5] = ["kitty", "ghostty", "alacritty", "foot", "wezterm"];

/// `NO_COLOR` turns colour off; `COLORTERM` and `TERM` say how much of it there is.
fn depth(var: &dyn Fn(&str) -> Option<String>) -> Depth {
    let term = var("TERM").unwrap_or_default();
    if var("NO_COLOR").is_some_and(|value| !value.is_empty()) || term == "dumb" {
        return Depth::None;
    }
    let colorterm = var("COLORTERM").unwrap_or_default();
    if ["truecolor", "24bit"].contains(&colorterm.as_str()) || term.ends_with("-direct") {
        Depth::True
    } else if TRUE.iter().any(|name| term.contains(name)) {
        // SSH and sudo pass on `TERM` alone.
        Depth::True
    } else if term.contains("256color") || !colorterm.is_empty() {
        Depth::Indexed
    } else {
        Depth::Ansi
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_says_how_many_colours_there_are() {
        let with = |vars: &'static [(&str, &str)]| {
            depth(&move |name| {
                let found = vars.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).to_string())
            })
        };
        assert_eq!(with(&[("TERM", "xterm")]), Depth::Ansi);
        assert_eq!(with(&[("TERM", "xterm-256color")]), Depth::Indexed);
        assert_eq!(with(&[("TERM", "xterm-kitty")]), Depth::True);
        assert_eq!(
            with(&[("TERM", "xterm-256color"), ("COLORTERM", "truecolor")]),
            Depth::True
        );
        assert_eq!(
            with(&[("COLORTERM", "truecolor"), ("NO_COLOR", "1")]),
            Depth::None
        );
        assert_eq!(with(&[("TERM", "xterm"), ("NO_COLOR", "")]), Depth::Ansi);
    }

    #[test]
    fn a_panel_needs_a_known_ground() {
        let line = Line::styled("hi", panel());
        let shown = |light, depth| {
            let mut out = String::new();
            let ground = None;
            Paint {
                depth,
                light,
                ground,
            }
            .put(&mut out, &line, false);
            out
        };
        assert_eq!(shown(None, Depth::True), "hi");
        assert_eq!(shown(Some(false), Depth::Ansi), "hi");
        assert_eq!(
            shown(Some(false), Depth::True),
            "\x1b[48;2;48;48;48m\x1b[K\x1b[0m\x1b[48;2;48;48;48mhi\x1b[0m"
        );
        assert!(shown(Some(true), Depth::Indexed).ends_with("\x1b[48;5;255mhi\x1b[0m"));
    }

    #[test]
    fn a_link_is_closed_in_its_row_and_sent_only_where_it_is_wanted() {
        let to = |address| Style::new().to(Link::new(address));
        let line = Line::from(vec![
            text::Span::raw("see "),
            text::Span::styled("a", to("https://e.com/a").with(text::BOLD)),
            text::Span::styled("b", to("https://e.com/a")),
            text::Span::styled("c", to("https://e.com/c")),
        ]);
        let paint = Paint {
            depth: Depth::None,
            light: None,
            ground: None,
        };
        let put = |links| {
            let mut out = String::new();
            paint.put(&mut out, &line, links);
            out
        };
        assert_eq!(put(false), "see \x1b[1ma\x1b[0mbc");
        let out = put(true);
        // Two links, the first one over two spans, and nothing leads anywhere after the row.
        assert_eq!(out.matches("\x1b]8;id=").count(), 2, "{out:?}");
        assert!(out.contains(";https://e.com/a\x1b\\\x1b[1ma\x1b[0mb\x1b]8;id="));
        assert!(
            out.ends_with(";https://e.com/c\x1b\\c\x1b]8;;\x1b\\"),
            "{out:?}"
        );
    }

    /// The WCAG contrast between two colours.
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
        let light = |colour: [u8; 3]| {
            let [r, g, b] = colour.map(|part| {
                let part = f64::from(part) / 255.0;
                if part <= 0.04045 {
                    part / 12.92
                } else {
                    ((part + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    /// The colour that SGR `codes` name, of the 256 or of all.
    fn colour(codes: &str) -> [u8; 3] {
        let parts: Vec<u8> = codes.split(';').map(|part| part.parse().unwrap()).collect();
        match parts[1..] {
            [2, r, g, b] => [r, g, b],
            [5, grey @ 232..=255] => [8 + 10 * (grey - 232); 3],
            [5, at @ 16..=231] => {
                let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
                let at = at - 16;
                [level(at / 36), level(at / 6 % 6), level(at % 6)]
            }
            _ => panic!("{codes}"),
        }
    }

    #[test]
    fn colours_can_be_read_on_the_ground_they_are_for() {
        const DARK: [[u8; 3]; 5] = [
            [0; 3],
            [0x1E; 3],
            [0x28; 3],
            [0x28, 0x2C, 0x34],
            [0x00, 0x2B, 0x36],
        ];
        const LIGHT: [[u8; 3]; 3] = [[0xFF; 3], [0xFD, 0xF6, 0xE3], [0xEF, 0xF1, 0xF5]];
        let hues = [Hue::Rust, Hue::Moss, Hue::Ochre, Hue::Brick, Hue::Slate];
        for (light, common) in [(false, &DARK[..]), (true, &LIGHT[..])] {
            for depth in [Depth::Indexed, Depth::True] {
                let paint = Paint {
                    depth,
                    light: Some(light),
                    ground: None,
                };
                // Nothing coloured stands on the band but the sign and names. What is quiet there has
                // a shade of its own.
                if depth == Depth::True {
                    let quiet = colour(&paint.quiet_on_band().unwrap());
                    for ground in common {
                        let on = Paint {
                            ground: Some(*ground),
                            ..paint
                        };
                        let found = contrast(quiet, colour(&on.band().unwrap()));
                        assert!(found >= 4.5, "quiet on the band of {ground:?}: {found:.2}");
                    }
                }
                let own = [Hue::Added, Hue::Removed];
                let own = own.into_iter().filter_map(|hue| paint.ground(hue));
                let own: Vec<_> = own.map(|codes| colour(&codes)).collect();
                let texts = hues.map(|hue| paint.text(hue).unwrap());
                let quiet = paint.quiet();
                for text in texts.into_iter().chain(quiet) {
                    let hue = text.clone();
                    let text = colour(&text);
                    for ground in common.iter().chain(&own) {
                        let found = contrast(text, *ground);
                        assert!(found >= 4.5, "{hue:?} {depth:?} on {ground:?}: {found:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_band_can_be_seen_on_any_ground() {
        let grounds: [(bool, [u8; 3]); 11] = [
            (false, [0; 3]),
            (false, [0x1E; 3]),
            (false, [0x28; 3]),
            (false, [0x28, 0x2A, 0x36]),
            (false, [0x28, 0x2C, 0x34]),
            (false, [0x00, 0x2B, 0x36]),
            (false, [0x2E, 0x34, 0x40]),
            (true, [0xFF; 3]),
            (true, [0xFD, 0xF6, 0xE3]),
            (true, [0xEF, 0xF1, 0xF5]),
            (true, [0xFA, 0xF4, 0xED]),
        ];
        for (light, ground) in grounds {
            for depth in [Depth::Indexed, Depth::True] {
                let paint = Paint {
                    depth,
                    light: Some(light),
                    ground: Some(ground),
                };
                let band = colour(&paint.band().unwrap());
                let found = contrast(band, ground);
                assert!(found >= 1.1, "{ground:?} {depth:?}: {band:?} {found:.2}");
                // Words keep the terminal's own colour, and the sign has to stand out.
                let sign = contrast(band, colour(&paint.text(Hue::Rust).unwrap()));
                assert!(sign >= 3.0, "{ground:?} {depth:?}: {band:?} {sign:.2}");
            }
        }
    }

    #[test]
    fn a_changed_line_is_filled_first_or_coloured_instead() {
        let line = Line::from(vec![
            text::Span::styled("+ ", added().patch(done())),
            text::Span::styled("let", added().patch(brand())),
            text::Span::styled("x", added().on(Hue::AddedWords)),
        ]);
        let shown = |light, depth| {
            let mut out = String::new();
            let ground = None;
            Paint {
                depth,
                light,
                ground,
            }
            .put(&mut out, &line, false);
            out
        };
        let tinted = shown(Some(false), Depth::True);
        assert!(tinted.starts_with("\x1b[48;2;27;48;36m\x1b[K\x1b[0m\x1b["));
        assert_eq!(tinted.matches("\x1b[K").count(), 1);
        let coloured = "\x1b[32m+ let\x1b[0m\x1b[1;32mx\x1b[0m";
        assert_eq!(shown(Some(false), Depth::Ansi), coloured);
        assert!(!shown(None, Depth::True).contains("48;"));
        assert_eq!(shown(Some(true), Depth::None), "+ let\x1b[1mx\x1b[0m");
    }

    #[test]
    fn a_look_is_sent_once_for_all_the_words_that_have_it() {
        let quiet = dim().patch(italic());
        let words = ["one", " ", "two", " ", "three"].map(|word| text::Span::styled(word, quiet));
        let mut spans = vec![text::Span::raw("  ")];
        spans.extend(words);
        spans.push(text::Span::raw(" plain "));
        spans.push(text::Span::styled("last", bold()));
        let paint = Paint {
            depth: Depth::Ansi,
            light: None,
            ground: None,
        };
        let mut out = String::new();
        paint.put(&mut out, &Line::from(spans), false);
        let expected = "  \x1b[2;3mone two three\x1b[0m plain \x1b[1mlast\x1b[0m";
        assert_eq!(out, expected);
    }

    #[test]
    fn a_theme_wins_over_what_the_terminal_said() {
        let paint = Paint {
            depth: Depth::True,
            light: Some(false),
            ground: Some([0x28; 3]),
        };
        assert_eq!(paint.themed(Theme::Auto), paint);
        assert_eq!(paint.themed(Theme::Dark), paint);
        // What the terminal said of its ground was wrong, then.
        let light = paint.themed(Theme::Light);
        assert_eq!((light.light, light.ground), (Some(true), None));
        let own = paint.themed(Theme::Terminal);
        assert!(own.depth == Depth::Ansi && !own.panels());
        let plain = Paint {
            depth: Depth::None,
            ..paint
        };
        assert_eq!(plain.themed(Theme::Terminal).depth, Depth::None);
    }
}
