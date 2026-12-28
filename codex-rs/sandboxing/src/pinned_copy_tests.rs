use pretty_assertions::assert_eq;

use super::*;

fn number(path: &Path) -> io::Result<(u64, u64)> {
    let own = path.metadata()?;
    Ok((own.dev(), own.ino()))
}

fn age(path: &Path) -> io::Result<()> {
    File::open(path)?.set_modified(SystemTime::now() - 2 * KEPT)
}

#[test]
fn one_copy_serves_every_process_of_a_version() -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let own = running()?;
    assert_eq!(own, number(&exe)?);

    let home = tempfile::tempdir()?;
    let folder = home.path().join("tmp/skel");
    let (copy, lock) = keep(&folder, own)?;
    assert_ne!(number(&copy)?, own);
    assert_eq!(copy.metadata()?.len(), exe.metadata()?.len());
    assert_eq!(copy.metadata()?.mode() & 0o777, 0o500);
    let made = number(&copy)?;
    let (again, second) = keep(&folder, own)?;
    assert_eq!((again, number(&copy)?), (copy.clone(), made));
    assert_eq!(std::fs::read_dir(&folder)?.count(), 1);

    // Another version leaves it alone while a process holds it, and for a while after.
    let place = copy.parent().unwrap_or(&folder);
    let other = folder.join("other");
    age(&copy)?;
    clean(&folder, &other);
    assert!(copy.exists());
    drop((lock, second));
    File::open(&copy)?.set_modified(SystemTime::now())?;
    clean(&folder, &other);
    assert!(copy.exists());
    age(&copy)?;
    clean(&folder, place);
    assert!(copy.exists());
    clean(&folder, &other);
    assert!(!place.exists());

    // What a process that was killed left half made goes too.
    std::fs::create_dir(folder.join(".new-1"))?;
    clean(&folder, &other);
    assert!(folder.join(".new-1").exists());
    age(&folder.join(".new-1"))?;
    clean(&folder, &other);
    assert!(!folder.join(".new-1").exists());
    Ok(())
}

#[test]
fn another_program_is_never_copied() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let (device, number) = running()?;
    assert!(keep(home.path(), (device, number + 1)).is_err());
    assert_eq!(std::fs::read_dir(home.path())?.count(), 0);

    // Nor is one taken that is not this program.
    let (copy, lock) = keep(home.path(), (device, number))?;
    drop(lock);
    std::fs::remove_file(&copy)?;
    std::fs::write(&copy, "#!/bin/sh\n")?;
    assert!(keep(home.path(), (device, number)).is_err());
    Ok(())
}
