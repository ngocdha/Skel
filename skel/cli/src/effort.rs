//! The effort that a person chose with `/effort`, kept for when the session is resumed.
//!
//! Core saves the effort of every turn, and not whether the profile or the person set it. Only a
//! choice may win over the profile, and only until the profile says something else.

use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;

use codex_config::ProfileV2Name;
use codex_core_api::AbsolutePathBuf;
use codex_core_api::ThreadId;
use codex_protocol::openai_models::ReasoningEffort;
use serde::Deserialize;
use serde::Serialize;

/// The folder in the home that has a file for each session with a choice, named after it.
pub const FOLDER: &str = "efforts";
/// How long a choice is kept for a session that nobody resumes.
const KEPT: Duration = Duration::from_secs(180 * 24 * 60 * 60);

#[derive(Debug, Serialize, Deserialize)]
struct Choice {
    /// What the profile said when it was made.
    profile: Option<String>,
    effort: String,
}

/// Where a session keeps its choice.
#[derive(Clone, Debug)]
pub struct Chosen {
    file: PathBuf,
    /// What the profile said as the session began.
    profile: Option<String>,
    /// What says it later: a session can outlive an edit of its profile.
    source: Option<Source>,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub home: AbsolutePathBuf,
    pub profile: ProfileV2Name,
    pub cwd: PathBuf,
}

impl Chosen {
    pub fn new(home: &Path, thread: ThreadId, profile: Option<&ReasoningEffort>) -> Self {
        Self {
            file: home.join(FOLDER).join(thread.to_string()),
            profile: profile.map(ToString::to_string),
            source: None,
        }
    }

    #[must_use]
    pub fn read_from(self, source: Source) -> Self {
        Self {
            source: Some(source),
            ..self
        }
    }

    /// The choice, unless there is none or the profile was changed after it.
    pub fn effort(&self) -> Option<String> {
        let text = std::fs::read(&self.file).ok()?;
        let choice: Choice = serde_json::from_slice(&text).ok()?;
        if choice.profile != self.profile {
            // It is over, also when the profile says the old thing again.
            let _ = std::fs::remove_file(&self.file);
            return None;
        }
        // The session is still in use.
        if let Ok(file) = std::fs::File::options().append(true).open(&self.file) {
            let _ = file.set_modified(std::time::SystemTime::now());
        }
        Some(choice.effort)
    }

    /// Keeps `effort`. Losing it costs one `/effort` after a resume, so no failure ends a session.
    pub async fn keep(&self, effort: &str) {
        let now = match &self.source {
            Some(own) => crate::config::effort(&own.home, &own.profile, &own.cwd).await,
            None => Ok(self.profile.clone()),
        };
        self.write(now.unwrap_or_else(|_| self.profile.clone()), effort);
    }

    fn write(&self, profile: Option<String>, effort: &str) {
        if profile.as_deref() == Some(effort) {
            let _ = std::fs::remove_file(&self.file);
            return;
        }
        let choice = Choice {
            profile,
            effort: effort.to_string(),
        };
        let Some(folder) = self.file.parent() else {
            return;
        };
        let _ = std::fs::create_dir_all(folder);
        forget_old(folder);
        if let Ok(text) = serde_json::to_vec(&choice) {
            let _ = std::fs::write(&self.file, text);
        }
    }
}

/// Keeps for the session `to` what was chosen in `from`, which it goes on from.
pub fn copy(home: &Path, from: ThreadId, to: ThreadId) {
    let folder = home.join(FOLDER);
    let _ = std::fs::copy(folder.join(from.to_string()), folder.join(to.to_string()));
}

fn forget_old(folder: &Path) {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    for file in files {
        let age = file.metadata().and_then(|file| file.modified());
        let age = age.ok().and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age > KEPT) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_choice_holds_until_the_profile_changes() -> anyhow::Result<()> {
        let home = tempfile::tempdir()?;
        let thread = ThreadId::new();
        let of =
            |profile: Option<ReasoningEffort>| Chosen::new(home.path(), thread, profile.as_ref());
        let low = Some(ReasoningEffort::Low);
        assert_eq!(of(low.clone()).effort(), None);
        of(low.clone()).keep("high").await;
        assert_eq!(of(low.clone()).effort().as_deref(), Some("high"));
        // Said once, and it is over: the old value does not bring it back.
        assert_eq!(of(Some(ReasoningEffort::Medium)).effort(), None);
        assert_eq!(of(low.clone()).effort(), None);
        // Back to what the profile says is no choice of its own.
        of(low.clone()).keep("low").await;
        assert_eq!(of(low.clone()).effort(), None);
        of(None).keep("high").await;
        assert_eq!(of(None).effort().as_deref(), Some("high"));
        // The profile was edited while the session went on.
        let profile: ProfileV2Name = "p".parse().expect("a name");
        let text = "model_reasoning_effort = \"medium\"\n";
        std::fs::write(home.path().join("p.config.toml"), text)?;
        let source = Source {
            home: AbsolutePathBuf::from_absolute_path(home.path().canonicalize()?)?,
            profile,
            cwd: home.path().canonicalize()?,
        };
        of(low.clone()).read_from(source).keep("high").await;
        let medium = Some(ReasoningEffort::Medium);
        assert_eq!(of(medium).effort().as_deref(), Some("high"));
        std::fs::write(home.path().join(FOLDER).join(thread.to_string()), "{")?;
        assert_eq!(of(None).effort(), None);
        Ok(())
    }
}
