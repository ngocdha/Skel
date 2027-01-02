//! Unit tests for sandboxed MCP server command validation, writable-path rejection, and env isolation (`mcp/serve.rs`).

use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemSandboxEntry;

use super::*;

/// A project where commands write, a folder where they do not, and the approved copy.
struct Disk {
    _root: tempfile::TempDir,
    project: PathBuf,
    own: PathBuf,
    folder: PathBuf,
}

impl Disk {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let at = root.path().canonicalize().unwrap();
        let [project, own, folder] = ["project", "own", "home/copy"].map(|name| at.join(name));
        for made in [&project, &own, &folder] {
            std::fs::create_dir_all(made).unwrap();
        }
        let disk = Self {
            _root: root,
            project,
            own,
            folder,
        };
        disk.program(&disk.folder.join("server"), "#!/bin/sh\n");
        disk
    }

    fn program(&self, path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn writes(&self) -> Writes<'_> {
        let write = AbsolutePathBuf::from_absolute_path(&self.project).unwrap();
        let rules = vec![FileSystemSandboxEntry::new(
            write.into(),
            FileSystemAccessMode::Write,
        )];
        Writes {
            commands: FileSystemSandboxPolicy::restricted(rules),
            cwd: &self.project,
        }
    }

    fn place(&self) -> Place<'_> {
        let search = [self.project.join("bin"), self.own.clone(), "bin".into()];
        let search = std::env::join_paths(search).unwrap();
        Place {
            folder: &self.folder,
            user: self.own.parent().map(Path::to_path_buf),
            search: self.writes().search(&search),
            every: false,
        }
    }

    /// Why a server with these words does not start, if so.
    fn refused(&self, words: &str) -> Option<String> {
        let words: Vec<_> = words.split(' ').map(OsString::from).collect();
        let checked = self.writes().check(&words, &self.place());
        checked.err().map(|err| err.to_string())
    }
}

#[test]
fn no_word_may_lead_to_where_a_command_writes() {
    let disk = Disk::new();
    let (project, own) = (disk.project.display(), disk.own.display());
    disk.program(&disk.project.join("tool"), "");
    disk.program(&disk.own.join("tool"), "");
    std::os::unix::fs::symlink(disk.project.join("tool"), disk.own.join("link")).unwrap();
    for fine in [
        "./server".to_string(),
        "./server --stdio --port=80 a:b".into(),
        format!("{own}/tool ./server {own}/gone --config={own}/a.json"),
        format!("./server https://a.example{project}/x"),
        "./server ~/own/a.json ~project/x --at=~ @own/tool".into(),
    ] {
        assert_eq!(disk.refused(&fine), None, "{fine}");
    }
    for word in [
        format!("{project}/tool"),
        format!("./server {project}/tool"),
        // It is not there yet, and a command could make it.
        format!("./server {project}/new"),
        format!("./server {project}"),
        format!("./server {own}/link"),
        format!("./server {own}/../project/tool"),
        "./server ../../project/tool".into(),
        format!("./server --config={project}/a.json"),
        format!("./server -I{project}/lib"),
        format!("./server {own}:{project}"),
        format!("./server --read={own}/a.json,{project}/a.json"),
        format!("./server a={own};b={project}/lib"),
        format!("./server [{own}/a.json,{project}/a.json]"),
        format!("./server ({project}/lib)"),
        format!("./server a|{project}/lib"),
        format!(
            "./server file:%2F%2F{}",
            format!("{project}/lib").replace('/', "%2f")
        ),
        "./server --config=$HOME/project/a.json".into(),
        "./server --config=${HOME}/project/a.json".into(),
        format!("./server @{project}/words"),
        "./server --config=~/project/a.json".into(),
    ] {
        let why = disk.refused(&word).unwrap_or_default();
        assert!(
            why.contains(" leads to ") && why.contains("where this session's commands can write"),
            "{word}: {why}"
        );
    }
    // Its name has the signs that part a word.
    let project = disk.own.join("a=b,c");
    std::fs::create_dir(&project).unwrap();
    let disk = Disk { project, ..disk };
    let project = disk.project.display();
    for word in [
        format!("./server {project}/tool"),
        format!("./server --config={project}/a.json"),
        format!("./server -I{project}"),
    ] {
        let why = disk.refused(&word).unwrap_or_default();
        assert!(
            why.contains(&format!(" leads to {project}")),
            "{word}: {why}"
        );
    }
    let gone = disk.refused("./gone").unwrap();
    assert!(gone.starts_with("could not find the program "), "{gone}");
}

#[test]
fn what_a_script_and_env_name_is_looked_at_too() {
    let disk = Disk::new();
    let (project, own) = (disk.project.display(), disk.own.display());
    let script = |line: &str| disk.program(&disk.folder.join("script"), &format!("{line}\nx\n"));
    std::fs::create_dir(disk.project.join("bin")).unwrap();
    disk.program(&disk.project.join("bin/theirs"), "");
    disk.program(&disk.project.join("bin/both"), "");
    disk.program(&disk.own.join("both"), "");
    disk.program(&disk.own.join("mine"), "");
    std::os::unix::fs::symlink(disk.project.join("bin/theirs"), disk.own.join("link")).unwrap();
    for (line, why) in [
        ("#!/bin/sh".to_string(), None),
        ("echo #!/nowhere".into(), None),
        (format!("#! {own}/mine -u"), None),
        ("#!/usr/bin/env mine".into(), None),
        ("#!/usr/bin/env -S mine -u".into(), None),
        // It is taken from the folder that commands cannot write.
        ("#!/usr/bin/env both".into(), None),
        (format!("#!{project}/bin/theirs"), Some("leads to")),
        ("#!/usr/bin/env link".into(), Some("leads to")),
        // Others look a program up in the same way.
        ("#!/bin/sh link".into(), Some("leads to")),
        (
            "#!/usr/bin/env theirs".into(),
            Some("could not find theirs"),
        ),
        (
            format!("#!/usr/bin/env {project}/bin/theirs"),
            Some("leads to"),
        ),
        ("#!./script".into(), Some("too many other scripts")),
    ] {
        script(&line);
        let refused = disk.refused("./script");
        let fits = match (&refused, why) {
            (None, None) => true,
            (Some(refused), Some(why)) => refused.contains(why),
            _ => false,
        };
        assert!(fits, "{line}: {refused:?}");
    }
}

#[test]
fn a_server_gets_no_path_where_a_command_could_put_a_program() {
    let disk = Disk::new();
    let link = disk.own.join("link");
    std::os::unix::fs::symlink(&disk.project, &link).unwrap();
    let given = [
        disk.project.join("bin"),
        "".into(),
        ".".into(),
        "bin".into(),
        link,
        disk.own.clone(),
        "/usr/bin".into(),
    ];
    let given = std::env::join_paths(given).unwrap();
    let kept = std::env::join_paths([disk.own.clone(), "/usr/bin".into()]).unwrap();
    assert_eq!(disk.writes().search(&given), kept);

    // Commands with the whole disk can write an approval too: nothing is left to keep from them.
    let whole = Writes {
        commands: PermissionProfile::Disabled.file_system_sandbox_policy(),
        ..disk.writes()
    };
    assert_eq!(whole.changed(&disk.project), None);
}

#[test]
fn another_version_of_skel_or_a_person_starts_nothing_here() {
    let home = tempfile::tempdir().unwrap();
    for launch in ["", "{}", r#"{"name":"a"}"#] {
        let refused = run(home.path(), launch, None).unwrap_err();
        assert_eq!(refused.to_string(), "only Skel itself starts this");
    }
}

#[test]
fn a_server_has_a_temporary_folder_of_its_own_as_long_as_it_runs() {
    let home = tempfile::tempdir().unwrap();
    let one = Temporary::new(home.path(), "docs").unwrap();
    std::fs::write(one.path.join("a"), "x").unwrap();
    let other = Temporary::new(home.path(), "docs").unwrap();
    assert!(one.path.join("a").exists() && one.path != other.path);
    let mode = one.path.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    // The temporary folder of macOS is behind a link.
    let all = home.path().canonicalize().unwrap().join("tmp/mcp");
    assert!(one.path.starts_with(&all));
    // One that was killed leaves its own behind, and the next one takes it away.
    let left = all.join("docs-left");
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("a"), "x").unwrap();
    // Neither a folder that its server shut keeps it, nor where a link in it leads is touched.
    let theirs = home.path().join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("a"), "x").unwrap();
    let mode = |path: &Path, mode| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    for own in [&left, &one.path] {
        std::fs::create_dir_all(own.join("shut/deep/er")).unwrap();
        std::os::unix::fs::symlink(&theirs, own.join("shut/deep/link")).unwrap();
        for shut in ["shut/deep/er", "shut/deep", "shut"] {
            mode(&own.join(shut), 0);
        }
    }
    mode(&theirs, 0o500);
    mode(&left, 0);
    drop(one);
    assert_eq!(std::fs::read_dir(&all).unwrap().count(), 2);
    drop(Temporary::new(home.path(), "docs").unwrap());
    assert!(!left.exists() && other.path.exists());
    drop(other);
    assert_eq!(std::fs::read_dir(&all).unwrap().count(), 0);
    let kept = theirs.metadata().unwrap().permissions().mode();
    assert!(kept & 0o777 == 0o500 && theirs.join("a").exists());
}
