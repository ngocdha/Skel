//! The page that shows the stills: one file that loads nothing.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::hash::DefaultHasher;
use std::hash::Hash;
use std::hash::Hasher;

use skel_tui::still::Palette;
use unicode_width::UnicodeWidthChar;

use crate::SHOTS;
use crate::SIZES;
use crate::ansi;
use crate::ansi::Colour;
use crate::ansi::Frame;
use crate::ansi::Row;
use crate::ansi::Style;

type Rgb = [u8; 3];

/// A terminal's colours, and what it tells the interface of them.
pub struct Theme {
    key: &'static str,
    pub name: &'static str,
    pub palette: Palette,
    ground: Rgb,
    text: Rgb,
    own: [Rgb; 8],
}

const DARK: (Rgb, Rgb) = ([0x1E, 0x1E, 0x1E], [0xD6, 0xD6, 0xD6]);
const LIGHT: (Rgb, Rgb) = ([0xFF, 0xFF, 0xFF], [0x24, 0x24, 0x24]);
/// Black, red, green, yellow, blue, magenta, cyan and white, as a dark and as a light theme in
/// common use has them.
const OWN_DARK: [Rgb; 8] = [
    [0x00, 0x00, 0x00],
    [0xCD, 0x31, 0x31],
    [0x0D, 0xBC, 0x79],
    [0xE5, 0xE5, 0x10],
    [0x24, 0x72, 0xC8],
    [0xBC, 0x3F, 0xBC],
    [0x11, 0xA8, 0xCD],
    [0xE5, 0xE5, 0xE5],
];
const OWN_LIGHT: [Rgb; 8] = [
    [0x00, 0x00, 0x00],
    [0xCD, 0x31, 0x31],
    [0x00, 0xBC, 0x00],
    [0x94, 0x98, 0x00],
    [0x04, 0x51, 0xA5],
    [0xBC, 0x05, 0xBC],
    [0x05, 0x98, 0xBC],
    [0x55, 0x55, 0x55],
];

const fn theme(
    key: &'static str,
    name: &'static str,
    palette: Palette,
    (ground, text): (Rgb, Rgb),
    own: [Rgb; 8],
) -> Theme {
    Theme {
        key,
        name,
        palette,
        ground,
        text,
        own,
    }
}

pub const THEMES: [Theme; 6] = [
    theme("dark", "Dark", Palette::Dark, DARK, OWN_DARK),
    theme("light", "Light", Palette::Light, LIGHT, OWN_LIGHT),
    theme(
        "own-dark",
        "Terminal's own, dark",
        Palette::Terminal,
        DARK,
        OWN_DARK,
    ),
    theme(
        "own-light",
        "Terminal's own, light",
        Palette::Terminal,
        LIGHT,
        OWN_LIGHT,
    ),
    theme("indexed", "256 colours", Palette::Indexed, DARK, OWN_DARK),
    theme("plain", "No colour", Palette::Plain, DARK, OWN_DARK),
];

/// How much of itself dim text keeps. Terminals differ: this is about their middle.
const DIM: f32 = 0.5;

impl Theme {
    fn colour(&self, colour: Colour) -> Rgb {
        match colour {
            Colour::Rgb(rgb) => rgb,
            Colour::Own(at) => self.own[usize::from(at % 8)],
            // Only the cube and the greys are used: the rest is each terminal's own.
            Colour::Indexed(at @ 0..=15) => self.own[usize::from(at % 8)],
            Colour::Indexed(at @ 16..=231) => {
                let level = |step: u8| if step == 0 { 0 } else { 55 + 40 * step };
                let at = at - 16;
                [level(at / 36), level(at / 6 % 6), level(at % 6)]
            }
            Colour::Indexed(at) => [8 + 10 * (at - 232); 3],
        }
    }

    fn css(&self, style: Style) -> String {
        let mut text = style.text.map_or(self.text, |hue| self.colour(hue));
        let mut ground = style.ground.map_or(self.ground, |hue| self.colour(hue));
        if style.reversed {
            std::mem::swap(&mut text, &mut ground);
        }
        if style.dim {
            for (part, under) in text.iter_mut().zip(ground) {
                *part = (f32::from(*part) * DIM + f32::from(under) * (1.0 - DIM)).round() as u8;
            }
        }
        let mut css = String::new();
        if text != self.text {
            let _ = write!(css, "color:{};", hex(text));
        }
        if ground != self.ground {
            let _ = write!(css, "background:{};", hex(ground));
        }
        if style.bold {
            css.push_str("font-weight:700;");
        }
        if style.italic {
            css.push_str("font-style:italic;");
        }
        match (style.underlined, style.struck) {
            (true, true) => css.push_str("text-decoration:underline line-through;"),
            (true, false) => css.push_str("text-decoration:underline;"),
            (false, true) => css.push_str("text-decoration:line-through;"),
            (false, false) => {}
        }
        css
    }
}

fn hex([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Each look that is used, and the number of its class.
#[derive(Default)]
struct Looks(BTreeMap<String, usize>);

impl Looks {
    fn class(&mut self, css: String) -> usize {
        let next = self.0.len();
        *self.0.entry(css).or_insert(next)
    }
}

/// The page, whole.
pub fn whole() -> Result<String, String> {
    let mut looks = Looks::default();
    let (mut links, mut body) = (String::new(), String::new());
    for shot in &SHOTS {
        let name = shot.name;
        let _ = writeln!(links, "<a href=\"#{name}\">{name}</a>");
        let about = escaped(shot.about);
        let _ = writeln!(body, "<section id=\"{name}\"><h2>{name}</h2><p>{about}</p>");
        // Each state in every window, next to each other.
        let mut strips: Vec<(&str, String)> = vec![];
        for size in &SIZES {
            for theme in &THEMES {
                let taken = crate::stills(shot, size.cells, theme.palette);
                for (at, (what, text)) in taken.into_iter().enumerate() {
                    if at == strips.len() {
                        strips.push((what, String::new()));
                    }
                    let frame = ansi::read(&text, size.cells.0.into())
                        .map_err(|err| format!("{name}, {what}, {}: {err}", size.name))?;
                    let key = format!("{name}/{at}/{}/{}", theme.key, size.key);
                    let _ = write!(
                        strips[at].1,
                        "<figure data-theme=\"{}\" data-size=\"{}\" data-key=\"{key}\" \
                         data-hash=\"{:x}\"><figcaption>{} · {}</figcaption>",
                        theme.key,
                        size.key,
                        hash(&text),
                        theme.name,
                        size.name
                    );
                    window(&mut strips[at].1, &frame, size.cells, theme, &mut looks);
                    strips[at].1.push_str("</figure>\n");
                }
            }
        }
        for (at, (what, figures)) in strips.into_iter().enumerate() {
            let what = escaped(what);
            let _ = writeln!(
                body,
                "<article data-name=\"{name}/{at}\"><h3>{what}</h3><div class=\"strip\">\n{figures}</div></article>"
            );
        }
        body.push_str("</section>\n");
    }
    let mut css = String::new();
    for theme in &THEMES {
        let (key, ground, text) = (theme.key, hex(theme.ground), hex(theme.text));
        let _ = writeln!(css, ".t-{key}{{background:{ground};color:{text}}}");
    }
    for (look, class) in &looks.0 {
        let _ = writeln!(css, ".c{class}{{{look}}}");
    }
    let chips = |kind: &str, all: &mut dyn Iterator<Item = (&str, &str)>| {
        let mut out = String::new();
        for (key, name) in all {
            let _ = write!(
                out,
                "<button type=\"button\" data-kind=\"{kind}\" data-value=\"{key}\">{name}</button>"
            );
        }
        out
    };
    let themes = chips("theme", &mut THEMES.iter().map(|own| (own.key, own.name)));
    let sizes = chips("size", &mut SIZES.iter().map(|own| (own.key, own.name)));
    let build = format!("{:x}", hash(&(&body, &css, PAGE)));
    // What is put in last can hold anything, the names of the other places too.
    Ok(PAGE
        .replace("{{build}}", &build)
        .replace("{{themes}}", &themes)
        .replace("{{sizes}}", &sizes)
        .replace("{{links}}", &links)
        .replace("{{looks}}", &css)
        .replace("{{body}}", &body))
}

const PAGE: &str = include_str!("page.html");

/// The same in every run of the same build, which is all it is compared with.
fn hash(of: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

fn window(
    out: &mut String,
    frame: &Frame,
    (width, height): (u16, u16),
    theme: &Theme,
    looks: &mut Looks,
) {
    let _ = write!(
        out,
        "<div class=\"window t-{}\" style=\"width:{width}ch\">",
        theme.key
    );
    for row in &frame.rows {
        out.push_str("<div>");
        spans(out, row, usize::from(width), theme, looks);
        out.push_str("</div>");
    }
    if let Some((row, column)) = frame.cursor {
        let _ = write!(
            out,
            "<i class=\"cursor\" style=\"--row:{row};left:{column}ch\"></i>"
        );
    }
    // What is above the window's top has scrolled away.
    let above = frame.rows.len().saturating_sub(height.into());
    if above > 0 {
        let _ = write!(
            out,
            "<i class=\"top\" style=\"--row:{above}\" title=\"The window's top: what is above it \
             has scrolled away\"></i>"
        );
    }
    out.push_str("</div>");
}

fn spans(out: &mut String, row: &Row, width: usize, theme: &Theme, looks: &mut Looks) {
    let rest = row.fill.map(|ground| {
        let style = Style {
            ground: Some(ground),
            ..Style::default()
        };
        (" ".repeat(width.saturating_sub(row.width)), style)
    });
    for (text, style) in row.spans.iter().chain(&rest) {
        let css = theme.css(*style);
        if css.is_empty() {
            cells(out, text);
            continue;
        }
        let _ = write!(out, "<span class=\"c{}\">", looks.class(css));
        cells(out, text);
        out.push_str("</span>");
    }
    if row.width == 0 && rest.is_none() {
        out.push('\n');
    }
}

/// `text`, with what the page's font may lack held to the cells it has in a terminal.
fn cells(out: &mut String, text: &str) {
    for c in text.chars() {
        let sure = c < '\u{250}' || ('\u{1ea0}'..'\u{1f00}').contains(&c) || is_frame(c);
        match c.width() {
            Some(cells @ 1..) if !sure => {
                let _ = write!(out, "<b class=\"w{cells}\">{c}</b>");
            }
            _ => escape(out, c),
        }
    }
}

/// Lines and blocks, which have to join up.
fn is_frame(c: char) -> bool {
    ('\u{2500}'..'\u{25a0}').contains(&c) && !matches!(c, '╱' | '╲')
}

fn escape(out: &mut String, c: char) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        c => out.push(c),
    }
}

fn escaped(text: &str) -> String {
    let mut out = String::new();
    text.chars().for_each(|c| escape(&mut out, c));
    out
}
