//! What the window remembers for the next time: how it looks, and what was opened last. Nothing of
//! a session, and nothing of an account.

use std::collections::BTreeMap;
use std::path::Path;
use std::path::PathBuf;

use opencode_ui::style::Width;
use serde_json::Value;
use serde_json::json;

use crate::zoom;

/// Whether the window is dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    /// As the system is.
    #[default]
    System,
    Light,
    Dark,
}

impl Look {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn name(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prefs {
    pub look: Look,
    /// Colour only where it says something, and no light that moves.
    pub minimal: bool,
    /// How large it is drawn, in percent.
    pub zoom: u16,
    pub folder: Option<PathBuf>,
    pub profile: Option<String>,
    /// The names of the panels that the person switched off.
    pub panels_off: Vec<String>,
    /// Every step of a session stands open.
    pub steps: bool,
    /// New sessions get a Git worktree of their own.
    pub apart: bool,
    /// Long lines of code in an answer go on in the next row.
    pub wrap: bool,
    /// Words that the system's dictionary lacks are marked in the message box.
    pub spelling: bool,
    /// What was picked last for each profile.
    pub picks: BTreeMap<String, Picked>,
    /// The models that the person starred, each with its profile.
    pub starred: Vec<(String, String)>,
    /// What is said while an answer is written cuts it off, and does not wait for it.
    pub cuts: bool,
    /// The font of code, where it is not the one that comes with the window.
    pub font: Option<String>,
    /// How wide the session is written.
    pub width: Width,
    /// The keys that the person chose, by the name of the shortcut.
    pub keys: BTreeMap<String, String>,
    /// How much of the room beside the list of sessions the right side takes, in thousandths.
    pub share: u16,
    /// How large the window was when it closed, in points across and down.
    pub size: Option<(u16, u16)>,
}

/// How large it is until then, and the least that it can be made.
const SIZE: (u16, u16) = (1100, 760);
pub const LEAST: (u16, u16) = (420, 400);
/// More than any screen has. A file can name anything.
const MOST: u16 = 16_384;

/// That share until the person drags the divider, and what a file can name.
pub const SHARE: u16 = 460;
const SHARES: std::ops::RangeInclusive<u64> = 1..=999;

/// What new sessions of a profile have, where it is not what the profile says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            look: Look::default(),
            zoom: zoom::NORMAL,
            minimal: false,
            folder: None,
            profile: None,
            panels_off: vec![],
            steps: false,
            apart: false,
            wrap: false,
            spelling: false,
            picks: BTreeMap::new(),
            starred: vec![],
            cuts: false,
            font: None,
            width: Width::default(),
            keys: BTreeMap::new(),
            share: SHARE,
            size: None,
        }
    }
}

/// The widths of the session, and what they are called.
pub const WIDTHS: [(Width, &str); 3] = [
    (Width::Focused, "Narrow"),
    (Width::Comfortable, "Normal"),
    (Width::Wide, "Wide"),
];

/// Whether a font can be called so. The name goes into a list with commas.
pub fn is_font(name: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+');
    !name.trim().is_empty() && name.len() <= 100 && name.chars().all(plain)
}

fn texts(own: &Value) -> BTreeMap<String, String> {
    let all = own.as_object().into_iter().flatten();
    all.filter_map(|(name, own)| Some((name.clone(), own.as_str()?.to_owned())))
        .collect()
}

/// The file, by the variables that say where such files go.
pub fn file(config: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    let config = config.filter(|own| own.is_absolute());
    let config = config.or_else(|| Some(home?.join(".config")))?;
    Some(config.join("skel-desktop.json"))
}

fn picks(own: &Value) -> BTreeMap<String, Picked> {
    let all = own.as_object().into_iter().flatten();
    let text = |own: &Value| own.as_str().map(str::to_owned);
    all.map(|(name, own)| {
        let own = Picked {
            model: text(&own["model"]),
            effort: text(&own["effort"]),
        };
        (name.clone(), own)
    })
    .collect()
}

fn names(own: &Value) -> Vec<String> {
    let all = own.as_array().into_iter().flatten();
    all.filter_map(|own| Some(own.as_str()?.into())).collect()
}

fn starred(own: &Value) -> Vec<(String, String)> {
    let all = own.as_array().into_iter().flatten();
    all.filter_map(|own| Some((own[0].as_str()?.into(), own[1].as_str()?.into())))
        .collect()
}

fn size(own: &Value) -> Option<(u16, u16)> {
    let of = |name: &str, least: u16| {
        let own = own[name].as_u64()?;
        u16::try_from(own.clamp(least.into(), MOST.into())).ok()
    };
    Some((of("width", LEAST.0)?, of("height", LEAST.1)?))
}

/// `size` on the largest of these screens, which can be smaller ones than those of the last time.
pub fn on_screen(size: (u16, u16), screens: &[(f32, f32)]) -> (u16, u16) {
    let largest = screens
        .iter()
        .max_by(|one, other| (one.0 * one.1).total_cmp(&(other.0 * other.1)));
    let Some((across, down)) = largest else {
        return size;
    };
    let within = |own: u16, room: f32, least: u16| own.min(room as u16).max(least);
    (
        within(size.0, *across, LEAST.0),
        within(size.1, *down, LEAST.1),
    )
}

impl Prefs {
    /// How large the window opens.
    pub fn opens_at(&self) -> (f32, f32) {
        let (across, down) = self.size.unwrap_or(SIZE);
        (across.into(), down.into())
    }

    /// What `text` says. Whatever is not understood is as if it was never said.
    pub fn read(text: &str) -> Self {
        let own: Value = serde_json::from_str(text).unwrap_or_default();
        let look = own["look"].as_str().unwrap_or_default();
        let look = Look::ALL.into_iter().find(|own| own.name() == look);
        let folder = own["folder"].as_str().map(PathBuf::from);
        Self {
            look: look.unwrap_or_default(),
            minimal: own["style"] == "minimal",
            zoom: zoom::read(&own["zoom"]),
            folder: folder.filter(|own| own.is_absolute()),
            profile: own["profile"].as_str().map(str::to_owned),
            panels_off: names(&own["panels_off"]),
            steps: own["steps"] == true,
            apart: own["worktrees"] == true,
            wrap: own["wrap_code"] == true,
            spelling: own["spelling"] == true,
            picks: picks(&own["models"]),
            starred: starred(&own["starred"]),
            cuts: own["follow_up"] == "now",
            font: own["code_font"]
                .as_str()
                .filter(|own| is_font(own))
                .map(str::to_owned),
            width: WIDTHS
                .iter()
                .find(|(_, name)| own["width"] == *name)
                .map_or_else(Width::default, |(own, _)| *own),
            keys: texts(&own["keys"]),
            share: match own["right_side"].as_u64() {
                Some(own) if SHARES.contains(&own) => own as u16,
                _ => SHARE,
            },
            size: size(&own["window"]),
        }
    }

    pub fn load(file: Option<&Path>) -> Self {
        let text = file.and_then(|file| std::fs::read_to_string(file).ok());
        Self::read(&text.unwrap_or_default())
    }

    /// All of it, as the file has it.
    pub fn told(&self) -> Value {
        json!({
            "look": self.look.name(),
            "style": if self.minimal { "minimal" } else { "default" },
            "zoom": self.zoom,
            "folder": self.folder,
            "profile": self.profile,
            "panels_off": self.panels_off,
            "steps": self.steps,
            "worktrees": self.apart,
            "wrap_code": self.wrap,
            "spelling": self.spelling,
            "models": self.picks.iter().map(|(name, own)| {
                (name.clone(), json!({"model": own.model, "effort": own.effort}))
            }).collect::<serde_json::Map<_, _>>(),
            "starred": self.starred,
            "follow_up": if self.cuts { "now" } else { "wait" },
            "code_font": self.font,
            "width": WIDTHS.iter().find(|(own, _)| *own == self.width).map(|(_, name)| name),
            "keys": self.keys,
            "right_side": self.share,
            "window": self.size.map(|(width, height)| json!({"width": width, "height": height})),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_saved_is_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("new/skel-desktop.json");
        assert_eq!(Prefs::load(Some(&path)), Prefs::default());
        for (look, zoom) in Look::ALL.into_iter().zip([80, 100, 175]) {
            let own = Prefs {
                look,
                minimal: zoom == 100,
                zoom,
                folder: Some("/w x".into()),
                profile: Some("p".into()),
                panels_off: vec!["usage".into()],
                steps: zoom == 80,
                apart: zoom == 100,
                wrap: zoom == 80,
                spelling: zoom == 175,
                picks: BTreeMap::from([(
                    "p".into(),
                    Picked {
                        model: Some("m".into()),
                        effort: None,
                    },
                )]),
                starred: vec![("p".into(), "a/b".into())],
                cuts: zoom == 80,
                font: (zoom == 100).then(|| "Fira Code".into()),
                width: WIDTHS[usize::from(zoom / 80 % 3)].0,
                keys: BTreeMap::from([("Find".into(), "mod+shift+f".into())]),
                share: 300 + zoom,
                size: Some((1000 + zoom, 700)),
            };
            crate::kept::save(&path, &Prefs::load(Some(&path)).told(), &own.told()).unwrap();
            assert_eq!(Prefs::load(Some(&path)), own);
        }
        let left = std::fs::read_dir(folder.path().join("new"))
            .unwrap()
            .count();
        assert_eq!(left, 1, "nothing is left beside it");
    }

    #[test]
    fn nonsense_is_nothing() {
        for text in [
            "",
            "{",
            "[]",
            "{\"look\":3,\"zoom\":\"2\",\"folder\":\"here\",\"profile\":[],\"panels_off\":[1]}",
            "{\"width\":\"9\",\"keys\":[1],\"code_font\":\"a, b\",\"follow_up\":true}",
            "{\"right_side\":0}",
            "{\"right_side\":1000}",
            "{\"right_side\":-1}",
            "{\"right_side\":\"460\"}",
        ] {
            assert_eq!(Prefs::read(text), Prefs::default(), "{text}");
        }
    }

    #[test]
    fn a_size_that_cannot_be_drawn_is_not_kept() {
        let of = |text: &str| Prefs::read(text).zoom;
        assert_eq!(of("{\"zoom\":150}"), 150);
        assert_eq!(of("{\"zoom\":5000}"), 200);
        assert_eq!(of("{\"zoom\":0}"), 80);
        // What an older window wrote has none.
        assert_eq!(of("{\"look\":\"Dark\"}"), 100);
        assert_eq!(
            Prefs::read("{\"look\":\"Dark\",\"zoom\":{}}").look,
            Look::Dark
        );
    }

    #[test]
    fn a_window_opens_no_smaller_than_it_can_be_and_no_larger_than_the_screen() {
        let of = |text: &str| Prefs::read(text).size;
        let named =
            |w: &str, h: &str| of(&format!("{{\"window\":{{\"width\":{w},\"height\":{h}}}}}"));
        assert_eq!(named("1400", "900"), Some((1400, 900)));
        assert_eq!(named("1", "0"), Some(LEAST));
        assert_eq!(named("9999999999", "900"), Some((MOST, 900)));
        for (width, height) in [("-1", "900"), ("1400", "null"), ("\"1400\"", "900")] {
            assert_eq!(named(width, height), None);
        }
        assert_eq!(Prefs::read("").opens_at(), (1100.0, 760.0));

        let large = (2400, 1300);
        assert_eq!(on_screen(large, &[]), large);
        assert_eq!(on_screen(large, &[(2560.0, 1440.0)]), large);
        assert_eq!(on_screen(large, &[(1280.0, 800.0)]), (1280, 800));
        // It may be on either, so the larger one says how large it can be.
        let two = [(1280.0, 800.0), (1920.0, 1080.0)];
        assert_eq!(on_screen(large, &two), (1920, 1080));
        assert_eq!(on_screen(large, &[(300.0, 200.0)]), LEAST);
    }

    #[test]
    fn the_file_is_where_such_files_go() {
        let home = Some(Path::new("/home/you"));
        let of = |config: Option<&str>| file(config.map(Into::into), home);
        assert_eq!(of(Some("/c")), Some("/c/skel-desktop.json".into()));
        for config in [None, Some(""), Some("here")] {
            assert_eq!(
                of(config),
                Some("/home/you/.config/skel-desktop.json".into())
            );
        }
        assert_eq!(file(None, None), None);
    }
}
