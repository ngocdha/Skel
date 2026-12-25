//! The palette, taken from Skel's logo, and how styled lines reach a terminal.
//!
//! Text keeps the terminal's own foreground, so it reads on any theme. Colour carries meaning
//! only. Where the ground is known each colour has a shade for it, with a contrast of at least
//! 4.5 to 1 (WCAG's for text) on the grounds in common use. Where it is not, a mid tone stands
//! out on a dark and on a light one alike, though less.

use std::fmt::Write as _;

use serde::Deserialize;
use serde::Serialize;

use crate::Theme;
use crate::text;
use crate::text::Hue;
use crate::text::Line;
use crate::text::Style;

/// What marks the person's words and the row chosen: the logo's axis.
pub(crate) const AXIS: &str = "╱ ";
pub(crate) const POINTER: &str = "❯ ";
pub(crate) const BULLET: &str = "● ";
/// A ring with a gap that goes round: the logo at the size of one cell.
pub(crate) const SPINNER: [&str; 8] = ["⣾", "⣷", "⣯", "⣟", "⡿", "⢿", "⣻", "⣽"];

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
}

impl Paint {
    pub(crate) fn detect(light: Option<bool>) -> Self {
        Self {
            depth: depth(&|name| std::env::var(name).ok()),
            light,
        }
    }

    /// As the person wants it, whatever the terminal said of itself.
    #[must_use]
    pub(crate) fn themed(self, theme: Theme) -> Self {
        match theme {
            Theme::Auto => self,
            Theme::Dark => Self {
                light: Some(false),
                ..self
            },
            Theme::Light => Self {
                light: Some(true),
                ..self
            },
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
            Hue::Rust => ([0xD1_7B_57, 0xA1_4F_2C, 0xC2_6D_4A], [173, 94, 173], 33),
            Hue::Moss => ([0x7E_9A_63, 0x54_6E_39, 0x7E_9A_63], [107, 22, 107], 32),
            // Not the bright yellow: it is close to Rust's, and lost on white.
            Hue::Ochre => ([0xBA_88_31, 0x85_5D_11, 0xB8_86_2F], [179, 58, 136], 35),
            Hue::Brick => ([0xE6_6B_58, 0xB3_3D_2D, 0xC8_50_3F], [203, 124, 167], 31),
            Hue::Slate => ([0x76_95_A7, 0x4D_6A_7B, 0x6C_8A_9C], [109, 24, 67], 36),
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
            Depth::Ansi => Some(ansi.to_string()),
            Depth::Indexed => Some(format!("38;5;{}", indexed[at])),
            Depth::True => Some(format!("38;2;{}", rgb(shades[at]))),
        }
    }

    /// The SGR codes for `hue` as a background, where one can be drawn.
    fn ground(self, hue: Hue) -> Option<String> {
        let light = usize::from(self.light?);
        let shades: [u32; 2] = match hue {
            Hue::Panel if self.depth == Depth::Indexed => {
                return Some(format!("48;5;{}", [235, 254][light]));
            }
            Hue::Panel => [0x2B_26_22, 0xEC_E7_DF],
            Hue::Added => [0x20_2A_1A, 0xE4_EE_D9],
            Hue::AddedWords => [0x2F_45_26, 0xCF_E3_BE],
            Hue::Removed => [0x33_1F_1B, 0xF8_E2_DC],
            Hue::RemovedWords => [0x55_29_1F, 0xF2_CB_C1],
            Hue::Rust | Hue::Moss | Hue::Ochre | Hue::Brick | Hue::Slate => return None,
        };
        self.tints().then(|| format!("48;2;{}", rgb(shades[light])))
    }

    /// `line` as the terminal draws it, onto `out`.
    pub(crate) fn put(self, out: &mut String, line: &Line) {
        let mut filled = false;
        for span in &line.spans {
            let style = self.untinted(span.style);
            // The ground of a changed line goes on to the window's edge. The terminal fills it, so
            // no spaces are copied with the code, and it does so before the text: after a full
            // row it would erase the last column.
            let ground = style.bg.filter(|hue| *hue != Hue::Panel);
            if let Some(ground) = ground.filter(|_| !std::mem::replace(&mut filled, true))
                && let Some(ground) = self.ground(ground)
            {
                let _ = write!(out, "\x1b[{ground}m\x1b[K\x1b[0m");
            }
            let codes = self.codes(style);
            if codes.is_empty() {
                out.push_str(&span.content);
            } else {
                let _ = write!(out, "\x1b[{codes}m{}\x1b[0m", span.content);
            }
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
        let mut codes: Vec<String> = marks
            .iter()
            .filter(|(mark, _)| style.marks & mark != 0)
            .map(|(_, code)| (*code).to_string())
            .collect();
        codes.extend(style.fg.and_then(|hue| self.text(hue)));
        codes.extend(style.bg.and_then(|hue| self.ground(hue)));
        codes.join(";")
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
            Paint { depth, light }.put(&mut out, &line);
            out
        };
        assert_eq!(shown(None, Depth::True), "hi");
        assert_eq!(shown(Some(false), Depth::Ansi), "hi");
        assert_eq!(
            shown(Some(false), Depth::True),
            "\x1b[48;2;43;38;34mhi\x1b[0m"
        );
        assert_eq!(shown(Some(true), Depth::Indexed), "\x1b[48;5;254mhi\x1b[0m");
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
        const DARK: [[u8; 3]; 4] = [[0; 3], [0x1E; 3], [0x28; 3], [0x00, 0x2B, 0x36]];
        const LIGHT: [[u8; 3]; 3] = [[0xFF; 3], [0xFD, 0xF6, 0xE3], [0xEF, 0xF1, 0xF5]];
        let hues = [Hue::Rust, Hue::Moss, Hue::Ochre, Hue::Brick, Hue::Slate];
        for (light, common) in [(false, &DARK[..]), (true, &LIGHT[..])] {
            for depth in [Depth::Indexed, Depth::True] {
                let paint = Paint {
                    depth,
                    light: Some(light),
                };
                let own = [Hue::Panel, Hue::Added, Hue::Removed];
                let own = own.into_iter().filter_map(|hue| paint.ground(hue));
                let own: Vec<_> = own.map(|codes| colour(&codes)).collect();
                for hue in hues {
                    let text = colour(&paint.text(hue).unwrap());
                    for ground in common.iter().chain(&own) {
                        let found = contrast(text, *ground);
                        assert!(found >= 4.5, "{hue:?} {depth:?} on {ground:?}: {found:.2}");
                    }
                }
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
            Paint { depth, light }.put(&mut out, &line);
            out
        };
        let tinted = shown(Some(false), Depth::True);
        assert!(tinted.starts_with("\x1b[48;2;32;42;26m\x1b[K\x1b[0m\x1b["));
        assert_eq!(tinted.matches("\x1b[K").count(), 1);
        let coloured = "\x1b[32m+ \x1b[0m\x1b[32mlet\x1b[0m\x1b[1;32mx\x1b[0m";
        assert_eq!(shown(Some(false), Depth::Ansi), coloured);
        assert!(!shown(None, Depth::True).contains("48;"));
        assert_eq!(shown(Some(true), Depth::None), "+ let\x1b[1mx\x1b[0m");
    }

    #[test]
    fn a_theme_wins_over_what_the_terminal_said() {
        let paint = Paint {
            depth: Depth::True,
            light: Some(false),
        };
        assert_eq!(paint.themed(Theme::Auto), paint);
        assert_eq!(paint.themed(Theme::Light).light, Some(true));
        let own = paint.themed(Theme::Terminal);
        assert!(own.depth == Depth::Ansi && !own.panels());
        let plain = Paint {
            depth: Depth::None,
            ..paint
        };
        assert_eq!(plain.themed(Theme::Terminal).depth, Depth::None);
    }
}
