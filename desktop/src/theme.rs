//! Skel's own theme: the colours of its terminal interface, each with the meaning it has there.

use serde_json::Map;
use serde_json::Value;
use skel_events::palette;

/// The name of Skel's theme among those that the person can choose.
pub const SKEL: &str = "skel";
/// The same with colour only where something is done, waits or failed.
pub const MINIMAL: &str = "skel-minimal";

/// The same two with more contrast, for a system that asks for it.
const SKEL_MORE: &str = "skel-contrast";
const MINIMAL_MORE: &str = "skel-minimal-contrast";

pub fn named(minimal: bool, more: bool) -> &'static str {
    match (minimal, more) {
        (false, false) => SKEL,
        (true, false) => MINIMAL,
        (false, true) => SKEL_MORE,
        (true, true) => MINIMAL_MORE,
    }
}

fn text(shade: u32) -> Value {
    Value::String(format!("#{shade:06x}ff"))
}

/// The grounds and texts of one appearance, which a terminal has of its own.
struct Ground {
    base: u32,
    deep: u32,
    layers: [u32; 4],
    text: u32,
    icon: u32,
    faint: u32,
    /// What stands on a filled button.
    on_fill: u32,
}

/// The greys have next to no hue, so that every colour on them says something.
const DARK: Ground = Ground {
    base: 0x1A1A1C,
    deep: 0x131315,
    layers: [0x222225, 0x2A2A2E, 0x353539, 0x424247],
    text: 0xEDEDEF,
    icon: 0xC6C6CB,
    faint: 0x8A8A91,
    on_fill: 0x131315,
};
/// The page is not quite white, which is easier on the eyes for hours.
const LIGHT: Ground = Ground {
    base: 0xFAFAFA,
    deep: 0xF3F3F5,
    layers: [0xEDEDEF, 0xE5E5E8, 0xDADADE, 0xC8C8CE],
    text: 0x1A1A1D,
    icon: 0x414146,
    faint: 0x6C6C74,
    on_fill: 0xFFFFFF,
};

/// Offers Skel's themes beside those of `opencode-ui`.
pub fn register() {
    for (minimal, more, words) in [
        (false, false, "Skel"),
        (true, false, "Skel, minimal"),
        (false, true, "Skel, more contrast"),
        (true, true, "Skel, minimal, more contrast"),
    ] {
        let looks = [false, true].map(|dark| tokens(dark, minimal, more));
        opencode_ui::themes::register(named(minimal, more), words, looks);
    }
}

/// `over` at `part` of 255 on `ground`.
fn mixed(ground: u32, over: u32, part: u32) -> u32 {
    let channel = |at: u32| {
        let (under, over) = (ground >> at & 0xFF, over >> at & 0xFF);
        ((under * (255 - part) + over * part) / 255) << at
    };
    channel(16) | channel(8) | channel(0)
}

/// What Skel says otherwise than the default theme, by the names that `opencode-ui` knows.
fn tokens(dark: bool, minimal: bool, more: bool) -> Map<String, Value> {
    let mut own = if dark { DARK } else { LIGHT };
    // How far each word goes towards the plain text.
    let nearer = |shade, part| {
        if more {
            mixed(shade, own.text, part)
        } else {
            shade
        }
    };
    let [icon, faint] = [nearer(own.icon, 0x66), nearer(own.faint, 0xAA)];
    let quiet = nearer(palette::QUIET[usize::from(!dark)], 0x99);
    (own.icon, own.faint) = (icon, faint);
    let of_text = |shades: palette::Text| shades[usize::from(!dark)];
    let [rust, moss, ochre, brick, slate] = [
        palette::RUST,
        palette::MOSS,
        palette::OCHRE,
        palette::BRICK,
        palette::SLATE,
    ]
    .map(|shades| nearer(of_text(shades), 0x55));
    // Words that only name something say it without colour in the minimal look.
    let (accent, names, strings, info) = match minimal {
        true => (own.text, own.text, quiet, quiet),
        false => (rust, slate, moss, slate),
    };
    // Between the text and what is quiet: most of a code's words are not the ones to look for.
    let keyword = mixed(quiet, own.text, 0x55);
    let [layer1, layer2, layer3, layer4] = own.layers;
    // Weaker on the light page, for the words of the same hue that stand on it.
    let tint = |hue| mixed(own.base, hue, if dark { 0x22 } else { 0x1C });
    let edge = |hue| mixed(own.base, hue, 0x55);
    let all = [
        ("background-bg-base", own.base),
        ("background-bg-deep", own.deep),
        ("background-bg-layer-01", layer1),
        ("background-bg-layer-02", layer2),
        ("background-bg-layer-03", layer3),
        ("background-bg-layer-04", layer4),
        ("background-bg-accent", accent),
        // What the person does next: the filled buttons, and the one that sends.
        ("background-bg-contrast", accent),
        ("background-bg-icon-button-contrast", accent),
        ("icon-icon-contrast", own.on_fill),
        ("background-bg-code-path", tint(names)),
        ("background-stronger", layer1),
        ("text-text-base", own.text),
        ("text-text-muted", quiet),
        ("text-text-faint", own.faint),
        ("text-text-accent", accent),
        ("text-text-accent-hover", mixed(accent, own.text, 0x33)),
        ("text-text-contrast", own.on_fill),
        ("text-text-code-accent", names),
        ("text-text-code-path", names),
        ("text-stronger", own.text),
        ("text-strong", own.text),
        ("text-base", own.text),
        ("text-weak", quiet),
        ("icon-icon-base", own.icon),
        ("icon-icon-muted", quiet),
        ("icon-icon-faint", own.faint),
        ("icon-icon-accent", accent),
        ("icon-icon-accent-hover", mixed(accent, own.text, 0x33)),
        ("icon-interactive-base", accent),
        ("icon-warning-base", ochre),
        ("border-border-focus", accent),
        ("surface-raised-stronger-non-alpha", layer1),
        ("surface-raised-base-hover", layer2),
        ("state-fg-success", moss),
        ("state-bg-success", tint(moss)),
        ("state-border-success", edge(moss)),
        ("state-fg-warning", ochre),
        ("state-bg-warning", tint(ochre)),
        ("state-border-warning", edge(ochre)),
        ("state-fg-danger", brick),
        ("state-bg-danger", tint(brick)),
        ("state-border-danger", edge(brick)),
        ("state-fg-info", info),
        ("state-bg-info", tint(info)),
        ("state-border-info", edge(info)),
        // Desktop's own words for the same: the selection, the focus and the stopped.
        ("blue-400", mixed(accent, own.text, 0x33)),
        ("blue-500", accent),
        ("blue-700", accent),
        ("blue-1100", accent),
        ("red-900", brick),
        ("yellow-900", ochre),
        ("syntax-comment", quiet),
        ("syntax-string", strings),
        ("syntax-keyword", keyword),
        ("syntax-primitive", names),
        ("syntax-property", own.text),
        ("syntax-type", names),
        ("syntax-constant", strings),
        ("syntax-info", names),
        ("syntax-variable", own.text),
        ("syntax-punctuation", quiet),
        ("syntax-operator", quiet),
        ("syntax-regexp", strings),
        ("syntax-diff-add", moss),
        ("syntax-diff-delete", brick),
    ];
    // Every edge is one that can be seen, and not only guessed.
    let edges = [
        ("border-border-base", 0x99),
        ("border-border-muted", 0x8C),
        ("border-border-strong", 0xCC),
    ];
    let edges = edges.map(|(name, part)| (name, mixed(own.base, own.text, part)));
    let edges = edges.into_iter().filter(|_| more);
    let all = all.into_iter().chain(edges);
    all.map(|(name, shade)| (name.to_owned(), text(shade)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOKS: [(bool, bool, bool); 8] = [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, false, true),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ];

    /// The contrast of two shades, as WCAG has it.
    fn contrast(a: u32, b: u32) -> f64 {
        let light = |shade: u32| {
            let channel = |at: u32| {
                let own = f64::from(shade >> at & 0xFF) / 255.0;
                match own <= 0.04045 {
                    true => own / 12.92,
                    false => ((own + 0.055) / 1.055).powf(2.4),
                }
            };
            0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
        };
        let (a, b) = (light(a) + 0.05, light(b) + 0.05);
        (a / b).max(b / a)
    }

    fn shade(tokens: &Map<String, Value>, name: &str) -> u32 {
        let text = tokens[name].as_str().unwrap();
        u32::from_str_radix(&text[1..7], 16).unwrap()
    }

    #[test]
    fn every_word_can_be_read_on_every_ground_it_stands_on() {
        for (dark, minimal, more) in LOOKS {
            let tokens = tokens(dark, minimal, more);
            let grounds = ["base", "deep", "layer-01"].map(|own| format!("background-bg-{own}"));
            for ground in &grounds {
                let ground = shade(&tokens, ground);
                for word in [
                    "text-text-base",
                    "text-text-muted",
                    "text-text-accent",
                    "state-fg-success",
                    "state-fg-warning",
                    "state-fg-danger",
                    "state-fg-info",
                ] {
                    let own = contrast(shade(&tokens, word), ground);
                    assert!(
                        own >= if more { 7.0 } else { 4.5 },
                        "dark {dark}, more {more}: {word} on {ground:06x} is {own:.2}"
                    );
                }
            }
            for hue in ["success", "warning", "danger", "info"] {
                let own = contrast(
                    shade(&tokens, &format!("state-fg-{hue}")),
                    shade(&tokens, &format!("state-bg-{hue}")),
                );
                assert!(own >= 4.5, "dark {dark}: {hue} on its tint is {own:.2}");
            }
        }
    }

    #[test]
    fn with_more_contrast_an_edge_can_be_seen() {
        for (dark, minimal, _) in LOOKS {
            let tokens = tokens(dark, minimal, true);
            for ground in ["base", "deep", "layer-01"] {
                let ground = shade(&tokens, &format!("background-bg-{ground}"));
                for edge in ["base", "muted", "strong"] {
                    let own = shade(&tokens, &format!("border-border-{edge}"));
                    let own = contrast(own, ground);
                    assert!(
                        own >= 3.0,
                        "dark {dark}: {edge} on {ground:06x} is {own:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_list_can_be_read_over_glass() {
        use crate::view::FIRMER;
        use crate::view::coat;
        let part = |own: f32| (own * 255.0) as u32;
        for (dark, minimal, _) in LOOKS {
            let tokens = tokens(dark, minimal, false);
            let [plain, quiet, deep] = ["text-text-base", "text-text-muted", "background-bg-deep"]
                .map(|name| shade(&tokens, name));
            let quiet = mixed(quiet, plain, part(FIRMER));
            // The furthest that a desktop of the other kind is taken to make the glass.
            let worst = if dark { 0x70_70_70 } else { 0xD0_D0_D0 };
            let ground = mixed(worst, deep, part(coat(dark)));
            for word in [plain, quiet] {
                let own = contrast(word, ground);
                assert!(own >= 4.5, "dark {dark}: {word:06x} is {own:.2}");
            }
        }
    }

    #[test]
    fn a_filled_button_can_be_read() {
        for (dark, minimal, more) in LOOKS {
            let tokens = tokens(dark, minimal, more);
            for fill in ["background-bg-contrast", "background-bg-accent"] {
                let own = contrast(shade(&tokens, "text-text-contrast"), shade(&tokens, fill));
                assert!(own >= 4.5, "dark {dark}: {fill} is {own:.2}");
            }
        }
    }

    #[test]
    fn a_state_has_the_colour_it_has_in_the_terminal() {
        let dark = tokens(true, false, false);
        assert_eq!(shade(&dark, "state-fg-danger"), palette::BRICK[0]);
        let light = tokens(false, false, false);
        assert_eq!(shade(&light, "state-fg-warning"), palette::OCHRE[1]);
        assert_eq!(shade(&light, "text-text-accent"), palette::RUST[1]);
    }

    #[test]
    fn a_mix_is_between_its_two_shades() {
        assert_eq!(mixed(0x000000, 0xFFFFFF, 0), 0);
        assert_eq!(mixed(0x000000, 0xFF8000, 255), 0xFF8000);
        assert_eq!(mixed(0x000000, 0xFFFFFF, 51), 0x333333);
    }
}
