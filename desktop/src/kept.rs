//! Writes what the window remembers. Several windows can be open, and each knows only what the file
//! said when it began. So one writes what it changed itself into what the file says now, and leaves
//! the rest to the others.

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use serde_json::Map;
use serde_json::Value;

/// How long another window may write before this one goes on without waiting. It draws nothing
/// meanwhile, and what is at stake is a setting.
const WAITS: Duration = Duration::from_millis(300);

/// `now` with what became of `was` in `own`.
fn merged(
    now: Option<&Value>,
    was: Option<&Value>,
    own: Option<&Value>,
    deep: bool,
) -> Option<Value> {
    if own == was {
        // Of what the file does not have yet it gets all.
        return now.or(own).cloned();
    }
    match (now, was, own) {
        // What a profile has was picked at once, and is not taken apart.
        (Some(Value::Object(now)), Some(Value::Object(was)), Some(Value::Object(own))) if deep => {
            Some(Value::Object(fields(now, was, own, false)))
        }
        (Some(Value::Array(now)), Some(Value::Array(was)), Some(Value::Array(own))) => {
            let mut all = now.clone();
            all.retain(|one| own.contains(one) || !was.contains(one));
            for one in own {
                if !was.contains(one) && !all.contains(one) {
                    all.push(one.clone());
                }
            }
            Some(Value::Array(all))
        }
        _ => own.cloned(),
    }
}

fn fields(
    now: &Map<String, Value>,
    was: &Map<String, Value>,
    own: &Map<String, Value>,
    deep: bool,
) -> Map<String, Value> {
    let mut all = now.clone();
    for name in was.keys().chain(own.keys()) {
        match merged(now.get(name), was.get(name), own.get(name), deep) {
            Some(value) => all.insert(name.clone(), value),
            None => all.remove(name),
        };
    }
    all
}

/// Writes into `file` what is in `own` and was not in `was`. What this window does not know of stays,
/// such as what a newer one wrote.
pub fn save(file: &Path, was: &Value, own: &Value) -> io::Result<()> {
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(folder)?;
    // The folder itself is locked, so that no other file stands beside this one for it. Closing it
    // lets go of the lock.
    let lock = File::open(folder)?;
    let until = Instant::now() + WAITS;
    while lock.try_lock().is_err() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    let now: Value = match std::fs::read_to_string(file) {
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Value::Null,
        // It cannot be told what would be lost.
        Err(err) => return Err(err),
    };
    let none = Map::new();
    let of = |value: &'_ Value| value.as_object().cloned().unwrap_or_default();
    let all = match now.as_object() {
        Some(now) => fields(now, &of(was), &of(own), true),
        None => fields(&none, &none, &of(own), true),
    };
    // A program that reads it at this moment has the old one or the new one.
    let new = file.with_extension(format!("{}.new", std::process::id()));
    let done = std::fs::write(&new, format!("{:#}\n", Value::Object(all)))
        .and_then(|()| std::fs::rename(&new, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::prefs::Look;
    use crate::prefs::Picked;
    use crate::prefs::Prefs;

    #[test]
    fn two_windows_do_not_undo_each_other() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("skel-desktop.json");
        let first = Prefs {
            starred: vec![("p".into(), "a".into()), ("p".into(), "b".into())],
            panels_off: vec!["1".into()],
            ..Prefs::default()
        };
        save(&file, &Value::Null, &first.told()).unwrap();
        let was = Prefs::load(Some(&file));
        assert_eq!(was, first);

        // Both begin with the same, and each changes something of its own.
        let (mut one, mut other) = (was.clone(), was.clone());
        let picked = |model: &str| Picked {
            model: Some(model.into()),
            effort: None,
        };
        one.look = Look::Dark;
        one.starred.remove(0);
        one.panels_off.push("2".into());
        one.picks.insert("p".into(), picked("m"));
        save(&file, &was.told(), &one.told()).unwrap();
        other.zoom = 125;
        other.starred.push(("q".into(), "c".into()));
        other.panels_off.push("3".into());
        other.picks.insert("q".into(), picked("n"));
        save(&file, &was.told(), &other.told()).unwrap();

        let both = Prefs::load(Some(&file));
        assert_eq!((both.look, both.zoom), (Look::Dark, 125));
        assert_eq!(
            both.starred,
            [("p".into(), "b".into()), ("q".into(), "c".into())]
        );
        assert_eq!(both.panels_off, ["1", "2", "3"]);
        assert_eq!(both.picks.len(), 2);

        // What one takes back goes, though the other never knew of it.
        let had = one.clone();
        one.look = Look::System;
        one.picks.clear();
        one.panels_off.clear();
        save(&file, &had.told(), &one.told()).unwrap();
        let both = Prefs::load(Some(&file));
        assert_eq!((both.look, both.zoom), (Look::System, 125));
        assert_eq!(both.panels_off, ["3"]);
        assert_eq!(both.picks.keys().collect::<Vec<_>>(), ["q"]);
    }

    #[test]
    fn what_another_version_wrote_stays() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("p.json");
        std::fs::write(&file, r#"{"later":[1],"zoom":90}"#).unwrap();
        save(&file, &json!({"zoom": 90}), &json!({"zoom": 100})).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let now: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(now, json!({"later": [1], "zoom": 100}));
        // One that is broken says nothing that could be kept.
        std::fs::write(&file, "{").unwrap();
        save(&file, &json!({"zoom": 90}), &json!({"zoom": 90})).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"zoom": 90})
        );
    }

    #[test]
    fn many_at_once_lose_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("p.json");
        // One process writes under one name, so they are threads that wait for each other as windows do.
        std::thread::scope(|all| {
            for at in 0..8 {
                let file = &file;
                all.spawn(move || {
                    let own = json!({"panels_off": [at.to_string()]});
                    save(file, &json!({"panels_off": []}), &own).unwrap();
                });
            }
        });
        let all = Prefs::load(Some(&file)).panels_off;
        assert_eq!(all.len(), 8, "{all:?}");
    }
}
