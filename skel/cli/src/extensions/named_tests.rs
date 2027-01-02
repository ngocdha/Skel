//! Unit tests for tracking external files referenced by MCP server `run` lines (`extensions/named.rs`).

use std::os::unix::fs::MetadataExt as _;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::fs::symlink;

use super::*;

/// The folder of an extension, and one elsewhere.
struct Disk {
    _root: tempfile::TempDir,
    own: PathBuf,
    other: PathBuf,
}

impl Disk {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let at = root.path().canonicalize().unwrap();
        let [own, other] = ["own", "other"].map(|name| at.join(name));
        for made in [&own, &other] {
            std::fs::create_dir(made).unwrap();
        }
        Self {
            _root: root,
            own,
            other,
        }
    }

    fn program(&self, path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn place(&self) -> Place<'_> {
        Place {
            folder: &self.own,
            user: Some(self.other.clone()),
            search: std::env::join_paths([self.other.join("bin"), "/usr/bin".into()]).unwrap(),
            every: true,
        }
    }

    fn files(&self, line: &str) -> Files {
        let words: Vec<_> = line.split(' ').map(OsString::from).collect();
        self.place().elsewhere(&words).unwrap()
    }
}

#[test]
fn a_whole_path_is_found_whatever_stands_before_it() {
    let disk = Disk::new();
    let names = |word: &str| {
        let all = disk.place().names(&["./server".into(), word.into()]);
        let all = all.unwrap().into_iter().map(|own| own.path);
        all.collect::<Vec<_>>()
    };
    for word in [
        "/a/b.js",
        "--config=/a/b.js",
        "-I/a/b.js",
        "x/a/b.js",
        "@/a/b.js",
        "[/a/b.js,/c]",
        "[/c,/a/b.js]",
        "(/a/b.js)",
        "{x:/a/b.js}",
        "x|/a/b.js",
        "%/a/b.js%",
        "a=1;b=/a/b.js",
        "exec${IFS}/a/b.js",
        "file:///a/b.js",
        "%2Fa%2Fb.js",
        "file:%2f%2F%2fa/b%2ejs",
    ] {
        assert!(names(word).contains(&"/a/b.js".into()), "{word}");
    }
    // A name can have such a sign as well, also in a list.
    for whole in ["/a,b/c=d", "/a:b", "/a%20b", "/@a/b(1).js"] {
        for word in [format!("--x={whole}"), format!("[{whole},/c]")] {
            assert!(names(&word).contains(&whole.into()), "{word}");
        }
    }
    let users = disk.other.join("b.js");
    for word in [
        "~/b.js",
        "--a=~/b.js",
        "$HOME/b.js",
        "x:${HOME}/b.js",
        "%24HOME%2Fb.js",
    ] {
        assert!(names(word).contains(&users), "{word}");
    }
    assert!(!names("~me/b.js").contains(&users));

    // A file of the extension is that one, whatever its path ends in.
    disk.program(&disk.own.join("lib/tmp/x"), "");
    for word in ["./lib/tmp/x", "lib/tmp/x"] {
        let own = names(word);
        assert!(own.contains(&disk.own.join(word)) && !own.contains(&"/tmp/x".into()));
    }
    assert!(names("lib/tmp/y").contains(&"/tmp/y".into()));
}

#[test]
fn the_files_elsewhere_are_what_runs_and_what_is_named() {
    let disk = Disk::new();
    let other = disk.other.display();
    for name in ["tool", "a.json", "bin/node", "@x/b.js"] {
        disk.program(&disk.other.join(name), "x");
    }
    symlink(disk.other.join("tool"), disk.other.join("link")).unwrap();
    disk.program(&disk.own.join("server"), "#!/usr/bin/env node\n");
    disk.program(&disk.own.join("whole"), &format!("#!{other}/tool -u\n"));
    let second = format!("#!{other}/second-tool\n");
    disk.program(&disk.other.join("second"), &second);
    disk.program(&disk.other.join("second-tool"), "x");
    disk.program(&disk.own.join("out"), "#!./../other/tool\n");
    let wait = std::process::Command::new("mkfifo")
        .arg(disk.other.join("pipe"))
        .status();
    assert!(wait.unwrap().success());
    for (line, found) in [
        ("./server --stdio", &["bin/node"][..]),
        ("./whole", &["tool"]),
        // The shell runs it, whatever its first line says.
        ("/bin/sh ./whole", &[]),
        ("OTHER/tool --config=OTHER/a.json", &["a.json", "tool"]),
        ("./whole [OTHER/@x/b.js,/c]", &["@x/b.js", "tool"]),
        ("OTHER/link", &["link"]),
        ("OTHER/second", &["second", "second-tool"]),
        // A program can look this up too.
        ("/bin/sh -s node", &["bin/node"]),
        ("OTHER/tool ./out", &["tool"]),
        // Nothing is there, or no file. The last one holds nobody up.
        ("/bin/sh ./whole OTHER/new OTHER", &[]),
        ("OTHER/pipe", &[]),
    ] {
        let own = disk.files(&line.replace("OTHER", &other.to_string()));
        let own = own
            .into_keys()
            .map(|own| own.replace(&format!("{other}/"), ""));
        assert_eq!(own.collect::<Vec<_>>(), found, "{line}");
    }
    // What leads out of the folder is not the extension's own.
    let out = disk.files("./out").into_keys().next().unwrap();
    assert!(out.ends_with("own/../other/tool"), "{out}");
    let own = [disk.own.join("self")];
    disk.program(&own[0], "#!./self\n");
    let why = disk.place().elsewhere(&["./self".into()]).unwrap_err();
    assert!(why.to_string().contains("too many other scripts"));

    // Where a server starts the first one in PATH counts.
    disk.program(&disk.other.join("more/node"), "y");
    let (first, second) = (disk.other.join("bin"), disk.other.join("more"));
    let mut place = disk.place();
    place.search = std::env::join_paths([first.clone(), second]).unwrap();
    let server = ["./server".into()];
    assert_eq!(place.elsewhere(&server).unwrap().len(), 2);
    let was = place.elsewhere(&server).unwrap();
    place.every = false;
    let now = || place.elsewhere(&server).unwrap();
    assert_eq!(now().len(), 1);
    assert_eq!(place.missing("./server".as_ref()), None);
    // One that the line names as well may not go.
    let line = ["./server".into(), first.join("node").into_os_string()];
    let was_named = place.elsewhere(&line).unwrap();
    let gone = news(&was_named, &Files::new());
    assert_eq!(gone, None, "it is there still");
    // The other one does nothing. It can go, but not come first.
    std::fs::remove_file(disk.other.join("more/node")).unwrap();
    assert_eq!(news(&was, &now()), None);
    std::fs::remove_file(disk.other.join("bin/node")).unwrap();
    let gone = first.join("node");
    let said = news(&was_named, &Files::new());
    assert_eq!(said, Some(format!("{} was removed", gone.display())));
    disk.program(&disk.other.join("more/node"), "z");
    let node = disk.other.join("more/node");
    assert_eq!(
        news(&was, &now()),
        Some(format!("{} changed", node.display()))
    );
    // `env` goes on to it from one that is no program.
    std::fs::write(disk.other.join("bin/node"), "x").unwrap();
    assert_eq!(now().len(), 2);
    place.search = OsString::new();
    assert_eq!(place.missing("./server".as_ref()), Some("node".into()));
    assert_eq!(place.missing("./whole".as_ref()), None);
}

#[test]
fn a_file_elsewhere_is_known_by_what_is_in_it() {
    let disk = Disk::new();
    let (tool, more) = (disk.other.join("tool"), disk.other.join("more"));
    let line = format!("{} --config={}", tool.display(), more.display());
    std::fs::write(&tool, "one").unwrap();
    let was = disk.files(&line);
    assert_eq!(was.values().next().unwrap().size, 3);
    let news = || news(&was, &disk.files(&line)).unwrap_or_default();
    assert_eq!(news(), "");
    std::fs::write(&tool, "two").unwrap();
    assert_eq!(news(), format!("{} changed", tool.display()));
    // By another name of the same file it could change right after somebody looked.
    let same = disk.own.join("same");
    std::fs::hard_link(&tool, &same).unwrap();
    let why = |path: &Path| {
        let refused = disk.place().elsewhere(&[path.into()]).unwrap_err();
        refused.to_string()
    };
    let second = format!(
        "{} has a second name somewhere, a hard link",
        tool.display()
    );
    assert!(why(&tool).starts_with(&second), "{}", why(&tool));
    // So can one that takes long to read. Its size is known at once.
    let large = disk.other.join("large");
    File::create(&large).unwrap().set_len(600 << 20).unwrap();
    let has = format!(
        "{} has 600 MB, and Skel compares at most 512 MB",
        large.display()
    );
    assert!(why(&large).starts_with(&has), "{}", why(&large));
    std::fs::remove_file(&tool).unwrap();
    assert_eq!(news(), format!("{} was removed", tool.display()));
    // What it leads to counts.
    symlink(&same, &tool).unwrap();
    assert_eq!(news(), format!("{} changed", tool.display()));
    std::fs::write(&same, "one").unwrap();
    assert_eq!(news(), "");
    std::fs::write(&more, "x").unwrap();
    assert_eq!(news(), format!("{} is new", more.display()));
}

#[test]
fn a_file_that_only_root_can_change_is_left_out() {
    let disk = Disk::new();
    let shell = Path::new("/bin/sh");
    let me = disk.own.metadata().unwrap().uid();
    // In a container a test can be root, or `/` be somebody else's.
    let roots = Path::new("/").metadata().unwrap().uid() == 0 && me != 0;
    assert_eq!(is_roots(shell), roots);
    symlink(shell, disk.other.join("sh")).unwrap();
    symlink("loop", disk.other.join("loop")).unwrap();
    for path in [
        // The link to it is somebody's own.
        disk.other.join("sh"),
        disk.other.join("loop"),
        disk.other.clone(),
        // Everybody makes files there.
        "/tmp".into(),
        "/gone".into(),
    ] {
        assert!(!is_roots(&path), "{}", path.display());
    }
}

#[test]
fn a_link_to_a_program_of_the_system_counts_by_where_it_leads() {
    let disk = Disk::new();
    if !is_roots(Path::new("/bin/sh")) {
        // A test that is root itself has no such file.
        return;
    }
    // As a virtual environment has them, in a folder that is behind a link as well.
    std::fs::create_dir(disk.other.join("venv")).unwrap();
    symlink("venv", disk.other.join("work")).unwrap();
    symlink("/bin/sh", disk.other.join("venv/python3")).unwrap();
    symlink("python3", disk.other.join("venv/python")).unwrap();
    let python = disk.other.join("work/python").display().to_string();
    let was = disk.files(&python);
    let own = &was[&python];
    // An update of the system changes the bytes there, and nobody is asked for that.
    assert_eq!((own.size, own.digest), (0, [0; 32]));
    let end = own.leads.clone().unwrap();
    assert!(end.ends_with("/sh") && is_roots(Path::new(&end)), "{end}");
    assert_eq!(news(&was, &disk.files(&python)), None);
    let changed = Some(format!("{python} changed"));
    std::fs::write(disk.other.join("tool"), "x").unwrap();
    for other in ["/bin/cat", "../tool"] {
        std::fs::remove_file(disk.other.join("venv/python3")).unwrap();
        symlink(other, disk.other.join("venv/python3")).unwrap();
        assert_eq!(news(&was, &disk.files(&python)), changed, "{other}");
    }
}

#[test]
fn an_interpreter_gets_a_script_and_no_code() {
    let of = |line: &str| {
        let words: Vec<_> = line.split(' ').map(String::from).collect();
        script(&words).map(|own| own.map(String::from))
    };
    for (line, file) in [
        ("/usr/bin/node ./server.js -e x", Some("./server.js")),
        ("/usr/bin/node --no-warnings -r ./a.js /b.js", Some("/b.js")),
        ("/usr/bin/node --import ./a.js server", Some("server")),
        ("/usr/bin/node22 -- ./a.js", Some("./a.js")),
        (
            "/usr/bin/python3.12 -Iu -W once ./a.py -c x",
            Some("./a.py"),
        ),
        ("/usr/bin/python3 -Wonce ./a.py", Some("./a.py")),
        ("/bin/bash -euo pipefail ./run.sh -c", Some("./run.sh")),
        ("/usr/bin/deno run --allow-read ./a.ts", Some("./a.ts")),
        ("/usr/bin/deno run ./a:b.ts", Some("./a:b.ts")),
        ("/usr/bin/node --env-file .env ./a.js", Some("./a.js")),
        ("/usr/bin/php8.3 -d a=e -f ./a.php", Some("./a.php")),
        ("/usr/bin/perl -Mre -I lib ./a.pl", Some("./a.pl")),
        ("/usr/bin/ruby -rset ./a.rb", Some("./a.rb")),
        // A module, a command of its own, and what Skel does not know as an interpreter.
        ("/usr/bin/python3 -m tracker -c x", None),
        ("/usr/bin/python3 -Imcalendar", None),
        ("/usr/bin/bun x tracker", None),
        ("/usr/bin/deno run -A jsr:@scope/server", None),
        ("/usr/bin/deno run npm:@scope/server@1.2/bin x.ts", None),
        ("/usr/bin/bun https://a.example/server.ts", None),
        ("/opt/server -c x -e y", None),
        ("/usr/bin/node", None),
    ] {
        assert_eq!(of(line).unwrap().as_deref(), file, "{line}");
    }
    for line in [
        "/bin/sh -c exec${IFS}./a.sh",
        "/bin/bash -lc x",
        "/bin/bash -euo pipefail -c x",
        "/usr/bin/fish -C x",
        "/usr/bin/fish --command=x",
        "/usr/bin/python3 -Ic x",
        "/usr/bin/python3 -cprint(1)",
        "/usr/bin/node -e x",
        "/usr/bin/node --no-warnings --eval=x",
        "/usr/bin/node22 -pe x",
        "/usr/bin/bun --print x",
        "/usr/bin/deno eval x",
        "/usr/bin/perl -ne x",
        "/usr/bin/ruby -e x",
        "/usr/bin/lua5.4 -e x",
        "/usr/bin/php8.3 -r x",
    ] {
        let why = of(line).unwrap_err().to_string();
        assert!(why.contains("script in the extension"), "{line}: {why}");
    }
}
