//! The palette, taken from Skel's logo, and how styled lines reach a terminal.
//!
//! Text keeps the terminal's own foreground, so it reads on any theme. Colour carries meaning
//! only, in mid tones that stand out on a dark and on a light ground alike.

use std::fmt::Write as _;

use serde::Deserialize;
use serde::Serialize;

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

/// How many colours the terminal shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

    /// Whether a panel can be drawn behind text.
    pub(crate) fn panels(self) -> bool {
        self.light.is_some() && matches!(self.depth, Depth::Indexed | Depth::True)
    }

    /// The SGR codes for `hue`, as a foreground or a background.
    fn hue(self, hue: Hue, ground: bool) -> Option<String> {
        if hue == Hue::Panel && !(ground && self.panels()) {
            return None;
        }
        let light = self.light == Some(true);
        let ((r, g, b), indexed, ansi) = match hue {
            Hue::Rust => ((0xC2, 0x6D, 0x4A), 173, 33),
            Hue::Moss => ((0x7E, 0x9A, 0x63), 107, 32),
            Hue::Ochre => ((0xB8, 0x86, 0x2F), 136, 93),
            Hue::Brick => ((0xC8, 0x50, 0x3F), 167, 31),
            Hue::Slate => ((0x6C, 0x8A, 0x9C), 67, 36),
            Hue::Panel if light => ((0xEC, 0xE7, 0xDF), 254, 0),
            Hue::Panel => ((0x2B, 0x26, 0x22), 236, 0),
        };
        let layer = if ground { 48 } else { 38 };
        match self.depth {
            Depth::None => None,
            Depth::Ansi if ground => None,
            Depth::Ansi => Some(ansi.to_string()),
            Depth::Indexed => Some(format!("{layer};5;{indexed}")),
            Depth::True => Some(format!("{layer};2;{r};{g};{b}")),
        }
    }

    /// `line` as the terminal draws it, onto `out`.
    pub(crate) fn put(self, out: &mut String, line: &Line) {
        for span in &line.spans {
            let codes = self.codes(span.style);
            if codes.is_empty() {
                out.push_str(&span.content);
            } else {
                let _ = write!(out, "\x1b[{codes}m{}\x1b[0m", span.content);
            }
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
        codes.extend(style.fg.and_then(|hue| self.hue(hue, false)));
        codes.extend(style.bg.and_then(|hue| self.hue(hue, true)));
        codes.join(";")
    }
}

/// `NO_COLOR` turns colour off; `COLORTERM` and `TERM` say how much of it there is.
fn depth(var: &dyn Fn(&str) -> Option<String>) -> Depth {
    let term = var("TERM").unwrap_or_default();
    if var("NO_COLOR").is_some_and(|value| !value.is_empty()) || term == "dumb" {
        return Depth::None;
    }
    let colorterm = var("COLORTERM").unwrap_or_default();
    if ["truecolor", "24bit"].contains(&colorterm.as_str()) || term.ends_with("-direct") {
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
}
