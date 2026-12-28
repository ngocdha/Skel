use super::How;
#[cfg(unix)]
use super::Kept;
use super::Loose;
#[cfg(target_os = "linux")]
use super::Rules;
use super::changed_by_commands;
use super::deny_private;
use super::hold_read_only;
use super::is_private;
use codex_protocol::models::PermissionProfile;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use pretty_assertions::assert_eq;
use std::path::Path;
use std::path::PathBuf;
use tempfile::TempDir;

fn special(value: FileSystemSpecialPath, access: FileSystemAccessMode) -> FileSystemSandboxEntry {
    FileSystemSandboxEntry::new(FileSystemPath::Special { value }, access)
}

fn denied(policy: &FileSystemSandboxPolicy) -> Vec<PathBuf> {
    policy
        .entries
        .iter()
        .filter(|entry| entry.access == FileSystemAccessMode::Deny)
        .filter_map(|entry| match &entry.path {
            FileSystemPath::Path { path } => Some(path.to_abs_path().ok()?.to_path_buf()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_sandboxed_launch_cannot_read_what_is_kept_private() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir_all(home.join("login"))?;
    std::fs::create_dir_all(&work)?;
    std::fs::write(home.join("key"), "k")?;
    std::fs::write(home.join("login/token"), "t")?;
    std::fs::write(home.join("output"), "o")?;
    let private = [home.join("key"), home.join("login"), home.join("later")];
    for profile in [
        PermissionProfile::read_only(),
        PermissionProfile::workspace_write(),
    ] {
        let (mut policy, _) = profile.to_runtime_permissions();
        let rules = policy.entries.clone();
        deny_private(&mut policy, &work, &private);
        assert_eq!(policy.entries[..rules.len()], rules[..]);
        for path in ["key", "login", "login/token"] {
            assert!(
                !policy.can_read_local_path_with_cwd(&home.join(path), &work),
                "{path}"
            );
        }
        for path in [home.join("output"), work.join("src.rs")] {
            assert!(policy.can_read_local_path_with_cwd(&path, &work));
        }
        // Linux would put an empty file in place of a missing path in a writable folder.
        let missing = denied(&policy).contains(&home.join("later"));
        assert_eq!(missing, !cfg!(target_os = "linux"));
    }
    Ok(())
}

#[test]
fn the_whole_disk_stays_the_whole_disk() {
    let dir = TempDir::new().expect("tempdir");
    let key = dir.path().join("key");
    std::fs::write(&key, "k").expect("write");
    let whole_disk = FileSystemSandboxPolicy::restricted(vec![special(
        FileSystemSpecialPath::Root,
        FileSystemAccessMode::Write,
    )]);
    for mut policy in [
        whole_disk,
        PermissionProfile::Disabled.to_runtime_permissions().0,
    ] {
        let before = policy.clone();
        deny_private(&mut policy, dir.path(), std::slice::from_ref(&key));
        assert_eq!(policy, before);
    }
}

#[test]
fn a_profile_that_already_hides_a_path_gets_no_rule() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    std::fs::create_dir_all(&home)?;
    std::fs::create_dir_all(&work)?;
    std::fs::write(home.join("key"), "k")?;
    // As the ChatGPT and Claude profiles: only the project and the system can be read.
    let mut policy = FileSystemSandboxPolicy::restricted(vec![
        special(FileSystemSpecialPath::Minimal, FileSystemAccessMode::Read),
        special(
            FileSystemSpecialPath::project_roots(/*subpath*/ None),
            FileSystemAccessMode::Read,
        ),
    ]);
    let before = policy.clone();
    deny_private(&mut policy, &work, &[home.join("key")]);
    assert_eq!(policy, before);
    Ok(())
}

#[cfg(unix)]
#[test]
fn another_name_for_a_private_file_is_private_too() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    std::fs::create_dir_all(root.join("real/login"))?;
    std::fs::write(root.join("real/key"), "k")?;
    std::os::unix::fs::symlink(root.join("real"), root.join("link"))?;
    // The home as it was given, through a link.
    let private = [root.join("link/key"), root.join("link/login")];
    let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
    deny_private(&mut policy, &root, &private);
    for path in ["real/key", "real/login/token"] {
        assert!(
            !policy.can_read_local_path_with_cwd(&root.join(path), &root),
            "{path}"
        );
        assert!(is_private(&root.join(path), &private), "{path}");
    }
    assert!(is_private(&root.join("link/key"), &private));
    assert!(!is_private(&root.join("real/other"), &private));
    assert!(!is_private(Path::new("/"), &private));
    Ok(())
}

/// The two names that macOS gives whatever is on its disk for data.
#[cfg(target_os = "macos")]
#[test]
fn a_folder_that_is_kept_is_kept_by_its_name_on_the_data_disk() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let home = dir.path().canonicalize()?.join("home");
    std::fs::create_dir(&home)?;
    let other = Path::new(super::DATA).join(home.strip_prefix("/")?);
    let names = |path: &PathBuf| super::other_names(std::iter::once(path.clone()));
    assert_eq!(
        (names(&home), names(&other)),
        (vec![other.clone()], vec![home.clone()])
    );
    // What belongs to the system is there once, and what is gone has no name.
    assert_eq!(names(&"/usr/bin".into()), [""; 0].map(PathBuf::from));
    assert_eq!(names(&home.join("gone")), [""; 0].map(PathBuf::from));

    let write = FileSystemAccessMode::Write;
    let mut policy = FileSystemSandboxPolicy::restricted(vec![rule(&other, write)]);
    hold_read_only(&mut policy, dir.path(), std::slice::from_ref(&home))?;
    assert_eq!(policy.entries, []);
    Ok(())
}

fn rule(path: &Path, access: FileSystemAccessMode) -> FileSystemSandboxEntry {
    let path = codex_utils_absolute_path::AbsolutePathBuf::from_absolute_path(path);
    FileSystemSandboxEntry::new(path.expect("absolute").into(), access)
}

#[cfg(unix)]
#[test]
fn no_rule_lets_commands_write_in_a_folder_that_is_kept() -> anyhow::Result<()> {
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (user, work) = (root.join("u"), root.join("work"));
    let home = user.join("home");
    std::fs::create_dir_all(home.join("inner"))?;
    std::fs::create_dir_all(&work)?;
    symlink(&user, root.join("to-user"))?;
    symlink(&home, root.join("to-home"))?;
    symlink(home.join("inner"), root.join("to-inner"))?;
    let homes = [home.clone()];

    // One above the folder stays, and the folder has a rule of its own.
    for above in [
        rule(&user, Write),
        rule(&root, Write),
        rule(&root.join("to-user"), Write),
        special(FileSystemSpecialPath::Root, Write),
    ] {
        for profile in [
            PermissionProfile::read_only(),
            PermissionProfile::workspace_write(),
        ] {
            let (mut policy, _) = profile.to_runtime_permissions();
            policy.entries.push(above.clone());
            let before = policy.entries.clone();
            hold_read_only(&mut policy, &work, &homes)?;
            #[cfg_attr(not(target_os = "macos"), expect(unused_mut))]
            let mut kept = vec![rule(&home, Read)];
            // The whole disk has it by its other name too.
            #[cfg(target_os = "macos")]
            if above == special(FileSystemSpecialPath::Root, Write) {
                let other = Path::new(super::DATA).join(home.strip_prefix("/")?);
                kept.push(rule(&other, Read));
            }
            assert_eq!(policy.entries, [before, kept].concat());
            assert!(!policy.has_full_disk_write_access());
            // Asked again, it has nothing to add.
            let held = policy.clone();
            hold_read_only(&mut policy, &work, &homes)?;
            assert_eq!(policy, held);
        }
    }
    // One for the folder or for something in it goes, however it is spelled.
    for inside in [
        home.clone(),
        home.join("inner"),
        home.join("not/there"),
        root.join("to-home"),
        root.join("to-user/home/inner"),
        root.join("to-inner"),
        root.join("to-home/new"),
    ] {
        // The temporary folders are left out: this test is in one.
        let mut policy = FileSystemSandboxPolicy::workspace_write(&[], true, true);
        let before = policy.clone();
        policy.entries.push(rule(&inside, Write));
        hold_read_only(&mut policy, &work, &homes)?;
        assert_eq!(policy, before, "{inside:?}");
    }
    // Neither a folder beside it nor one that only looks like it is any of that, and what lets
    // nobody write stays as it is.
    for other in [
        rule(&work, Write),
        rule(&user.join("home-2"), Write),
        rule(&home, Read),
    ] {
        let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
        policy.entries.push(other);
        let before = policy.clone();
        hold_read_only(&mut policy, &work, &homes)?;
        assert_eq!(policy, before);
    }
    Ok(())
}

/// A process of Skel's that starts one program has a folder there for that one.
#[cfg(unix)]
#[test]
fn one_folder_in_a_kept_one_can_be_opened() -> anyhow::Result<()> {
    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    let folders = ["home/tmp/a", "home/tmp/b", "work"];
    for folder in folders {
        std::fs::create_dir_all(root.join(folder))?;
    }
    let homes = [home.clone()];
    let open = home.join("tmp/a");
    let writes = |profile: PermissionProfile, open: Option<&Path>| {
        let (mut policy, _) = profile.to_runtime_permissions();
        // One that has the home too: without the rest of this it would write in all of it.
        policy
            .entries
            .push(rule(&root, FileSystemAccessMode::Write));
        let kept = Kept {
            private: vec![],
            read_only: homes.to_vec(),
            open: open.map(Path::to_path_buf),
        };
        kept.hold(&mut policy, &work).unwrap();
        let folders = folders.iter().map(|own| root.join(own).join("x"));
        let can = |path: PathBuf| policy.can_write_local_path_with_cwd(&path, &work);
        folders.map(can).collect::<Vec<_>>()
    };
    for profile in [
        PermissionProfile::read_only(),
        PermissionProfile::workspace_write(),
    ] {
        assert_eq!(writes(profile.clone(), None), [false, false, true]);
        assert_eq!(writes(profile, Some(&open)), [true, false, true]);
    }
    Ok(())
}

/// What Skel starts outside the sandbox, or with more than commands have, must not be theirs.
#[cfg(unix)]
#[test]
fn what_commands_could_change_is_told_by_any_way_to_it() -> anyhow::Result<()> {
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (project, own) = (root.join("project"), root.join("own"));
    std::fs::create_dir_all(project.join("kept"))?;
    std::fs::create_dir_all(&own)?;
    for file in [own.join("tool"), project.join("tool")] {
        std::fs::write(file, "x")?;
    }
    // Out of the project, into it, and through it back out.
    symlink(own.join("tool"), project.join("out"))?;
    symlink("../project/tool", own.join("in"))?;
    symlink(project.join("out"), own.join("through"))?;
    // The rule names the project by a link to it.
    symlink(&project, root.join("work"))?;

    let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
    let rules = [
        rule(&root.join("work"), Write),
        rule(&project.join("kept"), Read),
    ];
    policy.entries.extend(rules);
    let changed = |path: &Path| changed_by_commands(&policy, &project, path);

    assert_eq!(changed(&own.join("tool")), None);
    assert_eq!(changed(&own.join("gone")), None);
    assert_eq!(changed(&project.join("kept/tool")), None);
    let tool = Some(project.join("tool"));
    assert_eq!(changed(&project.join("tool")), tool);
    assert_eq!(changed(&root.join("work/tool")), tool);
    assert_eq!(changed(&own.join("in")), tool);
    assert_eq!(changed(&own.join("../project/kept/../tool")), tool);
    // The link is what they could replace.
    let out = Some(project.join("out"));
    assert_eq!(changed(&project.join("out")), out);
    assert_eq!(changed(&own.join("through")), out);
    // One that is not there yet could come from them, also where a link leads to it.
    let gone = Some(project.join("new/tool"));
    assert_eq!(changed(&project.join("new/tool")), gone);
    symlink("../project/new", own.join("to-new"))?;
    assert_eq!(changed(&own.join("to-new/tool")), gone);
    assert_eq!(changed(&project), Some(project.clone()));
    Ok(())
}

/// Commands can have a folder by the name that a second mount gives it.
#[cfg(target_os = "linux")]
#[test]
fn what_commands_could_change_is_told_by_a_second_mount_too() -> anyhow::Result<()> {
    use crate::mounts::Mounts;
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (project, tools) = (root.join("project"), root.join("tools"));
    std::fs::create_dir_all(tools.join("bin/kept"))?;
    std::fs::create_dir_all(&project)?;
    std::fs::write(tools.join("bin/tool"), "x")?;
    symlink("/usr/bin/env", tools.join("bin/link"))?;
    // A link stands in for the mount: what is below it are the same files.
    let second = project.join("second");
    symlink(&tools, &second)?;
    let table = format!(
        "20 1 0:9 / / rw - ext4 /dev/x rw\n\
         21 20 0:9 {} {} rw - ext4 /dev/x rw\n",
        tools.display(),
        second.display()
    );
    let mounts = Mounts::of(table.as_bytes());
    let others = |own: Vec<PathBuf>| own.iter().flat_map(|own| mounts.others(own)).collect();
    let rules = Rules(vec![(project, Write), (second.join("bin/kept"), Read)]);
    let changed = |path: &str| rules.changed(&tools.join(path), others);

    // One that is not there yet, a link and a folder count like a program.
    for path in ["bin/tool", "bin/new/tool", "bin/link", "bin"] {
        assert_eq!(changed(path), Some(second.join(path)));
        assert_eq!(rules.changed(&tools.join(path), |_| vec![]), None);
    }
    assert_eq!(changed("bin/kept/tool"), None);
    assert_eq!(rules.changed(Path::new("/usr/bin/env"), others), None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_link_that_commands_could_replace_is_told() -> anyhow::Result<()> {
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (user, home) = (root.join("u"), root.join("data/home"));
    let project = user.join("project");
    std::fs::create_dir_all(&project)?;
    std::fs::create_dir_all(user.join("kept"))?;
    std::fs::create_dir_all(&home)?;
    let named = user.join(".home");
    // The second one leads through the first.
    symlink("../data/home", &named)?;
    symlink(user.join(".home"), user.join("kept/twice"))?;
    let hold = |given: &Path, rules: Vec<FileSystemSandboxEntry>| {
        let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
        policy.entries.extend(rules);
        let held = hold_read_only(&mut policy, &project, &[home.clone(), given.to_path_buf()]);
        held.map(|()| policy)
    };
    let loose = |path: &Path, link: &Path| Loose {
        path: path.to_path_buf(),
        real: home.clone(),
        how: How::Link(link.to_path_buf()),
    };
    for writable in [&user, &root] {
        assert_eq!(
            hold(&named, vec![rule(writable, Write)]),
            Err(loose(&named, &named))
        );
    }
    let twice = user.join("kept/twice");
    let rules = vec![rule(&user.join("kept"), Write)];
    assert_eq!(hold(&twice, rules), Err(loose(&twice, &twice)));
    // Its folder is out of reach, by a rule that is narrower than the one around it.
    let rules = vec![rule(&user, Write), rule(&user.join("kept"), Read)];
    let error = hold(&twice, rules).unwrap_err();
    assert_eq!(error, loose(&twice, &named));
    let said = format!(
        "{} leads to {} by the link {}, and a command that may write in {} could put another link \
         in its place. Let it lead to {} itself",
        twice.display(),
        home.display(),
        named.display(),
        user.display(),
        home.display()
    );
    assert_eq!(error.to_string(), said);

    // Who works further down notices nothing, and who names the folder itself does not either.
    for (given, writable) in [(&named, &project), (&twice, &project), (&home, &user)] {
        let held = hold(given, vec![rule(writable, Write)])?;
        assert!(held.can_write_local_path_with_cwd(&project.join("x"), &project));
    }
    // What it leads to is kept all the same.
    let held = hold(&named, vec![rule(&root.join("data"), Write)])?;
    assert_eq!(held.entries.last(), Some(&rule(&home, Read)));
    Ok(())
}

/// WSLg mounts the whole disk a second time at `/mnt/wslg/distro`. The sandbox hides it, so this crate
/// drops a name of the home there, only when it is a second root. Elsewhere a mount of the home's parent
/// could sit there, which the sandbox leaves, so the name is kept and the home held through it.
#[cfg(target_os = "linux")]
#[test]
fn a_name_under_wslg_is_kept_unless_that_folder_is_a_second_root() {
    use super::second_root;
    // A second root is the same folder as /, device and inode.
    assert!(second_root(Path::new("/"), Path::new("/")));
    let dir = TempDir::new().unwrap();
    assert!(!second_root(dir.path(), Path::new("/")));
    assert!(!second_root(
        Path::new("/mnt/wslg/distro/does/not/exist"),
        Path::new("/")
    ));
    // Here /mnt/wslg/distro is not a second root, so a name of the home there would be kept.
    assert!(!super::wslg_distro_is_a_second_root());
}

/// People keep their settings among other dotfiles, link them from the home, and work on the dotfiles.
#[cfg(unix)]
#[test]
fn what_a_link_in_a_kept_folder_leads_to_is_kept_too() -> anyhow::Result<()> {
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;
    use std::os::unix::fs::symlink;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    // The home is in what commands write, too.
    let (home, dots) = (root.join("home"), root.join("dots"));
    std::fs::create_dir_all(dots.join("skel/rules"))?;
    std::fs::create_dir_all(&home)?;
    std::fs::write(dots.join("skel/p.toml"), "")?;
    std::fs::write(home.join("own"), "")?;
    symlink("../dots/skel/p.toml", home.join("p"))?;
    symlink(dots.join("skel/rules"), home.join("rules"))?;
    symlink("own", home.join("inside"))?;
    let hold = |writable: &Path, name: &str| {
        let (mut policy, _) = PermissionProfile::read_only().to_runtime_permissions();
        policy.entries.push(rule(writable, Write));
        let paths = [home.clone(), home.join(name)];
        let held = hold_read_only(&mut policy, &dots, &paths);
        held.map(|()| policy.entries.split_off(2))
    };
    assert_eq!(
        PermissionProfile::read_only()
            .to_runtime_permissions()
            .0
            .entries
            .len(),
        1
    );
    for (name, real) in [("p", "skel/p.toml"), ("rules", "skel/rules")] {
        assert_eq!(hold(&dots, name), Ok(vec![rule(&dots.join(real), Read)]));
        let both = vec![rule(&home, Read), rule(&dots.join(real), Read)];
        assert_eq!(hold(&root, name), Ok(both));
        // Nobody writes there, so nothing is held.
        std::fs::create_dir_all(root.join("work"))?;
        assert_eq!(hold(&root.join("work"), name), Ok(vec![]));
    }
    assert_eq!(hold(&dots, "inside"), Ok(vec![]));

    // A second link on the way is one that a command could replace, wherever the file itself is.
    std::fs::write(root.join("far"), "")?;
    symlink(dots.join("skel/p.toml"), dots.join("near"))?;
    symlink(root.join("far"), dots.join("away"))?;
    symlink(dots.join("near"), home.join("chain"))?;
    symlink(dots.join("away"), home.join("chain-out"))?;
    // And so is what is not there, or has another name that nothing tells.
    symlink(dots.join("new/one"), home.join("missing"))?;
    std::fs::hard_link(home.join("own"), dots.join("second"))?;
    let loose = |name: &str, real: PathBuf, how: How| {
        let path = home.join(name);
        Err(Loose { path, real, how })
    };
    let near = How::Link(dots.join("near"));
    assert_eq!(
        hold(&dots, "chain"),
        loose("chain", dots.join("skel/p.toml"), near)
    );
    let away = How::Link(dots.join("away"));
    assert_eq!(
        hold(&dots, "chain-out"),
        loose("chain-out", root.join("far"), away)
    );
    let missing = loose("missing", dots.join("new/one"), How::Missing);
    assert_eq!(hold(&dots, "missing"), missing);
    assert_eq!(
        hold(&dots, "own"),
        loose("own", home.join("own"), How::SecondName)
    );
    for name in ["chain", "chain-out", "missing"] {
        assert_eq!(hold(&root.join("work"), name), Ok(vec![]));
    }

    // What the user cannot change is no matter, whatever the rules give. Root can.
    #[cfg(target_os = "linux")]
    if std::os::unix::fs::MetadataExt::uid(&root.metadata()?) != 0 {
        symlink("/etc/mtab", home.join("system"))?;
        assert!(hold(Path::new("/"), "system").is_ok());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_rule_for_a_part_of_what_is_private_opens_nothing() -> anyhow::Result<()> {
    use FileSystemAccessMode::Deny;
    use FileSystemAccessMode::Read;
    use FileSystemAccessMode::Write;

    let dir = TempDir::new()?;
    let root = dir.path().canonicalize()?;
    let (home, work) = (root.join("home"), root.join("work"));
    let records = home.join("approvals/records");
    std::fs::create_dir_all(&records)?;
    std::fs::create_dir_all(&work)?;
    std::fs::write(home.join("key"), "k")?;
    std::os::unix::fs::symlink(&records, root.join("link"))?;
    std::os::unix::fs::symlink(&home, root.join("to-home"))?;
    let private = [home.join("approvals"), home.join("key")];
    // Also under a profile that reads the project and the system alone.
    let narrow =
        FileSystemSandboxPolicy::restricted(vec![special(FileSystemSpecialPath::Minimal, Read)]);
    let (wide, _) = PermissionProfile::read_only().to_runtime_permissions();
    for base in [wide, narrow] {
        for access in [Read, Write] {
            for part in [&records, &records.join("new"), &root.join("link")] {
                let mut policy = base.clone();
                policy.entries.push(rule(part, access));
                deny_private(&mut policy, &work, &private);
                assert!(!policy.can_read_local_path_with_cwd(&records, &work));
                assert!(!policy.entries.contains(&rule(part, access)), "{part:?}");
            }
            // A rule for the thing itself, or for the folder around it, by another name too.
            for around in [&home.join("approvals"), &home, &root.join("to-home")] {
                let mut policy = base.clone();
                policy.entries.push(rule(around, access));
                deny_private(&mut policy, &work, &private);
                assert!(!policy.can_read_local_path_with_cwd(&records, &work));
                let hidden = policy
                    .entries
                    .contains(&rule(&home.join("approvals"), Deny));
                // What only a link leads to counts where commands write.
                let named = !around.ends_with("to-home") || access == Write;
                assert!(hidden || !named, "{around:?} {access}");
            }
        }
    }
    Ok(())
}
