//! A file of the person's own: `/copy FILE` writes the last answer there, on the machine that
//! Skel's terminal side runs on. Only what the person typed names it. No model asks for it, so no
//! sandbox and no approval stand before it, and nothing that is there already is replaced.

use std::fs::File;
use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use crate::keys::UNWRITTEN;

/// Writes `text` to the file the person named `to`; what came of it, for them. A name that is not
/// whole begins at `cwd`, and `~/` is `home`. `host` is this machine when it is not the person's
/// own.
pub(crate) fn write(
    text: &str,
    to: &str,
    host: Option<&str>,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> String {
    let home = home.filter(|home| home.is_absolute());
    let shown = |path: &Path| {
        let near = home.and_then(|home| path.strip_prefix(home).ok());
        let near = near.filter(|rest| !rest.as_os_str().is_empty());
        let path = match near {
            Some(rest) => format!("~/{}", rest.display()),
            None => path.display().to_string(),
        };
        match host {
            Some(host) => format!("{path} on {host}"),
            None => path,
        }
    };
    let written = place(to, cwd, home)
        .map_err(str::to_string)
        .and_then(|path| {
            let count = text.chars().count();
            match put(text, &path) {
                Ok(()) => Ok(format!(
                    "wrote the last answer to {}, {count} characters",
                    shown(&path)
                )),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(format!(
                    "{} already exists · choose another name",
                    shown(&path)
                )),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let folder = path.parent().unwrap_or(&path);
                    Err(format!("could not find the folder {}", shown(folder)))
                }
                Err(error) => Err(format!("{}: {error}", shown(&path))),
            }
        });
    written.unwrap_or_else(|why| format!("{UNWRITTEN}{why}"))
}

/// Where the name `to` leads.
fn place(to: &str, cwd: Option<&Path>, home: Option<&Path>) -> Result<PathBuf, &'static str> {
    // The home folder alone too, and never a file of that name.
    if to == "~" || to.ends_with(std::path::is_separator) {
        return Err("that names a folder, not a file");
    }
    if let Some(rest) = to.strip_prefix('~')
        && rest.starts_with(std::path::is_separator)
    {
        let rest = rest.trim_start_matches(std::path::is_separator);
        return Ok(home
            .ok_or("your home folder is not known, so use a full path")?
            .join(rest));
    }
    let to = Path::new(to);
    if to.is_absolute() {
        return Ok(to.to_path_buf());
    }
    Ok(cwd
        .ok_or("the folder of this terminal no longer exists")?
        .join(to))
}

/// A new file with `text` in it and a line's end after it.
fn put(text: &str, path: &Path) -> io::Result<()> {
    put_through(text, path, |file| file)
}

/// The same, written by what `through` makes of the file. One that could not be written whole is
/// taken away again: it is this call's own.
fn put_through<W: io::Write>(
    text: &str,
    path: &Path,
    through: impl FnOnce(File) -> W,
) -> io::Result<()> {
    // Fails where something has the name already, a link that leads nowhere too.
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut file = through(file);
    let end = if text.ends_with('\n') { "" } else { "\n" };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.write_all(end.as_bytes()))
        .and_then(|()| file.flush());
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_in_a_new_file_as_the_model_wrote_it() {
        let folder = tempfile::tempdir().unwrap();
        let (cwd, home) = (folder.path().join("work"), folder.path().join("home"));
        std::fs::create_dir_all(cwd.join("notes")).unwrap();
        std::fs::create_dir(&home).unwrap();
        let write = |text: &str, to: &str| write(text, to, None, Some(&cwd), Some(&home));
        // Verbatim, whatever it says: it is a file, and no terminal reads it.
        let answer = "# Né\n\n\x1b]52;c;eA==\x07 `a`";
        assert_eq!(
            write(answer, "notes/out.md"),
            format!(
                "wrote the last answer to {}, 22 characters",
                cwd.join("notes/out.md").display()
            )
        );
        let read = |path: PathBuf| std::fs::read_to_string(path).unwrap();
        assert_eq!(read(cwd.join("notes/out.md")), format!("{answer}\n"));
        // One line's end, not two.
        write("a\n", "a.md");
        assert_eq!(read(cwd.join("a.md")), "a\n");
        // The home folder, and a whole path.
        assert_eq!(
            write("b", "~/b.md"),
            "wrote the last answer to ~/b.md, 1 characters"
        );
        assert_eq!(read(home.join("b.md")), "b\n");
        let whole = folder.path().join("c.md");
        write("c", whole.to_str().unwrap());
        assert_eq!(read(whole), "c\n");
        // As for a shell, a second slash does not begin the path anew.
        assert_eq!(
            write("b", "~//c.md"),
            "wrote the last answer to ~/c.md, 1 characters"
        );
        // Alone it is the folder, and no file gets that name.
        for folder in ["~", "~/", "notes/", "new/"] {
            assert_eq!(
                write("d", folder),
                "not written: that names a folder, not a file"
            );
        }
        assert!(!cwd.join("~").exists() && !cwd.join("new").exists());
    }

    #[test]
    fn nothing_that_is_there_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let cwd = folder.path();
        let write = |text: &str, to: &str| write(text, to, None, Some(cwd), None);
        std::fs::write(cwd.join("kept.md"), "mine").unwrap();
        assert_eq!(
            write("new", "kept.md"),
            format!(
                "not written: {} already exists · choose another name",
                cwd.join("kept.md").display()
            )
        );
        assert_eq!(
            std::fs::read_to_string(cwd.join("kept.md")).unwrap(),
            "mine"
        );
        // A folder has the name, or a link, which is not followed to what it names.
        std::fs::create_dir(cwd.join("folder")).unwrap();
        assert!(write("new", "folder").contains("already exists"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(cwd.join("kept.md"), cwd.join("link.md")).unwrap();
            std::os::unix::fs::symlink(cwd.join("nowhere.md"), cwd.join("loose.md")).unwrap();
            assert!(write("new", "link.md").contains("already exists"));
            assert!(write("new", "loose.md").contains("already exists"));
            assert_eq!(
                std::fs::read_to_string(cwd.join("kept.md")).unwrap(),
                "mine"
            );
            assert!(!cwd.join("nowhere.md").exists());
        }
    }

    #[test]
    fn why_it_is_not_written_is_said() {
        let folder = tempfile::tempdir().unwrap();
        let cwd = folder.path();
        assert_eq!(
            write("a", "none/out.md", None, Some(cwd), None),
            format!(
                "not written: could not find the folder {}",
                cwd.join("none").display()
            )
        );
        assert_eq!(
            write("a", "~/out.md", None, Some(cwd), None),
            "not written: your home folder is not known, so use a full path"
        );
        assert_eq!(
            write("a", "out.md", None, None, None),
            "not written: the folder of this terminal no longer exists"
        );
        assert!(!cwd.join("out.md").exists());
        // A home that is no whole path is none, and is not taken for the start of every path.
        let whole = cwd.join("whole.md");
        assert_eq!(
            write(
                "a",
                whole.to_str().unwrap(),
                None,
                None,
                Some(Path::new(""))
            ),
            format!("wrote the last answer to {}, 1 characters", whole.display())
        );
        // Over SSH it says whose machine has it.
        let told = write("a", "~/out.md", Some("box"), None, Some(cwd));
        assert_eq!(
            told,
            "wrote the last answer to ~/out.md on box, 1 characters"
        );
        let told = write("a", "~/out.md", Some("box"), None, Some(cwd));
        assert_eq!(
            told,
            "not written: ~/out.md on box already exists · choose another name"
        );
    }

    #[test]
    fn a_file_that_cannot_be_written_whole_is_not_left() {
        struct Full;
        impl io::Write for Full {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::StorageFull.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("out.md");
        let error = put_through("a", &path, |_| Full).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        assert!(!path.exists());
        // And the name is free for the next try.
        put("a", &path).unwrap();
    }
}
