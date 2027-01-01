//! `.env` in Skel's home, where a key goes that the person gives to the desktop window. Sandboxed
//! commands cannot read that file, and no command gets a variable that a profile names for its key.

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;

use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;

/// The longest key that is taken.
const MOST: usize = 4096;

/// The variables that get a value from there as Skel starts: read in the same way, and the last one of
/// a name counts.
pub fn names(home: &Path) -> HashSet<String> {
    let path = home.join(".env");
    let mut found = HashSet::new();
    // To open a pipe would wait for whoever writes to it.
    if !path.is_file() {
        return found;
    }
    let Ok(lines) = dotenvy::from_path_iter(&path) else {
        return found;
    };
    for line in lines {
        let (name, value) = match line {
            Ok(own) => own,
            Err(dotenvy::Error::Io(err)) if err.kind() != std::io::ErrorKind::InvalidData => break,
            Err(_) => continue,
        };
        if value.trim().is_empty() || name.to_ascii_uppercase().starts_with("CODEX_") {
            found.remove(&name);
        } else {
            found.insert(name);
        }
    }
    found
}

/// Saves `key` as the variable `name`, in the place of what that was, and leaves the rest as it is.
/// No error says anything of the key.
pub fn save(home: &Path, name: &str, key: &str) -> Result<()> {
    let key = key.trim();
    ensure!(!key.is_empty(), "Enter a key");
    ensure!(key.len() <= MOST, "This is too long to be a key");
    ensure!(
        key.bytes()
            .all(|own| own.is_ascii_graphic() && own != b'\''),
        "A key cannot contain spaces, quotes or accented letters. Copy it again"
    );
    change(home, name, Some(key))
}

/// Takes every value of the variable `name` out, and leaves the rest as it is.
pub fn remove(home: &Path, name: &str) -> Result<()> {
    ensure!(
        names(home).contains(name),
        "{name} is not in .env in the Skel home, so Skel cannot remove it"
    );
    change(home, name, None)
}

fn change(home: &Path, name: &str, key: Option<&str>) -> Result<()> {
    let mut letters = name.bytes();
    let first = letters.next();
    ensure!(
        first.is_some_and(|own| own.is_ascii_alphabetic() || own == b'_')
            && letters.all(|own| own.is_ascii_alphanumeric() || own == b'_')
            && !name.to_ascii_uppercase().starts_with("CODEX_"),
        "The profile's env_key is not a name that .env can hold"
    );
    let path = home.join(".env");
    let by_hand = || match key {
        Some(_) => format!("Add {name}=... to {} yourself", path.display()),
        None => format!("Delete {name} from {} yourself", path.display()),
    };
    let old = match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(
                meta.is_file(),
                "It is a link, or not a regular file. {}",
                by_hand()
            );
            std::fs::read_to_string(&path).with_context(by_hand)?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).with_context(by_hand),
    };
    // Another value can be made of this one, and would be empty without anyone knowing.
    let of_it = |line: &str| {
        let after = line.split('$').skip(1);
        let mut after = after.map(|own| own.trim_start_matches('{'));
        after.any(|own| {
            let rest = own.strip_prefix(name);
            rest.is_some_and(|own| {
                !own.starts_with(|next: char| next.is_ascii_alphanumeric() || next == '_')
            })
        })
    };
    ensure!(
        key.is_some() || !old.lines().any(|line| !sets(line, name) && of_it(line)),
        "Another line there uses {name}. {}",
        by_hand()
    );
    let mut new: String = old
        .split_inclusive('\n')
        .filter(|line| !sets(line, name))
        .collect();
    if let Some(key) = key {
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        new.push_str(&format!("{name}='{key}'\n"));
    }
    // A value can go over several lines, and one of them can look like this variable.
    let mut wanted: Vec<_> = read(&old).into_iter().filter(|own| own.0 != name).collect();
    wanted.extend(key.map(|key| (name.into(), key.into())));
    ensure!(
        read(&new) == wanted,
        "Skel cannot change this file safely. {}",
        by_hand()
    );
    // Its name keeps it from commands as `.env` is, and only this user can read it.
    let mut file = tempfile::Builder::new()
        .prefix(".env.")
        .tempfile_in(home)
        .with_context(by_hand)?;
    file.write_all(new.as_bytes()).with_context(by_hand)?;
    file.as_file().sync_all().with_context(by_hand)?;
    file.persist(&path).with_context(by_hand)?;
    Ok(())
}

/// Whether `line` gives the variable `name` a value.
fn sets(line: &str, name: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
    line.strip_prefix(name)
        .is_some_and(|rest| rest.trim_start().starts_with('='))
}

/// What Skel reads from such a file as it starts. A line that it cannot read is left out there too.
fn read(text: &str) -> Vec<(String, String)> {
    dotenvy::from_read_iter(text.as_bytes()).flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(before: Option<&str>, name: &str, key: &str) -> Result<String> {
        let home = tempfile::tempdir()?;
        let path = home.path().join(".env");
        if let Some(before) = before {
            std::fs::write(&path, before)?;
        }
        let done = save(home.path(), name, key);
        let after = std::fs::read_to_string(&path).unwrap_or_default();
        if done.is_err() {
            assert_eq!(after, before.unwrap_or_default(), "it was changed anyway");
        }
        // Nothing else stays there.
        assert!(std::fs::read_dir(home.path())?.count() <= 1);
        done.map(|()| after)
    }

    #[test]
    fn a_key_takes_the_place_of_the_old_one_and_of_nothing_else() -> Result<()> {
        assert_eq!(
            saved(None, "A_KEY", " sk-1$x\\y#\"\n")?,
            "A_KEY='sk-1$x\\y#\"'\n"
        );
        let before = "# mine\nA_KEY=old\nexport A_KEY = older\nA_KEY_2=b\nB='A_KEY=c'";
        assert_eq!(
            saved(Some(before), "A_KEY", "new")?,
            "# mine\nA_KEY_2=b\nB='A_KEY=c'\nA_KEY='new'\n"
        );
        Ok(())
    }

    #[test]
    fn what_cannot_be_saved_safely_is_refused_without_the_key() {
        for (before, name, key) in [
            (None, "A", " "),
            (None, "A", "sk 1"),
            (None, "A", "sk\n1"),
            (None, "A", "sk'1"),
            (None, "A", "sk-ä"),
            (None, "CODEX_A", "sk-1"),
            (None, "A=B", "sk-1"),
            (None, "", "sk-1"),
            // The second line belongs to the value of another variable.
            (Some("B='x\nA=y\nz'\n"), "A", "sk-1"),
            // This quote has no end, so the new line would be a part of it.
            (Some("B='x\n"), "A", "sk-1"),
        ] {
            let error = saved(before, name, key).unwrap_err();
            assert!(!format!("{error:#}").contains("sk"), "{error:#}");
        }
        assert!(saved(None, "A", &"k".repeat(MOST + 1)).is_err());
    }

    #[test]
    fn a_key_is_removed_with_every_older_one_and_nothing_else() -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join(".env");
        assert!(remove(home.path(), "A_KEY").is_err() && !path.exists());
        let before = "# mine\nA_KEY=old\nexport A_KEY = 'sk-1'\nA_KEY_2=b\nB='A_KEY=c'\nEMPTY=";
        std::fs::write(&path, before)?;
        let has = |name: &str| names(home.path()).contains(name);
        assert!(has("A_KEY") && has("A_KEY_2") && !has("EMPTY") && !has("A_KE"));
        remove(home.path(), "A_KEY")?;
        let after = std::fs::read_to_string(&path)?;
        assert_eq!(after, "# mine\nA_KEY_2=b\nB='A_KEY=c'\nEMPTY=");
        assert!(!has("A_KEY") && has("A_KEY_2"));
        // What is not there is not said to be removed.
        assert!(remove(home.path(), "A_KEY").is_err());
        // Another value is made of it, which would be empty then.
        for other in ["B=${A}", "B=\"x$A\""] {
            let text = format!("A=1\n{other}\n");
            std::fs::write(&path, &text)?;
            assert!(remove(home.path(), "A").is_err(), "{other}");
            assert_eq!(std::fs::read_to_string(&path)?, text);
        }
        std::fs::write(&path, "A=1\nB=$AB\n")?;
        remove(home.path(), "A")?;
        // It is told as Skel reads it at its start.
        std::fs::write(&path, b"A=1\nB=\xff\nC=1\nC=\nCODEX_D=1\nE=1\n")?;
        assert_eq!(names(home.path()), HashSet::from(["A".into(), "E".into()]));
        // The line in the middle is another variable's, so nothing is touched.
        let tangled = "A=1\nB='x\nA=y\nz'\n";
        std::fs::write(&path, tangled)?;
        let why = format!("{:#}", remove(home.path(), "A").unwrap_err());
        assert!(
            why.contains("Delete A from") && !why.contains("A=y"),
            "{why}"
        );
        assert_eq!(std::fs::read_to_string(&path)?, tangled);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_the_person_can_read_it_and_a_link_is_left_alone() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir()?;
        let path = home.path().join(".env");
        std::fs::write(&path, "B=1\n")?;
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o644))?;
        save(home.path(), "A", "sk-1")?;
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        std::fs::rename(&path, home.path().join("real"))?;
        std::os::unix::fs::symlink("real", &path)?;
        assert!(save(home.path(), "A", "sk-2").is_err());
        assert!(remove(home.path(), "A").is_err());
        assert!(std::fs::read_to_string(&path)?.contains("sk-1"));
        Ok(())
    }
}
