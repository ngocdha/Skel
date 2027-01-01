//! What the window says in words of its own, in the voice of the terminal interface: Skel is the
//! one who acts, plain words come first, and a hint names the next step.

use std::io::Read as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::path::PathBuf;

use skel_events::Cause;
use skel_events::Session;
use skel_events::one_row;

/// A failed request: what it means, what to do next, and the server's own words under that.
/// `kept` says that the engine has the person's message.
pub fn failure(text: &str, cause: Cause, session: &Session, kept: bool) -> String {
    let host = one_row(session.route.split(" · ").next().unwrap_or_default());
    let again = if kept {
        "Your message is kept. Send \"go on\" to try again."
    } else {
        "Then try again."
    };
    let (what, next) = match cause {
        Cause::Other => {
            return format!(
                "{text}{}",
                if kept {
                    format!("\n{again}")
                } else {
                    String::new()
                }
            );
        }
        Cause::NoAnswer if session.device => (
            format!("No answer from {host}"),
            format!("Start the server. {again}"),
        ),
        Cause::NoAnswer if session.nearby => (
            format!("No answer from {host}"),
            format!("Start the server, or check the network. {again}"),
        ),
        Cause::NoAnswer => (
            format!("No answer from {host}"),
            format!("Check the network. {again}"),
        ),
        Cause::Key => (
            format!("{host} rejected the login or API key"),
            match (&session.login, &session.key) {
                (Some(login), _) => format!("Run this in a terminal: {login}\n{again}"),
                (None, Some(key)) => format!(
                    "Change the key, {}, in Settings → Providers, then resume the session: Skel \
                     reads the key only when a session starts.",
                    one_row(key)
                ),
                (None, None) => "Check the profile, then resume the session.".into(),
            },
        ),
        Cause::Model => (
            format!(
                "{host} has no model {}, or there is nothing at this address",
                one_row(&session.model)
            ),
            format!(
                "Check model and base_url in {}.config.toml, then start a new session: this one \
                 keeps its model.",
                one_row(&session.profile)
            ),
        ),
        Cause::Spent => (
            format!("The plan, quota or balance at {host} is used up"),
            format!("Wait until it resets, or top it up. {again}"),
        ),
        Cause::Busy => (
            format!("{host} is busy or limiting your requests"),
            format!("Wait a little. {again}"),
        ),
        Cause::Broke => (format!("{host} failed while answering"), again.into()),
        Cause::Ceiling => (
            "The session has reached a limit you set".into(),
            "Skel sends nothing more to the model. To continue, close the session and resume it. \
             Raise a limit on tokens or spending first; one on requests starts again at 0."
                .into(),
        ),
        Cause::Full => {
            // The engine's words for this name what cannot be done here.
            return "The context window is full\nSkel couldn't compact the conversation, \
                    and kept all of it. Start a new session."
                .into();
        }
    };
    format!("{what}\n{next}\n{}", text.trim()).trim_end().into()
}

/// Why a session did not start, where the engine's own words speak of its insides.
pub fn not_started(why: &str) -> String {
    if why.contains("filesystem policy excluding its login") {
        return "From this folder, the profile's commands could read Claude Code's login. Choose \
                a project's folder, not your home folder. If you did, restrict what the profile \
                may read."
            .into();
    }
    if why.contains("already has an active writer") || why.contains("open elsewhere") {
        return "This session is open in another window or terminal. Close it there first.".into();
    }
    why.into()
}

/// A folder, from the person's home where it is in there.
pub fn folder(path: &Path, home: Option<&Path>) -> String {
    let inside = home.filter(|home| home.is_absolute());
    let inside = inside.and_then(|home| path.strip_prefix(home).ok());
    let said = match inside {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    };
    one_row(&said)
}

/// A file as it is called from the session's folder on.
pub fn below(file: &str, folder: &Path) -> String {
    let own = Path::new(file);
    let own = own.strip_prefix(folder).unwrap_or(own);
    one_row(&own.to_string_lossy())
}

/// The last part of a folder's name.
pub fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    one_row(&name.to_string_lossy())
}

/// The folder that the person wrote, from `~` or their home.
pub fn typed(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim();
    let path = match (text.strip_prefix('~'), home) {
        (Some(""), Some(home)) => home.to_path_buf(),
        (Some(rest), Some(home)) if rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => text.into(),
    };
    path.is_absolute().then_some(path)
}

/// The command that a message begins with, as `/usage`, which the window has none of. A model
/// would take it for a message, and go on with whatever came before. A path is no command.
pub fn command(text: &str) -> Option<&str> {
    let first = text.split_whitespace().next()?;
    let name = first.strip_prefix('/')?;
    let named = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    (named && !Path::new(first).exists()).then_some(first)
}

/// Whether every word of `filter` is in one of `texts`, in capitals or not. A filter without a word
/// finds everything.
pub fn found(filter: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|own| own.to_lowercase()).collect();
    let mut words = filter.split_whitespace().map(str::to_lowercase);
    words.all(|word| texts.iter().any(|own| own.contains(&word)))
}

/// How long ago something was, briefly.
pub fn ago(then: u64, now: u64) -> String {
    let seconds = now.saturating_sub(then);
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{} min", seconds / 60),
        3600..86_400 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86_400),
    }
}

/// A count of tokens, briefly.
pub fn tokens(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..100_000 => format!("{:.1}k", count as f64 / 1e3),
        100_000..1_000_000 => format!("{}k", count / 1000),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

/// The size of files, as `1.2 GB`.
pub fn bytes(size: u64) -> String {
    let size = size as f64;
    match size {
        ..1e6 => format!("{:.0} KB", (size / 1e3).ceil()),
        ..1e9 => format!("{:.0} MB", size / 1e6),
        _ => format!("{:.1} GB", size / 1e9),
    }
}

/// How many tokens the person wrote, as `32768`, `32k` or `1M`. A model's `k` is 1024, as its maker
/// counts it.
pub fn many(text: &str) -> Option<i64> {
    let text = text.trim().replace([',', '_', ' '], "").to_lowercase();
    let (number, times) = match text.strip_suffix(['k', 'm']) {
        Some(number) if text.ends_with('k') => (number, 1024),
        Some(number) => (number, 1024 * 1024),
        None => (&text[..], 1),
    };
    let number: i64 = number.parse().ok()?;
    number.checked_mul(times).filter(|own| *own > 0)
}

/// The text of a small file of Git's. The window waits for it, and a command can have put anything in its
/// place: a pipe that nobody writes to, or a file without an end.
fn small(path: &Path) -> Option<String> {
    const MOST: u64 = 64 << 10;
    // Opening a device can already do something.
    path.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    let file = options.open(path).ok()?;
    file.metadata().ok().filter(std::fs::Metadata::is_file)?;
    let mut text = String::new();
    file.take(MOST + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= MOST).then_some(text)
}

/// The top of the checkout that `folder` is in.
pub fn repository(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|own| own.join(".git").exists())
}

/// The project that a folder belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// The folder that has its name.
    pub path: PathBuf,
    /// Where new work in it begins.
    pub folder: PathBuf,
}

/// The project in `folder`. A worktree has the name of its branch, so it goes by the checkout that it
/// was made from, and a folder in it by the same one there.
pub fn project(folder: &Path) -> Project {
    let worktree = || {
        let top = repository(folder)?;
        let link = small(&top.join(".git"))?;
        let own = top.join(link.strip_prefix("gitdir:")?.trim());
        // It can be relative, or go through a link.
        let own = own.canonicalize().unwrap_or(own);
        let all = own.parent().filter(|all| all.ends_with("worktrees"))?;
        let git = all.parent()?;
        // Beside the files of a checkout it is called `.git`. Without one it can be `.bare`, or has the
        // name itself.
        let hidden = git.file_name()?.as_encoded_bytes().starts_with(b".");
        let mut path = if hidden { git.parent()? } else { git }.to_path_buf();
        path.extend(folder.strip_prefix(top).ok()?);
        let folder = match git.ends_with(".git") {
            true => path.clone(),
            false => folder.into(),
        };
        Some(Project { path, folder })
    };
    worktree().unwrap_or_else(|| Project {
        path: folder.into(),
        folder: folder.into(),
    })
}

/// The branch that is checked out in `folder`, by the files of Git alone.
pub fn branch(folder: &Path) -> Option<String> {
    let git = repository(folder)?.join(".git");
    // In a linked worktree it is a file that names the folder.
    let git = match small(&git) {
        Some(file) => git.parent()?.join(file.strip_prefix("gitdir:")?.trim()),
        None => git,
    };
    let head = small(&git.join("HEAD"))?;
    let head = head.trim();
    let name = match head.strip_prefix("ref: refs/heads/") {
        Some(name) => name,
        None => head.get(..8)?,
    };
    Some(one_row(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_names_the_next_step_and_keeps_the_servers_words() {
        let session = Session {
            route: "api.example.com".into(),
            profile: "p".into(),
            model: "m\u{202e}".into(),
            key: Some("SOME_KEY".into()),
            ..Session::default()
        };
        let causes = [
            (Cause::NoAnswer, "network"),
            (Cause::Key, "SOME_KEY"),
            (Cause::Model, "p.config.toml"),
            (Cause::Spent, "used up"),
            (Cause::Busy, "Wait"),
            (Cause::Broke, "failed"),
        ];
        for (cause, next) in causes {
            let said = failure("its own words", cause, &session, true);
            assert!(
                said.contains(next) && said.ends_with("its own words"),
                "{said}"
            );
            // The keys and commands of the terminal interface are not there.
            assert!(!said.contains("ctrl") && !said.contains("cmd"), "{said}");
            assert!(!said.contains('/'), "{said}");
            assert!(!said.contains('\u{202e}'), "{said}");
        }
        let nearby = Session {
            route: "192.168.1.20:8080 · your network, not encrypted".into(),
            nearby: true,
            plain: true,
            ..session.clone()
        };
        let none = failure("x", Cause::NoAnswer, &nearby, true);
        assert!(
            none.starts_with("No answer from 192.168.1.20:8080\nStart the server, or check"),
            "{none}"
        );
        assert_eq!(failure("why", Cause::Other, &session, false), "why");
        assert!(failure("why", Cause::Other, &session, true).contains("go on"));
        assert!(!failure("ctrl+c", Cause::Full, &session, true).contains("ctrl"));
        let login = Session {
            login: Some("skel login".into()),
            ..session
        };
        assert!(failure("x", Cause::Key, &login, false).contains("skel login"));
    }

    #[test]
    fn a_session_that_does_not_start_says_why_in_plain_words() {
        assert!(not_started("the session is open elsewhere; leave it").contains("another window"));
        let own = "Claude Code requires a filesystem policy excluding its login in ~/.claude";
        assert!(not_started(own).contains("Choose a project's folder"));
        assert_eq!(not_started("missing profile x"), "missing profile x");
    }

    #[test]
    fn a_folder_reads_from_home_and_is_found_from_there() {
        let home = Some(Path::new("/home/you"));
        for (path, said) in [
            ("/home/you", "~"),
            ("/home/you/a b", "~/a b"),
            ("/home/your", "/home/your"),
            ("/w", "/w"),
        ] {
            assert_eq!(folder(Path::new(path), home), said);
            assert_eq!(typed(said, home).as_deref(), Some(Path::new(path)));
        }
        assert_eq!(folder(Path::new("/a\nb"), None), "/a b");
        for none in ["", "a", "./a", "~you/a"] {
            assert_eq!(typed(none, home), None, "{none}");
        }
        assert_eq!(typed("~", None), None);
        assert_eq!(name(Path::new("/a/b")), "b");
        assert_eq!(name(Path::new("/")), "/");
    }

    #[test]
    fn a_command_is_told_from_a_path() {
        for (text, own) in [
            ("/usage", Some("/usage")),
            ("/effort high", Some("/effort")),
            ("/home/you/a.rs has a bug", None),
            ("/tmp is full", None),
            ("/ is full", None),
            ("//usage", None),
            ("/a.rs", None),
            ("say /usage", None),
            ("", None),
        ] {
            assert_eq!(command(text), own, "{text}");
        }
    }

    #[test]
    fn a_filter_finds_what_has_every_word_of_it() {
        let texts = ["Fix the Parser's tests", "~/Work/skel", "deepseek-flash"];
        for (filter, there) in [
            ("", true),
            ("  \t ", true),
            ("parser", true),
            ("PARSER fix", true),
            ("fix  flash\twork", true),
            ("~/work/sk", true),
            ("ser's", true),
            ("parser website", false),
            ("fixes", false),
            // A word is in one of them whole, and not half in one and half in the next.
            ("testswork", false),
            ("tests ~", true),
        ] {
            assert_eq!(found(filter, &texts), there, "{filter:?}");
        }
        assert!(found("ÄRGER é", &["ärger", "É"]));
        assert!(found("", &[]) && !found("a", &[]));
    }

    #[test]
    fn times_and_counts_are_brief() {
        let of = |seconds: u64| ago(1_000_000 - seconds, 1_000_000);
        assert_eq!(
            [0, 60, 7_200, 200_000].map(of),
            ["now", "1 min", "2 h", "2 d"]
        );
        assert_eq!(ago(10, 5), "now");
        let said = [999, 1_000, 123_456, 2_500_000].map(tokens);
        assert_eq!(said, ["999", "1.0k", "123k", "2.5M"]);
    }

    #[test]
    fn a_worktree_belongs_to_the_checkout_it_was_made_from() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let at = |own: &str| root.join(own);
        // The files of Git where they are, and the worktree that says so.
        let linked = |git: &str, own: &str, says: &str| {
            std::fs::create_dir_all(at(git).join("worktrees/fix")).unwrap();
            std::fs::create_dir_all(at(own).join("sub")).unwrap();
            std::fs::write(at(own).join(".git"), format!("gitdir: {says}\n")).unwrap();
        };
        let of = |own: &str| {
            let own = project(&at(own));
            (own.path, own.folder)
        };
        let same = |own: &str| (at(own), at(own));
        let whole = at("harbor/.git/worktrees/fix").display().to_string();
        for says in [whole.as_str(), "../../harbor/.git/worktrees/fix"] {
            linked("harbor/.git", "trees/fix", says);
            assert_eq!(of("harbor"), same("harbor"));
            assert_eq!(of("trees/fix"), same("harbor"));
            assert_eq!(of("trees/fix/sub"), same("harbor/sub"));
            assert_eq!(of("trees"), same("trees"));
            assert_eq!(of("trees/gone"), same("trees/gone"));
        }
        assert_eq!(repository(&at("trees/fix/sub")), Some(&*at("trees/fix")));
        // A repository without a checkout of its own has none where work could begin.
        linked("quay.git", "quay/fix", "../../quay.git/worktrees/fix");
        assert_eq!(of("quay/fix"), (at("quay.git"), at("quay/fix")));
        linked("pier/.bare", "pier/fix", "../.bare/worktrees/fix");
        assert_eq!(of("pier/fix"), (at("pier"), at("pier/fix")));
        // The checkout is gone or was moved. It is known by its place all the same.
        linked(
            "old/.git",
            "trees/old",
            &at("old/.git/worktrees/fix").display().to_string(),
        );
        std::fs::remove_dir_all(at("old")).unwrap();
        assert_eq!(of("trees/old"), same("old"));
        // A submodule has a link too, and is a project of its own.
        std::fs::write(
            at("trees/fix/sub/.git"),
            "gitdir: ../../../harbor/.git/modules/sub",
        )
        .unwrap();
        assert_eq!(of("trees/fix/sub"), same("trees/fix/sub"));
        std::fs::write(at("trees/fix/.git"), "nonsense").unwrap();
        assert_eq!(of("trees/fix"), same("trees/fix"));
    }

    #[test]
    fn a_branch_is_read_without_running_git() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        assert_eq!(branch(&at("")), None);
        std::fs::create_dir_all(at("main/.git/worktrees/w")).unwrap();
        std::fs::create_dir_all(at("main/src")).unwrap();
        std::fs::create_dir_all(at("w")).unwrap();
        std::fs::write(at("main/.git/HEAD"), "ref: refs/heads/a/b\n").unwrap();
        assert_eq!(branch(&at("main/src")).as_deref(), Some("a/b"));
        std::fs::write(at("w/.git"), "gitdir: ../main/.git/worktrees/w\n").unwrap();
        let commit = "0123456789abcdef0123456789abcdef01234567\n";
        std::fs::write(at("main/.git/worktrees/w/HEAD"), commit).unwrap();
        assert_eq!(branch(&at("w")).as_deref(), Some("01234567"));
        std::fs::write(at("w/.git"), "nonsense").unwrap();
        assert_eq!(branch(&at("w")), None);
    }

    #[test]
    fn nothing_in_the_place_of_a_file_of_gits_holds_the_window_up() {
        let root = tempfile::tempdir().unwrap();
        let at = |name: &str| root.path().join(name);
        std::fs::create_dir_all(at("pipe")).unwrap();
        let pipe = at("pipe/.git");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        std::fs::create_dir_all(at("device")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", at("device/.git")).unwrap();
        std::fs::create_dir_all(at("large")).unwrap();
        let large = std::fs::File::create(at("large/.git")).unwrap();
        large.set_len(1 << 40).unwrap();
        for name in ["pipe", "device", "large"] {
            assert_eq!(branch(&at(name)), None, "{name}");
            assert_eq!(project(&at(name)).path, at(name));
        }
    }
}
