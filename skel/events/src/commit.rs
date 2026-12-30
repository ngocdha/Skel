//! A commit that the person makes from what they were shown, and the branch it goes to.

use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;

use crate::lossy;

/// What a session's folder has that is not committed yet, as part of [`crate::window::Compared`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uncommitted {
    /// The branch that is checked out; `None` where it is a commit and no branch.
    pub branch: Option<String>,
    /// The commit that is checked out.
    pub head: String,
    pub files: Vec<Loose>,
    /// Who the commit is by, as Git has it. Without a name and an address Git makes none.
    pub author: Option<String>,
    /// What a `git commit` of the person's own would do besides, and this one does not.
    pub notes: Vec<String>,
    /// Why nothing can be committed now, for the person.
    pub blocked: Option<String>,
    /// The other branches, the last used first.
    pub branches: Vec<String>,
}

/// A file that is not as the last commit has it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Loose {
    #[serde(serialize_with = "lossy::path")]
    pub path: PathBuf,
    /// Names exactly what is in it now, or that it is gone.
    pub digest: String,
}

/// A yes to these files as they were shown, on the branch that was shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Commit {
    pub branch: Option<String>,
    pub head: String,
    /// It goes on this new branch, which the checkout is on from then on.
    pub fresh: Option<String>,
    pub message: String,
    pub files: Vec<Loose>,
}

/// What became of a commit, or of going to another branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Committed {
    Done {
        branch: String,
        /// The short name of the new commit.
        commit: String,
        files: usize,
        /// What the person types to push it. Skel does not push.
        push: String,
        /// What did not go as it should after that.
        note: Option<String>,
    },
    Switched {
        branch: String,
        files: usize,
        note: Option<String>,
    },
    /// Nothing was changed.
    Refused { why: String },
}
