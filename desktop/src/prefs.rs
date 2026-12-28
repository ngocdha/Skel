//! What the window remembers for the next time: how it looks, and what was opened last. Nothing of
//! a session, and nothing of an account.

use std::path::Path;
use std::path::PathBuf;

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
    /// How large it is drawn, in percent.
    pub zoom: u16,
    pub folder: Option<PathBuf>,
    pub profile: Option<String>,
    /// The names of the panels that the person switched off.
    pub panels_off: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            look: Look::default(),
            zoom: zoom::NORMAL,
            folder: None,
            profile: None,
            panels_off: vec![],
        }
    }
}

/// The file, by the variables that say where such files go.
pub fn file(config: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    let config = config.filter(|own| own.is_absolute());
    let config = config.or_else(|| Some(home?.join(".config")))?;
    Some(config.join("skel-desktop.json"))
}

impl Prefs {
    /// What `text` says. Whatever is not understood is as if it was never said.
    pub fn read(text: &str) -> Self {
        let own: Value = serde_json::from_str(text).unwrap_or_default();
        let look = own["look"].as_str().unwrap_or_default();
        let look = Look::ALL.into_iter().find(|own| own.name() == look);
        let folder = own["folder"].as_str().map(PathBuf::from);
        let off = own["panels_off"].as_array().into_iter().flatten();
        Self {
            look: look.unwrap_or_default(),
            zoom: zoom::read(&own["zoom"]),
            folder: folder.filter(|own| own.is_absolute()),
            profile: own["profile"].as_str().map(str::to_owned),
            panels_off: off.filter_map(|own| Some(own.as_str()?.into())).collect(),
        }
    }

    pub fn load(file: Option<&Path>) -> Self {
        let text = file.and_then(|file| std::fs::read_to_string(file).ok());
        Self::read(&text.unwrap_or_default())
    }

    /// A window that cannot remember works all the same.
    pub fn save(&self, file: Option<&Path>) {
        let Some(file) = file else { return };
        let own = json!({
            "look": self.look.name(),
            "zoom": self.zoom,
            "folder": self.folder,
            "profile": self.profile,
            "panels_off": self.panels_off,
        });
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        // Another window may read it at this moment.
        let new = file.with_extension(format!("{}.new", std::process::id()));
        let text = format!("{own:#}\n");
        if std::fs::write(&new, text).is_err() || std::fs::rename(&new, file).is_err() {
            let _ = std::fs::remove_file(&new);
        }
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
                zoom,
                folder: Some("/w x".into()),
                profile: Some("p".into()),
                panels_off: vec!["usage".into()],
            };
            own.save(Some(&path));
            assert_eq!(Prefs::load(Some(&path)), own);
        }
        let left = std::fs::read_dir(folder.path().join("new"))
            .unwrap()
            .count();
        assert_eq!(left, 1, "nothing is left beside it");
        Prefs::default().save(None);
    }

    #[test]
    fn nonsense_is_nothing() {
        for text in [
            "",
            "{",
            "[]",
            "{\"look\":3,\"zoom\":\"2\",\"folder\":\"here\",\"profile\":[],\"panels_off\":[1]}",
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
