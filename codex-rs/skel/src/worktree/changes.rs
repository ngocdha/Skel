//! What differs in a folder of a checkout since a commit, as a patch.

use std::ffi::OsStr;
use std::ffi::OsString;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context;
use anyhow::ensure;

use super::CLEANS;
use super::at;
use super::programs;

/// The top of the checkout that `folder` is in.
pub fn top(folder: &Path) -> anyhow::Result<Option<PathBuf>> {
    // Without a repository there is no need to start Git.
    if !folder.ancestors().any(|dir| dir.join(".git").exists()) {
        return Ok(None);
    }
    at(folder).top()
}

/// All that differs in `folder` between `commit` and the files as they are now, those that Git does
/// not know of yet included, for `git apply` at the top of the checkout. Neither the repository nor
/// its index changes: Git gets an index and a place for new objects that are thrown away.
pub fn since(folder: &Path, commit: &str) -> anyhow::Result<Vec<u8>> {
    let mut git = at(folder);
    let settings = [
        // It would write to the repository.
        ("core.splitIndex", "false"),
        ("core.safecrlf", "false"),
        ("add.ignoreErrors", "false"),
    ];
    let settings = settings.map(|(name, value)| (name.to_string(), value.to_string()));
    git.settings.extend(settings);
    ensure!(
        !commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "{commit:?} is no commit"
    );
    let known = git.ask(&["cat-file", "-e", &format!("{commit}^{{commit}}")])?;
    known.with_context(|| format!("the repository no longer has commit {commit}"))?;
    let hooks = programs(&git, CLEANS)?;
    git.settings.extend(hooks);

    let own = |name: &str| {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", name];
        let found = git.path(&args)?;
        found.with_context(|| format!("Git cannot say where its {name} is"))
    };
    let (index, objects) = (own("index")?, own("objects")?);
    let thrown_away = tempfile::tempdir().context("make a temporary folder")?;
    let new_index = thrown_away.path().join("index");
    let new_objects = thrown_away.path().join("objects");
    std::fs::create_dir(&new_objects)?;
    // With it Git reads only the files that changed.
    if index.exists() {
        std::fs::copy(&index, &new_index).context("copy the index")?;
    }
    git.vars = vec![
        ("GIT_INDEX_FILE", new_index.into()),
        ("GIT_OBJECT_DIRECTORY", new_objects.into()),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", listed(&objects)),
    ];
    let run = |args: &[&str]| {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let output = git.run(&args)?;
        let why = String::from_utf8_lossy(&output.stderr).trim().to_string();
        ensure!(
            output.status.success(),
            "git {} failed: {why}",
            args[0].display()
        );
        Ok(output.stdout)
    };
    run(&["add", "--all", "--", "."])?;
    // Whatever the person set for their own eyes would make another patch of it.
    run(&[
        "diff",
        "--cached",
        "--binary",
        "--full-index",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--no-relative",
        "--submodule=short",
        "--unified=3",
        "--inter-hunk-context=0",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        commit,
        "--",
        ".",
    ])
}

/// `folder` as the one entry of a list that has a colon between two.
fn listed(folder: &Path) -> OsString {
    let text = folder.to_string_lossy();
    if cfg!(windows) || !text.contains(':') && !text.starts_with('"') {
        return folder.into();
    }
    let text = text.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{text}\"").into()
}
