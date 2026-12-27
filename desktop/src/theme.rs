//! Skel's own theme: the colours of its terminal interface, each with the meaning it has there.

use serde_json::Map;
use serde_json::Value;
use skel_events::palette;

/// The name of Skel's theme among those that the person can choose.
pub const SKEL: &str = "skel";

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

/// The greys lean a little warm, as the terminal's band behind the person's words does.
const DARK: Ground = Ground {
    base: 0x1E1E1E,
    deep: 0x171716,
    layers: [0x262524, 0x2F2E2C, 0x393835, 0x454340],
    text: 0xECEAE6,
    icon: 0xC9C5BF,
    faint: 0x8A857E,
    on_fill: 0x171716,
};
const LIGHT: Ground = Ground {
    base: 0xFFFFFF,
    deep: 0xF7F5F2,
    layers: [0xF3F1ED, 0xECE9E4, 0xE3DFD9, 0xD2CDC5],
    text: 0x1F1D1A,
    icon: 0x45413C,
    faint: 0x757069,
    on_fill: 0xFFFFFF,
};

/// Offers Skel's theme beside those of `opencode-ui`.
pub fn register() {
    opencode_ui::themes::register(SKEL, "Skel", [tokens(false), tokens(true)]);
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
fn tokens(dark: bool) -> Map<String, Value> {
    let own = if dark { DARK } else { LIGHT };
    let of_text = |shades: palette::Text| shades[usize::from(!dark)];
    let of_ground = |shades: palette::Ground| shades[usize::from(!dark)];
    let [rust, moss, ochre, brick, slate] = [
        palette::RUST,
        palette::MOSS,
        palette::OCHRE,
        palette::BRICK,
        palette::SLATE,
    ]
    .map(of_text);
    let quiet = of_ground(palette::QUIET);
    let [layer1, layer2, layer3, layer4] = own.layers;
    let tint = |hue| mixed(own.base, hue, 0x22);
    let edge = |hue| mixed(own.base, hue, 0x55);
    let all = [
        ("background-bg-base", own.base),
        ("background-bg-deep", own.deep),
        ("background-bg-layer-01", layer1),
        ("background-bg-layer-02", layer2),
        ("background-bg-layer-03", layer3),
        ("background-bg-layer-04", layer4),
        ("background-bg-accent", rust),
        // What the person does next: the filled buttons, and the one that sends.
        ("background-bg-contrast", rust),
        ("background-bg-icon-button-contrast", rust),
        ("icon-icon-contrast", own.on_fill),
        ("background-bg-code-path", tint(slate)),
        ("background-stronger", layer1),
        ("text-text-base", own.text),
        ("text-text-muted", quiet),
        ("text-text-faint", own.faint),
        ("text-text-accent", rust),
        ("text-text-accent-hover", mixed(rust, own.text, 0x33)),
        ("text-text-contrast", own.on_fill),
        ("text-text-code-accent", slate),
        ("text-text-code-path", slate),
        ("text-stronger", own.text),
        ("text-strong", own.text),
        ("text-base", own.text),
        ("text-weak", quiet),
        ("icon-icon-base", own.icon),
        ("icon-icon-muted", quiet),
        ("icon-icon-faint", own.faint),
        ("icon-icon-accent", rust),
        ("icon-icon-accent-hover", mixed(rust, own.text, 0x33)),
        ("icon-interactive-base", rust),
        ("icon-warning-base", ochre),
        ("border-border-focus", rust),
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
        ("state-fg-info", slate),
        ("state-bg-info", tint(slate)),
        ("state-border-info", edge(slate)),
        // Desktop's own words for the same: the selection, the focus and the stopped.
        ("blue-400", mixed(rust, own.text, 0x33)),
        ("blue-500", rust),
        ("blue-700", rust),
        ("blue-1100", rust),
        ("red-900", brick),
        ("yellow-900", ochre),
        ("syntax-comment", quiet),
        ("syntax-string", moss),
        ("syntax-keyword", rust),
        ("syntax-primitive", slate),
        ("syntax-property", slate),
        ("syntax-type", ochre),
        ("syntax-constant", ochre),
        ("syntax-info", slate),
        ("syntax-variable", own.text),
        ("syntax-punctuation", quiet),
        ("syntax-operator", quiet),
        ("syntax-regexp", moss),
        ("syntax-diff-add", moss),
        ("syntax-diff-delete", brick),
    ];
    let all = all.into_iter();
    all.map(|(name, shade)| (name.to_owned(), text(shade)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for dark in [false, true] {
            let tokens = tokens(dark);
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
                        own >= 4.5,
                        "dark {dark}: {word} on {ground:06x} is {own:.2}"
                    );
                }
            }
            for hue in ["success", "warning", "danger", "info"] {
                let own = contrast(
                    shade(&tokens, &format!("state-fg-{hue}")),
                    shade(&tokens, &format!("state-bg-{hue}")),
                );
                assert!(own >= 4.0, "dark {dark}: {hue} on its tint is {own:.2}");
            }
        }
    }

    #[test]
    fn a_filled_button_can_be_read() {
        for dark in [false, true] {
            let tokens = tokens(dark);
            for fill in ["background-bg-contrast", "background-bg-accent"] {
                let own = contrast(shade(&tokens, "text-text-contrast"), shade(&tokens, fill));
                assert!(own >= 4.5, "dark {dark}: {fill} is {own:.2}");
            }
        }
    }

    #[test]
    fn a_state_has_the_colour_it_has_in_the_terminal() {
        let dark = tokens(true);
        assert_eq!(shade(&dark, "state-fg-danger"), palette::BRICK[0]);
        let light = tokens(false);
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
