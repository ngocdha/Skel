//! How a checkout stands, for the footer of either interface. Reading it starts no program that the
//! repository names, fetches nothing and takes no lock.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use crate::window::GitState;
use crate::within::within;

/// How long git may take: past it, nothing is known.
const WAIT: Duration = Duration::from_secs(3);

/// The state of the checkout that `cwd` is in, if it is in one.
pub fn read(cwd: &Path) -> Option<GitState> {
    // Outside a repository git is not run: on a Mac without the developer tools it opens a
    // window that offers to install them.
    cwd.ancestors().find(|dir| dir.join(".git").exists())?;
    if runs_filters(cwd) {
        let head = git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"])?;
        return Some(GitState {
            detached: head.trim() == "HEAD",
            head: head.trim().to_string(),
            ..GitState::default()
        });
    }
    let status = [
        "status",
        "--porcelain=v2",
        "--branch",
        "--no-renames",
        "--ignore-submodules=all",
    ];
    Some(parse(&git(cwd, &status)?))
}

/// Whether reading the state would run a filter that the repository's own config names: a program,
/// which git runs on a file that changed. Someone else's checkout may bring one, and nothing in it
/// was trusted yet. The person's own config is theirs. Unsure, it would.
fn runs_filters(cwd: &Path) -> bool {
    let Some(scopes) = git(cwd, &["config", "--list", "--null", "--show-scope"]) else {
        return true;
    };
    // The scope, then the name and its value, each to a NUL.
    let mut parts = scopes.split('\0');
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        let own = matches!(scope, "local" | "worktree");
        if own && entry.to_ascii_lowercase().starts_with("filter.") {
            return true;
        }
    }
    false
}

fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let mut git = Command::new("git");
    // A watcher the repository names is a program too, as is what it may fetch missing objects
    // with. The locks are the model's to take.
    git.args(["--no-optional-locks", "-c", "core.fsmonitor=false"])
        .args(args)
        .env("GIT_ALLOW_PROTOCOL", "none")
        .env("GIT_NO_LAZY_FETCH", "1")
        .current_dir(cwd);
    Some(String::from_utf8_lossy(&within(git, WAIT)?).into_owned())
}

/// What `git status --porcelain=v2 --branch` says, counted.
pub fn parse(status: &str) -> GitState {
    let mut git = GitState::default();
    let mut commit = "";
    for line in status.lines() {
        if let Some(oid) = line.strip_prefix("# branch.oid ") {
            commit = oid;
        } else if let Some(head) = line.strip_prefix("# branch.head ") {
            git.detached = head == "(detached)";
            git.head = head.to_string();
        } else if let Some(counts) = line.strip_prefix("# branch.ab ") {
            let mut counts = counts
                .split(' ')
                .map(|n| n.trim_start_matches(['+', '-']).parse().unwrap_or(0));
            git.ahead = counts.next().unwrap_or(0);
            git.behind = counts.next().unwrap_or(0);
        } else if line.starts_with("? ") {
            git.untracked += 1;
        } else if line.starts_with("u ") {
            git.conflicted += 1;
        } else if line.starts_with("1 ") {
            let mut codes = line.bytes().skip(2);
            git.staged += usize::from(codes.next().is_some_and(|code| code != b'.'));
            git.changed += usize::from(codes.next().is_some_and(|code| code != b'.'));
        }
    }
    if git.detached {
        git.head = commit.chars().take(7).collect();
    }
    git
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repositorys_own_filter_is_never_run() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let run = |args: &[&str]| {
            let person = ["-c", "user.name=a", "-c", "user.email=a@b.c"];
            let ran = Command::new("git")
                .args(person)
                .args(args)
                .current_dir(cwd)
                .output();
            assert!(ran.unwrap().status.success(), "{args:?}");
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(cwd.join("a.txt"), "one").unwrap();
        std::fs::write(cwd.join(".gitattributes"), "*.txt filter=a=b\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-qm", "x"]);
        std::fs::write(cwd.join("a.txt"), "two").unwrap();
        let state = read(cwd).unwrap();
        assert_eq!((state.head.as_str(), state.changed), ("main", 1));

        let marker = cwd.join("ran");
        let program = format!("touch '{}'; cat", marker.display());
        run(&["config", "filter.a=b.clean", &program]);
        let state = read(cwd).unwrap();
        assert_eq!((state.head.as_str(), state.changed), ("main", 0));
        assert!(!marker.exists());
    }

    #[test]
    fn a_status_is_counted() {
        let status = "# branch.oid 0123456789\n# branch.head main\n# branch.upstream o/main\n\
                      # branch.ab +2 -1\n1 M. N... 1 1 1 a a a\n1 MM N... 1 1 1 a a b\n\
                      1 .D N... 1 1 1 a a c\nu UU N... e\n? f\n";
        let expected = GitState {
            head: "main".into(),
            detached: false,
            ahead: 2,
            behind: 1,
            staged: 2,
            changed: 2,
            untracked: 1,
            conflicted: 1,
        };
        assert_eq!(parse(status), expected);
        let detached = parse("# branch.oid 0123456789\n# branch.head (detached)\n");
        assert_eq!(
            (detached.head.as_str(), detached.detached),
            ("0123456", true)
        );
        assert_eq!(parse("# branch.ab"), GitState::default());
    }
}
